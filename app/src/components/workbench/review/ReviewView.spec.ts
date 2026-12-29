// @vitest-environment merge-test
// 审稿工作台根视图 — 状态分派 / 横幅 / 动作接线（真实 store + 真实子组件，
// HelpTip 与导出报告按钮换桩避开 element-plus 的样式入口）
//
// 钉住的契约：四种整屏状态（loading / error / ready / no-data）与「刷新失败保旧
// 数据」横幅、stale 提示、全书干净空态；「重新检查」调 review.refresh 且在途
// 置灰；「关闭」收起 ui.reviewOpen；Esc 在视图内关闭（焦点在输入控件里时例外）；
// 打开工作台时由 review store 编排发起 review_overview（无项目时不发请求）；
// 导出按钮收到当前可见问题的键与筛选态。
import { createRenderer, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: vi.fn(), open: vi.fn() }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))
vi.mock('@/components/common/HelpTip.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'help-tip', inheritAttrs: false, render: () => h('span', { 'data-stub': 'help-tip' }) } }
})

// 导出报告按钮（ElDropdown）同样换桩：它的样式入口与下拉的 DOM 依赖不进本模块图
// （自身行为在 ReviewExportButton.spec 里钉住）；桩把收到的 visibleKeys 条数渲染
// 出来，根视图是否把「当前可见问题」正确传下去仍在这里可断言
vi.mock('@/components/workbench/review/ReviewExportButton.vue', async() => {
    const { h } = await import('vue')

    return {
        default: {
            name:         'review-export-button',
            inheritAttrs: false,
            props:        { visibleKeys: { type: Array, default: () => [] }, hasFilter: { type: Boolean, default: false } },
            setup:        (props: { visibleKeys: unknown[], hasFilter: boolean }) => () =>
                h('button', { 'data-stub': 'review-export-button', 'data-count': props.visibleKeys.length, 'data-filtered': String(props.hasFilter) }, '导出报告'),
        },
    }
})

vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ReviewView from './ReviewView.vue'
import { REVIEW_OVERVIEW } from './review.fixture'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ReviewOverviewDto } from '@/api/backend'

// ── 宿主节点 ──────────────────────────────────────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    style:    Record<string, string | undefined> = {}

    constructor(public tag: string, public _text = '') {
        super()
        this.text = _text
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    /** data-* 属性视图（清单滚动恢复读 row.dataset.key） */
    get dataset(): Record<string, string | undefined> {
        return new Proxy({}, {
            get: (_t, key: string) => {
                const v = this.props[`data-${key}`]

                return v === undefined ? undefined : String(v)
            },
        })
    }

    /** 与真实 DOM 同名的子树查找（清单组件依赖 [attr] / [attr="value"] 两种形式） */
    querySelectorAll(selector: string): HostNode[] {
        const attr = /^\[([\w-]+)(?:="([^"]*)")?]$/.exec(selector)
        if (!attr) return []

        return descendants(this).filter(n => {
            const v = n.props[attr[1]!]
            if (v === undefined) return false
            if (attr[2] === undefined) return true

            return String(v) === attr[2]
        })
    }

    focus() {}
}

function insertNode(node: HostNode, parent: HostNode, anchor: HostNode | null): void {
    node.parent = parent
    const nodes = parent.children
    nodes.splice(anchor ? nodes.indexOf(anchor) : nodes.length, 0, node)
}

const renderer = createRenderer<HostNode, HostNode>({
    createElement: tag => new HostNode(tag),
    createText:    text => new HostNode('#text', text),
    createComment: () => new HostNode('#comment'),
    setText(node, text) { node.text = text },
    setElementText(node, text) { node.text = text },
    patchProp(node, key, _, value) { node.props[key] = value },
    parentNode:    node => node.parent,
    nextSibling(node) {
        const nodes = node.parent?.children ?? []

        return nodes[nodes.indexOf(node) + 1] ?? null
    },
    insert: insertNode,
    remove(node) {
        const nodes = node.parent!.children
        nodes.splice(nodes.indexOf(node), 1)
    },
    insertStaticContent(content, parent, anchor) {
        const node = new HostNode('#static', content.replace(/<[^>]+>/g, ''))
        insertNode(node, parent, anchor)

        return [node, node]
    },
})

function descendants(node: HostNode): HostNode[] {
    const out: HostNode[] = []
    for (const child of node.children) {
        out.push(child)
        out.push(...descendants(child))
    }

    return out
}

async function settle(): Promise<void> {
    await nextTick()
    await nextTick()
}

/** root 缺省为空项目：store 的打开 watcher 需要非空 root 才发起加载 */
async function mountView(opts: { root?: string } = {}) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const review = useReviewStore()
    const ui = useUiStore()
    const workspace = useWorkspaceStore()
    if (opts.root) workspace.root = opts.root
    const root = new HostNode('root')
    const app = renderer.createApp(ReviewView)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const view = descendants(root).find(n => n.props['data-view'] === 'review')!
    const byAction = (action: string) => descendants(view).find(n => n.props['data-action'] === action)

    return { root, view, review, ui, workspace, byAction }
}

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-action'] ?? node.props['data-key'] ?? node.props['data-filter'] ?? node.props['data-chapter'] ?? node.tag)}` + ` 上应有 ${name}`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

const pending = () => new Promise(() => {})

it('首次加载：整屏「正在检查全书…」，章节树各区显示「尚未完成检查」', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, review } = await mountView()
    review.loading = true
    await settle()

    expect(view.props['data-state']).toBe('loading')
    expect(view.content).toContain('正在检查全书…')
    expect(view.content).toContain('尚未完成检查')
})

it('首次加载失败：整屏「暂时无法完成检查」+ 错误信息 + 重试（重试发 load）', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, review, byAction } = await mountView()
    review.error = '后端没应答'
    await settle()

    expect(view.props['data-state']).toBe('error')
    expect(view.content).toContain('暂时无法完成检查：后端没应答')

    const load = vi.spyOn(review, 'load').mockResolvedValue()
    handler(byAction('retry')!, 'onClick')()
    expect(load).toHaveBeenCalledTimes(1)
})

it('有旧数据时刷新失败：红横幅「更新失败，下面还是修改前的内容」，旧内容保留', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, review, byAction } = await mountView({ root: '' })
    review.overview = REVIEW_OVERVIEW
    review.error = '重拉失败'
    await settle()

    expect(view.props['data-state']).toBe('ready')
    expect(view.content).toContain('更新失败，下面还是修改前的内容：重拉失败')
    expect(view.content).toContain('第二章的视角漂移到了配角身上') // 旧问题清单还在

    const load = vi.spyOn(review, 'load').mockResolvedValue()
    handler(byAction('retry')!, 'onClick')()
    expect(load).toHaveBeenCalledTimes(1)
})

it('stale 且不在途：「正在更新…」提示', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, review } = await mountView()
    review.overview = REVIEW_OVERVIEW
    review.stale = true
    await settle()

    expect(view.content).toContain('正在更新…')
})

it('ready：统计条与问题清单渲染；「重新检查」在途置灰、调 refresh；「关闭」收起工作台', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, review, ui, byAction } = await mountView()
    review.overview = REVIEW_OVERVIEW
    await settle()

    expect(view.props['data-state']).toBe('ready')
    expect(view.content).toContain('错误 2') // 统计条
    expect(view.content).toContain('山海遗事') // 书名
    expect(view.content).toContain('第二章的视角漂移到了配角身上') // 清单
    expect(view.content).toContain('导出报告') // ReviewExportButton（任务 D，桩）
    // 根视图把当前可见问题的键传给导出按钮：未筛选 = 全部问题，非筛选态
    const exportStub = descendants(view).find(n => n.props['data-stub'] === 'review-export-button')!
    expect(exportStub.props['data-count']).toBe(review.visible.length)
    expect(exportStub.props['data-filtered']).toBe('false')

    const refresh = vi.spyOn(review, 'refresh').mockResolvedValue()
    const refreshBtn = byAction('refresh')!
    handler(refreshBtn, 'onClick')()
    expect(refresh).toHaveBeenCalledTimes(1)

    // 在途置灰：loading 时 disabled
    review.loading = true
    await settle()
    expect(byAction('refresh')!.props.disabled).toBe(true)
    review.loading = false
    await settle()

    handler(byAction('close')!, 'onClick')()
    expect(ui.reviewOpen).toBe(false)
})

it('全书干净（counts.total = 0）：空状态「很好，全书没有未解决的问题」，章节树照常', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, review } = await mountView()
    const empty = JSON.parse(JSON.stringify(REVIEW_OVERVIEW)) as ReviewOverviewDto
    empty.stats.counts = { error: 0, warning: 0, hint: 0, info: 0, total: 0 }
    empty.issues = []
    review.overview = empty
    await settle()

    expect(view.props['data-state']).toBe('ready')
    expect(view.content).toContain('很好，全书没有未解决的问题')
    expect(view.content).toContain('雾起') // 章节树照常（该章显示「无问题」）
})

it('Esc 在视图内关闭；焦点在输入控件里时不关；非 Esc 不触发', async() => {
    bridge.invoke.mockImplementation(() => pending())
    const { view, ui } = await mountView()
    ui.reviewOpen = true

    handler(view, 'onKeydown')({ key: 'Escape', target: { tagName: 'DIV' } })
    expect(ui.reviewOpen).toBe(false)

    // 输入控件里：按键归控件原生行为（清空 / 收起候选），不关工作台
    ui.reviewOpen = true
    handler(view, 'onKeydown')({ key: 'Escape', target: { tagName: 'INPUT' } })
    handler(view, 'onKeydown')({ key: 'Escape', target: { tagName: 'SELECT' } })
    expect(ui.reviewOpen).toBe(true)

    // 非 Esc 不触发
    handler(view, 'onKeydown')({ key: 'Enter', target: null })
    expect(ui.reviewOpen).toBe(true)
})

it('打开工作台（ui.reviewOpen 变 true）：store 编排立即发起 review_overview 并渲染', async() => {
    const calls: string[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        calls.push(cmd)
        if (cmd === 'review_overview') return Promise.resolve(REVIEW_OVERVIEW)

        return pending()
    })
    const { view, review, ui } = await mountView({ root: '/book' })
    ui.reviewOpen = true
    await settle()
    await settle()

    expect(calls).toContain('review_overview')
    expect(review.overview?.bookTitle).toBe('山海遗事')
    expect(view.props['data-state']).toBe('ready')
})

it('无项目（root 为空）时打开也不发请求：保持 no-data 态', async() => {
    const calls: string[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        calls.push(cmd)

        return pending()
    })
    const { view, review, ui } = await mountView()
    ui.reviewOpen = true
    await settle()
    await settle()

    expect(calls).not.toContain('review_overview')
    expect(view.props['data-state']).toBe('no-data')
    expect(review.overview).toBeNull()
})

it('工作台开着时 compileResult 变化：「正在更新…」出现，防抖重拉完成后消失', async() => {
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'review_overview' ? Promise.resolve(REVIEW_OVERVIEW) : pending())
    const { view, review, ui, workspace } = await mountView({ root: '/book' })

    // 首次打开：正常渲染，无过期标记
    ui.reviewOpen = true
    await settle()
    await settle()
    expect(review.overview).not.toBeNull()
    expect(review.stale).toBe(false)
    expect(view.content).not.toContain('正在更新…')

    // 正文重检（compileResult 引用更新）：旧总览立即过期，开着排 300ms 防抖重拉
    vi.useFakeTimers()
    onTestFinished(() => { vi.useRealTimers() })
    workspace.compileResult = { ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: { fragmentCount: 1, entityCount: 0, edgeCount: 0, assertionCount: 0, evidenceCount: 0 } }
    await settle()
    expect(review.stale).toBe(true)
    expect(view.content).toContain('正在更新…')

    // 重拉落地（本轮请求读的是新编译）：过期标记清掉，横幅退场
    await vi.advanceTimersByTimeAsync(300)
    await settle()
    expect(review.stale).toBe(false)
    expect(view.content).not.toContain('正在更新…')
    expect(view.props['data-state']).toBe('ready')
})

it('换书：筛选与游标清空、数据复位，新书重拉后渲染新书内容', async() => {
    const calls: string[] = []
    let releaseBook2: (value: unknown) => void = () => {}
    bridge.invoke.mockImplementation((cmd: string, args: { root?: string } = {}) => {
        calls.push(`${cmd}:${args.root ?? ''}`)
        if (cmd === 'review_overview') {
            if (args.root === '/book2') {
                return new Promise(resolve => { releaseBook2 = resolve })
            }

            return Promise.resolve(REVIEW_OVERVIEW)
        }

        return pending()
    })
    const { view, review, ui, workspace } = await mountView({ root: '/book' })
    ui.reviewOpen = true
    await settle()
    await settle()
    expect(review.overview?.bookTitle).toBe('山海遗事')

    // 用户带着筛选与游标
    review.toggleSeverity('error')
    review.select('k_err_1')
    await settle()

    // 换书（root 变化）：编排先同步重置（数据、筛选、游标、过期标记），开着立即
    // 重拉新书——新书的回执未落地前是「正在检查全书…」中间态，章节树显示
    // 「尚未完成检查」
    workspace.root = '/book2'
    await settle()
    expect(review.overview).toBeNull()
    expect(review.severities).toEqual([])
    expect(review.currentKey).toBeNull()
    expect(review.scrollAnchorKey).toBeNull()
    expect(review.visible).toHaveLength(0)
    expect(view.props['data-state']).toBe('loading')
    expect(view.content).toContain('正在检查全书…')
    expect(view.content).toContain('尚未完成检查')

    // 新书回执落地：渲染的是新拉取的那份（不是旧书的缓存）
    releaseBook2({ ...REVIEW_OVERVIEW, bookTitle: '另一本书', issues: [] })
    await settle()
    await settle()
    expect(review.overview?.bookTitle).toBe('另一本书')
    expect(view.props['data-state']).toBe('ready')
    expect(calls.filter(c => c.startsWith('review_overview:')).map(c => c.split(':')[1]))
        .toEqual(['/book', '/book2']) // 没有拿旧 root 复用旧数据
})

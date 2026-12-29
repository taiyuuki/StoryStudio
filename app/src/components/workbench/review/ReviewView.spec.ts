// @vitest-environment merge-test
// 审稿工作台根视图 — 状态分派 / 横幅 / 动作接线（真实 store + 真实子组件，
// HelpTip 换桩避开 ElPopover 的样式入口）
//
// 钉住的契约：四种整屏状态（loading / error / ready / no-data）与「刷新失败保旧
// 数据」横幅、stale 提示、全书干净空态；「重新检查」调 review.refresh 且在途
// 置灰；「关闭」收起 ui.reviewOpen；Esc 在视图内关闭（焦点在输入控件里时例外）；
// 首开兜底加载（overview 缺失、不在途、有项目）会发起 review_overview。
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

/** root 传空串时不触发首开兜底加载（onMounted 只在有项目时 load） */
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
    expect(view.content).toContain('导出报告') // ReviewExportButton（任务 D 契约组件）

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

it('首开兜底：overview 缺失、不在途、有项目时自动发起 review_overview', async() => {
    const calls: string[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        calls.push(cmd)
        if (cmd === 'review_overview') return Promise.resolve(REVIEW_OVERVIEW)

        return pending()
    })
    const { review } = await mountView({ root: '/book' })
    await settle()
    await settle()

    expect(calls).toContain('review_overview')
    expect(review.overview?.bookTitle).toBe('山海遗事')
})

it('无项目（root 为空）不自动加载：保持 no-data 态', async() => {
    const calls: string[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        calls.push(cmd)

        return pending()
    })
    const { view, review } = await mountView()
    await settle()

    expect(calls).not.toContain('review_overview')
    expect(view.props['data-state']).toBe('no-data')
    expect(review.overview).toBeNull()
})

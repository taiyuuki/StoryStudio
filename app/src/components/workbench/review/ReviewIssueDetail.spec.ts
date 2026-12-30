// @vitest-environment merge-test
// 审稿问题详情 — 当前条信息与修订动作（真实 review / workspace store，
// reveal / ignore 编排整体 mock 成记录器）
//
// 钉住的契约：未选中给引导文案；详情给消息 / 规则名 / 修复建议 / 卷章位置 /
// 相关场景 / 实体；「定位正文」先把 ui.reviewOpen 置 false 再 jumpToFragment
// （调用发生时工作台已经收起）；「查看档案」调 openEntity 且不关工作台；没有
// fragment 的条不出现定位入口、场景只展示；忽略走 askIgnore 且 scenes 换成
// string[]；Error 显示 blocker 不显示忽略；上一条 / 下一条端点禁用；已忽略
// 例外可展开、恢复调 restoreIgnoredDiagnostic(e.id)。宿主节点写法同既有先例。
import { createRenderer, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const revealSpy = vi.hoisted(() => ({ jumpToFragment: vi.fn(), openEntity: vi.fn() }))
const ignoreSpy = vi.hoisted(() => ({ askIgnore: vi.fn() }))

vi.mock('@/composables/useDiagReveal', () => ({ useDiagReveal: () => revealSpy }))
vi.mock('@/composables/useDiagIgnore', () => ({ useDiagIgnore: () => ignoreSpy }))
vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    }),
}))

vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ReviewIssueDetail from './ReviewIssueDetail.vue'
import { REVIEW_OVERVIEW } from './review.fixture'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { IgnoredDiagnosticDto, ReviewIssueDto } from '@/api/backend'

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

async function mountDetail() {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const review = useReviewStore()
    const ui = useUiStore()
    const workspace = useWorkspaceStore()
    review.overview = REVIEW_OVERVIEW
    const root = new HostNode('root')
    const app = renderer.createApp(ReviewIssueDetail)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
        revealSpy.jumpToFragment.mockClear()
        revealSpy.openEntity.mockClear()
        ignoreSpy.askIgnore.mockClear()
    })
    await settle()

    const byAction = (action: string) => descendants(root).find(n => n.props['data-action'] === action)
    const select = async(key: string) => {
        review.select(key)
        await settle()
    }

    return { root, review, ui, workspace, byAction, select }
}

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-action'] ?? node.props['data-key'] ?? node.props['data-filter'] ?? node.props['data-chapter'] ?? node.tag)}` + ` 上应有 ${name}`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

const IGNORED_FIXTURE: IgnoredDiagnosticDto[] = [
    {
        id:        'ig_1',
        source:    'compiler:rule_thread',
        code:      'THREAD_STALE',
        entity:    'ent_mirror',
        fragment:  null,
        structure: null,
        assertion: null,
        evidence:  '铜镜的伏笔超过二十章未回收',
        severity:  'warning',
        reason:    '长线伏笔，末卷统一回收',
        ignoredAt: Date.parse('2026-01-05'),
        active:    true,
        state:     'active',
    },
]

it('未选中且列表非空：给引导文案，不自动改游标', async() => {
    const { root, review } = await mountDetail()
    expect(review.currentKey).toBeNull()
    expect(root.content).toContain('点选左侧问题')
})

it('选中后：消息 / 规则名 / 修复建议 / 卷章位置 / 相关场景 / 实体名齐全', async() => {
    const { root, select } = await mountDetail()
    await select('k_err_1')

    const text = root.content
    expect(text).toContain('第二章的视角漂移到了配角身上') // 消息
    expect(text).toContain('视角一致') // 规则名
    expect(text).toContain('一章之内保持同一叙事视角') // overview.rules 的 advice
    expect(text).toContain('第一卷·风起') // 卷
    expect(text).toContain('第1章 雾起') // 章
    expect(text).toContain('第1章 · 雾夜来客（第1场）') // 场景
    expect(text).toContain('林昭') // 实体名
    expect(text).toContain('POV_DRIFT') // code
})

it('「定位正文」先把工作台收起再 jumpToFragment(fragment)；「查看档案」不关工作台', async() => {
    const { ui, byAction, select } = await mountDetail()
    await select('k_err_1')
    ui.reviewOpen = true

    const locate = byAction('locate')!
    expect(locate).toBeDefined()

    // 记录 jump 发生那一刻工作台的开关状态：必须已经收起
    let openAtJump: boolean | null = null
    revealSpy.jumpToFragment.mockImplementationOnce(() => { openAtJump = ui.reviewOpen })
    handler(locate, 'onClick')()
    expect(ui.reviewOpen).toBe(false)
    expect(openAtJump).toBe(false)
    expect(revealSpy.jumpToFragment).toHaveBeenCalledWith('fr_1')

    // 查看档案：右栏面板打开，工作台保持
    ui.reviewOpen = true
    handler(byAction('open-entity')!, 'onClick')()
    expect(revealSpy.openEntity).toHaveBeenCalledWith('ent_lin')
    expect(ui.reviewOpen).toBe(true)
})

it('没有 fragment 的条：无定位按钮，场景行退化为纯展示', async() => {
    const { root, byAction, select } = await mountDetail()
    await select('k_err_2') // 时序校验：fragment = null

    expect(byAction('locate')).toBeUndefined()
    const sceneRow = descendants(root).find(n => 'data-scene' in n.props)!
    expect(sceneRow.props.onClick).toBeUndefined()
    expect(sceneRow.content).toContain('第3章 · 灯下旧约（第1场）')
})

it('可忽略条点「忽略」→ askIgnore 收到 DiagDto（scenes 为 string[]）；Error 显示 blocker', async() => {
    const { root, workspace, byAction, select } = await mountDetail()

    // 警告（ignorable = true）
    await select('k_warn_1')
    const ignoreBtn = byAction('ignore')!
    expect(ignoreBtn).toBeDefined()
    handler(ignoreBtn, 'onClick')()
    expect(ignoreSpy.askIgnore).toHaveBeenCalledTimes(1)
    const diag = ignoreSpy.askIgnore.mock.calls[0]![0] as { scenes: unknown; ignorable: boolean }
    expect(diag.scenes).toEqual(['sc_1_2'])
    expect(diag.ignorable).toBe(true)
    expect(Array.isArray(diag.scenes)).toBe(true)
    expect(workspace.ignoringBusy).toBe(false)

    // Error（ignorable = false）：无忽略按钮，blocker 文案可见
    await select('k_err_1')
    expect(byAction('ignore')).toBeUndefined()
    expect(root.content).toContain('Error 级问题不可单条忽略')
})

it('上一条 / 下一条调 prev / next；端点禁用；显示「第 i / N 条」', async() => {
    const { root, review, byAction, select } = await mountDetail()

    // 未选中时详情区只有引导文案，没有翻动按钮（不自动替作者改游标）
    expect(byAction('prev')).toBeUndefined()
    expect(byAction('next')).toBeUndefined()
    expect(root.content).toContain('点选左侧问题')

    await select('k_err_1') // 第 1 条
    expect(byAction('prev')!.props.disabled).toBe(true)
    expect(byAction('next')!.props.disabled).toBe(false)
    expect(root.content).toContain('第 1 / 8 条')

    handler(byAction('next')!, 'onClick')()
    expect(review.currentKey).toBe('k_err_2')
    await settle()
    expect(root.content).toContain('第 2 / 8 条')

    // 中间条：上一条与下一条都必须可用（防端点判定过严把倒数第二条禁掉）
    expect(byAction('prev')!.props.disabled).toBe(false)
    expect(byAction('next')!.props.disabled).toBe(false)

    handler(byAction('prev')!, 'onClick')()
    expect(review.currentKey).toBe('k_err_1')

    // 倒数第二条（第 7 条 / k_info_1）：下一条仍必须可用——端点判定过严
    // （把倒数第二条也禁掉）在这里露馅
    await select('k_info_1')
    expect(byAction('prev')!.props.disabled).toBe(false)
    expect(byAction('next')!.props.disabled).toBe(false)

    // 末条：next 禁用、prev 可用
    const lastKey = review.visible[review.visible.length - 1]!.key
    await select(lastKey)
    expect(byAction('next')!.props.disabled).toBe(true)
    expect(byAction('prev')!.props.disabled).toBe(false)
    expect(root.content).toContain('第 8 / 8 条')
})

it('已忽略例外：默认折叠、可展开、恢复调 restoreIgnoredDiagnostic(e.id)', async() => {
    const { root, workspace, byAction } = await mountDetail()
    workspace.ignoredDiagnostics = IGNORED_FIXTURE
    await settle()

    const toggle = byAction('ignored-toggle')!
    expect(toggle.props['aria-expanded']).toBe(false)
    expect(root.content).not.toContain('长线伏笔') // 折叠时不显示明细

    handler(toggle, 'onClick')()
    await settle()
    expect(toggle.props['aria-expanded']).toBe(true)
    expect(root.content).toContain('铜镜的伏笔超过二十章未回收')
    expect(root.content).toContain('生效中')
    expect(root.content).toContain('原因：长线伏笔，末卷统一回收')
    expect(root.content).toContain('2026-01-05')

    const restore = vi.spyOn(workspace, 'restoreIgnoredDiagnostic').mockResolvedValue(true)
    handler(byAction('restore')!, 'onClick')()
    expect(restore).toHaveBeenCalledWith('ig_1')
})

// 两条只有消息不同的同码问题（证据摘要互异键）——key 字面量与 Rust 用例
// tests/review.rs::unused_thread_keys_are_distinct_and_pinned_by_literals 同源，
// 清单按消息文本排序（古盒在前）。后端回传重复 key 时这里会串显第一条
const THREAD_MSG_BOX = '线索 \'古盒\' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）'
const THREAD_MSG_LETTER = '线索 \'神秘信\' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）'
const THREAD_KEY_BOX = 'compiler:thread_checks|unused_thread|||||b346995d0687e347d263689a754eb7f7'
const THREAD_KEY_LETTER = 'compiler:thread_checks|unused_thread|||||84892346625f7b414b6693b6cd2f74f1'

function threadIssue(key: string, message: string) {
    return {
        key,
        severity:      'hint',
        code:          'unused_thread',
        rule:          'thread_checks',
        ruleKey:       'thread_checks',
        ruleName:      '线索检查',
        source:        'compiler:thread_checks',
        message,
        entity:        null,
        entityName:    null,
        fragment:      null,
        structure:     null,
        assertion:     null,
        ignorable:     false,
        ignoreBlocker: '该诊断没有具体目标，无法唯一辨别，不能忽略',
        timeRelated:   false,
        scenes:        [],
        chapterIds:    [],
    } as ReviewIssueDto
}

it('两条只有消息不同的同码问题：当前是第二条时渲染第二条的消息与翻动状态', async() => {
    const { root, review, byAction, select } = await mountDetail()
    review.overview = {
        ...REVIEW_OVERVIEW,
        stats:  { ...REVIEW_OVERVIEW.stats, counts: { error: 0, warning: 0, hint: 2, info: 0, total: 2 } },
        issues: [threadIssue(THREAD_KEY_BOX, THREAD_MSG_BOX), threadIssue(THREAD_KEY_LETTER, THREAD_MSG_LETTER)],
    }
    await settle()
    await select(THREAD_KEY_LETTER) // 第二条（神秘信）

    const text = root.content
    expect(text).toContain(THREAD_MSG_LETTER)
    expect(text).not.toContain(THREAD_MSG_BOX) // 不串显第一条
    expect(text).toContain('第 2 / 2 条')
    const sev = descendants(root).find(n => n.props['data-sev'] === 'hint')
    expect(sev).toBeDefined() // 头部级别徽标随当前条高亮为「提示」
    expect(byAction('prev')!.props.disabled).toBe(false)
    expect(byAction('next')!.props.disabled).toBe(true)

    // 已在末条：点下一条不动，详情仍是第二条
    handler(byAction('next')!, 'onClick')()
    await settle()
    expect(review.currentKey).toBe(THREAD_KEY_LETTER)
    expect(root.content).toContain(THREAD_MSG_LETTER)
})

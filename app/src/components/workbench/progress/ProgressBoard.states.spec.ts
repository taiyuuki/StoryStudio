// @vitest-environment merge-test
// 写作进度看板 — 状态与空数据回归（宿主节点自己提供，写法同 ProgressBoard.spec.ts）
//
// 钉住的行为：统计不完整横幅与全部提示（可折叠）、计划文件读不出（计划指标
// 不可用、全归未分卷）、书籍信息读不出（未设目标 + 提示）、空书与只有计划的
// 友好空态、筛选无匹配、首次失败整屏重试 / 有旧数据时的旧数据横幅、stale 与
// loading 小标记、刷新与重试事件各发各的。
import { createRenderer, h, nextTick } from 'vue'
import { expect, it, onTestFinished } from 'vitest'
import ProgressBoard from './ProgressBoard.vue'
import {
    acceptanceOverview,
    emptyOverview,
    metaUnreadableOverview,
    planOnlyOverview,
    planUnreadableOverview,
    unknownVolumeOverview,
    warningsOverview,
} from './progress.fixture'
import type { ProgressOverviewDto } from '@/api/backend'

// ── 宿主节点：只有树形结构与 props，没有任何布局 ──────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''

    constructor(public tag: string, public _text = '') {
        super()

        // 渲染器只在更新时调 setText，初始文本在 createText 的参数里，直接落进 text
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

// ── 挂载与查找辅助 ────────────────────────────────────────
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

interface Emitted {
    enter:   string[]
    retry:   number
    refresh: number
}

interface ExtraProps {
    loading?:        boolean
    error?:          string
    stale?:          boolean
    currentSceneId?: string | null
    draftWords?:     number | null
}

async function mountBoard(
    overview: ProgressOverviewDto | null,
    extra: ExtraProps = {},
): Promise<{ root: HostNode; emitted: Emitted }> {
    const emitted: Emitted = { enter: [], retry: 0, refresh: 0 }
    const root = new HostNode('root')
    const app = renderer.createApp({
        setup: () => () => h(ProgressBoard, {
            overview,
            loading:        extra.loading ?? false,
            error:          extra.error ?? '',
            stale:          extra.stale ?? false,
            currentSceneId: extra.currentSceneId ?? null,
            draftWords:     extra.draftWords ?? null,
            onEnter:        (sceneId: string) => { emitted.enter.push(sceneId) },
            onRetry:        () => { emitted.retry += 1 },
            onRefresh:      () => { emitted.refresh += 1 },
        }),
    })
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()

    return { root, emitted }
}

const allOf = (root: HostNode) => descendants(root)
const sectionOf = (root: HostNode) => allOf(root).find(n => n.tag === 'section' && n.props['data-view'] === 'progress-board')!
const rowsOf = (root: HostNode) => allOf(root).filter(n => 'data-chapter-key' in n.props)
const rowOf = (root: HostNode, key: string) => allOf(root).find(n => 'data-chapter-key' in n.props && n.props['data-chapter-key'] === key)!
const volumeHeadsOf = (root: HostNode) => allOf(root).filter(n => n.props['data-action'] === 'toggle-volume')
const byAction = (root: HostNode, action: string) => allOf(root).find(n => n.props['data-action'] === action)!

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag}（${String(node.props['data-action'] ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

// ── 用例 ──────────────────────────────────────────────────

it('统计不完整：横幅常驻；提示默认逐条列出、可折叠；重复绑定与 dangling 都有标记', async() => {
    const { root, emitted } = await mountBoard(warningsOverview())
    const text = root.content

    // 横幅常驻（字数偏少要先说清楚）
    expect(sectionOf(root).props['data-state']).toBe('ready')
    expect(text).toContain('统计不完整：有片段读不出，字数偏少')

    // 六条提示逐条都在，各带类型标签
    expect(text).toContain('片段 f_0007 读不出（解析失败），其字数未计入')
    expect(text).toContain('片段 f_0012 在结构里但文件不存在')
    expect(text).toContain('章节 ch_02 被 2 条计划章绑定（第 2、5 条），只按第 2 条展示')
    expect(text).toContain('计划「第九章 夜航」指向的章节 ch_99 在阅读结构里不存在')
    expect(text).toContain('计划「第五章」的状态「done」不合法，按「待写」计')
    expect(text).toContain('计划「第五章」引用的卷 7 未声明，按「未分卷」计')
    expect(text).toContain('片段读不出')
    expect(text).toContain('计划重复绑定')
    expect(text).toContain('计划指向失效')

    // 折叠：收起后明细消失，再展开回来
    const toggle = byAction(root, 'toggle-warnings')
    expect(toggle.props['aria-expanded']).toBe(true)
    handler(toggle, 'onClick')()
    await settle()
    expect(toggle.props['aria-expanded']).toBe(false)
    expect(root.content).not.toContain('片段 f_0007 读不出')

    handler(toggle, 'onClick')()
    await settle()
    expect(root.content).toContain('片段 f_0007 读不出')

    // 重复绑定标记在 ch_02 行上
    expect(rowOf(root, 'ch_02').content).toContain('另有 1 条计划绑到此章')

    // 状态数量：全部 4、写作中 2、待写 2
    expect(text).toContain('全部 4')
    expect(text).toContain('写作中 2')
    expect(text).toContain('待写 2')
    expect(emitted.enter).toEqual([])
})

it('dangling 行按无正文处理：点击只展开计划、不发 enter，并说明原因', async() => {
    const { root, emitted } = await mountBoard(warningsOverview())

    // ch_99 的失效计划行在未分卷组，默认收起，先展开
    handler(volumeHeadsOf(root).find(n => n.props['data-volume-key'] === 'loose')!, 'onClick')()
    await settle()

    // 行键：无正文用计划序号（plan-9），不再用章节 ID
    const row = rowOf(root, 'plan-9')
    expect(row.props['data-has-body']).toBe('false')
    const titleBtn = descendants(row).find(n => n.props['data-action'] === 'row-plan')!
    expect(titleBtn.props['data-action']).toBe('row-plan')
    expect(row.content).toContain('计划指向的章节不在阅读结构里')

    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(emitted.enter).toEqual([])

    // ch_99 的计划没有 goal / beats 等内容，但展开态本身要成立
    const toggle = descendants(row).find(n => n.props['data-action'] === 'toggle-plan')!
    expect(toggle.props['aria-expanded']).toBe(true)
})

it('两条失效计划指向同一个不存在的章节：行键各自独立、展开互不串', async() => {
    const cloned = JSON.parse(JSON.stringify(warningsOverview())) as ProgressOverviewDto
    cloned.chapters.push({
        chapterId:          'ch_99',
        title:              '第九章 夜航 · 备选计划',
        readingIndex:       null,
        volumeOrder:        0,
        wordCount:          0,
        fragmentCount:      0,
        scenes:             [],
        plan:               { index: 12, title: '第九章 夜航 · 备选计划', status: 'planned', summary: null, goal: '备选：把夜航改走运河', beats: [], hook: null, notes: null },
        duplicatePlanCount: 0,
    })
    const { root, emitted } = await mountBoard(cloned)

    // 未分卷组默认收起，先展开
    handler(volumeHeadsOf(root).find(n => n.props['data-volume-key'] === 'loose')!, 'onClick')()
    await settle()

    // 两行的键分别是计划序号，没有重复键
    const keys = rowsOf(root).map(n => n.props['data-chapter-key'])
    expect(keys.filter(k => k === 'plan-9' || k === 'plan-12')).toEqual(['plan-9', 'plan-12'])

    // 各自展开互不串：展开 plan-9，plan-12 仍收起；goal 只出现在各自的展开区
    const row9 = rowOf(root, 'plan-9')
    const row12 = rowOf(root, 'plan-12')
    expect(row9.content).toContain('第九章 夜航')
    expect(row12.content).toContain('第九章 夜航 · 备选计划')

    const title9 = descendants(row9).find(n => n.props['data-action'] === 'row-plan')!
    handler(title9, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(title9.props['aria-expanded']).toBe(true)
    expect(descendants(row12).find(n => n.props['data-action'] === 'row-plan')!.props['aria-expanded']).toBe(false)

    const title12 = descendants(row12).find(n => n.props['data-action'] === 'row-plan')!
    handler(title12, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(row9.content).not.toContain('把夜航改走运河')
    expect(row12.content).toContain('把夜航改走运河')
    expect(emitted.enter).toEqual([])
})

it('未声明的非零卷号：归「未分卷」，不出现第 7 卷卷头，章数与字数计入未分卷', async() => {
    const { root } = await mountBoard(unknownVolumeOverview())

    // ch_03 的 volumeOrder = 7 不在 volumes 里：卷头只有卷一与未分卷，没有第 7 卷
    const heads = volumeHeadsOf(root)
    expect(heads.map(n => n.props['data-volume-key'])).toEqual(['v1', 'loose'])
    expect(root.content).not.toContain('卷7')

    // ch_03（连同虚拟章）都渲染在未分卷卷里
    handler(heads.find(n => n.props['data-volume-key'] === 'loose')!, 'onClick')()
    await settle()
    const loose = allOf(root).find(n => n.props['data-volume-key'] === 'loose')!
    expect(descendants(loose).some(n => n.props['data-chapter-key'] === 'ch_03')).toBe(true)
    expect(descendants(loose).some(n => n.props['data-chapter-key'] === 'plan-3')).toBe(true)

    // 未分卷卷头的章数与字数把 ch_03 算进去：2 章 · 100 字
    const looseHead = volumeHeadsOf(root).find(n => n.props['data-volume-key'] === 'loose')!
    expect(looseHead.content).toContain('2 章 · 100 字')

    // 概览与计划指标不受卷归属影响
    expect(root.content).toContain('已写 700 / 目标 1000 字')
    expect(root.content).toContain('计划完成 1 / 3')
})

it('计划文件读不出：计划指标不可用、行全部按无计划、全归未分卷', async() => {
    const { root } = await mountBoard(planUnreadableOverview())
    const text = root.content

    // 计划指标换成一句话说明
    expect(text).toContain('计划进度不可用')
    expect(text).not.toContain('计划完成')

    // 字数指标照常（目标还在）
    expect(text).toContain('已写 700 / 目标 1000 字')

    // 行全部按无计划处理，状态筛选只剩无计划有量
    expect(rowsOf(root).every(n => n.props['data-status'] === 'none')).toBe(true)
    expect(text).toContain('无计划 4')
    expect(rowOf(root, 'ch_01').content).toContain('无计划')

    // 卷：没有已声明的卷 → 只剩「未分卷」一组
    expect(volumeHeadsOf(root).map(n => n.props['data-volume-key'])).toEqual(['loose'])

    // 提示里说明计划读不出
    expect(text).toContain('chapters.toml 解析失败，计划进度不可用')
})

it('书籍信息读不出：未设目标 + 提示，计划指标与单章参照各自关闭', async() => {
    const { root } = await mountBoard(metaUnreadableOverview())
    const text = root.content

    expect(text).toContain('已写 700 字')
    expect(text).toContain('未设目标')
    expect(text).not.toContain('%')
    expect(text).not.toContain('/ 300') // chapterTargetWords 也为 null
    expect(text).toContain('计划完成 1 / 3') // 计划指标不受影响
    expect(text).toContain('outline.toml 解析失败，目标字数不可用')
})

it('空书：友好空态，不出现筛选、卷与行，也没有自动创建入口', async() => {
    const { root } = await mountBoard(emptyOverview())
    const text = root.content

    expect(sectionOf(root).props['data-state']).toBe('empty-book')
    expect(text).toContain('这本书还没有章节与计划')
    expect(rowsOf(root)).toHaveLength(0)
    expect(volumeHeadsOf(root)).toHaveLength(0)
    expect(allOf(root).some(n => String(n.props['data-action'] ?? '').startsWith('filter-'))).toBe(false)
    expect(allOf(root).some(n => n.tag === 'button' && n.content.includes('建章'))).toBe(false)
})

it('只有计划没有正文：概览显示 0 字，计划指标照常，虚拟章行可展开计划', async() => {
    const { root, emitted } = await mountBoard(planOnlyOverview())
    const text = root.content

    expect(text).toContain('已写 0 字')
    expect(text).toContain('计划完成 0 / 2')

    // 两行都是虚拟计划章，点击展开计划、不发 enter
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['plan-1', 'plan-2'])
    handler(rowOf(root, 'plan-1'), 'onClick')()
    await settle()
    expect(emitted.enter).toEqual([])
    expect(rowsOf(root)[0]!.content).toContain('第一章')
    expect(rowsOf(root)[0]!.content).toContain('待写')

    // 筛选「已完成」没有匹配行 → 空态 + 清空筛选恢复
    handler(byAction(root, 'filter-completed'), 'onClick')()
    await settle()
    expect(sectionOf(root).props['data-state']).toBe('no-match')
    expect(root.content).toContain('没有匹配的章节')
    expect(rowsOf(root)).toHaveLength(0)

    handler(byAction(root, 'clear-filter'), 'onClick')()
    await settle()
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['plan-1', 'plan-2'])
})

it('首次加载失败（overview 为 null）：整屏错误 + 重试，不误发 refresh', async() => {
    const { root, emitted } = await mountBoard(null, { error: '后端没应答' })

    expect(sectionOf(root).props['data-state']).toBe('error')
    expect(root.content).toContain('统计失败：后端没应答')

    // 整屏状态下只有这一个重试入口
    const retries = allOf(root).filter(n => n.props['data-action'] === 'retry')
    expect(retries).toHaveLength(1)
    handler(retries[0]!, 'onClick')()
    expect(emitted.retry).toBe(1)
    expect(emitted.refresh).toBe(0)
})

it('首次加载在途（overview 为 null）：「正在统计…」，无重试入口', async() => {
    const { root } = await mountBoard(null, { loading: true })

    expect(sectionOf(root).props['data-state']).toBe('loading')
    expect(root.content).toContain('正在统计…')
    expect(allOf(root).some(n => n.props['data-action'] === 'retry')).toBe(false)
})

it('有旧数据时更新失败：旧数据横幅 + 重试（retry 而非 refresh），旧行仍在', async() => {
    const { root, emitted } = await mountBoard(acceptanceOverview(), { error: '重拉失败' })

    expect(root.content).toContain('更新失败，以下为旧数据：重拉失败')
    expect(rowOf(root, 'ch_01')).toBeDefined() // 旧数据还在

    const retries = allOf(root).filter(n => n.props['data-action'] === 'retry')
    expect(retries.length).toBeGreaterThanOrEqual(1)
    handler(retries[0]!, 'onClick')()
    expect(emitted.retry).toBe(1)
    expect(emitted.refresh).toBe(0)
})

it('stale / loading 小标记；刷新按钮发 refresh、在途时置灰', async() => {

    // 数据过期还没重拉：过期小标记
    const stale = await mountBoard(acceptanceOverview(), { stale: true })
    expect(stale.root.content).toContain('数据已变化，正在更新…')

    // 在途：轻量「正在更新」标记，刷新与重试置灰
    const loading = await mountBoard(acceptanceOverview(), { loading: true, error: '重拉失败' })
    expect(loading.root.content).toContain('正在更新…')
    expect(byAction(loading.root, 'refresh').props.disabled).toBe(true)
    const retries = allOf(loading.root).filter(n => n.props['data-action'] === 'retry')
    expect(retries.every(n => n.props.disabled === true)).toBe(true)

    // 空闲：刷新可用，点击发 refresh
    const idle = await mountBoard(acceptanceOverview())
    expect(byAction(idle.root, 'refresh').props.disabled).toBe(false)
    handler(byAction(idle.root, 'refresh'), 'onClick')()
    expect(idle.emitted.refresh).toBe(1)
    expect(idle.emitted.retry).toBe(0)
})

it('overview 为 null 且不在途、无错误：等待首次统计的空态', async() => {
    const { root } = await mountBoard(null)

    expect(sectionOf(root).props['data-state']).toBe('idle')
    expect(root.content).toContain('还没有统计数据')
})

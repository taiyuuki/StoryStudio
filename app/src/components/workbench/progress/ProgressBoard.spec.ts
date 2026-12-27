// @vitest-environment merge-test
// 写作进度看板 — 交互回归（Vue 自定义渲染器挂真实组件，宿主节点自己提供）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 环境生成客户端 render 函数，把
// ProgressBoard 挂到自带的宿主节点上，直接调用编译产物放在节点上的事件处理器
// 来模拟用户操作。钉住的行为：验收样例的概览数字与行序、未设目标 / 超出目标
// 的口径、状态筛选只动行不动概览数字、「继续写作」的目标场景选择（优先第一个
// 0 字场景，没有则最后一个）、虚拟计划章与 dangling 行只展开计划不发 enter、
// 正文 + 计划行两个动作各自独立、当前场景与草稿标注不动任何统计数字、卷折叠
// 与 aria 状态。
//
// 说明：宿主节点的写法参考 threadboard/ThreadBoard.mount.spec.ts 的极简
// HostNode（那份文件不归本目录所有，这里独立实现一份，不从它 import）。
import { createRenderer, h, nextTick } from 'vue'
import { expect, it, onTestFinished } from 'vitest'
import ProgressBoard from './ProgressBoard.vue'
import { acceptanceOverview, noTargetOverview, overTargetOverview } from './progress.fixture'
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
const rowsOf = (root: HostNode) => allOf(root).filter(n => 'data-chapter-key' in n.props)
const rowOf = (root: HostNode, key: string) => allOf(root).find(n => 'data-chapter-key' in n.props && n.props['data-chapter-key'] === key)!
const volumeHeadsOf = (root: HostNode) => allOf(root).filter(n => n.props['data-action'] === 'toggle-volume')
const byAction = (root: HostNode, action: string) => allOf(root).find(n => n.props['data-action'] === action)!

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag}（${String(node.props['data-action'] ?? node.props['data-chapter-key'] ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

/** 模拟真实事件冒泡：从 target 节点起沿父链逐层调用同名处理器，每层把
 *  currentTarget 换成当前节点（真实 DOM 语义）。用来钉住「行内按钮的按键
 *  冒泡不能被行容器劫持」这类行为 */
function bubble(node: HostNode, name: string, event: Record<string, unknown>): void {
    let cur: HostNode | null = node
    while (cur) {
        const fn = cur.props[name]
        if (typeof fn === 'function') (fn as (e: unknown) => void)({ ...event, currentTarget: cur })
        cur = cur.parent
    }
}

// ── 用例 ──────────────────────────────────────────────────

it('验收样例：两种指标并列、行序一致；默认只展开第一卷', async() => {
    const { root } = await mountBoard(acceptanceOverview())

    // 字数指标（第一指标）与计划指标（第二指标）都在，互不推断
    const text = root.content
    expect(text).toContain('已写 700 / 目标 1000 字')
    expect(text).toContain('70%')
    expect(text).toContain('剩余 300 字')
    expect(text).toContain('计划完成 1 / 3')
    expect(text).toContain('已完成 1 · 写作中 1 · 待写 1')

    // 状态筛选 chips 的数量按全部行计
    expect(text).toContain('全部 4')
    expect(text).toContain('待写 1')
    expect(text).toContain('写作中 1')
    expect(text).toContain('无计划 1')

    // 卷头：声明卷在前（卷名 + 章数 + 字数 + 占全书目标比例），未分卷殿后
    const heads = volumeHeadsOf(root)
    expect(heads.map(n => n.props['data-volume-key'])).toEqual(['v1', 'loose'])
    expect(text).toContain('卷一 · 风起')
    expect(text).toContain('未分卷')
    expect(text).toContain('2 章 · 600 字')
    expect(text).toContain('占 60%')

    // 默认只展开第一卷：卷一的两行可见，未分卷收起
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['ch_01', 'ch_02'])

    // 展开未分卷后行序与 fixture 一致：卷一两章 → 虚拟计划章 → 无计划的正文章
    handler(volumeHeadsOf(root)[1]!, 'onClick')()
    await settle()
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['ch_01', 'ch_02', 'plan-3', 'ch_03'])

    // 行内信息：阅读序、状态、单章目标比较、场景片段数
    expect(rowOf(root, 'ch_01').content).toContain('第 1 章')
    expect(rowOf(root, 'ch_01').content).toContain('已完成')
    expect(rowOf(root, 'ch_01').content).toContain('400 / 300')
    expect(rowOf(root, 'ch_01').content).toContain('超出 100 字')
    expect(rowOf(root, 'ch_01').content).toContain('2 场景 · 3 片段')
    expect(rowOf(root, 'ch_02').content).toContain('第 2 章')
    expect(rowOf(root, 'ch_02').content).toContain('200 / 300')
    expect(rowOf(root, 'ch_02').content).toContain('不足 100 字')
    expect(rowOf(root, 'plan-3').content).toContain('待写')
    expect(rowOf(root, 'plan-3').content).toContain('未动笔')
    expect(rowOf(root, 'ch_03').content).toContain('第 3 章')
    expect(rowOf(root, 'ch_03').content).toContain('无计划')
    expect(rowOf(root, 'ch_03').content).toContain('100 / 300')
    expect(rowOf(root, 'ch_03').content).toContain('不足 200 字')
})

it('未设目标：不出百分比与差额，只显示实际值并注明「未设目标」', async() => {
    const { root } = await mountBoard(noTargetOverview())
    const text = root.content

    expect(text).toContain('已写 700 字')
    expect(text).toContain('未设目标')
    expect(text).not.toContain('%')
    expect(text).not.toContain('剩余')
    expect(text).not.toContain('超出')

    // 单章目标也一并关闭：行内只显示实际字数
    expect(rowOf(root, 'ch_01').content).toContain('400 字')
    expect(rowOf(root, 'ch_01').content).not.toContain('/ 300')

    // 计划指标照常
    expect(text).toContain('计划完成 1 / 3')
})

it('超过目标：百分比真实、进度条封顶、差额为超出', async() => {
    const { root } = await mountBoard(overTargetOverview())
    const text = root.content

    expect(text).toContain('140%')
    expect(text).toContain('超出 200 字')
    expect(text).not.toContain('剩余')

    // 进度条封顶 100%（宽度样式），百分比带超出标记
    const fill = allOf(root).find(n => String(n.props.class ?? '').split(/\s+/)
        .includes('pw-bar-fill'))!
    expect((fill.props.style as { width: string }).width).toBe('100%')
    const percent = allOf(root).find(n => String(n.props.class ?? '').split(/\s+/)
        .includes('pw-percent'))!
    expect(String(percent.props.class).split(/\s+/)).toContain('is-over')
})

it('状态筛选：只动行与卷的可见性，概览数字不变；全部恢复', async() => {
    const { root, emitted } = await mountBoard(acceptanceOverview())

    // 写作中：只剩 ch_02；卷一在（有命中行），未分卷整卷隐藏
    handler(byAction(root, 'filter-writing'), 'onClick')()
    await settle()
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['ch_02'])
    expect(volumeHeadsOf(root).map(n => n.props['data-volume-key'])).toEqual(['v1'])
    expect(root.content).toContain('已写 700 / 目标 1000 字') // 概览数字不随筛选变

    // 无计划：只剩 ch_03；卷一没有命中行，整卷隐藏
    handler(byAction(root, 'filter-none'), 'onClick')()
    await settle()
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['ch_03'])
    expect(volumeHeadsOf(root).map(n => n.props['data-volume-key'])).toEqual(['loose'])

    // 已完成：只剩 ch_01
    handler(byAction(root, 'filter-completed'), 'onClick')()
    await settle()
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['ch_01'])

    // 全部恢复；筛选计数一直按全部行计，不随筛选变
    handler(byAction(root, 'filter-all'), 'onClick')()
    await settle()
    expect(root.content).toContain('全部 4')
    expect(root.content).toContain('写作中 1')
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['ch_01', 'ch_02']) // 未分卷回到默认收起
    expect(emitted.enter).toEqual([])
})

it('有正文的行：「继续写作」优先第一个 0 字场景，没有则最后一个；键盘 Enter / Space 等价', async() => {
    const { root, emitted } = await mountBoard(acceptanceOverview())

    // ch_02 只有一个场景 → 目标就是它；点行（便利）与点按钮都发 enter
    handler(rowOf(root, 'ch_02'), 'onClick')()
    await settle()
    expect(emitted.enter).toEqual(['sc_03'])
    const row = rowOf(root, 'ch_02')
    const titleBtn = descendants(row).find(n => n.props['data-action'] === 'row-enter')!
    expect(titleBtn.props['data-action']).toBe('row-enter')
    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(emitted.enter).toEqual(['sc_03', 'sc_03'])
    const continueBtn = descendants(row).find(n => n.props['data-action'] === 'continue')!
    expect(continueBtn.props['data-scene-id']).toBe('sc_03')
    handler(continueBtn, 'onClick')({ stopPropagation: () => {} })
    expect(emitted.enter).toEqual(['sc_03', 'sc_03', 'sc_03'])

    // 键盘：标题是原生按钮，Enter / Space 由浏览器合成 click——各触发一次同一动作
    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    expect(emitted.enter).toEqual(['sc_03', 'sc_03', 'sc_03', 'sc_03', 'sc_03'])
})

it('「继续写作」优先第一个 0 字场景（给 ch_01 造一个空场景验证）', async() => {
    const withEmpty = JSON.parse(JSON.stringify(acceptanceOverview())) as ProgressOverviewDto
    withEmpty.chapters[0]!.scenes.unshift({ id: 'sc_00', chapterId: 'ch_01', title: '空场景', fragmentCount: 0, wordCount: 0 })
    const { root, emitted } = await mountBoard(withEmpty)

    // 原本 ch_01 的目标是最后一个场景 sc_02；插入 0 字场景后改取 sc_00
    const row = rowOf(root, 'ch_01')
    handler(row, 'onClick')()
    await settle()
    expect(emitted.enter).toEqual(['sc_00'])
    const continueBtn = descendants(row).find(n => n.props['data-action'] === 'continue')!
    expect(continueBtn.props['data-scene-id']).toBe('sc_00')
})

it('虚拟计划章行：点击只展开计划详情，不发 enter；再点收起', async() => {
    const { root, emitted } = await mountBoard(acceptanceOverview())

    // 展开未分卷后点虚拟计划章行
    handler(volumeHeadsOf(root)[1]!, 'onClick')()
    await settle()
    const row = rowOf(root, 'plan-3')
    expect(row.props['data-has-body']).toBe('false')

    // 行主操作在标题主按钮上（无正文 = 展开计划），行容器点击是便利入口
    const titleBtn = descendants(row).find(n => n.props['data-action'] === 'row-plan')!
    expect(titleBtn.props['aria-expanded']).toBe(false)
    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(titleBtn.props['aria-expanded']).toBe(true)

    // 计划展开：summary 与 beats 可见；goal / hook / notes 为空不显示；没有 enter
    expect(emitted.enter).toEqual([])
    expect(row.content).toContain('设计阶段的章节，尚未建章')
    expect(row.content).toContain('初入青竹会')
    expect(row.content).toContain('遇到故人')
    expect(row.content).not.toContain('目标')

    // 再点标题收起；「计划」按钮的展开态同步
    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(row.content).not.toContain('初入青竹会')
    expect(emitted.enter).toEqual([])
    const toggle = descendants(row).find(n => n.props['data-action'] === 'toggle-plan')!
    expect(toggle.props['aria-expanded']).toBe(false)
})

it('既有正文又有计划：行点击是继续写作，「计划」按钮只展开计划、不发 enter', async() => {
    const { root, emitted } = await mountBoard(acceptanceOverview())
    const row = rowOf(root, 'ch_01')

    // 行点击：继续写作，计划不展开
    handler(row, 'onClick')()
    await settle()
    expect(emitted.enter).toEqual(['sc_02'])
    expect(row.content).not.toContain('雨夜叩门')

    // 「计划」按钮：只展开计划
    const planBtn = descendants(row).find(n => n.props['data-action'] === 'toggle-plan')!
    expect(planBtn.props['aria-expanded']).toBe(false)
    handler(planBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(planBtn.props['aria-expanded']).toBe(true)
    expect(row.content).toContain('引出旧信与神秘来客')
    expect(row.content).toContain('雨夜叩门')
    expect(row.content).toContain('信纸上的落款是三年前死去的人')
    expect(emitted.enter).toEqual(['sc_02']) // 没有新增

    // 展开状态下行点击仍是继续写作；两个动作都能独立到达
    handler(row, 'onClick')()
    await settle()
    expect(emitted.enter).toEqual(['sc_02', 'sc_02'])
})

it('行内按钮按 Enter / Space：keydown 冒泡不触发行激活、不吞按钮点击（返修回归）', async() => {
    const { root, emitted } = await mountBoard(acceptanceOverview())
    const row = rowOf(root, 'ch_01')
    const planBtn = descendants(row).find(n => n.props['data-action'] === 'toggle-plan')!
    const continueBtn = descendants(row).find(n => n.props['data-action'] === 'continue')!
    const titleBtn = descendants(row).find(n => n.props['data-action'] === 'row-enter')!
    const prevented: string[] = []
    const noPrevent = (tag: string) => () => { prevented.push(tag) }

    // 聚焦「计划」按 Enter / Space：keydown 沿按钮 → 行容器冒泡，谁都不处理、
    // 不 preventDefault（不吞按钮的原生 click 合成），也不发 enter
    bubble(planBtn, 'onKeydown', { key: 'Enter', target: planBtn, preventDefault: noPrevent('plan-Enter') })
    bubble(planBtn, 'onKeydown', { key: ' ', target: planBtn, preventDefault: noPrevent('plan-Space') })
    await settle()
    expect(emitted.enter).toEqual([])
    expect(planBtn.props['aria-expanded']).toBe(false)
    expect(prevented).toEqual([])

    // 浏览器随后合成 click：只切换计划
    handler(planBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(planBtn.props['aria-expanded']).toBe(true)
    expect(emitted.enter).toEqual([])

    // 聚焦「继续写作」按 Enter：keydown 冒泡无效果；合成 click 恰好发一次 enter
    bubble(continueBtn, 'onKeydown', { key: 'Enter', target: continueBtn, preventDefault: noPrevent('continue-Enter') })
    bubble(continueBtn, 'onKeydown', { key: ' ', target: continueBtn, preventDefault: noPrevent('continue-Space') })
    handler(continueBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(emitted.enter).toEqual(['sc_02'])
    expect(prevented).toEqual([])

    // 聚焦标题主按钮按 Enter / Space（原生合成 click）：恰好发一次 enter、计划不动
    handler(titleBtn, 'onClick')({ stopPropagation: () => {} })
    await settle()
    expect(emitted.enter).toEqual(['sc_02', 'sc_02'])
    expect(planBtn.props['aria-expanded']).toBe(true)
})

it('当前场景行带「正在写」与 aria-current；草稿字数只是标注，不动统计数字', async() => {
    const { root } = await mountBoard(acceptanceOverview(), { currentSceneId: 'sc_03', draftWords: 42 })
    const text = root.content

    // 行内标注
    const currentRow = rowOf(root, 'ch_02')
    expect(currentRow.props['aria-current']).toBe('true')
    expect(currentRow.content).toContain('正在写')
    expect(currentRow.content).toContain('草稿 42 字 · 未保存')
    expect(rowOf(root, 'ch_01').props['aria-current']).toBeUndefined()

    // 草稿绝不计入任何已保存字数、不影响百分比
    expect(text).toContain('已写 700 / 目标 1000 字')
    expect(text).toContain('70%')
    expect(text).not.toContain('742')
})

it('草稿标注只在「当前场景 + 有草稿」时出现', async() => {
    const withScene = await mountBoard(acceptanceOverview(), { currentSceneId: 'sc_03' })
    expect(withScene.root.content).not.toContain('草稿')

    // 没有当前场景：即便有草稿字数也无从标注
    const noScene = await mountBoard(acceptanceOverview(), { draftWords: 42 })
    expect(noScene.root.content).not.toContain('草稿')
})

it('卷折叠：aria-expanded 跟随，手动收起默认展开的卷', async() => {
    const { root } = await mountBoard(acceptanceOverview())
    const heads = volumeHeadsOf(root)
    expect(heads[0]!.props['aria-expanded']).toBe(true)
    expect(heads[1]!.props['aria-expanded']).toBe(false)

    // 收起卷一，展开未分卷
    handler(heads[0]!, 'onClick')()
    handler(heads[1]!, 'onClick')()
    await settle()
    expect(heads[0]!.props['aria-expanded']).toBe(false)
    expect(heads[1]!.props['aria-expanded']).toBe(true)
    expect(rowsOf(root).map(n => n.props['data-chapter-key'])).toEqual(['plan-3', 'ch_03'])
})

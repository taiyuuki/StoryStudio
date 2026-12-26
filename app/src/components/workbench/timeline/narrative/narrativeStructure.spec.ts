// @vitest-environment merge-test
// 叙事结构视图 — 派生函数纯断言 + 自定义渲染器挂真实组件
//
// 派生逻辑（章节 / 场景 / 三态 / 计数 / 文案 / 行高估算）直接对纯函数断言；渲染与
// 交互沿用 FragmentConflictMerge.spec 的做法：Vitest 跑在 Node，用 Vue 渲染器挂
// 真实组件，只替代宿主节点。虚拟列表要读滚动容器的视口高度，宿主节点给一个定高
// 视口（没有布局，行高量测在这里是空操作）。
//
// 验证边界：不猜叙事功能类别、不改写原文；场景按阅读顺序而不是故事时间；
// 进入正文只用场景 ID、只发一次；展开 / 收起不触发进入；只看未填；空章 /
// 场景全被筛掉 / 未填三种情况分得开；长篇下派生只扫一遍、挂载行数有上界。
import { createRenderer, h, nextTick, shallowReactive } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'
import NarrativeStructure from './NarrativeStructure.vue'
import { BEATS, all, book, chapter, chapterIdsOf, dated, sc, storyGroups } from './narrative.fixture'
import {
    CLAMP_LINES,
    chapterNote,
    countLines,
    deriveNarrativeStructure,
    estimateRowHeight,
    hasNarrativeFunction,
    narrativeEmptyState,
    narrativeRows,
    sceneOrdinal,
} from './narrativeStructure'
import type { TimelineChapterDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

// ── 自定义渲染器：挂真实组件，宿主节点由用例提供 ───────────────
const VIEWPORT_H = 600

class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    handlers: Record<string, EventListener> = {}

    // 虚拟列表要读滚动容器的视口高度与滚动位置；没有布局，给一个定高视口
    clientHeight = VIEWPORT_H
    scrollTop = 0
    offsetHeight = 0
    offsetWidth = 0

    constructor(public tag: string, public text = '') {
        super()
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    *walk(): Generator<HostNode> {
        yield this
        for (const child of this.children) yield* child.walk()
    }

    // 行高量测靠它们找节点；没有布局时让量测查不到任何东西
    querySelectorAll(): HostNode[] {
        return []
    }

    closest(): null {
        return null
    }
}

const renderer = createRenderer<HostNode, HostNode>({
    createElement: tag => new HostNode(tag),
    createText:    text => new HostNode('#text', text),
    createComment: () => new HostNode('#comment'),
    setText(node, text) {
        node.text = text
    },
    setElementText(node, text) {
        node.text = text
        node.children = []
    },
    patchProp(node, key, _prev, next) {
        if (key.startsWith('on')) {
            const old = node.handlers[key]
            if (old) node.removeEventListener(key.slice(2).toLowerCase(), old)
            if (typeof next === 'function') {
                node.addEventListener(key.slice(2).toLowerCase(), next as EventListener)
                node.handlers[key] = next as EventListener
            }
            else {
                delete node.handlers[key]
            }
        }

        // 布尔属性照浏览器的样子落成字符串（aria-pressed="false"），其余原样记下
        node.props[key] = typeof next === 'boolean' ? String(next) : next
    },
    parentNode: node => node.parent,
    nextSibling(node) {
        const nodes = node.parent?.children ?? []

        return nodes[nodes.indexOf(node) + 1] ?? null
    },
    insert(node, parent, anchor) {
        if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1)
        node.parent = parent
        const nodes = parent.children
        nodes.splice(anchor ? nodes.indexOf(anchor) : nodes.length, 0, node)
    },
    remove(node) {
        const nodes = node.parent?.children ?? []
        nodes.splice(nodes.indexOf(node), 1)
        node.parent = null
    },
})

async function settle(): Promise<void> {
    for (let i = 0; i < 3; i++) await nextTick()
}

/** 模拟浏览器派发一个会冒泡的 click：鼠标点击与键盘（Enter / 空格）激活按钮派发的是
 *  同一种事件、走同一个处理函数，所以「键盘触发时也不冒泡」在这里一并验证 */
async function fire(node: HostNode): Promise<void> {
    const event = new Event('click', { bubbles: true, cancelable: true })
    for (let cur: HostNode | null = node; cur; cur = cur.parent) {
        cur.dispatchEvent(event)
        if (event.cancelBubble) break
    }
    await settle()
}

/** 挂载组件；三个 props 放进浅响应式对象，用例里可以改筛选 / 换数据 */
async function mount(
    overview: TimelineOverviewDto,
    visibleIndices: readonly number[] = all(overview),
    chapterIds: readonly string[] = chapterIdsOf(overview),
) {
    const onEnter = vi.fn()
    const state = shallowReactive({ overview, visibleIndices, chapterIds })
    const root = new HostNode('root')
    const app = renderer.createApp({
        render: () => h(NarrativeStructure, {
            overview:       state.overview,
            visibleIndices: state.visibleIndices,
            chapterIds:     state.chapterIds,
            onEnter,
        }),
    })
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()

    return { root, state, onEnter }
}

function query(root: HostNode, pred: (n: HostNode) => boolean): HostNode[] {
    return [...root.walk()].filter(pred)
}

/** 已挂载的虚拟列表行键（按 DOM 顺序） */
const rowKeys = (root: HostNode) =>
    query(root, n => n.props['data-row-key'] != null).map(n => String(n.props['data-row-key']))
const chapterEls = (root: HostNode) => query(root, n => n.props['data-chapter-state'] != null)
const sceneEls = (root: HostNode) => query(root, n => n.tag === 'article' && n.props['data-scene-id'] != null)
const sceneIds = (root: HostNode) => sceneEls(root).map(n => String(n.props['data-scene-id']))
const chapterStates = (root: HostNode) => chapterEls(root).map(n => String(n.props['data-chapter-state']))
const actionEls = (root: HostNode, action: string) =>
    query(root, n => n.tag === 'button' && n.props['data-action'] === action)
const barEl = (root: HostNode) => query(root, n => n.props.role === 'group')[0]
const emptyEl = (root: HostNode) => query(root, n => n.props['data-state'] === 'empty')[0]

/** 场景行上的章内序号（带圈数字） */
const ordinalOf = (scene: HostNode) => query(scene, n => n.props.class === 'ns-ordinal')[0]?.content

function sceneEl(root: HostNode, id: string): HostNode {
    const el = sceneEls(root).find(n => n.props['data-scene-id'] === id)
    expect(el, `场景 ${id} 应已渲染`).toBeDefined()

    return el!
}

/** 叙事功能原文元素 */
function fnEl(root: HostNode, id: string): HostNode {
    const el = query(sceneEl(root, id), n => n.props['data-field'] === 'function')[0]
    expect(el, `场景 ${id} 应渲染叙事功能原文`).toBeDefined()

    return el!
}

function scrollContainer(root: HostNode): HostNode {
    const el = query(root, n => typeof n.handlers.onScroll === 'function')[0]
    expect(el, '应找到虚拟列表的滚动容器').toBeDefined()

    return el!
}

async function scrollTo(root: HostNode, top: number): Promise<void> {
    const el = scrollContainer(root)
    el.scrollTop = top
    el.handlers.onScroll(new Event('scroll'))
    await settle()
}

/** 把视口调高：默认 600px 只渲染头几十行，要断言到末尾的场景得让窗口装得下 */
async function resizeViewport(root: HostNode, height: number): Promise<void> {
    const el = scrollContainer(root)
    el.clientHeight = height
    el.handlers.onScroll(new Event('scroll'))
    await settle()
}

/** 数组的读取计数：每个下标被读了多少次——「只扫一遍」用这把尺子量 */
function spyArray<T>(arr: T[]) {
    const reads = new Map<number, number>()
    const wrapped = new Proxy(arr, {
        get(target, key) {
            if (typeof key === 'string' && Number.isInteger(Number(key))) {
                reads.set(Number(key), (reads.get(Number(key)) ?? 0) + 1)
            }

            return Reflect.get(target, key)
        },
    })

    return {
        wrapped,
        reset:      () => reads.clear(),
        maxReads:   () => Math.max(0, ...reads.values()),
        totalReads: () => [...reads.values()].reduce((sum, n) => sum + n, 0),
    }
}

// ── 派生：顺序与编号 ─────────────────────────────────────────
it('一章多个场景：按阅读顺序升序，章内序号用索引给的序号（筛选后不变号）', () => {
    const ov = book({
        chapters: [chapter('c1', '渡口')],
        scenes:   [sc('s1', 'c1', '开场'), sc('s2', 'c1', '相遇'), sc('s3', 'c1', '交底')],
    })
    const { chapters } = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(chapters).toHaveLength(1)
    expect(chapters[0].scenes.map(s => [s.id, s.readingIndex, s.sceneNo])).toEqual([
        ['s1', 0, 1],
        ['s2', 1, 2],
        ['s3', 2, 3],
    ])

    // 命中下标乱着给、只命中两头：顺序仍按阅读序，序号还是 1 和 3（不拿筛选后的位置冒充）
    const part = deriveNarrativeStructure(ov, [2, 0], ['c1'])
    expect(part.chapters[0].scenes.map(s => [s.id, s.sceneNo])).toEqual([['s1', 1], ['s3', 3]])
})

it('章节按 overview.chapters 的阅读顺序排；chapterIds 只给部分章时只显示这些章', async() => {
    const ov = book({
        volumes: [[1, '卷一'], [2, '卷二']],

        // 阅读序故意与卷号 / 标题里的数字不一致：第二卷的章排在中间
        chapters: [chapter('c_a', '十', 2), chapter('c_b', '一', 1), chapter('c_c', '二', 1)],
        scenes:   [sc('s1', 'c_a', 'a'), sc('s2', 'c_b', 'b'), sc('s3', 'c_c', 'c')],
    })
    const full = deriveNarrativeStructure(ov, all(ov), chapterIdsOf(ov))
    expect(full.chapters.map(c => [c.id, c.no, c.title, c.volumeName])).toEqual([
        ['c_a', 1, '十', '卷二'],
        ['c_b', 2, '一', '卷一'],
        ['c_c', 3, '二', '卷一'],
    ])

    // 只给 c_c 与 c_a（顺序乱给、夹着不存在的 ID、重复给）：显示顺序仍跟 chapters
    const part = deriveNarrativeStructure(ov, all(ov), ['c_c', 'nope', 'c_a', 'c_a'])
    expect(part.chapters.map(c => c.id)).toEqual(['c_a', 'c_c'])
    expect(part.totals).toMatchObject({ visibleChapters: 2, listedChapters: 2, scenes: 2 })

    // 未分卷的章没有卷名
    const novol = deriveNarrativeStructure(
        book({ chapters: [chapter('c1', '一')], scenes: [sc('s1', 'c1', 'a')] }),
        [0],
        ['c1'],
    )
    expect(novol.chapters[0].volumeName).toBeNull()

    // 渲染：只有这些章，顺序照 chapters
    const { root } = await mount(ov, all(ov), ['c_c', 'nope', 'c_a'])
    expect(chapterEls(root).map(n => n.props['data-chapter-id'])).toEqual(['c_a', 'c_c'])
    expect(sceneIds(root)).toEqual(['s1', 's3'])

    // 章内序号是「本章第几场」：c_c 的第一场是 ①，不是全书的第 3 场
    expect(sceneEls(root).map(ordinalOf)).toEqual(['①', '①'])
})

it('章内序号：1—20 用带圈数字，之后是「21.」；渲染时落在场景行上', async() => {
    expect([1, 2, 3, 20, 21, 105].map(sceneOrdinal)).toEqual(['①', '②', '③', '⑳', '21.', '105.'])
    expect([0, -1, Number.NaN, 1.5].map(sceneOrdinal)).toEqual(['', '', '', ''])

    const scenes = Array.from({ length: 22 }, (_, i) => sc(`s${i + 1}`, 'c1', '功能'))
    const { root } = await mount(book({ chapters: [chapter('c1', '一')], scenes }))
    await resizeViewport(root, 3000)
    const ordinals = sceneEls(root).map(ordinalOf)
    expect(ordinals).toHaveLength(22)
    expect(ordinals.slice(0, 3)).toEqual(['①', '②', '③'])
    expect(ordinals.slice(18)).toEqual(['⑲', '⑳', '21.', '22.'])
})

// ── 派生：已填 / 未填 ─────────────────────────────────────────
it('null / 空串 / 纯空白都算未填；任何有字的内容（含自定义写法）都算已填', () => {
    expect([null, undefined, '', '   ', '\n\t', ' \t\r\n ', '\u3000'].map(f => hasNarrativeFunction(f)))
        .toEqual([false, false, false, false, false, false, false])
    expect(['铺垫', '铺垫 ', '承上启下：压一层悬念\n再转场', 'TODO', '无', '-', '①'].map(f => hasNarrativeFunction(f)))
        .toEqual([true, true, true, true, true, true, true])

    const ov = book({
        chapters: [chapter('c1', '一')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c1', '   '), sc('s3', 'c1', null), sc('s4', 'c1', '\n\t')],
    })
    const { chapters, totals } = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(chapters[0].scenes.map(s => [s.id, s.filled, s.func])).toEqual([
        ['s1', true, '铺垫'],
        ['s2', false, ''],
        ['s3', false, ''],
        ['s4', false, ''],
    ])
    expect(totals).toMatchObject({ visibleChapters: 1, listedChapters: 1, filteredChapters: 0, scenes: 4, filled: 1, blank: 3 })
})

it('自定义内容原样展示：不被归类、不被改写，场景行里除了标题和原文没有别的东西', async() => {
    const custom = [
        '承上启下：把上一场的悬念压一层，再借雨声转场',
        'TODO：这场先占位',
        '无',
        '<b>不是标签</b> & 原样',
        '第一拍\n第二拍',
    ]
    const ov = book({
        chapters: [chapter('c1', '一')],
        scenes:   custom.map((fn, i) => sc(`s${i}`, 'c1', fn, { title: `场景 ${i}` })),
    })
    const { chapters } = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(chapters[0].scenes.map(s => s.func)).toEqual(custom)

    // 没有任何类别标签字段：派生结果里只有原文本身
    expect(Object.keys(chapters[0].scenes[0]).sort()).toEqual([
        'chapterId',
        'filled',
        'func',
        'id',
        'key',
        'lines',
        'readingIndex',
        'sceneNo',
        'textLines',
        'title',
    ])

    const { root } = await mount(ov)
    custom.forEach((fn, i) => {
        expect(fnEl(root, `s${i}`).text, `场景 s${i} 的原文`).toBe(fn)

        // 行里只有：章内序号 + 标题 + 原文（超过收起行数时多一个「展开」）
        const toggle = countLines(fn) > CLAMP_LINES ? '展开' : ''
        expect(sceneEl(root, `s${i}`).content, `场景 s${i} 的整行`).toBe(`${sceneOrdinal(i + 1)}场景 ${i}${fn}${toggle}`)
    })
})

// ── 长文本 ────────────────────────────────────────────────────
it('长文本默认收起；展开后完整原文逐字保留（含换行与行首空格），再点收起', async() => {
    expect(countLines(BEATS)).toBe(5)
    const ov = book({ chapters: [chapter('c1', '一')], scenes: [sc('s1', 'c1', BEATS, { title: '雨夜' })] })
    const { chapters } = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(chapters[0].scenes[0]).toMatchObject({ func: BEATS, lines: 5, filled: true })

    const { root, onEnter } = await mount(ov)
    const fn = () => fnEl(root, 's1')
    const toggle = () => actionEls(root, 'toggle')[0]

    // 收起：原文元素只有 CSS 截断，DOM 里是完整的
    expect(fn().text).toBe(BEATS)
    expect(fn().props.class).toContain('is-clamped')
    expect(fn().props.title).toBeUndefined()
    expect(fn().props['aria-label']).toBeUndefined()
    expect(toggle().content).toBe('展开')
    expect(toggle().props['aria-expanded']).toBe('false')

    await fire(toggle())
    expect(fn().text).toBe(BEATS)
    expect(fn().props.class).not.toContain('is-clamped')
    expect(toggle().content).toBe('收起')
    expect(toggle().props['aria-expanded']).toBe('true')
    expect(sceneEl(root, 's1').props.class).toContain('is-expanded')

    await fire(toggle())
    expect(fn().text).toBe(BEATS)
    expect(fn().props.class).toContain('is-clamped')
    expect(toggle().content).toBe('展开')
    expect(onEnter).not.toHaveBeenCalled()
})

it('显式行数不超过收起行数的文本没有「展开」按钮：短文本、两行文本、没有换行的单段长文', async() => {
    const single = '长'.repeat(400)
    const ov = book({
        chapters: [chapter('c1', '一')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c1', '第一拍\n第二拍'), sc('s3', 'c1', single)],
    })
    const { chapters } = deriveNarrativeStructure(ov, all(ov), ['c1'])

    // 单段长文：显式只有 1 行，连自动折行估出来是 10 行
    expect(chapters[0].scenes.map(s => [s.lines, s.textLines])).toEqual([[1, 1], [2, 2], [1, 10]])

    // 这里没有布局，ResizeObserver 的实测跑不了：不看宽度就确定会被截断的（显式超过收起行数）
    // 才出按钮。真窗口里单段长文折成 4 行以上时，由 measureRendered 量出来再补上按钮
    const { root } = await mount(ov)
    expect(actionEls(root, 'toggle')).toHaveLength(0)
    expect(fnEl(root, 's2').text).toBe('第一拍\n第二拍')
    expect(fnEl(root, 's3').text).toBe(single)
    expect(fnEl(root, 's3').props.class).toContain('is-clamped')
})

// ── 主管验收样例 ──────────────────────────────────────────────
it('验收样例：第一章 S1（铺垫）/ S2（只有空格），第二章 S3，第三章空章', async() => {
    const ov = book({
        chapters: [chapter('c1', '第一章'), chapter('c2', '第二章'), chapter('c3', '第三章')],
        scenes:   [sc('S1', 'c1', '铺垫'), sc('S2', 'c1', '   '), sc('S3', 'c2', '转折')],
    })
    const ids = chapterIdsOf(ov)

    // 全部可见：未填的只有 S2；S1 已填；第三章是空章
    const { chapters, totals } = deriveNarrativeStructure(ov, all(ov), ids)
    expect(chapters.flatMap(c => c.scenes).filter(s => !s.filled)
        .map(s => s.id)).toEqual(['S2'])
    expect(chapters.map(c => [c.state, c.filled, c.blank, c.scenes.map(s => s.id)])).toEqual([
        ['visible', 1, 1, ['S1', 'S2']],
        ['visible', 1, 0, ['S3']],
        ['empty', 0, 0, []],
    ])
    expect(totals).toMatchObject({ visibleChapters: 2, listedChapters: 3, filteredChapters: 0, scenes: 3, filled: 2, blank: 1 })

    const whole = await mount(ov)
    expect(chapterStates(whole.root)).toEqual(['visible', 'visible', 'empty'])
    expect(sceneEls(whole.root).map(n => [n.props['data-scene-id'], n.props['data-filled']])).toEqual([
        ['S1', 'true'],
        ['S2', 'false'],
        ['S3', 'true'],
    ])
    expect(sceneEl(whole.root, 'S1').content).toContain('铺垫')
    expect(sceneEl(whole.root, 'S2').content).toContain('未填写叙事功能')
    expect(chapterEls(whole.root)[0].content).toContain('已填 1 · 未填 1')
    expect(chapterEls(whole.root)[2].content).toContain('空章（本章还没有场景）')

    // visibleIndices 只含 S2：第一章只剩 S2（未填），第二章标明场景全被筛掉
    const only = await mount(ov, [1], ids)
    expect(chapterStates(only.root)).toEqual(['visible', 'filtered', 'empty'])
    expect(sceneIds(only.root)).toEqual(['S2'])
    const [c1, c2] = chapterEls(only.root)
    expect(c1.content).toContain('已填 0 · 未填 1')
    expect(c2.content).toContain('本章场景都被筛掉了')
})

// ── 筛选与三态 ────────────────────────────────────────────────
it('筛选只命中部分场景：序列与已填 / 未填随之变化；空章、场景全被筛掉、未填三种情况分得开', async() => {
    const ov = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二'), chapter('c3', '三')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c1', null), sc('s3', 'c2', '转折')],
    })
    const { root, state } = await mount(ov)
    expect(chapterStates(root)).toEqual(['visible', 'visible', 'empty'])
    expect(barEl(root).content).toContain('2 章3 个场景已填 2未填 1')
    expect(sceneIds(root)).toEqual(['s1', 's2', 's3'])
    expect(sceneEls(root).map(ordinalOf)).toEqual(['①', '②', '①'])

    // 只命中 s2：c1 只剩 s2（未填），c2 的场景全被筛掉，c3 还是空章
    state.visibleIndices = [1]
    await settle()
    expect(chapterStates(root)).toEqual(['visible', 'filtered', 'empty'])
    expect(sceneIds(root)).toEqual(['s2'])
    const [c1, c2, c3] = chapterEls(root)
    expect(c1.content).toContain('已填 0 · 未填 1')
    expect(c2.content).toContain('本章场景都被筛掉了（共 1 个）')
    expect(c3.content).toContain('空章（本章还没有场景）')

    // 被筛掉和空章都不算「未填」：汇总里未填只有 s2
    expect(barEl(root).content).toContain('1 章1 个场景已填 0未填 1')
    expect(sceneEls(root)[0].props['data-filled']).toBe('false')

    // 章节范围也收窄到 c2 / c3（顺序乱给）：这时一个场景都不剩 → 筛选无结果
    state.chapterIds = ['c3', 'c2']
    await settle()
    expect(emptyEl(root).props['data-empty-reason']).toBe('no-match')
    expect(rowKeys(root)).toEqual([])

    state.visibleIndices = [2]
    await settle()
    expect(rowKeys(root)).toEqual(['ch:c2', 'sc:s3', 'ch:c3'])
    expect(chapterEls(root).map(n => n.props['data-chapter-id'])).toEqual(['c2', 'c3'])
})

it('越界 / 重复的命中下标忽略；章节表里没有的场景不归入任何章', () => {
    const ov = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二')],
        scenes:   [sc('s1', 'c1', 'a'), sc('s2', 'c1', 'b'), sc('s3', 'c2', 'c')],
    })
    const { chapters, totals } = deriveNarrativeStructure(ov, [0, 99, -1, 0.5, 0, 2], chapterIdsOf(ov))
    expect(chapters.map(c => [c.state, c.scenes.map(s => s.id)])).toEqual([
        ['visible', ['s1']],
        ['visible', ['s3']],
    ])
    expect(totals).toMatchObject({ scenes: 2, filled: 2, blank: 0 })

    // 父组件的章节范围与命中集合不一致：不在 chapterIds 里的章，它的场景不显示也不计数
    const narrow = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(narrow.chapters.map(c => c.id)).toEqual(['c1'])
    expect(narrow.totals.scenes).toBe(2)

    // 章节表里没有的章：场景无处可挂，丢弃而不是报错
    const orphan = book({ chapters: [chapter('c1', '一')], scenes: [sc('s1', 'c1', 'a'), sc('s9', 'c_none', 'z')] })
    expect(deriveNarrativeStructure(orphan, all(orphan), chapterIdsOf(orphan)).totals.scenes).toBe(1)
})

it('整屏空态的原因：全书没有场景 / 筛选无结果 / 只看未填但全都填了', async() => {
    const noScenes = await mount(book({ chapters: [chapter('c1', '一')], scenes: [] }))
    expect(emptyEl(noScenes.root).props['data-empty-reason']).toBe('no-scenes')
    expect(emptyEl(noScenes.root).content).toContain('这本书还没有场景')
    expect(emptyEl(noScenes.root).content).not.toContain('没有符合条件')

    const ov = book({ chapters: [chapter('c1', '一')], scenes: [sc('s1', 'c1', '铺垫')] })
    const noMatch = await mount(ov, [], ['c1'])
    expect(emptyEl(noMatch.root).props['data-empty-reason']).toBe('no-match')
    expect(emptyEl(noMatch.root).content).toContain('没有符合条件的场景')
    expect(emptyEl(noMatch.root).content).not.toContain('这本书还没有场景')

    // 筛选无结果时开「只看未填」：仍然说「没有符合条件的场景」——场景全被筛掉不等于都填了
    await fire(actionEls(noMatch.root, 'only-blank')[0])
    expect(emptyEl(noMatch.root).props['data-empty-reason']).toBe('no-match')
    expect(emptyEl(noMatch.root).content).not.toContain('可见场景都已填写叙事功能')

    // 纯函数口径一致
    const structure = deriveNarrativeStructure(ov, [], ['c1'])
    expect(narrativeEmptyState(ov, structure, false)).toBe('no-match')
    expect(narrativeEmptyState(ov, structure, true)).toBe('no-match')
    const emptyBook = book({ chapters: [chapter('c1', '一')], scenes: [] })
    expect(narrativeEmptyState(emptyBook, deriveNarrativeStructure(emptyBook, [], ['c1']), false)).toBe('no-scenes')
})

it('没有标题、或标题只有空白，都显示「未命名场景」；有字的标题照原样', async() => {
    const ov = book({
        chapters: [chapter('c1', '一')],
        scenes:   [
            sc('s1', 'c1', 'a', { title: null }),
            sc('s2', 'c1', 'b', { title: ' \t ' }),
            sc('s3', 'c1', 'c', { title: '渡口 ' }),
        ],
    })
    const { chapters } = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(chapters[0].scenes.map(s => s.title)).toEqual(['未命名场景', '未命名场景', '渡口 '])

    const { root } = await mount(ov)
    expect(sceneEls(root).map(n => n.content)).toEqual(['①未命名场景a', '②未命名场景b', '③渡口 c'])
})

// ── 阅读顺序 vs 故事时间 ──────────────────────────────────────
it('故事时间与阅读顺序不一致（倒叙 / 插叙）：仍按 readingIndex 排，不按故事时间', async() => {

    // 阅读序 s1 → s2 → s3；故事时间绕着走：s1 在 200、s2 推进到 300、s3 倒回 100（插叙）。
    // 这样无论按故事时间正排还是倒排，都跟阅读顺序对不上。story 分组按故事时间（升序）给
    const ov = book({
        chapters: [chapter('c1', '一')],
        scenes:   [
            sc('s1', 'c1', 'a', { time: dated(200) }),
            sc('s2', 'c1', 'b', { time: dated(300) }),
            sc('s3', 'c1', 'c', { time: dated(100), flashback: true }),
        ],
    })
    ov.story = storyGroups([[100, [2]], [200, [0]], [300, [1]]])

    const { chapters } = deriveNarrativeStructure(ov, all(ov), ['c1'])
    expect(chapters[0].scenes.map(s => [s.id, s.readingIndex])).toEqual([['s1', 0], ['s2', 1], ['s3', 2]])

    const { root } = await mount(ov)
    expect(rowKeys(root)).toEqual(['ch:c1', 'sc:s1', 'sc:s2', 'sc:s3'])
})

// ── 进入正文与展开的隔离 ──────────────────────────────────────
it('点击场景标题只发出一次 enter，参数是该场景的 id；展开 / 收起绝不触发 enter', async() => {
    const ov = book({
        chapters: [chapter('c1', '渡口')],
        scenes:   [
            sc('s1', 'c1', BEATS, { title: '雨夜' }),
            sc('s2', 'c1', '铺垫', { title: '相遇' }),
            sc('s3', 'c1', null),
        ],
    })
    const { root, onEnter } = await mount(ov)

    // 进入按钮是原生 button（可 Tab、Enter / 空格由浏览器触发 click），带场景 ID
    const enter = actionEls(root, 'enter')
    expect(enter.map(b => [b.props['data-scene-id'], b.props.disabled, b.props.tabindex])).toEqual([
        ['s1', undefined, undefined],
        ['s2', undefined, undefined],
        ['s3', undefined, undefined],
    ])
    expect(enter[1].content).toBe('相遇')
    expect(enter[2].content).toBe('未命名场景未填写叙事功能')

    // 点第二个场景：只发一次，参数是 s2 的 id
    await fire(enter[1])
    expect(onEnter).toHaveBeenCalledTimes(1)
    expect(onEnter).toHaveBeenCalledWith('s2')

    // 展开 / 收起按钮没有场景 ID 入口，也不冒泡到行上
    const toggles = actionEls(root, 'toggle')
    expect(toggles).toHaveLength(1)
    expect(toggles[0].props['data-scene-id']).toBeUndefined()
    const row = sceneEl(root, 's1')
    const reached = vi.fn()
    row.addEventListener('click', reached)

    // 对照：点在行内不拦截冒泡的元素上，事件确实会冒到行
    await fire(query(row, n => n.props.class === 'ns-ordinal')[0])
    expect(reached).toHaveBeenCalledTimes(1)

    // 展开：冒泡在按钮上就被拦住，也不进正文
    await fire(toggles[0])
    expect(actionEls(root, 'toggle')[0].content).toBe('收起')
    expect(reached).toHaveBeenCalledTimes(1)
    expect(onEnter).toHaveBeenCalledTimes(1)

    // 收起同理；然后点进入按钮：第二次 enter，参数是 s1 的 id
    await fire(toggles[0])
    expect(actionEls(root, 'toggle')[0].content).toBe('展开')
    expect(onEnter).toHaveBeenCalledTimes(1)
    await fire(enter[0])
    expect(onEnter).toHaveBeenCalledTimes(2)
    expect(onEnter).toHaveBeenLastCalledWith('s1')
})

// ── 只看未填 ──────────────────────────────────────────────────
it('「只看未填」：只列未填的场景，章节头与计数不变；全部已填时给明确空态', async() => {
    const ov = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二'), chapter('c3', '三')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c1', ' '), sc('s3', 'c2', '转折'), sc('s4', 'c2', '高潮')],
    })
    const { root } = await mount(ov)
    const toggleOnly = () => actionEls(root, 'only-blank')[0]
    expect(toggleOnly().content).toContain('只看未填')
    expect(toggleOnly().props['aria-pressed']).toBe('false')
    expect(sceneIds(root)).toEqual(['s1', 's2', 's3', 's4'])

    await fire(toggleOnly())
    expect(toggleOnly().props['aria-pressed']).toBe('true')
    expect(sceneIds(root)).toEqual(['s2'])
    const [c1, c2, c3] = chapterEls(root)

    // 计数说的是「可见场景」：不因为只列未填而变
    expect(c1.content).toContain('已填 1 · 未填 1')
    expect(c2.content).toContain('已填 2 · 未填 0')
    expect(c2.content).toContain('本章可见场景都已填写叙事功能')
    expect(c3.content).toContain('空章（本章还没有场景）')
    expect(barEl(root).content).toContain('2 章4 个场景已填 3未填 1')

    await fire(toggleOnly())
    expect(toggleOnly().props['aria-pressed']).toBe('false')
    expect(sceneIds(root)).toEqual(['s1', 's2', 's3', 's4'])

    // 没有任何未填：明确空态，被筛掉的章交代原因
    const allFilled = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c2', '转折')],
    })
    const second = await mount(allFilled, [0])
    await fire(actionEls(second.root, 'only-blank')[0])
    const block = emptyEl(second.root)
    expect(block.props['data-empty-reason']).toBe('all-filled')
    expect(block.content).toContain('可见场景都已填写叙事功能')
    expect(block.content).toContain('另有 1 章的场景被当前筛选筛掉')
    expect(rowKeys(second.root)).toEqual([])

    // 空态里的按钮关掉开关；c2 的场景被筛掉，章节头照旧标明原因
    const showAll = query(block, n => n.tag === 'button')[0]
    await fire(showAll)
    expect(actionEls(second.root, 'only-blank')[0].props['aria-pressed']).toBe('false')
    expect(rowKeys(second.root)).toEqual(['ch:c1', 'sc:s1', 'ch:c2'])
    expect(chapterStates(second.root)).toEqual(['visible', 'filtered'])

    const pure = deriveNarrativeStructure(allFilled, all(allFilled), chapterIdsOf(allFilled))
    expect(narrativeEmptyState(allFilled, pure, true)).toBe('all-filled')
    expect(narrativeEmptyState(allFilled, pure, false)).toBeNull()
})

it('章节头下的说明：空章 / 场景全被筛掉 / 可见场景都已填写；有场景列出时没有', () => {
    const ov = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二'), chapter('c3', '三')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c2', '转折')],
    })
    const every = deriveNarrativeStructure(ov, [1], chapterIdsOf(ov)).chapters
    expect(every.map(chapterNote)).toEqual(['本章场景都被筛掉了（共 1 个）', null, '空章（本章还没有场景）'])
    expect(every.map(c => c.state)).toEqual(['filtered', 'visible', 'empty'])

    const onlyBlank = deriveNarrativeStructure(ov, all(ov), chapterIdsOf(ov), { onlyBlank: true }).chapters
    expect(onlyBlank.map(chapterNote)).toEqual(['本章可见场景都已填写叙事功能', '本章可见场景都已填写叙事功能', '空章（本章还没有场景）'])
})

// ── 换数据 ────────────────────────────────────────────────────
it('props.overview 换引用时清掉展开态；「只看未填」是视图偏好，保留', async() => {
    const first = book({ chapters: [chapter('c1', '一')], scenes: [sc('s1', 'c1', BEATS), sc('s2', 'c1', null)] })
    const { root, state } = await mount(first)
    await fire(actionEls(root, 'toggle')[0])
    expect(fnEl(root, 's1').props.class).not.toContain('is-clamped')

    // 开「只看未填」：s1 被藏起来
    await fire(actionEls(root, 'only-blank')[0])
    expect(sceneIds(root)).toEqual(['s2'])

    // 换数据：同 ID 的 s1 在新数据里不继承展开态；开关还开着
    state.overview = book({
        chapters: [chapter('c1', '一')],
        scenes:   [sc('s1', 'c1', BEATS), sc('s2', 'c1', '铺垫')],
    })
    await settle()
    expect(actionEls(root, 'only-blank')[0].props['aria-pressed']).toBe('true')
    expect(emptyEl(root).props['data-empty-reason']).toBe('all-filled')

    await fire(actionEls(root, 'only-blank')[0])
    expect(fnEl(root, 's1').props.class).toContain('is-clamped')
    expect(actionEls(root, 'toggle')[0].content).toBe('展开')
})

// ── 稳定定位属性（父组件与验收脚本用） ─────────────────────────
it('定位属性：根元素 / 章节块 / 场景行 / 动作按钮 / 原文元素都带约定的 data-*', async() => {
    const ov = book({
        volumes:  [[1, '上卷']],
        chapters: [chapter('c1', '风起', 1), chapter('c2', '落雪')],
        scenes:   [sc('s1', 'c1', BEATS, { title: '雨夜' }), sc('s2', 'c1', null), sc('s3', 'c2', '铺垫')],
    })
    const { root } = await mount(ov)

    const view = query(root, n => n.props['data-view'] === 'narrative-structure')
    expect(view).toHaveLength(1)
    expect(view[0].tag).toBe('section')

    // 章节块：ID + 三态；头里有「第N章」、标题、「已填 x · 未填 y」（数字是真实文本）
    expect(chapterEls(root).map(n => [n.props['data-chapter-id'], n.props['data-chapter-state']])).toEqual([
        ['c1', 'visible'],
        ['c2', 'visible'],
    ])
    const [c1, c2] = chapterEls(root)
    expect(c1.content).toContain('第1章')
    expect(c1.content).toContain('风起')
    expect(c1.content).toContain('上卷')
    expect(c1.content).toContain('已填 1 · 未填 1')
    expect(c2.content).toContain('第2章')
    expect(c2.content).toContain('落雪')
    expect(c2.content).toContain('已填 1 · 未填 0')

    // 场景行：ID + 是否已填 + 所属章；没有标题显示「未命名场景」
    expect(sceneEls(root).map(n => [n.props['data-scene-id'], n.props['data-filled'], n.props['data-chapter-id']])).toEqual([
        ['s1', 'true', 'c1'],
        ['s2', 'false', 'c1'],
        ['s3', 'true', 'c2'],
    ])
    expect(sceneEl(root, 's1').content).toContain('雨夜')
    expect(sceneEl(root, 's2').content).toContain('未命名场景')
    expect(sceneEl(root, 's2').content).toContain('未填写叙事功能')

    // 进入 / 展开按钮
    expect(actionEls(root, 'enter').map(b => b.props['data-scene-id'])).toEqual(['s1', 's2', 's3'])
    expect(actionEls(root, 'toggle').map(b => b.props['data-scene-id'])).toEqual([undefined])
    expect(actionEls(root, 'only-blank')[0].content).toContain('只看未填')
    expect(actionEls(root, 'only-blank')[0].props['aria-pressed']).toBe('false')

    // 原文元素
    const fn = fnEl(root, 's1')
    expect(fn.props['data-field']).toBe('function')
    expect(fn.text).toBe(BEATS)
    expect(fn.props.title).toBeUndefined()
    expect(fn.props['aria-label']).toBeUndefined()
})

// ── 长篇 ──────────────────────────────────────────────────────
it('行高估算：没有实测时也给得出正数；展开不小于收起；带说明的章节头更高', () => {
    const ov = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二')],
        scenes:   [sc('s1', 'c1', BEATS), sc('s2', 'c1', null), sc('s3', 'c1', '长'.repeat(100_000))],
    })
    const rows = narrativeRows(deriveNarrativeStructure(ov, all(ov), chapterIdsOf(ov)))
    const closed = { expanded: false, toggleable: false }
    const open = { expanded: true, toggleable: true }
    const h = (i: number, state = closed) => estimateRowHeight(rows[i], state)

    expect(rows.map(r => r.key)).toEqual(['ch:c1', 'sc:s1', 'sc:s2', 'sc:s3', 'ch:c2'])
    rows.forEach((_, i) => expect(h(i), `行 ${i}`).toBeGreaterThan(0))

    // 有场景的章节头只有一行；空章多一行说明
    expect(h(4)).toBeGreaterThan(h(0))

    // 多行节拍：收起最多按收起行数算，展开按全部行算
    expect(h(1)).toBeLessThan(h(1, open))

    // 超长文本：估算有上限，不至于撑出一个天文数字
    expect(h(3, open)).toBeLessThanOrEqual(40_000)
    expect(h(2)).toBeLessThan(h(1))
})

it('大规模冒烟：300 章 / 2000 场景——派生只扫一遍，挂载的行数有上界，滚到底拿到末尾', async() => {
    const chapters: TimelineChapterDto[] = []
    const scenes: TimelineSceneDto[] = []
    for (let c = 1; c <= 300; c++) {
        chapters.push(chapter(`c${c}`, `第${c}回`, c <= 150 ? 1 : 2))
        const count = 6 + (c <= 200 ? 1 : 0)
        for (let k = 1; k <= count; k++) {
            const i = scenes.length
            const fn = i % 5 === 4 ? null : i % 7 === 6 ? BEATS : `第 ${i} 场的功能`

            scenes.push(sc(`s${i}`, `c${c}`, fn, { title: `场景 ${i}` }))
        }
    }
    expect(scenes).toHaveLength(2000)

    // 派生：每个场景、每个章节都只被读常数次（每章各扫一遍全书的做法会读到 300 次）。
    // 计数器要挂在搭好的书的数据上：book() 会 map 出一份新数组，盯原来的数组量不到派生的读取
    const base = book({ volumes: [[1, '上卷'], [2, '下卷']], chapters, scenes })
    const spiedScenes = spyArray(base.scenes)
    const spiedChapters = spyArray(base.chapters)
    const ov = { ...base, scenes: spiedScenes.wrapped, chapters: spiedChapters.wrapped }

    const structure = deriveNarrativeStructure(ov, all(base), chapterIdsOf(base))

    // 先确认尺子不是空的：每个场景都至少被读到一次
    expect(spiedScenes.totalReads()).toBeGreaterThanOrEqual(2000)
    expect(spiedScenes.maxReads()).toBeLessThanOrEqual(2)
    expect(spiedScenes.totalReads()).toBeLessThanOrEqual(2 * 2000)
    expect(spiedChapters.totalReads()).toBeGreaterThanOrEqual(300)
    expect(spiedChapters.maxReads()).toBeLessThanOrEqual(2)
    expect(structure.totals).toMatchObject({ listedChapters: 300, visibleChapters: 300, scenes: 2000 })
    expect(structure.totals.blank).toBe(400)

    // 同一把尺子量得出反例：每章各扫一遍全书
    const naive = spyArray(base.scenes)
    for (const c of base.chapters) naive.wrapped.filter(s => s.chapterId === c.id)
    expect(naive.maxReads()).toBe(300)

    // 渲染：全书 2300 行，挂载的只是视口附近的几十行，且是全书行序里连续的一段
    const allKeys = narrativeRows(structure).map(r => r.key)
    expect(allKeys).toHaveLength(2300)
    const { root } = await mount(ov)
    const first = rowKeys(root)
    expect(first.length).toBeGreaterThan(5)
    expect(first.length).toBeLessThan(60)
    expect(first).toEqual(allKeys.slice(0, first.length))

    // 滚到底：末尾几行在，行数仍有上界
    const totalHeight = narrativeRows(structure).reduce((sum, r) => sum + estimateRowHeight(r, { expanded: false, toggleable: false }), 0)
    expect(totalHeight).toBeGreaterThan(VIEWPORT_H)
    await scrollTo(root, totalHeight - VIEWPORT_H)
    const tail = rowKeys(root)
    expect(tail.length).toBeLessThan(60)
    expect(tail[tail.length - 1]).toBe('sc:s1999')
    expect(tail).toEqual(allKeys.slice(allKeys.length - tail.length))

    await scrollTo(root, totalHeight / 2)
    const middle = rowKeys(root)
    const from = allKeys.indexOf(middle[0])
    expect(from).toBeGreaterThan(500)
    expect(middle).toEqual(allKeys.slice(from, from + middle.length))
})

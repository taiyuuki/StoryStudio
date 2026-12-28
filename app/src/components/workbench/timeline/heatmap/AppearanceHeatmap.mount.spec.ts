// @vitest-environment merge-test
// 出场热度图 — 滚动元素生命周期的组件级回归
//
// Vitest 跑在 Node：用 Vue 自定义渲染器（merge-test 环境）挂真实的 AppearanceHeatmap，
// 宿主节点自己提供。钉住的问题是：滚动容器与空态互斥渲染（查找无结果的行内空态、
// 整块空态都会把 .hm-scroller 整段换掉），尺寸监听必须跟着「此刻真实的滚动元素」走，
// 不能只在挂载时监听一次——否则元素一被替换，observer 就盯着已卸载的旧元素，
// 拉宽 / 拉窄再也量不到，窗口停在旧视口上，可见区留白。
//
// 验收断言不写死列数，钉的是不变量：
// - 已渲染的行 / 列必须盖住「元素真实滚动位置 + 可视尺寸」的可见区（左 / 上允许不足
//   一格的缺口），右侧 / 下缘不允许空白；
// - 渲染量不超过「可见格数 + overscan」太多——视口量测没有失效，也没有整屏全量渲染；
// - 元素被替换时旧元素收到 unobserve、新元素收到 observe；
// - 替换后「组件状态里的滚动位置」与「真实元素的位置」一致（这里的设计是还原原位置）。
import { createRenderer, h, nextTick, ref } from 'vue'
import type { Ref } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'
import { ID_INJECTION_KEY } from 'element-plus/es'

// 图例旁的说明气泡（HelpTip）按需引入 ElPopover 样式，Node 里解析不了
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
import AppearanceHeatmap from './AppearanceHeatmap.vue'
import {
    HEATMAP_COL_W,
    HEATMAP_HEADER_H,
    HEATMAP_LABEL_W,
    HEATMAP_OVERSCAN,
    HEATMAP_ROW_H,
} from './heatmapWindow'
import type { TimelineChapterDto, TimelineEntityDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

// ── 夹具：60 章 × 30 角色，每章一场、全书角色都出场（每个格子都是 1，全部可聚焦）──
function entity(id: string, displayName: string): TimelineEntityDto {
    return { id, kind: 'character', displayName, symbol: null }
}

function chapter(id: string): TimelineChapterDto {
    return { id, title: '', volumeOrder: 0 }
}

function scene(over: { id: string; chapterId: string; chapterNo: number; readingIndex: number; appears: string[] }): TimelineSceneDto {
    return {
        ...over,
        sceneNo:       1,
        title:         null,
        summary:       null,
        pov:           null,
        mood:          null,
        function:      null,
        fragmentCount: 1,
        firstFragment: null,
        flashback:     false,
        time:          {
            kind:      'unset',
            precision: 'none',
            ordinal:   null,
            range:     null,
            label:     '',
            year:      null,
            month:     null,
            day:       null,
            anchor:    null,
            gap:       null,
        },
        mentioned:  [],
        referenced: [],
    }
}

function overview(chapters: TimelineChapterDto[], entities: TimelineEntityDto[], scenes: TimelineSceneDto[]): TimelineOverviewDto {
    return {
        bookTitle:     '生命周期测试书',
        eras:          [],
        volumes:       [],
        story:         [],
        reading:       [],
        stats:         { total: scenes.length, dated: 0, unplaced: 0, unset: scenes.length, earliest: null, latest: null },
        largeJumpDays: 360,
        warnings:      [],
        chapters,
        entities,
        scenes,
    }
}

const CHARS = Array.from({ length: 30 }, (_, i) => entity(`c_${String(i).padStart(2, '0')}`, `角色${String(i).padStart(2, '0')}`))
const CHAPTERS = Array.from({ length: 60 }, (_, i) => chapter(`ch${String(i).padStart(2, '0')}`))
const MAIN = overview(
    CHAPTERS,
    CHARS,
    CHAPTERS.map((c, i) => scene({ id: `s${i}`, chapterId: c.id, chapterNo: i + 1, readingIndex: i, appears: CHARS.map(e => e.id) })),
)
const MAIN_INDICES = CHAPTERS.map((_, i) => i)
const MAIN_CHAPTERS = CHAPTERS.map(c => c.id)

// ── 宿主节点：无布局，clientWidth / clientHeight 由用例给定 / 修改 ──
let hostWidth = 420
let hostHeight = 600
let uidSeed = 0
let focused: HostNode | null = null

function setFocused(node: HostNode): void {
    focused = node
}

function matches(node: HostNode, selector: string): boolean {
    const attr = /^\[([\w-]+)="([^"]*)"]$/.exec(selector)
    if (attr) return String(node.props[attr[1]!]) === attr[2]

    return selector.startsWith('.') && String(node.props.class ?? '').split(/\s+/)
        .includes(selector.slice(1))
}

function descendants(node: HostNode): HostNode[] {
    const out: HostNode[] = []
    for (const child of node.children) {
        out.push(child)
        out.push(...descendants(child))
    }

    return out
}

class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    uid = ++uidSeed

    // 没有布局：这些量是普通字段，用例直接改
    scrollTop = 0
    scrollLeft = 0
    clientWidth = hostWidth
    clientHeight = hostHeight

    constructor(public tag: string, public _text = '') {
        super()
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    querySelectorAll(selector: string): HostNode[] {
        return descendants(this).filter(n => matches(n, selector))
    }

    contains(node: HostNode | null): boolean {
        for (let n = node; n; n = n.parent) {
            if (n === this) return true
        }

        return false
    }

    focus(): void {
        setFocused(this)
    }

    getBoundingClientRect() {
        return { left: 100, top: 100, right: 164, bottom: 130, width: 64, height: 30, x: 100, y: 100 }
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

    // 说明气泡（ElPopover）teleport 到 body：给个空的宿主节点当落点，免得 Vue 告警找不到
    querySelector: () => new HostNode('body'),
    insertStaticContent(content, parent, anchor) {
        const node = new HostNode('#static', content.replace(/<[^>]+>/g, ''))
        insertNode(node, parent, anchor)

        return [node, node]
    },
})

// ── 假 ResizeObserver：记录 observe / unobserve / disconnect，可手动触发回调。
// 只有「当前被观察的元素」才会触发——模拟「元素一被换掉，旧元素上的监听就再也
// 收不到尺寸变化」，这样用例才能暴露「observer 盯着已卸载元素」的原缺陷 ──
interface FakeRO {
    observed:     Set<HostNode>
    disconnected: boolean
    log:          string[]
    cb:           () => void
    observe(el: HostNode): void
    unobserve(el: HostNode): void
    disconnect(): void
}

let roInstances: FakeRO[] = []

function stubResizeObserver(): { observedTotal: () => number; ro: () => FakeRO; trigger: (el: HostNode) => void } {
    roInstances = []
    vi.stubGlobal('ResizeObserver', class {
        observed = new Set<HostNode>()
        disconnected = false
        log: string[] = []
        cb:  () => void

        constructor(cb: () => void) {
            this.cb = cb
            roInstances.push(this)
        }

        observe(el: HostNode): void {
            this.observed.add(el)
            this.log.push(`observe #${el.uid}`)
        }

        unobserve(el: HostNode): void {
            this.observed.delete(el)
            this.log.push(`unobserve #${el.uid}`)
        }

        disconnect(): void {
            this.disconnected = true
            this.observed.clear()
        }
    })
    onTestFinished(() => {
        vi.unstubAllGlobals()
    })

    return {
        observedTotal: () => roInstances.reduce((n, instance) => n + instance.observed.size, 0),
        ro:            () => roInstances[0]!,
        trigger:       (el: HostNode) => {
            for (const instance of roInstances) {
                if (instance.observed.has(el)) instance.cb()
            }
        },
    }
}

// ── 定位辅助 ──────────────────────────────────────────────
function descendantsOf(root: HostNode): HostNode[] {
    return descendants(root)
}

const scrollerOf = (root: HostNode) => descendantsOf(root).find(n => n.props.role === 'grid')
const headCells = (root: HostNode) => descendantsOf(root).filter(n => n.props.role === 'columnheader' && 'data-chapter-id' in n.props)
const dataRows = (root: HostNode) => descendantsOf(root).filter(n => 'data-heat-row' in n.props)
const dataCells = (root: HostNode) => descendantsOf(root).filter(n => n.tag === 'button' && 'data-entity-id' in n.props && 'data-chapter-id' in n.props)
const searchInput = (root: HostNode) => descendantsOf(root).find(n => n.tag === 'input')!
const dialogOf = (root: HostNode) => descendantsOf(root).find(n => n.props.role === 'dialog')

function fakeEvent(extra: Record<string, unknown> = {}) {
    return { preventDefault: vi.fn(), stopPropagation: vi.fn(), currentTarget: null, target: null, ...extra }
}

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag} 上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

async function settle(): Promise<void> {
    await nextTick()
    await nextTick()
}

interface State {
    overview:       TimelineOverviewDto
    visibleIndices: number[]
    chapterIds:     string[]
}

async function mountHeatmap(init: {
    overview?:       TimelineOverviewDto
    visibleIndices?: number[]
    chapterIds?:     string[]
    width?:          number
    height?:         number
} = {}): Promise<{ root: HostNode; state: Ref<State>; unmountApp: () => void }> {
    focused = null
    hostWidth = init.width ?? 420
    hostHeight = init.height ?? 600
    const state = ref<State>({
        overview:       init.overview ?? MAIN,
        visibleIndices: init.visibleIndices ?? [...MAIN_INDICES],
        chapterIds:     init.chapterIds ?? [...MAIN_CHAPTERS],
    })
    const root = new HostNode('root')
    const app = renderer.createApp({
        setup: () => () => h(AppearanceHeatmap, {
            overview:       state.value.overview,
            visibleIndices: state.value.visibleIndices,
            chapterIds:     state.value.chapterIds,
            onEnter:        () => {},
        }),
    })

    // 应用里同样由入口注入；缺了它 ElPopover 在挂载时会告警
    app.provide(ID_INJECTION_KEY, { prefix: 0, current: 0 })
    let unmounted = false
    const unmountApp = () => {
        if (!unmounted) {
            unmounted = true
            app.unmount()
        }
    }
    app.mount(root)
    onTestFinished(unmountApp)
    await settle()

    return { root, state, unmountApp }
}

/** 模拟用户滚动：先改元素位置，再像浏览器那样派发 scroll 事件 */
async function userScrollTo(scroller: HostNode, top: number, left: number): Promise<void> {
    scroller.scrollTop = top
    scroller.scrollLeft = left
    handler(scroller, 'onScrollPassive')(fakeEvent())
    await settle()
}

async function typeQuery(root: HostNode, text: string): Promise<void> {
    const input = searchInput(root)
    input.value = text
    handler(input, 'onInput')({ target: input })
    await settle()
}

/**
 * 核心不变量：已渲染的行 / 列必须盖住「元素真实滚动位置 + 可视尺寸」的可见区。
 * 左 / 上允许不足一格的缺口（部分格子不渲染），右 / 下缘不允许空白；
 * 渲染量不得超过「可见格数 + overscan」太多（视口量测失效会在这里暴露）。
 */
function expectWindowCovers(root: HostNode, scroller: HostNode, label: string): void {
    const heads = headCells(root)
    expect(heads.length, `${label}：应有列头`).toBeGreaterThan(0)

    // 列在画布坐标里占 [LABEL_W + col × COL_W, LABEL_W + (col + 1) × COL_W)，可见区同理
    const firstCol = heads[0]!.props['data-chapter-id'] as string
    const startCol = MAIN_CHAPTERS.indexOf(firstCol)
    const endCol = startCol + heads.length
    const viewLeft = scroller.scrollLeft + HEATMAP_LABEL_W
    const viewRight = scroller.scrollLeft + scroller.clientWidth
    expect(HEATMAP_LABEL_W + startCol * HEATMAP_COL_W, `${label}：左侧缺口不足一列`)
        .toBeLessThanOrEqual(viewLeft + HEATMAP_COL_W)
    expect(HEATMAP_LABEL_W + endCol * HEATMAP_COL_W, `${label}：右缘不允许空白`)
        .toBeGreaterThanOrEqual(viewRight)
    const visibleCols = Math.max(1, Math.ceil((scroller.clientWidth - HEATMAP_LABEL_W) / HEATMAP_COL_W))
    expect(heads.length, `${label}：不整屏过量渲染（视口量测没有失效）`)
        .toBeLessThanOrEqual(visibleCols + 1 + 2 * HEATMAP_OVERSCAN + 1)

    const rows = dataRows(root)
    expect(rows.length, `${label}：应有数据行`).toBeGreaterThan(0)
    const startRow = Number(rows[0]!.props['data-heat-row'])
    const endRow = startRow + rows.length
    const viewTop = scroller.scrollTop + HEATMAP_HEADER_H
    const viewBottom = scroller.scrollTop + scroller.clientHeight
    expect(HEATMAP_HEADER_H + startRow * HEATMAP_ROW_H, `${label}：上侧缺口不足一行`)
        .toBeLessThanOrEqual(viewTop + HEATMAP_ROW_H)
    expect(HEATMAP_HEADER_H + endRow * HEATMAP_ROW_H, `${label}：下缘不允许空白`)
        .toBeGreaterThanOrEqual(viewBottom)
    const visibleRows = Math.max(1, Math.ceil((scroller.clientHeight - HEATMAP_HEADER_H) / HEATMAP_ROW_H))
    expect(rows.length, `${label}：行不整屏过量渲染`)
        .toBeLessThanOrEqual(visibleRows + 1 + 2 * HEATMAP_OVERSCAN + 1)

    // 每行格子数 = 表头列数（行 / 列窗口对齐，窗口外不渲染）
    expect(dataCells(root).length, `${label}：格子数 = 行 × 列`)
        .toBe(rows.length * heads.length)
}

// ── 用例 ──────────────────────────────────────────────────

it('挂载时处于整块空态：数据出现后才开始监听新元素，拉宽能多渲染列', async() => {
    const ro = stubResizeObserver()

    // 挂载时没有任何可显示的数据（筛选无结果 → 整块空态），滚动容器不存在
    const { root, state } = await mountHeatmap({ visibleIndices: [] })
    expect(root.content).toContain('没有符合条件的场景')
    expect(scrollerOf(root)).toBeUndefined()
    expect(ro.observedTotal(), '空态期间没有可监听的元素').toBe(0)

    // 数据出现：滚动容器插入，observer 必须跟着建立并监听「这个」新元素
    state.value = { ...state.value, visibleIndices: [...MAIN_INDICES] }
    await settle()
    const scroller = scrollerOf(root)
    expect(scroller, '数据出现后应有滚动容器').toBeDefined()
    expect(ro.ro().observed.has(scroller!), '新出现的滚动元素应被监听').toBe(true)
    expectWindowCovers(root, scroller!, '初始 420 宽')

    // 拉宽：resize 通知来自「被监听的那个元素」，窗口必须跟着变
    scroller!.clientWidth = 1300
    ro.trigger(scroller!)
    await settle()
    expectWindowCovers(root, scroller!, '拉宽到 1300')
})

it('查找无结果再恢复：旧元素解绑、新元素被监听并重新量测，拉宽立即生效', async() => {
    const ro = stubResizeObserver()
    const { root } = await mountHeatmap()
    const scroller = scrollerOf(root)!
    const oldUid = scroller.uid

    // 先滚到中途，确认窗口跟着走
    await userScrollTo(scroller, 90, 800)
    const midFirst = headCells(root)[0]!.props['data-chapter-id']
    expect(midFirst, '滚动后窗口应前进').not.toBe(MAIN_CHAPTERS[0])
    expectWindowCovers(root, scroller, '滚动到中途')

    // 查找无结果：行内空态把滚动容器整段换掉
    await typeQuery(root, '查无此角色')
    expect(scrollerOf(root)).toBeUndefined()
    expect(root.content).toContain('没有找到名称、ID 或符号包含「查无此角色」的角色')

    // 清空：滚动容器回来，但已是另一个元素
    await typeQuery(root, '')
    const fresh = scrollerOf(root)!
    expect(fresh.uid, '恢复后的滚动元素应是新元素').not.toBe(oldUid)

    // 旧元素解绑、新元素被监听
    const instance = ro.ro()
    expect(instance.log, `旧元素 #${oldUid} 应收到 unobserve`).toContain(`unobserve #${oldUid}`)
    expect(instance.log, `新元素 #${fresh.uid} 应收到 observe`).toContain(`observe #${fresh.uid}`)
    expect(instance.observed.has(scroller)).toBe(false)
    expect(instance.observed.has(fresh)).toBe(true)
    expectWindowCovers(root, fresh, '恢复后（仍在 420 宽）')

    // 在无结果期间窗口拉宽：resize 通知必须通过「新元素」送达
    fresh.clientWidth = 1300
    ro.trigger(fresh)
    await settle()
    expectWindowCovers(root, fresh, '恢复后拉宽到 1300')

    // 查找把行清成 0：纵向被夹回顶部；列没有变，横向记着的位置还原到新元素上——
    // 用户清空查找后横向还停在刚才看的列，两边一致、无空白
    expect(fresh.scrollLeft, '横向位置还原到新元素（列没变）').toBe(800)
    expect(fresh.scrollTop, '纵向因行清空被夹回顶部').toBe(0)
})

it('同一元素上缩窄再拉宽：窗口随之变化', async() => {
    const ro = stubResizeObserver()
    const { root } = await mountHeatmap({ width: 1300 })
    const scroller = scrollerOf(root)!
    expectWindowCovers(root, scroller, '初始 1300 宽')
    const wideCols = headCells(root).length

    scroller.clientWidth = 420
    ro.trigger(scroller)
    await settle()
    expectWindowCovers(root, scroller, '缩窄到 420')
    expect(headCells(root).length, '缩窄后渲染列数应减少（辅助断言）').toBeLessThan(wideCols)

    scroller.clientWidth = 1300
    ro.trigger(scroller)
    await settle()
    expectWindowCovers(root, scroller, '拉回 1300')
    expect(headCells(root).length).toBe(wideCols)
})

it('滚到末列：窗口盖住最后一列，末列可见、右侧无空白', async() => {
    const ro = stubResizeObserver()
    const { root } = await mountHeatmap({ width: 420 })
    const scroller = scrollerOf(root)!

    // 横向最大偏移 = 角名列 + 全部章节列 - 可视宽
    const maxLeft = HEATMAP_LABEL_W + MAIN_CHAPTERS.length * HEATMAP_COL_W - scroller.clientWidth
    await userScrollTo(scroller, 0, maxLeft)

    expect(headCells(root).at(-1)!.props['data-chapter-id'], '末列已渲染').toBe(MAIN_CHAPTERS.at(-1))
    expectWindowCovers(root, scroller, '滚到末列')
    ro.trigger(scroller)
    await settle()
    expectWindowCovers(root, scroller, '滚到末列后再触发 resize')
})

it('整块空态往返：滚动位置还原到新元素上，键盘漫游与弹层不受元素替换影响', async() => {
    const ro = stubResizeObserver()
    const { root, state } = await mountHeatmap({ width: 420, height: 600 })
    const scroller = scrollerOf(root)!
    const oldUid = scroller.uid

    // 滚到中途（未越界：scrollTop 上限 = 46 + 30×30 - 600 = 346）
    await userScrollTo(scroller, 240, 1200)

    // 整块空态（筛选无结果但行还在）：滚动容器被整段换掉，行 / 列数不变
    state.value = { ...state.value, visibleIndices: [] }
    await settle()
    expect(scrollerOf(root)).toBeUndefined()

    // 恢复数据：新元素，记着的位置要还原到「这个」元素上
    state.value = { ...state.value, visibleIndices: [...MAIN_INDICES] }
    await settle()
    const fresh = scrollerOf(root)!
    expect(fresh.uid).not.toBe(oldUid)
    expect(ro.ro().observed.has(fresh), '新元素被监听').toBe(true)

    // 设计是「还原原位置」：用户刚才看到哪里，回来还看哪里，且两边一致、无空白
    expect(fresh.scrollTop, '滚动位置还原到新元素').toBe(240)
    expect(fresh.scrollLeft).toBe(1200)
    expectWindowCovers(root, fresh, '还原位置后')

    // 键盘漫游：Tab 落点在窗口里，方向键照常移动
    const stops = dataCells(root).filter(n => n.props.tabindex === 0)
    expect(stops).toHaveLength(1)
    const stopRow = stops[0]!.props['data-entity-id']
    const stopChapter = stops[0]!.props['data-chapter-id'] as string
    handler(stops[0]!, 'onKeydown')(fakeEvent({ key: 'ArrowRight' }))
    await settle()
    expect(focused, '方向键后焦点落在同行的下一列').toBeTruthy()
    expect(focused!.props['data-entity-id']).toBe(stopRow)
    expect(MAIN_CHAPTERS.indexOf(focused!.props['data-chapter-id'] as string))
        .toBe(MAIN_CHAPTERS.indexOf(stopChapter) + 1)

    // Enter 打开弹层（原生 click 由用例代触发）、Esc 关闭并把焦点还给格子
    handler(focused!, 'onClick')(fakeEvent({ currentTarget: focused }))
    await settle()
    expect(dialogOf(root), '弹层照常打开').toBeDefined()
    handler(dialogOf(root)!, 'onKeydown')(fakeEvent({ key: 'Escape' }))
    await settle()
    expect(dialogOf(root)).toBeUndefined()
    expect(focused, '焦点还给原格子').toBe(focused)
    expectWindowCovers(root, fresh, '弹层往返后')
})

it('卸载：ResizeObserver disconnect，不再监听任何元素', async() => {
    const ro = stubResizeObserver()
    const { root, unmountApp } = await mountHeatmap({ width: 420 })
    const scroller = scrollerOf(root)!
    expect(ro.ro().observed.has(scroller)).toBe(true)

    unmountApp()
    const instance = ro.ro()
    expect(instance.disconnected, '卸载时 disconnect').toBe(true)
    expect(instance.observed.size, '不再监听任何元素').toBe(0)
})

// @vitest-environment merge-test
// 时间线入口（TimelineView）— 时间线 / 出场热度 / 叙事结构三视图切换的视图层回归
//
// Vitest 跑在 Node：用 Vue 自定义渲染器挂真实的 TimelineView（连同热度图、叙事结构、
// 筛选行、统计条、卡片），外面套真实 Pinia（workspace + timeline + ui），只在 Tauri 边界
// 控制 invoke。宿主节点没有布局：视口高度给定、滚动位置是一个可改的数、v-show 落在节点
// 的 style.display 上、监听记录在节点上——恰好够验证「切走再切回」这条链：时间线主体
// 是否常驻、滚动位置是否恢复、容器上的滚动意图监听是否还在、键盘漫游是否照常。
//
// 验证边界：三个视图各自渲染什么、哪些控件只属于时间线视图；往返不动顺序 / 选中 /
// 筛选 / 滚动记忆，不多写盘、不动草稿；范围说明与索引警告三个视图共用；加载中 / 加载
// 失败 / 无数据 / 空项目 / 筛选无结果五种状态分开说；新视图的 enter 一律接到
// timeline.enterScene，成功落地才关视图。
import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { createRenderer, defineComponent, nextTick } from 'vue'
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

// ui store 在模块加载期就读 localStorage（persist 配置）：必须先于 import 打桩
const stubs = vi.hoisted(() => {
    const storage = new Map<string, string>()
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => storage.get(key) ?? null,
        setItem:    (key: string, value: string) => storage.set(key, value),
        removeItem: (key: string) => storage.delete(key),
        clear:      () => storage.clear(),
    })

    return storage
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: { prompt: vi.fn(), confirm: vi.fn() },

    // 热度图图例旁的说明气泡（HelpTip）用的弹层：这里只要能挂载，气泡交互见 HelpTip.mount.spec
    ElPopover:    defineComponent({
        inheritAttrs: false,
        props:        { visible: Boolean },
        setup(props, { slots }) {
            return () => [slots.reference?.(), props.visible ? slots.default?.() : null]
        },
    }),
}))

// 说明气泡按需引入的 ElPopover 样式，Node 里解析不了
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('@/stores/book', () => ({ useBookStore: () => ({ running: false }) }))

import { ElMessage } from 'element-plus'
import TimelineView from './TimelineView.vue'
import type { SceneTimeInfoDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'
import { useTimelineStore } from '@/stores/timeline'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

// ── 自定义渲染器：挂真实组件，宿主节点由用例提供 ───────────────
const VIEWPORT_H = 600

let focused: HostNode | null = null

function setFocused(node: HostNode): void {
    focused = node
}

/** 自己与全部祖先（由内向外） */
function ancestorsOf(node: HostNode | null): HostNode[] {
    const out: HostNode[] = []
    for (let n = node; n; n = n.parent) out.push(n)

    return out
}

/** 极简选择器：标签 / .类 / #id / [属性] / [属性="值"]，逗号分隔 */
function matches(node: HostNode, selector: string): boolean {
    const attr = /^\[([\w-]+)(?:="([^"]*)")?]$/.exec(selector)
    if (attr) {
        const [, name, value] = attr
        if (!(name! in node.props)) return false

        return value === undefined || String(node.props[name!]) === value
    }
    if (selector.startsWith('.')) return String(node.props.class ?? '').split(/\s+/)
        .includes(selector.slice(1))
    if (selector.startsWith('#')) return node.props.id === selector.slice(1)

    return node.tag === selector
}

const matchesAny = (node: HostNode, selector: string) =>
    selector.split(',').some(s => matches(node, s.trim()))

class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    handlers: Record<string, EventListener> = {}

    // v-show 直接读写 style.display：初始给空串，切回来时恢复的才是「不内联」
    style: Record<string, string> = { display: '' }
    text = ''

    // 没有布局：这些量由用例给定 / 修改
    scrollTop = 0
    scrollLeft = 0
    scrollHeight = 5000
    clientHeight = VIEWPORT_H
    clientWidth = 1000
    offsetHeight = 0
    offsetWidth = 0
    rect = { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0 }
    value = ''
    checked = false
    multiple = false
    options: HostNode[] = []

    /** dataset.rowKey → props['data-row-key']（组件里按 camelCase 读 data-* 属性） */
    dataset: Record<string, unknown>

    private readonly listeners = new Map<string, Set<EventListenerOrEventListenerObject>>()

    constructor(public readonly tag: string, text = '') {
        super()
        this.text = text
        this.dataset = new Proxy({}, {
            get: (_target, key: string) => typeof key === 'string' ? this.props[`data-${key.replace(/[A-Z]/g, c => `-${c.toLowerCase()}`)}`] : undefined,
            has: (_target, key: string) => typeof key === 'string' && `data-${key.replace(/[A-Z]/g, c => `-${c.toLowerCase()}`)}` in this.props,
        })
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    *walk(): Generator<HostNode> {
        yield this
        for (const child of this.children) yield* child.walk()
    }

    get firstElementChild(): HostNode | null {
        return this.children.find(n => n.tag !== '#text' && n.tag !== '#comment') ?? null
    }

    querySelectorAll(selector: string): HostNode[] {
        return [...this.walk()].slice(1).filter(n => matchesAny(n, selector))
    }

    querySelector(selector: string): HostNode | null {
        return this.querySelectorAll(selector)[0] ?? null
    }

    closest(selector: string): HostNode | null {
        return ancestorsOf(this).find(n => matchesAny(n, selector)) ?? null
    }

    contains(node: HostNode | null): boolean {
        return ancestorsOf(node).includes(this)
    }

    getRootNode(): null {
        return null
    }

    focus(): void {
        setFocused(this)
    }

    scrollIntoView(): void {}

    scrollTo(options: { top?: number; left?: number }): void {
        if (typeof options.top === 'number') this.scrollTop = options.top
        if (typeof options.left === 'number') this.scrollLeft = options.left
    }

    getBoundingClientRect() {
        return this.rect
    }

    addEventListener(type: string, callback: EventListenerOrEventListenerObject | null, options?: AddEventListenerOptions | boolean): void {
        super.addEventListener(type, callback, options)
        if (!callback) return
        const set = this.listeners.get(type) ?? new Set()
        set.add(callback)
        this.listeners.set(type, set)
    }

    removeEventListener(type: string, callback: EventListenerOrEventListenerObject | null, options?: EventListenerOptions | boolean): void {
        super.removeEventListener(type, callback, options)
        if (callback) this.listeners.get(type)?.delete(callback)
    }

    /** 节点上此刻挂着哪些类型的事件监听（滚轮 / 触摸 / 指针 / 按键是否还跟着容器） */
    get listenerTypes(): string[] {
        return [...this.listeners.keys()].filter(t => this.listeners.get(t)!.size > 0).sort()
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
    setText(node, text) {
        node.text = text
    },
    setElementText(node, text) {
        node.text = text
        node.children = []
    },
    patchProp(node, key, _prev, next) {
        if (key === 'style') {
            Object.assign(node.style, next)
            node.props.style = next

            return
        }
        if (key.startsWith('on')) {

            // 事件修饰词（.passive 之类）在自定义渲染器里没有运行时帮忙拆，这里手动去掉
            const event = key.slice(2).replace(/(?:Once|Passive|Capture)$/, '')
                .toLowerCase()
            const old = node.handlers[key]
            if (old) node.removeEventListener(event, old)

            // v-bind="containerProps" 与 @scroll 同给一个元素时，处理器会合并成数组
            const nexts = Array.isArray(next) ? next : next ? [next] : []
            if (nexts.length > 0) {
                const handler = ((e: Event) => nexts.forEach(fn => fn(e))) as EventListener
                node.addEventListener(event, handler)
                node.handlers[key] = handler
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
        insertNode(node, parent, anchor ?? null)
    },
    remove(node) {
        const nodes = node.parent?.children ?? []
        nodes.splice(nodes.indexOf(node), 1)
        node.parent = null
    },

    // 模板里成片的静态节点会被编译器整体提升成一段 HTML 串：这里不解析标签，只留文字
    insertStaticContent(content, parent, anchor) {
        const node = new HostNode('#static', content.replace(/<[^>]+>/g, ''))
        insertNode(node, parent, anchor)

        return [node, node]
    },
})

async function settle(ticks = 4): Promise<void> {
    for (let i = 0; i < ticks; i++) await nextTick()
}

/** 模拟浏览器派发一个会冒泡的事件：处理器在捕获 / 冒泡链上按真实顺序执行 */
function fireNow(node: HostNode, event: Event): Event {
    for (let cur: HostNode | null = node; cur; cur = cur.parent) {
        cur.dispatchEvent(event)
        if (event.cancelBubble) break
    }

    return event
}

async function fire(node: HostNode, event = new Event('click', { bubbles: true, cancelable: true })): Promise<Event> {
    fireNow(node, event)
    await settle()

    return event
}

function keydown(key: string, target: HostNode): Event {
    const event = new Event('keydown', { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'key', { value: key })
    Object.defineProperty(event, 'target', { value: target })

    return event
}

// ── 定位辅助 ──────────────────────────────────────────────
const q = (root: HostNode, selector: string) => root.querySelectorAll(selector)
const byText = (root: HostNode, tag: string, label: string) => q(root, tag).find(n => n.content.includes(label))
const viewSeg = (root: HostNode) => q(root, '[aria-label="视图"]')[0]
const segItems = (seg: HostNode) => seg.children.filter(n => n.tag === 'button')
const pressedOf = (root: HostNode) => segItems(viewSeg(root)).map(b => b.props['aria-pressed'])
const orderSeg = (root: HostNode) => q(root, '[aria-label="排列顺序"]')[0]
const stateEl = (root: HostNode) => q(root, '.tl-state')[0]
const body = (root: HostNode) => q(root, '.tl-body')[0]
const scroller = (root: HostNode) => q(root, '.tl-scroll')[0]
const cards = (root: HostNode) => scroller(root)?.querySelectorAll('[data-scene-id]') ?? []
const rowKeys = (root: HostNode) => q(root, '[data-row-key]').map(n => String(n.props['data-row-key']))
const rangeEl = (root: HostNode) => q(root, '.tl-range')[0]
const rangeText = (root: HostNode) => rangeEl(root)?.content ?? ''
const statsEl = (root: HostNode) => q(root, '.tls')[0]
const heat = (root: HostNode) => q(root, '[data-view="appearance-heatmap"]')[0]
const narrative = (root: HostNode) => q(root, '[data-view="narrative-structure"]')[0]

/** 热度图的章节列头（顺序即 overview.chapters 的阅读序） */
const heatHeads = (root: HostNode) =>
    heat(root)?.querySelectorAll('[data-chapter-id]')
        .filter(n => n.props.role === 'columnheader') ?? []
const warnItems = (root: HostNode) => q(root, '.tl-warn-list')[0]?.querySelectorAll('li') ?? []

async function clickView(root: HostNode, label: '出场热度' | '叙事结构' | '时间线'): Promise<void> {
    const btn = segItems(viewSeg(root)).find(b => b.content.trim() === label)
    expect(btn, `应有「${label}」切换项`).toBeDefined()
    await fire(btn!)
}

/** 用户滚动：先改滚动位置，再像浏览器那样派发 scroll 事件（虚拟列表靠它换行、时间线靠它记位置） */
async function userScrollTo(root: HostNode, top: number): Promise<void> {
    const el = scroller(root)
    el.scrollTop = top
    el.dispatchEvent(new Event('scroll'))
    await settle()
}

// ── 数据构造 ──────────────────────────────────────────────

function dated(ordinal: number): SceneTimeInfoDto {
    return {
        kind:      'numeric',
        precision: 'day',
        ordinal,
        range:     { start: ordinal, end: ordinal },
        label:     `第 ${ordinal} 日`,
        year:      ordinal,
        month:     null,
        day:       null,
        anchor:    null,
        gap:       null,
    }
}

const CHAPTERS = [
    { id: 'ch_01', title: '渡口', volumeOrder: 1 },
    { id: 'ch_02', title: '夜行', volumeOrder: 1 },
    { id: 'ch_03', title: '重逢', volumeOrder: 0 },
]

/** 20 场小书：三章在阅读序里连续（7 / 7 / 6），林川 / 沈青隔场出场；首场 id 是 s（workspace 当前场景） */
const SCENES: TimelineSceneDto[] = Array.from({ length: 20 }, (_, i) => {
    const chapter = Math.min(Math.floor(i / 7), 2)

    return {
        id:            i === 0 ? 's' : `s${i + 1}`,
        chapterId:     CHAPTERS[chapter]!.id,
        chapterNo:     chapter + 1,
        sceneNo:       i % 7 + 1,
        readingIndex:  i,
        title:         `场景 ${i + 1}`,
        summary:       null,
        pov:           null,
        mood:          null,
        function:      null,
        fragmentCount: 1,
        firstFragment: null,
        flashback:     false,
        time:          dated(100),
        appears:       i % 2 === 0 ? ['c_lin'] : ['c_shen'],
        mentioned:     [],
        referenced:    [],
    }
})

function book(over: Partial<TimelineOverviewDto> = {}): TimelineOverviewDto {
    const scenes = over.scenes ?? SCENES

    return {
        bookTitle:     '雨夜行',
        eras:          [],
        volumes:       [{ order: 1, name: '卷一·启程' }],
        chapters:      CHAPTERS,
        entities:      [
            { id: 'c_lin', kind: 'character', displayName: '林川' },
            { id: 'c_shen', kind: 'character', displayName: '沈青' },
        ],
        scenes,
        story:         [
            {
                kind:     'dated',
                time:     { ordinal: 100, range: { start: 100, end: 100 }, label: '第 100 日', precision: 'day' },
                scenes:   scenes.map(s => s.readingIndex),
                gapDays:  null,
                gapExact: false,
            },
        ],
        reading:       [],
        stats:         {
            total:     scenes.length,
            dated:     scenes.length,
            unplaced:  0,
            unset:     0,
            earliest:  { scene: 's6', label: '第 100 日' },
            latest:    { scene: scenes.at(-1)?.id ?? 's6', label: '第 100 日' },
        },
        largeJumpDays: 360,
        warnings:      [],
        ...over,
    }
}

/** 另一本书 / 同路径重开后磁盘上的索引 */
const OTHER_BOOK = book({
    bookTitle: '另一本',
    volumes:   [],
    chapters:  [
        { id: 'x_01', title: '开端', volumeOrder: 0 },
        { id: 'x_02', title: '发展', volumeOrder: 0 },
    ],
    entities:  [{ id: 'c_lin', kind: 'character', displayName: '林川' }],
    scenes:    [{ ...SCENES[0]!, id: 'x1', chapterId: 'x_01', chapterNo: 1, sceneNo: 1, readingIndex: 0 }],
    warnings:  ['另一本书自己的索引警告'],
})

const REOPENED_BOOK = book({
    chapters: CHAPTERS.slice(0, 2),
    scenes:   SCENES.filter(s => s.chapterId !== 'ch_03').map((s, i) => ({ ...s, readingIndex: i })),
})

/** 当前「磁盘上」的索引：外部修改 / 切书就是换掉它 */
let disk: TimelineOverviewDto

function sceneDetail(id: string) {
    return {
        id,
        chapterId:    'ch_01',
        chapterTitle: '第一章',
        title:        id === 's' ? '渡口' : null,
        pov:          null,
        mood:         null,
        function:     null,
        summary:      null,
        storyTime:    null,
        fragments:    [
            { id: 'f', text: 'A\n', anchors: [], wordCount: 1 },
            { id: 'g', text: 'G\n', anchors: [], wordCount: 1 },
        ],
    }
}

/** 通用 invoke 分发；单测内可用 mockImplementation 覆盖特定命令 */
function baseInvoke(cmd: string, args: { root?: string; sceneId?: string; fragmentId?: string } = {}) {
    if (cmd === 'open_project') {
        return Promise.resolve({
            root:           args.root,
            name:           '书',
            bookTitle:      '书',
            chapters:       [{ id: 'ch_01', title: '第一章', scenes: [{ id: 's' }] }],
            entities:       [],
            relations:      [],
            threads:        [],
            unresolvedRefs: [],
            totalWords:     0,
        })
    }
    if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? ''))
    if (cmd === 'write_fragment') return Promise.resolve({ status: 'saved', text: 'B\n' })
    if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    if (cmd === 'timeline_overview') return Promise.resolve(disk)
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

const writes = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'write_fragment').length
const overviews = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'timeline_overview').length

/** 事件回调（onFsChanged 注册的 project-fs-changed 处理器） */
async function notify(files: string[]) {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files } })

    // 文件事件成批（300ms）计代，时间线再防抖（150ms）重拉
    await vi.advanceTimersByTimeAsync(600)
}

interface Mounted {
    root:     HostNode
    pinia:    ReturnType<typeof createPinia>
    store:    ReturnType<typeof useWorkspaceStore>
    timeline: ReturnType<typeof useTimelineStore>
    ui:       ReturnType<typeof useUiStore>
    app:      ReturnType<typeof renderer.createApp>
}

/** 打开项目、打开时间线视图，再挂真实的 TimelineView。`loaded`：索引加载会失败 / 还在途的
 *  用例传 false，不断言首次索引落地 */
async function mount(project = true, loaded = true): Promise<Mounted> {
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useWorkspaceStore()
    const timeline = useTimelineStore()
    const ui = useUiStore()
    if (project) {
        await store.openRoot('/book')
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        if (loaded) expect(timeline.overview, '首次索引应已落地').not.toBeNull()
    }

    const root = new HostNode('root')
    const app = renderer.createApp(TimelineView)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()

    return { root, pinia, store, timeline, ui, app }
}

let pinia: ReturnType<typeof createPinia> | null = null

/** 让「定位场景」的渲染后校正能在 node 里跑完：布局量测与帧对齐都给同步实现 */
function stubLayout(): void {
    vi.stubGlobal('getComputedStyle', () => ({ paddingTop: '14px' }))
    vi.stubGlobal('requestAnimationFrame', (fn: (t: number) => void) => {
        fn(0)

        return 1
    })
}

/** 按统计条的「最早」（夹具里是 s6）发起定位；返回定位瞬间记下的滚动位置 */
function locateNow(m: Mounted): number {
    const btn = byText(m.root, 'button', '最早')
    expect(btn, '统计条应有「最早」定位按钮').toBeDefined()
    fireNow(btn!, new Event('click', { bubbles: true, cancelable: true }))

    return m.timeline.scrollTops.story
}

beforeEach(() => {
    vi.useFakeTimers()
    stubs.clear()
    pinia = null
    focused = null
    disk = book()

    // afterEach 会 unstubAllGlobals：localStorage 每轮都要重新挂回共享 map
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；没有 addEventListener，
    // 热度图据此不挂「点弹层外部」的全局监听。v-model 指令更新时会拿 Document /
    // ShadowRoot 做 instanceof，node 里补两个空壳
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    vi.stubGlobal('Document', class Document {})
    vi.stubGlobal('ShadowRoot', class ShadowRoot {})

    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    vi.mocked(ElMessage.error).mockClear()
    vi.mocked(ElMessage.info).mockClear()
})

afterEach(() => {
    if (pinia) disposePinia(pinia)
    pinia = null
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ══════════════════════════════════════════════════════════════
// 视图切换：各视图渲染什么
// ══════════════════════════════════════════════════════════════

it('默认是时间线视图：视图切换三段齐全、「时间线」按下；排列顺序 / 定位 / 统计条都在', async() => {
    const m = await mount()
    pinia = m.pinia
    const seg = viewSeg(m.root)
    expect(seg?.props.role).toBe('group')
    expect(segItems(seg!).map(b => b.content.trim())).toEqual(['时间线', '出场热度', '叙事结构'])
    expect(pressedOf(m.root)).toEqual(['true', 'false', 'false'])

    expect(q(m.root, '[data-view]')).toHaveLength(0)
    expect(orderSeg(m.root)).toBeDefined()
    expect(byText(m.root, 'button', '定位当前场景')).toBeDefined()
    expect(statsEl(m.root)).toBeDefined()
    expect(cards(m.root).length).toBeGreaterThan(0)
})

it('切到出场热度 / 叙事结构：渲染对应视图，排列顺序 / 定位 / 统计条收起；切回时间线全部回来', async() => {
    const m = await mount()
    pinia = m.pinia
    const timelineBody = body(m.root)
    const [timelineBtn, heatBtn, narrativeBtn] = segItems(viewSeg(m.root))

    // Enter / 空格激活按钮走的是与鼠标同一个 click
    await fire(heatBtn)
    expect(heat(m.root)).toBeDefined()
    expect(narrative(m.root)).toBeUndefined()
    expect(pressedOf(m.root)).toEqual(['false', 'true', 'false'])
    expect(orderSeg(m.root)).toBeUndefined()
    expect(byText(m.root, 'button', '定位当前场景')).toBeUndefined()
    expect(statsEl(m.root)).toBeUndefined()
    expect(m.root.content).not.toContain('故事顺序')
    expect(m.root.content).not.toContain('阅读顺序')

    // 时间线主体常驻挂载，只是藏起
    expect(body(m.root)).toBe(timelineBody)
    expect(timelineBody.style.display).toBe('none')

    await fire(narrativeBtn)
    expect(narrative(m.root)).toBeDefined()
    expect(heat(m.root)).toBeUndefined()
    expect(pressedOf(m.root)).toEqual(['false', 'false', 'true'])
    expect(timelineBody.style.display).toBe('none')

    await fire(timelineBtn)
    expect(q(m.root, '[data-view]')).toHaveLength(0)
    expect(orderSeg(m.root)).toBeDefined()
    expect(byText(m.root, 'button', '定位当前场景')).toBeDefined()
    expect(statsEl(m.root)).toBeDefined()
    expect(body(m.root)).toBe(timelineBody)
    expect(timelineBody.style.display).toBe('')
    expect(pressedOf(m.root)).toEqual(['true', 'false', 'false'])

    // 切换控件自始至终是同一批节点：键盘切完焦点还在原按钮上
    expect(segItems(viewSeg(m.root))).toEqual([timelineBtn, heatBtn, narrativeBtn])
})

it('切换控件可键盘操作：在按钮上回车即切换，切换后焦点仍在切换控件上', async() => {
    const m = await mount()
    pinia = m.pinia
    const [, heatBtn] = segItems(viewSeg(m.root))
    heatBtn.focus()
    expect(focused).toBe(heatBtn)

    // 原生按钮上按 Enter / 空格 = 派发一次 click
    await fire(heatBtn)

    expect(heat(m.root)).toBeDefined()
    expect(focused).toBe(heatBtn)
    expect(segItems(viewSeg(m.root))[1]).toBe(heatBtn)
})

// 顶栏的窄栏排布（grid areas / 容器查询）锚在这些类名与分组上，node 里量不了布局，
// 但锚点本身必须在：五个控件组一个不少、排列顺序与定位只在时间线视图
it('顶栏结构：回到正文 / 视图切换 / 诊断三个视图都在，排列顺序与定位只在时间线视图', async() => {
    const m = await mount()
    pinia = m.pinia
    const controls = (root: HostNode) => ({
        back:     byText(root, 'button', '回到正文'),
        viewSeg:  q(root, '[aria-label="视图"]')[0],
        orderSeg: q(root, '[aria-label="排列顺序"]')[0],
        locate:   byText(root, 'button', '定位当前场景'),
        diag:     byText(root, 'button', '诊断'),

        // grid areas 依赖的类名锚点（各恰好一个；order 在另两个视图下随 v-if 消失）
        backEl:      q(root, '.tl-back'),
        viewSegEl:   q(root, '.tl-view-seg'),
        orderSegEl:  q(root, '.tl-order-seg'),
        toolsEl:     q(root, '.tl-tools'),
        titleMainEl: q(root, '.tl-title-main'),
    })

    const tl = controls(m.root)
    expect(tl.back, '回到正文').toBeDefined()
    expect(tl.viewSeg).toBeDefined()
    expect(tl.orderSeg).toBeDefined()
    expect(tl.locate).toBeDefined()
    expect(tl.diag).toBeDefined()
    expect(tl.backEl).toHaveLength(1)
    expect(tl.viewSegEl).toHaveLength(1)
    expect(tl.orderSegEl).toHaveLength(1)
    expect(tl.toolsEl).toHaveLength(1)
    expect(tl.titleMainEl).toHaveLength(1)

    // 出场热度 / 叙事结构：排列顺序与定位收起，其余照常（窄栏排布在两种视图下都要成立）
    for (const mode of ['出场热度', '叙事结构'] as const) {
        await clickView(m.root, mode)
        const c = controls(m.root)
        expect(c.orderSeg, mode).toBeUndefined()
        expect(c.locate, mode).toBeUndefined()
        expect(c.back, mode).toBeDefined()
        expect(c.viewSeg, mode).toBeDefined()
        expect(c.diag, mode).toBeDefined()
        expect(c.orderSegEl, mode).toHaveLength(0)
        expect(c.viewSegEl, mode).toHaveLength(1)
        expect(c.toolsEl, mode).toHaveLength(1)
    }

    await clickView(m.root, '时间线')
    expect(controls(m.root).orderSeg).toBeDefined()
})

// ══════════════════════════════════════════════════════════════
// 往返保持
// ══════════════════════════════════════════════════════════════

it('三个视图来回切换：顺序 / 选中 / 筛选 / 滚动记忆不动，不产生任何写盘，未保存稿与冲突稿原样', async() => {
    const m = await mount()
    pinia = m.pinia
    const { store, timeline } = m

    let releaseF!: (v: unknown) => void

    // f 的保存挂起（草稿一直存在）；g 的保存撞上外部改动 → 冲突暂停
    bridge.invoke.mockImplementation(async(cmd: string, args: { fragmentId?: string } = {}) => {
        if (cmd === 'write_fragment' && args.fragmentId === 'f') {
            return new Promise(resolve => { releaseF = resolve })
        }
        if (cmd === 'write_fragment') return { status: 'conflict', disk: null }

        return baseInvoke(cmd, args)
    })
    store.editFragment('f', '我的未保存稿')
    store.editFragment('g', '冲突稿')
    await vi.advanceTimersByTimeAsync(800) // 两份草稿各自防抖到期
    expect(writes()).toBe(2)
    expect(store.conflicts.g).toBeTruthy()

    // 时间线自己的状态：阅读顺序、选中 s2、按角色筛、记住滚动位置
    timeline.setOrder('reading')
    timeline.select('s2')
    timeline.character = 'c_lin'
    timeline.rememberScroll('reading', 480)
    await settle()
    const filters = { ...timeline.filterState }

    for (const mode of ['出场热度', '叙事结构', '时间线'] as const) {
        await clickView(m.root, mode)
        await vi.advanceTimersByTimeAsync(400) // 覆盖防抖窗口的一半以上
    }
    await clickView(m.root, '叙事结构')
    await clickView(m.root, '出场热度')
    await clickView(m.root, '时间线')

    expect(timeline.order).toBe('reading')
    expect(timeline.selectedId).toBe('s2')
    expect(timeline.scrollTops.reading).toBe(480)
    expect({ ...timeline.filterState }).toEqual(filters)
    expect(m.ui.timelineOpen).toBe(true)
    expect(store.scene?.id, '切换视图不改 workspace.scene').toBe('s') // 编辑器里还是原来那一场
    expect(writes(), '切换视图不得触发任何写盘').toBe(2)
    expect(store.draftFor('f')).toMatchObject({ local: '我的未保存稿' })
    expect(store.pausedDrafts).toHaveLength(1)
    expect(store.draftFor('g')).toMatchObject({ state: 'conflict' })

    releaseF({ status: 'saved', text: '我的未保存稿\n' })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.draftFor('f')).toBeUndefined() // 放行后正常收尾，不因切换受影响
})

it('切走再切回：滚动位置恢复到原处，目标卡片还在原来的位置（渲染窗口一致）', async() => {
    const m = await mount()
    pinia = m.pinia
    const el = scroller(m.root)
    expect(rowKeys(m.root)[0]).toBe('g0') // 从顶部开始

    await userScrollTo(m.root, 900)
    const before = rowKeys(m.root)
    expect(before[0]).toBe('card:s3') // 滚下去之后窗口换了：分组标题 (68px) 与前两张卡片 (104px) 已在窗口上方
    expect(before).not.toContain('g0')
    expect(m.timeline.scrollTops.story).toBe(900) // 滚动位置已被时间线记住
    const visible = before.slice(6, 12) // 900px 处正好是第 9 行：一屏（600px）里是 s9–s14
    expect(visible).toEqual(['card:s9', 'card:s10', 'card:s11', 'card:s12', 'card:s13', 'card:s14'])

    await clickView(m.root, '出场热度')
    expect(el.scrollTop).toBe(900) // 藏起来的时候节点上的位置没动
    el.scrollTop = 0 // display:none 往返把滚动位置清零（模拟 WebView 的行为）

    await clickView(m.root, '时间线')
    expect(el.scrollTop).toBe(900)

    // 浏览器对程序设置的 scrollTop 也会派发 scroll：虚拟窗口随之回到原处
    el.dispatchEvent(new Event('scroll'))
    await settle()
    const after = rowKeys(m.root)
    expect(after[0]).toBe(before[0])
    expect(after.indexOf('card:s9')).toBe(before.indexOf('card:s9')) // 视野里的卡片在原来的位置
    for (const key of visible) expect(after).toContain(key)
})

it('切回时间线后键盘漫游照常：Tab 落点在首卡，↓ 把焦点移到下一张', async() => {
    const m = await mount()
    pinia = m.pinia
    m.timeline.select(null)
    await clickView(m.root, '叙事结构')
    await clickView(m.root, '时间线')
    await settle()

    const list = cards(m.root)
    expect(list.length).toBeGreaterThan(1)
    expect(String(list[0]!.props.tabindex)).toBe('0')
    expect(String(list[1]!.props.tabindex)).toBe('-1')

    const event = keydown('ArrowDown', list[0]!)
    fireNow(body(m.root), event)
    await settle()
    expect(event.defaultPrevented).toBe(true)
    expect(focused).toBe(list[1])
})

// ══════════════════════════════════════════════════════════════
// 容器上的滚动意图监听
// ══════════════════════════════════════════════════════════════

it('滚动意图监听跟着滚动容器走：视图往返容器不变、监听还在；容器被换掉时摘旧挂新', async() => {
    const m = await mount()
    pinia = m.pinia
    const INTENT_LISTENERS = ['keydown', 'pointerdown', 'touchmove', 'wheel']

    /** 容器上的滚动意图监听（滚轮 / 触摸 / 指针 / 翻页键），不含 v-bind / @scroll 那类模板监听 */
    const intentListeners = (el: HostNode) => el.listenerTypes.filter(t => INTENT_LISTENERS.includes(t))

    const first = scroller(m.root)
    expect(intentListeners(first)).toEqual(INTENT_LISTENERS)

    await clickView(m.root, '出场热度')
    await clickView(m.root, '时间线')
    expect(scroller(m.root)).toBe(first)
    expect(intentListeners(first)).toEqual(INTENT_LISTENERS)

    // 同路径重开：索引被清空（主体卸掉）再落回来，挂上的是新容器
    await m.store.openRoot('/book')
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    const second = scroller(m.root)
    expect(second).toBeDefined()
    expect(second).not.toBe(first)
    expect(intentListeners(first)).toEqual([]) // 旧容器上的监听摘干净
    expect(intentListeners(second!)).toEqual(INTENT_LISTENERS)

    // 筛选无结果 → 主体卸掉 → 清空筛选回来：同样是新容器，同样挂好
    m.timeline.keyword = '不存在的关键词'
    await settle()
    expect(scroller(m.root)).toBeUndefined()
    m.timeline.clearFilters()
    await settle()
    const third = scroller(m.root)
    expect(third).not.toBe(second)
    expect(intentListeners(second!)).toEqual([])
    expect(intentListeners(third!)).toEqual(INTENT_LISTENERS)
})

it('容器被换掉后，滚轮 / 翻页键仍然算「用户滚过」：定位的渲染后校正放手（不跟用户抢滚动）', async() => {
    stubLayout()
    const m = await mount()
    pinia = m.pinia
    const { timeline } = m

    /** 定位一次；`user` = 定位发起后、校正前用户滚动过（滚轮 / PageDown） */
    async function locate(user: (el: HostNode) => void): Promise<{ atLocate: number; after: number }> {
        const el = scroller(m.root)
        const atLocate = locateNow(m)
        user(el)
        await settle()

        return { atLocate, after: timeline.scrollTops.story }
    }
    const none = () => {}
    const wheel = (el: HostNode) => { el.dispatchEvent(new Event('wheel')) }
    const pageDown = (el: HostNode) => { fireNow(el, keydown('PageDown', el)) }

    // 基线：没有人动过 → 校正按真实位置补一枪
    const plain = await locate(none)
    expect(plain.after).not.toBe(plain.atLocate)
    expect(scroller(m.root).scrollTop).toBe(plain.after)

    // 用户滚过 → 校正放手
    const scrolled = await locate(wheel)
    expect(scrolled.atLocate).toBe(plain.atLocate)
    expect(scrolled.after).toBe(scrolled.atLocate)

    // 同路径重开：容器换成新的
    await m.store.openRoot('/book')
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    const fresh = scroller(m.root)
    expect(fresh).not.toBeUndefined()

    const plainAgain = await locate(none)
    expect(plainAgain.after).not.toBe(plainAgain.atLocate) // 新容器上校正机制是活的
    const pagedAgain = await locate(pageDown)
    expect(pagedAgain.after).toBe(pagedAgain.atLocate) // 翻页键同样算用户意图
})

// ══════════════════════════════════════════════════════════════
// 范围说明与索引警告（三个视图共用）
// ══════════════════════════════════════════════════════════════

it('范围说明跟筛选走，三个视图都显示；传给热度图的章节就是它说的那批', async() => {
    disk = book({ warnings: [] })
    const m = await mount()
    pinia = m.pinia
    expect(rangeText(m.root)).toBe('范围 · 全部章节 · 3 章')

    m.timeline.volume = 1
    await settle()
    expect(rangeText(m.root)).toBe('范围 · 卷一·启程 · 2 章')

    m.timeline.chapter = 'ch_02'
    await settle()
    expect(rangeText(m.root)).toBe('范围 · 第2章 夜行') // 卷章都选且匹配：范围就是这一章

    for (const mode of ['出场热度', '叙事结构', '时间线'] as const) {
        await clickView(m.root, mode)
        expect(rangeText(m.root), mode).toBe('范围 · 第2章 夜行')
    }

    // 热度图的列 = 范围说的那一章
    await clickView(m.root, '出场热度')
    const heads = heat(m.root)!.querySelectorAll('[data-chapter-id]').filter(n => n.props.role === 'columnheader')
    expect(heads.map(n => n.props['data-chapter-id'])).toEqual(['ch_02'])
})

it('有 warnings：一行可展开的提示；展开后逐条列出；没有警告时整块不占位', async() => {
    disk = book({ warnings: ['场景 s6 的时间锚无法解析，未参与排序', '章节 ch_03 引用了不存在的场景'] })
    const m = await mount()
    pinia = m.pinia
    const toggle = q(m.root, '.tl-warn-toggle')[0]
    expect(toggle).toBeDefined()
    expect(toggle.content).toContain('索引有 2 处数据问题，统计可能不完整')
    expect(toggle.content).toContain('展开')
    expect(toggle.props['aria-expanded']).toBe('false')

    // 收起时只有摘要，不出现任何一条警告原文
    expect(warnItems(m.root)).toHaveLength(0)

    // 三个视图都带着这条提示
    for (const mode of ['出场热度', '叙事结构', '时间线'] as const) {
        await clickView(m.root, mode)
        expect(q(m.root, '.tl-warn-toggle')[0].content).toContain('索引有 2 处数据问题')
    }

    await fire(toggle)
    expect(toggle.props['aria-expanded']).toBe('true')
    expect(warnItems(m.root).map(n => n.content)).toEqual(['场景 s6 的时间锚无法解析，未参与排序', '章节 ch_03 引用了不存在的场景'])
    expect(toggle.content).toContain('收起')
    expect(q(m.root, '.tl-warn-list')[0]!.props.id).toBe(toggle.props['aria-controls'])

    await fire(toggle)
    expect(warnItems(m.root)).toHaveLength(0)

    // 没有警告：不出现警告区，也不留空壳
    disk = book()
    await notify(['chapters.toml'])
    expect(q(m.root, '.tl-warn')).toHaveLength(0)
    expect(m.root.content).not.toContain('数据问题')
})

it('警告条展开着时切书：新索引来了默认收起，列的是新项目自己的警告', async() => {
    disk = book({ warnings: ['旧项目的问题'] })
    const m = await mount()
    pinia = m.pinia
    await fire(q(m.root, '.tl-warn-toggle')[0])
    expect(warnItems(m.root)).toHaveLength(1)

    disk = OTHER_BOOK
    await m.store.openRoot('/other')
    await vi.advanceTimersByTimeAsync(0)
    await settle()

    expect(q(m.root, '.tl-warn-toggle')[0]!.content).toContain('索引有 1 处数据问题')
    expect(q(m.root, '.tl-warn-toggle')[0]!.props['aria-expanded']).toBe('false')
    expect(warnItems(m.root)).toHaveLength(0)
    expect(m.root.content).not.toContain('旧项目的问题')
})

// ══════════════════════════════════════════════════════════════
// 五种状态（三个视图一致）
// ══════════════════════════════════════════════════════════════

it('空项目 / 筛选无结果 / 加载失败 三种状态文案互不相同，且都不渲染任何视图的主体', async() => {

    // 空项目：有章无场景
    disk = book({ scenes: [] })
    const empty = await mount()
    pinia = empty.pinia
    expect(stateEl(empty.root)?.content).toContain('这本书还没有场景')
    expect(stateEl(empty.root)?.content).not.toContain('没有符合条件的场景')
    expect(stateEl(empty.root)?.content).not.toContain('加载失败')
    expect(cards(empty.root)).toHaveLength(0)
    expect(q(empty.root, '[data-view]')).toHaveLength(0)

    // 一章都没有：连范围说明也不占位
    disk = book({ chapters: [], scenes: [] })
    await notify(['chapters.toml'])
    expect(stateEl(empty.root)?.content).toContain('这本书还没有场景')
    expect(rangeEl(empty.root)).toBeUndefined()
})

it('筛选无结果：时间线 / 热度图 / 叙事结构下都是同一句，清空筛选后回来', async() => {
    const m = await mount()
    pinia = m.pinia
    await userScrollTo(m.root, 900) // 先滚到中间：主体卸掉再回来时位置要放回去
    m.timeline.keyword = '不存在的关键词'
    await settle()
    expect(stateEl(m.root)?.content).toContain('没有符合条件的场景')
    expect(stateEl(m.root)?.content).not.toContain('这本书还没有场景')
    expect(stateEl(m.root)?.content).not.toContain('加载失败')
    expect(body(m.root)).toBeUndefined() // 主体整段卸掉

    for (const mode of ['出场热度', '叙事结构'] as const) {
        await clickView(m.root, mode)
        expect(stateEl(m.root)?.content).toContain('没有符合条件的场景')
        expect(q(m.root, '[data-view]')).toHaveLength(0)
    }

    await fire(byText(m.root, 'button', '清空筛选')!)
    expect(m.timeline.keyword).toBe('')
    expect(narrative(m.root)).toBeDefined() // 清空后回到当前所在的视图（叙事结构）
    expect(body(m.root)).toBeDefined() // 时间线主体也在（藏着），容器上的监听重新挂好
    expect(scroller(m.root).listenerTypes).toContain('wheel')
    expect(scroller(m.root).scrollTop).toBe(900) // 新容器从记住的位置继续
})

it('加载失败：无旧数据时整屏重试，重试成功后铺开；与空项目 / 无结果的文案分开', async() => {
    bridge.invoke.mockImplementation(async(cmd: string, args: { root?: string; sceneId?: string } = {}) => {
        if (cmd === 'timeline_overview') throw new Error('索引文件损坏')

        return baseInvoke(cmd, args)
    })
    const m = await mount(true, false)
    pinia = m.pinia
    expect(stateEl(m.root)?.content).toContain('时间线加载失败：Error: 索引文件损坏')
    expect(stateEl(m.root)?.content).not.toContain('这本书还没有场景')
    expect(stateEl(m.root)?.content).not.toContain('没有符合条件的场景')

    bridge.invoke.mockImplementation(baseInvoke)
    await fire(byText(m.root, 'button', '重试')!)
    expect(cards(m.root).length).toBeGreaterThan(0)
    expect(stateEl(m.root)).toBeUndefined()
})

it('首次加载中与无数据（项目没打开）各有明确空态，不留白', async() => {
    let release!: (v: unknown) => void
    bridge.invoke.mockImplementation((cmd: string, args: { root?: string; sceneId?: string } = {}) =>
        cmd === 'timeline_overview' ? new Promise(resolve => { release = resolve }) : baseInvoke(cmd, args))

    // 加载中：挂载组件时索引还在途
    const piniaLoading = createPinia()
    setActivePinia(piniaLoading)
    const store = useWorkspaceStore()
    const timeline = useTimelineStore()
    const ui = useUiStore()
    await store.openRoot('/book')
    ui.timelineOpen = true // 发起加载，回执先挂着
    const root = new HostNode('root')
    const app = renderer.createApp(TimelineView)
    app.use(piniaLoading)
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()
    pinia = piniaLoading
    expect(timeline.loading).toBe(true)
    expect(root.content).toContain('正在铺开时间线')
    expect(root.content).not.toContain('时间线还没有数据')

    release(book())
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    expect(timeline.loading).toBe(false)
    expect(cards(root).length).toBeGreaterThan(0)

    // 外部更新：视图关着时改了索引（只标过期）→ 再打开立即重拉；重拉在途时旧数据
    // 保留，提示「正在更新…」；回执落地后提示消失
    ui.timelineOpen = false
    store.indexVersion++
    await vi.advanceTimersByTimeAsync(0)
    expect(timeline.stale).toBe(true)
    ui.timelineOpen = true
    await vi.advanceTimersByTimeAsync(0)
    expect(timeline.stale && timeline.loading).toBe(true)
    await settle()
    expect(root.content).toContain('正在更新…')
    expect(cards(root).length).toBeGreaterThan(0)
    release(book())
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    expect(timeline.stale).toBe(false)
    expect(root.content).not.toContain('正在更新…')

    // 无数据：没有项目、不在加载、也没有错误
    const none = await mount(false)
    expect(stateEl(none.root)?.content).toContain('时间线还没有数据')
    expect(stateEl(none.root)?.content).not.toContain('正在铺开时间线')
    expect(stateEl(none.root)?.content).not.toContain('加载失败')
    expect(q(none.root, '[data-view]')).toHaveLength(0)
    disposePinia(none.pinia)
})

// ══════════════════════════════════════════════════════════════
// 刷新失败后的过期横幅（有旧数据时：内联提示 + 重试，不遮挡旧内容）
// ══════════════════════════════════════════════════════════════

/** 已加载成功，随后让下一次 timeline_overview 失败并触发一次索引刷新 */
async function mountThenFailRefresh(): Promise<Mounted> {
    const m = await mount()
    pinia = m.pinia
    bridge.invoke.mockImplementation(async(cmd: string, args: { root?: string; sceneId?: string } = {}) => {
        if (cmd === 'timeline_overview') throw new Error('索引读不出来')

        return baseInvoke(cmd, args)
    })
    m.store.indexVersion++
    await vi.advanceTimersByTimeAsync(600) // 防抖重拉 → 失败

    return m
}

it('刷新失败有旧数据：内容上方出现过期横幅（原因 + 重试），旧卡片保留、不进错误态', async() => {
    const m = await mountThenFailRefresh()
    const banner = q(m.root, '.tl-stale-banner')[0]
    expect(banner, '应有内联过期横幅').toBeDefined()
    expect(banner!.props.role).toBe('status') // 礼貌播报：不夺焦、不打断阅读
    expect(banner!.content).toContain('修改前')
    expect(banner!.content).toContain('索引读不出来')
    expect(byText(banner!, 'button', '重试')).toBeDefined()

    expect(cards(m.root).length).toBeGreaterThan(0) // 旧内容原样保留
    expect(stateEl(m.root)).toBeUndefined() // 五种主体状态不被破坏（不冒充整屏错误）
    expect(m.timeline.stale).toBe(true)
})

it('点重试：横幅退场换成「正在更新…」，成功后提示消失、内容换新', async() => {
    const m = await mountThenFailRefresh()
    let release!: (v: unknown) => void
    bridge.invoke.mockImplementation(async(cmd: string, args: { root?: string; sceneId?: string } = {}) => {
        if (cmd === 'timeline_overview') return new Promise(resolve => { release = resolve })

        return baseInvoke(cmd, args)
    })
    disk = book({ bookTitle: '重试后的新书' })
    const retry = byText(q(m.root, '.tl-stale-banner')[0]!, 'button', '重试')
    expect(retry).toBeDefined()
    await fire(retry!)

    expect(q(m.root, '.tl-stale-banner')).toHaveLength(0) // 重试期间横幅退场
    expect(m.root.content).toContain('正在更新…') // 现有「正在更新…」元素接管
    expect(cards(m.root).length).toBeGreaterThan(0) // 旧内容仍在

    release(book({ bookTitle: '重试后的新书' }))
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    expect(m.root.content).not.toContain('正在更新…')
    expect(q(m.root, '.tl-stale-banner')).toHaveLength(0)
    expect(m.timeline.overview?.bookTitle).toBe('重试后的新书')
    expect(m.timeline.stale).toBe(false)
})

it('重试再失败：横幅带着原因再次出现，内容仍是旧数据', async() => {
    const m = await mountThenFailRefresh()
    const retry = byText(q(m.root, '.tl-stale-banner')[0]!, 'button', '重试')
    expect(retry).toBeDefined()
    await fire(retry!)
    await vi.advanceTimersByTimeAsync(0)

    const banner = q(m.root, '.tl-stale-banner')[0]
    expect(banner, '重试失败后横幅应回来').toBeDefined()
    expect(banner!.content).toContain('索引读不出来')
    expect(m.timeline.overview?.bookTitle).toBe('雨夜行') // 还是旧的
    expect(m.timeline.loading).toBe(false)
    expect(cards(m.root).length).toBeGreaterThan(0)
})

it('首次加载失败（无旧数据）：只有整屏错误态与重试，不出过期横幅；重试成功后都消失', async() => {
    bridge.invoke.mockImplementation(async(cmd: string, args: { root?: string; sceneId?: string } = {}) => {
        if (cmd === 'timeline_overview') throw new Error('索引读不出来')

        return baseInvoke(cmd, args)
    })
    const m = await mount(true, false)
    pinia = m.pinia

    // 从没加载成功过就没有「修改前的内容」可言：过期横幅是刷新失败的专属提示，
    // 不得在首次失败时冒出来与整屏错误重复
    expect(stateEl(m.root)?.props['data-state']).toBe('error')
    expect(stateEl(m.root)?.content).toContain('时间线加载失败')
    expect(q(m.root, '.tl-stale-banner')).toHaveLength(0)

    bridge.invoke.mockImplementation(baseInvoke) // 后端恢复：重试应成功
    await fire(byText(m.root, 'button', '重试')!)
    expect(stateEl(m.root)).toBeUndefined()
    expect(q(m.root, '.tl-stale-banner')).toHaveLength(0)
    expect(cards(m.root).length).toBeGreaterThan(0)
})

it('索引变化但刷新成功：全程不出现过期横幅', async() => {
    const m = await mount()
    pinia = m.pinia
    disk = book({ bookTitle: '外部修改后' })
    m.store.indexVersion++
    await vi.advanceTimersByTimeAsync(600) // 防抖重拉完成
    expect(q(m.root, '.tl-stale-banner')).toHaveLength(0)
    expect(m.timeline.overview?.bookTitle).toBe('外部修改后')
    expect(m.root.content).not.toContain('过期')
})

// ══════════════════════════════════════════════════════════════
// 跳转：新视图的 enter 一律接到 timeline.enterScene
// ══════════════════════════════════════════════════════════════

it('热度图：点格子 → 列出命中场景 → 选定才发 enter；经 TimelineView 接到 timeline.enterScene，落地后关视图', async() => {
    const m = await mount()
    pinia = m.pinia
    const enterScene = vi.spyOn(m.timeline, 'enterScene')
    await clickView(m.root, '出场热度')

    // 林川；ch_01 里有 s / s3 / s5 / s7 四场
    const cell = heat(m.root)!.querySelectorAll('[data-entity-id="c_lin"]').find(n => n.props['data-chapter-id'] === 'ch_01')
    expect(cell).toBeDefined()
    await fire(cell!)
    expect(enterScene).not.toHaveBeenCalled() // 打开列表不发 enter

    const dialog = heat(m.root)!.querySelectorAll('[role="dialog"]')[0]
    const options = dialog.querySelectorAll('[data-scene-id]')
    expect(options.map(n => n.props['data-scene-id'])).toEqual(['s', 's3', 's5', 's7'])

    await fire(options[1]!)
    expect(enterScene).toHaveBeenCalledExactlyOnceWith('s3')
    expect(m.store.scene?.id).toBe('s3')
    expect(m.ui.timelineOpen).toBe(false)
})

it('叙事结构：点场景标题发 enter；经 TimelineView 接到 timeline.enterScene', async() => {
    const m = await mount()
    pinia = m.pinia
    const enterScene = vi.spyOn(m.timeline, 'enterScene')
    await clickView(m.root, '叙事结构')

    const btn = narrative(m.root)!.querySelectorAll('[data-action="enter"]').find(n => n.props['data-scene-id'] === 's2')
    expect(btn).toBeDefined()
    await fire(btn!)

    expect(enterScene).toHaveBeenCalledExactlyOnceWith('s2')
    expect(m.store.scene?.id).toBe('s2')
    expect(m.ui.timelineOpen).toBe(false)
})

it('进入正文失败：留在当前视图（视图模式不变、视图仍开着），错误由 workspace 提示', async() => {
    const m = await mount()
    pinia = m.pinia
    await clickView(m.root, '叙事结构')
    bridge.invoke.mockImplementation(async(cmd: string, args: { sceneId?: string } = {}) =>
        cmd === 'get_scene' && args.sceneId === 's2' ? Promise.reject(new Error('场景文件读不出来')) : baseInvoke(cmd, args))

    const btn = narrative(m.root)!.querySelectorAll('[data-action="enter"]').find(n => n.props['data-scene-id'] === 's2')
    await fire(btn!)
    await vi.advanceTimersByTimeAsync(0)

    expect(ElMessage.error).toHaveBeenCalledWith('Error: 场景文件读不出来')
    expect(m.store.scene?.id).toBe('s')
    expect(m.ui.timelineOpen).toBe(true)
    expect(narrative(m.root)).toBeDefined() // 还在叙事结构里
    expect(pressedOf(m.root)).toEqual(['false', 'false', 'true'])
})

// ══════════════════════════════════════════════════════════════
// 切书 / 同路径重开 / 外部更新：派生值跟随新索引
// ══════════════════════════════════════════════════════════════

it('切书：视图模式保持，范围说明与热度图的列换成新项目；索引清空期间不渲染旧项目的数据', async() => {
    const m = await mount()
    pinia = m.pinia
    m.timeline.volume = 1
    await clickView(m.root, '出场热度')
    expect(rangeText(m.root)).toBe('范围 · 卷一·启程 · 2 章')

    let release!: (v: unknown) => void
    disk = OTHER_BOOK
    bridge.invoke.mockImplementation((cmd: string, args: { root?: string; sceneId?: string } = {}) =>
        cmd === 'timeline_overview' ? new Promise(resolve => { release = resolve }) : baseInvoke(cmd, args))
    await m.store.openRoot('/other')
    await settle()

    // 新索引还在途：没有范围、没有热度图，也没有旧项目的任何章节 / 场景
    expect(rangeEl(m.root)).toBeUndefined()
    expect(heat(m.root)).toBeUndefined()
    expect(q(m.root, '[data-chapter-id]')).toHaveLength(0)
    expect(m.root.content).not.toContain('雨夜行')
    expect(pressedOf(m.root)).toEqual(['false', 'true', 'false']) // 视图模式是偏好：保持

    release(OTHER_BOOK)
    await vi.advanceTimersByTimeAsync(0)
    await settle()
    expect(heatHeads(m.root).map(n => n.props['data-chapter-id'])).toEqual(['x_01', 'x_02'])
    expect(rangeText(m.root)).toBe('范围 · 全部章节 · 2 章') // 筛选已清：不再带着旧项目的卷
    expect(m.timeline.volume).toBeNull()
})

it('同路径重开（sessionVersion 变化）：范围与叙事结构的章换成重开后的索引', async() => {
    const m = await mount()
    pinia = m.pinia
    await clickView(m.root, '叙事结构')
    const chapterIds = () =>
        narrative(m.root)!.querySelectorAll('[data-chapter-state]').map(n => n.props['data-chapter-id'])
    expect([...new Set(chapterIds())]).toEqual(['ch_01', 'ch_02', 'ch_03'])
    const session = m.store.sessionVersion

    disk = REOPENED_BOOK
    await m.store.openRoot('/book')
    await vi.advanceTimersByTimeAsync(0)
    await settle()

    expect(m.store.sessionVersion).toBe(session + 1)
    expect([...new Set(chapterIds())]).toEqual(['ch_01', 'ch_02'])
    expect(rangeText(m.root)).toBe('范围 · 全部章节 · 2 章')
})

it('外部更新：indexVersion 变化 → 重拉后可见集合与章节范围跟着新索引；被删空的章保留为空章', async() => {
    const m = await mount()
    pinia = m.pinia
    await clickView(m.root, '出场热度')
    const columnState = (id: string) =>
        heat(m.root)!.querySelectorAll('[data-chapter-id]').find(n => n.props.role === 'columnheader' && n.props['data-chapter-id'] === id)!.props.class
    expect(columnState('ch_02')).toContain('is-visible')
    expect(overviews()).toBe(1)

    // 外部删掉了第二章的全部场景（索引重排阅读序号，第二章整章消失）
    disk = book({ scenes: SCENES.filter(s => s.chapterId !== 'ch_02').map((s, i) => ({ ...s, readingIndex: i })) })
    await notify(['fragments/s2_0001.md'])
    expect(overviews()).toBe(2)
    expect(m.timeline.visibleIndices).toHaveLength(13) // 20 − 第二章的 7 场
    expect(columnState('ch_02')).toContain('is-empty') // 空章：位置保留
    expect(rangeText(m.root)).toBe('范围 · 全部章节 · 3 章')

    // 只看第二章：它没有场景 → 筛选无结果（三个视图一致），但范围仍是这一章
    m.timeline.chapter = 'ch_02'
    await settle()
    expect(stateEl(m.root)?.content).toContain('没有符合条件的场景')
    expect(rangeText(m.root)).toBe('范围 · 第2章 夜行')
})

it('外部删除已筛选的章：章筛选清空、范围文案换成剩余章节口径（章号用新阅读序）', async() => {
    const m = await mount()
    pinia = m.pinia
    m.timeline.chapter = 'ch_02'
    await settle()
    expect(rangeText(m.root)).toBe('范围 · 第2章 夜行')

    // 第二章整章被删（不是被删空）：索引只剩两章，章号按新阅读序重排
    disk = book({
        chapters: CHAPTERS.filter(c => c.id !== 'ch_02'),
        scenes:   SCENES.filter(s => s.chapterId !== 'ch_02').map((s, i) => ({ ...s, readingIndex: i })),
    })
    await notify(['fragments/s2_0001.md'])
    expect(m.timeline.chapter).toBeNull()
    expect(rangeText(m.root)).toBe('范围 · 全部章节 · 2 章')
    expect(m.root.content).not.toContain('没有符合条件的场景')
    expect(m.timeline.visibleIndices).toHaveLength(13)
})

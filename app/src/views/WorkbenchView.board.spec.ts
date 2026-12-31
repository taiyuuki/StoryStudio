// @vitest-environment merge-test
// 工作台接入层 — 伏笔追踪看板的覆盖 / inert / 互斥 / 焦点 / 重挂载回归
// （Vue 自定义渲染器，宿主节点自己提供）
//
// 子组件全部 mock 成极简桩（保住 class / inert 的透传与 v-show 指令语义即可）；
// ThreadBoard 也换成记录 vnode key 的桩——「:key 随会话变化重新挂载」直接断言
// 每次重挂载记下的 key。真实 Pinia（workspace + ui + threadBoard），只在 Tauri
// 边界 mock invoke。
//
// 说明：宿主节点的写法参考 threadboard/ThreadBoard.mount.spec.ts 的极简 HostNode
// （那份文件不归本目录所有，这里独立实现一份，不从它 import）。
import { createRenderer, getCurrentInstance, h, nextTick, onMounted } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

// ThreadBoard 桩每次挂载记下自己的 vnode key：:key 变了必有新条目
const boardKeys = vi.hoisted(() => ([] as unknown[]))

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
    ElMessageBox: {},
}))
vi.mock('@/stores/book', () => ({ useBookStore: () => ({ running: false }) }))
vi.mock('vue-router', () => ({ useRouter: () => ({ replace: vi.fn() }) }))

vi.mock('@/components/workbench/StructureTree.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'structure-tree', render: () => h('div', { 'data-stub': 'structure-tree' }) } }
})
vi.mock('@/components/workbench/SceneEditor.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'scene-editor', render: () => h('div', { 'data-stub': 'scene-editor' }) } }
})
vi.mock('@/components/workbench/RightDock.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'right-dock', render: () => h('div', { 'data-stub': 'right-dock' }) } }
})
vi.mock('@/components/workbench/SearchDialog.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'search-dialog', render: () => h('div', { 'data-stub': 'search-dialog' }) } }
})
vi.mock('@/components/workbench/ChapterReadView.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'chapter-read', render: () => h('div', { 'data-stub': 'chapter-read' }) } }
})
vi.mock('@/components/workbench/timeline/TimelineView.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'timeline-view', render: () => h('div', { 'data-stub': 'timeline-view' }) } }
})
vi.mock('@/components/common/UndoToast.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'undo-toast', render: () => h('div', { 'data-stub': 'undo-toast' }) } }
})
vi.mock('@/components/workbench/replace/ReplaceView.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'replace-view', inheritAttrs: false, setup: (_p: unknown, { attrs }: { attrs: Record<string, unknown> }) => () => h('section', { 'data-view': 'replace', ...attrs }) } }
})
vi.mock('@/components/workbench/review/ReviewView.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'review-view', inheritAttrs: false, setup: (_p: unknown, { attrs }: { attrs: Record<string, unknown> }) => () => h('section', { 'data-view': 'review', ...attrs }) } }
})
vi.mock('@/components/workbench/threadboard/ThreadBoard.vue', () => ({
    default: {
        name:         'ThreadBoardStub',
        props:        ['overview', 'loading', 'error', 'stale', 'currentSceneId'],
        inheritAttrs: false,
        setup(
            props: { overview: unknown, loading: boolean, error: string, stale: boolean, currentSceneId: string | null },
            { attrs }: { attrs: Record<string, unknown> },
        ) {
            const inst = getCurrentInstance()
            onMounted(() => { boardKeys.push(inst?.vnode.key) })

            // props 镜像成 data-* 落在根节点上，供接线断言读取；事件处理器经 attrs 透传
            return () => h('section', {
                'data-view':          'thread-board',
                'data-overview':      props.overview === null ? 'null' : 'set',
                'data-loading':       String(props.loading),
                'data-error':         props.error,
                'data-stale':         String(props.stale),
                'data-current-scene': props.currentSceneId ?? '',
                ...attrs,
            })
        },
    },
}))

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import WorkbenchView from './WorkbenchView.vue'
import { useThreadBoardStore } from '@/stores/threadBoard'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { SceneDetailDto, WorkspaceDto } from '@/api/backend'

// ── 宿主节点：只有树形结构与 props，没有任何布局 ──────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    style:    Record<string, string> = {}

    constructor(public tag: string, public _text = '') {
        super()

        // 渲染器只在更新时调 setText，初始文本在 createText 的参数里，直接落进 text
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

const byStub = (root: HostNode, marker: string) =>
    descendants(root).find(n => n.props['data-stub'] === marker)
const boardSection = (root: HostNode) =>
    descendants(root).find(n => n.props['data-view'] === 'thread-board')

function sceneDetail(id: string, chapterId: string): SceneDetailDto {
    return {
        id,
        chapterId,
        chapterTitle:        '一章',
        title:               '甲',
        pov:                 null,
        mood:                null,
        function:            null,
        summary:             null,
        storyTime:           null,
        unreadableFragments: [],
        fragments:           [],
    }
}

let windowListeners: Map<string, (e: unknown) => void>

/** 已打开项目的工作台：ws / scene 直接赋值（openRoot 的路径由 store 规格覆盖） */
async function mountWorkbench() {
    const pinia = createPinia()
    setActivePinia(pinia)
    boardKeys.length = 0
    windowListeners = new Map()
    vi.stubGlobal('window', {
        addEventListener:    (type: string, cb: (e: unknown) => void) => { windowListeners.set(type, cb) },
        removeEventListener: (type: string) => { windowListeners.delete(type) },
    })

    // afterEach / onTestFinished 会 unstubAllGlobals：localStorage 每轮都要重新挂回共享 map
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
        clear:      () => stubs.clear(),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'thread_board_overview') {
            return new Promise((_resolve, reject) => { setTimeout(() => reject(new Error('no fetch expected')), 0) })
        }

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    const store = useWorkspaceStore()
    store.root = '/book'
    store.ws = {
        root:           '/book',
        name:           '书',
        bookId:         'b_root',
        chapters:       [{ id: 'ch_01', title: '一章', scenes: [{ id: 'sc_12_1', chapterId: 'ch_12', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     1,
    } as unknown as WorkspaceDto
    store.scene = sceneDetail('sc_12_1', 'ch_12')

    const root = new HostNode('root')
    const app = renderer.createApp(WorkbenchView)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
        vi.unstubAllGlobals()
    })
    await settle()

    return { root, store, ui: useUiStore() }
}

it('未打开过看板不挂载；首开挂载（焦点移入、tabindex 透传）；关闭后常驻只藏不卸', async() => {
    const { root, ui } = await mountWorkbench()
    expect(boardSection(root)).toBeUndefined() // 未打开过：不挂载
    expect(boardKeys).toHaveLength(0)

    ui.boardOpen = true
    await settle()
    const el = boardSection(root)
    expect(el, '打开后看板应挂载').toBeDefined()
    expect(boardKeys).toEqual(['/book|0']) // :key = root|sessionVersion
    expect(String(el!.props.tabindex)).toBe('-1') // 透传：焦点可移进看板
    expect(el!.style.display).toBeUndefined()

    ui.boardOpen = false
    await settle()
    expect(boardSection(root), '关闭后仍常驻（v-show 藏，不卸载）').toBeDefined()
    expect(el!.style.display).toBe('none')
    expect(boardKeys).toEqual(['/book|0']) // 没有重挂：筛选 / 展开态保留

    ui.boardOpen = true
    await settle()
    expect(el!.style.display).toBeUndefined() // 重开展示
})

it('看板打开时编辑器 inert；关掉恢复；时间线打开同样 inert', async() => {
    const { root, ui } = await mountWorkbench()
    const editor = () => byStub(root, 'scene-editor')!
    expect(editor().props.inert).toBe(false)

    ui.boardOpen = true
    await settle()
    expect(editor().props.inert).toBe(true)

    ui.boardOpen = false
    await settle()
    expect(editor().props.inert).toBe(false)

    ui.timelineOpen = true
    await settle()
    expect(editor().props.inert).toBe(true) // 时间线覆盖期间同样不可编辑
    expect(byStub(root, 'timeline-view')!.style.display).toBeUndefined()
})

it('互斥：打开时间线关看板、打开看板关时间线（watcher 兜底，入口怎么写都成立）', async() => {
    const { root, ui } = await mountWorkbench()

    // 看板先开；StructureTree / SceneEditor 按钮是直接翻转 timelineOpen 的
    ui.boardOpen = true
    await settle()
    ui.timelineOpen = true
    await settle()
    expect(ui.boardOpen).toBe(false)
    expect(ui.timelineOpen).toBe(true)
    expect(byStub(root, 'timeline-view')!.style.display).toBeUndefined()
    expect(boardSection(root)!.style.display).toBe('none')

    ui.boardOpen = true // 看板入口
    await settle()
    expect(ui.timelineOpen).toBe(false) // 反向：打开看板关掉时间线
    expect(ui.boardOpen).toBe(true)
})

it('Ctrl/Cmd+Shift+T 在看板开着时也能切到时间线（窗口级快捷键照旧）', async() => {
    const { ui } = await mountWorkbench()
    const keydown = windowListeners.get('keydown')
    expect(keydown, 'WorkbenchView 应在窗口上挂快捷键').toBeTypeOf('function')

    ui.boardOpen = true
    await settle()
    keydown!({ isComposing: false, ctrlKey: true, shiftKey: true, key: 'T', preventDefault() {} })
    await settle()
    expect(ui.timelineOpen).toBe(true)
    expect(ui.boardOpen).toBe(false)
})

it(':key 随会话变化（root | sessionVersion）重新挂载，清掉看板内的临时状态', async() => {
    const { store, ui } = await mountWorkbench()
    ui.boardOpen = true
    await settle()
    expect(boardKeys).toEqual(['/book|0'])

    store.sessionVersion++ // 同路径重开（GitPanel 恢复存档等）
    await settle()
    expect(boardKeys).toEqual(['/book|0', '/book|1']) // 重新挂载

    store.root = '/book2' // 换书
    await settle()
    expect(boardKeys).toEqual(['/book|0', '/book|1', '/book2|1'])
})

it('覆盖层接线：enter / pickChapter / retry 事件各自回到 store 对应动作', async() => {
    const { root, store, ui } = await mountWorkbench()
    const board = useThreadBoardStore()
    vi.useFakeTimers()
    onTestFinished(() => { vi.useRealTimers() }) // 不把假计时器漏给后面的用例
    const pending: ((value: unknown) => void)[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'thread_board_overview') return new Promise(resolve => { pending.push(resolve) })

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    const minimalOverview = {
        reference:  { source: 'none', sceneId: null, chapterId: null, chapterNo: null, totalChapters: 1 },
        chapters:   [{ id: 'ch_02', title: '二章', volumeOrder: 1 }],
        threads:    [],
        thresholds: { main: 10, minor: 20 },
        warnings:   [],
    }
    ui.boardOpen = true
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(1)
    pending[0](minimalOverview)
    await vi.advanceTimersByTimeAsync(0)
    const el = boardSection(root)!

    // retry 事件 → store.retry（= 立即重拉，不等防抖）
    const retry = el.props.onRetry as () => void
    retry()
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(2) // retry 自己发的请求，没有防抖延迟
    pending[1](minimalOverview)
    await vi.advanceTimersByTimeAsync(0)

    // pickChapter 事件 → store.pickChapter：手选章生效，以章为参照重拉（防抖）
    const pick = el.props.onPickChapter as (id: string) => void
    pick('ch_02')
    expect(board.pickedChapter).toBe('ch_02')
    expect(board.reference).toEqual({ scene: null, chapter: 'ch_02' })
    await vi.advanceTimersByTimeAsync(200)
    expect(pending).toHaveLength(3)
    pending[2](minimalOverview)
    await vi.advanceTimersByTimeAsync(0)

    // enter 事件 → store.enter：场景真的切过去才关看板（切不过去看板保持，见 store 规格）
    bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
        if (cmd === 'get_scene') {
            return Promise.resolve({
                id:                  args.sceneId,
                chapterId:           'ch_09',
                chapterTitle:        '九章',
                title:               '甲',
                pov:                 null,
                mood:                null,
                function:            null,
                summary:             null,
                storyTime:           null,
                unreadableFragments: [],
                fragments:           [],
            })
        }

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    const enter = el.props.onEnter as (id: string) => void
    enter('sc_09_2')
    await vi.advanceTimersByTimeAsync(0)
    expect(store.scene?.id).toBe('sc_09_2') // 跳转是走 selectScene，不是改参照
    expect(ui.boardOpen).toBe(false) // 场景切过去 → 关看板
})

it('覆盖层接线：store 的状态传给看板，refresh / close 事件回到 store', async() => {
    const { root, ui } = await mountWorkbench()
    const board = useThreadBoardStore()
    const pending: ((value: unknown) => void)[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'thread_board_overview') return new Promise(resolve => { pending.push(resolve) })

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    ui.boardOpen = true
    await settle()
    expect(pending).toHaveLength(1) // 打开即拉取

    const el = boardSection(root)!
    expect(el.props['data-loading']).toBe('true')
    expect(el.props['data-error']).toBe('')
    expect(el.props['data-stale']).toBe('false')
    expect(el.props['data-current-scene']).toBe('sc_12_1')

    pending[0]({
        reference:  { source: 'none', sceneId: null, chapterId: null, chapterNo: null, totalChapters: 1 },
        chapters:   [],
        threads:    [],
        thresholds: { main: 10, minor: 20 },
        warnings:   [],
    })
    await settle()
    expect(el.props['data-loading']).toBe('false')
    expect(el.props['data-overview']).toBe('set')

    // refresh 事件 → store 立即重拉
    const refresh = el.props.onRefresh as () => void
    refresh()
    await settle()
    expect(pending).toHaveLength(2)

    // close 事件 → 收起看板
    const close = el.props.onClose as () => void
    close()
    await settle()
    expect(ui.boardOpen).toBe(false)
    expect(el.style.display).toBe('none')
    expect(board.stale).toBe(false)
})

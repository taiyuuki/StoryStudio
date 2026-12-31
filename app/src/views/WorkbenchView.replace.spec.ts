// @vitest-environment merge-test
// 工作台接入层 — 查找替换工作台的覆盖 / inert / 互斥 / 焦点回归
// （Vue 自定义渲染器，宿主节点自己提供；结构同 WorkbenchView.review.spec.ts）
//
// 子组件全部 mock 成极简桩（保住 class / inert / tabindex 的透传与 v-show 语义）；
// ReplaceView 桩记录挂载次数——「关闭再开不卸载」直接数挂载。真实 Pinia
// （workspace + ui + review + replace + threadBoard），只在 Tauri 边界 mock invoke。
//
// 说明：宿主节点的写法参考 WorkbenchView.review.spec.ts 的先例（那份文件不归
// 本任务所有，这里独立实现一份，不从它 import）。
import { createRenderer, getCurrentInstance, h, nextTick, onMounted } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

// ReplaceView 桩每次挂载记一笔：关掉再开若重挂，计数会涨
const replaceMounts = vi.hoisted(() => ([] as unknown[]))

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
vi.mock('@/components/workbench/threadboard/ThreadBoard.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'thread-board', inheritAttrs: false, setup: (_p: unknown, { attrs }: { attrs: Record<string, unknown> }) => () => h('section', { 'data-view': 'thread-board', ...attrs }) } }
})
vi.mock('@/components/workbench/review/ReviewView.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'review-view', inheritAttrs: false, setup: (_p: unknown, { attrs }: { attrs: Record<string, unknown> }) => () => h('section', { 'data-view': 'review', ...attrs }) } }
})
vi.mock('@/components/workbench/replace/ReplaceView.vue', () => ({
    default: {
        name:         'ReplaceViewStub',
        inheritAttrs: false,
        setup(_props: unknown, { attrs }: { attrs: Record<string, unknown> }) {
            const inst = getCurrentInstance()
            onMounted(() => { replaceMounts.push(inst?.vnode.key ?? null) })

            // attrs 透传（class wb-replace / tabindex / v-show 由宿主层操作）
            return () => h('section', { 'data-view': 'replace', ...attrs })
        },
    },
}))

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import WorkbenchView from './WorkbenchView.vue'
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
const replaceSection = (root: HostNode) =>
    descendants(root).find(n => n.props['data-view'] === 'replace')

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

/** 已打开项目的工作台：ws / scene 直接赋值（openRoot 的路径由 store 规格覆盖）。
 *  mac = true 时在挂载前把 navigator.userAgent 换成 Mac（isMac 在 setup 里求值一次） */
async function mountWorkbench(opts: { mac?: boolean } = {}) {
    const pinia = createPinia()
    setActivePinia(pinia)
    replaceMounts.length = 0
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

    // navigator 在 Node 上是可配置的只读 getter：defineProperty 覆盖，测完还原
    let restoreNavigator: (() => void) | null = null
    if (opts.mac) {
        const desc = Object.getOwnPropertyDescriptor(globalThis, 'navigator')
        Object.defineProperty(globalThis, 'navigator', {
            value:        { userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)' },
            configurable: true,
            writable:     true,
        })
        restoreNavigator = () => {
            if (desc) Object.defineProperty(globalThis, 'navigator', desc)
            else delete (globalThis as unknown as Record<string, unknown>).navigator
        }
    }

    bridge.invoke.mockImplementation((cmd: string) => Promise.reject(new Error(`unexpected: ${cmd}`)))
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
        restoreNavigator?.()
    })
    await settle()

    return { root, store, ui: useUiStore(), windowListeners }
}

it('未打开过查找替换不挂载；首开挂载（焦点 / tabindex / class 透传）；关闭后常驻只藏不卸', async() => {
    const { root, ui } = await mountWorkbench()
    expect(replaceSection(root)).toBeUndefined() // 未打开过：不挂载
    expect(replaceMounts).toHaveLength(0)

    ui.replaceOpen = true
    await settle()
    const el = replaceSection(root)
    expect(el, '打开后查找替换工作台应挂载').toBeDefined()
    expect(replaceMounts).toHaveLength(1)
    expect(String(el!.props.tabindex)).toBe('-1') // 透传：焦点可移进工作台
    expect(String(el!.props.class).split(/\s+/)).toContain('wb-replace') // 覆盖定位类
    expect(el!.style.display).toBeUndefined()

    ui.replaceOpen = false
    await settle()
    expect(replaceSection(root), '关闭后仍常驻（v-show 藏，不卸载）').toBeDefined()
    expect(el!.style.display).toBe('none')
    expect(replaceMounts).toHaveLength(1) // 没有重挂：条件 / 勾选 / 游标保留

    ui.replaceOpen = true
    await settle()
    expect(el!.style.display).toBeUndefined() // 重开展示
    expect(replaceMounts).toHaveLength(1)
})

it('查找替换打开时编辑器 inert；关闭恢复', async() => {
    const { root, ui } = await mountWorkbench()
    const editor = () => byStub(root, 'scene-editor')!
    expect(editor().props.inert).toBe(false)

    ui.replaceOpen = true
    await settle()
    expect(editor().props.inert).toBe(true)

    ui.replaceOpen = false
    await settle()
    expect(editor().props.inert).toBe(false)
})

it('互斥：打开查找替换关时间线 / 看板 / 审稿；反向三者都关查找替换', async() => {
    const { root, ui } = await mountWorkbench()

    // 时间线 + 看板 + 审稿先开，再开查找替换：全被关掉
    ui.timelineOpen = true
    ui.boardOpen = true
    ui.reviewOpen = true
    await settle()
    ui.replaceOpen = true
    await settle()
    expect(ui.replaceOpen).toBe(true)
    expect(ui.timelineOpen).toBe(false)
    expect(ui.boardOpen).toBe(false)
    expect(ui.reviewOpen).toBe(false)
    expect(replaceSection(root)!.style.display).toBeUndefined()

    // 反向：审稿开着时打开审稿外的覆盖层，查找替换被关
    ui.timelineOpen = true
    await settle()
    expect(ui.replaceOpen).toBe(false)
    expect(ui.timelineOpen).toBe(true)

    ui.replaceOpen = true
    await settle()
    ui.boardOpen = true
    await settle()
    expect(ui.replaceOpen).toBe(false)
    expect(ui.boardOpen).toBe(true)

    ui.replaceOpen = true
    await settle()
    ui.reviewOpen = true
    await settle()
    expect(ui.replaceOpen).toBe(false)
    expect(ui.reviewOpen).toBe(true)
})

it('快捷键：非 Mac Ctrl+H 开关查找替换', async() => {
    const { ui, windowListeners } = await mountWorkbench()
    const dispatch = (e: Record<string, unknown>): void => {
        (windowListeners.get('keydown') as (e: unknown) => void)({
            isComposing:    false,
            ctrlKey:        false,
            metaKey:        false,
            shiftKey:       false,
            altKey:         false,
            preventDefault: () => {},
            ...e,
        })
    }

    // Node 的 navigator.userAgent 无 mac（非 Mac 分支）
    dispatch({ ctrlKey: true, key: 'h' })
    expect(ui.replaceOpen).toBe(true)
    dispatch({ ctrlKey: true, key: 'h' })
    expect(ui.replaceOpen).toBe(false)

    // 时间线快捷键不受影响
    dispatch({ ctrlKey: true, shiftKey: true, key: 'T' })
    expect(ui.timelineOpen).toBe(true)
    expect(ui.replaceOpen).toBe(false)
})

it('快捷键：Mac 下 Alt+Cmd+F 开关；Cmd+H 不拦截（不 preventDefault、不打开）', async() => {
    const { ui, windowListeners } = await mountWorkbench({ mac: true })
    const dispatch = (e: Record<string, unknown>): void => {
        (windowListeners.get('keydown') as (e: unknown) => void)({
            isComposing:    false,
            ctrlKey:        false,
            metaKey:        false,
            shiftKey:       false,
            altKey:         false,
            preventDefault: () => {},
            ...e,
        })
    }

    // Option+F 的 e.key 是 'ƒ'，按物理键位 code 判
    dispatch({ metaKey: true, altKey: true, code: 'KeyF', key: 'ƒ' })
    expect(ui.replaceOpen).toBe(true)
    dispatch({ metaKey: true, altKey: true, code: 'KeyF', key: 'ƒ' })
    expect(ui.replaceOpen).toBe(false)

    // Mac 下 Cmd+H 交给系统隐藏窗口：不拦截、不打开
    const preventDefault = vi.fn();
    (windowListeners.get('keydown') as (e: unknown) => void)({
        isComposing: false,
        ctrlKey:     false,
        metaKey:     true,
        shiftKey:    false,
        altKey:      false,
        key:         'h',
        preventDefault,
    })
    expect(preventDefault).not.toHaveBeenCalled()
    expect(ui.replaceOpen).toBe(false)

    // Mac 上 Ctrl+H 不再是快捷键（留给非 Mac）
    dispatch({ ctrlKey: true, key: 'h' })
    expect(ui.replaceOpen).toBe(false)
})

it('快捷键：输入法组合期间与整章阅读覆盖时都不响应', async() => {
    const { ui, windowListeners } = await mountWorkbench()
    const dispatch = (e: Record<string, unknown>): void => {
        (windowListeners.get('keydown') as (e: unknown) => void)({
            isComposing:    false,
            ctrlKey:        false,
            metaKey:        false,
            shiftKey:       false,
            altKey:         false,
            preventDefault: () => {},
            ...e,
        })
    }

    dispatch({ isComposing: true, ctrlKey: true, key: 'h' })
    expect(ui.replaceOpen).toBe(false)

    // 整章阅读盖在最上层：不响应覆盖层快捷键（时间线同规则）
    ui.chapterRead = 'ch_01'
    dispatch({ ctrlKey: true, key: 'h' })
    expect(ui.replaceOpen).toBe(false)
    dispatch({ ctrlKey: true, shiftKey: true, key: 'T' })
    expect(ui.timelineOpen).toBe(false)
    ui.chapterRead = null

    dispatch({ ctrlKey: true, key: 'h' })
    expect(ui.replaceOpen).toBe(true)
})

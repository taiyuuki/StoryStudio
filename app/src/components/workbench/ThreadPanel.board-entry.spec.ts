// @vitest-environment merge-test
// 线索面板的「伏笔追踪」入口 — 打开看板的接线回归（Vue 自定义渲染器挂真实组件）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 环境生成客户端 render 函数，把
// ThreadPanel 挂到自带的宿主节点上，直接调用编译产物放在节点上的事件处理器来
// 模拟点击。钉住的行为：头部动作区有「伏笔追踪」按钮，点击只把 ui.boardOpen
// 置真（不动时间线），看板开着时入口仍在（重复点击无害）。
//
// 说明：宿主节点的写法参考 threadboard/ThreadBoard.mount.spec.ts 的极简 HostNode
// （那份文件不归本目录所有，这里独立实现一份，不从它 import）。
import { createRenderer, h, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

// ui store 在模块加载期就读 localStorage（persist 配置）：必须先于 import 打桩。
// 本文件不会 unstubAllGlobals，打一次桩即可全程使用
vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))
vi.mock('@/stores/book', () => ({ useBookStore: () => ({ running: false }) }))
vi.mock('./KnowledgeMatrixDialog.vue', () => ({ default: { name: 'KnowledgeMatrixDialogStub', render: () => h('div', { 'data-stub': 'matrix-dialog' }) } }))

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ThreadPanel from './ThreadPanel.vue'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorkspaceDto } from '@/api/backend'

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

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag}（${String(node.props['data-action'] ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

/** 空书的最小 WorkspaceDto（列表空态渲染路径最短） */
function emptyProject(): WorkspaceDto {
    return {
        root:           '/book',
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      '书',
        chapters:       [],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     0,
    } as unknown as WorkspaceDto
}

async function mountPanel(): Promise<{ root: HostNode, ui: ReturnType<typeof useUiStore> }> {
    const pinia = createPinia()
    setActivePinia(pinia)

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建store 时就会
    // 连带建 ui，必须在任何 store 之前静默
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'get_chapter_outline') return Promise.resolve({ volumes: [] })

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    const store = useWorkspaceStore()
    store.root = '/book'
    store.ws = emptyProject()
    const ui = useUiStore()

    const root = new HostNode('root')
    const app = renderer.createApp(ThreadPanel)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, ui }
}

const byAction = (root: HostNode, action: string) =>
    descendants(root).find(n => n.props['data-action'] === action)

it('头部动作区有「伏笔追踪」入口，点击把 ui.boardOpen 置真', async() => {
    const { root, ui } = await mountPanel()
    expect(ui.boardOpen).toBe(false)

    const button = byAction(root, 'thread-board')
    expect(button, '线索面板头部应有伏笔追踪入口').toBeDefined()
    expect(button!.tag).toBe('button')

    handler(button!, 'onClick')()
    await settle()
    expect(ui.boardOpen).toBe(true)
    expect(ui.timelineOpen).toBe(false) // 只开看板，不碰时间线
})

it('看板开着时入口仍在且可重复点击（幂等，不收起看板）', async() => {
    const { root, ui } = await mountPanel()
    ui.boardOpen = true
    await settle()

    const button = byAction(root, 'thread-board')
    handler(button!, 'onClick')()
    await settle()
    expect(ui.boardOpen).toBe(true)
})

it('认知矩阵与新线索入口照旧：与看板入口并存，各自只动自己的状态', async() => {
    const { root, ui } = await mountPanel()
    expect(byAction(root, 'thread-board')).toBeDefined()

    const matrix = descendants(root).find(n => n.tag === 'button' && n.content.includes('认知矩阵'))
    handler(matrix!, 'onClick')() // matrixOpen = true，与 ui.boardOpen 无关
    await settle()
    expect(ui.boardOpen).toBe(false)

    handler(byAction(root, 'thread-board')!, 'onClick')()
    await settle()
    expect(ui.boardOpen).toBe(true)
})

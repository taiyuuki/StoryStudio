// @vitest-environment merge-test
// 进度面板的右栏接线 — 容器把 store 接到只读看板的回归（Vue 自定义渲染器挂真实组件）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 环境生成客户端 render 函数，把
// ProgressPanel 挂到自带的宿主节点上，直接调用编译产物放在节点上的事件处理器
// 来模拟用户操作。钉住的行为：ui.togglePanel('progress') 打开面板 → 立即拉取
// 并渲染看板内容；点行上的「继续写作」触发 enter（selectScene 切场景）且面板
// 保持打开——加载 / 过期 / 失败的编排语义在 stores/progress.spec.ts 里，
// 这里只看接线。
//
// 说明：宿主节点的写法参考 ThreadPanel.board-entry.spec.ts 的极简 HostNode
// （那份文件不归本目录所有，这里独立实现一份，不从它 import）。
import { createRenderer, nextTick } from 'vue'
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

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ProgressPanel from './ProgressPanel.vue'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ProgressOverviewDto, SceneDetailDto, WorkspaceDto } from '@/api/backend'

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

const byAction = (root: HostNode, action: string) =>
    descendants(root).find(n => n.props['data-action'] === action)

const boardCalls = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'progress_overview')

/** 进度快照：一行有正文的章，目标场景 sc_target（0 字 → 「继续写作」补空） */
function overview(): ProgressOverviewDto {
    return {
        bookTitle:          '雨夜行',
        targetWords:        1000,
        chapterTargetWords: null,
        totalWords:         12,
        chapterCount:       1,
        sceneCount:         1,
        plan:               { total: 1, planned: 0, writing: 1, completed: 0 },
        volumes:            [],
        chapters:           [{
            chapterId:          'ch_01',
            title:              '渡口',
            readingIndex:       0,
            volumeOrder:        0,
            wordCount:          12,
            fragmentCount:      2,
            scenes:             [{ id: 'sc_target', chapterId: 'ch_01', title: '夜泊', fragmentCount: 2, wordCount: 12 }],
            plan:               { index: 1, title: '渡口', status: 'writing', summary: null, goal: null, beats: [], hook: null, notes: null },
            duplicatePlanCount: 0,
        }],
        warnings: [],
        complete: true,
    }
}

function projectData(): WorkspaceDto {
    return {
        root:           '/book',
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      '雨夜行',
        chapters:       [{ id: 'ch_01', title: '渡口', scenes: [{ id: 'sc_target', chapterId: 'ch_01', title: '夜泊', pov: null, mood: null, summary: null, fragmentCount: 2, wordCount: 12 }] }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     12,
    } as unknown as WorkspaceDto
}

function sceneDetail(id: string): SceneDetailDto {
    return {
        id,
        chapterId:           'ch_01',
        chapterTitle:        '渡口',
        title:               '夜泊',
        pov:                 null,
        mood:                null,
        function:            null,
        summary:             null,
        storyTime:           null,
        unreadableFragments: [],
        fragments:           [],
    }
}

async function mountPanel() {
    const pinia = createPinia()
    setActivePinia(pinia)

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
        if (cmd === 'progress_overview') return Promise.resolve(overview())
        if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? ''))

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    const ws = useWorkspaceStore()
    ws.root = '/book'
    ws.ws = projectData()
    ws.scene = sceneDetail('sc_current')
    const ui = useUiStore()

    const root = new HostNode('root')
    const app = renderer.createApp(ProgressPanel)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, ws, ui }
}

it('ui.togglePanel(\'progress\') 打开面板：立即拉取并渲染看板内容', async() => {
    const { root, ui } = await mountPanel()
    expect(boardCalls()).toHaveLength(0) // 面板关着不拉（编排语义在 store，接线只看结果）

    ui.togglePanel('progress')
    await settle()
    expect(ui.activePanel).toBe('progress')
    expect(boardCalls()).toHaveLength(1) // 打开 → 立即拉取
    await settle()

    const board = descendants(root).find(n => n.props['data-view'] === 'progress-board')
    expect(board, '面板里应渲染看板').toBeDefined()
    expect(root.content).toContain('雨夜行') // 书名来自回执
    expect(root.content).toContain('渡口') // 章节行渲染
})

it('点「继续写作」触发 enter：selectScene 切场景，面板保持打开', async() => {
    const { root, ws, ui } = await mountPanel()
    ui.togglePanel('progress')
    await settle()
    await settle()

    const button = byAction(root, 'continue')
    expect(button, '有正文的行应有「继续写作」按钮').toBeDefined()
    expect(button!.props['data-scene-id']).toBe('sc_target') // 目标场景由行给出

    handler(button!, 'onClick')({ stopPropagation() {} })
    await settle()
    await settle()

    expect(ws.scene?.id).toBe('sc_target') // selectScene 切了过去
    expect(ui.activePanel).toBe('progress') // 成功后面板保持打开
})

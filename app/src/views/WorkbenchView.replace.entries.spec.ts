// @vitest-environment merge-test
// 查找替换入口 — 编辑器工具栏按钮与 SearchDialog「批量替换…」按钮
// （真实组件 + 真实 store）
//
// 工具栏按钮与「审稿」并列（data-action="replace-toggle"，切 is-on）；检索框的
// 「批量替换…」把当前关键词带进 replace store（setConditions）并收起检索框、
// 打开工作台。快捷键的按键行为在 WorkbenchView.replace.spec.ts 钉住。
// 重组件与 Element 弹层全部 mock 成桩，宿主节点写法同 WorkbenchView.review
// .entries.spec.ts 的先例（独立实现，不从它 import）。
import { createRenderer, h, nextTick, ref } from 'vue'
import type { VNode } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))

// 打开工作台 / 检索都可能触发 store 编排：这里不关心数据，统一拒绝以防 Tauri
// 边界被静默穿透
bridge.invoke.mockImplementation((cmd: string) => Promise.reject(new Error(`unexpected: ${cmd}`)))

// SearchDialog 在模块加载期就挂 window 监听：必须先于 import 打桩
vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
    vi.stubGlobal('window', {
        addEventListener:    () => {},
        removeEventListener: () => {},
    })
})

// ElDialog / ElPopover 按需引入的样式表在 Node 里解析不了（也不影响交互契约）；
// 两个入口组件各自的样式链全部 mock 掉（写法同 WorkbenchView.review.entries.spec）
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es/components/button/style/css', () => ({}))
vi.mock('element-plus/es/components/dialog/style/css', () => ({}))
vi.mock('element-plus/es/components/overlay/style/css', () => ({}))
vi.mock('element-plus/es/components/popper/style/css', () => ({}))
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/scrollbar/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/input/style/css', () => ({}))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))
vi.mock('element-plus/es', () => {
    const slotStub = (name: string) => ({
        name,
        inheritAttrs: false,
        setup:        (_p: unknown, { slots }: { slots: Record<string, (() => VNode[]) | undefined> }) =>
            () => h('span', { 'data-stub': name }, [
                ...slots.default?.() ?? [],
                ...slots.footer?.() ?? [],
                ...slots.reference?.() ?? [],
            ]),
    })

    return {
        ElDialog:  slotStub('el-dialog'),
        ElPopover: slotStub('el-popover'),
    }
})
vi.mock('@/stores/book', () => ({ useBookStore: () => ({ running: false }) }))
vi.mock('@/components/workbench/FragmentBlock.vue', () => ({ default: { name: 'fragment-block', render: () => null } }))
vi.mock('@/components/workbench/DeletedFragmentsDialog.vue', () => ({ default: { name: 'deleted-fragments-dialog', render: () => null } }))
vi.mock('@/components/workbench/SceneMetaPopover.vue', () => ({ default: { name: 'scene-meta-popover', render: () => null } }))
vi.mock('@/components/workbench/AiWriteDialog.vue', () => ({ default: { name: 'ai-write-dialog', render: () => null } }))
vi.mock('@/components/workbench/AiCheckReportDialog.vue', () => ({ default: { name: 'ai-check-report-dialog', render: () => null } }))
vi.mock('@/composables/useAiCheck', () => ({ useAiCheck: () => ({ checking: ref(false), run: vi.fn(), report: ref(null), openReport: vi.fn() }) }))

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import SceneEditor from '@/components/workbench/SceneEditor.vue'
import SearchDialog from '@/components/workbench/SearchDialog.vue'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { SceneDetailDto, WorkspaceDto } from '@/api/backend'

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

function sceneDetail(): SceneDetailDto {
    return {
        id:                  'sc_1_1',
        chapterId:           'ch_1',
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

async function mountComponent(component: Parameters<typeof renderer.createApp>[0]) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useWorkspaceStore()
    store.root = '/book'
    store.ws = {
        root:           '/book',
        name:           '书',
        bookId:         'b_root',
        chapters:       [{ id: 'ch_1', title: '一章', scenes: [{ id: 'sc_1_1', chapterId: 'ch_1', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     1,
    } as unknown as WorkspaceDto
    store.scene = sceneDetail()

    const root = new HostNode('root')
    const app = renderer.createApp(component)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const click = (node: HostNode): void => {
        const fn = node.props.onClick
        expect(fn, `${String(node.props['data-action'] ?? node.tag)} 应有 onClick`).toBeTypeOf('function');
        (fn as (e?: unknown) => void)({})
    }

    return { root, store, ui: useUiStore(), replace: useReplaceStore(), descendants, click }
}

it('SceneEditor 入口：工具栏「查找替换」按钮切换 ui.replaceOpen，带 is-on', async() => {
    const { root, ui, descendants, click } = await mountComponent(SceneEditor)

    const btn = descendants(root).find(n => n.props['data-action'] === 'replace-toggle')!
    expect(btn.content).toContain('查找替换')
    expect(String(btn.props.title)).toContain('Ctrl+H')

    click(btn)
    expect(ui.replaceOpen).toBe(true)
    await settle()
    expect(String(btn.props.class).split(/\s+/)).toContain('is-on')

    click(btn)
    expect(ui.replaceOpen).toBe(false)
    await settle()
    expect(String(btn.props.class).split(/\s+/)).not.toContain('is-on')
})

it('SearchDialog 入口：「批量替换…」把关键词带进工作台并收起检索框', async() => {
    const { root, ui, replace, descendants, click } = await mountComponent(SearchDialog)

    ui.searchOpen = true
    await settle()

    const btn = descendants(root).find(n => n.props['data-action'] === 'bulk-replace')!
    expect(btn.content).toContain('批量替换…')
    expect(btn.props.disabled).toBe(false)

    // 在检索框输入关键词（v-model 的指令监听真实 input 事件，输入先进对话框
    // 本地 query；点按钮才带进 store）
    const input = descendants(root).find(n => n.tag === 'input')!
    input.value = '旧城'
    input.dispatchEvent(new Event('input'))
    await settle()

    click(btn)
    expect(ui.replaceOpen).toBe(true)
    expect(ui.searchOpen).toBe(false)
    expect(replace.query).toBe('旧城') // 关键词已带进工作台
})

it('SearchDialog 入口：未打开项目时按钮禁用', async() => {
    const { root, store, descendants } = await mountComponent(SearchDialog)
    store.root = ''
    await settle()

    const btn = descendants(root).find(n => n.props['data-action'] === 'bulk-replace')!
    expect(btn.props.disabled).toBe(true)
})

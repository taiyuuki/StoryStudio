// @vitest-environment merge-test
// 审稿入口按钮 — 三个入口都能开合 ui.reviewOpen（真实组件 + 真实 store）
//
// StructureTree（图标钮，切错误数徽标）/ SceneEditor（工具栏「审稿」，切徽标）/
// DiagnosticsPanel（「审稿工作台」，只开不关）。重组件与 Element 弹层全部 mock
// 成桩，宿主节点写法同 WorkbenchView.board.spec.ts 的先例（独立实现）。
import { createRenderer, h, nextTick, ref } from 'vue'
import type { VNode } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))

// 翻开 ui.reviewOpen 会触发 review store 的打开编排（load）：这些用例不关心
// 数据，统一拒绝以防 Tauri 边界被静默穿透
bridge.invoke.mockImplementation((cmd: string) => Promise.reject(new Error(`unexpected: ${cmd}`)))

// ElDialog / ElDropdown / ElPopover 按需引入的样式表在 Node 里解析不了（也不影响
// 交互契约）；三个入口组件各自的样式链全部 mock 掉（写法同 ExportPanel.spec）
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es/components/button/style/css', () => ({}))
vi.mock('element-plus/es/components/button-group/style/css', () => ({}))
vi.mock('element-plus/es/components/dialog/style/css', () => ({}))
vi.mock('element-plus/es/components/dropdown/style/css', () => ({}))
vi.mock('element-plus/es/components/dropdown-item/style/css', () => ({}))
vi.mock('element-plus/es/components/dropdown-menu/style/css', () => ({}))
vi.mock('element-plus/es/components/overlay/style/css', () => ({}))
vi.mock('element-plus/es/components/popper/style/css', () => ({}))
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/scrollbar/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/input/style/css', () => ({}))
vi.mock('element-plus/es/components/switch/style/css', () => ({}))
vi.mock('element-plus/es/components/select/style/css', () => ({}))
vi.mock('element-plus/es/components/select-v2/style/css', () => ({}))
vi.mock('element-plus/es/components/option/style/css', () => ({}))
vi.mock('element-plus/es/components/option-group/style/css', () => ({}))
vi.mock('element-plus/es/components/tag/style/css', () => ({}))
vi.mock('element-plus/es/components/form/style/css', () => ({}))
vi.mock('element-plus/es/components/form-item/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip-v2/style/css', () => ({}))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: { prompt: vi.fn(async() => ({ value: '' })) },
}))

// unplugin（Components）把模板里的 El 组件解析为 element-plus/es 的命名导入；
// 弹层组件给个把插槽铺回文档流的桩，保证入口按钮可被查到（收起语义不必还原）
vi.mock('element-plus/es', () => {
    const slotStub = (name: string) => ({
        name,
        inheritAttrs: false,
        setup:        (_p: unknown, { slots }: { slots: Record<string, (() => VNode[]) | undefined> }) =>
            () => h('span', { 'data-stub': name }, [
                ...slots.default?.() ?? [],
                ...slots.footer?.() ?? [],
                ...slots.dropdown?.() ?? [],
                ...slots.reference?.() ?? [],
            ]),
    })

    return {
        ElDialog:         slotStub('el-dialog'),
        ElPopover:        slotStub('el-popover'),
        ElDropdown:       slotStub('el-dropdown'),
        ElDropdownMenu:   slotStub('el-dropdown-menu'),
        ElDropdownItem:   slotStub('el-dropdown-item'),
    }
})
vi.mock('@/stores/book', () => ({ useBookStore: () => ({ running: false }) }))
vi.mock('@/components/BookMetaForm.vue', () => ({ default: { name: 'book-meta-form', render: () => null } }))
vi.mock('@/components/workbench/CompilerRulesPanel.vue', () => ({ default: { name: 'compiler-rules-panel', render: () => null } }))
vi.mock('@/components/workbench/FragmentBlock.vue', () => ({ default: { name: 'fragment-block', render: () => null } }))
vi.mock('@/components/workbench/DeletedFragmentsDialog.vue', () => ({ default: { name: 'deleted-fragments-dialog', render: () => null } }))
vi.mock('@/components/workbench/SceneMetaPopover.vue', () => ({ default: { name: 'scene-meta-popover', render: () => null } }))
vi.mock('@/components/workbench/AiWriteDialog.vue', () => ({ default: { name: 'ai-write-dialog', render: () => null } }))
vi.mock('@/components/workbench/AiCheckReportDialog.vue', () => ({ default: { name: 'ai-check-report-dialog', render: () => null } }))
vi.mock('@/composables/useAiCheck', () => ({ useAiCheck: () => ({ checking: ref(false), run: vi.fn(), report: ref(null), openReport: vi.fn() }) }))

vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import StructureTree from '@/components/workbench/StructureTree.vue'
import SceneEditor from '@/components/workbench/SceneEditor.vue'
import DiagnosticsPanel from '@/components/workbench/DiagnosticsPanel.vue'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { CompileDto, SceneDetailDto, WorkspaceDto } from '@/api/backend'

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

function compileWith(errors: number): CompileDto {
    return {
        ok:          true,
        error:       null,
        diagnostics: Array.from({ length: errors }, () => ({
            severity:      'error',
            code:          'X',
            message:       'm',
            rule:          null,
            entity:        null,
            fragment:      null,
            source:        'compiler:x',
            structure:     null,
            assertion:     null,
            ignorable:     false,
            ignoreBlocker: null,
            scenes:        [],
            timeRelated:   false,
        })),
        ignoredCount: 0,
        stats:        { fragmentCount: 1, entityCount: 0, edgeCount: 0, assertionCount: 0, evidenceCount: 0 },
    }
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

async function mountComponent(component: Parameters<typeof renderer.createApp>[0], prepare: (store: ReturnType<typeof useWorkspaceStore>) => void) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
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
    prepare(store)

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
        expect(fn, '入口按钮应有 onClick').toBeTypeOf('function');
        (fn as (e?: unknown) => void)({})
    }

    return { root, store, ui: useUiStore(), descendants, click }
}

it('StructureTree 入口：图标钮切换 ui.reviewOpen，错误数带角标、激活态跟随', async() => {
    const { root, store, ui, descendants, click } = await mountComponent(StructureTree, s => {
        s.compileResult = compileWith(3)
    })

    const btn = descendants(root).find(n => n.props['data-action'] === 'review-toggle')!
    expect(String(btn.props.title)).toContain('全书审稿')
    const badge = descendants(btn).find(n => String(n.props.class ?? '').split(/\s+/)
        .includes('entry-badge'))
    expect(badge, '有未解决错误时应出现数字角标').toBeDefined()
    expect(badge!.content).toBe('3')

    click(btn)
    expect(ui.reviewOpen).toBe(true)
    await settle()
    expect(String(btn.props.class).split(/\s+/)).toContain('is-active')

    click(btn)
    expect(ui.reviewOpen).toBe(false)
    await settle()

    // 无错误时角标消失
    store.compileResult = compileWith(0)
    await settle()
    expect(descendants(btn).some(n => String(n.props.class ?? '').split(/\s+/)
        .includes('entry-badge'))).toBe(false)
})

it('SceneEditor 入口：工具栏「审稿」按钮切换 ui.reviewOpen，带角标与 is-on', async() => {
    const { root, ui, descendants, click } = await mountComponent(SceneEditor, s => {
        s.compileResult = compileWith(2)
    })

    const btn = descendants(root).find(n => n.props['data-action'] === 'review-toggle')!
    expect(btn.content).toContain('审稿')
    const badge = descendants(btn).find(n => String(n.props.class ?? '').split(/\s+/)
        .includes('entry-badge'))
    expect(badge, '有未解决错误时应出现数字角标').toBeDefined()
    expect(badge!.content).toBe('2')

    click(btn)
    expect(ui.reviewOpen).toBe(true)
    await settle()
    expect(String(btn.props.class).split(/\s+/)).toContain('is-on')

    click(btn)
    expect(ui.reviewOpen).toBe(false)
    await settle()
})

it('DiagnosticsPanel 入口：「审稿工作台」只开不关（重复点击保持打开）', async() => {
    const { root, ui, descendants, click } = await mountComponent(DiagnosticsPanel, s => {
        s.compileResult = compileWith(1)
    })

    const btn = descendants(root).find(n => n.props['data-action'] === 'review-open')!
    expect(btn.content).toContain('审稿工作台')
    expect(String(btn.props.title)).toContain('筛选')

    click(btn)
    expect(ui.reviewOpen).toBe(true)

    // 面板按钮再点一次仍是打开（工具栏按钮被覆盖层挡住时误关不成立）
    click(btn)
    expect(ui.reviewOpen).toBe(true)
})

// @vitest-environment merge-test
// 设定面板：保存进行中继续输入，回执乱序落地后的列表与草稿 — 挂真实
// EntityPanel（Vue 自定义渲染器 + 自带宿主节点，写法同
// EntityPanel.entitySession.spec.ts，此处独立一份夹具不共用）。
//
// 钉住的行为：对同一实体连续提交（甲、乙）且乙的回执先到，列表以落盘
// 结果为准显示乙；期间继续输入的丙是未提交草稿，不得被回执覆盖。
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
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es/components/switch/style/css', () => ({}))
vi.mock('element-plus', async() => {
    const { h: vh } = await import('vue')

    return {
        ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
        ElMessageBox: { confirm: vi.fn() },
        ElSwitch:     { name: 'ElSwitchStub', props: { modelValue: { type: Boolean, default: false } }, render: () => vh('span', { 'data-stub': 'el-switch' }) },
    }
})
vi.mock('@/stores/book', () => ({ useBookStore: () => ({ running: false }) }))
vi.mock('@/composables/useDiagReveal', async() => {
    const { ref } = await import('vue')

    return { useEntityProfile: () => ({ pending: ref(null) }) }
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { ElMessage } from 'element-plus'
import EntityPanel from './EntityPanel.vue'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorkspaceDto } from '@/api/backend'

// ── 宿主节点：只有树形结构与 props，没有任何布局 ──────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    selected = false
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
    patchProp(node, key, _, value) {
        node.props[key] = value
        if (key === 'value') node.value = String(value ?? '') // option/input 的 value 同步到同名属性
    },
    parentNode: node => node.parent,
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

/** 渲染两次 + 一次宏任务边界：保证 await 链（回执 → store 落地 → 面板续作）
 *  整条跑完，不因微任务深度不够而漏掉迟到的那一步 */
async function settle(): Promise<void> {
    await nextTick()
    await nextTick()
    await new Promise(resolve => setTimeout(resolve, 0))
}

function on(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag}（${String(node.props.class ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

const byText = (root: HostNode, tag: string, text: string) =>
    descendants(root).find(n => n.tag === tag && n.content.trim() === text)

const entityItems = (root: HostNode) =>
    descendants(root).filter(n => n.tag === 'div' && n.props.class === 'entity-item')

const itemOf = (root: HostNode, name: string) =>
    entityItems(root).find(n => n.content.includes(name))

const inputs = (root: HostNode) => descendants(root).filter(n => n.tag === 'input')

/** 驱动 v-model 输入框（vModelText 在真实 EventTarget 上监听 input） */
function setInput(node: HostNode, value: string): void {
    node.value = value
    node.dispatchEvent(new Event('input'))
}

// ── 「磁盘」模型与回执闸门（同 store 侧 entityOrder 夹具的思路） ──
interface EntitySeed {
    id:          string
    kind:        string
    displayName: string
    aliases:     string[]
}

const disk: Record<string, { entities: EntitySeed[], relations: { id: string, from: string, to: string, relation: string }[] }> = {}

function resetDisk(): void {
    disk['/book-a'] = {
        entities: [
            { id: 'lin', kind: 'character', displayName: '林秀', aliases: [] },
            { id: 'shen', kind: 'character', displayName: '沈青', aliases: [] },
            { id: 'mo', kind: 'item', displayName: '墨砚', aliases: [] },
        ],
        relations: [{ id: 'ra', from: 'lin', to: 'mo', relation: 'knows' }],
    }
}

function workspaceDto(root: string): WorkspaceDto {
    const d = disk[root] ?? { entities: [], relations: [] }
    const dto = {
        root,
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      '书',
        chapters:       [{ id: 'ch_01', title: '一章', scenes: [] }],
        entities:       d.entities.map(e => ({ ...e })),
        relations:      d.relations.map(r => ({ ...r })),
        threads:        [],
        unresolvedRefs: [],
        totalWords:     0,
    }

    return dto as unknown as WorkspaceDto
}

function sceneDetail(id: string) {
    return {
        id,
        chapterId:           'ch_01',
        chapterTitle:        '一章',
        title:               null,
        pov:                 null,
        mood:                null,
        function:            null,
        summary:             null,
        storyTime:           null,
        unreadableFragments: [],
        fragments:           [],
    }
}

// ── 保存回执闸门：按请求到达顺序逐个认领，放行顺序随意 ──
interface Gate {
    root:    string
    taken:   boolean
    payload: unknown
    promise: Promise<unknown>
    resolve: (v: unknown) => void
}

let saveGates: Gate[] = []

function hangSave(root: string): (receipt?: unknown) => void {
    let resolve!: (v: unknown) => void
    const promise = new Promise<unknown>(r => { resolve = r })
    const g: Gate = { root, taken: false, payload: null, promise, resolve: (v: unknown) => resolve(v) }
    saveGates.push(g)

    return (receipt?: unknown) => { g.resolve(receipt ?? g.payload) }
}

function takeGate(root: string): Gate | null {
    const g = saveGates.find(x => !x.taken && x.root === root)
    if (!g) return null
    g.taken = true

    return g
}

function baseInvoke(cmd: string, args: {
    root?:    string
    sceneId?: string
    entity?:  { id: string, kind?: string, displayName?: string, aliases?: string[] }
} = {}) {
    if (cmd === 'save_entity') {
        const payload = { ...args.entity, aliases: args.entity?.aliases ?? [] }
        const list = disk[args.root ?? '/book-a']!.entities
        const i = list.findIndex(x => x.id === args.entity?.id)
        if (i >= 0) list[i] = payload as EntitySeed // 先落盘（写闸串行）
        const g = takeGate(args.root ?? '/book-a')
        if (g) {
            g.payload = payload

            return g.promise
        }

        return Promise.resolve(payload)
    }
    if (cmd === 'open_project' || cmd === 'refresh_workspace') return Promise.resolve(workspaceDto(args.root ?? '/book-a'))
    if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? 'sc_01'))
    if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

const calls = (cmd: string) => bridge.invoke.mock.calls.filter(([c]) => c === cmd)

/** 挂真实 EntityPanel；store 直接置上 A 书的项目数据（不走 openRoot） */
async function mountPanel() {
    const pinia = createPinia()
    setActivePinia(pinia)

    // 真实 ui store 需要 document（applyTheme 改 classList）；vModelText 的
    // beforeUpdate 读 document.activeElement。workspace 建 store 时就会连带建 ui，
    // 必须在任何 store 之前打桩
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } }, activeElement: null })

    resetDisk()
    saveGates = []
    bridge.listen.mockReset()
    bridge.invoke.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    vi.mocked(ElMessage.error).mockClear()
    vi.mocked(ElMessage.warning).mockClear()
    vi.mocked(ElMessage.success).mockClear()
    vi.mocked(ElMessage.info).mockClear()

    const store = useWorkspaceStore()
    store.root = '/book-a'
    store.ws = workspaceDto('/book-a')

    const root = new HostNode('root')
    const app = renderer.createApp(EntityPanel)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, store }
}

// ── 场景 2 的面板级用例：保存进行中继续输入 ────────────────

it('保存进行中继续输入丙：回执乱序落地后列表是乙、草稿仍是丙', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')() // 进入详情
    await settle()
    const nameInput = inputs(root)[0]
    expect(nameInput?.value).toBe('林秀')

    // 第一次提交（甲）：落盘甲、回执挂起
    const release1 = hangSave('/book-a')
    setInput(nameInput!, '甲名')
    on(byText(root, 'button', '保存')!, 'onClick')()
    await settle()
    expect(calls('save_entity')).toHaveLength(1)

    // 第二次提交（乙）：落盘乙、回执挂起（保存按钮没有提交中禁用，连点可达）
    const release2 = hangSave('/book-a')
    setInput(inputs(root)[0]!, '乙名')
    on(byText(root, 'button', '保存')!, 'onClick')()
    await settle()
    expect(calls('save_entity')).toHaveLength(2)

    // 保存进行中继续输入：丙是未提交草稿
    setInput(inputs(root)[0]!, '丙名')

    // 乙的回执先到、甲的回执后到：列表必须以落盘结果为准（乙）
    release2()
    release1()
    await settle()

    const saved = store.ws?.entities.find(e => e.id === 'lin')
    expect(saved?.displayName).toBe('乙名')
    expect(inputs(root)[0]?.value).toBe('丙名') // 未提交输入原样保留
    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ElMessage.success).toHaveBeenCalledWith('已保存')
})

// @vitest-environment merge-test
// 设定面板的保存结果一致性 — 挂真实 EntityPanel（Vue 自定义渲染器 + 自带宿主节点）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 环境生成客户端 render 函数，把
// EntityPanel 挂到自带的宿主节点上，直接调用编译产物放在节点上的事件处理器来
// 模拟点击；v-model 输入框经真实 EventTarget 监听（vModelText / vModelSelect
// 指令自己 addEventListener），设 node.value 后 dispatchEvent('input' / 'change')
// 即可驱动。钉住的行为：列表只反映后端成功回执（保存失败不把表单抄进列表、
// 延迟保存期间继续输入不改列表）、作废的创建回执不选中不弹「已创建」、
// 取消删除不清选中、作废的合并回执不收起合并框。
//
// 说明：宿主节点的写法参考 threadboard/ThreadBoard.mount.spec.ts 的极简
// HostNode（那份文件不归本目录所有，这里独立实现一份，不从它 import）。
import { createRenderer, nextTick, toRaw } from 'vue'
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
import type { MessageBoxData } from 'element-plus'
import { ElMessage, ElMessageBox } from 'element-plus'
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

    /** vModelSelect 的 change 处理器按 DOM 习惯读 el.options 过滤选中项 */
    get options(): HostNode[] {
        return this.children.filter(c => c.tag === 'option')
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

const hasDetail = (root: HostNode) =>
    descendants(root).some(n => n.tag === 'div' && String(n.props.class ?? '').includes('detail-view'))

const inputs = (root: HostNode) => descendants(root).filter(n => n.tag === 'input')

/** 驱动 v-model 输入框（vModelText 在真实 EventTarget 上监听 input） */
function setInput(node: HostNode, value: string): void {
    node.value = value
    node.dispatchEvent(new Event('input'))
}

/** 驱动 v-model 下拉（vModelSelect 监听 change，按 options 的 selected 取值） */
function setSelect(node: HostNode, value: string): void {
    node.value = value
    for (const o of node.options) o.selected = o.value === value
    node.dispatchEvent(new Event('change'))
}

// ── 「磁盘」模型：两本书各有实体与关系（同 store 侧夹具的思路） ──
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
    disk['/book-b'] = {
        entities: [
            { id: 'lin', kind: 'character', displayName: '林中仙', aliases: [] },
            { id: 'tao', kind: 'item', displayName: '陶笛', aliases: [] },
        ],
        relations: [{ id: 'rb', from: 'lin', to: 'tao', relation: 'knows' }],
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

// ── 回执闸门：第一个匹配 (命令, root) 的写命令挂起，放行后不再拦 ──
const state = {
    gate:     null as { cmd: string, root: string, taken: boolean, promise: Promise<unknown>, resolve: (v: unknown) => void } | null,
    failSave: false,
}

function hang(cmd: string, root: string) {
    let resolve!: (v: unknown) => void
    const promise = new Promise<unknown>(r => { resolve = r })
    state.gate = { cmd, root, taken: false, promise, resolve }

    return (value?: unknown) => resolve(value)
}

function gateFor(cmd: string, root?: string): Promise<unknown> | null {
    const g = state.gate
    if (g && !g.taken && cmd === g.cmd && root === g.root) {
        g.taken = true

        return g.promise
    }

    return null
}

function baseInvoke(cmd: string, args: {
    root?:         string
    sceneId?:      string
    kind?:         string
    name?:         string
    entityId?:     string
    fromEntityId?: string
    intoEntityId?: string
    entity?:       { id: string, kind?: string, displayName?: string, aliases?: string[] }
} = {}) {

    // 写命令先真实落盘（挂起的只是回执，不是写入本身），再决定要不要挂回执
    if (cmd === 'create_entity') {
        const e: EntitySeed = { id: 'xin', kind: args.kind ?? 'character', displayName: args.name ?? '', aliases: [] }
        disk[args.root ?? ''].entities.push(e)

        return gateFor(cmd, args.root) ?? Promise.resolve({ ...e })
    }
    if (cmd === 'save_entity') {
        if (state.failSave) return Promise.reject(new Error('写盘失败'))
        const list = disk[args.root ?? ''].entities
        const i = list.findIndex(x => x.id === args.entity?.id)
        if (i >= 0) list[i] = { ...args.entity, aliases: args.entity?.aliases ?? [] } as EntitySeed

        return gateFor(cmd, args.root) ?? Promise.resolve({ ...args.entity })
    }
    if (cmd === 'delete_entity') {
        const d = disk[args.root ?? '']
        d.entities = d.entities.filter(x => x.id !== args.entityId)
        d.relations = d.relations.filter(r => r.from !== args.entityId && r.to !== args.entityId)

        return gateFor(cmd, args.root) ?? Promise.resolve(undefined)
    }
    if (cmd === 'merge_entities') {
        const d = disk[args.root ?? '']
        d.entities = d.entities.filter(x => x.id !== args.fromEntityId)

        return gateFor(cmd, args.root) ?? Promise.resolve(`已把 ${args.fromEntityId} 并入 ${args.intoEntityId}`)
    }
    if (cmd === 'open_project' || cmd === 'refresh_workspace') return Promise.resolve(workspaceDto(args.root ?? ''))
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

const confirm = vi.mocked(ElMessageBox.confirm)

// mock 的确认回执（ElMessageBox.confirm 的真实类型是 Promise<MessageBoxData>，
// 而 MessageBoxData 是「对象 & 字面量联合」没法直接构造，这里按值断言）
const CONFIRM_OK = { value: '', action: 'confirm' } as unknown as MessageBoxData

/** 确认框手动放行 / 取消（挂起期间会话可以切换） */
function hangConfirm() {
    let accept!: () => void
    let cancel!: (reason?: unknown) => void
    confirm.mockImplementationOnce(() => new Promise<MessageBoxData>((res, rej) => {
        accept = () => res(CONFIRM_OK)
        cancel = (reason?: unknown) => rej(reason ?? new Error('用户取消'))
    }))

    return { accept: () => accept(), cancel: () => cancel(new Error('用户取消')) }
}

/** 挂真实 EntityPanel；store 直接置上 A 书的项目数据（不走 openRoot） */
async function mountPanel() {
    const pinia = createPinia()
    setActivePinia(pinia)

    // 真实 ui store 需要 document（applyTheme 改 classList）；vModelText 的

    // beforeUpdate 读 document.activeElement。workspace 建 store 时就会连带建 ui，

    // 必须在任何 store 之前打桩
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } }, activeElement: null })

    resetDisk()
    state.gate = null
    state.failSave = false
    bridge.listen.mockReset()
    bridge.invoke.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    confirm.mockReset()
    confirm.mockResolvedValue(CONFIRM_OK)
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

// ── 保存 ─────────────────────────────────────────────────

it('保存失败：列表不抄表单（仍显示已保存的名字）、草稿保留、错误提示只有 store 弹的一次', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')() // 进入详情
    await settle()
    const [nameInput] = inputs(root)
    expect(nameInput.value).toBe('林秀')
    setInput(nameInput, '乙名')

    state.failSave = true
    on(byText(root, 'button', '保存')!, 'onClick')()
    await settle()

    expect(ElMessage.error).toHaveBeenCalledTimes(1) // 错误提示由 store 弹，面板不重复
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 写盘失败')

    // 失败不得把表单抄进已保存实体：列表还是磁盘上的名字，草稿留给作者继续改
    expect(store.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林秀')
    expect(inputs(root)[0]?.value).toBe('乙名')
})

it('延迟保存：回执在途时继续输入乙，回执后列表只显示甲、表单保留乙', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    const nameInput = inputs(root)[0]
    setInput(nameInput, '甲名')

    const release = hang('save_entity', '/book-a')
    on(byText(root, 'button', '保存')!, 'onClick')()
    await settle()
    expect(calls('save_entity')).toHaveLength(1)
    const receipt = { ...(calls('save_entity')[0]![1] as { entity: EntitySeed }).entity } // 后端落盘后原样回传

    setInput(inputs(root)[0], '乙名') // 等回执期间继续输入
    release(receipt)
    await settle()

    // 列表反映的是后端成功回执（甲），不是此刻的草稿（乙）
    const saved = store.ws?.entities.find(e => e.id === 'lin')
    expect(saved?.displayName).toBe('甲名')
    expect(toRaw(saved as EntitySeed)).toBe(receipt) // 列表里就是后端回执那个对象

    // 表单保留乙供继续编辑
    expect(inputs(root)[0]?.value).toBe('乙名')
    expect(ElMessage.error).not.toHaveBeenCalled()

    on(byText(root, 'button', '返回列表')!, 'onClick')()
    await settle()
    expect(itemOf(root, '甲名')?.content).toContain('甲名') // 列表显示已保存的甲
    expect(itemOf(root, '甲名')?.content).not.toContain('乙名') // 不显示没存上的乙
})

// ── 创建 ─────────────────────────────────────────────────

it('作废的创建回执：不选中、不弹「已创建」，新项目的列表也不进旧实体', async() => {
    const { root, store } = await mountPanel()
    on(byText(root, 'button', '新建')!, 'onClick')()
    await settle()
    const nameInput = inputs(root)[0]
    setInput(nameInput, '新角色')

    const release = hang('create_entity', '/book-a')
    on(nameInput, 'onBlur')() // 列表页的创建输入框失焦即提交
    await settle()
    expect(calls('create_entity')).toHaveLength(1)

    await store.openRoot('/book-b') // 创建回执在途时切书
    await settle()
    release({ id: 'xin', kind: 'character', displayName: '新角色', aliases: [] })
    await settle()

    expect(ElMessage.success).not.toHaveBeenCalled() // 不弹「已创建」
    expect(hasDetail(root)).toBe(false) // 不选中（仍停在列表页）
    expect(store.ws?.entities.some(e => e.id === 'xin')).toBe(false) // B 书列表不进旧实体
    expect(store.root).toBe('/book-b')
})

// ── 删除 ─────────────────────────────────────────────────

it('取消删除：确认框取消后留在详情页，不清选中', async() => {
    const { root } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    expect(hasDetail(root)).toBe(true)

    const box = hangConfirm()
    on(byText(root, 'button', '删除')!, 'onClick')() // 详情页删除按钮（确认框挂起）
    await settle()
    expect(hasDetail(root)).toBe(true) // 没真删掉之前不退出详情

    box.cancel() // 作者点了取消
    await settle()
    expect(hasDetail(root)).toBe(true)
    expect(calls('delete_entity')).toHaveLength(0)
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('删除成功：恰好一次请求打向当前项目，删掉后回到列表页', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()

    on(byText(root, 'button', '删除')!, 'onClick')()
    await settle()

    expect(calls('delete_entity')).toHaveLength(1)
    expect((calls('delete_entity')[0]![1] as { root: string }).root).toBe('/book-a')
    expect(store.ws?.entities.some(e => e.id === 'lin')).toBe(false)
    expect(hasDetail(root)).toBe(false)
    expect(itemOf(root, '林秀')).toBeUndefined()
})

// ── 合并 ─────────────────────────────────────────────────

it('作废的合并回执：不弹成功提示，新项目的列表原样；面板已随会话切换回到列表态', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    on(byText(root, 'button', '合并到…')!, 'onClick')()
    await settle()

    // 合并目标必须同类型：沈青是列表里另一个角色
    setSelect(descendants(root).find(n => n.tag === 'select')!, 'shen')

    const release = hang('merge_entities', '/book-a')
    on(byText(root, 'button', '合并')!, 'onClick')()
    await settle()
    expect((calls('merge_entities')[0]![1] as { root: string }).root).toBe('/book-a')

    await store.openRoot('/book-b') // 合并回执在途时切书：面板先随会话复位
    await settle()
    release('已把 林秀 并入 沈青')
    await settle()

    expect(ElMessage.success).not.toHaveBeenCalled() // 迟到回执不弹「已合并」
    expect(hasDetail(root)).toBe(false) // 复位来自会话切换，与回执无关
    expect(itemOf(root, '林中仙')).toBeDefined()
    expect(store.ws?.entities.some(e => e.id === 'lin' && e.displayName === '林中仙')).toBe(true)
})

it('合并失败：合并框不收起、错误提示由 store 弹、列表原样', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    on(byText(root, 'button', '合并到…')!, 'onClick')()
    await settle()
    setSelect(descendants(root).find(n => n.tag === 'select')!, 'shen')

    bridge.invoke.mockImplementationOnce(() => Promise.reject(new Error('合并冲突')))
    on(byText(root, 'button', '合并')!, 'onClick')()
    await settle()

    expect(ElMessage.error).toHaveBeenCalledTimes(1)
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 合并冲突')
    expect(hasDetail(root)).toBe(true) // 失败不收起合并框，留在原地
    expect(descendants(root).some(n => n.tag === 'select')).toBe(true)
    expect(store.ws?.entities.some(e => e.id === 'lin')).toBe(true)
})

// ── 面板本地状态跟随会话（RightDock 不随会话重挂） ──────────

it('会话变化（同路径重开）后面板回到列表态：旧草稿不残留，也不会被保存写出去', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    expect(hasDetail(root)).toBe(true)
    setInput(inputs(root)[0], '乙名') // 详情页里留着未保存的草稿

    // 同路径重开（GitPanel 恢复存档走的就是这条路）：store.ws 不经过 null，

    // sessionVersion +1，面板必须随之回到初始列表态
    const versionBefore = store.sessionVersion
    await store.openRoot('/book-a')
    await settle()
    expect(store.sessionVersion).toBe(versionBefore + 1)
    expect(hasDetail(root)).toBe(false) // 不再显示旧详情与旧草稿
    expect(inputs(root).some(n => n.value === '乙名')).toBe(false)

    // 新会话里重新选中同 ID 实体、直接保存：写出去的是磁盘上的名字，不是旧草稿
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    on(byText(root, 'button', '保存')!, 'onClick')()
    await settle()
    const payload = calls('save_entity')[0]![1] as { entity: { displayName: string } }
    expect(payload.entity.displayName).toBe('林秀')
    expect(store.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林秀')
})

it('会话变化（换书）后面板同样回到列表态，显示新书自己的实体', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()
    setInput(inputs(root)[0], '乙名')

    await store.openRoot('/book-b')
    await settle()
    expect(hasDetail(root)).toBe(false)
    expect(itemOf(root, '林中仙')).toBeDefined() // 新书自己的列表
    expect(itemOf(root, '林秀')).toBeUndefined() // 甲书的实体不再出现
    expect(inputs(root).some(n => n.value === '乙名')).toBe(false)
})

it('会话不变时正常编辑不受影响：改草稿、保存、列表按回执更新，详情不闪退', async() => {
    const { root, store } = await mountPanel()
    on(itemOf(root, '林秀')!, 'onClick')()
    await settle()

    setInput(inputs(root)[0], '林秀儿')
    on(byText(root, 'button', '保存')!, 'onClick')()
    await settle()

    expect(calls('save_entity')).toHaveLength(1)
    expect(store.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林秀儿')
    expect(ElMessage.success).toHaveBeenCalledWith('已保存')
    expect(hasDetail(root)).toBe(true) // 同会话内保存不重置面板
})

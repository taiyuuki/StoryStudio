// workspace 实体保存回执与整树刷新快照的顺序竞态 — 后端 save_entity 是同步
// 命令、进入即拿写闸（进程内 RwLock + 跨进程锁文件）：同一本书的保存按请求
// 到达顺序串行落盘，落盘完成后才回执。前端因此有两个风险：
// - 场景 1：refresh 发起之后才落地的保存，旧快照里没有——快照照单全收会把
//   已保存的实体改回旧值；快照里其它文件的变化（别的实体 / 章节 / 线索）
//   又必须照常生效，不能永久漏掉；
// - 场景 2：同一实体连续提交、IPC 回执乱序返回——列表必须以磁盘最终状态
//   为准（成功提交中最后落盘的那份），失败的回执不占结果（乙失败时甲的
//   结果仍然生效），不能简单按「最后一次点击」或「回执到达顺序」猜。
//
// 钉住的行为：
// - 旧快照落地时，本会话已成功落地的实体写入不被覆盖，快照其余内容照常
//   采用；发起更晚的刷新覆盖记录后一切收敛，不重拉、不死循环；
// - 补丁的删除 / 新建分支同样钉住：旧快照晚于删除回执时，已删实体与引用
//   它的关系不复活；旧快照晚于建档回执时，新实体不丢、不重复；
// - 保存失败：列表不变、错误提示照旧；失败的回执不得顶掉已落地的结果；
// - 回执乱序：乙先到甲后到，列表最终是乙；甲在途时一次刷新落地（快照甲），
//   随后回执到达，最终仍是乙；
// - 会话边界：切书 / 同路径重开时迟到回执照旧 superseded，routeFsBatch 补偿
//   路径照旧；票号与写入记录不跨会话泄漏（旧记录不补丁新会话的快照、旧
//   已应用票号不压制新会话的保存落地）。
//
// 真实 Pinia（workspace + ui），在 Tauri 边界 mock invoke：写命令先真实改
// 「磁盘」再决定要不要挂起回执（挂起的只是回执，不是写入本身）；
// refresh_workspace 在处理请求时冻结快照（读盘），可挂起后按任意顺序放行
// （写法同 workspace.entitySession.spec.ts、workspace.refresh.spec.ts）。
import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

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
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { ElMessage, ElMessageBox } from 'element-plus'
import type { MessageBoxData } from 'element-plus'
import { useWorkspaceStore } from './workspace'
import type { EntityDto } from '@/api/backend'

// ── 「磁盘」模型：两本书各有实体 / 关系 / 章节 / 线索（A、B 有同 ID 的 lin） ──
interface EntitySeed {
    id:          string
    kind:        string
    displayName: string
    aliases:     string[]
}

interface Book {
    entities:  EntitySeed[]
    relations: { id: string, from: string, to: string, relation: string }[]
    chapters:  { id: string, title: string, scenes: { id: string, chapterId: string, title: string | null }[] }[]
    threads:   { id: string, title: string, priority: string, description: string | null, goal: string | null, scope: string | null, dueVolume: number | null, knowledge: never[] }[]
}

const disk: Record<string, Book> = {}

function resetDisk(): void {
    disk['/book-a'] = {
        entities: [
            { id: 'lin', kind: 'character', displayName: '林秀', aliases: [] },
            { id: 'shen', kind: 'character', displayName: '沈青', aliases: [] },
            { id: 'mo', kind: 'item', displayName: '墨砚', aliases: [] },
        ],
        relations: [{ id: 'ra', from: 'lin', to: 'mo', relation: 'knows' }],
        chapters:  [
            { id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲' }] },
        ],
        threads: [{ id: 'th_1', title: '旧信的来客', priority: 'main', description: null, goal: null, scope: null, dueVolume: null, knowledge: [] }],
    }
    disk['/book-b'] = {
        entities: [
            { id: 'lin', kind: 'character', displayName: '林中仙', aliases: [] },
            { id: 'tao', kind: 'item', displayName: '陶笛', aliases: [] },
        ],
        relations: [{ id: 'rb', from: 'lin', to: 'tao', relation: 'knows' }],
        chapters:  [
            { id: 'ch_01', title: '一章', scenes: [{ id: 'sb_01', chapterId: 'ch_01', title: 'B 甲' }] },
        ],
        threads: [{ id: 'th_1', title: 'B 书的线索', priority: 'minor', description: null, goal: null, scope: null, dueVolume: null, knowledge: [] }],
    }
}

/** 工作区快照：每次调用都从磁盘现算一份新对象——refresh_workspace 在处理
 *  请求时读盘，返回后磁盘再变也与这份快照无关（冻结语义） */
function workspaceDto(root: string) {
    const d = disk[root] ?? { entities: [], relations: [], chapters: [], threads: [] }

    return {
        root,
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      '书',
        chapters:       d.chapters.map(c => ({
            ...c,
            scenes: c.scenes.map(sc => ({ ...sc, pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 })),
        })),
        entities:       d.entities.map(e => ({ ...e })),
        relations:      d.relations.map(r => ({ ...r })),
        threads:        d.threads.map(t => ({ ...t })),
        unresolvedRefs: [],
        totalWords:     0,
    }
}

function sceneDetail(id: string) {
    return {
        id,
        chapterId:           'ch_01',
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

// ── 回执闸门：按请求到达顺序逐个认领（每个请求一扇门），放行顺序随意 ──
interface Gate {
    root:    string
    taken:   boolean
    payload: unknown
    promise: Promise<unknown>
    resolve: (v: unknown) => void
}

function makeGate(root: string): Gate {
    let resolve!: (v: unknown) => void
    const promise = new Promise<unknown>(r => { resolve = r })

    return { root, taken: false, payload: null, promise, resolve }
}

let saveGates: Gate[] = []
let refreshGates: Gate[] = []

/** 挂起下一发 save_entity 的回执（mock 先落盘再挂回执）。返回放行函数：
 *  不传值即以后端落盘后的实体作为回执 */
function hangSave(root: string): (receipt?: unknown) => void {
    const g = makeGate(root)
    saveGates.push(g)

    return (receipt?: unknown) => { g.resolve(receipt ?? g.payload) }
}

/** 挂起下一发 refresh_workspace 的快照（快照在处理请求时冻结）。返回放行函数 */
function hangRefresh(root: string): (snapshot?: unknown) => void {
    const g = makeGate(root)
    refreshGates.push(g)

    return (snapshot?: unknown) => { g.resolve(snapshot ?? g.payload) }
}

/** 闸门认领：第一扇未认领、root 匹配的门给这个请求 */
function takeGate(gates: Gate[], root: string): Gate | null {
    const g = gates.find(x => !x.taken && x.root === root)
    if (!g) return null
    g.taken = true

    return g
}

const state = { failNextSave: false }

function baseInvoke(cmd: string, args: { root?: string, sceneId?: string, kind?: string, name?: string, entityId?: string, entity?: { id: string, kind?: string, displayName?: string, aliases?: string[] } } = {}) {
    if (cmd === 'create_entity') {
        const root = args.root ?? ''
        const e: EntitySeed = { id: 'xin', kind: args.kind ?? 'character', displayName: args.name ?? '', aliases: [] }
        disk[root]!.entities.push(e) // 先落盘

        return Promise.resolve({ ...e })
    }
    if (cmd === 'delete_entity') {
        const d = disk[args.root ?? '']
        d.entities = d.entities.filter(x => x.id !== args.entityId)
        d.relations = d.relations.filter(r => r.from !== args.entityId && r.to !== args.entityId) // 先落盘（连同引用实体的关系）

        return Promise.resolve(undefined)
    }
    if (cmd === 'save_entity') {
        const root = args.root ?? ''

        // 后端拒绝：不落盘、直接回错误
        if (state.failNextSave) {
            state.failNextSave = false

            return Promise.reject(new Error('写盘失败'))
        }
        const payload = { ...args.entity, aliases: args.entity?.aliases ?? [] }
        const list = disk[root]!.entities
        const i = list.findIndex(x => x.id === args.entity?.id)
        if (i >= 0) list[i] = payload as EntitySeed // 先落盘（写闸串行）
        const g = takeGate(saveGates, root)
        if (g) {
            g.payload = payload // 回执=落盘后的实体原样回传

            return g.promise
        }

        return Promise.resolve(payload)
    }
    if (cmd === 'refresh_workspace') {
        const root = args.root ?? '/book-a'
        const snapshot = workspaceDto(root) // 处理请求时读盘冻结
        const g = takeGate(refreshGates, root)
        if (g) {
            g.payload = snapshot

            return g.promise
        }

        return Promise.resolve(snapshot)
    }
    if (cmd === 'open_project') return Promise.resolve(workspaceDto(args.root ?? '/book-a'))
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

function noToast(): void {
    expect(ElMessage.error, '不应有错误提示').not.toHaveBeenCalled()
    expect(ElMessage.warning, '不应有警告提示').not.toHaveBeenCalled()
    expect(ElMessage.success, '不应有成功提示').not.toHaveBeenCalled()
    expect(ElMessage.info, '不应有信息提示').not.toHaveBeenCalled()
}

let pinia: ReturnType<typeof createPinia>

/** 打开一本书（走真实 openRoot） */
async function open(root = '/book-a') {
    pinia = createPinia()
    setActivePinia(pinia)
    const ws = useWorkspaceStore()
    expect(await ws.openRoot(root)).toBe(true)
    await vi.advanceTimersByTimeAsync(0)

    return ws
}

/** 取 A 书 lin 的保存 DTO（草稿改名为 name） */
function linDto(ws: ReturnType<typeof useWorkspaceStore>, name: string): EntityDto {
    const base = ws.ws!.entities.find(e => e.id === 'lin')!

    return { ...base, displayName: name } as unknown as EntityDto
}

const diskLin = () => disk['/book-a'].entities.find(e => e.id === 'lin')!
const listLin = (ws: ReturnType<typeof useWorkspaceStore>) => ws.ws?.entities.find(e => e.id === 'lin')?.displayName

// 确认框（删除实体用）默认放行
const confirm = vi.mocked(ElMessageBox.confirm)

// mock 的确认回执（ElMessageBox.confirm 的真实类型是 Promise<MessageBoxData>，
// 而 MessageBoxData 是「对象 & 字面量联合」没法直接构造，这里按值断言）
const CONFIRM_OK = { value: '', action: 'confirm' } as unknown as MessageBoxData

beforeEach(() => {
    vi.useFakeTimers()
    stubs.clear()

    // afterEach 会 unstubAllGlobals：localStorage 每轮都要重新挂回共享 map
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；测试里静默即可
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    resetDisk()
    saveGates = []
    refreshGates = []
    state.failNextSave = false
    bridge.listen.mockReset()
    bridge.invoke.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    confirm.mockReset()
    confirm.mockResolvedValue(CONFIRM_OK)
    vi.mocked(ElMessage.error).mockClear()
    vi.mocked(ElMessage.warning).mockClear()
    vi.mocked(ElMessage.success).mockClear()
    vi.mocked(ElMessage.info).mockClear()
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── 场景 1：旧快照覆盖已保存的实体 ───────────────────────

it('场景1：旧快照晚于保存回执落地——已保存实体不被覆盖，快照里其它文件变化照常生效', async() => {
    const ws = await open('/book-a')

    // 磁盘上另一个实体先变了（墨砚→丙），随后发起一次刷新：快照冻结在
    // 「林秀（旧名）+ 墨砚=丙」
    disk['/book-a'].entities.find(e => e.id === 'mo')!.displayName = '丙'
    const releaseStale = hangRefresh('/book-a')
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    // 保存林秀→乙：mock 先落盘再回执，回执立即返回，列表显示乙
    expect(await ws.saveEntity(linDto(ws, '乙'))).toBe('saved')
    expect(listLin(ws)).toBe('乙')
    expect(ElMessage.success).toHaveBeenCalledWith('已保存')

    // 旧快照这时才落地：林秀不得被拽回旧名，墨砚=丙的变化照常生效
    releaseStale()
    await stale
    expect(listLin(ws)).toBe('乙')
    expect(ws.ws?.entities.find(e => e.id === 'mo')?.displayName).toBe('丙')

    // 之后发起的新刷新一切正常（磁盘已是乙）：正常落地、不重拉不死循环
    const refreshCount = calls('refresh_workspace').length
    await ws.refresh()
    expect(calls('refresh_workspace').length).toBe(refreshCount + 1)
    expect(listLin(ws)).toBe('乙')
    expect(ws.ws?.entities.find(e => e.id === 'mo')?.displayName).toBe('丙')
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('场景1：保存失败——列表不变、错误照旧，旧快照照常落地', async() => {
    const ws = await open('/book-a')
    disk['/book-a'].entities.find(e => e.id === 'mo')!.displayName = '丙'
    const releaseStale = hangRefresh('/book-a')
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    state.failNextSave = true
    expect(await ws.saveEntity(linDto(ws, '乙'))).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 写盘失败')
    expect(listLin(ws)).toBe('林秀') // 列表不变
    expect(ElMessage.success).not.toHaveBeenCalled()

    // 没有已落地的保存要保护：旧快照照单全收（其它文件变化生效）
    releaseStale()
    await stale
    expect(listLin(ws)).toBe('林秀')
    expect(ws.ws?.entities.find(e => e.id === 'mo')?.displayName).toBe('丙')
})

it('场景1：写入记录不跨会话——同路径重开后刷新不被旧记录补丁，新会话保存照常落地', async() => {
    const ws = await open('/book-a')
    expect(await ws.saveEntity(linDto(ws, '林秀儿'))).toBe('saved')
    expect(listLin(ws)).toBe('林秀儿')

    // 刚存完就同路径重开，且盘上的名字被外部改回「林秀」：旧会话的写入
    // 记录若泄漏，会把新会话的快照补丁回「林秀儿」、永远看不到外部改动
    diskLin().displayName = '林秀'
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)

    await ws.refresh()
    expect(listLin(ws)).toBe('林秀')

    // 新会话的保存照常落地（票号与记录都已随会话清空，不得被压制）
    expect(await ws.saveEntity(linDto(ws, '乙名'))).toBe('saved')
    expect(listLin(ws)).toBe('乙名')
    expect(diskLin().displayName).toBe('乙名')
    expect(ElMessage.success).toHaveBeenCalledWith('已保存')
})

it('场景1：删除的补丁——旧快照晚于删除回执落地，已删实体与引用它的关系不复活', async() => {
    const ws = await open('/book-a')

    // 磁盘上另一个实体先变（墨砚→丙），随后冻结一次旧快照：此刻 lin 与
    // 关系 ra（lin→mo）都还在
    disk['/book-a'].entities.find(e => e.id === 'mo')!.displayName = '丙'
    const releaseStale = hangRefresh('/book-a')
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    // 删除 lin（确认框放行）：盘上 lin 与 ra 一并删除，列表同步
    expect(await ws.deleteEntity('lin')).toBe('deleted')
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(false)
    expect(ws.ws?.relations.some(r => r.id === 'ra')).toBe(false)

    // 旧快照这时才落地：lin 不得复活、ra 不得回来；墨砚=丙照常生效
    releaseStale()
    await stale
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(false)
    expect(ws.ws?.relations.some(r => r.id === 'ra')).toBe(false)
    expect(ws.ws?.entities.find(e => e.id === 'mo')?.displayName).toBe('丙')
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('场景1：新建的补丁——旧快照晚于建档回执落地，新实体不丢、不重复', async() => {
    const ws = await open('/book-a')

    // 旧快照冻结：此刻还没有 xin
    const releaseStale = hangRefresh('/book-a')
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    // 建档：盘上多了 xin，回执立即返回，列表已补进
    const e = await ws.createEntity('character', '新角色')
    expect(e?.id).toBe('xin')
    expect(ws.ws?.entities.filter(x => x.id === 'xin')).toHaveLength(1)

    // 旧快照（没有 xin）这时才落地：不得把 xin 丢掉，也不得出现两条
    releaseStale()
    await stale
    expect(ws.ws?.entities.filter(x => x.id === 'xin')).toHaveLength(1)
    expect(ws.ws?.entities.find(x => x.id === 'xin')?.displayName).toBe('新角色')
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('场景1：会话清空——旧会话多次保存后同路径重开，新会话保存同一实体必须落地', async() => {
    const ws = await open('/book-a')

    // 旧会话连续保存两次：提交票号、已应用票号、落地序号、写入记录全部非零
    expect(await ws.saveEntity(linDto(ws, '甲一'))).toBe('saved')
    expect(await ws.saveEntity(linDto(ws, '甲二'))).toBe('saved')
    expect(listLin(ws)).toBe('甲二')

    // 同路径重开：状态必须随会话清空。若有人将来只清计数器、留下已应用
    // 票号的 Map，新会话取票会小于旧票号，保存被静默丢弃（返回 saved 但
    // 列表不动）——这条用例抓住它
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)

    expect(await ws.saveEntity(linDto(ws, '乙名'))).toBe('saved')
    expect(listLin(ws)).toBe('乙名')
    expect(diskLin().displayName).toBe('乙名')
    expect(ElMessage.success).toHaveBeenCalledWith('已保存')
})

// ── 场景 2：同一实体连续提交、回执乱序 ───────────────────

it('场景2：同一实体连续提交、回执乱序返回——列表以落盘结果为准（乙）', async() => {
    const ws = await open('/book-a')

    const release1 = hangSave('/book-a')
    const p1 = ws.saveEntity(linDto(ws, '甲')) // 发送后不等待，立刻发第二次
    await vi.advanceTimersByTimeAsync(0)
    const release2 = hangSave('/book-a')
    const p2 = ws.saveEntity(linDto(ws, '乙'))
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('save_entity')).toHaveLength(2)

    // mock 按到达顺序落盘（先甲后乙），但先放行乙的回执、再放行甲的回执
    release2()
    expect(await p2).toBe('saved')
    expect(listLin(ws)).toBe('乙')

    release1()
    expect(await p1).toBe('saved') // 甲也确实存成功过，返回值不变
    expect(listLin(ws)).toBe('乙') // 但列表不得被迟到的旧回执拽回甲
    expect(diskLin().displayName).toBe('乙')
})

it('场景2a：后一次提交失败（乙失败甲成功）——列表是甲，乙的失败弹错误', async() => {
    const ws = await open('/book-a')

    const release1 = hangSave('/book-a')
    const p1 = ws.saveEntity(linDto(ws, '甲'))
    await vi.advanceTimersByTimeAsync(0)

    state.failNextSave = true
    expect(await ws.saveEntity(linDto(ws, '乙'))).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 写盘失败')
    expect(ElMessage.success).not.toHaveBeenCalled() // 失败不假装已保存

    release1()
    expect(await p1).toBe('saved')
    expect(listLin(ws)).toBe('甲') // 乙失败不占结果，甲的落盘结果生效
    expect(diskLin().displayName).toBe('甲')
})

it('场景2b：前一次提交失败（甲失败乙成功）——列表是乙', async() => {
    const ws = await open('/book-a')

    state.failNextSave = true
    expect(await ws.saveEntity(linDto(ws, '甲'))).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 写盘失败')
    state.failNextSave = false

    expect(await ws.saveEntity(linDto(ws, '乙'))).toBe('saved')
    expect(listLin(ws)).toBe('乙')
    expect(diskLin().displayName).toBe('乙')
})

it('场景2c：两次都成功、回执顺序正常——列表是乙', async() => {
    const ws = await open('/book-a')

    expect(await ws.saveEntity(linDto(ws, '甲'))).toBe('saved')
    expect(listLin(ws)).toBe('甲')
    expect(await ws.saveEntity(linDto(ws, '乙'))).toBe('saved')
    expect(listLin(ws)).toBe('乙')
    expect(diskLin().displayName).toBe('乙')
})

it('场景2d：甲在途时刷新落地（快照甲），随后回执到达——最终以落盘结果为准', async() => {
    const ws = await open('/book-a')

    const release1 = hangSave('/book-a')
    const p1 = ws.saveEntity(linDto(ws, '甲'))
    await vi.advanceTimersByTimeAsync(0)

    // 快照在这两次写入之间读盘：内容是「甲」
    const releaseStale = hangRefresh('/book-a')
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    const release2 = hangSave('/book-a')
    const p2 = ws.saveEntity(linDto(ws, '乙'))
    await vi.advanceTimersByTimeAsync(0)

    releaseStale()
    await stale
    expect(listLin(ws)).toBe('甲') // 快照落地：此刻列表是甲

    release2()
    expect(await p2).toBe('saved')
    release1()
    expect(await p1).toBe('saved') // 甲回执后到：不得把列表拽回甲
    expect(listLin(ws)).toBe('乙')
    expect(diskLin().displayName).toBe('乙')
})

it('场景2e：连续提交在途时切书——旧回执 superseded，新书列表不被污染', async() => {
    const ws = await open('/book-a')

    const release1 = hangSave('/book-a')
    const p1 = ws.saveEntity(linDto(ws, '甲'))
    await vi.advanceTimersByTimeAsync(0)
    const release2 = hangSave('/book-a')
    const p2 = ws.saveEntity(linDto(ws, '乙'))
    await vi.advanceTimersByTimeAsync(0)

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const idxBefore = ws.indexVersion

    release2({ id: 'lin', kind: 'character', displayName: '乙', aliases: [] })
    release1({ id: 'lin', kind: 'character', displayName: '甲', aliases: [] })
    expect(await p2).toBe('superseded')
    expect(await p1).toBe('superseded')

    // B 书同 ID 的 lin 不得被 A 书的回执改写，代数与提示也不动
    expect(ws.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林中仙')
    expect(ws.indexVersion).toBe(idxBefore)
    noToast()
})

it('场景2e：连续提交在途时同路径重开——旧回执 superseded，补偿刷新收敛到磁盘', async() => {
    const ws = await open('/book-a')

    const release1 = hangSave('/book-a')
    const p1 = ws.saveEntity(linDto(ws, '甲'))
    await vi.advanceTimersByTimeAsync(0)
    const release2 = hangSave('/book-a')
    const p2 = ws.saveEntity(linDto(ws, '乙'))
    await vi.advanceTimersByTimeAsync(0)

    // 两次写入都已落盘（最终乙）：重开的新会话从磁盘读到乙，只有一条
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.ws?.entities.filter(e => e.id === 'lin')).toHaveLength(1)
    expect(listLin(ws)).toBe('乙')
    const refreshBefore = calls('refresh_workspace').length

    release2()
    expect(await p2).toBe('superseded')
    await vi.advanceTimersByTimeAsync(0)
    release1()
    expect(await p1).toBe('superseded')
    await vi.advanceTimersByTimeAsync(0)
    expect(ElMessage.success).not.toHaveBeenCalled() // 旧回执不弹提示

    // 每个迟到回执补一次文件事件重同步，新会话按正常链路收敛，不产生重复
    expect(calls('refresh_workspace').length).toBe(refreshBefore + 2)
    expect(ws.ws?.entities.filter(e => e.id === 'lin')).toHaveLength(1)
    expect(listLin(ws)).toBe('乙')
    noToast()
})

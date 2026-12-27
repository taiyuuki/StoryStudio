// workspace 实体写操作的会话保护与结果契约 — createEntity / saveEntity /
// deleteEntity / mergeEntities 四个写动作都「await 之后重新读 root.value /
// ws.value」：确认框挂起或请求在途时切书 / 同路径重开，写入会打到新项目、
// 迟到回执会改新会话的本地状态。钉住的行为：
// - 发起时捕获项目与会话，确认后、请求前、回执后各复核一次；
// - 确认期间会话已变 → 不发请求、不提示；
// - 回执迟到且会话已变 → 请求已打向发起项目（落盘在原项目，这是对的），但
//   新会话的 ws / relations / indexVersion / 提示一概不动；同路径重开时写入
//   已落在同一本书的磁盘上，按 writeScene 的做法触发一次文件事件重同步，
//   让新会话经正常链路（refresh_workspace）感知，旧回执不直接改列表；
// - 结果契约：saveEntity 返回 saved / failed / superseded；deleteEntity 返回
//   deleted / cancelled / failed / superseded；mergeEntities 返回 merged /
//   cancelled / failed / superseded；createEntity 成功返回实体，失败与作废
//   返回 null。成功路径的 indexVersion 计代与提示保持不变。
//
// 真实 Pinia（workspace + ui），在 Tauri 边界 mock invoke：写命令先真实改
// 「磁盘」再决定要不要挂起回执（挂起的只是回执，不是写入本身），get_scene /
// open_project 一律从磁盘状态现算（写法同 workspace.selectScene.spec.ts）。
import { toRaw } from 'vue'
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

// ── 「磁盘」模型：两本书各有实体 / 关系 / 章节 / 线索 ──────
// A 书与 B 书故意有同 ID 的实体 lin、线索 th_1（跨书同 ID 最容易串场）；
// 场景 ID 故意不同（A：sc_01…，B：sb_01），确认后才读 scene.value.id 的
// 缺陷会在 delete_fragment 的 sceneId 实参上现形
interface EntitySeed {
    id:          string
    kind:        string
    displayName: string
    aliases:     string[]
}

interface SceneSeed {
    id:        string
    chapterId: string
    title:     string | null
}

interface Book {
    entities:  EntitySeed[]
    relations: { id: string, from: string, to: string, relation: string }[]
    chapters:  { id: string, title: string, scenes: SceneSeed[] }[]
    threads:   { id: string, title: string, priority: string, description: string | null, goal: string | null, scope: string | null, dueVolume: number | null, knowledge: never[] }[]
}

const disk: Record<string, Book> = {}

function resetDisk(): void {
    disk['/book-a'] = {
        entities: [
            { id: 'lin', kind: 'character', displayName: '林秀', aliases: [] },
            { id: 'mo', kind: 'item', displayName: '墨砚', aliases: [] },
        ],
        relations: [{ id: 'ra', from: 'lin', to: 'mo', relation: 'knows' }],
        chapters:  [
            { id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲' }, { id: 'sc_02', chapterId: 'ch_01', title: '乙' }] },
            { id: 'ch_02', title: '二章', scenes: [{ id: 'sc_03', chapterId: 'ch_02', title: '丙' }] },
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
    const owner = Object.values(disk).find(b => b.chapters.some(c => c.scenes.some(sc => sc.id === id)))
    const chapter = owner?.chapters.find(c => c.scenes.some(sc => sc.id === id))

    return {
        id,
        chapterId:           chapter?.id ?? 'ch_01',
        chapterTitle:        chapter?.title ?? '一章',
        title:               '甲',
        pov:                 null,
        mood:                null,
        function:            null,
        summary:             null,
        storyTime:           null,
        unreadableFragments: [],
        fragments:           [
            { id: 'f1', text: '第一段\n', anchors: [], wordCount: 4 },
            { id: 'f2', text: '第二段\n', anchors: [], wordCount: 3 },
        ],
    }
}

// ── 回执闸门：第一个匹配 (命令, root) 的写命令挂起，放行后不再拦 ──
// 写命令先真实落盘再进闸门：挂起的只是回执，写入本身已经完成
const state = {
    gate:     null as { cmd: string, root: string, taken: boolean, promise: Promise<unknown>, resolve: (v: unknown) => void } | null,
    failSave: false,
}

/** 挂起下一发 (cmd, root) 的回执；返回放行函数（不传值即 undefined 回执） */
function hang(cmd: string, root: string) {
    let resolve!: (v: unknown) => void
    const promise = new Promise<unknown>(r => { resolve = r })
    state.gate = { cmd, root, taken: false, promise, resolve }

    return (value?: unknown) => resolve(value)
}

/** 闸门命中：第一个匹配 (命令, root) 的写命令挂起回执，放行后不再拦同名请求 */
function gateFor(cmd: string, root?: string): Promise<unknown> | null {
    const g = state.gate
    if (g && !g.taken && cmd === g.cmd && root === g.root) {
        g.taken = true

        return g.promise
    }

    return null
}

function baseInvoke(cmd: string, args: { root?: string, sceneId?: string, kind?: string, name?: string, entityId?: string, fromEntityId?: string, intoEntityId?: string, fragmentId?: string, chapterId?: string, threadId?: string, entity?: { id: string, kind?: string, displayName?: string, aliases?: string[] } } = {}) {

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
    if (cmd === 'delete_fragment') {
        return gateFor(cmd, args.root) ?? Promise.resolve(undefined)
    }
    if (cmd === 'delete_chapter') {
        const d = disk[args.root ?? '']
        d.chapters = d.chapters.filter(c => c.id !== args.chapterId)

        return gateFor(cmd, args.root) ?? Promise.resolve(undefined)
    }
    if (cmd === 'delete_scene') {
        const d = disk[args.root ?? '']
        for (const c of d.chapters) c.scenes = c.scenes.filter(sc => sc.id !== args.sceneId)

        return gateFor(cmd, args.root) ?? Promise.resolve(undefined)
    }
    if (cmd === 'delete_thread') {
        const d = disk[args.root ?? '']
        d.threads = d.threads.filter(t => t.id !== args.threadId)

        return gateFor(cmd, args.root) ?? Promise.resolve(undefined)
    }
    if (cmd === 'open_project' || cmd === 'refresh_workspace') return Promise.resolve(workspaceDto(args.root ?? ''))
    if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? 'sc_01'))
    if (cmd === 'save_entity' && state.failSave) return Promise.reject(new Error('写盘失败'))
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
const callArgs = (cmd: string) => calls(cmd).map(([, a]) => a)

function noToast(): void {
    expect(ElMessage.error, '不应有错误提示').not.toHaveBeenCalled()
    expect(ElMessage.warning, '不应有警告提示').not.toHaveBeenCalled()
    expect(ElMessage.success, '不应有成功提示').not.toHaveBeenCalled()
    expect(ElMessage.info, '不应有信息提示').not.toHaveBeenCalled()
}

// 确认框手动放行 / 取消（挂起期间会话可以切换）
const confirm = vi.mocked(ElMessageBox.confirm)

// mock 的确认回执（ElMessageBox.confirm 的真实类型是 Promise<MessageBoxData>，
// 而 MessageBoxData 是「对象 & 字面量联合」没法直接构造，这里按值断言）
const CONFIRM_OK = { value: '', action: 'confirm' } as unknown as MessageBoxData

function hangConfirm() {
    let accept!: () => void
    let cancel!: (reason?: unknown) => void
    confirm.mockImplementationOnce(() => new Promise<MessageBoxData>((res, rej) => {
        accept = () => res(CONFIRM_OK)
        cancel = (reason?: unknown) => rej(reason ?? new Error('用户取消'))
    }))

    return { accept: () => accept(), cancel: () => cancel(new Error('用户取消')) }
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
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── deleteEntity ─────────────────────────────────────────

it('deleteEntity 正常路径：确认后恰好一次请求打向发起项目，列表与关系过滤、indexVersion 计代、返回 deleted', async() => {
    const ws = await open('/book-a')
    const idxBefore = ws.indexVersion

    const r = await ws.deleteEntity('lin')
    expect(r).toBe('deleted')
    expect(calls('delete_entity')).toHaveLength(1)
    expect(callArgs('delete_entity')[0]).toMatchObject({ root: '/book-a', entityId: 'lin' })
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(false)
    expect(ws.ws?.relations.some(x => x.id === 'ra')).toBe(false)
    expect(ws.indexVersion).toBe(idxBefore + 1)
    expect(disk['/book-a'].entities.some(e => e.id === 'lin')).toBe(false)
})

it('deleteEntity 用户取消确认：cancelled，不发请求、本地不动', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteEntity('lin')
    await vi.advanceTimersByTimeAsync(0)
    expect(confirm).toHaveBeenCalledOnce()
    box.cancel()

    expect(await pending).toBe('cancelled')
    expect(calls('delete_entity')).toHaveLength(0)
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(true)
    noToast()
})

it('deleteEntity 确认期间切到另一本书：两个项目都不得发出 delete_entity，B 书 lin 原样、无提示', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteEntity('lin')
    await vi.advanceTimersByTimeAsync(0)
    expect(confirm).toHaveBeenCalledOnce()
    await ws.openRoot('/book-b') // 确认框挂起期间切书：B 书也有同 ID 的 lin
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.ws?.entities.some(e => e.id === 'lin' && e.displayName === '林中仙')).toBe(true)

    box.accept() // 作者此刻才点「删除」——但这次操作属于书 A 的旧会话
    expect(await pending).toBe('superseded')
    expect(calls('delete_entity')).toHaveLength(0) // 对 A、对 B 都不发
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(true) // B 书 lin 仍在列表
    expect(ws.ws?.relations.some(x => x.id === 'rb')).toBe(true)
    noToast()
})

it('deleteEntity 确认期间同路径重开：旧确认作废，不发请求、新会话列表原样', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteEntity('lin')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(true)

    box.accept()
    expect(await pending).toBe('superseded')
    expect(calls('delete_entity')).toHaveLength(0)
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(true) // 新会话的 lin 仍在
    noToast()
})

it('deleteEntity 回执在途时切书：请求已打向发起项目，新项目的列表、关系、代数与提示都不得变', async() => {
    const ws = await open('/book-a')
    const release = hang('delete_entity', '/book-a')

    const pending = ws.deleteEntity('lin')
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('delete_entity')).toHaveLength(1)
    expect(callArgs('delete_entity')[0]).toMatchObject({ root: '/book-a', entityId: 'lin' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const idxBefore = ws.indexVersion

    release() // 迟到的删除回执
    expect(await pending).toBe('superseded')

    // 删除已落在发起项目（磁盘上的 A 书确实少了 lin），但 B 书一概不动
    expect(disk['/book-a'].entities.some(e => e.id === 'lin')).toBe(false)
    expect(ws.ws?.entities.some(e => e.id === 'lin' && e.displayName === '林中仙')).toBe(true)
    expect(ws.ws?.relations.some(x => x.id === 'rb')).toBe(true)
    expect(ws.indexVersion).toBe(idxBefore)
    noToast()
})

it('deleteEntity 删除失败：failed、错误提示照旧、本地不动', async() => {
    const ws = await open('/book-a')
    bridge.invoke.mockImplementationOnce(() => Promise.reject(new Error('磁盘只读')))

    const r = await ws.deleteEntity('lin')
    expect(r).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 磁盘只读')
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(true)
    expect(ws.indexVersion).toBe(0)
})

// ── createEntity ─────────────────────────────────────────

it('createEntity 正常路径：返回实体、列表新增、indexVersion 计代', async() => {
    const ws = await open('/book-a')
    const idxBefore = ws.indexVersion

    const e = await ws.createEntity('character', '新角色')
    expect(e?.id).toBe('xin')
    expect(ws.ws?.entities.some(x => x.id === 'xin')).toBe(true)
    expect(ws.indexVersion).toBe(idxBefore + 1)
})

it('createEntity 回执迟到且已切书：B 书列表不进旧实体、无提示、indexVersion 不变、返回 null', async() => {
    const ws = await open('/book-a')
    const release = hang('create_entity', '/book-a')

    const pending = ws.createEntity('character', '新角色')
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('create_entity')).toHaveLength(1)
    expect(callArgs('create_entity')[0]).toMatchObject({ root: '/book-a', kind: 'character', name: '新角色' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const idxBefore = ws.indexVersion

    release({ id: 'xin', kind: 'character', displayName: '新角色', aliases: [] })
    expect(await pending).toBeNull()
    expect(ws.ws?.entities.some(x => x.id === 'xin')).toBe(false) // 不得 push 进 B 的列表
    expect(ws.indexVersion).toBe(idxBefore)
    noToast()
})

it('createEntity 回执迟到但同路径重开：旧回执不直接改列表（不产生重复），经文件事件重同步让新会话感知', async() => {
    const ws = await open('/book-a')
    const release = hang('create_entity', '/book-a')

    const pending = ws.createEntity('character', '新角色')
    await vi.advanceTimersByTimeAsync(0)

    // 写入已落在同一本书的磁盘上：重开的新会话经 open_project 读到它，只有一条
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.ws?.entities.filter(x => x.id === 'xin')).toHaveLength(1)
    const refreshBefore = calls('refresh_workspace').length

    release({ id: 'xin', kind: 'character', displayName: '新角色', aliases: [] })
    expect(await pending).toBeNull()

    // 旧回执不直接 push：列表里没有出现第二条 xin
    expect(ws.ws?.entities.filter(x => x.id === 'xin')).toHaveLength(1)

    // 补了一次文件事件重同步，新会话按正常链路（refresh_workspace）收敛
    expect(calls('refresh_workspace').length).toBe(refreshBefore + 1)
    noToast()
})

it('createEntity 创建失败：返回 null、错误提示照旧', async() => {
    const ws = await open('/book-a')
    bridge.invoke.mockImplementationOnce(() => Promise.reject(new Error('ID 分配失败')))

    const e = await ws.createEntity('character', '新角色')
    expect(e).toBeNull()
    expect(ElMessage.error).toHaveBeenCalledWith('Error: ID 分配失败')
    expect(ws.ws?.entities.some(x => x.id === 'xin')).toBe(false)
})

// ── saveEntity ───────────────────────────────────────────

it('saveEntity 正常路径：以后端回执更新列表、indexVersion 计代、已保存提示、返回 saved', async() => {
    const ws = await open('/book-a')
    const idxBefore = ws.indexVersion
    const dto = { ...ws.ws!.entities[0]!, displayName: '林秀儿' } as unknown as EntityDto

    const r = await ws.saveEntity(dto)
    expect(r).toBe('saved')
    expect(calls('save_entity')).toHaveLength(1)
    expect(callArgs('save_entity')[0]).toMatchObject({ root: '/book-a' })
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿')
    expect(ws.indexVersion).toBe(idxBefore + 1)
    expect(ElMessage.success).toHaveBeenCalledWith('已保存')
})

it('saveEntity 回执迟到且已切书：B 书同 ID 实体不变、无已保存提示、indexVersion 不变、返回 superseded', async() => {
    const ws = await open('/book-a')
    const release = hang('save_entity', '/book-a')
    const dto = { ...ws.ws!.entities[0]!, displayName: '林秀儿' } as unknown as EntityDto

    const pending = ws.saveEntity(dto)
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('save_entity')).toHaveLength(1)

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const idxBefore = ws.indexVersion

    release({ ...dto }) // A 书的保存回执这时才回来
    expect(await pending).toBe('superseded')

    // B 书同 ID 的 lin 不得被 A 书的回执改写
    expect(ws.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林中仙')
    expect(ws.indexVersion).toBe(idxBefore)
    expect(ElMessage.success).not.toHaveBeenCalled()
    noToast()
})

it('saveEntity 回执迟到但同路径重开：不弹已保存、不直接改列表，经文件事件重同步收敛到磁盘', async() => {
    const ws = await open('/book-a')
    const release = hang('save_entity', '/book-a')
    const dto = { ...ws.ws!.entities[0]!, displayName: '林秀儿' } as unknown as EntityDto

    const pending = ws.saveEntity(dto)
    await vi.advanceTimersByTimeAsync(0)

    // 写入已落在同一本书的磁盘上，重开的新会话已经从磁盘读到新名字
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林秀儿')
    const idxBefore = ws.indexVersion
    const refreshBefore = calls('refresh_workspace').length

    release({ ...dto })
    expect(await pending).toBe('superseded')
    expect(ElMessage.success).not.toHaveBeenCalled() // 旧回执不弹提示

    // 补了一次文件事件重同步；列表对象来自重同步刷新，不是旧回执塞进去的那个
    expect(calls('refresh_workspace').length).toBe(refreshBefore + 1)
    expect(ws.indexVersion).toBe(idxBefore + 1)
    expect(toRaw(ws.ws!.entities.find(e => e.id === 'lin')!)).not.toBe(dto) // 来自重同步刷新，不是旧回执塞进来的
    expect(ws.ws?.entities.find(e => e.id === 'lin')?.displayName).toBe('林秀儿')
})

it('saveEntity 保存失败：failed、错误提示照旧、本地不动', async() => {
    const ws = await open('/book-a')
    state.failSave = true
    const dto = { ...ws.ws!.entities[0]!, displayName: '林秀儿' } as unknown as EntityDto

    const r = await ws.saveEntity(dto)
    expect(r).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 写盘失败')
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀')
    expect(ws.indexVersion).toBe(0)
    expect(ElMessage.success).not.toHaveBeenCalled()
})

// ── mergeEntities ────────────────────────────────────────

it('mergeEntities 正常路径：merged、恰好一次请求与一次刷新、成功提示照旧', async() => {
    const ws = await open('/book-a')

    const r = await ws.mergeEntities('lin', 'mo')
    expect(r).toBe('merged')
    expect(calls('merge_entities')).toHaveLength(1)
    expect(callArgs('merge_entities')[0]).toMatchObject({ root: '/book-a', fromEntityId: 'lin', intoEntityId: 'mo' })
    expect(ElMessage.success).toHaveBeenCalled()
    expect(calls('refresh_workspace')).toHaveLength(1)
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(false)
})

it('mergeEntities 合并失败：failed、错误提示照旧、不刷新', async() => {
    const ws = await open('/book-a')
    bridge.invoke.mockImplementationOnce(() => Promise.reject(new Error('合并冲突')))

    const r = await ws.mergeEntities('lin', 'mo')
    expect(r).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 合并冲突')
    expect(calls('refresh_workspace')).toHaveLength(0)
    expect(ws.ws?.entities.some(e => e.id === 'lin')).toBe(true)
})

it('mergeEntities 用户取消确认：cancelled、不发请求', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.mergeEntities('lin', 'mo')
    await vi.advanceTimersByTimeAsync(0)
    expect(confirm).toHaveBeenCalledOnce()
    box.cancel()

    expect(await pending).toBe('cancelled')
    expect(calls('merge_entities')).toHaveLength(0)
    noToast()
})

it('mergeEntities 确认期间切到另一本书：不发 merge_entities、不刷新、不提示，B 书实体原样', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.mergeEntities('lin', 'mo')
    await vi.advanceTimersByTimeAsync(0)
    expect(confirm).toHaveBeenCalledOnce()
    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const refreshBefore = calls('refresh_workspace').length

    box.accept()
    expect(await pending).toBe('superseded')
    expect(calls('merge_entities')).toHaveLength(0) // 绝不能把合并打进 B 书
    expect(calls('refresh_workspace').length).toBe(refreshBefore) // 也不刷新
    expect(ws.ws?.entities.some(e => e.id === 'lin' && e.displayName === '林中仙')).toBe(true)
    noToast()
})

it('mergeEntities 回执在途时切书：请求打的是发起项目，新书不弹提示、不刷新、返回 superseded', async() => {
    const ws = await open('/book-a')
    const release = hang('merge_entities', '/book-a')

    const pending = ws.mergeEntities('lin', 'mo')
    await vi.advanceTimersByTimeAsync(0)
    expect(callArgs('merge_entities')[0]).toMatchObject({ root: '/book-a' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const refreshBefore = calls('refresh_workspace').length

    release('已把 林秀 并入 墨砚')
    expect(await pending).toBe('superseded')

    // 合并已落在发起项目（磁盘上的 A 书少了 lin），但 B 书不提示、不刷新
    expect(disk['/book-a'].entities.some(e => e.id === 'lin')).toBe(false)
    expect(ElMessage.success).not.toHaveBeenCalled()
    expect(calls('refresh_workspace').length).toBe(refreshBefore)
    expect(ws.ws?.entities.some(e => e.id === 'lin' && e.displayName === '林中仙')).toBe(true)
    noToast()
})

// ── 追加项：removeFragment / deleteChapter / deleteScene / deleteThread ──
// 同类缺陷：确认框 await 之后重新读 root.value（removeFragment 连场景 ID 都
// 是确认后才读 scene.value.id）。钉住：发起时捕获 root 与 session（removeFragment
// 连同 sceneId），确认后、请求前复核，请求全程用捕获值，回执后只对同一会话改
// 本地状态、刷新与提示。

it('removeFragment 正常路径：恰好一次请求，实参是发起时的 root + sceneId + fragmentId，片段移除并刷新', async() => {
    const ws = await open('/book-a')
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true)
    const refreshBefore = calls('refresh_workspace').length

    await ws.removeFragment('f1')
    expect(calls('delete_fragment')).toHaveLength(1)
    expect(callArgs('delete_fragment')[0]).toMatchObject({ root: '/book-a', sceneId: 'sc_01', fragmentId: 'f1' })
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(false)
    expect(calls('refresh_workspace').length).toBe(refreshBefore + 1)
    noToast()
})

it('removeFragment 确认期间切到另一本书：不发请求（sceneId 不得取当前场景），B 书场景原样、无提示', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.removeFragment('f1')
    await vi.advanceTimersByTimeAsync(0)
    expect(confirm).toHaveBeenCalledOnce()
    await ws.openRoot('/book-b') // 确认框挂起期间切书：B 的当前场景是 sb_01
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.scene?.id).toBe('sb_01')
    const refreshBefore = calls('refresh_workspace').length

    box.accept()
    await pending
    expect(calls('delete_fragment')).toHaveLength(0) // 对 A、对 B 都不发
    expect(calls('refresh_workspace').length).toBe(refreshBefore) // 也不刷新
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true) // B 书场景片段原样
    noToast()
})

it('removeFragment 确认期间同路径重开：旧确认作废，不发请求、新会话场景原样', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.removeFragment('f1')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true)

    box.accept()
    await pending
    expect(calls('delete_fragment')).toHaveLength(0)
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true)
    noToast()
})

it('removeFragment 回执在途时切书：请求打的是发起项目与发起场景，新会话的场景与提示都不变', async() => {
    const ws = await open('/book-a')
    const release = hang('delete_fragment', '/book-a')

    const pending = ws.removeFragment('f1')
    await vi.advanceTimersByTimeAsync(0)
    expect(callArgs('delete_fragment')[0]).toMatchObject({ root: '/book-a', sceneId: 'sc_01', fragmentId: 'f1' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const refreshBefore = calls('refresh_workspace').length

    release()
    await pending
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true) // B 书场景片段原样
    expect(ws.scene?.id).toBe('sb_01')
    expect(calls('refresh_workspace').length).toBe(refreshBefore)
    noToast()
})

it('removeFragment 同一会话内确认期间切到别的场景：请求仍打发起场景，新当前场景的片段列表原样', async() => {
    const ws = await open('/book-a')
    expect(ws.scene?.id).toBe('sc_01')

    const box = hangConfirm()
    const pending = ws.removeFragment('f1')
    await vi.advanceTimersByTimeAsync(0)
    await ws.selectScene('sc_02') // 同一会话、当前场景换了（sc_02 里也有同 ID 片段 f1）
    await vi.advanceTimersByTimeAsync(0)
    expect(ws.scene?.id).toBe('sc_02')
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true)

    box.accept()
    await pending
    expect(calls('delete_fragment')).toHaveLength(1)
    expect(callArgs('delete_fragment')[0]).toMatchObject({ root: '/book-a', sceneId: 'sc_01', fragmentId: 'f1' }) // 不是当前场景 sc_02
    // 本地过滤不得把别的场景里同 ID 的片段从当前列表抹掉
    expect(ws.scene?.id).toBe('sc_02')
    expect(ws.scene?.fragments.some(f => f.id === 'f1')).toBe(true)
    noToast()
})

it('removeFragment 确认期间当前场景被外部删掉（scene 置空）：请求照常打发起场景、不报错', async() => {
    const ws = await open('/book-a')

    const box = hangConfirm()
    const pending = ws.removeFragment('f1')
    await vi.advanceTimersByTimeAsync(0)
    ws.scene = null // 外部删除链路会把打开的场景清成 null

    box.accept()
    await pending
    expect(calls('delete_fragment')).toHaveLength(1)
    expect(callArgs('delete_fragment')[0]).toMatchObject({ root: '/book-a', sceneId: 'sc_01', fragmentId: 'f1' })
    noToast() // 删除本身成功了，场景不在当前视图不应报错
    expect(ws.scene).toBeNull()
})

it('deleteChapter 正常路径：恰好一次请求打向发起项目，章节移除、打开的场景一并清掉', async() => {
    const ws = await open('/book-a')
    expect(ws.scene?.chapterId).toBe('ch_01')

    await ws.deleteChapter('ch_01')
    expect(calls('delete_chapter')).toHaveLength(1)
    expect(callArgs('delete_chapter')[0]).toMatchObject({ root: '/book-a', chapterId: 'ch_01' })
    expect(ws.ws?.chapters.some(c => c.id === 'ch_01')).toBe(false)
    expect(ws.scene).toBeNull() // 打开的场景属于被删章节
    noToast()
})

it('deleteChapter 确认期间切到另一本书：不发请求，B 书章节原样、无提示', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteChapter('ch_01')
    await vi.advanceTimersByTimeAsync(0)
    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)

    box.accept()
    await pending
    expect(calls('delete_chapter')).toHaveLength(0)
    expect(ws.ws?.chapters.some(c => c.id === 'ch_01')).toBe(true)
    noToast()
})

it('deleteChapter 回执在途时切书：请求打发起项目，新会话的章节树、打开场景与刷新都不变', async() => {
    const ws = await open('/book-a')
    const release = hang('delete_chapter', '/book-a')

    const pending = ws.deleteChapter('ch_01')
    await vi.advanceTimersByTimeAsync(0)
    expect(callArgs('delete_chapter')[0]).toMatchObject({ root: '/book-a', chapterId: 'ch_01' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const refreshBefore = calls('refresh_workspace').length

    release()
    await pending
    expect(ws.scene?.id).toBe('sb_01') // B 书打开的场景不得被旧回执清掉
    expect(calls('refresh_workspace').length).toBe(refreshBefore) // 也不刷新
    expect(ws.ws?.chapters.some(c => c.id === 'ch_01')).toBe(true) // B 书章节原样
    noToast()
})

it('deleteChapter 确认期间同路径重开：旧确认作废，不发请求、新会话章节原样', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteChapter('ch_01')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true)
    await vi.advanceTimersByTimeAsync(0)

    box.accept()
    await pending
    expect(calls('delete_chapter')).toHaveLength(0)
    expect(ws.ws?.chapters.some(c => c.id === 'ch_01')).toBe(true)
    noToast()
})

it('deleteScene 正常路径：恰好一次请求，场景从章节树移除、打开的场景清掉', async() => {
    const ws = await open('/book-a')

    await ws.deleteScene('sc_01')
    expect(calls('delete_scene')).toHaveLength(1)
    expect(callArgs('delete_scene')[0]).toMatchObject({ root: '/book-a', sceneId: 'sc_01' })
    expect(ws.ws?.chapters.find(c => c.id === 'ch_01')?.scenes.some(sc => sc.id === 'sc_01')).toBe(false)
    expect(ws.scene).toBeNull()
    noToast()
})

it('deleteScene 确认期间切到另一本书：不发请求，B 书场景原样、无提示', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteScene('sc_01')
    await vi.advanceTimersByTimeAsync(0)
    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)

    box.accept()
    await pending
    expect(calls('delete_scene')).toHaveLength(0)
    expect(ws.ws?.chapters.find(c => c.id === 'ch_01')?.scenes.some(sc => sc.id === 'sb_01')).toBe(true)
    noToast()
})

it('deleteScene 回执在途时切书：请求打发起项目，新会话不刷新、章节树原样', async() => {
    const ws = await open('/book-a')
    const release = hang('delete_scene', '/book-a')

    const pending = ws.deleteScene('sc_01')
    await vi.advanceTimersByTimeAsync(0)
    expect(callArgs('delete_scene')[0]).toMatchObject({ root: '/book-a', sceneId: 'sc_01' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)
    const refreshBefore = calls('refresh_workspace').length

    release()
    await pending
    expect(ws.ws?.chapters.find(c => c.id === 'ch_01')?.scenes.some(sc => sc.id === 'sb_01')).toBe(true)
    expect(calls('refresh_workspace').length).toBe(refreshBefore) // 基线会顺带刷新新书
    noToast()
})

it('deleteThread 正常路径：恰好一次请求打向发起项目，线索移除', async() => {
    const ws = await open('/book-a')

    await ws.deleteThread('th_1')
    expect(calls('delete_thread')).toHaveLength(1)
    expect(callArgs('delete_thread')[0]).toMatchObject({ root: '/book-a', threadId: 'th_1' })
    expect(ws.ws?.threads.some(t => t.id === 'th_1')).toBe(false)
    expect(disk['/book-a'].threads.some(t => t.id === 'th_1')).toBe(false)
    noToast()
})

it('deleteThread 确认期间切到另一本书：不发请求，B 书同 ID 线索原样、无提示', async() => {
    const ws = await open('/book-a')
    const box = hangConfirm()

    const pending = ws.deleteThread('th_1')
    await vi.advanceTimersByTimeAsync(0)
    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)

    box.accept()
    await pending
    expect(calls('delete_thread')).toHaveLength(0)
    expect(ws.ws?.threads.some(t => t.id === 'th_1' && t.title === 'B 书的线索')).toBe(true)
    noToast()
})

it('deleteThread 回执在途时切书：请求打发起项目，B 书同 ID 线索原样、无提示', async() => {
    const ws = await open('/book-a')
    const release = hang('delete_thread', '/book-a')

    const pending = ws.deleteThread('th_1')
    await vi.advanceTimersByTimeAsync(0)
    expect(callArgs('delete_thread')[0]).toMatchObject({ root: '/book-a', threadId: 'th_1' })

    await ws.openRoot('/book-b')
    await vi.advanceTimersByTimeAsync(0)

    release()
    await pending
    expect(ws.ws?.threads.some(t => t.id === 'th_1' && t.title === 'B 书的线索')).toBe(true)
    noToast()
})

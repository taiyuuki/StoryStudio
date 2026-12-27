// workspace 侧 — 看板依赖的文件事件分流回归：线索文件代数、实体档案计代
//
// 真实 Pinia（workspace + timeline + ui），走真实的 openRoot，文件事件经
// bridge.listen 注册的 project-fs-changed 回调进入 routeFsBatch 分流
// （写法同 stores/workspace.timeline.spec.ts）。
//
// 钉住的行为：
// - threads.toml 事件 → threadsVersion 计代（refresh() 失败也计——改坏时
//   refresh 报错并保留旧 ws，代数是看板感知这次变化的唯一线索），但不进
//   indexVersion：看板依赖的文件不必全部进时间线索引，不能让时间线跟着
//   无谓重拉；
// - 实体档案是场景索引的真实输入（显示名）：文件事件与应用内的
//   createEntity / saveEntity / deleteEntity 都给 indexVersion 计代，
//   时间线据此重拉；
// - 对照组：fragments 事件仍驱动 indexVersion 与时间线重拉（证明断言不空转）。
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

import { ElMessage } from 'element-plus'
import { useTimelineStore } from './timeline'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'

let pinia: ReturnType<typeof createPinia>

const disk = {
    entities:     [{ id: 'lin', kind: 'character', displayName: '林秀' }],
    threadTitle:  '旧信的来客',
    refreshFails: false,
}

/** 事件回调（onFsChanged 注册的 project-fs-changed 处理器） */
function fsCallback(files: string[]) {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files } })
}

/** 300ms 批处理 + 150ms 时间线防抖重拉都在内 */
async function notify(files: string[]) {
    fsCallback(files)
    await vi.advanceTimersByTimeAsync(500)
}

function workspaceDto(root: string) {
    return {
        root,
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      '书',
        chapters:       [{ id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
        entities:       disk.entities,
        relations:      [],
        threads:        [{ id: 't_letter', title: disk.threadTitle, priority: 'main', plantedAt: 'sc_01', revealedAt: null, resolvedAt: null, abandoned: false, dueVolume: null, description: null, goal: null, scope: null, tags: [], knowledge: [] }],
        unresolvedRefs: [],
        totalWords:     1,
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

function baseInvoke(cmd: string, args: { root?: string, sceneId?: string, kind?: string, name?: string, entity?: { id: string, kind: string, displayName: string } } = {}) {
    if (cmd === 'open_project' || cmd === 'refresh_workspace') {
        if (disk.refreshFails) return Promise.reject(new Error('解析 threads.toml 失败'))

        return Promise.resolve(workspaceDto(args.root ?? '/book'))
    }
    if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? 'sc_01'))
    if (cmd === 'create_entity') return Promise.resolve({ id: 'xin', kind: args.kind, displayName: args.name })
    if (cmd === 'save_entity') return Promise.resolve(args.entity)
    if (cmd === 'delete_entity') return Promise.resolve(undefined)
    if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    if (cmd === 'timeline_overview') {
        return Promise.resolve({
            bookTitle:     '书',
            eras:          [],
            volumes:       [],
            chapters:      [],
            entities:      [],
            scenes:        [],
            story:         [],
            reading:       [],
            stats:         { total: 0, dated: 0, unplaced: 0, unset: 0, earliest: null, latest: null },
            largeJumpDays: 360,
            warnings:      [],
        })
    }
    if (cmd === 'thread_board_overview') {
        return Promise.resolve({
            reference:  { source: 'none', sceneId: null, chapterId: null, chapterNo: null, totalChapters: 1 },
            chapters:   [],
            threads:    [],
            thresholds: { main: 10, minor: 20 },
            warnings:   [],
        })
    }
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

const timelineCalls = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'timeline_overview').length

async function open() {
    pinia = createPinia()
    setActivePinia(pinia)
    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    const ws = useWorkspaceStore()
    await ws.openRoot('/book')

    // 时间线开着：indexVersion 一变它就会防抖重拉，便于断言「不被牵连」
    const timeline = useTimelineStore()
    useUiStore().timelineOpen = true
    await vi.advanceTimersByTimeAsync(50)
    expect(timeline.overview).not.toBeNull() // 时间线已随开关加载
    expect(timelineCalls()).toBe(1)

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
        clear:      () => stubs.clear(),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；测试里静默即可
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    disk.entities = [{ id: 'lin', kind: 'character', displayName: '林秀' }]
    disk.threadTitle = '旧信的来客'
    disk.refreshFails = false
    vi.mocked(ElMessage.error).mockClear()
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

it('threads.toml 事件：threadsVersion 计代，但不进 indexVersion、时间线不重拉', async() => {
    const ws = await open()

    await notify(['threads.toml'])
    expect(ws.threadsVersion).toBe(1) // 线索文件代数 +1
    expect(ws.indexVersion).toBe(0) // 不进时间线索引
    expect(timelineCalls()).toBe(1) // 时间线不被牵连

    // 无关文件同理：refresh 成功但实体与线索内容都没变，谁也不重拉
    await notify(['config/compiler.toml'])
    expect(ws.indexVersion).toBe(0)
    expect(ws.threadsVersion).toBe(1)
    expect(timelineCalls()).toBe(1)
})

it('threads.toml 改坏（refresh_workspace 失败）：threadsVersion 仍计代', async() => {
    const ws = await open()

    disk.refreshFails = true
    await notify(['threads.toml'])
    expect(ws.threadsVersion).toBe(1) // refresh 失败也要计：看板据此感知「文件变过了」
    expect(ws.indexVersion).toBe(0)
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 解析 threads.toml 失败') // refresh 报错提示照旧
})

it('实体档案事件（外部改名）：indexVersion 计代、时间线重拉', async() => {
    const ws = await open()

    disk.entities = [{ id: 'lin', kind: 'character', displayName: '林秀儿' }]
    await notify(['entities/characters/lin.toml'])
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿') // ws 照常整树更新
    expect(ws.indexVersion).toBe(1) // 场景索引的真实输入：显示名变了要重算
    expect(ws.threadsVersion).toBe(0) // 线索文件没变，不动
    expect(timelineCalls()).toBe(2) // 时间线开着 → 防抖重拉一次
})

it('应用内 saveEntity 改显示名：indexVersion 计代（自身落盘）、时间线重拉', async() => {
    const ws = await open()
    const entity = { ...ws.ws!.entities[0]!, displayName: '林秀儿' }

    await ws.saveEntity(entity)
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿')
    expect(ws.indexVersion).toBe(1) // 自身落盘不经文件监听，时间线索据此感知
    await vi.advanceTimersByTimeAsync(200) // 时间线防抖重拉
    expect(timelineCalls()).toBe(2)
})

it('应用内 createEntity / deleteEntity 成功：各计一代、时间线各重拉一次', async() => {
    const ws = await open()

    await ws.createEntity('character', '新角色')
    expect(ws.ws?.entities.some(e => e.id === 'xin')).toBe(true)
    expect(ws.indexVersion).toBe(1)
    await vi.advanceTimersByTimeAsync(200) // 时间线防抖重拉
    expect(timelineCalls()).toBe(2)

    // ElMessageBox.confirm 的 mock 返回 undefined：await 放行，删除照常进行
    await ws.deleteEntity('xin')
    expect(ws.ws?.entities.some(e => e.id === 'xin')).toBe(false)
    expect(ws.indexVersion).toBe(2)
    await vi.advanceTimersByTimeAsync(200) // 时间线防抖重拉
    expect(timelineCalls()).toBe(3)
})

it('对照组：fragments 事件仍驱动 indexVersion 与时间线重拉', async() => {
    const ws = await open()

    await notify(['fragments/f_0001.md'])
    expect(ws.indexVersion).toBe(1)
    expect(timelineCalls()).toBe(2) // 开着 → 防抖重拉一次
})

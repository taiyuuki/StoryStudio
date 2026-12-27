// 时间线「回到正文」（enterScene）的关视图契约 — 只有「本次导航成功、仍是发起时
// 的项目会话（纪元未变）、且还是同一次视图打开（打开周期未变）」才关时间线：
//   同场景重读失败（场景 ID 本就等于目标，靠它推断成败必误判）不关；
//   其他场景读取失败不关；被作废（连点 / 取消 / 项目关闭或重开）不关；
//   关掉又重新打开后，迟到的跳转成功不得关掉新打开的视图。
//
// 真实 Pinia（workspace + timeline + ui），在 Tauri 边界 mock invoke，get_scene
// 可按「项目路径 + 场景 ID」挂一次性闸门控制回执时序（写法同 stores/threadBoard.spec.ts）。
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
import type { SceneDetailDto } from '@/api/backend'

/** 一次性闸门：第一个匹配 (root, sceneId) 的 get_scene 挂起；放行后不再拦
 *  后续同名请求——同路径重开时 openRoot 自己的读取必须照常通过 */
interface SceneGate {
    root:    string
    sceneId: string
    taken:   boolean
    promise: Promise<unknown>
    resolve: (value: unknown) => void
}

const state = {
    gates:     [] as SceneGate[],
    failScene: null as string | null,
}

function gateScene(root: string, sceneId: string): SceneGate {
    let resolve!: (value: unknown) => void
    const promise = new Promise<unknown>(r => { resolve = r })
    state.gates.push({ root, sceneId, taken: false, promise, resolve })

    return { root, sceneId, taken: false, promise, resolve }
}

function sceneDetail(id: string): SceneDetailDto {
    return {
        id,
        chapterId:           'ch_01',
        chapterTitle:        '第一章',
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

function projectDto(root: string) {
    return {
        root,
        name:           '书',
        bookTitle:      '书',
        chapters:       [{ id: 'ch_01', title: '第一章', scenes: [{ id: 'sc_01' }, { id: 'sc_02' }, { id: 'sc_03' }] }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     0,
    }
}

function baseInvoke(cmd: string, args: { root?: string; sceneId?: string } = {}) {
    if (cmd === 'open_project' || cmd === 'refresh_workspace') return Promise.resolve(projectDto(args.root ?? ''))
    if (cmd === 'get_scene') {
        const gate = state.gates.find(g => !g.taken && g.root === args.root && g.sceneId === args.sceneId)
        if (gate) {
            gate.taken = true

            return gate.promise
        }
        if (args.sceneId === state.failScene) return Promise.reject(new Error('读取场景失败'))

        return Promise.resolve(sceneDetail(args.sceneId ?? ''))
    }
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
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

let pinia: ReturnType<typeof createPinia>

/** 打开一本书（跨书用例里两本书共用同一 pinia——store 实例复用正是缺陷发生的形态） */
async function boot(root = '/book-a') {
    const ws = useWorkspaceStore()
    await ws.openRoot(root)

    return { ws, ui: useUiStore(), t: useTimelineStore() }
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

    state.gates = []
    state.failScene = null
    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    vi.mocked(ElMessage.error).mockClear()
    pinia = createPinia()
    setActivePinia(pinia)
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

async function openTimeline(ui: ReturnType<typeof useUiStore>) {
    ui.timelineOpen = true
    await vi.advanceTimersByTimeAsync(0)
}

it('正常跳转：切换成功落地 → 关时间线', async() => {
    const { ui, t, ws } = await boot()
    await openTimeline(ui)

    await t.enterScene('sc_02')
    expect(ws.scene?.id).toBe('sc_02')
    expect(ui.timelineOpen).toBe(false)
})

it('T4 同场景重读失败：错误照旧由 workspace 弹出，时间线保持打开', async() => {
    const { ui, t, ws } = await boot()
    await openTimeline(ui)
    expect(ws.scene?.id).toBe('sc_01')
    state.failScene = 'sc_01'

    await t.enterScene('sc_01')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 读取场景失败')
    expect(ws.scene?.id).toBe('sc_01')
    expect(ui.timelineOpen).toBe(true)
})

it('其他场景读取失败：时间线保持打开', async() => {
    const { ui, t, ws } = await boot()
    await openTimeline(ui)
    state.failScene = 'sc_02'

    await t.enterScene('sc_02')
    expect(ws.scene?.id).toBe('sc_01')
    expect(ui.timelineOpen).toBe(true)
})

it('快速连续点选两个触点：第一次被作废、第二次成功只关一次；第一次迟到回执不再动作', async() => {
    const { ui, t, ws } = await boot()
    await openTimeline(ui)

    const gate = gateScene('/book-a', 'sc_02')
    const first = t.enterScene('sc_02') // 第一次挂在读取上
    await vi.advanceTimersByTimeAsync(0)
    await t.enterScene('sc_03') // 第二次正常落地并关视图
    expect(ws.scene?.id).toBe('sc_03')
    expect(ui.timelineOpen).toBe(false)

    gate.resolve(sceneDetail('sc_02')) // 第一次的回执这时才到
    await first
    await vi.advanceTimersByTimeAsync(50)
    expect(ws.scene?.id).toBe('sc_03') // 没有把场景带走
    expect(ui.timelineOpen).toBe(false) // 也没有再动开关
})

it('A1b 关掉时间线又重新打开：迟到的跳转成功不关新打开的视图', async() => {
    const { ui, t } = await boot()
    await openTimeline(ui)

    const gate = gateScene('/book-a', 'sc_02')
    const pending = t.enterScene('sc_02') // 跳转挂在读取上
    await vi.advanceTimersByTimeAsync(0)
    ui.timelineOpen = false
    await vi.advanceTimersByTimeAsync(0) // 让「关」先被看见
    ui.timelineOpen = true // 用户重新打开时间线
    await vi.advanceTimersByTimeAsync(0)
    expect(ui.timelineOpen).toBe(true)

    gate.resolve(sceneDetail('sc_02')) // 迟到的跳转成功
    await pending
    await vi.advanceTimersByTimeAsync(50)
    expect(ui.timelineOpen).toBe(true) // 不得关掉重新打开的视图
})

it('会话纪元变了（root 被直接改、不经 openRoot）：迟到的跳转成功不关时间线', async() => {
    const { ws, ui, t } = await boot()
    await openTimeline(ui)

    const gate = gateScene('/book-a', 'sc_02')
    const pending = t.enterScene('sc_02') // 跳转挂在读取上
    await vi.advanceTimersByTimeAsync(0)
    ws.root = '/book-b' // 直接换书（测试 / 将来的新入口）：会话纪元 +1，navigation 不变
    await vi.advanceTimersByTimeAsync(0)
    expect(ui.timelineOpen).toBe(true)

    gate.resolve(sceneDetail('sc_02')) // 旧会话发起的跳转这时才成功落地
    await pending
    await vi.advanceTimersByTimeAsync(50)
    expect(ui.timelineOpen).toBe(true) // 会话已变：不得关掉新会话的时间线
})

it('同路径关闭重开（closeProject → openRoot）：旧请求作废，新会话的时间线不被关', async() => {
    const { ws, ui, t } = await boot('/book-a')
    await openTimeline(ui)

    // 挂起「重读当前场景」——重开后新会话回到的正是这个场景（lastScene 记忆）
    const gate = gateScene('/book-a', 'sc_01')
    const pending = t.enterScene('sc_01')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book-a')).toBe(true) // 同一路径重新打开（恢复存档等）
    ui.timelineOpen = true
    await vi.advanceTimersByTimeAsync(0)
    expect(ui.timelineOpen).toBe(true)

    gate.resolve(sceneDetail('sc_01')) // 旧请求这时才放行
    await pending
    await vi.advanceTimersByTimeAsync(50)
    expect(ui.timelineOpen).toBe(true) // 新会话的时间线不被迟到回执关掉
    expect(ws.scene?.id).toBe('sc_01')
})

it('T5 跨书同 ID：旧请求放行后不关新书的时间线', async() => {
    const a = await boot('/book-a')
    await openTimeline(a.ui)

    const gate = gateScene('/book-a', 'sc_02')
    const pending = a.t.enterScene('sc_02') // 书 A 的跳转挂在读取上
    await vi.advanceTimersByTimeAsync(0)
    await a.ws.closeProject()
    const b = await boot('/book-b')
    await b.ws.selectScene('sc_02') // 书 B 里打开同 ID 的场景
    b.ui.timelineOpen = true
    await vi.advanceTimersByTimeAsync(50)
    expect(b.ui.timelineOpen).toBe(true)

    gate.resolve(sceneDetail('sc_02')) // 书 A 的旧请求这时才放行
    await pending
    await vi.advanceTimersByTimeAsync(50)
    expect(b.ui.timelineOpen).toBe(true) // 新书的时间线不被迟到回执关掉
})

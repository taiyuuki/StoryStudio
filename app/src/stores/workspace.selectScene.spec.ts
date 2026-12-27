// workspace.selectScene 的结果契约 — 「跳回正文」类调用方（看板 enter / 时间线
// enterScene）据返回值决定是否关视图：
//   success    = 读取落地并已应用（切了场景或同场景合并），且落地时仍是当前导航；
//   failed     = 读取失败（错误提示照旧由 selectScene 弹出）；
//   superseded = 没有打开的项目，或请求在落地前被作废（更新的导航、取消导航、
//                项目关闭或重开——同路径重开与跨书同 ID 都拦在这里）。
//
// 真实 Pinia（workspace + ui），在 Tauri 边界 mock invoke，get_scene 可按
// 「项目路径 + 场景 ID」挂一次性闸门控制回执时序（写法同 stores/threadBoard.spec.ts）。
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
    reject:  (err: unknown) => void
}

const state = {
    gates:     [] as SceneGate[],
    failScene: null as string | null,
}

function gateScene(root: string, sceneId: string): SceneGate {
    let resolve!: (value: unknown) => void
    let reject!: (err: unknown) => void
    const promise = new Promise<unknown>((res, rej) => { resolve = res; reject = rej })
    state.gates.push({ root, sceneId, taken: false, promise, resolve, reject })

    return { root, sceneId, taken: false, promise, resolve, reject }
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
        chapters:       [{ id: 'ch_01', title: '第一章', scenes: [{ id: 's' }, { id: 's2' }] }],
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
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

let pinia: ReturnType<typeof createPinia>

/** 打开一本书（走真实 openRoot），返回 workspace store */
async function open(root = '/book') {
    pinia = createPinia()
    setActivePinia(pinia)
    const store = useWorkspaceStore()
    await store.openRoot(root)

    return store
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
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

it('没有打开的项目：superseded，不发请求', async() => {
    pinia = createPinia()
    setActivePinia(pinia)
    const ws = useWorkspaceStore()

    expect(await ws.selectScene('s')).toBe('superseded')
    expect(bridge.invoke).not.toHaveBeenCalledWith('get_scene', expect.anything())
})

it('切到其他场景成功：success，场景与上次位置记忆都已更新', async() => {
    const ws = await open()
    expect(ws.scene?.id).toBe('s')

    expect(await ws.selectScene('s2')).toBe('success')
    expect(ws.scene?.id).toBe('s2')
    expect(useUiStore().lastScene['/book']?.sceneId).toBe('s2')
})

it('同场景重读成功：success（合并路径照常落地）', async() => {
    const ws = await open()

    expect(await ws.selectScene('s')).toBe('success')
    expect(ws.scene?.id).toBe('s')
})

it('读取失败：failed，照旧弹错误提示，场景保持原样', async() => {
    const ws = await open()
    state.failScene = 's2'

    expect(await ws.selectScene('s2')).toBe('failed')
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 读取场景失败')
    expect(ws.scene?.id).toBe('s')
})

it('被更新导航作废：superseded，后到的导航才是最新意图', async() => {
    const ws = await open()
    const gate = gateScene('/book', 's2')
    const first = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)

    expect(await ws.selectScene('s3')).toBe('success') // 更晚的导航正常落地
    gate.resolve(sceneDetail('s2')) // 第一次的读取这时才回来
    expect(await first).toBe('superseded')
    expect(ws.scene?.id).toBe('s3')
})

it('cancelNavigation 作废在途切换：superseded', async() => {
    const ws = await open()
    const gate = gateScene('/book', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    ws.cancelNavigation()

    gate.resolve(sceneDetail('s2'))
    expect(await pending).toBe('superseded')
    expect(ws.scene?.id).toBe('s')
})

it('项目关闭后迟到回执：superseded', async() => {
    const ws = await open()
    const gate = gateScene('/book', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()

    gate.resolve(sceneDetail('s2'))
    expect(await pending).toBe('superseded')
    expect(ws.scene).toBeNull()
})

it('同路径关闭重开：旧请求作废，新会话不被旧回执带走', async() => {
    const ws = await open('/book')
    const gate = gateScene('/book', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book')).toBe(true) // 同一路径重新打开（恢复存档等）
    expect(ws.scene?.id).toBe('s') // 新会话自己回到上次位置

    gate.resolve(sceneDetail('s2')) // 旧请求这时才放行
    expect(await pending).toBe('superseded')
    expect(ws.scene?.id).toBe('s') // 新会话的场景保持原样
})

it('跨书同 ID：旧请求放行后不落进新书', async() => {
    const ws = await open('/book-a')
    const gate = gateScene('/book-a', 's')
    const pending = ws.selectScene('s')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book-b')).toBe(true)
    expect(ws.scene?.id).toBe('s') // 新书自己的 s

    gate.resolve(sceneDetail('s')) // 书 A 的旧请求这时才放行
    expect(await pending).toBe('superseded')
    expect(ws.root).toBe('/book-b')
    expect(ws.scene?.id).toBe('s') // 仍是新书自己的场景，没有被旧回执改写
})

// ── 作废后的失败回执：请求已不有效时，读取失败不得在当前会话里弹错 ──

it('切书后在途读取失败：superseded，不在新书里弹旧书的错误', async() => {
    const ws = await open('/book-a')
    const gate = gateScene('/book-a', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    expect(await ws.openRoot('/book-b')).toBe(true)

    gate.reject(new Error('读取场景失败'))
    expect(await pending).toBe('superseded')
    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ws.root).toBe('/book-b')
    expect(ws.scene?.id).toBe('s') // 新书自己的场景不受旧请求的失败影响
})

it('同路径重开后在途读取失败：superseded，不在新会话弹错误', async() => {
    const ws = await open('/book')
    const gate = gateScene('/book', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(await ws.openRoot('/book')).toBe(true)
    expect(ws.scene?.id).toBe('s') // 新会话自己回到上次位置

    gate.reject(new Error('读取场景失败'))
    expect(await pending).toBe('superseded')
    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ws.scene?.id).toBe('s') // 新会话的场景保持原样
})

it('cancelNavigation 作废后读取失败：superseded，不提示', async() => {
    const ws = await open()
    const gate = gateScene('/book', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    ws.cancelNavigation()

    gate.reject(new Error('读取场景失败'))
    expect(await pending).toBe('superseded')
    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ws.scene?.id).toBe('s')
})

it('项目关闭后读取失败：superseded，不提示', async() => {
    const ws = await open()
    const gate = gateScene('/book', 's2')
    const pending = ws.selectScene('s2')
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()

    gate.reject(new Error('读取场景失败'))
    expect(await pending).toBe('superseded')
    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ws.scene).toBeNull()
})

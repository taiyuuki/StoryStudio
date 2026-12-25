// 时间线加载竞态 — 视图关闭、同路径重开、连续修改、请求乱序时，
// 早于修改（或在上一会话发起）的回执不得覆盖新状态、不得清掉过期标记。
//
// 真实 Pinia（workspace + timeline），在 Tauri 边界用可手动放行的 promise
// 控制 timeline_overview 的回执时序。每个用例结束都销毁 Pinia：store 的 watcher
// 不随用例结束停止，留着会让「打开视图」触发前面用例遗留的实例一起去加载。
import { nextTick } from 'vue'
import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

vi.mock('./ui', async() => {
    const { reactive } = await import('vue')

    const state = reactive({
        timelineOpen:    false,
        lastScene:       {},
        rememberProject: vi.fn(),
        rememberScene:   vi.fn(),
    })

    return { useUiStore: () => state }
})

import { useUiStore } from './ui'
import { useTimelineStore } from './timeline'
import { useWorkspaceStore } from './workspace'
import type { TimelineOverviewDto } from '@/api/backend'

let pinia: ReturnType<typeof createPinia>

/** 在途的 timeline_overview 请求，按发起顺序排列；测试里手动放行 */
let pending: ((value: unknown) => void)[] = []

const book = (title: string): TimelineOverviewDto => ({
    bookTitle:     title,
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

/** 新会话：打开项目、视图关着（切书 watcher 不加载），之后由用例决定何时打开视图 */
async function boot() {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd !== 'timeline_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

        return new Promise(resolve => { pending.push(resolve) })
    })
    useUiStore().timelineOpen = false
    const ws = useWorkspaceStore()
    ws.root = '/book'
    await nextTick()

    return { ws, t: useTimelineStore(), ui: useUiStore() }
}

const requests = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'timeline_overview').length

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

/** 走真实的 openRoot（GitPanel 恢复存档、首页再次打开同一本书都是这条路径）：
 *  workspace 要读项目树与当前场景，这里把其余命令补齐；磁盘标题由用例控制 */
async function bootViaApi(disk: { title: string }) {

    // openRoot 会从 localStorage 找回暂存草稿（workspace 自己的机制，与本用例无关）
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
        if (cmd === 'open_project' || cmd === 'refresh_workspace') {
            return Promise.resolve({
                root:           '/book',
                name:           disk.title,
                author:         null,
                language:       null,
                bookId:         'b_root',
                bookTitle:      disk.title,
                chapters:       [{ id: 'ch_01', title: '一', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
                entities:       [],
                relations:      [],
                threads:        [],
                unresolvedRefs: [],
                totalWords:     1,
            })
        }
        if (cmd === 'get_scene') {
            return Promise.resolve({
                id:                  args.sceneId,
                chapterId:           'ch_01',
                chapterTitle:        '一',
                title:               '甲',
                pov:                 null,
                mood:                null,
                function:            null,
                summary:             null,
                storyTime:           null,
                unreadableFragments: [],
                fragments:           [],
            })
        }
        if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
        if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
        if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
        if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: '/book', attempt: 0, reason: null })
        if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
        if (cmd === 'deleted_fragments') return Promise.resolve([])
        if (cmd === 'stats_summary') {
            return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
        }
        if (cmd === 'timeline_overview') {
            return new Promise(resolve => { pending.push(resolve) })
        }
        throw new Error(`unexpected command: ${cmd}`)
    })
    useUiStore().timelineOpen = false
    await useWorkspaceStore().openRoot('/book')

    return { ws: useWorkspaceStore(), t: useTimelineStore(), ui: useUiStore() }
}

describe('时间线加载竞态', () => {
    it('加载在途时关闭视图、随后外部修改：旧回执不得清掉过期标记', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true // 打开视图 → 首次加载
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        ui.timelineOpen = false // 加载还在途，先关掉视图
        ws.indexVersion++ // 外部（MCP）改了项目：视图关着，只标过期
        await vi.advanceTimersByTimeAsync(0)
        expect(t.stale).toBe(true)

        pending[0](book('修改前')) // 旧请求这才返回：数据是修改之前算出来的
        await vi.advanceTimersByTimeAsync(0)
        expect(t.stale).toBe(true) // 过期标记不能被早于修改的回执清掉
        expect(t.loading).toBe(false)

        // 重新打开：因为已过期，必须重拉；拿到修改之后的数据才清除过期
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(2)
        pending[1](book('修改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('修改后')
        expect(t.stale).toBe(false)
    })

    it('视图开着：回执早于修改到达时先保留过期标记，等防抖重拉拿到新数据才清除', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        ws.indexVersion++ // 修改发生在回执之前、防抖重拉发起之前
        pending[0](book('修改前'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('修改前') // 旧内容保留，不闪空
        expect(t.stale).toBe(true)

        await vi.advanceTimersByTimeAsync(200) // 防抖到期 → 重拉
        expect(pending).toHaveLength(2)
        pending[1](book('修改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('修改后')
        expect(t.stale).toBe(false)
    })

    it('视图关着时连续外部修改、回执乱序：过期标记只被修改之后发起的请求清除', async() => {
        vi.useFakeTimers()
        const { ws, t } = await boot()
        const first = t.load()
        pending[0](book('初版'))
        await first
        expect(t.stale).toBe(false)

        // 两次重试都还在途，外部（MCP）连改两次
        const older = t.load()
        const newer = t.load()
        ws.indexVersion++
        ws.indexVersion++
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(3) // 视图关着：不自动重拉
        expect(t.stale).toBe(true)

        pending[2](book('重试·新')) // 较新的请求先回：它发起在修改之前，数据仍是旧的
        await newer
        expect(t.overview?.bookTitle).toBe('重试·新')
        expect(t.stale).toBe(true)

        pending[1](book('重试·旧')) // 旧请求的回执迟到：丢弃
        await older
        expect(t.overview?.bookTitle).toBe('重试·新')
        expect(t.stale).toBe(true)

        const fresh = t.load() // 修改之后发起的请求回来了，才清除过期
        pending[3](book('改完'))
        await fresh
        expect(t.overview?.bookTitle).toBe('改完')
        expect(t.stale).toBe(false)
    })

    it('同路径重开：上一会话在途的回执不落进新会话', async() => {
        const { ws, t } = await boot()
        const p = t.load() // 视图关着时也可能发起加载（重试 / 兜底）
        ws.root = '' // 关闭项目
        await nextTick()
        ws.root = '/book' // 同路径重开：视图没开，不发起新请求
        await nextTick()
        pending[0](book('上一会话')) // 这时才到：root 字符串相同，按路径拦不住
        await p

        expect(t.overview).toBeNull()
        expect(t.loading).toBe(false)
        expect(requests()).toBe(1)
    })

    it('同路径 openRoot（恢复存档 / 首页再次打开同一本书）：上一会话在途的回执不落地，视图开着就重新加载', async() => {
        vi.useFakeTimers()
        const disk = { title: '恢复前' }
        const { ws, t, ui } = await bootViaApi(disk)
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('恢复前'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('恢复前')

        const stale = t.load() // 一次重拉在途
        disk.title = '恢复后' // 磁盘在这期间变了（git restore）
        await ws.openRoot('/book') // GitPanel.restore 的写法：同一路径重新打开
        expect(t.overview).toBeNull() // 当作新会话：旧数据清空

        pending[1](book('恢复前·上一会话的回执')) // 这时才到：root 相同、也没有更新的请求拦它
        await stale
        expect(t.overview).toBeNull() // 不能落进新会话
        expect(t.stale).toBe(false)

        // 视图开着：新会话自己发起加载
        expect(pending).toHaveLength(3)
        expect(t.loading).toBe(true)
        pending[2](book('恢复后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('恢复后')
        expect(t.loading).toBe(false)
    })

    it('视图关着时同路径 openRoot：没有新请求接手，上一会话在途的回执只有会话纪元拦得住', async() => {
        vi.useFakeTimers()
        const disk = { title: '恢复前' }
        const { ws, t } = await bootViaApi(disk)
        const inflight = t.load() // 视图关着时发起的一次加载（重试 / 兜底）
        expect(pending).toHaveLength(1)

        await ws.openRoot('/book') // 同一路径重新打开；视图关着 → 不发起新请求
        expect(pending).toHaveLength(1) // 没有更新的请求取代它，序号守卫拦不住
        expect(t.overview).toBeNull()

        pending[0](book('上一会话')) // 这时才到：路径相同，只有会话号知道这已是新会话
        await inflight
        expect(t.overview).toBeNull() // 不落进新会话
        expect(t.loading).toBe(false)
        expect(t.stale).toBe(false)
    })

    it('关闭项目时在途的回执：不落回已清空的视图', async() => {
        const { ws, t } = await boot()
        const p = t.load()
        ws.root = ''
        await nextTick()
        pending[0](book('已关闭的书'))
        await p

        expect(t.overview).toBeNull()
        expect(t.loading).toBe(false)
        expect(t.stale).toBe(false)
    })
})

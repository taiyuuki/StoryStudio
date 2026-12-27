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

// ── 刷新失败与过期提示 ──────────────────────────────────
// 缺陷：视图开着时索引变化从不标过期，刷新失败只写 error 不动 stale——旧数据被静默
// 当作新数据展示，关掉再打开也不重拉。这一组钉住修复后的语义：索引一变旧数据立即
// 失效；失败保留旧内容但必须带着过期标记与原因；重试 / 索引再变 / 重开视图之外
// 不自动发请求；在途不重复发。

describe('刷新失败与过期提示', () => {

    /** 已成功加载一次，随后让下一次重拉失败：站在「有旧内容的失败」上 */
    async function bootLoadedThenFailing() {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)
        bridge.invoke.mockImplementation((cmd: string) =>
            cmd === 'timeline_overview'
                ? Promise.reject(new Error('索引读不出来'))
                : Promise.reject(new Error(`unexpected: ${cmd}`)))
        ws.indexVersion++ // 立刻标过期并防抖重拉 → 撞上失败
        await vi.advanceTimersByTimeAsync(200)

        expect(t.overview?.bookTitle).toBe('初版') // 旧数据保留
        expect(t.error).toBe('Error: 索引读不出来')
        expect(t.stale).toBe(true) // 失败也算过期：界面要提示，重开要重试

        return { ws, t, ui }
    }

    /** 失败之后把后端换回「排队式」成功回执，供后续用例手动放行 */
    function queueSuccesses(): void {
        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd !== 'timeline_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

            return new Promise(resolve => { pending.push(resolve) })
        })
    }

    it('索引一变立即使旧数据失效：视图开着也立刻标过期，不等回执也不等防抖', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.stale).toBe(false)

        ws.indexVersion++
        expect(t.stale).toBe(true) // 同一拍生效：开着关着都一样
        expect(t.overview?.bookTitle).toBe('初版') // 旧内容保留不闪空

        await vi.advanceTimersByTimeAsync(200) // 防抖到期重拉
        expect(pending).toHaveLength(2)
        pending[1](book('改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.stale).toBe(false)
    })

    it('刷新失败后不自动重试：等待期间不发新请求', async() => {
        const { t } = await bootLoadedThenFailing()
        const after = requests()
        await vi.advanceTimersByTimeAsync(1500)
        expect(requests()).toBe(after) // 只有用户重试 / 索引再变 / 重开视图才再发
        expect(t.stale).toBe(true)
        expect(t.error).not.toBe('')
    })

    it('失败后索引再变：防抖补拉一次，成功后错误与过期一起消失', async() => {
        const { ws, t } = await bootLoadedThenFailing()
        pending = [] // 只数失败之后补发的请求
        queueSuccesses()

        ws.indexVersion++ // 又一次修改
        await vi.advanceTimersByTimeAsync(200)
        expect(pending).toHaveLength(1) // 恰好一次
        pending[0](book('改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('改后')
        expect(t.error).toBe('')
        expect(t.stale).toBe(false)
    })

    it('失败后重开视图：立即重拉（过期含失败后），成功后提示消失', async() => {
        const { t, ui } = await bootLoadedThenFailing()
        pending = [] // 只数重开之后的请求
        queueSuccesses()

        ui.timelineOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ui.timelineOpen = true // 重开：过期（含失败后）→ 立即拉，不等防抖
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)
        pending[0](book('改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('改后')
        expect(t.error).toBe('')
        expect(t.stale).toBe(false)
    })

    it('失败后同路径 openRoot（恢复存档）：错误与过期不跨会话残留，视图开着自动重拉', async() => {
        vi.useFakeTimers()
        const disk = { title: '恢复前' }
        const { ws, t, ui } = await bootViaApi(disk)
        const base = bridge.invoke.getMockImplementation()
        let failedOnce = false
        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'timeline_overview' && !failedOnce) {
                failedOnce = true

                return Promise.reject(new Error('索引读不出来'))
            }

            return base!(cmd, args)
        })
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(t.error).toBe('Error: 索引读不出来')
        expect(t.stale).toBe(true)
        expect(t.overview).toBeNull() // 首次失败：没有旧数据可保留

        disk.title = '恢复后'
        await ws.openRoot('/book') // GitPanel 恢复存档的写法：同一路径重开
        expect(t.error).toBe('') // 上一会话的错误不残留
        expect(t.stale).toBe(false)
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1) // 新会话自己的加载
        pending[0](book('恢复后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('恢复后')
    })

    it('换项目：旧项目的错误、过期标记与旧数据都不残留', async() => {
        const { ws, t, ui } = await bootLoadedThenFailing()
        ui.timelineOpen = false // 关着换项目：不发新请求，正好看清「不残留」
        await vi.advanceTimersByTimeAsync(0)
        ws.root = '/book2'
        await nextTick()
        expect(t.overview).toBeNull()
        expect(t.error).toBe('')
        expect(t.stale).toBe(false)
        expect(t.loading).toBe(false)
    })

    it('重拉在途时索引又变：在途不重复发，早于修改的回执不清过期，落地后再补拉', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)

        ws.indexVersion++ // 第一次修改：防抖重拉
        await vi.advanceTimersByTimeAsync(200)
        expect(pending).toHaveLength(2)

        ws.indexVersion++ // 第二次修改落在重拉在途时
        const before = requests()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before) // 在途不重复发

        pending[1](book('第一次修改的回执')) // 它早于第二次修改
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('第一次修改的回执')
        expect(t.stale).toBe(true) // 不能清过期

        await vi.advanceTimersByTimeAsync(200) // 落地后补拉一次
        expect(pending).toHaveLength(3)
        pending[2](book('第二次修改之后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('第二次修改之后')
        expect(t.stale).toBe(false)
    })

    it('请求在途时关掉视图、期间索引又变、落地前重开：落地后补拉一次，最终拿到修改之后的数据', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)

        ws.indexVersion++ // 修改 1：150ms 后重拉在途
        await vi.advanceTimersByTimeAsync(200)
        expect(pending).toHaveLength(2)

        ui.timelineOpen = false // 在途时关掉
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被 watcher 看见（同一拍内开关会被合并）
        ws.indexVersion++ // 修改 2：视图关着，不排防抖
        ui.timelineOpen = true // 落地前重开：在途不重复发，但必须排下后续补拉

        pending[1](book('修改1')) // 回执落地：发起在修改 2 之前，清不掉过期
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('修改1')
        expect(t.stale).toBe(true)

        await vi.advanceTimersByTimeAsync(200) // 防抖到期：补拉恰好一次
        expect(requests()).toBe(3)
        pending[2](book('修改2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('修改2')
        expect(t.stale).toBe(false)
        expect(t.loading).toBe(false)
    })

    it('同样的关 / 变 / 重开，但在途回执落地时版本没有变：不得多发请求', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)

        ws.indexVersion++ // 修改 1：防抖重拉在途
        await vi.advanceTimersByTimeAsync(200)
        expect(pending).toHaveLength(2)

        ui.timelineOpen = false
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被 watcher 看见
        ui.timelineOpen = true // 关了马上重开（没有新修改）：补拉排上了
        pending[1](book('修改1')) // 它读的就是当前版本：落地即不再过期
        await vi.advanceTimersByTimeAsync(0)
        expect(t.overview?.bookTitle).toBe('修改1')
        expect(t.stale).toBe(false)

        await vi.advanceTimersByTimeAsync(300) // 补拉到点：不再过期，什么都不做
        expect(requests()).toBe(2)
    })

    it('防抖到点时视图已关：不在后台拉取，重开时立即拉', async() => {
        vi.useFakeTimers()
        const { ws, t, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)
        const afterFirst = requests()

        ws.indexVersion++ // 修改：排上防抖
        ui.timelineOpen = false // 到点之前关掉
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(afterFirst) // 到点时视图关着：放弃，不在后台拉
        expect(t.stale).toBe(true)

        ui.timelineOpen = true // 重开：过期 → 立即拉
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(afterFirst + 1)
        pending[1](book('改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.stale).toBe(false)
    })

    it('防抖窗口内索引连变：只补拉一次', async() => {
        vi.useFakeTimers()
        const { ws, ui } = await boot()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        pending[0](book('初版'))
        await vi.advanceTimersByTimeAsync(0)
        const before = requests()

        ws.indexVersion++
        ws.indexVersion++
        await vi.advanceTimersByTimeAsync(149)
        expect(requests()).toBe(before) // 窗口内不发
        await vi.advanceTimersByTimeAsync(1)
        expect(requests()).toBe(before + 1) // 恰好一次
    })
})

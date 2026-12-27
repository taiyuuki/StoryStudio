// 伏笔追踪看板加载编排 — 竞态、参照与跳转回归
//
// 真实 Pinia（workspace + threadBoard + ui），在 Tauri 边界 mock invoke，
// 用可手动放行的 promise 控制回执时序（写法同 stores/timeline.stale.spec.ts）。
// 每个用例结束都销毁 Pinia：store 的 watcher 不随用例结束停止，留着会让
// 「打开看板」触发前面用例遗留的实例一起去加载。
import { nextTick } from 'vue'
import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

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
    ElMessageBox: {},
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { useThreadBoardStore } from './threadBoard'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import { SAMPLE_AT_SCENE_12 } from '@/components/workbench/threadboard/threadBoard.fixture'
import type { SceneDetailDto, ThreadBoardOverviewDto, WorkspaceDto } from '@/api/backend'

let pinia: ReturnType<typeof createPinia>

/** 在途的 thread_board_overview 请求，按发起顺序排列；测试里手动放行 / 拒绝 */
let pending: { resolve: (value: unknown) => void, reject: (err: unknown) => void }[] = []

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
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── 数据构造 ────────────────────────────────────────────

/** 极小的看板回执：warnings[0] 当标记，区分不同代的数据 */
function ov(tag: string): ThreadBoardOverviewDto {
    return {
        reference:  { source: 'none', sceneId: null, chapterId: null, chapterNo: null, totalChapters: 1 },
        chapters:   [{ id: 'ch_01', title: '一章', volumeOrder: 1 }],
        threads:    [],
        thresholds: { main: 10, minor: 20 },
        warnings:   [tag],
    }
}

function sceneDetail(id: string, chapterId: string): SceneDetailDto {
    return {
        id,
        chapterId,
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

/** 带线索的最小 WorkspaceDto（线索内容盯 ws.threads 的序列化串，形状无关紧要） */
function projectData(threads: { id: string, title: string }[]): WorkspaceDto {
    return {
        root:           '/book',
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      '书',
        chapters:       [{ id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
        entities:       [],
        relations:      [],
        threads:        threads,
        unresolvedRefs: [],
        totalWords:     1,
    } as unknown as WorkspaceDto
}

/** 默认参照场景：第 12 章第 1 场（与主管验收样例的参照一致） */
const DEFAULT_SCENE = { id: 'sc_12_1', chapterId: 'ch_12' }

/** 新会话：项目已打开（默认当前场景在第 12 章）、看板关着（开关 watcher 不加载），
 *  之后由用例决定何时打开看板 */
async function boot(scene: { id: string, chapterId: string } | null = DEFAULT_SCENE) {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd !== 'thread_board_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

        return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
    })
    const ws = useWorkspaceStore()
    ws.root = '/book'
    if (scene) ws.scene = sceneDetail(scene.id, scene.chapterId)
    await nextTick()

    return { ws, b: useThreadBoardStore(), ui: useUiStore() }
}

/** 走真实的 openRoot（GitPanel 恢复存档、首页再次打开同一本书都是这条路径）：
 *  workspace 要读项目树与当前场景，这里把其余命令补齐；磁盘标题由用例控制 */
async function bootViaApi(disk: { title: string }) {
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
        if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_01'))
        if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
        if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
        if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
        if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: '/book', attempt: 0, reason: null })
        if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
        if (cmd === 'deleted_fragments') return Promise.resolve([])
        if (cmd === 'stats_summary') {
            return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
        }
        if (cmd === 'thread_board_overview') {
            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        }
        throw new Error(`unexpected command: ${cmd}`)
    })
    await useWorkspaceStore().openRoot('/book')

    return { ws: useWorkspaceStore(), b: useThreadBoardStore(), ui: useUiStore() }
}

const boardCalls = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'thread_board_overview')
const requests = () => boardCalls().length
const argsOf = (i: number) =>
    boardCalls()[i]![1] as { root: string, referenceScene: string | null, referenceChapter: string | null }

const settle = (i: number, value: unknown) => pending[i]!.resolve(value)
const fail = (i: number, err: unknown) => pending[i]!.reject(err)

// ── 首次加载与会话纪元 ──────────────────────────────────

describe('首次加载与会话纪元', () => {
    it('首次加载成功：参照取当前场景（章 ID 回退），回执落地后 stale / error 复位', async() => {
        const { b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)
        expect(b.loading).toBe(true)
        expect(argsOf(0)).toEqual({ root: '/book', referenceScene: 'sc_12_1', referenceChapter: 'ch_12' })

        settle(0, SAMPLE_AT_SCENE_12) // 主管验收样例整份流经 store，不做任何改写
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.reference.source).toBe('scene')
        expect(b.overview?.reference.chapterNo).toBe(12)
        expect(b.overview?.threads.length).toBe(12)
        expect(b.loading).toBe(false)
        expect(b.stale).toBe(false)
        expect(b.error).toBe('')
    })

    it('首次失败：overview 为 null、error 有值；重试成功后恢复', async() => {
        const { b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        fail(0, new Error('索引读不出来'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview).toBeNull()
        expect(b.error).toBe('Error: 索引读不出来')
        expect(b.stale).toBe(true) // 首次失败也是「最近一次重拉失败」：界面要提示

        b.retry() // 用户点重试
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v2')
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
    })

    it('首次失败后重开看板：没有数据 → 立即重拉，成功后提示消失', async() => {
        const { b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        fail(0, new Error('索引读不出来'))
        await vi.advanceTimersByTimeAsync(0)

        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ui.boardOpen = true // 重开：!overview 必须重拉（含上次失败）
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
    })

    it('同路径重开：上一会话在途的回执不落进新会话', async() => {
        const { ws, b } = await boot()
        const p = b.load() // 视图关着时也可能发起加载（重试 / 兜底）
        ws.root = '' // 关闭项目
        await nextTick()
        ws.root = '/book' // 同路径重开：看板没开，不发起新请求
        await nextTick()
        settle(0, ov('上一会话')) // 这时才到：root 字符串相同，按路径拦不住
        await p

        expect(b.overview).toBeNull()
        expect(b.loading).toBe(false)
        expect(b.stale).toBe(false)
        expect(requests()).toBe(1)
    })

    it('关闭项目（root 清空）：数据清空、不再发请求，迟到回执不落地', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        const p = b.load() // 一次重拉在途（重试 / 兜底）
        ws.root = ''
        await nextTick()
        expect(b.overview).toBeNull()

        settle(1, ov('迟到')) // 这时才到：发起时 root 还是 /book，只有纪元拦得住
        await p
        expect(b.overview).toBeNull()
        expect(b.loading).toBe(false)
        expect(requests()).toBe(2)
    })

    it('换书（会话变化）：清空数据与手选章，开着就立即重拉；旧会话迟到的回执被丢弃', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('旧书'))
        await vi.advanceTimersByTimeAsync(0)
        b.pickChapter('ch_02')
        await vi.advanceTimersByTimeAsync(200) // 手选触发的防抖重拉在途
        expect(requests()).toBe(2)
        expect(argsOf(1).referenceChapter).toBe('ch_02')

        ws.root = '/book2' // 换书：会话纪元 +1
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview).toBeNull()
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
        expect(b.pickedChapter).toBeNull() // 手选章清掉
        expect(pending).toHaveLength(3) // 新会话自己的加载已发出（看板开着）

        settle(1, ov('旧会话的迟到回执')) // 上一会话在途回执：作废
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview).toBeNull()
        expect(b.loading).toBe(true)

        settle(2, ov('新书'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('新书')
        expect(b.stale).toBe(false)
        expect(b.loading).toBe(false)
    })

    it('同路径 openRoot（恢复存档）：上一会话在途的回执不落地，看板开着重新拉、参照跟随新会话的场景', async() => {
        vi.useFakeTimers()
        const disk = { title: '恢复前' }
        const { ws, b, ui } = await bootViaApi(disk)
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(argsOf(0)).toEqual({ root: '/book', referenceScene: 'sc_01', referenceChapter: 'ch_01' })
        settle(0, ov('恢复前'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('恢复前')

        const inflight = b.load() // 旧会话的一次重拉在途
        disk.title = '恢复后' // 磁盘在这期间变了（git restore）
        await ws.openRoot('/book') // GitPanel.restore 的写法：同一路径重新打开
        expect(b.overview).toBeNull() // 当作新会话：旧数据清空

        settle(1, ov('恢复前·上一会话的回执')) // 这时才到：root 相同，只有纪元拦得住
        await inflight
        expect(b.overview).toBeNull() // 不落进新会话

        settle(2, ov('恢复后·第一拍')) // 新会话自己的加载（发起时场景还没选好）
        await vi.advanceTimersByTimeAsync(0)
        await vi.advanceTimersByTimeAsync(200) // 场景选定后参照变化：防抖补拉一次
        expect(requests()).toBe(4)
        expect(argsOf(3)).toEqual({ root: '/book', referenceScene: 'sc_01', referenceChapter: 'ch_01' })
        settle(3, ov('恢复后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('恢复后')
        expect(b.stale).toBe(false)
        expect(b.error).toBe('')
        expect(b.loading).toBe(false)
    })
})

// ── 刷新触发 ────────────────────────────────────────────

describe('刷新触发', () => {
    it('indexVersion 变化（开着）：同一拍标过期，防抖重拉一次，落地清过期', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)

        ws.indexVersion++ // 章节重排 / 结构 / 片段改动（含前端自身落盘）
        expect(b.stale).toBe(true) // 同一拍生效，不等回执也不等防抖
        expect(b.overview?.warnings[0]).toBe('v1') // 旧内容保留不闪空

        await vi.advanceTimersByTimeAsync(149)
        expect(requests()).toBe(1) // 防抖窗口内不发
        await vi.advanceTimersByTimeAsync(1)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v2')
        expect(b.stale).toBe(false)
    })

    it('indexVersion 变化（关着）：只标过期不重拉；重开立即拉', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ws.indexVersion++
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 关着不在后台拉
        expect(b.stale).toBe(true)
        expect(b.overview?.warnings[0]).toBe('v1')

        ui.boardOpen = true // 重开：过期 → 立即拉
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)
    })

    it('防抖排出后、到点之前关掉看板：到点不在后台拉，重开因过期立即拉', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        const before = requests()

        ws.indexVersion++ // 数据变化：开着 → 排出一次防抖重拉
        expect(b.stale).toBe(true)
        ui.boardOpen = false // 150ms 到点之前关掉
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before) // 到点时看板关着：放弃，不在后台拉
        expect(b.stale).toBe(true) // 过期标记保留，等重开

        ui.boardOpen = true // 重开：过期 → 立即拉，不等防抖
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(before + 1)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)
        expect(b.loading).toBe(false)
    })

    it('ws.threads 内容变化 → 重拉：就地改写（应用内推进）与整树替换（外部改文件）都算', async() => {
        const { ws, b, ui } = await boot()
        ws.ws = projectData([{ id: 't_001', title: '旧名' }])
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)

        // 应用内推进 / 认知修改：就地改写同一线索对象
        const list = ws.ws!.threads as unknown as { title: string }[]
        list[0]!.title = '新名'
        expect(b.stale).toBe(true)
        await vi.advanceTimersByTimeAsync(200)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)

        // 外部改 threads.toml → 文件监听 → refresh() 整树替换（引用全新、内容确实变了）
        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ws.ws = projectData([{ id: 't_001', title: '新名' }, { id: 't_002', title: '另一条' }])
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(2) // 关着只标过期
        expect(b.stale).toBe(true)

        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(3)
        settle(2, ov('v3'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)
    })

    it('refresh() 整树替换但线索内容不变：不触发无谓重拉', async() => {
        const { ws, b, ui } = await boot()
        ws.ws = projectData([{ id: 't_001', title: '玉佩' }])
        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd === 'thread_board_overview') return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
            if (cmd === 'refresh_workspace') return Promise.resolve(projectData([{ id: 't_001', title: '玉佩' }]))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        const before = requests()

        await ws.refresh() // 文件监听触发的整树替换：内容没变
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before) // 内容不变仅引用替换：不重拉
        expect(b.stale).toBe(false)
        expect(b.overview?.warnings[0]).toBe('v1')
    })
})

// ── 失败与在途 ──────────────────────────────────────────

describe('失败与在途', () => {

    /** 已成功加载一次，随后让下一次重拉失败：站在「有旧内容的失败」上 */
    async function bootLoadedThenFailing() {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('初版'))
        await vi.advanceTimersByTimeAsync(0)
        bridge.invoke.mockImplementation((cmd: string) =>
            cmd === 'thread_board_overview'
                ? Promise.reject(new Error('线索读不出来'))
                : Promise.reject(new Error(`unexpected: ${cmd}`)))
        ws.indexVersion++ // 立即标过期并防抖重拉 → 撞上失败
        await vi.advanceTimersByTimeAsync(200)

        expect(b.overview?.warnings[0]).toBe('初版') // 旧数据保留
        expect(b.error).toBe('Error: 线索读不出来')
        expect(b.stale).toBe(true) // 失败也算过期：界面出横幅，重开要重试

        return { ws, b, ui }
    }

    it('刷新失败：旧数据保留 + stale + error；等待期不自动重试；重试成功后清除', async() => {
        const { b } = await bootLoadedThenFailing()
        const after = requests()
        await vi.advanceTimersByTimeAsync(1500)
        expect(requests()).toBe(after) // 重试只在用户点重试 / 数据再变 / 重开看板时发生
        expect(b.stale).toBe(true)
        expect(b.error).not.toBe('')

        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd !== 'thread_board_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        })
        pending = [] // 只放行重试发出的请求
        const beforeRetry = requests()
        b.retry()
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(beforeRetry + 1)
        settle(0, ov('改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('改后')
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
    })

    it('在途时点刷新 / 重试：不发第二个请求，回执照常落地', async() => {
        const { b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        b.refresh()
        b.retry()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 在途不重复发

        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v1')
        expect(b.loading).toBe(false)
        expect(b.stale).toBe(false)
    })

    it('重开撞在途（期间没有数据变化）：落地后不再多发请求', async() => {
        const { b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        ui.boardOpen = false // 在途时关掉
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被看见（同一拍内开关会被合并）
        ui.boardOpen = true // 马上重开：撞上在途 → 排一次防抖补拉
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v1')
        expect(b.stale).toBe(false)

        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 回执读的就是当前一代：补拉到点后发现不再过期，不发
        expect(b.loading).toBe(false)
    })

    it('重开撞在途（期间数据又变）：落地后补拉一次，拿到修改后的数据', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被看见
        ws.indexVersion++ // 关着时外部改了章节
        ui.boardOpen = true // 落地前重开：在途不重复发，但必须排下后续补拉
        settle(0, ov('修改前')) // 回执早于修改
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('修改前')
        expect(b.stale).toBe(true) // 不能清掉过期

        await vi.advanceTimersByTimeAsync(200)
        expect(requests()).toBe(2) // 恰好补拉一次
        settle(1, ov('修改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('修改后')
        expect(b.stale).toBe(false)
        expect(b.loading).toBe(false)
    })

    it('开着时请求期间数据再变：在途不重复发，落地后仍过期并补拉', async() => {
        const { ws, b, ui } = await boot()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('初版'))
        await vi.advanceTimersByTimeAsync(0)

        ws.indexVersion++ // 第一次修改：防抖重拉
        await vi.advanceTimersByTimeAsync(200)
        expect(pending).toHaveLength(2)

        ws.indexVersion++ // 第二次修改落在重拉在途时
        const before = requests()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before) // 在途不重复发

        settle(1, ov('第一次修改的回执')) // 它发起在第二次修改之前
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('第一次修改的回执')
        expect(b.stale).toBe(true) // 不能清过期

        await vi.advanceTimersByTimeAsync(200) // 落地后补拉一次
        expect(requests()).toBe(before + 1)
        settle(2, ov('第二次修改之后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('第二次修改之后')
        expect(b.stale).toBe(false)
        expect(b.loading).toBe(false)
    })
})

// ── 参照位置 ────────────────────────────────────────────

describe('参照位置', () => {
    it('手动选章：以章为参照重拉；手选期间场景变化不改变参照；关闭后恢复跟随当前场景', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(argsOf(0)).toEqual({ root: '/book', referenceScene: 'sc_12_1', referenceChapter: 'ch_12' })
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        b.pickChapter('ch_30')
        expect(b.pickedChapter).toBe('ch_30')
        await vi.advanceTimersByTimeAsync(200)
        expect(requests()).toBe(2)
        expect(argsOf(1)).toEqual({ root: '/book', referenceScene: null, referenceChapter: 'ch_30' })
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)

        // 手选期间从左侧目录树切了场景：参照以章为准，不重拉
        ws.scene = sceneDetail('sc_20_1', 'ch_20')
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(2)

        // 关闭看板：清手选；重开后重新跟随当前场景（关闭时参照已变 → 标过期 → 重开立即拉）
        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0)
        expect(b.pickedChapter).toBeNull()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(3)
        expect(argsOf(2)).toEqual({ root: '/book', referenceScene: 'sc_20_1', referenceChapter: 'ch_20' })
        settle(2, ov('v3'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)
    })

    it('无手选时当前场景变化：按新参照重拉', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)

        ws.scene = sceneDetail('sc_13_1', 'ch_13') // 从左侧目录树切了场景
        expect(b.stale).toBe(true)
        await vi.advanceTimersByTimeAsync(200)
        expect(requests()).toBe(2)
        expect(argsOf(1)).toEqual({ root: '/book', referenceScene: 'sc_13_1', referenceChapter: 'ch_13' })
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)
        expect(b.loading).toBe(false)
    })
})

// ── 跳回正文 ────────────────────────────────────────────

describe('跳回正文', () => {
    it('enter 成功（场景真的切过去）→ 关看板', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_09'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        await b.enter('sc_09_2')
        expect(ws.scene?.id).toBe('sc_09_2')
        expect(ui.boardOpen).toBe(false)
    })

    it('enter 失败（场景被删 / 读取失败）：场景没切过去，看板保持打开', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd === 'get_scene') return Promise.reject(new Error('场景不存在'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        await b.enter('sc_ghost')
        expect(ws.scene?.id).toBe('sc_12_1')
        expect(ui.boardOpen).toBe(true)
    })

    // ── 跳转的关板契约（可靠性）────────────────────────────
    // 只有「本次导航成功、仍是发起时的会话、且还是同一次看板打开」才关板。
    // 走真实 openRoot 打开任意路径的书（跨书 / 同路径重开用）；get_scene 支持
    // 一次性闸门与按场景 ID 注入失败，其余命令补齐，看板回执走 pending 手动放行。
    function mockBookApi() {
        pending = []
        const gates: { root: string, sceneId: string, taken: boolean, promise: Promise<unknown>, resolve: (value: unknown) => void }[] = []
        const failScene = new Set<string>()
        const gateScene = (root: string, sceneId: string) => {
            let resolve!: (value: unknown) => void
            const promise = new Promise<unknown>(r => { resolve = r })
            gates.push({ root, sceneId, taken: false, promise, resolve })

            return { promise, resolve }
        }
        bridge.invoke.mockImplementation((cmd: string, args: { root?: string; sceneId?: string } = {}) => {
            if (cmd === 'open_project' || cmd === 'refresh_workspace') {
                return Promise.resolve({
                    root:           args.root ?? '',
                    name:           '书',
                    author:         null,
                    language:       null,
                    bookId:         'b_root',
                    bookTitle:      '书',
                    chapters:       [{ id: 'ch_01', title: '一', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }, { id: 'sc_02', chapterId: 'ch_01', title: '乙', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
                    entities:       [],
                    relations:      [],
                    threads:        [],
                    unresolvedRefs: [],
                    totalWords:     1,
                })
            }
            if (cmd === 'get_scene') {
                const gate = gates.find(g => !g.taken && g.root === args.root && g.sceneId === args.sceneId)
                if (gate) {
                    gate.taken = true

                    return gate.promise
                }
                if (failScene.has(args.sceneId!)) return Promise.reject(new Error('场景不存在'))

                return Promise.resolve(sceneDetail(args.sceneId!, 'ch_01'))
            }
            if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
            if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
            if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
            if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
            if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
            if (cmd === 'deleted_fragments') return Promise.resolve([])
            if (cmd === 'stats_summary') {
                return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
            }
            if (cmd === 'thread_board_overview') {
                return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
            }
            throw new Error(`unexpected command: ${cmd}`)
        })

        return { gateScene, failScene }
    }

    async function openBook(root: string) {
        const ws = useWorkspaceStore()
        await ws.openRoot(root)

        return { ws, b: useThreadBoardStore(), ui: useUiStore() }
    }

    it('enter 同场景重读失败：看板保持打开（场景 ID 本就等于目标，靠它推断不出失败）', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene' && args.sceneId === 'sc_12_1') return Promise.reject(new Error('场景读不出来'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        await b.enter('sc_12_1')
        expect(ws.scene?.id).toBe('sc_12_1')
        expect(ui.boardOpen).toBe(true)
    })

    it('快速连续点选两个触点：第一次被作废、第二次成功只关一次；第一次迟到回执不再动作', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        let release!: () => void
        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene' && args.sceneId === 'sc_09_2') {
                return new Promise(resolve => { release = () => resolve(sceneDetail('sc_09_2', 'ch_09')) })
            }
            if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_09'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        const first = b.enter('sc_09_2') // 第一次挂在读取上
        await vi.advanceTimersByTimeAsync(0)
        await b.enter('sc_03_1') // 第二次正常落地并关板
        expect(ws.scene?.id).toBe('sc_03_1')
        expect(ui.boardOpen).toBe(false)

        release() // 第一次的回执这时才到
        await first
        await vi.advanceTimersByTimeAsync(50)
        expect(ws.scene?.id).toBe('sc_03_1') // 没有把场景带走
        expect(ui.boardOpen).toBe(false) // 也没有再动开关
    })

    it('A1b 关板重开：迟到的跳转成功不关重新打开的看板', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        let release!: () => void
        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene' && args.sceneId === 'sc_09_2') {
                return new Promise(resolve => { release = () => resolve(sceneDetail('sc_09_2', 'ch_09')) })
            }
            if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_09'))
            if (cmd === 'thread_board_overview') return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        const pendingEnter = b.enter('sc_09_2') // 跳转挂在读取上
        await vi.advanceTimersByTimeAsync(0)
        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被看见
        ui.boardOpen = true // 用户重新打开看板
        await vi.advanceTimersByTimeAsync(0)
        expect(ui.boardOpen).toBe(true)

        release() // 迟到的跳转成功
        await pendingEnter
        await vi.advanceTimersByTimeAsync(50)
        expect(ui.boardOpen).toBe(true) // 不得关掉重新打开的看板
        expect(ws.scene?.id).toBe('sc_09_2') // 场景切换本身照常落地
    })

    it('会话纪元变了（root 被直接改、不经 openRoot）：迟到的跳转成功不关看板', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        let release!: () => void
        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene' && args.sceneId === 'sc_09_2') {
                return new Promise(resolve => { release = () => resolve(sceneDetail('sc_09_2', 'ch_09')) })
            }
            if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_09'))
            if (cmd === 'thread_board_overview') return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        const pendingEnter = b.enter('sc_09_2') // 跳转挂在读取上
        await vi.advanceTimersByTimeAsync(0)
        ws.root = '/book2' // 直接换书（测试 / 将来的新入口）：会话纪元 +1，navigation 不变
        await vi.advanceTimersByTimeAsync(0)
        expect(ui.boardOpen).toBe(true)

        release() // 旧会话发起的跳转这时才成功落地
        await pendingEnter
        await vi.advanceTimersByTimeAsync(50)
        expect(ui.boardOpen).toBe(true) // 会话已变：不得关掉新会话的看板
    })

    it('同一拍内打开看板并立即 enter：跳转成功照常关板（打开周期计数是同步的）', async() => {
        const { ws, b, ui } = await boot({ id: 'sc_12_1', chapterId: 'ch_12' })
        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_09'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })

        // 开板与 enter 同一拍：enter 取周期时 pre watcher 还没跑过，计数必须是同步的
        ui.boardOpen = true
        const pendingEnter = b.enter('sc_09_2')
        await pendingEnter
        expect(ws.scene?.id).toBe('sc_09_2')
        expect(ui.boardOpen).toBe(false) // 合法跳转不得因计数迟到而漏关
    })

    it('同路径关闭重开（closeProject → openRoot）：旧请求作废，新打开的看板不被关', async() => {
        pinia = createPinia()
        setActivePinia(pinia)
        const { gateScene } = mockBookApi()
        const { ws, b, ui } = await openBook('/book')
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        // 挂起「重读当前场景」——重开后新会话回到的正是这个场景（lastScene 记忆）
        const gate = gateScene('/book', 'sc_01')
        const pendingEnter = b.enter('sc_01')
        await vi.advanceTimersByTimeAsync(0)
        ws.closeProject()
        expect(await ws.openRoot('/book')).toBe(true) // 同一路径重新打开（恢复存档等）
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(ui.boardOpen).toBe(true)

        gate.resolve(sceneDetail('sc_01', 'ch_01')) // 旧请求这时才放行
        await pendingEnter
        await vi.advanceTimersByTimeAsync(50)
        expect(ui.boardOpen).toBe(true) // 新会话的看板不被迟到回执关掉
        expect(ws.scene?.id).toBe('sc_01')
    })

    it('A1 跨书同 ID：旧请求放行后不关新书的看板', async() => {
        pinia = createPinia()
        setActivePinia(pinia)
        const { gateScene } = mockBookApi()
        const a = await openBook('/book-a')
        a.ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)

        const gate = gateScene('/book-a', 'sc_02')
        const pendingEnter = a.b.enter('sc_02') // 书 A 的跳转挂在读取上
        await vi.advanceTimersByTimeAsync(0)
        a.ws.closeProject()
        const b = await openBook('/book-b') // 同一 pinia：store 实例复用，正是缺陷发生的形态
        await b.ws.selectScene('sc_02') // 书 B 里打开同 ID 的场景
        b.ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(50)
        expect(b.ui.boardOpen).toBe(true)

        gate.resolve(sceneDetail('sc_02', 'ch_01')) // 书 A 的旧请求这时才放行
        await pendingEnter
        await vi.advanceTimersByTimeAsync(50)
        expect(b.ui.boardOpen).toBe(true) // 新书的看板不被迟到回执关掉
    })
})

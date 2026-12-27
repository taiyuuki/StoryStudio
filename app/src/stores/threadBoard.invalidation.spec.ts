// 伏笔追踪看板 — 外部文件失效链路回归（threads.toml 改坏 / 观察者改名 / 无关文件）
//
// 真实 Pinia（workspace + threadBoard + ui），走真实的 openRoot，文件事件经
// bridge.listen 注册的 project-fs-changed 回调进入 routeFsBatch 分流；
// thread_board_overview 在 Tauri 边界挂起，测试手动放行以控制回执时序
// （写法同 stores/threadBoard.spec.ts）。
//
// 钉住的行为：
// - 外部改坏 threads.toml：refresh() 失败保留旧 ws，看板仍要知道「线索文件变过了」
//   （标过期、开着就重拉，撞上解析失败则旧数据 + 横幅 + 重试；修好即恢复）；
// - 观察者（人物 / 组织）改名 / 删档：看板回执里的显示名由后端按实体档案解析，
//   档案变化必须触发重拉；
// - 与线索无关的文件变化（成功的 refresh、内容不变）不重拉看板；
// - 实体改动（外部文件事件与应用内的创建 / 保存 / 删除）会同时给 indexVersion
//   与实体指纹两个信号，两个信号必须被防抖合并成一次重拉（时间线同理）。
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
    ElMessageBox: { prompt: vi.fn(), confirm: vi.fn() },
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { ElMessageBox } from 'element-plus'
import { useThreadBoardStore } from './threadBoard'
import { useTimelineStore } from './timeline'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'

let pinia: ReturnType<typeof createPinia>

/** 在途的 thread_board_overview 请求，按发起顺序排列；测试里手动放行 / 拒绝 */
let pending: { resolve: (value: unknown) => void, reject: (err: unknown) => void }[] = []

// ── 磁盘内容（open_project / refresh_workspace 按它回数据） ──────────
const disk = {
    entities: [{ id: 'lin', kind: 'character', displayName: '林秀' }],

    /** threads.toml 解析出的线索（refresh 成功时整树替换 ws.threads 的内容） */
    threadTitle:  '旧信的来客',
    refreshFails: false,
}

function sceneDetail(id: string, chapterId = 'ch_01') {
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

/** 观察者显示名按当前实体档案解析（后端 thread_board_overview 的行为），档案没有则回退 ID */
function observerLabel(id: string): string {
    return disk.entities.find(e => e.id === id)?.displayName ?? id
}

/** 极小的看板回执：warnings[0] 当标记区分代次；锚点带观察者显示名 */
function boardOverview(tag: string, observerId = 'lin') {
    return {
        reference: { source: 'none', sceneId: null, chapterId: null, chapterNo: null, totalChapters: 1 },
        chapters:  [{ id: 'ch_01', title: '一章', volumeOrder: 1 }],
        threads:   [{
            id:          't_letter',
            title:       disk.threadTitle,
            description: null,
            priority:    'main',
            isMain:      true,
            status:      'planted',
            scope:       null,
            dueVolume:   null,
            anchors:     [{
                kind:          'knowledge',
                scene:         'sc_02',
                observerKind:  'character',
                observerId,
                observerLabel: observerLabel(observerId),
                state:         'known',
                located:       true,
                chapterId:     'ch_01',
                chapterNo:     1,
                sceneNo:       2,
                sceneTitle:    null,
                future:        false,
            }],
            latest:          null,
            dormantChapters: null,
            threshold:       10,
            dormant:         false,
            duplicateTitle:  false,
        }],
        thresholds: { main: 10, minor: 20 },
        warnings:   [tag],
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
    if (cmd === 'thread_board_overview') return Promise.resolve(boardOverview(`req-${requestsDone()}`))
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

/** 事件回调（onFsChanged 注册的 project-fs-changed 处理器） */
function fsCallback(files: string[]) {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files } })
}

/** 300ms 批处理 + 150ms 看板防抖重拉都在内 */
async function notify(files: string[]) {
    fsCallback(files)
    await vi.advanceTimersByTimeAsync(500)
}

async function boot() {
    pinia = createPinia()
    setActivePinia(pinia)
    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    const ws = useWorkspaceStore()
    await ws.openRoot('/book')

    return { ws, b: useThreadBoardStore(), ui: useUiStore() }
}

const requestsDone = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'thread_board_overview').length
const timelineCalls = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'timeline_overview').length
const settle = (i: number, value: unknown) => pending[i]!.resolve(value)
const fail = (i: number, err: unknown) => pending[i]!.reject(err)

const labelOf = (b: ReturnType<typeof useThreadBoardStore>) => b.overview?.threads[0]?.anchors[0]?.observerLabel ?? null
const titleOf = (b: ReturnType<typeof useThreadBoardStore>) => b.overview?.threads[0]?.title ?? null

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
    pending = []
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// thread_board_overview 挂起模式：boot 后把 invoke 换成挂起版，测试手动放行回执
function holdBoardResponses() {
    bridge.invoke.mockImplementation((cmd: string, args: { root?: string, sceneId?: string } = {}) => {
        if (cmd === 'thread_board_overview') {
            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        }

        return baseInvoke(cmd, args)
    })
}

/** 已成功加载一次（回执 warnings[0] = 'v1'，观察者 observerId 按档案显示） */
async function bootLoaded(observerId = 'lin') {
    const { ws, b, ui } = await boot()
    holdBoardResponses()
    ui.boardOpen = true
    await vi.advanceTimersByTimeAsync(0)
    expect(pending).toHaveLength(1)
    settle(0, boardOverview('v1', observerId))
    await vi.advanceTimersByTimeAsync(0)
    expect(b.stale).toBe(false)
    expect(b.error).toBe('')
    expect(labelOf(b)).toBe(observerLabel(observerId))

    return { ws, b, ui }
}

// ── 线索文件失效（threads.toml 改坏 / 修好） ────────────────────────

describe('线索文件失效', () => {
    it('看板开着：threads.toml 改坏（refresh 失败）→ 标过期并重拉；重拉解析失败 → 旧数据保留 + 横幅；重试仍失败；修好（内容不同）→ 恢复', async() => {
        const { b } = await bootLoaded()

        // 外部把 threads.toml 改成无法解析的内容：refresh 报错并保留旧 ws.threads
        disk.refreshFails = true
        await notify(['threads.toml'])
        expect(b.stale).toBe(true) // 线索文件变过了：即使 refresh 失败也要知道
        expect(requestsDone()).toBe(2) // 开着就防抖重拉

        fail(1, new Error('解析 threads.toml 失败'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v1') // 旧数据保留
        expect(b.error).toBe('Error: 解析 threads.toml 失败') // 横幅有因
        expect(b.stale).toBe(true)

        b.retry() // 用户点重试（文件仍坏）
        await vi.advanceTimersByTimeAsync(0)
        expect(requestsDone()).toBe(3)
        fail(2, new Error('解析 threads.toml 失败'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v1')
        expect(b.error).not.toBe('')
        expect(b.stale).toBe(true)

        // 文件修好且内容不同：refresh 成功整树替换 + 线索文件再计代 → 重拉恢复
        disk.refreshFails = false
        disk.threadTitle = '旧信的来客·改'
        await notify(['threads.toml'])
        expect(requestsDone()).toBe(4)
        settle(3, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v2')
        expect(titleOf(b)).toBe('旧信的来客·改')
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
    })

    it('文件修好后内容与原来完全相同：ws.threads 前后一致，只有线索文件代数能触发重拉恢复', async() => {
        const { b } = await bootLoaded()

        disk.refreshFails = true
        await notify(['threads.toml'])
        expect(b.stale).toBe(true)
        expect(requestsDone()).toBe(2)
        fail(1, new Error('解析 threads.toml 失败'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.error).not.toBe('')

        // 修好：内容与改坏前完全相同（refresh 整树替换但 threadsKey 不变）
        disk.refreshFails = false
        await notify(['threads.toml'])
        expect(requestsDone()).toBe(3) // 只靠线索文件代数触发的重拉
        settle(2, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v2')
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
    })

    it('看板关着：threads.toml 变化只标过期不重拉；重开重拉，仍坏出横幅；修好重开恢复正常', async() => {
        const { b, ui } = await bootLoaded()

        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0)
        disk.refreshFails = true
        await notify(['threads.toml'])
        expect(requestsDone()).toBe(1) // 关着不在后台拉
        expect(b.stale).toBe(true)
        expect(b.overview?.warnings[0]).toBe('v1')

        ui.boardOpen = true // 重开：过期 → 立即拉
        await vi.advanceTimersByTimeAsync(0)
        expect(requestsDone()).toBe(2)
        fail(1, new Error('解析 threads.toml 失败'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v1') // 旧数据保留
        expect(b.error).not.toBe('') // 仍坏：横幅
        expect(b.stale).toBe(true)

        // 修好：关着只标过期，重开恢复
        disk.refreshFails = false
        ui.boardOpen = false
        await vi.advanceTimersByTimeAsync(0)
        await notify(['threads.toml'])
        expect(requestsDone()).toBe(2)
        expect(b.stale).toBe(true)

        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(requestsDone()).toBe(3)
        settle(2, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.error).toBe('')
        expect(b.stale).toBe(false)
    })
})

// ── 观察者显示名（实体档案变化） ────────────────────────────────────

describe('观察者显示名', () => {
    it('人物改名：档案文件事件 → 重拉显示新名字', async() => {
        const { ws, b } = await bootLoaded()

        disk.entities = [{ id: 'lin', kind: 'character', displayName: '林秀儿' }]
        await notify(['entities/characters/lin.toml'])
        expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿') // ws 链路照常更新
        expect(requestsDone()).toBe(2) // 看板确实重拉

        settle(1, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('林秀儿')
        expect(b.stale).toBe(false)
    })

    it('组织改名：档案文件事件 → 重拉显示新名字', async() => {
        disk.entities = [
            { id: 'lin', kind: 'character', displayName: '林秀' },
            { id: 'q', kind: 'organization', displayName: '青竹会' },
        ]
        const { b } = await bootLoaded('q')
        expect(labelOf(b)).toBe('青竹会')

        disk.entities[1]!.displayName = '青竹盟'
        await notify(['entities/organizations/q.toml'])
        expect(requestsDone()).toBe(2)
        settle(1, boardOverview('v2', 'q'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('青竹盟')
        expect(b.stale).toBe(false)
    })

    it('实体被删：重拉后显示名回退成 ID', async() => {
        const { b } = await bootLoaded()

        disk.entities = []
        await notify(['entities/characters/lin.toml'])
        expect(requestsDone()).toBe(2)
        settle(1, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('lin') // 后端回退：显示 ID
        expect(b.stale).toBe(false)
    })

    it('观察者指向不存在的实体：显示 ID（后端行为，mock 钉住看板如实呈现）', async() => {
        const { b, ui } = await boot()
        holdBoardResponses()
        ui.boardOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, boardOverview('v1', 'ghost'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('ghost')
        expect(b.stale).toBe(false)
    })
})

// ── 实体改动：时间线与看板的信号合并 ────────────────────────────────

describe('实体改动：时间线与看板', () => {
    it('外部实体改名事件：时间线与看板各恰好多重拉一次，看板显示新名字', async() => {
        const { ws, b, ui } = await bootLoaded()
        useTimelineStore()
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(50)
        expect(timelineCalls()).toBe(1)

        disk.entities = [{ id: 'lin', kind: 'character', displayName: '林秀儿' }]
        await notify(['entities/characters/lin.toml'])
        expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿')
        expect(timelineCalls()).toBe(2) // 时间线恰多重拉一次
        expect(requestsDone()).toBe(2) // 看板同拍拿到 indexVersion 与实体指纹两个信号：合并成一次重拉

        settle(1, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('林秀儿')
        expect(b.stale).toBe(false)
    })

    it('应用内 saveEntity 改显示名：看板恰重拉一次，显示新名字', async() => {
        const { ws, b } = await bootLoaded()

        await ws.saveEntity({ ...ws.ws!.entities[0]!, displayName: '林秀儿' })
        await vi.advanceTimersByTimeAsync(200)
        expect(requestsDone()).toBe(2) // 自身落盘计代 + 指纹变化：同一个防抖窗口里合并成一次

        settle(1, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('林秀儿')
        expect(b.stale).toBe(false)
    })

    it('应用内 createEntity / deleteEntity：看板各重拉一次；删档后显示名回退 ID', async() => {
        const { ws, b } = await bootLoaded()

        await ws.createEntity('character', '新角色')
        await vi.advanceTimersByTimeAsync(200)
        expect(requestsDone()).toBe(2)
        settle(1, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.stale).toBe(false)

        disk.entities = [] // 档案已删：后端按 ID 回退
        vi.mocked(ElMessageBox.confirm).mockResolvedValueOnce('confirm')
        await ws.deleteEntity('lin')
        await vi.advanceTimersByTimeAsync(200)
        expect(requestsDone()).toBe(3)
        settle(2, boardOverview('v3'))
        await vi.advanceTimersByTimeAsync(0)
        expect(labelOf(b)).toBe('lin')
        expect(b.stale).toBe(false)
    })
})

// ── 无关变化与既有不变量 ────────────────────────────────────────────

describe('无关变化与既有不变量', () => {
    it('无关文件变化（成功的 refresh，实体与线索内容不变）：看板不重拉', async() => {
        const { b } = await bootLoaded()

        await notify(['config/compiler.toml'])
        expect(requestsDone()).toBe(1) // 实体、线索都没变：不重拉
        expect(b.stale).toBe(false)
        expect(b.overview?.warnings[0]).toBe('v1')
        expect(labelOf(b)).toBe('林秀')
    })

    it('应用内线索推进（就地改写 ws.threads）：仍触发防抖重拉', async() => {
        const { ws, b } = await bootLoaded()

        const list = ws.ws!.threads as unknown as { title: string }[]
        list[0]!.title = '推进后的名字'
        expect(b.stale).toBe(true)
        await vi.advanceTimersByTimeAsync(200)
        expect(requestsDone()).toBe(2)
        settle(1, boardOverview('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview?.warnings[0]).toBe('v2')
        expect(b.stale).toBe(false)
    })

    it('重拉在途时关闭项目：会话纪元守卫照旧，迟到的回执不落地', async() => {
        const { ws, b } = await bootLoaded()

        const list = ws.ws!.threads as unknown as { title: string }[]
        list[0]!.title = '触发重拉'
        await vi.advanceTimersByTimeAsync(200)
        expect(requestsDone()).toBe(2)

        ws.root = '' // 关闭项目：会话纪元 +1，清空数据
        await nextTick()
        expect(b.overview).toBeNull()

        settle(1, boardOverview('迟到的回执'))
        await vi.advanceTimersByTimeAsync(0)
        expect(b.overview).toBeNull() // 上一会话的回执不落地
        expect(b.loading).toBe(false)
        expect(requestsDone()).toBe(2)
    })
})

// 写作进度看板加载编排 — 开关、指纹过期、失败重试与会话纪元回归
//
// 真实 Pinia（workspace + progress + ui），在 Tauri 边界 mock invoke，
// 用可手动放行的 promise 控制回执时序（写法同 stores/threadBoard.spec.ts、
// stores/timeline.stale.spec.ts）。每个用例结束都销毁 Pinia：store 的
// watcher 不随用例结束停止，留着会让「打开面板」触发前面用例遗留的实例
// 一起去加载。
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

import { useProgressStore } from './progress'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import type { ProgressOverviewDto, SceneDetailDto, WorkspaceDto } from '@/api/backend'

let pinia: ReturnType<typeof createPinia>

/** 在途的 progress_overview 请求，按发起顺序排列；测试里手动放行 / 拒绝 */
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

/** 极小的进度快照：bookTitle 当标记，区分不同代的数据 */
function ov(tag: string, totalWords = 100): ProgressOverviewDto {
    return {
        bookTitle:          tag,
        targetWords:        1000,
        chapterTargetWords: null,
        totalWords,
        chapterCount:       1,
        sceneCount:         1,
        plan:               null,
        volumes:            [],
        chapters:           [],
        warnings:           [],
        complete:           true,
    }
}

function sceneDetail(id: string, chapterId: string, fragmentId = 'f'): SceneDetailDto {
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
        fragments:           [{ id: fragmentId, text: '正文十个字呀哈', anchors: [], wordCount: 7 }],
    }
}

/** 带章节树的最小 WorkspaceDto（指纹盯 totalWords / bookTitle，形状无关紧要） */
function projectData(bookTitle = '书', totalWords = 7): WorkspaceDto {
    return {
        root:           '/book',
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle,
        chapters:       [{ id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: totalWords }] }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords,
    } as unknown as WorkspaceDto
}

/** 新会话：项目已打开（当前场景 sc_01）、面板关着（开关 watcher 不加载），
 *  之后由用例决定何时打开面板 */
async function boot() {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd !== 'progress_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

        return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
    })
    const ws = useWorkspaceStore()
    ws.root = '/book'
    ws.ws = projectData()
    ws.scene = sceneDetail('sc_01', 'ch_01')
    await nextTick()

    return { ws, p: useProgressStore(), ui: useUiStore() }
}

/** 走真实的 openRoot（GitPanel 恢复存档、首页再次打开同一本书都是这条路径）：
 *  workspace 要读项目树与当前场景，这里把其余命令补齐 */
async function bootViaApi(root = '/book') {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    bridge.invoke.mockImplementation((cmd: string, args: { root?: string, sceneId?: string } = {}) => {
        if (cmd === 'open_project' || cmd === 'refresh_workspace') {
            return Promise.resolve({
                root:           args.root ?? root,
                name:           '书',
                author:         null,
                language:       null,
                bookId:         'b_root',
                bookTitle:      '书',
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
        if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
        if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
        if (cmd === 'deleted_fragments') return Promise.resolve([])
        if (cmd === 'stats_summary') {
            return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
        }
        if (cmd === 'progress_overview') {
            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        }
        throw new Error(`unexpected command: ${cmd}`)
    })
    const ws = useWorkspaceStore()
    await ws.openRoot(root)

    return { ws, p: useProgressStore(), ui: useUiStore() }
}

const boardCalls = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'progress_overview')
const requests = () => boardCalls().length
const settle = (i: number, value: unknown) => pending[i]!.resolve(value)
const fail = (i: number, err: unknown) => pending[i]!.reject(err)

// ── 首次加载与开关 ────────────────────────────────────────

describe('首次加载与开关', () => {
    it('面板关着：不在后台拉取', async() => {
        await boot()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(0)
    })

    it('打开面板立即拉取：回执落地后 loading / stale / error 复位', async() => {
        const { p, ui } = await boot()
        ui.activePanel = 'progress' // 右栏面板开关（非覆盖层）
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)
        expect(p.loading).toBe(true)

        settle(0, ov('验收样例'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('验收样例')
        expect(p.overview?.totalWords).toBe(100)
        expect(p.loading).toBe(false)
        expect(p.stale).toBe(false)
        expect(p.error).toBe('')
    })

    it('首次失败：overview 为 null、error 有值、stale 标过期；重试成功后恢复', async() => {
        const { p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        fail(0, new Error('进度统计失败'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview).toBeNull()
        expect(p.error).toContain('进度统计失败')
        expect(p.stale).toBe(true) // 首次失败也是「最近一次重拉失败」：界面要提示

        p.retry() // 用户点重试
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('v2')
        expect(p.error).toBe('')
        expect(p.stale).toBe(false)
    })

    it('首次失败后重开面板：没有数据 → 立即重拉，成功后提示消失', async() => {
        const { p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        fail(0, new Error('进度统计失败'))
        await vi.advanceTimersByTimeAsync(0)

        ui.activePanel = null
        await vi.advanceTimersByTimeAsync(0)
        ui.activePanel = 'progress' // 重开：!overview 必须重拉（含上次失败）
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.error).toBe('')
        expect(p.stale).toBe(false)
    })

    it('activePanel 持久化恢复（创建时面板已开着）：immediate 立即拉取', async() => {
        const t = await boot()
        t.ui.activePanel = 'progress'

        // 新 pinia：模拟「重开应用时 activePanel 已是 progress」的恢复形态
        pinia = createPinia()
        setActivePinia(pinia)
        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd !== 'progress_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        })
        const ui2 = useUiStore()
        ui2.activePanel = 'progress'
        const ws2 = useWorkspaceStore()
        ws2.root = '/book'
        ws2.ws = projectData()
        ws2.scene = sceneDetail('sc_01', 'ch_01')
        const p2 = useProgressStore()
        const before = requests() // 上一轮 pinia 的请求不计入
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(before + 1) // store 创建那一拍就拉了，不等任何开关变化
        settle(0, ov('恢复会话'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p2.overview?.bookTitle).toBe('恢复会话')
    })
})

// ── 指纹过期与防抖重拉 ────────────────────────────────────

describe('指纹过期与防抖重拉', () => {
    it('开着时 indexVersion 变化：同一拍标过期，150ms 防抖重拉一次，落地清过期', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.stale).toBe(false)

        ws.indexVersion++ // 片段 / 结构 / 章节 / 大纲 / 实体事件与前端自身落盘
        expect(p.stale).toBe(true) // 同一拍生效，不等回执也不等防抖
        expect(p.overview?.bookTitle).toBe('v1') // 旧内容保留不闪空

        await vi.advanceTimersByTimeAsync(149)
        expect(requests()).toBe(1) // 防抖窗口内不发
        await vi.advanceTimersByTimeAsync(1)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('v2')
        expect(p.stale).toBe(false)
    })

    it('字数回执落地（totalWords 就地更新）与书名变化都推进指纹：开着防抖重拉', async() => {
        const { ws, p, ui } = await boot()
        ws.ws = projectData('书', 7)
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1', 7))
        await vi.advanceTimersByTimeAsync(0)

        // 字数同步（applySceneWords）就地改树的场景：内容变了就要重拉
        ws.ws!.totalWords = 77
        expect(p.stale).toBe(true)
        await vi.advanceTimersByTimeAsync(200)
        expect(requests()).toBe(2)
        settle(1, ov('v2', 77))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.stale).toBe(false)

        // 外部改书名 → 整树替换（内容确实变了）
        ui.activePanel = null
        await vi.advanceTimersByTimeAsync(0)
        ws.ws = projectData('新书名', 77)
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(2) // 关着只标过期
        expect(p.stale).toBe(true)

        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(3) // 重开立即拉
        settle(2, ov('v3', 77))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.stale).toBe(false)
    })

    it('整树替换但内容不变：不触发无谓重拉', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        const before = requests()

        ws.ws = projectData() // refresh() 内容相同的整树替换（引用全新）
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before) // 指纹不变：不重拉
        expect(p.stale).toBe(false)
    })

    it('关着时指纹变化：只标过期不重拉；重开立即拉', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        ui.activePanel = null
        await vi.advanceTimersByTimeAsync(0)
        ws.indexVersion++
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 关着不在后台拉
        expect(p.stale).toBe(true)
        expect(p.overview?.bookTitle).toBe('v1')

        ui.activePanel = 'progress' // 重开：过期 → 立即拉
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov('v2'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.stale).toBe(false)
    })

    it('开着时请求期间数据再变：在途不重复发，落地后仍过期并补拉一次', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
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
        expect(p.overview?.bookTitle).toBe('第一次修改的回执')
        expect(p.stale).toBe(true) // 不能清过期

        await vi.advanceTimersByTimeAsync(200) // 落地后补拉一次
        expect(requests()).toBe(before + 1)
        settle(2, ov('第二次修改之后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('第二次修改之后')
        expect(p.stale).toBe(false)
        expect(p.loading).toBe(false)
    })

    it('重开撞在途（期间没有数据变化）：落地后不再多发请求', async() => {
        const { p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        ui.activePanel = null
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被看见（同一拍内开关会被合并）
        ui.activePanel = 'progress' // 马上重开：撞上在途 → 排一次防抖补拉
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('v1')
        expect(p.stale).toBe(false)

        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 回执读的就是当前一代：补拉到点后发现不再过期，不发
        expect(p.loading).toBe(false)
    })

    it('失败保留旧数据 + stale；等待期不自动重试；重试成功后清除', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('初版'))
        await vi.advanceTimersByTimeAsync(0)
        bridge.invoke.mockImplementation((cmd: string) =>
            cmd === 'progress_overview'
                ? Promise.reject(new Error('进度读不出来'))
                : Promise.reject(new Error(`unexpected: ${cmd}`)))

        ws.indexVersion++ // 立即标过期并防抖重拉 → 撞上失败
        await vi.advanceTimersByTimeAsync(200)
        expect(p.overview?.bookTitle).toBe('初版') // 旧数据保留
        expect(p.error).toContain('进度读不出来')
        expect(p.stale).toBe(true) // 失败也算过期：界面出横幅，重开要重试

        const after = requests()
        await vi.advanceTimersByTimeAsync(1500)
        expect(requests()).toBe(after) // 重试只在用户点重试 / 数据再变 / 重开面板时发生

        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd !== 'progress_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))

            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        })
        pending = [] // 只放行重试发出的请求
        const beforeRetry = requests()
        p.retry()
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(beforeRetry + 1)
        settle(0, ov('改后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('改后')
        expect(p.error).toBe('')
        expect(p.stale).toBe(false)
    })

    it('在途时点刷新 / 重试：不发第二个请求，回执照常落地', async() => {
        const { p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        p.refresh()
        p.retry()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 在途不重复发

        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('v1')
        expect(p.loading).toBe(false)
        expect(p.stale).toBe(false)
    })
})

// ── 会话纪元 ──────────────────────────────────────────────

describe('会话纪元', () => {
    it('换书（root 变化）：清空数据，开着就立即重拉；旧会话在途的回执被丢弃', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('旧书'))
        await vi.advanceTimersByTimeAsync(0)

        ws.indexVersion++ // 排一次防抖重拉（旧书的）
        await vi.advanceTimersByTimeAsync(200)
        expect(requests()).toBe(2)

        ws.root = '/book2' // 换书：会话纪元 +1
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview).toBeNull() // 当作新会话：旧数据清空
        expect(p.error).toBe('')
        expect(p.stale).toBe(false)
        expect(pending).toHaveLength(3) // 新会话自己的加载已发出（面板开着）

        settle(1, ov('旧会话的迟到回执')) // 上一会话在途回执：作废
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview).toBeNull()
        expect(p.loading).toBe(true)

        settle(2, ov('新书'))
        await vi.advanceTimersByTimeAsync(0)
        expect(p.overview?.bookTitle).toBe('新书')
        expect(p.stale).toBe(false)
        expect(p.loading).toBe(false)
    })

    it('关闭项目（root 清空）：数据清空、不再发请求，迟到回执不落地', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)
        const loadPromise = p.load() // 一次重拉在途（重试 / 兜底）
        ws.root = ''
        await nextTick()
        expect(p.overview).toBeNull()

        settle(1, ov('迟到')) // 这时才到：发起时 root 还是 /book，只有纪元拦得住
        await loadPromise
        expect(p.overview).toBeNull()
        expect(p.loading).toBe(false)
        expect(requests()).toBe(2)
    })

    it('同路径重开（恢复存档）：上一会话在途的回执不落地，面板开着重新拉', async() => {
        const t = await bootViaApi('/book')
        t.ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('恢复前'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.p.overview?.bookTitle).toBe('恢复前')

        const inflight = t.p.load() // 旧会话的一次重拉在途
        await t.ws.openRoot('/book') // GitPanel.restore 的写法：同一路径重新打开
        expect(t.p.overview).toBeNull() // 当作新会话：旧数据清空

        settle(1, ov('恢复前·上一会话的回执')) // 这时才到：root 相同，只有纪元拦得住
        await inflight
        expect(t.p.overview).toBeNull() // 不落进新会话

        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(3) // 新会话自己的加载（面板开着）
        settle(2, ov('恢复后'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.p.overview?.bookTitle).toBe('恢复后')
        expect(t.p.stale).toBe(false)
        expect(t.p.error).toBe('')
        expect(t.p.loading).toBe(false)
    })

    // 变异回归钉（主管抽检发现的唯一存活变异）：load() 的 sessionAtCall ===
    // epoch 守卫。上面「面板开着重开」的时序里，重开触发的新 load() 推进了
    // seq，旧回执随后被 request !== seq 顺带挡住——删掉纪元守卫测试照样绿。
    // 能单独观测纪元守卫的时序是「面板关着」：重开不发新请求、seq 不变，
    // 此刻放行旧回执，它就是「最新一次请求」，只有纪元拦得住。故先放行旧
    // 回执、后重开面板（与直觉顺序相反，正是为了让 seq 守卫不起作用）
    it('面板关着时同路径重开：挂起的旧回执不得落进新会话，重开面板必须重拉', async() => {
        const t = await bootViaApi('/book')
        t.ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1) // 加载挂起

        t.ui.activePanel = null // 关掉面板（回执仍在途）
        await vi.advanceTimersByTimeAsync(0)
        await t.ws.openRoot('/book') // 同路径重开（换会话不换路径）；面板关着 → 不发新请求
        expect(requests()).toBe(1)

        settle(0, ov('旧会话的快照')) // 此刻 seq 未变：只有纪元守卫能拦住这条回执
        await vi.advanceTimersByTimeAsync(0)
        expect(t.p.overview).toBeNull() // 旧会话的回执不得落进新会话（哪怕内容看起来一样）
        expect(t.p.loading).toBe(false)

        t.ui.activePanel = 'progress' // 重开面板：没有数据 → 新会话自己的 load()
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        expect(t.p.loading).toBe(true)

        settle(1, ov('新会话的快照'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.p.overview?.bookTitle).toBe('新会话的快照')
        expect(t.p.loading).toBe(false)
        expect(t.p.stale).toBe(false)
    })

    it('面板关着时切书：旧书的挂起回执不落进新书，重开面板拉到新书数据', async() => {
        const t = await bootViaApi('/book-a')
        t.ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        t.ui.activePanel = null
        await vi.advanceTimersByTimeAsync(0)
        await t.ws.openRoot('/book-b') // 切书（root 变）；面板关着不发新请求
        expect(requests()).toBe(1)

        t.ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)

        settle(0, ov('旧书的快照')) // 旧书回执放行：root 守卫拦住
        await vi.advanceTimersByTimeAsync(0)
        expect(t.p.overview).toBeNull() // 新书数据不被覆盖

        settle(1, ov('新书的数据'))
        await vi.advanceTimersByTimeAsync(0)
        expect(t.p.overview?.bookTitle).toBe('新书的数据')
        expect(t.p.loading).toBe(false)
    })
})

// ── 继续写作与行标注 ──────────────────────────────────────

describe('继续写作与行标注', () => {
    it('enter 调用 selectScene 切场景；成功后面板保持打开', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
            if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId!, 'ch_09'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        const result = await p.enter('sc_09_2')
        expect(result).toBe('success')
        expect(ws.scene?.id).toBe('sc_09_2')
        expect(ui.activePanel).toBe('progress') // 作者看着看板继续写：不关面板
        expect(p.currentSceneId).toBe('sc_09_2') // 行上的「正在写」标记跟过去
    })

    it('enter 失败（场景被删 / 读取失败）：面板仍开、不抛错，错误由 selectScene 弹', async() => {
        const { ws, p, ui } = await boot()
        ui.activePanel = 'progress'
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov('v1'))
        await vi.advanceTimersByTimeAsync(0)

        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd === 'get_scene') return Promise.reject(new Error('场景不存在'))

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })
        const result = await p.enter('sc_ghost')
        expect(result).toBe('failed')
        expect(ws.scene?.id).toBe('sc_01') // 场景没切过去
        expect(ui.activePanel).toBe('progress') // 留在看板
    })

    it('currentSceneId 跟随当前场景；draftWords 有草稿非 null、无草稿为 null', async() => {
        const { ws, p } = await boot()
        expect(p.currentSceneId).toBe('sc_01')
        expect(p.draftWords).toBeNull() // 还没有草稿

        ws.editFragment('f', '草稿正文还没保存') // 8 字草稿（已保存的是 7 字）
        expect(p.draftWords).toBe(8) // 草稿本身的实时字数（透传 workspace.draftWords）
        expect(p.draftWords).not.toBe(ws.sceneWordCount) // sceneWordCount 还是已保存口径

        ws.scene = sceneDetail('sc_02', 'ch_01', 'f2') // 从左侧目录树切了场景
        expect(p.currentSceneId).toBe('sc_02')
        expect(p.draftWords).toBeNull() // 新场景没有草稿
    })
})

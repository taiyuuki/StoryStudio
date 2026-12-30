// 全书审稿工作台加载编排 — 打开即拉、编译过期重拉、竞态守卫与游标保持回归
//
// 真实 Pinia（workspace + review + ui），在 Tauri 边界 mock invoke，
// 用可手动放行的 promise 控制回执时序（写法同 stores/threadBoard.spec.ts）。
// 每个用例结束都销毁 Pinia：store 的 watcher 不随用例结束停止，留着会让
// 「打开工作台」触发前面用例遗留的实例一起去加载。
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

import { useReviewStore } from './review'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import type { ReviewCountsDto, ReviewIssueDto, ReviewOverviewDto, ReviewSeverity, WorkspaceDto } from '@/api/backend'

let pinia: ReturnType<typeof createPinia>

/** 在途的 review_overview 请求，按发起顺序排列；测试里手动放行 / 拒绝 */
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

const counts = (n = 0): ReviewCountsDto => ({ error: n, warning: 0, hint: 0, info: 0, total: n })

/** 极小的编译回执（workspace.compileResult 的赋值用；引用变化即触发过期） */
const compileDto = (ok = true) => ({
    ok,
    error:        ok ? null : '编译失败',
    diagnostics:  [],
    ignoredCount: 0,
    stats:        { fragmentCount: 0, entityCount: 0, edgeCount: 0, assertionCount: 0, evidenceCount: 0 },
})

/** 极小的问题条目；opts 覆盖任意字段（chapterIds 同步进默认场景定位） */
function issue(key: string, severity: ReviewSeverity, opts: Partial<ReviewIssueDto> = {}): ReviewIssueDto {
    const chapterIds = opts.chapterIds ?? ['ch_01']

    return {
        key,
        severity,
        code:          'C1',
        rule:          'r_check',
        ruleKey:       'r_check',
        ruleName:      '检查规则',
        source:        'compiler:r_check',
        message:       `问题 ${key}`,
        entity:        null,
        entityName:    null,
        fragment:      null,
        structure:     null,
        assertion:     null,
        ignorable:     severity !== 'error',
        ignoreBlocker: null,
        timeRelated:   false,
        scenes:        [{ id: 'sc_01', title: '雨夜', chapterId: chapterIds[0] ?? 'ch_01', chapterNo: 1, sceneNo: 1 }],
        chapterIds,
        ...opts,
    }
}

/** 极小的审稿总览：一份章 / 卷骨架 + 问题清单（message 用 key 区分不同代的数据） */
function ov(issues: ReviewIssueDto[]): ReviewOverviewDto {
    return {
        bookTitle: '书',
        stats:     { counts: counts(issues.length), ignored: 0, unattributed: 0, chapterCount: 1, sceneCount: 1, fragmentCount: 1 },
        volumes:   [{ order: 1, name: '一卷', counts: counts(issues.length), chapterCount: 1 }],
        chapters:  [{ id: 'ch_01', title: '一章', volumeOrder: 1, chapterNo: 1, counts: counts(issues.length), state: issues.length ? 'issues' : 'clean' }],
        issues,
        rules:     [{ id: 'r_check', name: '检查规则', advice: '改一下', counts: counts(issues.length) }],
        warnings:  [],
    }
}

const K1 = issue('k1', 'error')
const K2 = issue('k2', 'warning')
const K3 = issue('k3', 'hint')

/** 默认只 mock 审稿总览（手动放行）；编译与例外表给静默成功，其余一律拒绝 */
function mockBridge(compileProject?: Promise<unknown>): void {
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'review_overview') return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        if (cmd === 'compile_project') return compileProject ?? Promise.resolve(compileDto())
        if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
}

/** 新会话：项目已打开、工作台关着（open watcher 不加载），之后由用例决定何时打开 */
async function boot() {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    mockBridge()
    const ws = useWorkspaceStore()
    ws.root = '/book'
    await nextTick()

    return { ws, r: useReviewStore(), ui: useUiStore() }
}

/** 走真实的 openRoot（GitPanel 恢复存档、首页再次打开同一本书都是这条路径）。
 *  compile_project 保持挂起：openRoot 里 void runCompile() 的回执由用例决定
 *  是否落地，避免干扰「同路径重开」用例对 stale 的断言 */
async function bootViaApi() {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) => {
        if (cmd === 'open_project' || cmd === 'refresh_workspace') {
            return Promise.resolve({
                root:           '/book',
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
            } as unknown as WorkspaceDto)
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
        if (cmd === 'compile_project') return new Promise(() => {}) // 挂起：编译回执不落地
        if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
        if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
        if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: '/book', attempt: 0, reason: null })
        if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
        if (cmd === 'deleted_fragments') return Promise.resolve([])
        if (cmd === 'stats_summary') {
            return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
        }
        if (cmd === 'review_overview') {
            return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        }
        throw new Error(`unexpected command: ${cmd}`)
    })
    await useWorkspaceStore().openRoot('/book')

    return { ws: useWorkspaceStore(), r: useReviewStore(), ui: useUiStore() }
}

const overviewCalls = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'review_overview')
const requests = () => overviewCalls().length
const settle = (i: number, value: unknown) => pending[i]!.resolve(value)
const fail = (i: number, err: unknown) => pending[i]!.reject(err)

// ── 打开与首拉 ──────────────────────────────────────────

describe('打开与首拉', () => {
    it('打开工作台首次自动加载：回执落地、stale / error 复位', async() => {
        const { r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(1)
        expect(r.loading).toBe(true)

        settle(0, ov([K1, K2]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[0]!.key).toBe('k1')
        expect(r.loading).toBe(false)
        expect(r.stale).toBe(false)
        expect(r.error).toBe('')
    })

    it('工作台关着：不加载（store 创建与时间推进都不发请求）', async() => {
        const { r } = await boot()
        expect(r.overview).toBeNull()
        await vi.advanceTimersByTimeAsync(1000)
        expect(requests()).toBe(0)
        expect(r.loading).toBe(false)
    })

    it('无过期时关掉再重开：不重复加载', async() => {
        const { r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)

        ui.reviewOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 数据没变、没过期：重开不重拉
        expect(r.overview?.issues[0]!.key).toBe('k1')
    })
})

// ── 编译变化与过期 ──────────────────────────────────────

describe('编译变化与过期', () => {
    it('compileResult 变化（开着）：同一拍标过期，防抖 300ms 后重拉恰一次，成功后清过期', async() => {
        const { ws, r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.stale).toBe(false)

        ws.compileResult = compileDto()
        expect(r.stale).toBe(true) // 同一拍生效，不等回执也不等防抖
        expect(r.overview?.issues[0]!.key).toBe('k1') // 旧内容保留不闪空

        await vi.advanceTimersByTimeAsync(299)
        expect(requests()).toBe(1) // 防抖窗口内不发
        await vi.advanceTimersByTimeAsync(1)
        expect(requests()).toBe(2) // 恰好一次
        settle(1, ov([K1, K2]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[1]!.key).toBe('k2')
        expect(r.stale).toBe(false)
        expect(r.loading).toBe(false)
    })

    it('compileResult 变化（关着）：只标过期不重拉；重开立即拉', async() => {
        const { ws, r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)

        ui.reviewOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ws.compileResult = compileDto()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 关着不在后台拉
        expect(r.stale).toBe(true)
        expect(r.overview?.issues[0]!.key).toBe('k1')

        ui.reviewOpen = true // 重开：过期 → 立即拉
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov([K1, K3]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.stale).toBe(false)
    })

    it('防抖排出后、到点之前关掉工作台：到点不在后台拉，重开因过期立即拉', async() => {
        const { ws, r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)

        ws.compileResult = compileDto() // 排上防抖
        ui.reviewOpen = false // 300ms 到点之前关掉
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(1) // 到点时关着：放弃
        expect(r.stale).toBe(true)

        ui.reviewOpen = true // 重开：过期 → 立即拉
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov([K1, K2]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.stale).toBe(false)
    })

    it('防抖窗口内编译连变：只补拉一次', async() => {
        const { ws, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)
        const before = requests()

        ws.compileResult = compileDto()
        ws.compileResult = compileDto(false)
        await vi.advanceTimersByTimeAsync(149)
        expect(requests()).toBe(before) // 窗口内不发
        await vi.advanceTimersByTimeAsync(151)
        expect(requests()).toBe(before + 1) // 恰好一次
    })

    it('在途回执早于新的编译：落地不清过期标记，落地后补拉拿到新数据', async() => {
        const { ws, r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)

        ws.compileResult = compileDto() // 第一次编译：防抖重拉
        await vi.advanceTimersByTimeAsync(300)
        expect(pending).toHaveLength(2)

        ws.compileResult = compileDto(false) // 第二次编译落在重拉在途时
        const before = requests()
        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before) // 在途不重复发

        settle(1, ov([K1, K2])) // 它发起在第二次编译之前
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[1]!.key).toBe('k2')
        expect(r.stale).toBe(true) // 不能清过期

        await vi.advanceTimersByTimeAsync(300) // 落地后补拉一次
        expect(requests()).toBe(before + 1)
        settle(2, ov([K1, K2, K3]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[2]!.key).toBe('k3')
        expect(r.stale).toBe(false)
        expect(r.loading).toBe(false)
    })
})

// ── 迟到回执不落地 ──────────────────────────────────────

describe('迟到回执不落地', () => {
    it('逆序返回：旧请求的回执不覆盖新请求的结果', async() => {
        const { r } = await boot()
        const older = r.load() // 工作台关着也可能发起（重试 / 兜底）
        const newer = r.load()
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)

        settle(1, ov([issue('新', 'error')])) // 较新的请求先回
        await newer
        expect(r.overview?.issues[0]!.message).toBe('问题 新')

        settle(0, ov([issue('旧', 'error')])) // 旧请求的回执迟到：作废
        await older
        expect(r.overview?.issues[0]!.message).toBe('问题 新')
        expect(r.loading).toBe(false)
        expect(r.stale).toBe(false)
    })

    it('换项目（root 变）：上一会话在途的回执不落进新会话', async() => {
        const { ws, r } = await boot()
        const p = r.load()
        ws.root = '/book2' // 换书：会话纪元 +1
        await nextTick()
        expect(r.overview).toBeNull() // 旧书数据已被会话重置清空

        settle(0, ov([issue('旧书', 'error')])) // 这时才到：只有纪元拦得住
        await p
        expect(r.overview).toBeNull()
        expect(r.loading).toBe(false)
        expect(requests()).toBe(1) // 新会话没开工作台：不发新请求
    })

    it('同路径 openRoot（恢复存档）：上一会话在途的回执不落地，工作台开着就重拉', async() => {
        const { ws, r, ui } = await bootViaApi()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[0]!.key).toBe('k1')

        const inflight = r.load() // 旧会话的一次重拉在途
        await ws.openRoot('/book') // GitPanel.restore 的写法：同一路径重新打开
        expect(r.overview).toBeNull() // 当作新会话：旧数据清空

        settle(1, ov([issue('上一会话', 'error')])) // 这时才到：root 相同，只有纪元拦得住
        await inflight
        expect(r.overview).toBeNull() // 不落进新会话

        expect(pending).toHaveLength(3) // 新会话自己的加载（工作台开着）
        settle(2, ov([issue('恢复后', 'error')]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[0]!.message).toBe('问题 恢复后')
        expect(r.stale).toBe(false)
        expect(r.error).toBe('')
        expect(r.loading).toBe(false)
    })

    it('在途时关掉工作台、期间编译变化、落地前重开：落地不清过期，补拉拿到新数据', async() => {
        const { ws, r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(pending).toHaveLength(1)

        ui.reviewOpen = false // 在途时关掉
        await vi.advanceTimersByTimeAsync(0) // 让「关」先被看见（同一拍内开关会被合并）
        ws.compileResult = compileDto() // 关着时编译：只标过期
        ui.reviewOpen = true // 落地前重开：在途不重复发，但排下后续补拉
        settle(0, ov([K1])) // 回执早于编译变化
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[0]!.key).toBe('k1')
        expect(r.stale).toBe(true) // 不能清掉过期

        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(2) // 恰好补拉一次
        settle(1, ov([K1, K2]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[1]!.key).toBe('k2')
        expect(r.stale).toBe(false)
        expect(r.loading).toBe(false)
    })
})

// ── 会话重置 ────────────────────────────────────────────

describe('会话重置', () => {
    it('换书：筛选、游标、排序、数据、错误与过期全部重置；开着就立即重拉', async() => {
        const { ws, r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1, K2]))
        await vi.advanceTimersByTimeAsync(0)

        // 设置一堆筛选与游标
        r.toggleSeverity('error')
        r.setChapters(['ch_02'])
        r.setKeyword('雨')
        r.setSort('severity')
        r.select('k1')
        r.setScrollAnchor('k2')
        expect(r.hasFilter).toBe(true)

        ws.root = '/book2' // 换书：会话纪元 +1
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview).toBeNull()
        expect(r.severities).toEqual([])
        expect(r.chapters).toEqual([])
        expect(r.volumes).toEqual([])
        expect(r.rules).toEqual([])
        expect(r.unattributed).toBe(false)
        expect(r.keyword).toBe('')
        expect(r.sort).toBe('reading')
        expect(r.currentKey).toBeNull()
        expect(r.scrollAnchorKey).toBeNull()
        expect(r.hasFilter).toBe(false)
        expect(r.error).toBe('')
        expect(r.stale).toBe(false)
        expect(pending).toHaveLength(2) // 新会话自己的加载已发出（工作台开着）

        settle(1, ov([issue('新书', 'error')]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview?.issues[0]!.message).toBe('问题 新书')
        expect(r.stale).toBe(false)
    })

    it('同路径 openRoot：筛选与游标一并重置（上一会话的章节 ID 不过滤新书）', async() => {
        const { ws, r, ui } = await bootViaApi()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1, K2]))
        await vi.advanceTimersByTimeAsync(0)
        r.toggleSeverity('error')
        r.select('k1')
        r.setScrollAnchor('k2')

        await ws.openRoot('/book') // 同一路径重新打开
        expect(r.severities).toEqual([])
        expect(r.currentKey).toBeNull()
        expect(r.scrollAnchorKey).toBeNull()
        expect(r.sort).toBe('reading')
        expect(r.overview).toBeNull()
    })

    // 这个场景只有纪元拦得住：工作台关着，新会话不发新请求，序号不变——
    // 旧会话在途的回执到达时 root 相同、request === seq 仍然成立，没有
    // 会话纪元判定它就会落进新会话
    it('工作台关着时同路径重开：旧会话迟到的回执不落地（只有纪元拦得住）', async() => {
        const { ws, r, ui } = await bootViaApi()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(1)
        ui.reviewOpen = false
        await vi.advanceTimersByTimeAsync(0)
        expect(await ws.openRoot('/book')).toBe(true)
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(1) // 新会话没开工作台：不发新请求
        expect(r.overview).toBeNull()

        settle(0, ov([K1])) // 旧会话的在途回执此刻才到：root 相同、序号仍是最新
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview).toBeNull()
        expect(r.loading).toBe(false)
    })
})

// ── 失败与重试 ──────────────────────────────────────────

describe('失败与重试', () => {
    it('加载失败：error 有信息、旧 overview 保留、stale 保持；重试成功后恢复', async() => {
        const { r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)

        bridge.invoke.mockImplementation((cmd: string) =>
            cmd === 'review_overview'
                ? Promise.reject(new Error('索引读不出来'))
                : Promise.reject(new Error(`unexpected: ${cmd}`)))
        await r.load()
        expect(r.overview?.issues[0]!.key).toBe('k1') // 旧数据保留
        expect(r.error).toBe('Error: 索引读不出来')
        expect(r.stale).toBe(true) // 失败也算过期：界面要提示

        mockBridge() // 换回排队式成功回执，供重试手动放行
        const p = r.load() // 用户点重试
        await vi.advanceTimersByTimeAsync(0)
        settle(1, ov([K1, K2]))
        await p
        expect(r.overview?.issues[1]!.key).toBe('k2')
        expect(r.error).toBe('')
        expect(r.stale).toBe(false)
    })

    it('首次失败（没有旧数据）：error 有值、overview 为 null；重开立即重拉', async() => {
        const { r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        fail(0, new Error('索引读不出来'))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.overview).toBeNull()
        expect(r.error).toBe('Error: 索引读不出来')
        expect(r.stale).toBe(true)

        ui.reviewOpen = false
        await vi.advanceTimersByTimeAsync(0)
        ui.reviewOpen = true // 重开：没有数据 → 立即重拉（含上次失败）
        await vi.advanceTimersByTimeAsync(0)
        expect(requests()).toBe(2)
        settle(1, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.error).toBe('')
        expect(r.stale).toBe(false)
    })

    it('失败后不自动重试：等待期间不发新请求', async() => {
        const { r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)
        bridge.invoke.mockImplementation((cmd: string) =>
            cmd === 'review_overview'
                ? Promise.reject(new Error('索引读不出来'))
                : Promise.reject(new Error(`unexpected: ${cmd}`)))
        await r.load()
        const after = requests()

        await vi.advanceTimersByTimeAsync(1500)
        expect(requests()).toBe(after) // 重试只在用户点重试 / 编译再变 / 重开时发生
        expect(r.stale).toBe(true)
        expect(r.error).not.toBe('')
    })
})

// ── 游标保持 ────────────────────────────────────────────

describe('游标保持', () => {
    it('重拉后：key 消失落到同一位置；清单变短落到末条；key 仍在则不动；清空则置 null', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([K1, K2, K3]))
        await p1
        r.select('k2')
        r.setScrollAnchor('k2')

        // k2 消失：落到重拉前它在清单里的同一位置（下标 1 → k3）
        const p2 = r.load()
        settle(1, ov([K1, K3]))
        await p2
        expect(r.currentKey).toBe('k3')
        expect(r.scrollAnchorKey).toBe('k3')

        // 清单变短：落到末条
        const p3 = r.load()
        settle(2, ov([K1]))
        await p3
        expect(r.currentKey).toBe('k1')
        expect(r.scrollAnchorKey).toBe('k1')

        // key 仍在：原样保留
        r.select('k1')
        r.setScrollAnchor('k1')
        const p4 = r.load()
        settle(3, ov([issue('k9', 'error'), K1]))
        await p4
        expect(r.currentKey).toBe('k1')
        expect(r.scrollAnchorKey).toBe('k1')

        // 清单清空：置 null
        const p5 = r.load()
        settle(4, ov([]))
        await p5
        expect(r.currentKey).toBeNull()
        expect(r.scrollAnchorKey).toBeNull()
    })
})

// ── 游标保持（筛选与排序下按可见下标恢复） ────────────────

describe('筛选与排序下的游标保持', () => {
    it('筛选警告后重拉：游标与滚动锚点按可见清单同下标恢复（邻条），不落回全量下标', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([
            issue('e1', 'error'),
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
            issue('h1', 'hint'),
        ]))
        await p1
        r.toggleSeverity('warning')
        expect(r.visible.map(i => i.key)).toEqual(['w1', 'w2', 'w3'])
        r.select('w2') // 可见第 2 条（全量清单里是第 3 条）
        r.setScrollAnchor('w2')

        // 修复 w2 重拉，新数据里多出一条 error：w2 的全量下标（2）指向 w1，
        // 可见下标（1）才指向邻条 w3——恢复必须按可见下标走
        const p2 = r.load()
        settle(1, ov([
            issue('e1', 'error'),
            issue('e_new', 'error'),
            issue('w1', 'warning'),
            issue('w3', 'warning'),
            issue('h1', 'hint'),
        ]))
        await p2
        expect(r.currentKey).toBe('w3')
        expect(r.currentIndex).toBeGreaterThanOrEqual(0)
        expect(r.scrollAnchorKey).toBe('w3')
    })

    it('sort = \'severity\' 下按排序后的可见下标恢复', async() => {
        const { r } = await boot()

        // 阅读序 [h1, w2, e1]，severity 排序 [e1, w2, h1]：w2 的排序可见下标是 1、阅读下标是 0
        const p1 = r.load()
        settle(0, ov([issue('h1', 'hint'), issue('w2', 'warning'), issue('e1', 'error')]))
        await p1
        r.setSort('severity')
        expect(r.visible.map(i => i.key)).toEqual(['e1', 'w2', 'h1'])
        r.select('w2')
        r.setScrollAnchor('w2')

        // 修复 w2 重拉：排序后的新可见清单 [e1, h1]，同下标 1 → h1；
        // 按阅读序恢复会错落到 e1
        const p2 = r.load()
        settle(1, ov([issue('h1', 'hint'), issue('e1', 'error')]))
        await p2
        expect(r.currentKey).toBe('h1')
        expect(r.scrollAnchorKey).toBe('h1')
        expect(r.currentIndex).toBe(1)
    })

    it('当前条本来就被筛掉（可见下标 < 0）：重拉不乱跳，保持原值', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([issue('e2', 'error'), issue('w1', 'warning')]))
        await p1
        r.toggleSeverity('warning')
        r.select('e2') // error 不在警告可见清单里：可见下标 -1
        expect(r.currentIndex).toBe(-1)

        // e2 已修复、新清单里也没有：发起时就不可见 → 保持原值
        const p2 = r.load()
        settle(1, ov([issue('w1', 'warning'), issue('w2', 'warning')]))
        await p2
        expect(r.currentKey).toBe('e2')
        expect(r.currentIndex).toBe(-1)
    })

    it('末条被修复落到新末条；可见清单变空置 null', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([issue('w1', 'warning'), issue('w2', 'warning'), issue('w3', 'warning')]))
        await p1
        r.toggleSeverity('warning')
        r.select('w3') // 可见末条
        r.setScrollAnchor('w3')

        // w3 修复：同下标 2 超出新可见清单 [w1, w2] → 落到新末条
        const p2 = r.load()
        settle(1, ov([issue('w1', 'warning'), issue('w2', 'warning')]))
        await p2
        expect(r.currentKey).toBe('w2')
        expect(r.scrollAnchorKey).toBe('w2')

        // 剩余警告全部修完（只剩 error）：可见清单变空 → 置 null
        const p3 = r.load()
        settle(2, ov([issue('e1', 'error')]))
        await p3
        expect(r.visible).toHaveLength(0)
        expect(r.currentKey).toBeNull()
        expect(r.scrollAnchorKey).toBeNull()
    })

    it('可见下标与全量下标分叉：按可见下标恢复（钉住发起时的记录方式）', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([
            issue('e1', 'error'),
            issue('e2', 'error'),
            issue('e3', 'error'),
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
        ]))
        await p1
        r.toggleSeverity('warning')
        expect(r.visible.map(i => i.key)).toEqual(['w1', 'w2', 'w3'])
        r.select('w2') // 可见下标 1，全量下标 4
        r.setScrollAnchor('w2')

        // 修复 w2 重拉、多出一条警告：按可见下标 1 → 邻条 w3；
        // 若发起时按全量下标（4）记录，clamp 后会错落到末条 w4
        const p2 = r.load()
        settle(1, ov([
            issue('e1', 'error'),
            issue('e2', 'error'),
            issue('w1', 'warning'),
            issue('w3', 'warning'),
            issue('w4', 'warning'),
        ]))
        await p2
        expect(r.currentKey).toBe('w3')
        expect(r.scrollAnchorKey).toBe('w3')
        expect(r.currentIndex).toBe(1)
    })
})

// ── 回执延迟期间的游标恢复 ──────────────────────────────

// 位置记录在回执守卫放行后、替换总览前：等待期间选中 / 改筛选 / 改排序 /
// 滚动锚点都按那一刻的可见清单记下，不能拿发起时的旧位置恢复
describe('回执延迟期间的游标恢复', () => {
    it('等待期间切换选中：新选中的条目被解决后落到新可见清单同下标，不跳回发起时的旧条', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
            issue('w4', 'warning'),
            issue('w5', 'warning'),
            issue('w6', 'warning'),
            issue('w7', 'warning'),
        ]))
        await p1
        r.toggleSeverity('warning')
        r.select('w2') // 发起时可见第 2 条

        // 回执挂起期间用户改选第 6 条；回执里 w6 已被解决
        const p2 = r.load()
        r.select('w6')
        settle(1, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
            issue('w4', 'warning'),
            issue('w5', 'warning'),
            issue('w7', 'warning'),
        ]))
        await p2
        expect(r.currentKey).toBe('w7') // w6 的可见下标 5 → 新清单同位置；按发起时下标 1 会跳回 w2
        expect(r.currentIndex).toBe(5)
    })

    it('发起时未选中、等待期间选中：被解决后落到同下标邻条（详情不空白）', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
            issue('w4', 'warning'),
        ]))
        await p1

        // 发起时没有选中任何问题
        const p2 = r.load()
        r.select('w3') // 等待期间才选中
        settle(1, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w4', 'warning'),
            issue('w5', 'warning'),
        ]))
        await p2
        expect(r.currentKey).toBe('w4') // w3 消失：按记录下标 2 落到邻条；按发起时下标（-1）会保持已解决的 key
        expect(r.currentIndex).toBe(2)
    })

    it('等待期间切换筛选：按最新筛选的可见清单算（可见保留；被筛掉且已解决则保持原值不乱跳）', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([K1, issue('w1', 'warning'), issue('w2', 'warning')]))
        await p1
        r.select('w2')

        // 等待期间切到「只看警告」：当前条在新筛选下仍可见 → 回执后保留
        const p2 = r.load()
        r.toggleSeverity('warning')
        settle(1, ov([K1, issue('w1', 'warning'), issue('w2', 'warning')]))
        await p2
        expect(r.currentKey).toBe('w2')
        expect(r.currentIndex).toBe(1)

        // 等待期间切到「只看错误」：当前条被筛掉（记录时下标 -1），回执里 w2 已
        // 解决 → 保持原值；按发起时的下标（1）恢复会错落到错误清单里
        const p3 = r.load()
        r.resetFilters()
        r.toggleSeverity('error')
        expect(r.currentIndex).toBe(-1) // 回执前：w2 已不在最新筛选的可见清单
        settle(2, ov([K1, issue('w1', 'warning')]))
        await p3
        expect(r.currentKey).toBe('w2')
        expect(r.currentIndex).toBe(-1)
    })

    it('等待期间切换排序：按排序后的可见下标恢复', async() => {
        const { r } = await boot()

        // 阅读序 [w1, w2, h1, e1]：w2 阅读下标 1；severity 排序 [e1, w1, w2, h1]：下标 2
        const p1 = r.load()
        settle(0, ov([issue('w1', 'warning'), issue('w2', 'warning'), issue('h1', 'hint'), issue('e1', 'error')]))
        await p1
        r.select('w2')

        // 等待期间切到 severity 排序；回执里 w2 已被解决
        const p2 = r.load()
        r.setSort('severity')
        expect(r.visible.map(i => i.key)).toEqual(['e1', 'w1', 'w2', 'h1'])
        settle(1, ov([issue('w1', 'warning'), issue('h1', 'hint'), issue('e1', 'error')]))
        await p2
        expect(r.visible.map(i => i.key)).toEqual(['e1', 'w1', 'h1'])
        expect(r.currentKey).toBe('h1') // 排序后 w2 的可见下标 2 → h1；按发起时阅读下标 1 会落到 w1
        expect(r.currentIndex).toBe(2)
    })

    it('等待期间滚动锚点变化：锚点按最新值与新可见下标恢复', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
        ]))
        await p1
        r.select('w2')
        r.setScrollAnchor('w1') // 发起时的锚点

        // 等待期间滚动，锚点移到 w3；回执里 w3 已被解决、新来一条 w4
        const p2 = r.load()
        r.setScrollAnchor('w3')
        settle(1, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w4', 'warning'),
        ]))
        await p2
        expect(r.scrollAnchorKey).toBe('w4') // w3 的可见下标 2 → 新清单同位置；按发起时锚点（w1）会落回 w1
        expect(r.currentKey).toBe('w2') // 选中未被解决：原样保留
    })

    it('等待期间选中的条目未被解决：原样保留（用户最新意图优先）', async() => {
        const { r } = await boot()
        const p1 = r.load()
        settle(0, ov([
            issue('w1', 'warning'),
            issue('w2', 'warning'),
            issue('w3', 'warning'),
            issue('w4', 'warning'),
            issue('w5', 'warning'),
        ]))
        await p1
        r.select('w2')

        // 等待期间改选 w5；回执里 w2 已被解决、w5 还在
        const p2 = r.load()
        r.select('w5')
        settle(1, ov([
            issue('w1', 'warning'),
            issue('w3', 'warning'),
            issue('w4', 'warning'),
            issue('w5', 'warning'),
        ]))
        await p2
        expect(r.currentKey).toBe('w5') // key 仍在新可见清单：原样保留，不走下标恢复
        expect(r.currentIndex).toBe(3)
    })
})

// ── 游标动作 ────────────────────────────────────────────

describe('游标动作', () => {
    it('next / prev 在 visible 内移动；到末条 / 首条返回 false 且不动', async() => {
        const { r } = await boot()
        const p = r.load()
        settle(0, ov([K1, K2, K3]))
        await p

        r.select('k1')
        expect(r.currentIndex).toBe(0)
        expect(r.next()).toBe(true)
        expect(r.currentKey).toBe('k2')
        expect(r.next()).toBe(true)
        expect(r.currentKey).toBe('k3')
        expect(r.next()).toBe(false) // 末条：不动
        expect(r.currentKey).toBe('k3')

        expect(r.prev()).toBe(true)
        expect(r.currentKey).toBe('k2')
        expect(r.prev()).toBe(true)
        expect(r.currentKey).toBe('k1')
        expect(r.prev()).toBe(false) // 首条：不动
        expect(r.currentKey).toBe('k1')
    })
})

// ── 筛选与排序 ──────────────────────────────────────────

describe('筛选与排序', () => {

    /** 两卷两章的骨架 + 五条覆盖各维度的问题 */
    async function bootWithMixedIssues() {
        const { r, ui } = await boot()
        const issues = [
            issue('e1', 'error', { ruleKey: 'r_a', rule: 'r_a', message: '主角光环' }),
            issue('w1', 'warning', { ruleKey: 'r_b', rule: 'r_b', message: '时间线跳变 TIMELINE' }),
            issue('w2', 'warning', { ruleKey: 'r_a', rule: 'r_a', chapterIds: ['ch_02'], scenes: [{ id: 'sc_02', title: '二场', chapterId: 'ch_02', chapterNo: 2, sceneNo: 1 }], message: '配角戏份' }),
            issue('h1', 'hint', { ruleKey: 'r_c', rule: 'r_c', chapterIds: ['ch_02'], scenes: [{ id: 'sc_02', title: '二场', chapterId: 'ch_02', chapterNo: 2, sceneNo: 1 }], message: '道具玉佩' }),
            issue('u1', 'info', { ruleKey: 'r_c', rule: 'r_c', chapterIds: [], scenes: [], message: '无法归属' }),
        ]
        const data = ov(issues)
        data.chapters = [
            { id: 'ch_01', title: '一章', volumeOrder: 1, chapterNo: 1, counts: counts(2), state: 'issues' },
            { id: 'ch_02', title: '二章', volumeOrder: 2, chapterNo: 2, counts: counts(2), state: 'issues' },
        ]
        data.volumes = [
            { order: 1, name: '一卷', counts: counts(2), chapterCount: 1 },
            { order: 2, name: '二卷', counts: counts(2), chapterCount: 1 },
        ]
        const p = r.load()
        settle(0, data)
        await p
        ui.reviewOpen = true

        return { r, ui }
    }

    it('筛选组合：严重度 + 卷、章节 + 规则、关键词（不区分大小写）、无法归属', async() => {
        const { r } = await bootWithMixedIssues()
        const keys = () => r.visible.map(i => i.key)
        expect(keys()).toEqual(['e1', 'w1', 'w2', 'h1', 'u1']) // 默认全部，阅读序

        r.toggleSeverity('warning')
        expect(keys()).toEqual(['w1', 'w2'])

        r.toggleVolume(2) // 与严重度取交集：二卷的 warning
        expect(keys()).toEqual(['w2'])

        r.resetFilters()
        r.setChapters(['ch_02'])
        expect(keys()).toEqual(['w2', 'h1']) // 无法归属的不在章节筛选里

        r.toggleRule('r_c')
        expect(keys()).toEqual(['h1'])

        r.resetFilters()
        r.setKeyword('玉佩')
        expect(keys()).toEqual(['h1'])
        r.setKeyword('timeline') // 不区分大小写
        expect(keys()).toEqual(['w1'])

        r.resetFilters()
        r.setUnattributedOnly(true)
        expect(keys()).toEqual(['u1']) // 定位不到章节的问题单独可见
    })

    it('无法归属与章节筛选互斥；hasFilter 含关键词（纯空白不算）', async() => {
        const { r } = await bootWithMixedIssues()
        r.setChapters(['ch_01', 'ch_01'])
        expect(r.chapters).toEqual(['ch_01']) // 去重

        r.setUnattributedOnly(true)
        expect(r.unattributed).toBe(true)
        expect(r.chapters).toEqual([]) // on 时清空 chapters

        r.setChapters(['ch_01'])
        expect(r.unattributed).toBe(false) // 选了章节就取消无法归属

        r.resetFilters()
        expect(r.hasFilter).toBe(false)
        r.setKeyword('   ')
        expect(r.hasFilter).toBe(false) // 纯空白关键词不算筛选
        r.setKeyword('雨')
        expect(r.hasFilter).toBe(true)
    })

    it('sort = \'severity\'：级别升序，同级保持阅读序（稳定排序）', async() => {
        const { r } = await bootWithMixedIssues()
        const keys = () => r.visible.map(i => i.key)

        r.setSort('severity')
        expect(keys()).toEqual(['e1', 'w1', 'w2', 'h1', 'u1'])

        // w1(阅读序2) 在 w2(阅读序3) 之前：同级相对顺序不变

        r.setSort('reading')
        expect(keys()).toEqual(['e1', 'w1', 'w2', 'h1', 'u1'])
    })

    it('focusErrorsAndWarnings：清掉其余筛选，只留 error + warning', async() => {
        const { r } = await bootWithMixedIssues()
        r.toggleSeverity('info')
        r.toggleVolume(1)
        r.setChapters(['ch_02'])
        r.setKeyword('玉')
        r.setScrollAnchor('w1')

        r.focusErrorsAndWarnings()
        expect(r.severities).toEqual(['error', 'warning'])
        expect(r.volumes).toEqual([])
        expect(r.chapters).toEqual([])
        expect(r.rules).toEqual([])
        expect(r.unattributed).toBe(false)
        expect(r.keyword).toBe('')
        expect(r.hasFilter).toBe(true) // 严重度筛选仍算
        expect(r.visible.every(i => i.severity === 'error' || i.severity === 'warning')).toBe(true)
    })
})

// ── 手动重新检查 ────────────────────────────────────────

describe('refresh', () => {
    it('refresh()：走 workspace.runCompile 重编译，随后拉总览恰一次（不闪两次 loading）', async() => {
        const { r, ui } = await boot()
        ui.reviewOpen = true
        await vi.advanceTimersByTimeAsync(0)
        settle(0, ov([K1]))
        await vi.advanceTimersByTimeAsync(0)
        const before = requests()

        const compiling = r.refresh()
        await vi.advanceTimersByTimeAsync(0)
        const compileCalls = bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'compile_project').length
        expect(compileCalls).toBe(1) // runCompile 走了
        expect(requests()).toBe(before + 1) // 防抖被 load 清掉：只拉一次

        settle(1, ov([K1, K2]))
        await compiling
        expect(r.loading).toBe(false)
        expect(r.stale).toBe(false)

        await vi.advanceTimersByTimeAsync(300)
        expect(requests()).toBe(before + 1) // 300ms 后没有第二个请求
    })
})

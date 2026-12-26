// 时间线三个视图（时间线 / 出场热度 / 叙事结构）的编排回归 — 进入正文与索引跟随
//
// 出场热度 / 叙事结构都只发 enter，跳转统一走 timeline.enterScene：切换成功落地才关
// 视图，失败 / 被作废留在当前视图。这里在 workspace 侧锁住这条契约，并验证索引更新 /
// 切书后「可见集合」与「章节范围」跟着新 overview 走。在途回执的作废由
// timeline.stale.spec 覆盖，这里只在派生值层断言跟随，不重复实现。
//
// 真实 Pinia（workspace + ui + timeline），只在 Tauri 边界控制 invoke 与事件时序。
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
import { chapterIdsFor, rangeLabel } from '@/components/workbench/timeline/timelineViews'
import type { SceneTimeInfoDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

// ── 数据构造 ────────────────────────────────────────────

function time(): SceneTimeInfoDto {
    return {
        kind:      'unset',
        precision: 'none',
        ordinal:   null,
        range:     null,
        label:     '',
        year:      null,
        month:     null,
        day:       null,
        anchor:    null,
        gap:       null,
    }
}

/** 一本小书：若干章各带若干场（数组顺序即阅读序），全部场景落在同一个故事时间组 */
function index(def: {
    bookTitle: string
    chapters:  [id: string, title: string, volumeOrder: number][]
    scenes:    { id: string; chapterId: string }[]
    warnings?: string[]
}): TimelineOverviewDto {
    const chapterNo = new Map(def.chapters.map(([id], i) => [id, i + 1]))

    return {
        bookTitle:     def.bookTitle,
        eras:          [],
        volumes:       [{ order: 1, name: '卷一·启程' }],
        chapters:      def.chapters.map(([id, title, volumeOrder]) => ({ id, title, volumeOrder })),
        entities:      [{ id: 'c_lin', kind: 'character', displayName: '林川' }],
        scenes:        def.scenes.map((s, readingIndex) => scene({ ...s, chapterNo: chapterNo.get(s.chapterId) ?? 0, readingIndex })),
        story:         [
            {
                kind:     'dated',
                time:     { ordinal: 100, range: { start: 100, end: 100 }, label: '第 100 日', precision: 'day' },
                scenes:   def.scenes.map((_, i) => i),
                gapDays:  null,
                gapExact: false,
            },
        ],
        reading:       [],
        stats:         { total: def.scenes.length, dated: 0, unplaced: 0, unset: def.scenes.length, earliest: null, latest: null },
        largeJumpDays: 360,
        warnings:      def.warnings ?? [],
    }
}

function scene(over: Partial<TimelineSceneDto> & Pick<TimelineSceneDto, 'chapterId' | 'id'>): TimelineSceneDto {
    return {
        chapterNo:     1,
        sceneNo:       1,
        readingIndex:  0,
        title:         null,
        summary:       null,
        pov:           null,
        mood:          null,
        function:      null,
        fragmentCount: 1,
        firstFragment: null,
        flashback:     false,
        time:          time(),
        appears:       [],
        mentioned:     [],
        referenced:    [],
        ...over,
    }
}

const BOOK_A_DEF = {
    bookTitle: '雨夜行',
    chapters:  [['ch_01', '渡口', 1], ['ch_02', '夜行', 1], ['ch_03', '重逢', 0]] as [string, string, number][],
    scenes:    [{ id: 's', chapterId: 'ch_01' }, { id: 's2', chapterId: 'ch_02' }, { id: 's3', chapterId: 'ch_03' }],
}

const BOOK_A = index(BOOK_A_DEF)

const BOOK_B = index({
    bookTitle: '另一本',
    chapters:  [['x_01', '开端', 0], ['x_02', '发展', 0], ['x_03', '结局', 0]],
    scenes:    [{ id: 'x1', chapterId: 'x_01' }],
})

/** 当前「磁盘上」的索引：外部修改 / 切书就是换掉它 */
let disk: TimelineOverviewDto

function sceneDetail(id: string) {
    return {
        id,
        chapterId:    'ch_01',
        chapterTitle: '第一章',
        title:        id === 's' ? '渡口' : null,
        pov:          null,
        mood:         null,
        function:     null,
        summary:      null,
        storyTime:    null,
        fragments:    [
            { id: 'f', text: 'A\n', anchors: [], wordCount: 1 },
            { id: 'g', text: 'G\n', anchors: [], wordCount: 1 },
        ],
    }
}

/** 通用 invoke 分发；单测内可用 mockImplementationOnce 覆盖特定命令 */
function baseInvoke(cmd: string, args: { root?: string; sceneId?: string; fragmentId?: string } = {}) {
    if (cmd === 'open_project') {
        return Promise.resolve({
            root:           args.root,
            name:           '书',
            bookTitle:      '书',
            chapters:       [{ id: 'ch_01', title: '第一章', scenes: [{ id: 's' }] }],
            entities:       [],
            relations:      [],
            threads:        [],
            unresolvedRefs: [],
            totalWords:     0,
        })
    }
    if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? ''))
    if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    if (cmd === 'timeline_overview') return Promise.resolve(disk)
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

const requests = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'timeline_overview').length

/** 事件回调（onFsChanged 注册的 project-fs-changed 处理器） */
function fsCallback(files: string[]) {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files } })
}

async function notify(files: string[]) {
    fsCallback(files)
    await vi.advanceTimersByTimeAsync(300)
}

/** 打开项目并建好三个 store；timeline store 要先于打开视图存在（它靠自己的 watcher 发起加载） */
async function open(root = '/book') {
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useWorkspaceStore()
    await store.openRoot(root)

    return { pinia, store, timeline: useTimelineStore(), ui: useUiStore() }
}

/** 打开时间线视图，等首次索引落地 */
async function openTimeline(t: Awaited<ReturnType<typeof open>>) {
    t.ui.timelineOpen = true
    await vi.advanceTimersByTimeAsync(0)
    expect(t.timeline.overview).not.toBeNull()
}

/** 当前筛选下的章节范围与范围文案（视图传给热度图 / 叙事结构的就是这两个） */
function rangeOf(t: Awaited<ReturnType<typeof open>>) {
    const { timeline } = t

    return {
        ids:   chapterIdsFor(timeline.overview, timeline.volume, timeline.chapter),
        label: rangeLabel(timeline.overview, timeline.volume, timeline.chapter),
    }
}

let pinia: ReturnType<typeof createPinia> | null = null

beforeEach(() => {
    vi.useFakeTimers()
    stubs.clear()
    pinia = null
    disk = BOOK_A

    // afterEach 会 unstubAllGlobals：localStorage 每轮都要重新挂回共享 map
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；测试里静默即可
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    vi.mocked(ElMessage.error).mockClear()
})

afterEach(() => {
    if (pinia) disposePinia(pinia)
    pinia = null
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── 进入正文 ────────────────────────────────────────────

it('从新视图进入正文：enterScene 成功落地才关视图', async() => {
    const t = await open()
    pinia = t.pinia
    await openTimeline(t)
    expect(t.store.scene?.id).toBe('s')

    await t.timeline.enterScene('s2')
    expect(t.store.scene?.id).toBe('s2')
    expect(t.ui.timelineOpen).toBe(false)
})

it('selectScene 失败：错误由 workspace 提示、场景不变，视图仍开着（留在当前视图）', async() => {
    const t = await open()
    pinia = t.pinia
    await openTimeline(t)
    bridge.invoke.mockImplementation(async(cmd: string, args: { sceneId?: string } = {}) =>
        cmd === 'get_scene' && args.sceneId === 's2' ? Promise.reject(new Error('场景文件读不出来')) : baseInvoke(cmd, args))

    await t.timeline.enterScene('s2')

    // api 层把错误统一包成 Error（String(err) 带前缀）
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 场景文件读不出来')
    expect(t.store.scene?.id).toBe('s')
    expect(t.ui.timelineOpen).toBe(true)
})

it('切换途中被作废（在途读取返回时已不算数）：回执不落地，视图仍开着', async() => {
    const t = await open()
    pinia = t.pinia
    await openTimeline(t)
    let release!: (v: unknown) => void
    bridge.invoke.mockImplementation((cmd: string, args: { sceneId?: string } = {}) =>
        cmd === 'get_scene' && args.sceneId === 's2' ? new Promise(resolve => { release = resolve }) : baseInvoke(cmd, args))

    const entering = t.timeline.enterScene('s2')
    t.store.cancelNavigation() // 作废在途的场景切换
    release(sceneDetail('s2'))
    await entering

    expect(t.store.scene?.id).toBe('s')
    expect(t.ui.timelineOpen).toBe(true)
})

// ── 索引跟随 ────────────────────────────────────────────

it('外部更新：indexVersion 变化 → 重拉；可见集合与章节范围跟随新索引，被删空的章仍是范围里的一个 ID', async() => {
    const t = await open()
    pinia = t.pinia
    await openTimeline(t)
    expect(t.timeline.visibleIndices).toEqual([0, 1, 2])
    expect(rangeOf(t)).toEqual({ ids: ['ch_01', 'ch_02', 'ch_03'], label: '全部章节 · 3 章' })

    // 只看第二章
    t.timeline.chapter = 'ch_02'
    expect(rangeOf(t)).toEqual({ ids: ['ch_02'], label: '第2章 夜行' })
    expect(t.timeline.visibleIndices).toEqual([1])

    // 外部（MCP）删掉了第二章的场景：文件事件成批（~200ms）计代，时间线再防抖（150ms）重拉
    disk = index({ ...BOOK_A_DEF, scenes: BOOK_A_DEF.scenes.filter(s => s.id !== 's2') })
    const before = requests()
    await notify(['fragments/s2_0001.md'])
    expect(t.store.indexVersion).toBe(1)
    await vi.advanceTimersByTimeAsync(200)
    expect(requests()).toBe(before + 1)
    expect(t.timeline.overview?.scenes.map(s => s.id)).toEqual(['s', 's3'])

    // 第二章成了空章：位置保留在范围里，只是没有可见场景
    expect(rangeOf(t)).toEqual({ ids: ['ch_02'], label: '第2章 夜行' })
    expect(t.timeline.visibleIndices).toEqual([])
})

it('切书：索引清空期间章节范围是空集（不残留旧项目），新索引落地后换成新项目的章；筛选不跨项目', async() => {
    const t = await open()
    pinia = t.pinia
    await openTimeline(t)
    t.timeline.volume = 1
    expect(rangeOf(t)).toEqual({ ids: ['ch_01', 'ch_02'], label: '卷一·启程 · 2 章' })

    // 切到另一本书；新索引的回执先挂着，好看清中间态
    disk = BOOK_B
    let release!: (v: unknown) => void
    bridge.invoke.mockImplementation((cmd: string, args: { root?: string; sceneId?: string } = {}) =>
        cmd === 'timeline_overview' ? new Promise(resolve => { release = resolve }) : baseInvoke(cmd, args))
    await t.store.openRoot('/other')

    expect(t.timeline.overview).toBeNull()
    expect(rangeOf(t)).toEqual({ ids: [], label: '' }) // 旧项目的章不残留
    expect(t.timeline.volume).toBeNull() // 筛选已清

    release(BOOK_B)
    await vi.advanceTimersByTimeAsync(0)
    expect(t.timeline.overview?.bookTitle).toBe('另一本')
    expect(rangeOf(t)).toEqual({ ids: ['x_01', 'x_02', 'x_03'], label: '全部章节 · 3 章' })
    expect(t.timeline.visibleIndices).toEqual([0])
})

it('同路径重开（root 不变、sessionVersion 变化）：范围同样换成重开后的索引', async() => {
    const t = await open()
    pinia = t.pinia
    await openTimeline(t)
    expect(rangeOf(t).ids).toEqual(['ch_01', 'ch_02', 'ch_03'])
    const session = t.store.sessionVersion

    // 磁盘在这期间变了（git restore）：第三章没了
    disk = index({ ...BOOK_A_DEF, chapters: BOOK_A_DEF.chapters.slice(0, 2), scenes: BOOK_A_DEF.scenes.slice(0, 2) })
    await t.store.openRoot('/book') // GitPanel.restore 的写法：同一路径重新打开

    expect(t.store.sessionVersion).toBe(session + 1)
    await vi.advanceTimersByTimeAsync(0)
    expect(t.timeline.overview?.bookTitle).toBe('雨夜行')
    expect(rangeOf(t)).toEqual({ ids: ['ch_01', 'ch_02'], label: '全部章节 · 2 章' })
    expect(t.timeline.visibleIndices).toEqual([0, 1])
})

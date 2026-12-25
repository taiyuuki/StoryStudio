// 时间线 store — 问题归集 / 筛选语义 / 行派生 / 加载守卫 / 动作单测
//
// 真实 Pinia（workspace + timeline + mock 的 ui），只在 Tauri 边界控制
// invoke。步进与跨度文案是对 Rust classify_step / format_span 的镜像断言，
// 数据取自契约样例 overview.sample.json（8 场景小书）。
import { nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))

// ui store 需要 document（主题应用）与 localStorage；这里换成共享单例，
// 测试经 useUiStore() 拿到同一个 timelineOpen 开关（reactive 才能触发 watcher）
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
import {
    formatSpan,
    formatSpanLower,
    gapLabel,
    restrictStoryGroups,
    sameTimePhrase,
    sharedTimeLabel,
    timelineStep,
    useTimelineStore,
} from './timeline'
import { useWorkspaceStore } from './workspace'
import type { CompileDto, DiagDto, SceneTimeInfoDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

// ── 数据构造 ────────────────────────────────────────────

function time(over: Partial<SceneTimeInfoDto> = {}): SceneTimeInfoDto {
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
        ...over,
    }
}

function scene(over: Partial<TimelineSceneDto> & { id: string }): TimelineSceneDto {
    return {
        chapterId:     'ch_01',
        chapterNo:     1,
        sceneNo:       1,
        readingIndex:  0,
        title:         null,
        summary:       null,
        pov:           null,
        mood:          null,
        function:      null,
        fragmentCount: 0,
        firstFragment: null,
        flashback:     false,
        time:          time(),
        appears:       [],
        mentioned:     [],
        referenced:    [],
        ...over,
    }
}

/** 契约样例（/tmp/ss-timeline/contract/overview.sample.json）：同时间、倒叙、未标注回退、模糊时间、未设置 */
const sample: TimelineOverviewDto = {
    bookTitle: '雨夜行',
    eras:      [],
    volumes:   [],
    chapters:  [
        { id: 'ch_01', title: '第一章', volumeOrder: 0 },
        { id: 'ch_02', title: '第二章', volumeOrder: 0 },
        { id: 'ch_03', title: '第三章', volumeOrder: 0 },
    ],
    entities: [
        { id: 'c_ghost', kind: 'character', displayName: '鬼影' },
        { id: 'c_lin', kind: 'character', displayName: '林川' },
        { id: 'c_shen', kind: 'character', displayName: '沈青' },
        { id: 'l_jiang', kind: 'location', displayName: '江南' },
    ],
    scenes: [
        scene({
            id:            'sc_01',
            readingIndex:  0,
            title:         '渡口',
            summary:       '林川在渡口遇见沈青',
            pov:           'c_lin',
            appears:       ['c_lin', 'l_jiang'],
            mentioned:     ['c_ghost'],
            firstFragment: 'f_01',
            fragmentCount: 1,
            time:          time({ kind: 'numeric', precision: 'month', ordinal: 10230300, range: { start: -345826, end: -345796 }, label: '1023 年 3 月', year: 1023, month: 3 }),
        }),
        scene({
            id:            'sc_02',
            readingIndex:  1,
            sceneNo:       2,
            title:         '同一夜',
            pov:           'c_shen',
            appears:       ['c_shen'],
            firstFragment: 'f_02',
            fragmentCount: 1,
            time:          time({ kind: 'numeric', precision: 'month', ordinal: 10230300, range: { start: -345826, end: -345796 }, label: '1023 年 3 月', year: 1023, month: 3 }),
        }),
        scene({
            id:           'sc_03',
            readingIndex: 2,
            sceneNo:      3,
            title:        '回忆：十年前',
            flashback:    true,
            function:     '倒叙',
            time:         time({ kind: 'numeric', precision: 'year', ordinal: 10130000, range: { start: -349537, end: -349173 }, label: '1013 年', year: 1013 }),
        }),
        scene({
            id:           'sc_04',
            readingIndex: 3,
            chapterId:    'ch_02',
            chapterNo:    2,
            title:        '密信',
            time:         time({ kind: 'numeric', precision: 'month', ordinal: 10230400, range: { start: -345795, end: -345766 }, label: '1023 年 4 月', year: 1023, month: 4 }),
        }),
        scene({
            id:           'sc_05',
            readingIndex: 4,
            chapterId:    'ch_02',
            chapterNo:    2,
            sceneNo:      2,
            title:        '旧宅',
            time:         time({ kind: 'numeric', precision: 'year', ordinal: 10220000, range: { start: -346250, end: -345886 }, label: '1022 年', year: 1022 }),
        }),
        scene({
            id:           'sc_06',
            readingIndex: 5,
            chapterId:    'ch_03',
            chapterNo:    3,
            title:        '赴京',
            time:         time(),
        }),
        scene({
            id:           'sc_07',
            readingIndex: 6,
            chapterId:    'ch_03',
            chapterNo:    3,
            sceneNo:      2,
            title:        '抵京',
            time:         time({ kind: 'numeric', precision: 'day', ordinal: 10230501, range: { start: -345765, end: -345765 }, label: '1023 年 5 月 1 日', year: 1023, month: 5, day: 1 }),
        }),
        scene({
            id:           'sc_08',
            readingIndex: 7,
            chapterId:    'ch_03',
            chapterNo:    3,
            sceneNo:      3,
            title:        '入夜',
            time:         time({ kind: 'fuzzy', label: '某个雨夜', anchor: '某个雨夜' }),
        }),
    ],
    story: [
        { kind: 'dated', time: { ordinal: 10130000, range: { start: -349537, end: -349173 }, label: '1013 年', precision: 'year' }, scenes: [2], gapDays: null, gapExact: false },
        { kind: 'dated', time: { ordinal: 10220000, range: { start: -346250, end: -345886 }, label: '1022 年', precision: 'year' }, scenes: [4], gapDays: 2923, gapExact: false },
        { kind: 'dated', time: { ordinal: 10230300, range: { start: -345826, end: -345796 }, label: '1023 年 3 月', precision: 'month' }, scenes: [0, 1], gapDays: 60, gapExact: false },
        { kind: 'dated', time: { ordinal: 10230400, range: { start: -345795, end: -345766 }, label: '1023 年 4 月', precision: 'month' }, scenes: [3], gapDays: 1, gapExact: false },
        { kind: 'dated', time: { ordinal: 10230501, range: { start: -345765, end: -345765 }, label: '1023 年 5 月 1 日', precision: 'day' }, scenes: [6], gapDays: 1, gapExact: false },
        { kind: 'unplaced', time: null, scenes: [7], gapDays: null, gapExact: false },
        { kind: 'unset', time: null, scenes: [5], gapDays: null, gapExact: false },
    ],

    // 与 Rust 输出逐字段一致（overview.sample.json 的 reading）
    reading: [
        { kind: 'first', prev: null, days: null, exact: false, large: false, narrative: false, precision: null },
        { kind: 'same', prev: 'sc_01', days: 0, exact: false, large: false, narrative: false, precision: 'month' },
        { kind: 'backward', prev: 'sc_02', days: -3347, exact: false, large: true, narrative: true, precision: null },
        { kind: 'forward', prev: 'sc_03', days: 3378, exact: false, large: true, narrative: false, precision: null },
        { kind: 'backward', prev: 'sc_04', days: -91, exact: false, large: false, narrative: false, precision: null },
        { kind: 'unknown', prev: 'sc_05', days: null, exact: false, large: false, narrative: false, precision: null },
        { kind: 'forward', prev: 'sc_05', days: 121, exact: false, large: false, narrative: false, precision: null },
        { kind: 'unknown', prev: 'sc_07', days: null, exact: false, large: false, narrative: false, precision: null },
    ],
    stats:   {
        total:    8,
        dated:    6,
        unplaced: 1,
        unset:    1,
        earliest: { scene: 'sc_03', label: '1013 年' },
        latest:   { scene: 'sc_07', label: '1023 年 5 月 1 日' },
    },
    largeJumpDays: 360,
    warnings:      [],
}

/** 筛选语义专用的小书（卷 / 章 / 角色 / 各时间状态齐备） */
const filterBook: TimelineOverviewDto = {
    bookTitle: '筛',
    eras:      [],
    volumes:   [{ order: 1, name: '第一卷' }],
    chapters:  [
        { id: 'ch_01', title: '一章', volumeOrder: 1 },
        { id: 'ch_02', title: '二章', volumeOrder: 0 },
    ],
    entities: [
        { id: 'c_lin', kind: 'character', displayName: '林川' },
        { id: 'c_shen', kind: 'character', displayName: '沈青' },
        { id: 'c_ghost', kind: 'character', displayName: '鬼影' },
        { id: 'l_jiang', kind: 'location', displayName: '江南' },
    ],
    scenes: [
        scene({
            id:        'sc_a',
            title:     '渡口',
            summary:   '初遇',
            pov:       'c_lin',
            appears:   ['c_lin', 'l_jiang'],
            mentioned: ['c_ghost'],
            time:      time({ kind: 'numeric', precision: 'month', ordinal: 10230300, range: { start: -345826, end: -345796 }, label: '1023 年 3 月', year: 1023, month: 3 }),
        }),
        scene({
            id:           'sc_b',
            readingIndex: 1,
            sceneNo:      2,
            pov:          'c_shen',
            appears:      ['c_shen'],
            referenced:   ['c_lin'],
            time:         time({ kind: 'numeric', precision: 'month', ordinal: 10230300, range: { start: -345826, end: -345796 }, label: '1023 年 3 月', year: 1023, month: 3 }),
        }),
        scene({
            id:           'sc_c',
            readingIndex: 2,
            chapterId:    'ch_02',
            chapterNo:    2,
            mentioned:    ['c_shen'],
            time:         time({ kind: 'fuzzy', label: '某个雨夜', anchor: '某个雨夜' }),
        }),
        scene({
            id:           'sc_d',
            readingIndex: 3,
            chapterId:    'ch_02',
            chapterNo:    2,
            sceneNo:      2,
            time:         time({ kind: 'gapOnly', gap: '3天' }),
        }),
        scene({
            id:           'sc_e',
            readingIndex: 4,
            chapterId:    'ch_02',
            chapterNo:    2,
            sceneNo:      3,
            title:        '回忆',
            time:         time({ kind: 'numeric', precision: 'year', ordinal: 10130000, range: { start: -349537, end: -349173 }, label: '1013 年', year: 1013 }),
        }),
    ],
    story: [
        { kind: 'dated', time: { ordinal: 10130000, range: { start: -349537, end: -349173 }, label: '1013 年', precision: 'year' }, scenes: [4], gapDays: null, gapExact: false },
        { kind: 'dated', time: { ordinal: 10230300, range: { start: -345826, end: -345796 }, label: '1023 年 3 月', precision: 'month' }, scenes: [0, 1], gapDays: 3347, gapExact: false },
        { kind: 'unplaced', time: null, scenes: [2], gapDays: null, gapExact: false },
        { kind: 'unset', time: null, scenes: [3], gapDays: null, gapExact: false },
    ],
    reading:       [],
    stats:         { total: 5, dated: 3, unplaced: 1, unset: 1, earliest: null, latest: null },
    largeJumpDays: 360,
    warnings:      [],
}

/** 只到年的「2025 年」、只到日的「2025 年 3 月 15 日」「2025 年 1 月 31 日」与「2025 年 2 月 1 日」：
 *  范围是绝对日序号（1970-01-01 为第 0 天） */
const rangeBook: TimelineOverviewDto = {
    ...sample,
    chapters: [{ id: 'ch_01', title: '一章', volumeOrder: 0 }],
    scenes:   [
        scene({
            id:    'sc_year',
            title: '那年',
            time:  time({ kind: 'numeric', precision: 'year', ordinal: 20250000, range: { start: 20089, end: 20453 }, label: '2025 年', year: 2025 }),
        }),
        scene({
            id:           'sc_mar15',
            readingIndex: 1,
            sceneNo:      2,
            title:        '三月十五',
            time:         time({ kind: 'numeric', precision: 'day', ordinal: 20250315, range: { start: 20162, end: 20162 }, label: '2025 年 3 月 15 日', year: 2025, month: 3, day: 15 }),
        }),
        scene({
            id:           'sc_jan31',
            readingIndex: 2,
            sceneNo:      3,
            title:        '正月末',
            time:         time({ kind: 'numeric', precision: 'day', ordinal: 20250131, range: { start: 20119, end: 20119 }, label: '2025 年 1 月 31 日', year: 2025, month: 1, day: 31 }),
        }),
        scene({
            id:           'sc_feb01',
            readingIndex: 3,
            sceneNo:      4,
            title:        '二月初一',
            time:         time({ kind: 'numeric', precision: 'day', ordinal: 20250201, range: { start: 20120, end: 20120 }, label: '2025 年 2 月 1 日', year: 2025, month: 2, day: 1 }),
        }),
    ],
    story: [
        { kind: 'dated', time: { ordinal: 20250000, range: { start: 20089, end: 20453 }, label: '2025 年', precision: 'year' }, scenes: [0], gapDays: null, gapExact: false },
        { kind: 'dated', time: { ordinal: 20250131, range: { start: 20119, end: 20119 }, label: '2025 年 1 月 31 日', precision: 'day' }, scenes: [2], gapDays: null, gapExact: false },
        { kind: 'dated', time: { ordinal: 20250201, range: { start: 20120, end: 20120 }, label: '2025 年 2 月 1 日', precision: 'day' }, scenes: [3], gapDays: 1, gapExact: true },
        { kind: 'dated', time: { ordinal: 20250315, range: { start: 20162, end: 20162 }, label: '2025 年 3 月 15 日', precision: 'day' }, scenes: [1], gapDays: 42, gapExact: true },
    ],
    stats: { ...sample.stats, total: 4, dated: 4, unplaced: 0, unset: 0 },
}

function diag(over: Partial<DiagDto> = {}): DiagDto {
    return {
        severity:      'warning',
        code:          'time_anchor_mismatch',
        message:       '时间锚不一致',
        rule:          null,
        entity:        null,
        fragment:      null,
        source:        'compiler:time_checks',
        structure:     null,
        assertion:     null,
        ignorable:     true,
        ignoreBlocker: null,
        scenes:        [],
        timeRelated:   true,
        ...over,
    }
}

function compile(diagnostics: DiagDto[], ok = true): CompileDto {
    return { ok, error: ok ? null : '解析失败', diagnostics, ignoredCount: 0, stats: { fragmentCount: 0, entityCount: 0, edgeCount: 0, assertionCount: 0, evidenceCount: 0 } }
}

/** 挂上 workspace + timeline，root 固定 /book；invoke 按 timeline_overview 返回注入的 overview */
async function setup(overview: TimelineOverviewDto | null = sample) {
    setActivePinia(createPinia())
    const ws = useWorkspaceStore()
    ws.root = '/book'
    const t = useTimelineStore()
    bridge.invoke.mockImplementation(async(cmd: string) => {
        if (cmd === 'timeline_overview') {
            if (!overview) throw new Error('磁盘坏了')

            return overview
        }
        throw new Error(`unexpected command: ${cmd}`)
    })
    if (overview) await t.load()

    return { ws, t }
}

beforeEach(() => {
    bridge.listen.mockReset()
    bridge.invoke.mockReset()
    useUiStore().timelineOpen = false // ui 是跨用例共享的单例：上一条打开过视图不能漏过来
})

afterEach(() => {
    vi.useRealTimers()
})

// ── 问题归集：只跟随 compileResult ──────────────────────

describe('时间问题归集', () => {
    it('timeRelated 且 scenes 命中的场景才收到诊断；非 timeRelated 忽略', async() => {
        const { ws, t } = await setup()
        const hit = diag({ code: 'dead_character_revived', scenes: ['sc_01'] })
        const other = diag({ code: 'time_anchor_mismatch', scenes: ['sc_01', 'sc_02'] })
        const noise = diag({ code: 'thread_stalled', scenes: ['sc_01', 'sc_02'], timeRelated: false })
        ws.compileResult = compile([hit, other, noise])

        expect(t.issuesByScene.get('sc_01')).toEqual([hit, other])
        expect(t.issuesByScene.get('sc_02')).toEqual([other])
        expect(t.scenesWithIssues).toEqual(new Set(['sc_01', 'sc_02']))
    })

    it('compileResult 更新（模拟忽略 / 关闭规则）后问题随之消失', async() => {
        const { ws, t } = await setup()
        ws.compileResult = compile([diag({ scenes: ['sc_01'] })])
        expect(t.issueSceneCount).toBe(1)

        ws.compileResult = compile([])
        expect(t.issueSceneCount).toBe(0)
        expect(t.issueDiagCount).toBe(0)
    })

    it('ok === false（解析失败）问题集合为空并提示不可用', async() => {
        const { ws, t } = await setup()
        ws.compileResult = compile([diag({ scenes: ['sc_01'] })], false)
        expect(t.scenesWithIssues.size).toBe(0)
        expect(t.issuesUnavailable).toBe(true)

        ws.compileResult = null
        expect(t.issuesUnavailable).toBe(true)

        ws.compileResult = compile([])
        expect(t.issuesUnavailable).toBe(false)
    })
})

// ── 筛选语义（TimelineFilter::matches 的镜像） ───────────

describe('筛选', () => {
    it('角色：涉及 = POV / appears / mentioned / referenced 任一；仅确认出场只看 appears', async() => {
        const { t } = await setup(filterBook)

        t.character = 'c_lin'
        expect(t.visibleIndices).toEqual([0, 1]) // pov + referenced

        t.character = 'c_shen'
        expect(t.visibleIndices).toEqual([1, 2]) // appears + mentioned

        t.characterConfirmedOnly = true
        expect(t.visibleIndices).toEqual([1]) // 只有 sc_b 确认出场

        t.character = 'c_ghost'
        expect(t.visibleIndices).toEqual([]) // 鬼影只被提及，不在场
        t.characterConfirmedOnly = false
        expect(t.visibleIndices).toEqual([0]) // sc_a 提及鬼影
    })

    it('POV / 卷 / 章 / 时间状态', async() => {
        const { t } = await setup(filterBook)

        t.pov = 'c_lin'
        expect(t.visibleIndices).toEqual([0])
        t.pov = null

        t.volume = 1
        expect(t.visibleIndices).toEqual([0, 1])
        t.volume = null

        t.chapter = 'ch_02'
        expect(t.visibleIndices).toEqual([2, 3, 4])
        t.chapter = null

        t.timeState = 'dated'
        expect(t.visibleIndices).toEqual([0, 1, 4])
        t.timeState = 'unplaced'
        expect(t.visibleIndices).toEqual([2])
        t.timeState = 'unset'
        expect(t.visibleIndices).toEqual([3]) // gapOnly 属于「未设置」
        t.timeState = 'any'
    })

    it('换卷时清掉不属于新卷的章筛选；切回全部卷时保留', async() => {
        const { t } = await setup(filterBook)

        // ch_02 未分卷：选了第一卷后章下拉里已没有它，筛选不能再认它
        t.chapter = 'ch_02'
        t.volume = 1
        await nextTick()
        expect(t.chapter).toBeNull()
        expect(t.visibleIndices).toEqual([0, 1])

        // ch_01 属于第一卷：换到第一卷、再切回全部，都保留
        t.chapter = 'ch_01'
        t.volume = null
        await nextTick()
        expect(t.chapter).toBe('ch_01')
        t.volume = 1
        await nextTick()
        expect(t.chapter).toBe('ch_01')
        expect(t.visibleIndices).toEqual([0, 1]) // sc_a、sc_b 都在第一章
    })

    it('时间范围：可比的场景按覆盖的范围与窗口相交判断，无法比较的不命中', async() => {
        const { t } = await setup(filterBook)

        // 端点取自时间下拉（1013 年 / 1023 年 3 月）；只到年 / 月的端点自己也是一个范围
        t.timeFrom = 10130000
        expect(t.visibleIndices).toEqual([0, 1, 4])
        t.timeFrom = null

        t.timeTo = 10130000
        expect(t.visibleIndices).toEqual([4])
        t.timeTo = null

        t.timeFrom = 10230300
        t.timeTo = 10130000 // 「1023 年 3 月」之后且「1013 年」之前：没有这样的时间
        expect(t.visibleIndices).toEqual([])
        t.timeFrom = null
        t.timeTo = null

        // 端点不在下拉里（索引刷新后选项变了）：退回按序数比较
        t.timeFrom = 10000000
        t.timeTo = 10999999
        expect(t.visibleIndices).toEqual([0, 1, 4]) // 模糊 / 只标间隔的场景被排除
    })

    it('时间范围：只到年的时间是一个范围，不能只拿它的起点去比', async() => {
        const { t } = await setup(rangeBook)

        // 「2025 年」覆盖 2025-03-15：窗口从「2025 年 3 月 15 日」起，它仍在窗口里
        t.timeFrom = 20250315
        expect(t.visibleIndices).toEqual([0, 1])

        // 窗口到「2025 年 1 月 31 日」止：「2025 年 2 月 1 日」完全在窗口之外，不命中
        t.timeFrom = null
        t.timeTo = 20250131
        expect(t.visibleIndices).toEqual([0, 2])
    })

    it('关键词：不区分大小写、匹配标题 / 摘要 / ID', async() => {
        const { t } = await setup(filterBook)

        t.keyword = '回忆'
        expect(t.visibleIndices).toEqual([4])

        t.keyword = '初遇'
        expect(t.visibleIndices).toEqual([0])

        t.keyword = 'SC_C'
        expect(t.visibleIndices).toEqual([2])

        t.keyword = '  '
        expect(t.visibleIndices).toEqual([0, 1, 2, 3, 4]) // 空白关键词不筛
    })

    it('仅看问题 / 多条件组合 / 清空筛选保留顺序与选中', async() => {
        const { ws, t } = await setup(filterBook)

        ws.compileResult = compile([diag({ scenes: ['sc_b'] })])
        t.issuesOnly = true
        expect(t.visibleIndices).toEqual([1])
        t.issuesOnly = false

        t.volume = 1
        t.character = 'c_shen' // 卷内仅 sc_b 确认出场 c_shen
        expect(t.visibleIndices).toEqual([1])

        t.setOrder('reading')
        t.select('sc_b')
        t.timeState = 'unplaced'
        t.keyword = '雨夜'
        expect(t.hasActiveFilters).toBe(true)
        t.clearFilters()
        expect(t.hasActiveFilters).toBe(false)
        expect(t.visibleIndices).toEqual([0, 1, 2, 3, 4])
        expect(t.order).toBe('reading')
        expect(t.selectedId).toBe('sc_b')
    })
})

// ── 行派生 ──────────────────────────────────────────────

describe('故事顺序行', () => {
    it('全书无筛选：组序与组内顺序不变，gapDays 与后端一致', async() => {
        const { t } = await setup()
        t.setOrder('story')

        const rows = t.rows
        expect(rows.map(r => r.kind)).toEqual([
            'group', 'card', // 1013 年 → sc_03
            'group', 'card', // 1022 年 → sc_05
            'group', 'card', 'card', // 1023 年 3 月 → sc_01, sc_02
            'group', 'card', // 1023 年 4 月 → sc_04
            'group', 'card', // 1023 年 5 月 1 日 → sc_07
            'group', 'card', // 时间无法定位 → sc_08
            'group', 'card', // 未设置时间 → sc_06
        ])

        // 组间隔是「至少」相隔的天数：1023 年 3 月 → 1023 年 4 月只差一天（4 月 1 日 − 3 月 31 日）
        const groups = rows.filter(r => r.kind === 'group')
        expect(groups.map(r => r.gapDays)).toEqual([null, 2923, 60, 1, 1, null, null])
        expect(groups.every(r => !r.gapExact)).toBe(true)

        // 同一时间组内两个场景
        const g2 = rows[4]
        expect(g2.kind === 'group' && g2.scenes.map(s => s.id)).toEqual(['sc_01', 'sc_02'])
    })

    it('裁剪：空组消失、间隔按相邻有时间组重算', async() => {
        const { t } = await setup()
        t.setOrder('story')
        t.timeFrom = 10230000 // 只留 1023 年的三个 dated 组，unplaced / unset 掉队

        const rows = t.rows
        const groups = rows.filter(r => r.kind === 'group')
        expect(groups.map(r => r.scenes.map(s => s.id))).toEqual([['sc_01', 'sc_02'], ['sc_04'], ['sc_07']])
        expect(groups.map(r => r.gapDays)).toEqual([null, 1, 1])
    })

    it('裁剪到单一场景：只剩一个组且 gapDays 为空', async() => {
        const { t } = await setup()
        t.setOrder('story')
        t.character = 'c_lin' // 只有 sc_01

        const rows = t.rows
        expect(rows).toHaveLength(2)
        expect(rows[0].kind === 'group' && rows[0].gapDays).toBeNull()
    })

    it('restrictStoryGroups 纯函数与 store 行为一致', () => {
        const keep = new Set([0, 3, 6]) // 1023 年 3 月组只留 sc_01（下标 0）
        const kept = restrictStoryGroups(sample.story, keep)
        expect(kept.map(g => g.scenes)).toEqual([[0], [3], [6]])
        expect(kept.map(g => g.gapDays)).toEqual([null, 1, 1])
    })

    it('与上一组范围重叠的组没有确定的间隔；都到日的组之间是精确值', () => {

        // 「2025 年」之后是它年内的几天：间隔未定
        const groups = rangeBook.story
        expect(groups.slice(0, 2).map(g => g.gapDays)).toEqual([null, null])

        // 裁剪掉挡在中间的年份组后，相邻的两个日子之间是精确的 1 天
        const kept = restrictStoryGroups(groups, new Set([3, 2]))
        expect(kept.map(g => g.gapDays)).toEqual([null, 1])
        expect(kept[1].gapExact).toBe(true)
    })
})

describe('阅读顺序行', () => {
    it('样例书的步进序列与 Rust classify_step 完全一致', async() => {
        const { t } = await setup()
        t.setOrder('reading')

        const rows = t.rows
        const cards = rows.filter(r => r.kind === 'card')
        const chapters = rows.filter(r => r.kind === 'chapter')
        expect(chapters).toHaveLength(3)
        expect(cards.map(r => r.scene.id)).toEqual(['sc_01', 'sc_02', 'sc_03', 'sc_04', 'sc_05', 'sc_06', 'sc_07', 'sc_08'])

        const steps = cards.map(r => r.step)

        // 逐字段等于 Rust classify_step 的输出（样例里的 reading）
        expect(steps).toEqual(sample.reading)
        expect(steps.map(s => s?.kind)).toEqual(['first', 'same', 'backward', 'forward', 'backward', 'unknown', 'forward', 'unknown'])

        // 同一个「1023 年 3 月」只能说同月
        expect(steps[1]).toMatchObject({ prev: 'sc_01', days: 0, precision: 'month', exact: false })

        // 回到只到年的 1013 年：至少 3347 天，不是精确值
        expect(steps[2]).toMatchObject({ prev: 'sc_02', days: -3347, exact: false, large: true, narrative: true })
        expect(steps[4]).toMatchObject({ prev: 'sc_04', days: -91, exact: false, large: false, narrative: false })
        expect(steps[6]).toMatchObject({ prev: 'sc_05', days: 121, exact: false, large: false })
    })

    it('验收用例：先后未定不是回退，相邻日期推进 1 天，同年不是同一时刻', async() => {
        const { t } = await setup(rangeBook)
        t.setOrder('reading')

        const steps = t.rows.filter(r => r.kind === 'card').map(r => r.step)

        // 2025 年 → 2025-03-15：范围重叠，先后未定（不是回退 74 天）；
        // → 2025-01-31：确定回退 43 天；→ 2025-02-01：推进 1 天（不是 0 天）
        expect(steps.map(s => s?.kind)).toEqual(['first', 'undetermined', 'backward', 'forward'])
        expect(steps[1]).toMatchObject({ prev: 'sc_year', precision: 'year', days: null })
        expect(steps[2]).toMatchObject({ prev: 'sc_mar15', days: -43, exact: true })
        expect(steps[3]).toMatchObject({ prev: 'sc_jan31', days: 1, exact: true })
    })

    it('筛选掉中间场景后，步进在可见邻居之间重算', async() => {

        // A(第 10 天) B(第 30 天) C(第 20 天, 倒叙) D(第 15 天)；B 没有关键词，筛掉后 C/D 直接与 A/C 比较
        const day = (n: number) => time({ kind: 'numeric', precision: 'day', ordinal: 20000000 + n, range: { start: n, end: n }, label: `第 ${n} 天` })
        const stepBook: TimelineOverviewDto = {
            ...sample,
            chapters: [{ id: 'ch_01', title: '一章', volumeOrder: 0 }],
            scenes:   [
                scene({ id: 'sc_x1', summary: '主线', time: day(10) }),
                scene({ id: 'sc_x2', readingIndex: 1, sceneNo: 2, time: day(30) }),
                scene({ id: 'sc_x3', readingIndex: 2, sceneNo: 3, summary: '主线', flashback: true, time: day(20) }),
                scene({ id: 'sc_x4', readingIndex: 3, sceneNo: 4, summary: '主线', time: day(15) }),
            ],
            story: [],
            stats: { ...sample.stats, total: 4 },
        }
        const { t } = await setup(stepBook)
        t.setOrder('reading')

        // 未筛：A first → B forward(20) → C backward(-10, 叙事) → D backward(-5, 叙事)
        let cards = t.rows.filter(r => r.kind === 'card')
        let steps = cards.map(r => r.step)
        expect(steps.map(s => s?.kind)).toEqual(['first', 'forward', 'backward', 'backward'])
        expect(steps[2]).toMatchObject({ days: -10, exact: true, narrative: true })
        expect(steps[3]).toMatchObject({ days: -5, exact: true, narrative: true })

        t.keyword = '主线' // 筛掉 sc_x2
        cards = t.rows.filter(r => r.kind === 'card')
        expect(cards.map(r => r.scene.id)).toEqual(['sc_x1', 'sc_x3', 'sc_x4'])
        steps = cards.map(r => r.step)
        expect(steps.map(s => s?.kind)).toEqual(['first', 'forward', 'backward'])
        expect(steps[1]).toMatchObject({ prev: 'sc_x1', days: 10, exact: true, large: false })
        expect(steps[2]).toMatchObject({ prev: 'sc_x3', days: -5, exact: true, narrative: true })
    })

    it('timelineStep 纯函数：未知时间不改变参照，回退落在倒叙场景是叙事提示', () => {
        const day = (id: string, start: number, flashback = false) =>
            ({ id, range: { start, end: start }, precision: 'day' as const, flashback })
        const none = { id: 'u', range: null, precision: 'none' as const, flashback: false }
        const a = day('a', 10)
        const b = day('b', 30)
        const d = day('d', 5, true)

        expect(timelineStep(null, a, 360)).toMatchObject({ kind: 'first' })
        expect(timelineStep(a, none, 360)).toMatchObject({ kind: 'unknown', prev: 'a' })
        expect(timelineStep(a, b, 360)).toMatchObject({ kind: 'forward', days: 20, exact: true, large: false })
        expect(timelineStep(b, a, 360)).toMatchObject({ kind: 'backward', days: -20, exact: true, narrative: false })
        expect(timelineStep(a, d, 360)).toMatchObject({ kind: 'backward', narrative: true })
        expect(timelineStep(none, a, 360)).toMatchObject({ kind: 'unknown', prev: 'u' }) // 参照不可比：unknown 且不改变参照
        expect(timelineStep(a, day('a', 10), 360)).toMatchObject({ kind: 'same', days: 0, exact: true, precision: 'day' })
    })

    it('timelineStep 纯函数与 Rust 一致：只到年 / 月的时间按范围比较（验收用例四组）', () => {
        const span = (id: string, start: number, end: number, precision: 'day' | 'month' | 'year') =>
            ({ id, range: { start, end }, precision, flashback: false })

        // 2025-01-01 = 20089、2025-01-31 = 20119、2025-02-01 = 20120、2025-12-31 = 20453、2026-01-01 = 20454
        const y2025 = span('y2025', 20089, 20453, 'year')
        const dec31 = span('dec31', 20453, 20453, 'day')
        const jan31 = span('jan31', 20119, 20119, 'day')
        const feb01 = span('feb01', 20120, 20120, 'day')
        const ny = span('ny', 20454, 20454, 'day')

        // 2025-12-31 → 2025 年：范围重叠，先后未定——不是「回退 391 天」
        expect(timelineStep(dec31, y2025, 360)).toMatchObject({ kind: 'undetermined', precision: 'year', days: null })

        // 2025-01-31 → 2025-02-01、2025-12-31 → 2026-01-01：各推进 1 天，不是 0 天
        expect(timelineStep(jan31, feb01, 360)).toMatchObject({ kind: 'forward', days: 1, exact: true })
        expect(timelineStep(dec31, ny, 360)).toMatchObject({ kind: 'forward', days: 1, exact: true })

        // 2025 年 → 2025 年：同一年，但不是同一时刻
        expect(timelineStep(y2025, { ...y2025, id: 'y2025b' }, 360)).toMatchObject({ kind: 'same', precision: 'year', exact: false, days: 0 })

        // 确定推进但有一端只到年：间隔只能说下限（2026-01-01 − 2025-12-31 = 1 天）
        expect(timelineStep(dec31, span('y2026', 20454, 20818, 'year'), 360)).toMatchObject({ kind: 'forward', days: 1, exact: false, large: false })
    })
})

describe('跨度文案（timeline.rs 文案函数的镜像）', () => {
    it('formatSpan：天数 / 月 / 年的进位与四舍五入一致', () => {
        expect(formatSpan(0)).toBe('0 天')
        expect(formatSpan(15)).toBe('15 天')
        expect(formatSpan(-15)).toBe('15 天')
        expect(formatSpan(29)).toBe('29 天')
        expect(formatSpan(30)).toBe('约 1 个月')
        expect(formatSpan(75)).toBe('约 3 个月')
        expect(formatSpan(-75)).toBe('约 3 个月')
        expect(formatSpan(359)).toBe('约 12 个月')
        expect(formatSpan(360)).toBe('约 1 年')
        expect(formatSpan(539)).toBe('约 1 年')
        expect(formatSpan(540)).toBe('约 2 年')
        expect(formatSpan(3600)).toBe('约 10 年')
    })

    it('formatSpanLower：向下取整，「至少」必须成立', () => {
        expect(formatSpanLower(0)).toBe('0 天')
        expect(formatSpanLower(29)).toBe('29 天')
        expect(formatSpanLower(59)).toBe('1 个月')
        expect(formatSpanLower(364)).toBe('12 个月')
        expect(formatSpanLower(365)).toBe('1 年')
        expect(formatSpanLower(-3347)).toBe('9 年')
        expect(formatSpanLower(730)).toBe('2 年')
    })

    it('gapLabel：精确值照实说，只能确定下限的说「至少」', () => {
        expect(gapLabel(14, true)).toBe('14 天')
        expect(gapLabel(-3347, false)).toBe('至少 9 年')
        expect(gapLabel(60, false)).toBe('至少 2 个月')
    })

    it('共同精度：到日是同一时间，只到月 / 年说同月 / 同年', () => {
        expect(sharedTimeLabel('day')).toBe('同一时间')
        expect(sharedTimeLabel('month')).toBe('同月')
        expect(sharedTimeLabel('year')).toBe('同年')
        expect(sharedTimeLabel(null)).toBe('同一时间')
        expect(sameTimePhrase('day')).toBe('同时发生')
        expect(sameTimePhrase('month')).toBe('发生在同月')
        expect(sameTimePhrase('year')).toBe('发生在同年')
    })
})

// ── 加载守卫与刷新时机 ──────────────────────────────────

describe('加载守卫', () => {
    it('切书后迟到的 timeline_overview 回执被丢弃', async() => {
        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const t = useTimelineStore()
        let release!: (v: unknown) => void
        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd === 'timeline_overview') return new Promise(resolve => { release = resolve })

            return Promise.reject(new Error(`unexpected: ${cmd}`))
        })

        ws.root = '/book'
        await nextTick() // 切书 watcher flush 完再发起，语义与生产一致
        const p = t.load()
        ws.root = '/book2' // 切书：清空并作废在途请求
        release(sample)
        await p

        expect(t.overview).toBeNull()
        expect(t.loading).toBe(false)
    })

    it('同书逆序返回：只采纳最新一次请求', async() => {
        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const t = useTimelineStore()
        let release!: (v: unknown) => void
        let first = true
        bridge.invoke.mockImplementation((cmd: string) => {
            if (cmd !== 'timeline_overview') return Promise.reject(new Error(`unexpected: ${cmd}`))
            if (first) {
                first = false

                return new Promise(resolve => { release = resolve })
            }

            return Promise.resolve(filterBook)
        })

        ws.root = '/book'
        await nextTick()
        const slow = t.load()
        const fast = t.load()
        await fast
        expect(t.overview?.bookTitle).toBe('筛')

        release(sample) // 旧请求的回执迟到
        await slow
        expect(t.overview?.bookTitle).toBe('筛')
    })

    it('加载失败保留旧数据并给出 error；重试成功后恢复', async() => {
        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const t = useTimelineStore()
        let failing = false
        bridge.invoke.mockImplementation(async(cmd: string) => {
            if (cmd !== 'timeline_overview') throw new Error(`unexpected: ${cmd}`)
            if (failing) throw new Error('磁盘坏了')

            return sample
        })

        ws.root = '/book'
        await nextTick()
        await t.load()
        expect(t.overview?.bookTitle).toBe('雨夜行')

        failing = true
        await t.load()
        expect(t.error).toBe('Error: 磁盘坏了')
        expect(t.overview?.bookTitle).toBe('雨夜行') // 旧数据原样保留
        expect(t.loading).toBe(false)

        failing = false
        await t.load()
        expect(t.error).toBe('')
        expect(t.overview?.bookTitle).toBe('雨夜行')
    })

    it('indexVersion 变化：打开时防抖重拉，未打开只标过期', async() => {
        vi.useFakeTimers()
        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const ui = useUiStore()
        const t = useTimelineStore()
        bridge.invoke.mockImplementation(async(cmd: string) => {
            if (cmd !== 'timeline_overview') throw new Error(`unexpected: ${cmd}`)

            return sample
        })
        ws.root = '/book'
        await nextTick()
        await t.load()
        expect(t.stale).toBe(false)

        // 视图未打开：只标过期，不发起请求
        bridge.invoke.mockClear()
        ws.indexVersion++
        await vi.advanceTimersByTimeAsync(300)
        expect(bridge.invoke).not.toHaveBeenCalled()
        expect(t.stale).toBe(true)

        // 打开视图：立即补拉（旧测试遗留的 store 也会应答同一共享开关，
        // 这里只断言「有请求」与自身状态，不锁死全局计数）
        ui.timelineOpen = true
        await vi.advanceTimersByTimeAsync(0)
        expect(bridge.invoke).toHaveBeenCalled()
        expect(t.stale).toBe(false)

        // 打开状态下索引变化：约 150ms 防抖后重拉，旧内容保留不闪空
        bridge.invoke.mockClear()
        ws.indexVersion++
        await vi.advanceTimersByTimeAsync(100)
        expect(bridge.invoke).not.toHaveBeenCalled()
        expect(t.overview).not.toBeNull()
        await vi.advanceTimersByTimeAsync(100)
        expect(bridge.invoke).toHaveBeenCalledTimes(1)
    })
})

// ── 动作 ────────────────────────────────────────────────

describe('enterScene', () => {
    function sceneDetail(id: string) {
        return {
            id,
            chapterId:    'ch_01',
            chapterTitle: '第一章',
            title:        null,
            pov:          null,
            mood:         null,
            function:     null,
            summary:      null,
            storyTime:    null,
            fragments:    [],
        }
    }

    it('切换成功落地后关闭时间线；本就是当前场景也关闭', async() => {
        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const ui = useUiStore()
        const t = useTimelineStore()
        bridge.invoke.mockImplementation(async(cmd: string, args: { sceneId?: string }) => {
            if (cmd === 'get_scene') return sceneDetail(args.sceneId ?? '')
            throw new Error(`unexpected: ${cmd}`)
        })
        ws.root = '/book'
        ui.timelineOpen = true

        await t.enterScene('s1')
        expect(ws.scene?.id).toBe('s1')
        expect(ui.timelineOpen).toBe(false)

        ui.timelineOpen = true
        await t.enterScene('s1') // 已在当前场景：读完落地 → 关
        expect(ui.timelineOpen).toBe(false)
    })

    it('切换被作废（挂起读取后被更新的导航取代）时留在时间线', async() => {
        vi.useFakeTimers()
        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const ui = useUiStore()
        const t = useTimelineStore()
        let release!: (v: unknown) => void
        bridge.invoke.mockImplementation(async(cmd: string, args: { sceneId?: string }) => {
            if (cmd !== 'get_scene') throw new Error(`unexpected: ${cmd}`)
            if (args.sceneId === 's2') return new Promise(resolve => { release = resolve })

            return sceneDetail(args.sceneId ?? '')
        })
        ws.root = '/book'
        await t.enterScene('s1')
        expect(ui.timelineOpen).toBe(false)

        ui.timelineOpen = true
        const pending = t.enterScene('s2') // get_scene(s2) 挂起
        await vi.advanceTimersByTimeAsync(0)
        await ws.selectScene('s3') // 后到的普通导航作废旧读
        release(sceneDetail('s2'))
        await pending

        expect(ws.scene?.id).toBe('s3')
        expect(ui.timelineOpen).toBe(true) // 失败留在时间线
    })
})

// ── 性能冒烟 ────────────────────────────────────────────

describe('性能冒烟（1000 场景）', () => {
    it('rows 与筛选计算在宽松上限内', async() => {
        const total = 1000
        const chapters = Array.from({ length: 100 }, (_, c) => ({ id: `ch_${String(c + 1).padStart(3, '0')}`, title: `第${c + 1}章`, volumeOrder: c < 50 ? 1 : 2 }))
        const entities = Array.from({ length: 20 }, (_, i) => ({ id: `c_${String(i).padStart(3, '0')}`, kind: 'character', displayName: `角色${i}` }))
        const scenes: TimelineSceneDto[] = []
        const story: TimelineOverviewDto['story'] = []
        for (let i = 0; i < total; i++) {
            const ordinal = 100000 + i * 7
            scenes.push(scene({
                id:           `sc_${String(i).padStart(4, '0')}`,
                readingIndex: i,
                chapterId:    chapters[Math.floor(i / 10)].id,
                chapterNo:    Math.floor(i / 10) + 1,
                sceneNo:      i % 10 + 1,
                title:        `第${i}个场景`,
                appears:      [entities[i % 20].id],
                time:         time({ kind: 'numeric', precision: 'day', ordinal, range: { start: 3600 + i, end: 3600 + i }, label: `${ordinal}`, year: ordinal }),
            }))
            story.push({ kind: 'dated', time: { ordinal, range: { start: 3600 + i, end: 3600 + i }, label: `${ordinal}`, precision: 'day' }, scenes: [i], gapDays: i === 0 ? null : 7, gapExact: true })
        }

        setActivePinia(createPinia())
        const ws = useWorkspaceStore()
        const t = useTimelineStore()
        bridge.invoke.mockImplementation(async(cmd: string) => {
            if (cmd !== 'timeline_overview') throw new Error(`unexpected: ${cmd}`)

            return { ...sample, chapters, entities, scenes, story, stats: { ...sample.stats, total } }
        })
        ws.root = '/book'
        await t.load()

        const t0 = Date.now()
        expect(t.totalCount).toBe(total)
        expect(t.rows).toHaveLength(total * 2) // 每场景一组一行 + 一卡一行

        t.character = 'c_005'
        t.keyword = '个场景'
        expect(t.visibleIndices).toHaveLength(50)
        const rows = t.rows
        expect(rows.length).toBeGreaterThan(50)
        expect(t.rows.every(r => r.kind !== 'card' || r.scene.appears.includes('c_005'))).toBe(true)
        const cost = Date.now() - t0
        expect(cost).toBeLessThan(1000) // 给足余量，避免机器抖动
    })
})

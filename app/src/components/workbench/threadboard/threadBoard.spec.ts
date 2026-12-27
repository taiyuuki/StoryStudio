// 伏笔追踪看板的展示逻辑 — 纯函数单测（node，无 DOM）
//
// 断言行为而不是实现细节：筛选只缩小列表且不改后端顺序、文案的四种相隔情形、
// 来源归纳的同种合并、七种互斥状态。样例数据一字不改，全部来自主管的验收样例。
import { describe, expect, it } from 'vitest'
import {
    ANCHOR_KIND_LABEL,
    EMPTY_FILTER,
    STATUS_LABEL,
    boardCounts,
    boardViewState,
    chapterOptionLabel,
    dormantTitle,
    filterThreads,
    gapText,
    hasReference,
    latestLine,
    locationText,
    observerLine,
    plannedText,
    referenceText,
    summarizeSources,
} from './threadBoard'
import {
    SAMPLE_AT_CHAPTER_30,
    SAMPLE_AT_SCENE_12,
    SAMPLE_EMPTY_BOOK,
    SAMPLE_NO_REFERENCE,
    SAMPLE_NO_THREADS,
    sampleThread,
} from './threadBoard.fixture'
import type { ThreadActivityDto } from '@/api/backend'

const AT12 = SAMPLE_AT_SCENE_12
const AT30 = SAMPLE_AT_CHAPTER_30
const NO_REF = SAMPLE_NO_REFERENCE

// ── 筛选 ──────────────────────────────────────────────────

describe('筛选：只缩小列表，不改顺序', () => {
    it('默认筛选保留全部线索，顺序与后端一致（沉寂者 t_yupei 在最前）', () => {
        const out = filterThreads(AT12.threads, { ...EMPTY_FILTER })
        expect(out).toHaveLength(AT12.threads.length)
        expect(out.map(t => t.id)).toEqual(AT12.threads.map(t => t.id))
        expect(out[0]!.id).toBe('t_yupei')
    })

    it('主支线：主线只留 isMain，支线只留非 main', () => {
        const main = filterThreads(AT12.threads, { ...EMPTY_FILTER, priority: 'main' })
        expect(main.every(t => t.isMain)).toBe(true)
        expect(main.map(t => t.id)).toContain('t_yupei')
        expect(main.map(t => t.id)).not.toContain('t_minor_19')

        const minor = filterThreads(AT12.threads, { ...EMPTY_FILTER, priority: 'minor' })
        expect(minor.every(t => !t.isMain)).toBe(true)
        expect(minor.map(t => t.id)).toContain('t_minor_19')
        expect(minor.map(t => t.id)).not.toContain('t_yupei')
    })

    it('状态：按后端给的原样状态值筛（已回收 / 弃用等）', () => {
        const resolved = filterThreads(AT12.threads, { ...EMPTY_FILTER, status: 'resolved' })
        expect(resolved.map(t => t.id)).toEqual(['t_resolved'])

        const planted = filterThreads(AT12.threads, { ...EMPTY_FILTER, status: 'planted' })
        expect(planted.map(t => t.id)).toContain('t_yupei')
        expect(planted.map(t => t.id)).not.toContain('t_planned')
    })

    it('只看沉寂：只留 dormant 为 true 的线索（第 12 章参照下只有 t_yupei）', () => {
        const out = filterThreads(AT12.threads, { ...EMPTY_FILTER, dormantOnly: true })
        expect(out.map(t => t.id)).toEqual(['t_yupei'])

        // 第 30 章参照下沉寂的更多：支线相隔 20 沉寂、19 不沉寂
        const at30 = filterThreads(AT30.threads, { ...EMPTY_FILTER, dormantOnly: true })
        expect(at30.map(t => t.id)).toContain('t_minor_20')
        expect(at30.map(t => t.id)).not.toContain('t_minor_19')
    })

    it('查找按标题与 ID 不区分大小写子串匹配', () => {

        // 按标题
        expect(filterThreads(AT12.threads, { ...EMPTY_FILTER, query: '玉佩' }).map(t => t.id))
            .toEqual(['t_yupei'])

        // 按 ID（大小写不敏感）
        expect(filterThreads(AT12.threads, { ...EMPTY_FILTER, query: 'YUPEI' }).map(t => t.id))
            .toEqual(['t_yupei'])

        // 同名线索：按标题查找两条都中；「旧信」也是「旧信的来客」的子串，一并命中
        expect(filterThreads(AT12.threads, { ...EMPTY_FILTER, query: '旧信' }).map(t => t.id)
            .sort())
            .toEqual(['t_dup_a', 't_dup_b', 't_letter'])
    })

    it('组合筛选与清空：条件是「与」，清空回到全量', () => {
        const combined = filterThreads(AT12.threads, { ...EMPTY_FILTER, priority: 'main', dormantOnly: true, query: '玉' })
        expect(combined.map(t => t.id)).toEqual(['t_yupei'])

        const none = filterThreads(AT12.threads, { ...EMPTY_FILTER, priority: 'minor', status: 'resolved' })
        expect(none).toEqual([])

        const cleared = filterThreads(AT12.threads, { ...EMPTY_FILTER })
        expect(cleared).toHaveLength(AT12.threads.length)
    })
})

// ── 文案 ──────────────────────────────────────────────────

describe('来源归纳（同种合并）', () => {
    it('叙事锚点按种类合并成锚点文案', () => {
        const planted = sampleThread(AT12, 't_yupei').latest!.sources
        expect(summarizeSources(planted)).toBe('埋设锚点')

        const resolved = sampleThread(AT12, 't_resolved').latest!.sources
        expect(summarizeSources(resolved)).toBe('回收锚点')
    })

    it('认知来源：角色带状态（林秀·已知），读者 / 作者直接用名字', () => {
        const lin = sampleThread(AT12, 't_letter').latest!.sources
        expect(summarizeSources(lin)).toBe('林秀·已知')

        const reader = sampleThread(AT12, 't_same_chapter').latest!.sources
        expect(summarizeSources(reader)).toBe('读者')

        const author = sampleThread(AT12, 't_future').latest!.sources
        expect(summarizeSources(author)).toBe('作者')
    })

    it('同一动里的多种来源用「、」连接，同种只出现一次', () => {
        const thread = sampleThread(AT12, 't_letter')
        const mixed: ThreadActivityDto['latest'] = {
            ...thread.latest!,
            sources: [
                ...thread.latest!.sources,
                { ...thread.anchors[0]!, scene: 'sc_09_2', chapterNo: 9 }, // 再来一条埋设锚点
            ],
        }
        expect(summarizeSources(mixed.sources)).toBe('林秀·已知、埋设锚点')
    })

    it('两个来源归纳成同一标签时只出现一次（重复埋设锚点 / 同观察者同状态）', () => {

        // 同一场景上登记了两条埋设锚点：归纳后只说一次「埋设锚点」
        const planted = sampleThread(AT12, 't_yupei').latest!.sources[0]!
        expect(summarizeSources([planted, { ...planted, observerKind: null }])).toBe('埋设锚点')

        // 同一观察者的同一认知记了两遍：只说一次「林秀·已知」
        const lin = sampleThread(AT12, 't_letter').latest!.sources[0]!
        expect(summarizeSources([lin, { ...lin }])).toBe('林秀·已知')
    })
})

describe('相隔文案的四种情形', () => {
    it('有参照：正常相隔 K 章（t_letter 3 章、t_yupei 10 章）', () => {
        expect(gapText(sampleThread(AT12, 't_letter'), true)).toBe('相隔 3 章')
        expect(latestLine(sampleThread(AT12, 't_yupei'), true)).toBe('最近动静在第 2 章 · 因埋设锚点 · 相隔 10 章')
    })

    it('最近动静在参照章之后（future 触点且不沉寂）：「在参照章之后」', () => {
        expect(gapText(sampleThread(AT12, 't_future'), true)).toBe('在参照章之后')
        expect(latestLine(sampleThread(AT12, 't_future'), true))
            .toBe('最近动静在第 35 章 · 因作者 · 在参照章之后')
    })

    it('没有参照章：「没有参照章，相隔无从谈起」', () => {
        expect(gapText(sampleThread(NO_REF, 't_yupei'), false)).toBe('没有参照章，相隔无从谈起')
        expect(latestLine(sampleThread(NO_REF, 't_letter'), false))
            .toBe('最近动静在第 9 章 · 因林秀·已知 · 没有参照章，相隔无从谈起')
    })

    it('触点定位不到 / 没有触点：两种失效与构想文案分开', () => {
        expect(latestLine(sampleThread(AT12, 't_dangling'), true)).toBe('触点都定位不到（失效引用）')
        expect(latestLine(sampleThread(AT12, 't_planned'), true)).toBe('还没有任何触点')
    })
})

describe('其余文案函数', () => {
    it('构想线索：计划卷埋设 vs 全书长线——是计划不是期限', () => {
        expect(plannedText(sampleThread(AT12, 't_planned'))).toBe('计划第 3 卷埋设')
        expect(plannedText({ ...sampleThread(AT12, 't_planned'), dueVolume: null })).toBe('全书长线')
    })

    it('状态与触点种类的中文标签', () => {
        expect(STATUS_LABEL.planted).toBe('已埋设')
        expect(STATUS_LABEL.resolved).toBe('已回收')
        expect(ANCHOR_KIND_LABEL.planted).toBe('埋设')
        expect(ANCHOR_KIND_LABEL.knowledge).toBe('认知')
    })

    it('位置文案：第 N 章 · 场景 k 场景标题', () => {
        const planted = sampleThread(AT12, 't_letter').anchors[0]!
        expect(locationText(planted)).toBe('第 2 章 · 场景 1 场景02-1')

        const knowledge = sampleThread(AT12, 't_letter').anchors[1]!
        expect(locationText(knowledge)).toBe('第 9 章 · 场景 2 场景09-2')
        expect(observerLine(knowledge)).toBe('林秀 · 知晓')
    })

    it('参照说明与章节下拉文案', () => {
        expect(hasReference(AT12.reference)).toBe(true)
        expect(referenceText(AT12.reference, AT12.chapters)).toBe('第 12 章 标题12')
        expect(referenceText(NO_REF.reference, NO_REF.chapters)).toBeNull()
        expect(chapterOptionLabel(AT12.chapters[11]!, 11)).toBe('第 12 章 标题12')
    })

    it('沉寂徽标的悬停说明带阈值', () => {
        expect(dormantTitle(sampleThread(AT12, 't_yupei'))).toBe('最近 10 章没有动静，超过该类线索的沉寂阈值 10 章')
    })
})

// ── 概览与状态 ────────────────────────────────────────────

describe('概览计数', () => {
    it('总数 / 沉寂 / 主支线全部来自后端标志', () => {
        expect(boardCounts(AT12)).toEqual({ total: 12, dormant: 1, main: 5, minor: 7 })
        expect(boardCounts(AT30).dormant).toBe(6)
        expect(boardCounts(SAMPLE_NO_THREADS)).toEqual({ total: 0, dormant: 0, main: 0, minor: 0 })
    })
})

describe('状态判定（七种互斥）', () => {
    it('overview 为 null：loading 与 error 互斥', () => {
        expect(boardViewState(null, true, '', 0)).toBe('loading')
        expect(boardViewState(null, false, '后端炸了', 0)).toBe('error')

        // 还没开始拉（ neither ）也归入 loading，不闪错误屏
        expect(boardViewState(null, false, '', 0)).toBe('loading')
    })

    it('有 overview 且出错：refresh-error（横幅不遮挡内容）', () => {
        expect(boardViewState(AT12, false, '刷新失败', AT12.threads.length)).toBe('refresh-error')
        expect(boardViewState(SAMPLE_NO_THREADS, false, '刷新失败', 0)).toBe('refresh-error')
    })

    it('空书 / 没有线索 / 无匹配 / 就绪 互斥且按此优先级', () => {
        expect(boardViewState(SAMPLE_EMPTY_BOOK, false, '', 0)).toBe('empty-book')
        expect(boardViewState(SAMPLE_NO_THREADS, false, '', 0)).toBe('no-data')
        expect(boardViewState(AT12, false, '', 0)).toBe('no-match')
        expect(boardViewState(AT12, false, '', 5)).toBe('ready')
    })
})

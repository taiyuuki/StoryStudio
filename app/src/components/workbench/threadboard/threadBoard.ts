// 伏笔追踪看板的展示逻辑 — 纯函数，不依赖 Vue / DOM
//
// 业务判断（状态、沉寂、排序、阈值）全部在后端 Rust 共享查询里算好，DTO 原样带来；
// 这里只做前端自己的三件事：筛选（只缩小列表，顺序沿用后端给的顺序）、文案拼装、
// 整屏状态判定。不自行推导线索状态、不自行算沉寂章数、不重新排序。
import type {
    BoardReferenceDto,
    ThreadActivityDto,
    ThreadAnchorDto,
    ThreadBoardOverviewDto,
    TimelineChapterDto,
} from '@/api/backend'

// ── 文案映射 ──────────────────────────────────────────────

/** 线索状态（与 Agent 的 get_threads 同一推导，前端只翻译不推导） */
export const STATUS_LABEL: Record<string, string> = {
    planned:   '构想',
    planted:   '已埋设',
    revealed:  '已揭示',
    resolved:  '已回收',
    abandoned: '弃用',
}

/** 触点种类：叙事锚点三种 + 认知变化 */
export const ANCHOR_KIND_LABEL: Record<string, string> = {
    planted:   '埋设',
    revealed:  '揭示',
    resolved:  '回收',
    knowledge: '认知',
}

/** 展开区认知行用的状态词（观察者 · 状态） */
export const KNOWLEDGE_STATE_LABEL: Record<string, string> = {
    known:     '知晓',
    suspected: '起疑',
    unknown:   '未知',
}

/** 摘要里认知来源用的状态词（「林秀·已知」的口语写法，与展开区的「知晓」区分开） */
const SHORT_STATE_LABEL: Record<string, string> = {
    known:     '已知',
    suspected: '起疑',
    unknown:   '未知',
}

// ── 筛选 ──────────────────────────────────────────────────

export interface ThreadFilter {

    /** 全部 / 主线 / 支线 */
    priority: 'all' | 'main' | 'minor'

    /** 全部或 STATUS_LABEL 里的某个状态值 */
    status: string

    /** 只看沉寂（沉寂与否是后端给的 dormant 标志，前端不再算） */
    dormantOnly: boolean

    /** 标题查找：按标题与 ID 不区分大小写子串匹配 */
    query: string
}

export const EMPTY_FILTER: ThreadFilter = {
    priority:    'all',
    status:      'all',
    dormantOnly: false,
    query:       '',
}

/** 筛选控件的选项（值与文案集中在这里，组件只搬运） */
export const threadFilterLabel: {
    priorityOptions: { value: ThreadFilter['priority'], label: string }[]
    statusOptions:   { value: string, label: string }[]
} = {
    priorityOptions: [
        { value: 'all', label: '全部' },
        { value: 'main', label: '主线' },
        { value: 'minor', label: '支线' },
    ],
    statusOptions: [
        { value: 'all', label: '全部' },
        { value: 'planned', label: '构想' },
        { value: 'planted', label: '已埋设' },
        { value: 'revealed', label: '已揭示' },
        { value: 'resolved', label: '已回收' },
        { value: 'abandoned', label: '弃用' },
    ],
}

/** 一条线索过不过当前筛选；只读判断，不动顺序 */
export function matchesFilter(thread: ThreadActivityDto, filter: ThreadFilter): boolean {
    if (filter.priority === 'main' && !thread.isMain) return false
    if (filter.priority === 'minor' && thread.isMain) return false
    if (filter.status !== 'all' && thread.status !== filter.status) return false
    if (filter.dormantOnly && !thread.dormant) return false

    const q = filter.query.trim().toLowerCase()
    if (q) {
        const hay = `${thread.title}\n${thread.id}`.toLowerCase()
        if (!hay.includes(q)) return false
    }

    return true
}

/** 筛选只缩小列表：命中者按原顺序原样返回（排序权在后端） */
export function filterThreads(threads: readonly ThreadActivityDto[], filter: ThreadFilter): ThreadActivityDto[] {
    return threads.filter(t => matchesFilter(t, filter))
}

/** 筛选是否不是默认值（决定「清空筛选」按钮要不要出现） */
export function isFilterActive(filter: ThreadFilter): boolean {
    return filter.priority !== 'all'
        || filter.status !== 'all'
        || filter.dormantOnly
        || filter.query.trim() !== ''
}

// ── 参照与章节 ────────────────────────────────────────────

/** 有没有参照章：没有参照时沉寂 / 相隔都无从谈起（reference.chapterNo 为 null） */
export function hasReference(reference: BoardReferenceDto): boolean {
    return reference.chapterNo !== null
}

/** 参照说明的章次文案：「第 12 章 标题12」；没有参照时 null */
export function referenceText(reference: BoardReferenceDto, chapters: readonly TimelineChapterDto[]): string | null {
    if (reference.chapterNo === null) return null
    const title = chapters.find(c => c.id === reference.chapterId)?.title ?? ''

    return `第 ${reference.chapterNo} 章 ${title}`
}

/** 章节下拉的选项文案（chapters 已是阅读序，下标 + 1 = 章号） */
export function chapterOptionLabel(chapter: TimelineChapterDto, index: number): string {
    return `第 ${index + 1} 章 ${chapter.title}`
}

// ── 卡片摘要 ──────────────────────────────────────────────

/** 认知来源的短名：读者 / 作者 / 全知直接用名字；角色与组织带状态（林秀·已知） */
function knowledgeSourceLabel(anchor: ThreadAnchorDto): string {
    const name = anchor.observerLabel ?? anchor.observerId ?? anchor.observerKind ?? '认知'
    const kind = anchor.observerKind
    if (kind === 'reader' || kind === 'author' || kind === 'omniscient') return name

    return `${name}·${SHORT_STATE_LABEL[anchor.state ?? ''] ?? anchor.state ?? '?'}`
}

/** 最近一动来源的归纳（同种合并，按 sources 原顺序去重） */
export function summarizeSources(sources: readonly ThreadAnchorDto[]): string {
    const parts: string[] = []
    const seen = new Set<string>()
    for (const a of sources) {
        let label: string
        if (a.kind === 'planted') label = '埋设锚点'
        else if (a.kind === 'revealed') label = '揭示锚点'
        else if (a.kind === 'resolved') label = '回收锚点'
        else label = knowledgeSourceLabel(a)
        if (seen.has(label)) continue
        seen.add(label)
        parts.push(label)
    }

    return parts.join('、')
}

/** 相隔文案的四种情形：
 *  1. 没有任何触点（构想）→「还没有任何触点」；
 *  2. 有触点但全定位不到 →「触点都定位不到（失效引用）」；
 *  3. 没有参照章 →「没有参照章，相隔无从谈起」；
 *  4. 有参照：最近动静在参照章之后（future 触点且不沉寂）→「在参照章之后」，否则「相隔 K 章」 */
export function gapText(thread: ThreadActivityDto, hasRef: boolean): string {
    if (!thread.latest) {
        return thread.anchors.length === 0 ? '还没有任何触点' : '触点都定位不到（失效引用）'
    }
    if (!hasRef) return '没有参照章，相隔无从谈起'
    if (thread.dormantChapters === 0 && thread.latest.sources.some(a => a.future)) return '在参照章之后'

    return `相隔 ${thread.dormantChapters ?? 0} 章`
}

/** 卡片的一行摘要：最近动静在第 N 章 · 因<来源> · <相隔>；没有最近一动时只说原因 */
export function latestLine(thread: ThreadActivityDto, hasRef: boolean): string {
    if (!thread.latest) return gapText(thread, hasRef)

    return `最近动静在第 ${thread.latest.chapterNo} 章 · 因${summarizeSources(thread.latest.sources)} · ${gapText(thread, hasRef)}`
}

/** 构想线索的埋设计划——明确是「计划埋设的卷」，不是回收期限 */
export function plannedText(thread: ThreadActivityDto): string {
    return thread.dueVolume === null ? '全书长线' : `计划第 ${thread.dueVolume} 卷埋设`
}

/** 沉寂徽标悬停说明（数字全部来自后端的 dormantChapters / threshold） */
export function dormantTitle(thread: ThreadActivityDto): string {
    return `最近 ${thread.dormantChapters} 章没有动静，超过该类线索的沉寂阈值 ${thread.threshold} 章`
}

// ── 触点行 ────────────────────────────────────────────────

/** 定位到的触点的位置文案：「第 N 章 · 场景 k 场景标题」；定位不到时组件改显原 ID */
export function locationText(anchor: ThreadAnchorDto): string {
    const scene = anchor.sceneTitle ? `场景 ${anchor.sceneNo} ${anchor.sceneTitle}` : `场景 ${anchor.sceneNo ?? '?'}`
    const chapter = anchor.chapterNo === null ? '章次未知' : `第 ${anchor.chapterNo} 章`

    return `${chapter} · ${scene}`
}

/** 展开区认知行的观察者文案：「林秀 · 知晓」；名字缺了就退回 ID / 种类 */
export function observerLine(anchor: ThreadAnchorDto): string {
    const name = anchor.observerLabel ?? anchor.observerId ?? anchor.observerKind ?? '观察者'
    const state = KNOWLEDGE_STATE_LABEL[anchor.state ?? ''] ?? anchor.state ?? '?'

    return `${name} · ${state}`
}

// ── 概览与状态 ────────────────────────────────────────────

export interface BoardCounts {

    /** 全部线索数 */
    total: number

    /** 后端判定的沉寂数 */
    dormant: number
    main:    number
    minor:   number
}

/** 概览一行的四个数：只数后端给的标志，不推导 */
export function boardCounts(overview: ThreadBoardOverviewDto): BoardCounts {
    return {
        total:   overview.threads.length,
        dormant: overview.threads.filter(t => t.dormant).length,
        main:    overview.threads.filter(t => t.isMain).length,
        minor:   overview.threads.filter(t => !t.isMain).length,
    }
}

/** 看板整体状态，七种互斥；data-state 标在根元素上便于测试。
 *  refresh-error 表示「有旧数据但刷新失败」：横幅常驻在内容上方，不遮挡主体。 */
export type BoardViewState = 'empty-book' | 'error' | 'loading' | 'no-data' | 'no-match' | 'ready' | 'refresh-error'

export function boardViewState(
    overview: ThreadBoardOverviewDto | null,
    loading: boolean,
    error: string,
    matchedCount: number,
): BoardViewState {
    if (!overview) return loading || !error ? 'loading' : 'error'
    if (error) return 'refresh-error'
    if (overview.chapters.length === 0) return 'empty-book'
    if (overview.threads.length === 0) return 'no-data'
    if (matchedCount === 0) return 'no-match'

    return 'ready'
}

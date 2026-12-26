// 叙事结构视图的派生逻辑 — 纯函数，不依赖 Vue / DOM
//
// 输入是现成的 TimelineOverviewDto 加父组件给的两个筛选结果：
// visibleIndices（筛选命中的场景 readingIndex）与 chapterIds（按卷 / 章筛选后
// 仍要显示的章节）。这里只做如实搬运与计数：
// - 不凭关键词给叙事功能分类、打标签，也不评价节奏；作者填的 function
//   原文逐字保留，只判断「填了 / 没填」；
// - 场景一律按阅读顺序（scenes 数组下标）排，不看故事时间；
// - 一次线性扫描：先按 chapters 建章节头，再扫一遍 scenes 归到各章，
//   不为每章 / 每个场景重扫全书。
import type { TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

/** 收起时功能文本最多露出的行数；更多的要展开看全文（只是视觉截断，数据不动） */
export const CLAMP_LINES = 3

export type NarrativeChapterState = 'empty' | 'filtered' | 'visible'

/** 整屏空态的三个原因，顺序即判断顺序 */
export type NarrativeEmptyState = 'all-filled' | 'no-match' | 'no-scenes'

export interface NarrativeScene {
    id:        string
    chapterId: string

    /** 虚拟列表行键 */
    key:          string
    readingIndex: number

    /** 章内第几场（索引给的 1 起序号；筛选不会让它变号） */
    sceneNo: number

    /** 展示标题：没有标题时是「未命名场景」 */
    title: string

    /** 作者填写的叙事功能原文；未填时为空串 */
    func:   string
    filled: boolean

    /** 原文里的显式行数（按换行计） */
    lines: number

    /** 连自动折行一起估的行数（行高估算用；渲染后以实测为准） */
    textLines: number
}

export interface NarrativeChapter {
    id:  string
    key: string

    /** 阅读序章号（chapters 下标 + 1） */
    no:         number
    title:      string
    volumeName: string | null
    state:      NarrativeChapterState

    /** 本章全部场景数（含被筛掉的） */
    sceneCount: number

    /** 可见场景里的已填 / 未填数（不受「只看未填」影响） */
    filled: number
    blank:  number

    /** 列出的场景（阅读序；「只看未填」时只含未填的） */
    scenes: NarrativeScene[]
}

export interface NarrativeTotals {

    /** 至少有一个可见场景的章数 */
    visibleChapters: number

    /** 列出的章节头数（含空章与场景全被筛掉的章） */
    listedChapters: number

    /** 场景全被筛掉的章数（「只看未填」的空态要交代这个原因） */
    filteredChapters: number
    scenes:           number
    filled:           number
    blank:            number
}

export interface NarrativeStructure {
    chapters: NarrativeChapter[]
    totals:   NarrativeTotals
}

export interface NarrativeOptions {

    /** 只列出未填的场景；章节头与计数照旧 */
    onlyBlank?: boolean
}

/** 叙事功能算不算「已填」：null、空串、纯空白（空格 / 制表 / 换行）都算没填，
 *  其余任何内容——包括自定义写法——都算已填。只看有没有字，不看写了什么 */
export function hasNarrativeFunction(fn: string | null | undefined): fn is string {
    return typeof fn === 'string' && fn.trim() !== ''
}

/** 场景没有标题时的占位 */
export const UNTITLED_SCENE = '未命名场景'

/** 场景标题的展示值（空白标题也算没有） */
export function sceneTitle(title: string | null | undefined): string {
    return title?.trim() ? title : UNTITLED_SCENE
}

/**
 * 派生叙事结构：章节头按 overview.chapters 的阅读顺序，只保留 chapterIds 里的章
 * （chapterIds 里不存在的 ID 忽略）；场景归到所属章，按 readingIndex 升序，
 * 只收 visibleIndices 命中的（越界下标忽略）。
 *
 * 复杂度 O(章数 + 命中数 + 场景数)：scenes 恰好扫一遍。
 */
export function deriveNarrativeStructure(
    overview: TimelineOverviewDto,
    visibleIndices: readonly number[],
    chapterIds: readonly string[],
    options: NarrativeOptions = {},
): NarrativeStructure {
    const onlyBlank = options.onlyBlank === true
    const { chapters, scenes } = overview
    const wanted = new Set(chapterIds)
    const volName = new Map(overview.volumes.map(v => [v.order, v.name]))

    const out: NarrativeChapter[] = []
    const byId = new Map<string, NarrativeChapter>()
    chapters.forEach((c, i) => {
        if (!wanted.has(c.id)) return
        const chapter: NarrativeChapter = {
            id:          c.id,
            key:         `ch:${c.id}`,
            no:          i + 1,
            title:       c.title ?? '',
            volumeName:  c.volumeOrder === 0 ? null : volName.get(c.volumeOrder) ?? null,
            state:       'empty',
            sceneCount:  0,
            filled:      0,
            blank:       0,
            scenes:      [],
        }
        byId.set(c.id, chapter)
        out.push(chapter)
    })

    // 命中集合：去重并丢掉越界下标，之后每个场景只查一次
    const visible = new Set<number>()
    for (const i of visibleIndices) {
        if (Number.isInteger(i) && i >= 0 && i < scenes.length) visible.add(i)
    }

    for (let i = 0; i < scenes.length; i++) {
        const s = scenes[i]
        const chapter = byId.get(s.chapterId)

        // 不显示的章（或章节表里没有的章）：不归入、不计数
        if (!chapter) continue
        chapter.sceneCount++
        if (!visible.has(i)) continue

        const scene = toNarrativeScene(s, i)
        if (scene.filled) chapter.filled++
        else chapter.blank++
        if (onlyBlank && scene.filled) continue
        chapter.scenes.push(scene)
    }

    const totals: NarrativeTotals = {
        visibleChapters:  0,
        listedChapters:   out.length,
        filteredChapters: 0,
        scenes:           0,
        filled:           0,
        blank:            0,
    }
    for (const chapter of out) {
        totals.filled += chapter.filled
        totals.blank += chapter.blank
        if (chapter.sceneCount === 0) chapter.state = 'empty'
        else if (chapter.filled + chapter.blank === 0) {

            // 章里有场景，但一个都没被筛选命中
            chapter.state = 'filtered'
            totals.filteredChapters++
        }
        else {
            chapter.state = 'visible'
            totals.visibleChapters++
            totals.scenes += chapter.filled + chapter.blank
        }
    }

    return { chapters: out, totals }
}

function toNarrativeScene(s: TimelineSceneDto, index: number): NarrativeScene {
    const raw = s.function
    const filled = hasNarrativeFunction(raw)
    const func = filled ? raw : ''

    return {
        id:           s.id,
        chapterId:    s.chapterId,
        key:          `sc:${s.id}`,
        readingIndex: index,
        sceneNo:      s.sceneNo,
        title:        sceneTitle(s.title),
        func,
        filled,
        lines:        filled ? countLines(func) : 0,
        textLines:    filled ? estimateTextLines(func) : 0,
    }
}

/** 三种断行方式都算一个换行（与 CSS 保留换行的规则一致） */
const LINE_BREAK = /\r\n|\r|\n/

/** 显式行数：按换行符计 */
export function countLines(text: string): number {
    return text.split(LINE_BREAK).length
}

// ── 行数估算（只在行渲染之前用；渲染后行高以实测为准） ──────────
// 正文 12.5px；行宽按较窄的窗口留量（约 500px）
const LINE_EM = 40

/** 连自动折行一起估的行数：CJK / 全角按 1em、拉丁与半角按 0.55em 累加宽度 */
export function estimateTextLines(text: string): number {
    let total = 0
    for (const line of text.split(LINE_BREAK)) {
        let width = 0
        for (const ch of line) width += charEm(ch.codePointAt(0) ?? 0)
        total += Math.max(1, Math.ceil(width / LINE_EM))
    }

    return total
}

function charEm(cp: number): number {

    // 0x2E80 起是 CJK 部首、假名、汉字、谚文、全角标点
    return cp >= 0x2E80 ? 1 : 0.55
}

// ── 虚拟列表的行 ────────────────────────────────────────────
export type NarrativeRow
    = | { kind: 'chapter'; key: string; chapter: NarrativeChapter }
        | { kind: 'scene'; key: string; chapter: NarrativeChapter; scene: NarrativeScene }

/** 章节头一行 + 它的场景各一行，摊平给虚拟列表 */
export function narrativeRows(structure: NarrativeStructure): NarrativeRow[] {
    const rows: NarrativeRow[] = []
    for (const chapter of structure.chapters) {
        rows.push({ kind: 'chapter', key: chapter.key, chapter })
        for (const scene of chapter.scenes) rows.push({ kind: 'scene', key: scene.key, chapter, scene })
    }

    return rows
}

// ── 行高估算（实测优先；这里只给还没渲染过的行一个差不多的数） ──────
const LINE_H = 21.25 // 12.5px × 1.7
const CHAPTER_HEAD_H = 40 // 章节头一行 + 上下留白
const NOTE_H = 21 // 章节头下的状态说明
const SCENE_BASE_H = 36 // 场景行：上下内边距 + 标题行
const TOGGLE_H = 26 // 展开 / 收起按钮一行
const MAX_ROW_H = 40000

export interface NarrativeRowState {

    /** 长文是否展开着 */
    expanded: boolean

    /** 实测确认收起时会被截断（会多出一个「展开」按钮） */
    toggleable: boolean
}

export function estimateRowHeight(row: NarrativeRow, state: NarrativeRowState): number {
    if (row.kind === 'chapter') return CHAPTER_HEAD_H + (row.chapter.scenes.length === 0 ? NOTE_H : 0)

    const { scene } = row
    if (!scene.filled) return SCENE_BASE_H

    const lines = state.expanded ? scene.textLines : Math.min(scene.textLines, CLAMP_LINES)
    const toggle = state.expanded || state.toggleable || scene.lines > CLAMP_LINES

    return Math.min(MAX_ROW_H, SCENE_BASE_H + lines * LINE_H + (toggle ? TOGGLE_H : 0))
}

// ── 文案 ────────────────────────────────────────────────────
const CIRCLED = '①②③④⑤⑥⑦⑧⑨⑩⑪⑫⑬⑭⑮⑯⑰⑱⑲⑳'

/** 章内序号：1—20 用带圈数字（各字体都有），再多改用「21.」 */
export function sceneOrdinal(no: number): string {
    if (!Number.isInteger(no) || no < 1) return ''

    return no <= CIRCLED.length ? CIRCLED[no - 1] : `${no}.`
}

/** 章节头下的说明：空章 / 场景全被筛掉 / 可见场景都已填写；有场景列出时没有 */
export function chapterNote(chapter: NarrativeChapter): string | null {
    if (chapter.state === 'empty') return '空章（本章还没有场景）'
    if (chapter.state === 'filtered') return `本章场景都被筛掉了（共 ${chapter.sceneCount} 个）`
    if (chapter.scenes.length === 0) return '本章可见场景都已填写叙事功能'

    return null
}

/** 整屏空态的原因；能列出东西时为 null */
export function narrativeEmptyState(
    overview: Pick<TimelineOverviewDto, 'scenes'>,
    structure: NarrativeStructure,
    onlyBlank: boolean,
): NarrativeEmptyState | null {
    if (overview.scenes.length === 0) return 'no-scenes'

    const { totals } = structure
    if (totals.scenes === 0) return 'no-match'
    if (onlyBlank && totals.blank === 0) return 'all-filled'

    return null
}

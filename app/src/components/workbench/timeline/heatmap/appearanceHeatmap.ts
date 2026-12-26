// 角色出场热度图 — 统计（纯函数，不依赖 Vue / DOM）
//
// 回答「某个角色在哪几章有确认出场、连续哪些章没有记录」。数据全部来自现成的
// TimelineOverviewDto 索引：格子数字 = 该角色在本章「确认出场」的不同场景数，
// 只认片段头里的出场锚点（appears）里的角色实体；单独的 POV / 提及 / 间接指代
// 与地点、道具、组织都不计入。
//
// 索引只读片段头、不读正文，所以 0 的意思是「没有出场记录」，不是「角色没出场」；
// 空章与「场景全被筛掉」的章连可统计的场景都没有，必须和 0 分开（格子为 null）。
//
// 一趟线性扫描成表：顺序遍历 overview.scenes，顺手收齐每章有没有场景、全书有没有
// 角色锚点、命中场景按（章，角色）归档的场景列表。之后每个格子都是 O(1) 取数，
// 不会为了填某个格子再扫一遍全书。
import type { TimelineChapterDto, TimelineEntityDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

/** 章节列的状态——empty / filtered 的列没有可统计的场景，格子不能显示成 0 */
export type HeatmapColumnState = 'empty' | 'filtered' | 'visible'

/** 一行 = 一个角色实体（按 ID 聚合） */
export interface HeatmapRow {
    entity: TimelineEntityDto

    /** 行标签：显示名；重名时带区分后缀 */
    label: string

    /** 重名区分后缀（symbol 或 ID）；名字唯一时为空串 */
    disambig: string
}

/** 一列 = 一章 */
export interface HeatmapColumn {
    chapter: TimelineChapterDto

    /** 全书阅读序号（overview.chapters 下标 + 1） */
    no:    number
    state: HeatmapColumnState

    /** 这一章被 visibleIndices 命中的场景数（empty / filtered 为 0） */
    sceneCount: number
}

export interface HeatmapCell {

    /** 该角色在本章确认出场的不同场景数 */
    count: number

    /** 命中的场景，阅读序；同一场景里的重复锚点只留一份 */
    scenes: readonly TimelineSceneDto[]
}

export interface AppearanceHeatmap {
    rows:    HeatmapRow[]
    columns: HeatmapColumn[]

    /** 行优先的一维表：cells[row * columns.length + col]；empty / filtered 列为 null */
    cells: (HeatmapCell | null)[]

    /** visibleIndices 里有效的不同场景数（越界下标不计） */
    visibleSceneCount: number

    /** 全书是否有任何角色出场锚点——不受筛选与章节范围影响，空态说明靠它 */
    bookHasAppearance: boolean

    /** 表里是否有任何出场记录（至少一个格子 count > 0） */
    hasAppearance: boolean
}

/** 无数据记号：空章 / 场景全被筛掉的列 */
export const NO_DATA_MARK = '—'

/** 没有显示名的角色在行首显示成这个 */
export const UNNAMED_CHARACTER = '（未命名角色）'

const NO_SCENES: readonly TimelineSceneDto[] = []

/** 共用的「0」格子：只读，省掉数万个一模一样的对象 */
const NO_RECORD: HeatmapCell = { count: 0, scenes: NO_SCENES }

function compareText(a: string, b: string): number {
    return a < b ? -1 : a > b ? 1 : 0
}

/** 显示名按中文locale 排序，同名再按 ID——顺序只由数据决定，不随输入顺序抖动 */
function compareEntity(a: TimelineEntityDto, b: TimelineEntityDto): number {
    return a.displayName.localeCompare(b.displayName, 'zh') || compareText(a.id, b.id)
}

/** 给同名的一组行补区分后缀：组内 symbol 各不相同就显示 symbol，否则退回实体 ID（一定唯一） */
function disambiguate(rows: HeatmapRow[], from: number, to: number): void {
    const symbols = rows.slice(from, to).map(r => r.entity.symbol?.trim() ?? '')
    const usable = symbols.every(s => s !== '') && new Set(symbols).size === symbols.length
    for (let i = from; i < to; i++) {
        const suffix = usable ? symbols[i - from] : rows[i].entity.id
        rows[i].disambig = suffix
        rows[i].label = `${rows[i].entity.displayName}（${suffix}）`
    }
}

/**
 * 建表：行 = 全部角色实体（哪怕全书没有出场记录也保留，否则「连续哪些章没有记录」看不出来），
 * 列 = chapterIds 里的章（按 overview.chapters 的阅读序），格子 = 命中场景里确认出场的不同场景数。
 *
 * - visibleIndices 只统计命中的场景；越界下标忽略，重复下标只算一次
 * - chapterIds 里不存在于 overview.chapters 的 ID 忽略
 * - 同一场景 appears 里的重复锚点只计一次（不假设后端已去重）
 */
export function buildAppearanceHeatmap(
    overview: TimelineOverviewDto,
    visibleIndices: readonly number[],
    chapterIds: readonly string[],
): AppearanceHeatmap {
    const scenes = overview.scenes

    // ── 列：只留 chapterIds 里的章，顺序跟随阅读序 ──────────────
    const wanted = new Set(chapterIds)
    const columns: HeatmapColumn[] = []
    const colOf = new Map<string, number>()
    overview.chapters.forEach((chapter, i) => {
        if (!wanted.has(chapter.id)) return
        colOf.set(chapter.id, columns.length)
        columns.push({ chapter, no: i + 1, state: 'empty', sceneCount: 0 })
    })

    // ── 行：全部角色实体，按 ID 聚合后排序；同名行补区分后缀 ──────
    const byId = new Map<string, TimelineEntityDto>()
    for (const e of overview.entities) {
        if (e.kind === 'character' && !byId.has(e.id)) byId.set(e.id, e)
    }
    const rows: HeatmapRow[] = [...byId.values()]
        .sort(compareEntity)
        .map(entity => ({
            entity,
            label:    entity.displayName.trim() || UNNAMED_CHARACTER,
            disambig: '',
        }))
    for (let i = 0; i < rows.length;) {
        let j = i + 1
        while (j < rows.length && rows[j].entity.displayName === rows[i].entity.displayName) j++
        if (j - i > 1) disambiguate(rows, i, j)
        i = j
    }
    const rowOf = new Map(rows.map((r, i) => [r.entity.id, i]))

    // ── 命中场景：有效下标去重后按阅读序访问 ────────────────────
    const visible = new Set<number>()
    for (const idx of visibleIndices) {
        if (Number.isInteger(idx) && idx >= 0 && idx < scenes.length) visible.add(idx)
    }

    // 查找表：列下标 → （行下标 → 场景[]）。场景按阅读序进来，各角色的列表天然有序
    const hits: (Map<number, TimelineSceneDto[]> | undefined)[] = new Array(columns.length)
    let bookHasAppearance = false

    // ── 一趟扫描全书场景 ────────────────────────────────────────
    for (let i = 0; i < scenes.length; i++) {
        const scene = scenes[i]
        const col = colOf.get(scene.chapterId)
        if (!visible.has(i)) {

            // 有场景、只是没被筛中：空章变 filtered。顺带记下全书是否有角色锚点
            // （只对还没确认过的场景看 appears，看过一次就不再碰）
            if (col !== undefined && columns[col].state === 'empty') columns[col].state = 'filtered'
            if (!bookHasAppearance) {
                for (const id of scene.appears) {
                    if (byId.has(id)) {
                        bookHasAppearance = true
                        break
                    }
                }
            }
            continue
        }
        if (col === undefined) continue
        columns[col].state = 'visible'
        columns[col].sceneCount++

        // 同一场景里的重复锚点只计一次
        const seen = new Set<string>()
        for (const id of scene.appears) {
            if (!byId.has(id) || seen.has(id)) continue
            seen.add(id)
            bookHasAppearance = true
            const row = rowOf.get(id)!
            let byEntity = hits[col]
            if (!byEntity) byEntity = hits[col] = new Map()
            const list = byEntity.get(row)
            if (list) list.push(scene)
            else byEntity.set(row, [scene])
        }
    }

    // ── 摊平成行优先的一维表 ────────────────────────────────────
    const width = columns.length
    const cells: (HeatmapCell | null)[] = new Array(rows.length * width).fill(null)
    let hasAppearance = false
    columns.forEach((column, col) => {
        if (column.state !== 'visible') return
        const byEntity = hits[col]
        for (let row = 0; row < rows.length; row++) {
            const list = byEntity?.get(row)
            if (!list) {
                cells[row * width + col] = NO_RECORD
                continue
            }
            cells[row * width + col] = { count: list.length, scenes: list }
            hasAppearance = true
        }
    })

    return {
        rows,
        columns,
        cells,
        visibleSceneCount: visible.size,
        bookHasAppearance,
        hasAppearance,
    }
}

/** 取某个格子；下标越界、或该列没有可统计的场景时为 null */
export function heatmapCell(heat: AppearanceHeatmap, row: number, col: number): HeatmapCell | null {
    if (row < 0 || row >= heat.rows.length || col < 0 || col >= heat.columns.length) return null

    return heat.cells[row * heat.columns.length + col]
}

/** 查找词归一：去首尾空白、不区分大小写 */
export function normalizeQuery(query: string): string {
    return query.trim().toLowerCase()
}

/** 角色查找：按显示名 / ID / symbol 不区分大小写做子串匹配，返回命中的行下标（保持行序） */
export function filterHeatmapRows(rows: readonly HeatmapRow[], query: string): number[] {
    const needle = normalizeQuery(query)
    const out: number[] = []
    for (let i = 0; i < rows.length; i++) {
        if (needle) {
            const { displayName, id, symbol } = rows[i].entity
            const haystack = `${displayName}\n${id}\n${symbol ?? ''}\n${rows[i].disambig}`.toLowerCase()
            if (!haystack.includes(needle)) continue
        }
        out.push(i)
    }

    return out
}

/** 热度分档（0 = 没有记录）：1 / 2–3 / 4–6 / 7 及以上。数字始终显示，深浅只是辅助 */
export function heatLevel(count: number): 0 | 1 | 2 | 3 | 4 {
    if (count <= 0) return 0
    if (count === 1) return 1
    if (count <= 3) return 2
    if (count <= 6) return 3

    return 4
}

/** 「第3章」；有标题时带上：「第3章 雨夜」 */
export function chapterLabel(column: HeatmapColumn): string {
    const title = column.chapter.title.trim()

    return title ? `第${column.no}章 ${title}` : `第${column.no}章`
}

/** 格子的人话说明（title 与 aria-label 共用）。无数据格说明的是这一列的原因，不是角色的记录 */
export function cellTitle(row: HeatmapRow, column: HeatmapColumn, cell: HeatmapCell | null): string {
    const where = chapterLabel(column)
    if (!cell) return column.state === 'empty' ? `${where} · 空章` : `${where} · 本章场景都被筛掉了`
    if (cell.count > 0) return `${row.label} · ${where} · 确认出场 ${cell.count} 个场景`

    return `${row.label} · ${where} · 没有出场记录`
}

/** 列头的完整说明（title 与 aria-label 共用） */
export function columnTitle(column: HeatmapColumn): string {
    const where = chapterLabel(column)
    if (column.state === 'empty') return `${where} · 空章：本章还没有场景`
    if (column.state === 'filtered') return `${where} · 无匹配：本章场景都被筛掉了`

    return `${where} · 命中 ${column.sceneCount} 个场景`
}

/** 列头第二行的短字：有命中场景时显示章节标题，否则显示无数据的原因 */
export function columnBadge(column: HeatmapColumn): string {
    if (column.state === 'empty') return '空章'
    if (column.state === 'filtered') return '无匹配'

    return column.chapter.title.trim()
}

/** 场景显示标题：没填标题的场景不显示成空白 */
export function sceneTitle(scene: TimelineSceneDto): string {
    return scene.title?.trim() || '未命名场景'
}

/** 场景在书里的位置：「第2章 · 第3场」 */
export function scenePlace(scene: TimelineSceneDto): string {
    return `第${scene.chapterNo}章 · 第${scene.sceneNo}场`
}

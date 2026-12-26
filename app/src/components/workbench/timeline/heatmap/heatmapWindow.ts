// 角色出场热度图 — 窗口化与键盘漫游（纯函数，不依赖 Vue / DOM）
//
// 上千场景 × 数百章 × 上百角色时格子总数可达数万，不能一次全渲染。行、列各按
// 滚动位置开一个「视口 + 两侧 overscan」的窗口，只渲染窗口里的格子；窗口是
// 滚动偏移 / 视口尺寸的纯函数，组件只负责把滚动位置喂进来、把总尺寸撑满。
//
// 尺寸常量只在这里定义一处：组件用它们算位置，同时以 CSS 变量下发给样式，
// 两边不会各写一份、改一处漏一处。
//
// 坐标约定：某个轴上，滚动偏移为 scroll、视口长 viewport，视口前沿有长 sticky 的
// 粘性占位（竖向是表头，横向是角色名列）。可见区是 [scroll + sticky, scroll + viewport)，
// 条目 i 占 [i × itemSize, (i + 1) × itemSize)。

/** 数据行高 */
export const HEATMAP_ROW_H = 30

/** 表头高（sticky top） */
export const HEATMAP_HEADER_H = 46

/** 角色名列宽（sticky left） */
export const HEATMAP_LABEL_W = 160

/** 章节列宽 */
export const HEATMAP_COL_W = 64

/** 窗口两侧各多渲染的行 / 列数：滚轮一档不至于立刻露出空白 */
export const HEATMAP_OVERSCAN = 4

/** 拿不到布局尺寸时（SSR、挂载前）按这个视口开窗，保证首屏有数据可看 */
export const HEATMAP_FALLBACK_WIDTH = 1280
export const HEATMAP_FALLBACK_HEIGHT = 720

/** 下标窗口 [start, end)：start 含、end 不含，已夹到 [0, itemCount] */
export interface IndexWindow {
    start: number
    end:   number
}

/**
 * 一维窗口：与可见区相交的条目，两侧各多留 overscan 个。
 *
 * - itemCount 为 0 → 空窗口
 * - 视口长未知（≤ 0 或非有限数）→ 以可见区前沿那一项为锚点，只留两侧 overscan
 * - 偏移已经越过末尾（数据刚变少、滚动位置还没跟上）→ 空窗口，由调用方夹回范围内
 */
export function windowRange(
    viewStart: number,
    viewSize: number,
    itemSize: number,
    itemCount: number,
    overscan: number,
): IndexWindow {
    if (itemCount <= 0) return { start: 0, end: 0 }

    // 条目尺寸非法时宁可全量渲染，也不能除零算出 NaN 的窗口把表清空
    if (!(itemSize > 0)) return { start: 0, end: itemCount }

    const from = Number.isFinite(viewStart) ? viewStart : 0

    // first：可见区前沿（可能只露半截）的那一项，至少是 0——sticky 占位会把起点推到 0 之前
    const first = Math.max(0, Math.floor(from / itemSize))

    // last：可见区之后的第一项，至少是 first + 1（视口比 sticky 占位还窄、或视口尺寸未知时，
    // 可见区里一项都放不下，这时以 first 为锚点只留两侧 overscan）
    const last = Math.max(first + 1, Number.isFinite(viewSize) && viewSize > 0
        ? Math.ceil((from + viewSize) / itemSize)
        : first + 1)
    const pad = Number.isFinite(overscan) ? Math.max(0, Math.floor(overscan)) : 0
    const end = Math.min(itemCount, last + pad)

    return { start: Math.min(Math.max(0, first - pad), end), end }
}

/** 行窗口：可见区从表头下沿开始 */
export function rowWindow(
    scrollTop: number,
    viewportHeight: number,
    rowCount: number,
    overscan: number = HEATMAP_OVERSCAN,
): IndexWindow {
    return windowRange(scrollTop + HEATMAP_HEADER_H, viewportHeight - HEATMAP_HEADER_H, HEATMAP_ROW_H, rowCount, overscan)
}

/** 列窗口：可见区从角色名列右沿开始 */
export function columnWindow(
    scrollLeft: number,
    viewportWidth: number,
    colCount: number,
    overscan: number = HEATMAP_OVERSCAN,
): IndexWindow {
    return windowRange(scrollLeft - HEATMAP_LABEL_W, viewportWidth - HEATMAP_LABEL_W, HEATMAP_COL_W, colCount, overscan)
}

/** 这个轴最多能滚到哪：内容总长 + 粘性占位 - 视口长，不小于 0 */
export function maxScrollOffset(contentSize: number, sticky: number, viewport: number): number {
    return Math.max(0, sticky + contentSize - viewport)
}

/** 把滚动偏移夹进 [0, maxScrollOffset]；非有限数归 0 */
export function clampOffset(offset: number, max: number): number {
    if (!Number.isFinite(offset) || offset < 0) return 0

    return Math.min(offset, max)
}

/**
 * 让 [itemStart, itemStart + itemSize) 完整落进可见区所需的滚动偏移：
 * 已经可见就原样返回；在上方 / 左方就贴着粘性占位的内沿，在下方 / 右方就贴着视口末端。
 * 视口比「粘性占位 + 一个条目」还矮时按后者算，至少露出这一格。
 */
export function revealOffset(scroll: number, viewport: number, sticky: number, itemStart: number, itemSize: number): number {
    const span = Math.max(viewport, sticky + itemSize)
    if (itemStart < scroll + sticky) return Math.max(0, itemStart - sticky)
    if (itemStart + itemSize > scroll + span) return itemStart + itemSize - span

    return scroll
}

/** 把行下标滚进可见区后的 scrollTop（已经可见则不变） */
export function revealRowOffset(scrollTop: number, viewportHeight: number, row: number): number {
    return revealOffset(scrollTop, viewportHeight, HEATMAP_HEADER_H, row * HEATMAP_ROW_H, HEATMAP_ROW_H)
}

/** 把列下标滚进可见区后的 scrollLeft（已经可见则不变） */
export function revealColumnOffset(scrollLeft: number, viewportWidth: number, col: number): number {
    return revealOffset(scrollLeft, viewportWidth, HEATMAP_LABEL_W, HEATMAP_LABEL_W + col * HEATMAP_COL_W, HEATMAP_COL_W)
}

// ── 键盘漫游 ──────────────────────────────────────────────────

export interface GridPos {
    row: number
    col: number
}

export type RoamKey = 'ArrowDown' | 'ArrowLeft' | 'ArrowRight' | 'ArrowUp' | 'End' | 'Home'

const ROAM_KEYS: ReadonlySet<string> = new Set<RoamKey>(['ArrowDown', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'End', 'Home'])

/** 是不是交给格子漫游的按键（其余按键各归其主） */
export function isRoamKey(key: string): key is RoamKey {
    return ROAM_KEYS.has(key)
}

/**
 * 从 from 出发找下一个可聚焦的格子：方向键一路跳过不可聚焦的格（空章 / 无匹配 / 0），
 * 这个方向上再没有就返回 null（焦点留在原地）。Home / End 跳到本行第一个 / 最后一个
 * 可聚焦的格。只做坐标运算，滚到可见与聚焦由调用方做。
 */
export function roamTarget(
    from: GridPos,
    key: RoamKey,
    size: { rows: number; cols: number },
    focusable: (row: number, col: number) => boolean,
): GridPos | null {
    if (key === 'Home' || key === 'End') {
        const step = key === 'Home' ? 1 : -1
        for (let c = key === 'Home' ? 0 : size.cols - 1; c >= 0 && c < size.cols; c += step) {
            if (focusable(from.row, c)) return { row: from.row, col: c }
        }

        return null
    }

    const dRow = key === 'ArrowDown' ? 1 : key === 'ArrowUp' ? -1 : 0
    const dCol = key === 'ArrowRight' ? 1 : key === 'ArrowLeft' ? -1 : 0
    let row = from.row
    let col = from.col
    for (;;) {
        row += dRow
        col += dCol

        // 越界即止——这一行是防死循环的关键：这个方向上再没有可聚焦的格子时，全靠它收场。
        // 去掉它会同步死循环（事件循环被占住，连测试超时都打断不了），spec 里有步数上限护栏盯着
        if (row < 0 || row >= size.rows || col < 0 || col >= size.cols) return null
        if (focusable(row, col)) return { row, col }
    }
}

/** Tab 落点：窗口里（行优先）第一个可聚焦的格子；没有就 null */
export function firstFocusable(
    rows: IndexWindow,
    cols: IndexWindow,
    focusable: (row: number, col: number) => boolean,
): GridPos | null {
    for (let row = rows.start; row < rows.end; row++) {
        for (let col = cols.start; col < cols.end; col++) {
            if (focusable(row, col)) return { row, col }
        }
    }

    return null
}

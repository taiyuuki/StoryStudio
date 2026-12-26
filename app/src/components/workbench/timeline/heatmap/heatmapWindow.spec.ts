// 角色出场热度图 — 窗口化与键盘漫游的纯函数单测
//
// 这些函数决定「长书只渲染哪一片格子」和「键盘焦点落到哪」，都不依赖 Vue / DOM：
// 窗口边界（窄 / 宽视口、滚到最右、0 列、越过末尾、尺寸未知）逐个钉住，
// 漫游核对「跳过不可聚焦的格子、到头不动、Home / End 到本行首尾」，
// 并用步数上限护栏盯住越界检查（它一失效就是同步死循环）。
import { describe, expect, it } from 'vitest'
import {
    type GridPos,
    HEATMAP_COL_W,
    HEATMAP_FALLBACK_HEIGHT,
    HEATMAP_FALLBACK_WIDTH,
    HEATMAP_HEADER_H,
    HEATMAP_LABEL_W,
    HEATMAP_OVERSCAN,
    HEATMAP_ROW_H,
    type RoamKey,
    clampOffset,
    columnWindow,
    firstFocusable,
    isRoamKey,
    maxScrollOffset,
    revealColumnOffset,
    revealOffset,
    revealRowOffset,
    roamTarget,
    rowWindow,
    windowRange,
} from './heatmapWindow'

describe('windowRange', () => {
    it('窄视口：与可见区相交的条目 + 两侧 overscan', () => {

        // 可见 0..3（100 / 30 → 3.33），两侧各 2
        expect(windowRange(0, 100, 30, 1000, 2)).toEqual({ start: 0, end: 6 })

        // 可见区从第 10 项中间开始：10..13，两侧各 2 → 8..15
        expect(windowRange(305, 100, 30, 1000, 2)).toEqual({ start: 8, end: 16 })
    })

    it('宽视口盖住全部条目时就是全量，且不越过条目数', () => {
        expect(windowRange(0, 5000, 30, 100, 4)).toEqual({ start: 0, end: 100 })
        expect(windowRange(0, 0, 30, 0, 4)).toEqual({ start: 0, end: 0 })
    })

    it('滚到最右：末尾一侧的 overscan 被夹在条目数上', () => {

        // 最后一项是 99，从 2900 起可见到 3000
        expect(windowRange(2900, 100, 30, 100, 2)).toEqual({ start: 94, end: 100 })
        expect(windowRange(2970, 100, 30, 100, 2)).toEqual({ start: 97, end: 100 })
    })

    it('负偏移（sticky 占位把可见区起点推到 0 之前）从 0 起', () => {
        expect(windowRange(-500, 600, 64, 300, 4)).toEqual({ start: 0, end: 6 })

        // 视口极窄、可见区整个落在 0 之前：窗口是开头几项（留 overscan），不会给负下标
        expect(windowRange(-200, 1, 30, 300, 4)).toEqual({ start: 0, end: 5 })
    })

    it('偏移越过末尾（数据刚变少）给空窗口，由调用方夹回', () => {
        expect(windowRange(1_000_000, 600, 30, 50, 4)).toEqual({ start: 50, end: 50 })
    })

    it('视口尺寸未知（0 / 负 / NaN）时以可见区前沿那一项为锚点，只留两侧 overscan', () => {
        expect(windowRange(300, 0, 30, 100, 2)).toEqual({ start: 8, end: 13 })
        expect(windowRange(300, -10, 30, 100, 2)).toEqual({ start: 8, end: 13 })
        expect(windowRange(300, Number.NaN, 30, 100, 2)).toEqual({ start: 8, end: 13 })
        expect(windowRange(Number.NaN, 300, 30, 100, 2)).toEqual({ start: 0, end: 12 })
        expect(windowRange(Number.POSITIVE_INFINITY, 300, 30, 100, 2)).toEqual({ start: 0, end: 12 })
    })

    it('条目尺寸非法时宁可全量渲染，也不给 NaN 窗口', () => {
        expect(windowRange(100, 300, 0, 50, 4)).toEqual({ start: 0, end: 50 })
        expect(windowRange(100, 300, Number.NaN, 50, 4)).toEqual({ start: 0, end: 50 })
    })

    it('overscan 为 0 或负数时只渲染可见区', () => {
        expect(windowRange(0, 90, 30, 100, 0)).toEqual({ start: 0, end: 3 })
        expect(windowRange(0, 90, 30, 100, -3)).toEqual({ start: 0, end: 3 })
    })

    it('任意滚动位置下窗口长度都有上界：可见条数 + 1 + 2 × overscan', () => {
        for (const itemSize of [30, 64]) {
            for (const viewSize of [0, 1, 99, 480, 1120, 5000]) {
                for (let viewStart = -200; viewStart < 20_000; viewStart += 137) {
                    const w = windowRange(viewStart, viewSize, itemSize, 300, HEATMAP_OVERSCAN)
                    const bound = Math.ceil(Math.max(0, viewSize) / itemSize) + 1 + 2 * HEATMAP_OVERSCAN
                    expect(w.end - w.start, `view ${viewStart}+${viewSize} item ${itemSize}`).toBeLessThanOrEqual(bound)
                    expect(w.start).toBeGreaterThanOrEqual(0)
                    expect(w.end).toBeLessThanOrEqual(300)
                    expect(w.start).toBeLessThanOrEqual(w.end)
                }
            }
        }
    })
})

describe('rowWindow / columnWindow（带 sticky 占位）', () => {
    it('行窗口从表头下沿开始算可见区', () => {

        // 视口 720：可见区 46..720 → 第 1..23 行完整可见，首行被表头盖住大半但仍在 overscan 里
        expect(rowWindow(0, HEATMAP_FALLBACK_HEIGHT, 1000)).toEqual({ start: 0, end: 28 })

        // 滚到 930：第 40 行（1200..1230）正好贴底 → 一定在窗口里
        expect(rowWindow(930, 300, 60)).toEqual({ start: 28, end: 45 })

        // 视口比表头还矮：只留锚点两侧
        expect(rowWindow(600, 20, 100)).toEqual({ start: 17, end: 26 })
    })

    it('列窗口从角色名列右沿开始算可见区', () => {
        expect(columnWindow(0, HEATMAP_FALLBACK_WIDTH, 300)).toEqual({ start: 0, end: 19 })
        expect(columnWindow(2080, 640, 40)).toEqual({ start: 26, end: 40 })

        // 640 宽的视口里首列占 160：可见 5 列（320 / 64），两侧各 4
        expect(columnWindow(0, 640, 40)).toEqual({ start: 0, end: 9 })
    })
})

describe('revealOffset / maxScrollOffset / clampOffset', () => {
    const sticky = HEATMAP_LABEL_W
    const item = HEATMAP_COL_W

    it('已经可见就不动', () => {

        // 视口 0..640，可见区 160..640：第 3 列（352..416）在里面
        expect(revealOffset(0, 640, sticky, 352, item)).toBe(0)
        expect(revealOffset(500, 640, sticky, 800, item)).toBe(500)
    })

    it('在上方 / 左方：贴着 sticky 占位的内沿', () => {

        // 第 1 列（224..288）在可见区 660 之前 → 滚到 224 - 160 = 64
        expect(revealOffset(500, 640, sticky, 224, item)).toBe(64)

        // 不会滚成负数
        expect(revealOffset(0, 640, HEATMAP_HEADER_H, 0, HEATMAP_ROW_H)).toBe(0)
    })

    it('在下方 / 右方：底边 / 右边贴着视口末端', () => {

        // 第 10 列（800..864）在视口 640 之外 → 滚到 864 - 640 = 224
        expect(revealOffset(0, 640, sticky, 800, item)).toBe(224)

        // 行：第 40 行（1200..1230），视口 300 → 930
        expect(revealRowOffset(0, 300, 40)).toBe(930)
        expect(revealRowOffset(930, 300, 40)).toBe(930)
        expect(revealColumnOffset(0, 640, 39)).toBe(HEATMAP_LABEL_W + 40 * HEATMAP_COL_W - 640)
    })

    it('视口比「sticky + 一格」还矮时，按后者算，至少露出这一格', () => {
        expect(revealOffset(0, 100, 160, 800, 64)).toBe(864 - 224)
        expect(revealRowOffset(0, 50, 40)).toBe(40 * HEATMAP_ROW_H - HEATMAP_HEADER_H)
    })

    it('最大滚动偏移与夹取', () => {
        expect(maxScrollOffset(0, 160, 640)).toBe(0)
        expect(maxScrollOffset(30 * 64, 160, 640)).toBe(160 + 30 * 64 - 640)
        expect(maxScrollOffset(100, 160, 5000)).toBe(0)
        expect(clampOffset(-5, 100)).toBe(0)
        expect(clampOffset(50, 100)).toBe(50)
        expect(clampOffset(500, 100)).toBe(100)
        expect(clampOffset(Number.NaN, 100)).toBe(0)
        expect(clampOffset(Number.POSITIVE_INFINITY, 100)).toBe(0)
    })
})

describe('roamTarget / firstFocusable', () => {

    // 3 行 × 5 列，× 可聚焦：
    //        c0 c1 c2 c3 c4
    //   r0    ×     ×
    //   r1       ×  ×
    //   r2    ×           ×
    const grid = new Set(['0,0', '0,2', '1,1', '1,2', '2,0', '2,4'])
    const size = { rows: 3, cols: 5 }
    const focusable = (row: number, col: number) => grid.has(`${row},${col}`)

    it('方向键跳过不可聚焦的格子', () => {
        expect(roamTarget({ row: 0, col: 0 }, 'ArrowRight', size, focusable)).toEqual({ row: 0, col: 2 })
        expect(roamTarget({ row: 0, col: 2 }, 'ArrowDown', size, focusable)).toEqual({ row: 1, col: 2 })
        expect(roamTarget({ row: 1, col: 2 }, 'ArrowLeft', size, focusable)).toEqual({ row: 1, col: 1 })
        expect(roamTarget({ row: 2, col: 4 }, 'ArrowUp', size, focusable)).toBeNull()
    })

    it('这个方向上再没有可聚焦的格子就返回 null（焦点留在原地）', () => {
        expect(roamTarget({ row: 0, col: 2 }, 'ArrowRight', size, focusable)).toBeNull()
        expect(roamTarget({ row: 2, col: 0 }, 'ArrowDown', size, focusable)).toBeNull()
        expect(roamTarget({ row: 0, col: 0 }, 'ArrowUp', size, focusable)).toBeNull()
        expect(roamTarget({ row: 0, col: 0 }, 'ArrowLeft', size, focusable)).toBeNull()
    })

    it('步数上限护栏：越界目标不死循环——每走一步只问一次，一出界立刻收场', () => {

        // focusable 每被问一次就是漫游走了一步。把上限卡在「刚好够走完」的步数上：
        // 越界检查一旦失效，下一步就抛出明确的错误，而不是同步死循环把测试挂住
        // （死循环占住事件循环，vitest 的超时根本打断不了）
        function guarded(limit: number) {
            let steps = 0

            return {
                steps:     () => steps,
                focusable: (_row: number, _col: number) => {
                    steps++
                    if (steps > limit) throw new Error(`漫游走了 ${steps} 步，超过上限 ${limit} 步：疑似死循环`)

                    return false
                },
            }
        }

        // 整张表没有一个可聚焦的格子
        const cases: [GridPos, RoamKey, number][] = [
            [{ row: 0, col: 4 }, 'ArrowRight', 0], // 右边一出界就该停：一步都不用问
            [{ row: 0, col: 4 }, 'ArrowDown', 2], // 把剩下的 2 行问完
            [{ row: 2, col: 4 }, 'ArrowLeft', 4], // 把同一行剩下的 4 列问完
            [{ row: 2, col: 4 }, 'ArrowUp', 2],
            [{ row: 1, col: 2 }, 'Home', 5], // Home / End 逐列问，至多问满列数
            [{ row: 1, col: 2 }, 'End', 5],
        ]
        for (const [from, key, limit] of cases) {
            const g = guarded(limit)
            expect(roamTarget(from, key, size, g.focusable), key).toBeNull()
            expect(g.steps(), key).toBe(limit)
        }

        // 大表同理：从角上沿长边走到底，步数正好是那一轴减一
        const big = guarded(999)
        expect(roamTarget({ row: 0, col: 999 }, 'ArrowDown', { rows: 1000, cols: 1000 }, big.focusable)).toBeNull()
        expect(big.steps()).toBe(999)
    })

    it('Home / End 到本行第一个 / 最后一个可聚焦列；本行没有则 null', () => {
        expect(roamTarget({ row: 1, col: 2 }, 'Home', size, focusable)).toEqual({ row: 1, col: 1 })
        expect(roamTarget({ row: 1, col: 1 }, 'End', size, focusable)).toEqual({ row: 1, col: 2 })
        expect(roamTarget({ row: 2, col: 0 }, 'End', size, focusable)).toEqual({ row: 2, col: 4 })
        expect(roamTarget({ row: 0, col: 0 }, 'Home', size, focusable)).toEqual({ row: 0, col: 0 })
        expect(roamTarget({ row: 3, col: 0 }, 'End', { rows: 4, cols: 5 }, focusable)).toBeNull()
    })

    it('空表 / 起点越界都安全', () => {
        expect(roamTarget({ row: 0, col: 0 }, 'ArrowRight', { rows: 0, cols: 0 }, () => true)).toBeNull()
        expect(roamTarget({ row: 5, col: 5 }, 'ArrowRight', size, focusable)).toBeNull()
        expect(firstFocusable({ start: 0, end: 0 }, { start: 0, end: 5 }, focusable)).toBeNull()
    })

    it('firstFocusable：窗口里行优先第一个可聚焦的格子', () => {
        expect(firstFocusable({ start: 0, end: 3 }, { start: 0, end: 5 }, focusable)).toEqual({ row: 0, col: 0 })
        expect(firstFocusable({ start: 1, end: 3 }, { start: 2, end: 5 }, focusable)).toEqual({ row: 1, col: 2 })
        expect(firstFocusable({ start: 1, end: 3 }, { start: 4, end: 5 }, focusable)).toEqual({ row: 2, col: 4 })
        expect(firstFocusable({ start: 1, end: 2 }, { start: 3, end: 5 }, focusable)).toBeNull()
    })

    it('isRoamKey 只认方向键与 Home / End', () => {
        for (const key of ['ArrowDown', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'Home', 'End']) expect(isRoamKey(key)).toBe(true)
        for (const key of ['Enter', ' ', 'Escape', 'Tab', 'PageDown', 'ArrowRightx', '']) expect(isRoamKey(key)).toBe(false)
    })
})

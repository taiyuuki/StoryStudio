// 时间线视图共用纯函数 — 章节范围（chapterIdsFor）与范围文案（rangeLabel）单测
//
// 阅读序故意与卷号不一致（第二卷的章排在中间、第一卷的第 3 章排在它之后）：
// 「按 overview.chapters 的阅读序」而不是「按卷号排序」在这里才量得出来。
import { expect, it } from 'vitest'
import { chapterIdsFor, rangeLabel } from './timelineViews'
import type { TimelineOverviewDto } from '@/api/backend'

function overview(chapters: TimelineOverviewDto['chapters'], volumes: TimelineOverviewDto['volumes'] = []): TimelineOverviewDto {
    return {
        bookTitle:     '测试书',
        eras:          [],
        volumes,
        chapters,
        entities:      [],
        scenes:        [],
        story:         [],
        reading:       [],
        stats:         { total: 0, dated: 0, unplaced: 0, unset: 0, earliest: null, latest: null },
        largeJumpDays: 360,
        warnings:      [],
    }
}

const BOOK = overview(
    [
        { id: 'c_a', title: '启程', volumeOrder: 1 },
        { id: 'c_b', title: '', volumeOrder: 1 },
        { id: 'c_c', title: '渡口', volumeOrder: 2 },
        { id: 'c_d', title: '重逢', volumeOrder: 1 },
    ],
    [{ order: 1, name: '卷一·启程' }, { order: 2, name: '卷二·渡江' }],
)

it('chapterIdsFor：都没选时是全部章节，顺序跟随 overview.chapters 的阅读序', () => {
    expect(chapterIdsFor(BOOK, null, null)).toEqual(['c_a', 'c_b', 'c_c', 'c_d'])
})

it('chapterIdsFor：只选卷 → 该卷全部章，仍按阅读序而不是按卷号归堆', () => {
    expect(chapterIdsFor(BOOK, 1, null)).toEqual(['c_a', 'c_b', 'c_d'])
    expect(chapterIdsFor(BOOK, 2, null)).toEqual(['c_c'])

    // 卷里一章都没有：空集（不是 undefined，也不是别的卷）
    expect(chapterIdsFor(BOOK, 7, null)).toEqual([])
})

it('chapterIdsFor：只选章 → 只有这一章', () => {
    expect(chapterIdsFor(BOOK, null, 'c_c')).toEqual(['c_c'])
})

it('chapterIdsFor：卷章都选且该章属于该卷 → 只有这一章', () => {
    expect(chapterIdsFor(BOOK, 1, 'c_d')).toEqual(['c_d'])
    expect(chapterIdsFor(BOOK, 2, 'c_c')).toEqual(['c_c'])
})

it('chapterIdsFor：卷章都选但章不属于卷（防御）→ 退回该卷全部章', () => {

    // store 换卷时会清掉不属于新卷的章，这里兜底：不让热度图 / 叙事结构拿着两个互相矛盾的条件
    expect(chapterIdsFor(BOOK, 2, 'c_a')).toEqual(['c_c'])
})

it('chapterIdsFor：选中的章已不在索引里（被删）→ 当作没选章', () => {
    expect(chapterIdsFor(BOOK, null, 'c_gone')).toEqual(['c_a', 'c_b', 'c_c', 'c_d'])
    expect(chapterIdsFor(BOOK, 1, 'c_gone')).toEqual(['c_a', 'c_b', 'c_d'])
})

it('chapterIdsFor：overview 为空 / 没有章节 → 空集（派生值不跨项目残留）', () => {
    expect(chapterIdsFor(null, null, null)).toEqual([])
    expect(chapterIdsFor(null, 1, 'c_a')).toEqual([])
    expect(chapterIdsFor(overview([]), null, null)).toEqual([])
})

it('rangeLabel：全部章节 · N 章 / 卷名 · N 章 / 第N章 标题，与 chapterIdsFor 说的是同一份范围', () => {
    expect(rangeLabel(BOOK, null, null)).toBe('全部章节 · 4 章')
    expect(rangeLabel(BOOK, 1, null)).toBe('卷一·启程 · 3 章')
    expect(rangeLabel(BOOK, null, 'c_c')).toBe('第3章 渡口')

    // 卷章都选且匹配：范围就是这一章
    expect(rangeLabel(BOOK, 1, 'c_d')).toBe('第4章 重逢')
})

it('rangeLabel：卷章矛盾时跟着 chapterIdsFor 退回该卷（章号不乱报）', () => {
    expect(chapterIdsFor(BOOK, 2, 'c_a')).toEqual(['c_c'])
    expect(rangeLabel(BOOK, 2, 'c_a')).toBe('卷二·渡江 · 1 章')
})

it('rangeLabel：章号取阅读序号而不是卷内序号；空标题不带尾巴', () => {

    // c_d 是第一卷的第 3 章，但在全书阅读序里是第 4 章（筛选行也是这个口径）
    expect(rangeLabel(BOOK, null, 'c_d')).toBe('第4章 重逢')
    expect(rangeLabel(BOOK, null, 'c_b')).toBe('第2章')
})

it('rangeLabel：防御——卷不在索引里说「卷N · 0 章」，选中的章已被删则按剩下的范围说', () => {
    expect(rangeLabel(BOOK, 7, null)).toBe('卷7 · 0 章')
    expect(rangeLabel(BOOK, null, 'c_gone')).toBe('全部章节 · 4 章')
})

it('rangeLabel：overview 为空 / 没有章节 → 空串 / 全部章节 · 0 章', () => {
    expect(rangeLabel(null, null, null)).toBe('')
    expect(rangeLabel(null, 1, 'c_a')).toBe('')
    expect(rangeLabel(overview([]), null, null)).toBe('全部章节 · 0 章')
})

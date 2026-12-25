// 时间线定位滚动 — 居中与渲染后校正的边界回归
import { describe, expect, it } from 'vitest'
import { centeredScrollTop, centeringDelta } from './timelineScroll'

// 视野 690px、卡片 104px 是线上实测的典型值（缺陷单里的场景）
const VIEWPORT = 690
const CARD = 104

describe('centeredScrollTop', () => {
    it('首行按居中会算出负值，夹到 0', () => {

        // 14 是包装层 padding-top：14 - (690-104)/2 = -279
        expect(centeredScrollTop(14, CARD, VIEWPORT, 5000)).toBe(0)
    })

    it('末行按居中会超出滚动上限，夹到最大值', () => {
        expect(centeredScrollTop(5800, CARD, VIEWPORT, 5000)).toBe(5000)
    })

    it('中间行精确居中：行中心落到视野中心', () => {

        // 1000 - (690-104)/2 = 707
        expect(centeredScrollTop(1000, CARD, VIEWPORT, 5000)).toBe(707)
    })

    it('行高等于视野：对齐行首', () => {
        expect(centeredScrollTop(1000, VIEWPORT, VIEWPORT, 5000)).toBe(1000)
    })

    it('行高大于视野（展开卡等）：对齐行首，先看到标题而不是行中心', () => {
        expect(centeredScrollTop(1000, 900, VIEWPORT, 5000)).toBe(1000)
    })

    it('maxScrollTop 为 0 或为负：夹到 0，不给负的 scrollTop', () => {
        expect(centeredScrollTop(1000, CARD, VIEWPORT, 0)).toBe(0)
        expect(centeredScrollTop(1000, CARD, VIEWPORT, -5)).toBe(0)
    })

    it('小数行高 / 视野：纯数值运算，无取整偏差', () => {

        // 1000.25 - (690.5-104.5)/2 = 707.25
        expect(centeredScrollTop(1000.25, 104.5, 690.5, 2000)).toBe(707.25)
    })
})

describe('centeringDelta', () => {

    // 居中时行在视野里的偏移：(690-104)/2 = 293
    const CENTERED_OFFSET = (VIEWPORT - CARD) / 2

    it('行已经在正中：增量为 0', () => {
        expect(centeringDelta(CENTERED_OFFSET, CARD, VIEWPORT, 707, 5000)).toBe(0)
    })

    it('估算偏大（行实际比预想靠上）：往下退', () => {
        expect(centeringDelta(100, CARD, VIEWPORT, 707, 5000)).toBe(-193)
    })

    it('估算偏小（行实际比预想靠下）：往前进', () => {
        expect(centeringDelta(400, CARD, VIEWPORT, 707, 5000)).toBe(107)
    })

    it('校正后超上限：夹到最大值（增量不超过 max - scrollTop）', () => {
        expect(centeringDelta(900, CARD, VIEWPORT, 707, 800)).toBe(93)
    })

    it('校正后低于下限：夹到 0（增量不超过 -scrollTop）', () => {
        expect(centeringDelta(-280, CARD, VIEWPORT, 10, 5000)).toBe(-10)
    })

    it('行比视野高：按行首对齐校正', () => {
        expect(centeringDelta(50, 900, VIEWPORT, 500, 5000)).toBe(50)
    })

    it('无论输入如何，增量施加后都落在 [0, maxScrollTop] 里', () => {
        const max = 1200
        for (const scrollTop of [0, 10, 707, 1200, 3000]) {
            for (const offset of [-400, -280, 0, 293, 500, 1500]) {
                const delta = centeringDelta(offset, CARD, VIEWPORT, scrollTop, max)
                const applied = scrollTop + delta
                expect(applied).toBeGreaterThanOrEqual(0)
                expect(applied).toBeLessThanOrEqual(max)
            }
        }
    })
})

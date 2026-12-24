// 场景设定表单的故事时间提交决策 — 边界回归
import { describe, expect, it } from 'vitest'
import { filledNumber, numericAnchor, storyTimeSubmit } from './sceneMetaForm'

const empty = { year: null, month: null, day: null, anchor: '', gap: '' }

describe('numericAnchor', () => {
    it('按精度拼出年 / 年月 / 年月日', () => {
        expect(numericAnchor({ year: 1023, month: null, day: null })).toBe('1023')
        expect(numericAnchor({ year: 1023, month: 9, day: null })).toBe('1023-9')
        expect(numericAnchor({ year: 1023, month: 9, day: 15 })).toBe('1023-9-15')
    })

    it('年清空后不拼出残缺的锚（v-model.number 清空给的是空串）', () => {

        // 清掉年、月日还留着：此前拼出 "-9"，后端当成历法标签收下
        expect(numericAnchor({ year: '', month: 9, day: null })).toBe('')
        expect(numericAnchor({ year: '', month: '', day: '' })).toBe('')
        expect(numericAnchor({ year: null, month: 9, day: 15 })).toBe('')
    })

    it('日依附于月：没有月就没有日', () => {
        expect(numericAnchor({ year: 1023, month: '', day: 15 })).toBe('1023')
    })

    it('filledNumber 只认有限数字', () => {
        expect(filledNumber(0)).toBe(true)
        expect(filledNumber('')).toBe(false)
        expect(filledNumber('1023')).toBe(false)
        expect(filledNumber(null)).toBe(false)
        expect(filledNumber(Number.NaN)).toBe(false)
    })
})

describe('storyTimeSubmit', () => {
    it('本无时间且表单全空：不发请求', () => {
        expect(storyTimeSubmit(empty, false)).toEqual({ send: false })
    })

    it('原有时间、表单清空：发空串清除', () => {
        const cleared = { ...empty, month: '', day: '' }
        expect(storyTimeSubmit(cleared, true)).toEqual({ send: true, anchor: '', gap: '' })
    })

    it('历法标签优先于年月日；间隔原样带回', () => {
        const input = { year: 1023, month: 3, day: null, anchor: ' 灵历3217年 ', gap: ' 十年 ' }
        expect(storyTimeSubmit(input, true)).toEqual({ send: true, anchor: '灵历3217年', gap: '十年' })
        expect(storyTimeSubmit({ ...empty, anchor: '同上' }, false)).toEqual({ send: true, anchor: '同上', gap: '' })
    })

    it('只填间隔也算有输入', () => {
        expect(storyTimeSubmit({ ...empty, gap: '3天' }, false)).toEqual({ send: true, anchor: '', gap: '3天' })
    })

    it('负年份当场拦下，不发请求', () => {
        const result = storyTimeSubmit({ ...empty, year: -44 }, false)
        expect(result).toHaveProperty('error')
        expect(storyTimeSubmit({ ...empty, year: -44, anchor: '公元前44年' }, false)).toEqual({
            send:   true,
            anchor: '公元前44年',
            gap:    '',
        })
    })

    it('清掉年但月日还留着：按清除提交，不会把月份残值变成锚', () => {
        expect(storyTimeSubmit({ ...empty, year: '', month: 9 }, true)).toEqual({ send: true, anchor: '', gap: '' })
    })
})

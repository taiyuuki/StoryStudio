// 场景设定表单的故事时间提交决策 — 纯函数，编辑器「场景设定」弹层与时间线卡片共用
//
// 只拼装、不解析：年月日拼成后端数字锚的文本形态（1023 / 1023-9 / 1023-9-15），
// 校验与「同上」继承都在后端（与 Agent 的 update_scene 同一条路径），前端不碰历法。

export interface StoryTimeFormInput {
    year:  number | string | null
    month: number | string | null
    day:   number | string | null

    /** 历法标签输入框 */
    anchor: string
    gap:    string
}

export type StoryTimeSubmit
    = | { error: string }
        | { send: false }
        | { send: true; anchor: string; gap: string }

/** 输入框里是不是一个填好的数字。`v-model.number` 清空输入框时给的是空串而不是
 *  null，`== null` 拦不住它——当年份被当成空串拼出 "-9"，后端会按历法标签收下，
 *  场景的时间就悄悄从数值年变成「时间无法定位」了 */
export function filledNumber(value: number | string | null): value is number {
    return typeof value === 'number' && Number.isFinite(value)
}

/** 数值锚文本：年[-月[-日]]。年没填（或不是数字）就是没有数值锚，日依附于月 */
export function numericAnchor(input: Pick<StoryTimeFormInput, 'day' | 'month' | 'year'>): string {
    if (!filledNumber(input.year)) return ''
    let text = `${input.year}`
    if (filledNumber(input.month)) {
        text += `-${input.month}`
        if (filledNumber(input.day)) text += `-${input.day}`
    }

    return text
}

/**
 * 保存时故事时间该怎么提交。
 *
 * - 目标本无时间、表单也全空 → 不发请求（没什么可存的）
 * - 其余一律发给后端：空串即清除；历法标签优先于年月日（两者都填时以标签为准）
 * - 负年份当场拦下：数字锚以数字开头，"-44" 发出去不会成为一个公元前的时间
 */
export function storyTimeSubmit(
    input: StoryTimeFormInput,
    hadTime: boolean,
): StoryTimeSubmit {
    const label = input.anchor.trim()
    const gap = input.gap.trim()
    const anchor = label || numericAnchor(input)

    // 全空：目标原本有时间就发空串清除，原本没有就不打扰后端
    if (anchor === '' && gap === '') {
        return hadTime ? { send: true, anchor: '', gap: '' } : { send: false }
    }
    if (!label && filledNumber(input.year) && input.year < 0) {
        return { error: '故事时间的年份不能为负数；公元前的时间请写在历法标签里' }
    }

    return { send: true, anchor, gap }
}

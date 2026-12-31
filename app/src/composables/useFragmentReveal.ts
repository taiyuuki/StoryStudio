// 片段引文精确定位 — 报告对话框 → 目标 FragmentBlock 编辑器的跨组件总线
// + CodeMirror 命中高亮扩展
//
// 用法：requestFragmentReveal(fragmentId, quote) 发起定位；FragmentBlock
// watch pending，命中自己的 fragmentId 时调用 revealQuote 在编辑器里
// 滚动到引文处并高亮闪烁。引文在片段内有多处匹配时，连续请求同一条目
// 会依次跳到下一处（occurrence 递增，超出后循环），全部匹配淡色底纹、
// 当前命中闪烁。全书替换清单自带命中区间（range，Rust 字节偏移），带
// range 的请求直接定位该处（字节换算 UTF-16 后核对引文，核对不过回退
// occurrence），不参与递增。
// 无引文场景（一致性诊断）用 requestFragmentFocus(fragmentId)：quote 为
// null 时不做引文匹配，FragmentBlock 滚动到该块并短暂突出整个块。
import { ref } from 'vue'
import { Decoration, type DecorationSet, EditorView } from '@codemirror/view'
import { type Range, StateEffect, StateField } from '@codemirror/state'

// ── 跨组件定位总线 ────────────────────────────────────────

/** 片段正文的字节偏移区间（Rust 侧相对 frontmatter 之后的正文，LF 文件与编辑器文档同一串） */
export interface RevealRange {
    start: number
    end:   number
}

export interface RevealRequest {
    seq:        number
    fragmentId: string

    /** 引文（AI 报告/锚定待审/检索）；null = 整块聚焦（一致性诊断无引文，不伪造匹配） */
    quote: string | null

    /** 第几处匹配（0 起）：同一条目连续请求时递增，由 revealQuote 取模循环 */
    occurrence: number

    /** 精确区间（字节偏移，全书替换命中自带）：给出时按区间定位，不参与 occurrence 递增 */
    range?: RevealRange | null
}

const pending = ref<RevealRequest | null>(null)
let seq = 0

// 同一条目连续请求 → 跳下一处匹配；换条目 → 从第一处重新开始
let lastKey = ''
let occurrence = 0

function publish(fragmentId: string, quote: string | null, range?: RevealRange | null) {
    const key = `${fragmentId}::${quote ?? ''}`

    // 带 range 的请求每次都是精确位置，不碰 occurrence 状态机（普通请求的连跳序列不被干扰）
    if (range) {
        pending.value = { seq: ++seq, fragmentId, quote, occurrence: 0, range }

        return
    }
    occurrence = key === lastKey ? occurrence + 1 : 0
    lastKey = key
    pending.value = { seq: ++seq, fragmentId, quote, occurrence }
}

export function requestFragmentReveal(fragmentId: string, quote: string, range?: RevealRange | null) {
    publish(fragmentId, quote, range)
}

/** 整块定位（无引文）：滚动到该片段并短暂突出整个块，不做引文匹配 */
export function requestFragmentFocus(fragmentId: string) {
    publish(fragmentId, null)
}

export function useFragmentReveal() {
    return { pending }
}

// ── CodeMirror 命中高亮扩展 ──────────────────────────────

interface RevealHits {

    /** 全部匹配位置（淡色底纹） */
    hits: [number, number][]

    /** 当前跳转到的匹配（闪烁） */
    current: [number, number]
}

const flashHit = StateEffect.define<RevealHits>()
const clearHit = StateEffect.define<null>()

const sameRange = (a: [number, number], b: [number, number]): boolean =>
    a[0] === b[0] && a[1] === b[1]

/** 命中集与当前命中 → 装饰（当前命中**按值**比较：range 路径的 current 是新建数组，按引用比永远不相等，全都会淡色不闪烁） */
export function hitDecorations(
    hits: [number, number][],
    current: [number, number],
): Range<Decoration>[] {
    const covered = hits.some(h => sameRange(h, current))
    const marks = (covered ? hits : hits.filter(h => !(h[0] < current[1] && current[0] < h[1]))).map(h =>
        Decoration.mark({ class: sameRange(h, current) ? 'cm-hit-flash' : 'cm-hit-dim' }).range(h[0], h[1]))
    if (!covered) {

        // 精确区间不在 hits 里（理论上不会——核对通过即文本切片与引文相等，即精确命中）：
        // 作为新命中补上，挤掉与它重叠的淡色项，避免 flash 被 Decoration.set 的去重吞掉
        marks.push(Decoration.mark({ class: 'cm-hit-flash' }).range(current[0], current[1]))
    }

    return marks
}

const hitFlashField = StateField.define<RevealHits | null>({
    create: () => null,
    update(value, tr) {

        // 文档一动高亮即失效（位置已漂移）
        let next = tr.docChanged ? null : value
        for (const eff of tr.effects) {
            if (eff.is(flashHit)) next = eff.value
            else if (eff.is(clearHit)) next = null
        }

        return next
    },
    provide: field =>
        EditorView.decorations.from(field, (value): DecorationSet =>
            value ? Decoration.set(hitDecorations(value.hits, value.current), true) : Decoration.none),
})

/** 挂到编辑器扩展里（标记类名，样式由宿主组件提供以带主题变量） */
export const hitFlash = [hitFlashField]

let clearTimer: ReturnType<typeof setTimeout> | null = null

/**
 * 字节偏移区间 → UTF-16 码元偏移区间：逐码点累加 UTF-8 字节长度
 * （ASCII 1、<0x800 2、BMP 3、代理对 4），只累加到目标位置即止。
 * 区间越界 / start > end 回 null（调用方回退 occurrence 逻辑）。
 */
function utf16RangeForBytes(
    text: string,
    bytes: RevealRange,
): [number, number] | null {
    if (bytes.end < bytes.start) return null
    let at = 0
    let start = -1
    let i = 0
    while (i < text.length) {
        if (start < 0 && at >= bytes.start) start = i
        if (start >= 0 && at >= bytes.end) return [start, i]

        const code = text.codePointAt(i)!
        at += code < 0x80 ? 1 : code < 0x800 ? 2 : code > 0xffff ? 4 : 3
        i += code > 0xffff ? 2 : 1
    }

    return start >= 0 && at >= bytes.end ? [start, text.length] : null
}

/**
 * 在编辑器里定位引文：精确匹配 → 空白容错匹配 → 失败回 false。
 * 成功时滚动到第 occurrence 处命中（取模循环，居中）、光标落在命中开头、
 * 全部命中淡色底纹、当前命中闪烁，约 2.4s 后自动消退。
 * 给了 range（Rust 字节偏移）时先换算成 UTF-16 并与引文核对：通过 → 当前命中
 * 就是这个精确区间（纯空白引文常规匹配为空，也要能按区间定位）；正文已被
 * 编辑等核对不过 → 回退 occurrence 逻辑。
 */
export function revealQuote(
    view: EditorView,
    quote: string,
    occurrence = 0,
    range?: RevealRange | null,
): boolean {
    const text = view.state.doc.toString()
    const hits = quoteRanges(text, quote)

    let current: [number, number] | null = null
    let flashHits = hits
    if (range) {
        const precise = utf16RangeForBytes(text, range)
        if (precise && view.state.doc.sliceString(precise[0], precise[1]) === quote) {
            const found = hits.find(h => sameRange(h, precise))
            if (found) current = found
            else {
                current = precise

                // 常规命中为空（如正则匹配的纯空白引文）：把精确区间当作唯一
                // 命中做闪烁；有常规命中时保持既有行为（区间外的命中照常淡色）
                if (hits.length === 0) flashHits = [precise]
            }
        }
    }
    if (!current) {
        if (hits.length === 0) return false
        current = hits[occurrence % hits.length]
    }

    view.dispatch({
        selection: { anchor: current[0] },
        effects:   [
            flashHit.of({ hits: flashHits, current }),
            EditorView.scrollIntoView(current[0], { y: 'center' }),
        ],
    })

    if (clearTimer) clearTimeout(clearTimer)
    clearTimer = setTimeout(() => {
        clearTimer = null
        try {
            view.dispatch({ effects: clearHit.of(null) })
        }
        catch {

            // 视图已销毁，无需清理
        }
    }, 2400)

    return true
}

/** 引文 → 首处命中范围（兼容旧用法；导出供测试） */
export function quoteRange(text: string, quote: string): [number, number] | null {
    return quoteRanges(text, quote)[0] ?? null
}

/**
 * 引文 → 全部命中范围（非重叠，按出现顺序）：先收集精确匹配；
 * 一处都没有再走空白容错（压缩掉所有空白后匹配，映射回原始偏移）。
 */
export function quoteRanges(text: string, quote: string): [number, number][] {

    // 空/纯空白引文无意义（精确匹配 indexOf 会命中 0 位）
    if (!quote.trim()) return []

    const exact: [number, number][] = []
    let at = text.indexOf(quote)
    while (at >= 0) {
        exact.push([at, at + quote.length])
        at = text.indexOf(quote, at + quote.length)
    }
    if (exact.length > 0) return exact

    // 空白容错：压缩掉所有空白后匹配，映射回原始偏移
    const isWs = (c: string) => /\s/.test(c)
    const chars: string[] = []
    const offsets: number[] = []
    for (let i = 0; i < text.length; i++) {
        if (!isWs(text[i])) {
            chars.push(text[i])
            offsets.push(i)
        }
    }
    const flat = chars.join('')
    const needle = [...quote].filter(c => !isWs(c)).join('')
    if (!needle) return []

    const fuzzy: [number, number][] = []
    let hit = flat.indexOf(needle)
    while (hit >= 0) {
        fuzzy.push([offsets[hit], offsets[hit + needle.length - 1] + 1])
        hit = flat.indexOf(needle, hit + needle.length)
    }

    return fuzzy
}

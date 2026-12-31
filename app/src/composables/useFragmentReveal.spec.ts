// 审校报告/锚定待审命中定位 — 引文匹配纯逻辑单测
import { describe, expect, it } from 'vitest'
import { EditorState } from '@codemirror/state'
import { Decoration, EditorView } from '@codemirror/view'
import {
    type RevealRange,
    hitDecorations,
    hitFlash,
    quoteRange,
    quoteRanges,
    requestFragmentFocus,
    requestFragmentReveal,
    revealQuote,
    useFragmentReveal,
} from '@/composables/useFragmentReveal'

describe('quoteRange', () => {
    it('精确匹配返回原始偏移', () => {
        expect(quoteRange('雾没散透。他推开门。', '他推开门')).toEqual([5, 9])
    })

    it('找不到返回 null', () => {
        expect(quoteRange('完全不同的内容。', '他推开门')).toBeNull()
    })

    it('空白容错：换行/空格差异下仍能定位并映射回原偏移', () => {

        // 正文里引文带换行，报告里是压平的
        const text = '前半。\n他推开门，\n屋里很暗。'
        const range = quoteRange(text, '他推开门，屋里很暗。')
        expect(range).not.toBeNull()
        expect(text.slice(range![0], range![1])).toBe('他推开门，\n屋里很暗。')
    })

    it('空引文返回 null', () => {
        expect(quoteRange('正文', '')).toBeNull()
        expect(quoteRange('正文', '   ')).toBeNull()
    })
})

describe('quoteRanges', () => {
    it('收集全部精确命中（非重叠，按出现顺序）', () => {
        const text = '摆的人走了。摆的人又回来了。'
        expect(quoteRanges(text, '摆的人')).toEqual([
            [0, 3],
            [6, 9],
        ])
    })

    it('单处命中返回一项', () => {
        expect(quoteRanges('雾没散透。他推开门。', '他推开门')).toEqual([[5, 9]])
    })

    it('无命中返回空数组', () => {
        expect(quoteRanges('完全不同的内容。', '他推开门')).toEqual([])
    })

    it('空白容错：多处命中各自映射回原始偏移', () => {

        // 两处命中都跨换行（无精确命中，全走容错路径）
        const text = '他推开门，\n屋里很暗。他推开门，\n屋里很暗。'
        const ranges = quoteRanges(text, '他推开门，屋里很暗')
        expect(ranges).toEqual([
            [0, 10],
            [11, 21],
        ])
        expect(text.slice(ranges[0][0], ranges[0][1])).toBe('他推开门，\n屋里很暗')
        expect(text.slice(ranges[1][0], ranges[1][1])).toBe('他推开门，\n屋里很暗')
    })

    it('精确命中优先于空白容错：有精确匹配时不走容错路径', () => {
        const text = '他开门。他说。他开门。'
        const ranges = quoteRanges(text, '他开门')
        expect(ranges).toEqual([
            [0, 3],
            [7, 10],
        ])
    })

    it('空引文返回空数组', () => {
        expect(quoteRanges('正文', '')).toEqual([])
        expect(quoteRanges('正文', ' \n ')).toEqual([])
    })
})

// ── 带 range 的精确定位（全书替换命中：Rust 字节偏移 → UTF-16 码元） ─────

interface DispatchSpec {
    selection?: { anchor: number }
    effects?:   unknown[]
}

/** 极简 EditorView 桩：文档就是 text，记录 dispatch（flashHit 效果在 effects[0]） */
function fakeView(text: string) {
    const dispatched: DispatchSpec[] = []
    const view = {
        state: {
            doc: {
                toString:    () => text,
                sliceString: (from: number, to: number) => text.slice(from, to),
            },
        },
        dispatch: (spec: DispatchSpec) => dispatched.push(spec),
    } as unknown as EditorView

    return { view, dispatched }
}

/** 取 dispatch 里 flashHit 效果携带的 { hits, current } */
const flashOf = (spec: DispatchSpec): { hits: [number, number][]; current: [number, number] } =>
    (spec.effects![0] as { value: { hits: [number, number][]; current: [number, number] } }).value

describe('revealQuote 带 range 的精确定位', () => {
    it('命中前有 Emoji 与 CJK（字节数 ≠ UTF-16 长度）：换算正确并选中精确区间', () => {

        // 前缀 🌊雾夜🌙：字节 4+3+3+4=14，UTF-16 只有 6 码元；
        // 第二处「他推开门」字节 29..41，UTF-16 11..15
        const text = '🌊雾夜🌙他推开门。他推开门。'
        const { view, dispatched } = fakeView(text)

        expect(revealQuote(view, '他推开门', 0, { start: 29, end: 41 })).toBe(true)
        expect(dispatched).toHaveLength(1)
        expect(dispatched[0]!.selection!.anchor).toBe(11)
        const flash = flashOf(dispatched[0]!)
        expect(flash.current).toEqual([11, 15])
        expect(flash.hits).toEqual([
            [6, 10],
            [11, 15],
        ])

        // range 指向第一处时同样精确
        dispatched.length = 0
        expect(revealQuote(view, '他推开门', 0, { start: 14, end: 26 })).toBe(true)
        expect(flashOf(dispatched[0]!).current).toEqual([6, 10])
    })

    it('doc.slice 与引文不一致（正文已编辑等）：回退 occurrence 循环', () => {
        const text = '摆的人走了。摆的人又回来了。'
        const { view, dispatched } = fakeView(text)

        // range 落在「走了。」上，slice 出来不是引文 → 回退 occurrence=1 → 第二处
        expect(revealQuote(view, '摆的人', 1, { start: 12, end: 18 })).toBe(true)
        expect(flashOf(dispatched[0]!).current).toEqual([6, 9])

        // range 越界同样回退
        dispatched.length = 0
        expect(revealQuote(view, '摆的人', 0, { start: 999, end: 1100 })).toBe(true)
        expect(flashOf(dispatched[0]!).current).toEqual([0, 3])
    })

    it('纯空白引文常规匹配为空：给出核对通过的有效 range 仍按区间定位', () => {

        // `\s{2}` 命中「二  三」之间的两个空格（字节 8..10 → UTF-16 [4, 6)）
        const text = '一  二  三'
        const { view, dispatched } = fakeView(text)

        expect(revealQuote(view, '  ', 0, { start: 8, end: 10 })).toBe(true)
        expect(dispatched).toHaveLength(1)
        expect(dispatched[0]!.selection!.anchor).toBe(4)
        const flash = flashOf(dispatched[0]!)
        expect(flash.current).toEqual([4, 6])

        // 常规命中为空 → 精确区间当作唯一命中，闪烁落在它上面
        expect(flash.hits).toEqual([[4, 6]])
    })

    it('纯空白引文且无 range：行为不变（常规匹配为空返回 false）', () => {
        const { view, dispatched } = fakeView('一  二  三')

        expect(revealQuote(view, '  ')).toBe(false)
        expect(dispatched).toHaveLength(0)
    })
})

// ── 高亮装饰（真实 EditorState 驱动 hitFlash 字段，替身 dispatch 与
//    EditorView 形状兼容，写法同 useCodeMirror.reset.spec.ts 的台架） ──────

interface MarkRow { from: number; to: number; cls: string }

/** 驱动 revealQuote 并返回 dispatch 后落在文档上的高亮装饰（按文档序） */
function revealMarks(text: string, quote: string, occurrence: number, range?: RevealRange): MarkRow[] {
    let cur = EditorState.create({ doc: text, extensions: hitFlash })
    const view = {
        get state() { return cur },
        dispatch: (spec: { selection?: { anchor: number }; effects?: unknown[] }) => {
            cur = cur.update(spec as never).state
        },
    } as unknown as EditorView

    expect(revealQuote(view, quote, occurrence, range)).toBe(true)
    const marks: MarkRow[] = []
    for (const set of cur.facet(EditorView.decorations)) {
        if (typeof set === 'function') continue // 动态装饰来源：本字段 provide 的是静态 DecorationSet
        set.between(0, text.length, (from, to, value) => {
            marks.push({ from, to, cls: value.spec.class as string })
        })
    }

    return marks
}

describe('高亮装饰：当前命中闪 flash、其余淡色 dim', () => {
    const TEXT = '🌊雾夜🌙他推开门。他推开门。'

    it('range 精确定位：精确区间带 cm-hit-flash，其余命中带 cm-hit-dim', () => {

        // 修引用比较回退的用例：range 路径的 current 是新建数组，按引用比
        // 永不相等 → 全部 dim、无 flash；按值比较后第二处必须闪
        expect(revealMarks(TEXT, '他推开门', 0, { start: 29, end: 41 })).toEqual([
            { from: 6, to: 10, cls: 'cm-hit-dim' },
            { from: 11, to: 15, cls: 'cm-hit-flash' },
        ])
    })

    it('不带 range 的 occurrence 路径行为不变：当前处 flash、其余 dim', () => {
        expect(revealMarks(TEXT, '他推开门', 1)).toEqual([
            { from: 6, to: 10, cls: 'cm-hit-dim' },
            { from: 11, to: 15, cls: 'cm-hit-flash' },
        ])
    })

    it('hitDecorations：current 与 hits 引用不同但值相等 → 该处 flash', () => {
        const marks = hitDecorations([[6, 10], [11, 15]], [11, 15])
        expect(marks.map(m => [m.from, m.to, m.value.spec.class])).toEqual([
            [6, 10, 'cm-hit-dim'],
            [11, 15, 'cm-hit-flash'],
        ])
    })

    it('hitDecorations：current 不在 hits（防御路径）→ 挤掉重叠淡色项补 flash', () => {
        const marks = hitDecorations([[0, 3], [6, 9]], [2, 5])
        expect(marks.map(m => [m.from, m.to, m.value.spec.class])).toEqual([
            [6, 9, 'cm-hit-dim'],
            [2, 5, 'cm-hit-flash'],
        ])

        // 挤掉重叠后无冲突项：Decoration.set 按 sort 去重可正常收下
        expect(() => Decoration.set(marks, true)).not.toThrow()
    })
})

describe('请求总线：range 与 occurrence 状态机', () => {
    it('requestFragmentReveal 透传 range', () => {
        requestFragmentReveal('f_0001', '他推开门', { start: 29, end: 41 })
        expect(useFragmentReveal().pending.value).toMatchObject({
            fragmentId: 'f_0001',
            quote:      '他推开门',
            range:      { start: 29, end: 41 },
        })
    })

    it('不带 range 时 occurrence 递增逻辑不变；带 range 的请求不干扰递增序列', () => {
        requestFragmentReveal('f_0001', '他推开门')
        expect(useFragmentReveal().pending.value!.occurrence).toBe(0)
        requestFragmentReveal('f_0001', '他推开门')
        expect(useFragmentReveal().pending.value!.occurrence).toBe(1)

        // 夹一次精确请求：occurrence 状态机不动，随后的普通请求继续递增到 2
        requestFragmentReveal('f_0001', '他推开门', { start: 29, end: 41 })
        expect(useFragmentReveal().pending.value!.occurrence).toBe(0)
        requestFragmentReveal('f_0001', '他推开门')
        expect(useFragmentReveal().pending.value!.occurrence).toBe(2)

        // 换引文从第一处重新开始；range 不参与换 key
        requestFragmentReveal('f_0001', '别的引文')
        expect(useFragmentReveal().pending.value!.occurrence).toBe(0)
    })
})

describe('整块聚焦（一致性诊断无引文定位）', () => {
    it('requestFragmentFocus 发出 quote 为 null 的请求，不伪造引文', () => {
        requestFragmentFocus('f_0004')
        expect(useFragmentReveal().pending.value).toMatchObject({
            fragmentId: 'f_0004',
            quote:      null,
        })
    })

    it('连续聚焦同一段：seq 递增让宿主 watch 每次都能重新触发', () => {
        requestFragmentFocus('f_0004')
        const first = useFragmentReveal().pending.value!
        requestFragmentFocus('f_0004')
        const second = useFragmentReveal().pending.value!
        expect(second.seq).toBeGreaterThan(first.seq)
    })

    it('聚焦请求与引文请求互不串扰：换回引文请求后 quote 恢复', () => {
        requestFragmentFocus('f_0004')
        requestFragmentReveal('f_0004', '他推开门')
        expect(useFragmentReveal().pending.value).toMatchObject({
            fragmentId: 'f_0004',
            quote:      '他推开门',
        })
    })
})

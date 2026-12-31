// 外部文本同步与撤销栈重置 — 纯逻辑单测
//
// 测试环境是 node（无 DOM），起不了真的 EditorView；这里按 useCodeMirror
// watch doc 的同一实现（syncExternalDoc）用 EditorState 驱动：替身 dispatch
// 与 @codemirror/commands 的 undo（StateCommand）签名的目标形状一致，撤销栈
// 的真实语义（新 history 空栈、无痕写入）由 CodeMirror 本体作答，不经手写。
import { redo, undo } from '@codemirror/commands'
import { describe, expect, it } from 'vitest'
import { type ExternalDocTarget, createSyncableState, syncExternalDoc } from './useCodeMirror'

/** EditorState 驱动的同步台架：target 形状与 EditorView 兼容 */
function harness(doc: string, anchor = 0) {
    let cur = createSyncableState(doc, anchor)

    const target: ExternalDocTarget = {
        get state() { return cur },
        dispatch: spec => { cur = cur.update(spec).state },
    }

    return {
        target,
        get doc() { return cur.doc.toString() },
        get anchor() { return cur.selection.main.anchor },

        /** 本地输入（走普通事务，等价编辑器打字） */
        local: (from: number, to: number, insert: string) => { cur = cur.update({ changes: { from, to, insert } }).state },

        /** 外部文本同步（watch doc 用的同一入口） */
        sync: (next: string, epoch: number, lastEpoch: { n: number }) => syncExternalDoc(target, next, epoch, lastEpoch),
    }
}

describe('代数不变：外部写入维持现有行为（进撤销栈）', () => {
    it('外部文本可撤销，undo 回到旧正文', () => {
        const h = harness('旧文')
        h.sync('新文', 0, { n: 0 })
        expect(h.doc).toBe('新文')
        expect(undo(h.target)).toBe(true)
        expect(h.doc).toBe('旧文')
    })
})

describe('代数变化：重置撤销栈 + 无痕写入', () => {
    it('批量替换后 undo 不可用，Ctrl/Cmd+Z 写不回旧正文', () => {
        const h = harness('旧文')
        h.sync('替换后', 1, { n: 0 })
        expect(h.doc).toBe('替换后')
        expect(undo(h.target)).toBe(false)
        expect(h.doc).toBe('替换后')
    })

    it('本地输入与旧 redo 链一并清空', () => {
        const h = harness('旧文')
        h.local(0, 0, '插入') // 本地一步（进旧撤销栈）
        undo(h.target) // 撤掉本地一步 → redo 栈里留着它
        h.sync('替换后', 1, { n: 0 })
        expect(redo(h.target)).toBe(false)
        expect(h.doc).toBe('替换后')
    })

    it('重置后本地输入照常可撤销', () => {
        const h = harness('旧文')
        h.sync('替换后', 1, { n: 0 })
        h.local(3, 3, '续写')
        expect(undo(h.target)).toBe(true)
        expect(h.doc).toBe('替换后')
    })
})

describe('代数记账（跨多次应用保持）', () => {
    it('同一代数的后续外部写入不再重置（照旧可撤销）', () => {
        const last = { n: 0 }
        const h = harness('原文')
        h.sync('一代', 1, last) // 首次：代数 1 ≠ 0 → 重置
        expect(undo(h.target)).toBe(false)

        h.sync('二代', 1, last) // 代数没变 → 普通事务，进撤销栈
        expect(undo(h.target)).toBe(true)
        expect(h.doc).toBe('一代')
    })

    it('新一批次（代数再 +1）再次重置', () => {
        const last = { n: 0 }
        const h = harness('原文')
        h.sync('一批', 1, last)
        h.sync('二批', 2, last) // 新代数 → 再重置
        expect(undo(h.target)).toBe(false)
        expect(h.doc).toBe('二批')
    })
})

describe('选区', () => {
    it('光标超出新正文长度时钳到末尾（就地替换，不跳到文档头）', () => {
        const h = harness('很长很长的一段旧正文', 9)
        h.sync('短', 1, { n: 0 })
        expect(h.doc).toBe('短')
        expect(h.anchor).toBe(1)
    })
})

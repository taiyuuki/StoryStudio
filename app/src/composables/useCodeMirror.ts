// CodeMirror 6 实例管理 — 水墨纸面主题 + 变更回调
import { type Ref, onBeforeUnmount, shallowRef, watch } from 'vue'
import { EditorView, drawSelection, keymap } from '@codemirror/view'
import { Compartment, EditorState, Transaction, type TransactionSpec } from '@codemirror/state'
import { defaultKeymap, history, historyKeymap } from '@codemirror/commands'
import { markdown } from '@codemirror/lang-markdown'
import { type AiGhostCompletionConfig, aiGhostCompletion } from './aiGhostCompletion'
import { hitFlash } from './useFragmentReveal'

/** 水墨纸面主题 — 衬线、大行距、段距、暖纸底 */
const inkTheme = EditorView.theme({
    '&': {
        color:           'var(--ink-main)',
        backgroundColor: 'transparent',
        fontSize:        '17px',
        height:          'auto',
    },
    '.cm-scroller': {
        fontFamily:
      '"Noto Serif SC", "Source Han Serif SC", "Songti SC", "STSong", "SimSun", serif',
        lineHeight: '2',
        padding:    '2px 0',
    },
    '.cm-content': {
        caretColor: 'var(--caret-color)',
        padding:    '4px 0 28px',
    },
    '.cm-line': { padding: '0 2px' },

    // 段落间空行弱化（prose 节奏）
    '.cm-line:has(+ .cm-line:empty)':       { marginBottom: '0.45em' },
    '.cm-selectionBackground, ::selection': { backgroundColor: 'var(--selection-bg-color) !important' },
    '&.cm-focused':                         { outline: 'none' },
    '.cm-cursor':                           {
        borderLeftColor: 'var(--caret-color)',
        borderLeftWidth: '2px',
    },
})

interface UseCodeMirrorOptions {
    doc: Ref<string>

    /** 本地输入回调（外部写入不触发） */
    onChange:            (text: string) => void
    onCompositionStart?: () => (text?: string) => void
    placeholder?:        string
    readonly?:           boolean

    /** AI 幽灵补全（不传则不启用该能力） */
    aiComplete?: AiGhostCompletionConfig

    /** 外部批量重置代数（workspace.externalEpochOf）。代数一变，外部文本先
     *  重置撤销栈再无痕写入——全书替换 / 撤销批量落盘后，Ctrl/Cmd+Z 不会把
     *  替换前的正文写回去。代数没变维持现有行为（外部写入进撤销栈），妙笔
     *  改写、版本恢复等不受影响。不传 = 永不重置 */
    externalReset?: Ref<number>
}

/** 外部文本同步的目标形状（EditorView 与单测的 EditorState 替身公共子集） */
export interface ExternalDocTarget {
    state:    EditorState
    dispatch: (spec: TransactionSpec) => void
}

// history 走 Compartment：批量写入重置撤销栈时整体换一份新 history，旧的
// 撤销链随之作废。Compartment 只是指槽位标记，多个编辑器实例可共用。
const historyCompartment = new Compartment()

/** 撤销栈清空：history 的 StateField 是 @codemirror/commands 的模块级单例，
 *  同一配置里「换装」一份 history() 时字段只要还在就跨 reconfigure 保值——
 *  撤销栈不会被清掉。所以先卸（字段值随之丢弃）再装（全新空栈），分两个
 *  事务；两个事务都只带 effects，不动正文与选区 */
function resetUndoStack(target: ExternalDocTarget): void {
    target.dispatch({ effects: historyCompartment.reconfigure([]) })
    target.dispatch({ effects: historyCompartment.reconfigure(history()) })
}

/**
 * 把外部文本同步进编辑器（watch doc 的共用实现）。
 *
 * `epoch` 与 `lastEpoch.n`（上次应用时的代数）不同：先重置撤销栈（undo /
 * redo 全部作废），再以 addToHistory=false 的事务写入外部文本——替换 /
 * 撤销后的正文不会成为可撤销的「一步」，Ctrl/Cmd+Z 不会把替换前的正文
 * 写回去。代数相同：普通事务照旧进撤销栈。应用后把 lastEpoch.n 回写为
 * 本次代数。
 */
export function syncExternalDoc(target: ExternalDocTarget, next: string, epoch: number, lastEpoch: { n: number }): void {
    const resetUndo = epoch !== lastEpoch.n
    lastEpoch.n = epoch
    if (resetUndo) resetUndoStack(target)
    const current = target.state.doc.toString()
    target.dispatch({
        changes:   { from: 0, to: current.length, insert: next },
        selection: { anchor: Math.min(target.state.selection.main.anchor, next.length) },
        ...resetUndo ? { annotations: Transaction.addToHistory.of(false) } : {},
    })
}

/**
 * 供单测与复位逻辑共用的最小编辑器状态：history 装进重置用的同一个
 * Compartment（状态里没有这个槽位，reconfigure 就无从换新）。真实编辑器
 * 走 create()，不必用它。
 */
export function createSyncableState(doc: string, anchor?: number): EditorState {
    return EditorState.create({
        doc,
        selection:  anchor === undefined ? undefined : { anchor },
        extensions: [historyCompartment.of(history())],
    })
}

export function useCodeMirror(options: UseCodeMirrorOptions) {
    const container = shallowRef<HTMLElement | null>(null)
    const view = shallowRef<EditorView | null>(null)
    let applyingExternal = false

    // 上次应用外部文本时的外部重置代数；建实例时以当前代数起算（新编辑器
    // 本来就是空撤销栈，首个外部写入无需重置）
    const lastResetEpoch = { n: options.externalReset?.value ?? 0 }

    // IME 组词保护：拼音组合期间 doc 已含中间态，但不触发 onChange
    // （避免把半截拼音落盘 / 计入版本历史），compositionend 后补发最终文本
    let composing = false
    let finishComposition: ((text?: string) => void) | undefined
    let lastEmitted = ''

    function create(parent: HTMLElement) {
        const placeholderExt = options.placeholder
            ? EditorView.contentAttributes.of({ 'data-placeholder': options.placeholder })
            : []

        const state = EditorState.create({
            doc:        options.doc.value,
            extensions: [
                historyCompartment.of(history()),

                // 幽灵补全键位（Tab 采纳 / Esc 关闭）先于默认键位生效；
                // 未命中时照常落入缩进等默认行为
                ...options.aiComplete ? [aiGhostCompletion(options.aiComplete)] : [],
                hitFlash,
                keymap.of([...defaultKeymap, ...historyKeymap]),
                markdown(),
                inkTheme,

                // 自绘光标/选区：WebKit 的原生 caret 在软换行块里高度会随视觉行
                // 累积拉高（Tauri 的 WKWebView 上尤甚），改由 CM6 按精确坐标绘制
                drawSelection(),
                placeholderExt,
                EditorView.lineWrapping,
                EditorView.updateListener.of(update => {
                    if (update.docChanged && !applyingExternal) {
                        const text = update.state.doc.toString()
                        if (composing) return // 组词中间态不外发
                        lastEmitted = text
                        options.onChange(text)
                    }
                }),
                EditorState.readOnly.of(options.readonly ?? false),
            ],
        })
        const editor = new EditorView({ state, parent })
        view.value = editor
        lastEmitted = options.doc.value

        editor.dom.addEventListener('compositionstart', () => {
            if (!composing) finishComposition = options.onCompositionStart?.()
            composing = true
        })
        editor.dom.addEventListener('compositionend', () => {
            composing = false

            // 组词结束：若最终文本与上次外发的不同，补发一次
            const text = editor.state.doc.toString()
            if (finishComposition) {
                lastEmitted = text
                finishComposition(text)
                finishComposition = undefined
            }
            else if (text !== lastEmitted) {
                lastEmitted = text
                options.onChange(text)
            }
        })

        return editor
    }

    watch(
        () => options.doc.value,
        next => {
            const v = view.value
            if (!v) return
            if (next === v.state.doc.toString()) return
            applyingExternal = true
            syncExternalDoc(v, next, options.externalReset?.value ?? 0, lastResetEpoch)
            applyingExternal = false
            lastEmitted = next
        },
    )

    onBeforeUnmount(() => {
        finishComposition?.()
        view.value?.destroy()
        view.value = null
    })

    return { container, view, create }
}

export { EditorView }

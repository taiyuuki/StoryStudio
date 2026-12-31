// @vitest-environment merge-test
// 执行结果面板 — applied / stale / failed 三种回执的文案与动作（真实 replace store）
//
// 钉住的契约：applied 显示批次统计 + 「查看修改记录」（上抛 viewBatch）+ 「撤销
// 本次替换」（调 undo(batch.id)，冲突就地展开冲突片段列表）；stale 提示未执行；
// failed 显示 message 全文（含保全路径，不截断），固定说明只描述批次本身、不做
// 「正文未改动」之类的安全承诺：未写入任何内容 / 已写入部分已全部回滚（外部修改
// 以后端说明为准）/ 批次未完成需人工处理（后者给进入历史恢复的入口）；message
// 含「需人工处理」时说明行用醒目警示样式；failed 回执的批次带保全副本时，说明
// 行下追加「副本位置见修改记录」的指引——除非副本记录没写进盘上清单
// （recordSaved === false）：这时修改记录里找不到副本，改为醒目警示并当场逐份
// 列出完整路径（规则与历史页同一套）；recordSaved 缺省当作已落盘（兼容对照）。
import { h } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))

vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ReplaceResult from './ReplaceResult.vue'
import { RACED_SAVE_BATCH, REPLACE_BATCHES, UNSAVED_OUTSIDE_COPY, UNSAVED_RECORD_BATCH } from './replace.fixture'
import { HostNode, descendants, flushAsync, handler, renderer, settle } from './host'
import type { BatchSummaryDto } from '@/api/backend'
import { useReplaceStore } from '@/stores/replace'
import { useWorkspaceStore } from '@/stores/workspace'

/** 结果面板源码（经 Vite 的 ?raw 读入，与 replace.theme.spec 同款）：钉住路径元素的
 *  可选中样式确实写在 SCSS 里 */
const SOURCES: Record<string, string> = import.meta.glob('./ReplaceResult.vue', {
    query:  '?raw',
    import: 'default',
    eager:  true,
})

/** SFC 的 <style> 段 */
const styleOf = (source: string): string => /<style[^>]*>([\S\s]*?)<\/style>/.exec(source)?.[1] ?? ''

/** 预核对用的批次详情（fr_1 会被撤销写回） */
const UNDO_DETAIL = {
    summary:       REPLACE_BATCHES[0]!,
    fragments:     [{ fragmentId: 'fr_1', sceneId: 'sc_1', chapterId: 'ch_1', chapterTitle: '雾起', matchCount: 1, status: 'written' as const }],
    actionTargets: { undo: ['fr_1'], complete: [], rollback: [] },
}

async function mountResult() {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    bridge.invoke.mockReset()
    bridge.invoke.mockImplementation(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    const workspace = useWorkspaceStore()
    workspace.root = '/book'
    replace.plan = null

    // 包一层宿主组件接住 viewBatch 上抛（直接挂组件时 emit 断言不到）
    const onViewBatch = vi.fn()
    const root = new HostNode('root')
    const app = renderer.createApp({ render: () => h(ReplaceResult, { onViewBatch }) })
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const result = () => descendants(root).find(n => n.props['data-area'] === 'result')!
    const byAction = (action: string) => descendants(root).find(n => n.props['data-action'] === action)

    return { replace, workspace, result, byAction, onViewBatch }
}

const appliedOutcome = () => ({
    status:             'applied' as const,
    batch:              REPLACE_BATCHES[0]!,
    changedFragmentIds: [] as string[],
})

it('applied：批次统计 + 查看修改记录（上抛批次 ID）+ 撤销本次替换', async() => {
    const { replace, result, byAction, onViewBatch } = await mountResult()
    replace.lastOutcome = {
        status:             'applied',
        batch:              REPLACE_BATCHES[0]!,
        changedFragmentIds: ['fr_1', 'fr_2'],
    }
    await settle()

    expect(result().props['data-status']).toBe('applied')
    expect(result().content).toContain('已替换 327 处，涉及 86 章、241 个片段')

    handler(byAction('view-batch')!, 'onClick')()
    expect(onViewBatch).toHaveBeenCalledWith('b_1')

    const undo = vi.spyOn(replace, 'undo').mockResolvedValue(null)
    handler(byAction('undo-result')!, 'onClick')()
    await settle()
    handler(byAction('undo-result-confirm')!, 'onClick')()
    expect(undo).toHaveBeenCalledWith('b_1')
})

it('撤销本次替换内联二次确认：第一次只进确认态，第二次才调 undo；返回退回；在途禁用', async() => {
    const { replace, result, byAction } = await mountResult()
    replace.lastOutcome = {
        status:             'applied',
        batch:              REPLACE_BATCHES[0]!,
        changedFragmentIds: [],
    }
    await settle()

    const undo = vi.spyOn(replace, 'undo')

    // 第一次点击：只进入确认态（undo 未被调），旁边出现「确认撤销？/ 返回 / 确认撤销」
    handler(byAction('undo-result')!, 'onClick')()
    expect(undo).not.toHaveBeenCalled()
    await settle()
    expect(descendants(result()).find(n => n.props['data-state'] === 'undo-confirming')!.content)
        .toContain('确认撤销？')
    expect(byAction('undo-result-cancel')).toBeDefined()
    expect(byAction('undo-result-confirm')).toBeDefined()
    expect(byAction('undo-result')).toBeUndefined()

    // 在途：确认按钮禁用
    replace.busyBatchId = 'b_9'
    await settle()
    expect(byAction('undo-result-confirm')!.props.disabled).toBe(true)
    replace.busyBatchId = null
    await settle()

    // 返回：退回普通撤销按钮
    handler(byAction('undo-result-cancel')!, 'onClick')()
    await settle()
    expect(descendants(result()).some(n => n.props['data-state'] === 'undo-confirming')).toBe(false)
    expect(byAction('undo-result')).toBeDefined()

    // 再点两次：第二次才调 undo（带批次 ID）；冲突落地后确认态已清、就地展开冲突列表
    undo.mockResolvedValue({
        status:             'conflict',
        conflicts:          [
            { fragmentId: 'fr_9', sceneId: 'sc_9', chapterTitle: '雾起', reason: '正文指纹不符' },
        ],
        message:            '1 个片段与撤销记录不符，本次撤销没有执行',
        changedFragmentIds: [],
    })
    handler(byAction('undo-result')!, 'onClick')()
    await settle()
    handler(byAction('undo-result-confirm')!, 'onClick')()
    await settle()
    await settle()

    expect(undo).toHaveBeenCalledTimes(1)
    expect(undo).toHaveBeenCalledWith('b_1')
    expect(descendants(result()).find(n => n.props['data-state'] === 'conflict')!.content)
        .toContain('雾起 · 正文指纹不符')
    expect(byAction('undo-result'), '冲突后应回到普通撤销按钮').toBeDefined()
})

it('applied + 撤销冲突：就地展开冲突片段列表（章节 + 原因）', async() => {
    const { replace, result, byAction } = await mountResult()
    replace.lastOutcome = {
        status:             'applied',
        batch:              REPLACE_BATCHES[0]!,
        changedFragmentIds: [],
    }
    await settle()

    vi.spyOn(replace, 'undo').mockResolvedValue({
        status:             'conflict',
        conflicts:          [
            { fragmentId: 'fr_9', sceneId: 'sc_9', chapterTitle: '雾起', reason: '正文指纹与撤销批次不符' },
        ],
        message:            '1 个片段与撤销记录不符，本次撤销没有执行',
        changedFragmentIds: [],
    })
    handler(byAction('undo-result')!, 'onClick')()
    await settle()
    handler(byAction('undo-result-confirm')!, 'onClick')()
    await settle()

    const conflicts = descendants(result()).find(n => n.props['data-state'] === 'conflict')!
    expect(conflicts.content).toContain('本次撤销没有执行')
    expect(conflicts.content).toContain('雾起 · 正文指纹与撤销批次不符')
})

it('stale：提示这次执行没有进行，请重新预览', async() => {
    const { replace, result } = await mountResult()
    replace.lastOutcome = { status: 'stale', changedFragmentIds: ['fr_1'] }
    await settle()

    expect(result().props['data-status']).toBe('stale')
    expect(result().content).toContain('这次执行没有进行')
})

it('failed：batch 为 null →「未写入任何内容」；无恢复入口', async() => {
    const { replace, result, byAction, onViewBatch } = await mountResult()
    replace.lastOutcome = { status: 'failed', batch: null, message: '盘面校验失败', changedFragmentIds: [] }
    await settle()

    expect(result().content).toContain('盘面校验失败')
    expect(result().content).toContain('未写入任何内容')
    expect(byAction('view-batch')).toBeUndefined()
    void onViewBatch
})

it('failed + rolledBack →「本批次已写入的内容已全部回滚」+ 不做安全承诺；无恢复入口', async() => {
    const { replace, result, byAction } = await mountResult()
    replace.lastOutcome = { status: 'failed', batch: REPLACE_BATCHES[5]!, message: REPLACE_BATCHES[5]!.message!, changedFragmentIds: [] }
    await settle()

    expect(result().content).toContain('本批次已写入的内容已全部回滚')
    expect(result().content).toContain('以上方说明为准')
    expect(result().content).not.toContain('正文未改动')
    expect(byAction('view-batch')).toBeUndefined()
})

it('failed + failedPartial →「批次未完成，需人工处理」+ 进入历史恢复', async() => {
    const { replace, result, byAction, onViewBatch } = await mountResult()
    replace.lastOutcome = { status: 'failed', batch: REPLACE_BATCHES[4]!, message: REPLACE_BATCHES[4]!.message!, changedFragmentIds: ['fr_1', 'fr_2'] }
    await settle()

    expect(result().content).toContain('批次未完成，需人工处理：按上方说明核对片段与保全文件')
    handler(byAction('view-batch')!, 'onClick')()
    expect(onViewBatch).toHaveBeenCalledWith('b_5')
})

// ── 真实回执形态：外部稿件竞态的失败说明（保全路径 + 需人工处理） ──────────

const RACED_SAVED_PATH = '/tmp/x/.novelstudio/replace/raced/f_0001.1.md'

it('failed + 外部稿件竞态（failedPartial、一处未写）→ 保全路径完整显示 + 需人工处理，不做安全承诺', async() => {
    const { replace, result, byAction, onViewBatch } = await mountResult()
    replace.lastOutcome = {
        status:             'failed',
        batch:              { ...REPLACE_BATCHES[4]!, writtenFragments: 0 },
        message:            `第 1 个片段在提交前被外部修改，未覆盖；目标位置状态不确定（换回失败），外部内容已保全到 ${RACED_SAVED_PATH}，需人工处理`,
        changedFragmentIds: [],
    }
    await settle()

    // 保全路径全文可见（不在行内被截断）
    expect(result().content).toContain(RACED_SAVED_PATH)
    expect(result().content).toContain('需人工处理')

    // 状态不确定时不出现安全承诺
    expect(result().content).not.toContain('正文未改动')
    expect(result().content).not.toContain('已全部回滚')

    // 说明行换醒目警示样式（data-state 仍是 failed-note，醒目另记 data-manual）
    expect(descendants(result()).find(n => n.props['data-state'] === 'failed-note')!.props['data-manual']).toBe('true')

    // failedPartial 保留进入历史恢复的入口
    handler(byAction('view-batch')!, 'onClick')()
    expect(onViewBatch).toHaveBeenCalledWith('b_5')
})

it('failed + rolledBack + 外部内容已保留 → 不宣称「正文未改动」', async() => {
    const { replace, result } = await mountResult()
    replace.lastOutcome = {
        status:             'failed',
        batch:              REPLACE_BATCHES[5]!,
        message:            '第 1 个片段在提交前被外部修改，回退完成，外部内容已保留',
        changedFragmentIds: [],
    }
    await settle()

    expect(result().content).toContain('外部内容已保留')
    expect(result().content).not.toContain('正文未改动')
})

it('failed + 连续两份外部稿 →「另一份外部版本已保存到」路径完整显示', async() => {
    const { replace, result } = await mountResult()
    replace.lastOutcome = {
        status:             'failed',
        batch:              { ...REPLACE_BATCHES[4]!, writtenFragments: 0 },
        message:            `第 1 个片段在提交前被外部修改，未覆盖；目标位置状态不确定（换回失败），外部内容已保全到 ${RACED_SAVED_PATH}，`
            + '另一份外部版本已保存到 /tmp/x/.novelstudio/replace/raced/f_0001.2.md，需人工处理',
        changedFragmentIds: [],
    }
    await settle()

    expect(result().content).toContain(RACED_SAVED_PATH)
    expect(result().content).toContain('另一份外部版本已保存到 /tmp/x/.novelstudio/replace/raced/f_0001.2.md')
})

it('failed + 批次带保全副本 → 说明行下追加「副本位置见修改记录」指引；无副本不出现', async() => {
    const { replace, result } = await mountResult()
    replace.lastOutcome = {
        status:             'failed',
        batch:              RACED_SAVE_BATCH,
        message:            '第 1 个片段在提交前被外部修改，未覆盖；外部内容已保全，需人工处理',
        changedFragmentIds: [],
    }
    await settle()

    const note = result().querySelector('[data-state="preserved-note"]')
    expect(note, '失败回执带保全副本时应给出历史入口指引').toBeDefined()
    expect(note!.content).toContain('见修改记录')

    // 对照：failed 且无副本（旧批次形态）不出现指引
    const second = await mountResult()
    second.replace.lastOutcome = {
        status:             'failed',
        batch:              REPLACE_BATCHES[5]!,
        message:            REPLACE_BATCHES[5]!.message!,
        changedFragmentIds: [],
    }
    await settle()
    expect(second.result().querySelector('[data-state="preserved-note"]')).toBeUndefined()
})

// ── 副本记录没写进盘上清单（recordSaved === false）：历史里找不到副本，不能再
//    指引用户去修改记录找，当场逐份列出完整路径 ──────────────────────────────

it('recordSaved === false + 1 份副本：不出现「副本位置见修改记录」指引，改为醒目警示并列出片段 ID 与完整路径', async() => {
    const { replace, result } = await mountResult()
    replace.lastOutcome = {
        status:             'failed',
        batch:              UNSAVED_RECORD_BATCH,
        message:            UNSAVED_RECORD_BATCH.message!,
        changedFragmentIds: [],
    }
    await settle()

    // 后端 message 原样显示（「历史记录保存失败…」那句由后端拼好，前端不再重复追加）
    expect(result().content).toContain(UNSAVED_RECORD_BATCH.message!)

    // 历史里找不到这些副本：不能再给「副本位置见修改记录」的指引
    expect(result().querySelector('[data-state="preserved-note"]')).toBeUndefined()

    const unsaved = result().querySelector('[data-state="preserved-unsaved"]')
    expect(unsaved, '副本记录未落盘时应给出醒目警示').toBeDefined()
    expect(unsaved!.content).toContain('历史记录保存失败：以下 1 份外部稿件副本未记入修改记录，请立即按位置人工核对（不会自动写回）')

    // 片段 ID + 按规则算出的完整路径（相对路径是 Windows 反斜杠形态 → 规范化后拼上
    // workspace.root）+ 处理提示
    const li = unsaved!.querySelector('[data-copy="f_4001"]')
    expect(li, '每份副本一行，带片段 ID').toBeDefined()
    expect(li!.content).toContain('f_4001')
    expect(li!.content).toContain('/book/.novelstudio/replace/raced/f_4001.1.md')
    expect(li!.content).not.toContain('\\')
    expect(li!.content).toContain('请核对后自行合并')

    // 路径元素可选中复制（与历史页一致）：路径落在自己的元素上，该 class 的 SCSS
    // 声明 user-select: text（宿主没有 CSSOM，样式按源码钉住）
    const pathEl = li!.querySelector('[class="rp-result-copy-path"]')
    expect(pathEl, '路径应落在可选中的路径元素上').toBeDefined()
    expect(pathEl!.content).toBe('/book/.novelstudio/replace/raced/f_4001.1.md')
    expect(styleOf(SOURCES['./ReplaceResult.vue']!)).toMatch(/\.rp-result-copy-path\s*{[^}]*user-select:\s*text/)
})

it('recordSaved === false + 2 份副本（项目内相对路径 + 项目外绝对路径）：逐份列出两条路径，顺序与回执一致', async() => {
    const { replace, result } = await mountResult()
    const batch: BatchSummaryDto = {
        ...UNSAVED_RECORD_BATCH,
        preservedCopies: [...UNSAVED_RECORD_BATCH.preservedCopies!, UNSAVED_OUTSIDE_COPY],
    }
    replace.lastOutcome = { status: 'failed', batch, message: UNSAVED_RECORD_BATCH.message!, changedFragmentIds: [] }
    await settle()

    const unsaved = result().querySelector('[data-state="preserved-unsaved"]')!
    expect(unsaved.content).toContain('以下 2 份外部稿件副本')

    // 项目内的相对路径拼上项目根；项目外的绝对路径原样显示；顺序同回执
    const paths = unsaved.querySelectorAll('[class="rp-result-copy-path"]').map(n => n.content)
    expect(paths).toEqual(['/book/.novelstudio/replace/raced/f_4001.1.md', '/tmp/storystudio-raced/f_4002.1.md'])
    expect(unsaved.querySelectorAll('[data-copy]').map(n => n.props['data-copy'])).toEqual(['f_4001', 'f_4002'])
    expect(unsaved.querySelector('[data-copy="f_4002"]')!.content).toContain('请尽快取回核对')
})

it('recordSaved 缺省（undefined）/ 显式 true + 副本：仍显示「副本位置见修改记录」指引，不显示警示（兼容旧后端 / 旧回执形态）', async() => {
    const outcomeOf = (batch: BatchSummaryDto) => ({ status: 'failed' as const, batch, message: '外部内容已保全，需人工处理', changedFragmentIds: [] as string[] })

    const omitted = await mountResult()
    omitted.replace.lastOutcome = outcomeOf(RACED_SAVE_BATCH)
    await settle()
    expect(omitted.result().querySelector('[data-state="preserved-note"]')).toBeDefined()
    expect(omitted.result().querySelector('[data-state="preserved-unsaved"]')).toBeUndefined()
    expect(omitted.result().content).not.toContain('历史记录保存失败')

    const explicit = await mountResult()
    explicit.replace.lastOutcome = outcomeOf({ ...RACED_SAVE_BATCH, recordSaved: true })
    await settle()
    expect(explicit.result().querySelector('[data-state="preserved-note"]')).toBeDefined()
    expect(explicit.result().querySelector('[data-state="preserved-unsaved"]')).toBeUndefined()
})

it('recordSaved === false 但没有副本：既无指引也无警示（没有副本可列）', async() => {
    const { replace, result } = await mountResult()
    replace.lastOutcome = {
        status:             'failed',
        batch:              { ...REPLACE_BATCHES[5]!, recordSaved: false },
        message:            REPLACE_BATCHES[5]!.message!,
        changedFragmentIds: [],
    }
    await settle()

    expect(result().querySelector('[data-state="preserved-note"]')).toBeUndefined()
    expect(result().querySelector('[data-state="preserved-unsaved"]')).toBeUndefined()
})

it('回执落地就预核对草稿：撤销按钮一开始就禁用并显示原因，点击不进入确认态、不发撤销请求', async() => {
    const { replace, workspace, result, byAction } = await mountResult()

    // 预核对链路：详情里 fr_1 会被撤销写回，而它有未保存草稿
    vi.spyOn(workspace, 'draftStateOf').mockReturnValue('dirty')
    bridge.invoke.mockImplementation(async(cmd: string) => {
        if (cmd === 'replace_batch_detail') return UNDO_DETAIL

        throw new Error(`unexpected: ${cmd}`)
    })
    const undo = vi.spyOn(replace, 'undo')
    replace.lastOutcome = appliedOutcome()
    await settle()
    await flushAsync() // 等 prepareBatchOperations 的详情链路落地

    // 回执一落地撤销按钮就禁用并给出原因
    expect(byAction('undo-result')!.props.disabled).toBe(true)
    expect(descendants(result()).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('未保存的修改')

    // 点击不进入确认态、不发撤销请求
    handler(byAction('undo-result')!, 'onClick')()
    await settle()
    expect(descendants(result()).some(n => n.props['data-state'] === 'undo-confirming')).toBe(false)
    expect(undo).not.toHaveBeenCalled()
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_undo')).toBe(false)

    // 草稿处理完（store 解除记录；解除触发由 store 层用例覆盖）→ 按钮恢复可用
    replace.batchBlocks.delete('b_1:undo')
    await settle()
    expect(byAction('undo-result')!.props.disabled).toBe(false)
    expect(descendants(result()).some(n => n.props['data-state'] === 'blocked')).toBe(false)
})

it('确认态中出现草稿（点击间隙）：第二次点击仍被拦，确认态复位、按钮转禁用', async() => {
    const { replace, workspace, result, byAction } = await mountResult()
    let draftState: 'dirty' | null = null
    vi.spyOn(workspace, 'draftStateOf').mockImplementation(() => draftState)
    bridge.invoke.mockImplementation(async(cmd: string) => {
        if (cmd === 'replace_batch_detail') return UNDO_DETAIL

        throw new Error(`unexpected: ${cmd}`)
    })
    const undo = vi.spyOn(replace, 'undo')
    replace.lastOutcome = appliedOutcome()
    await settle()
    await flushAsync()

    // 无草稿：预核对放行，第一次点击进入确认态
    expect(byAction('undo-result')!.props.disabled).toBe(false)
    handler(byAction('undo-result')!, 'onClick')()
    await settle()
    expect(descendants(result()).find(n => n.props['data-state'] === 'undo-confirming')).toBeDefined()

    // 点击间隙用户又改了片段：store 兜底核对拦下第二次点击（撤销请求不发出）
    draftState = 'dirty'
    handler(byAction('undo-result-confirm')!, 'onClick')()
    await flushAsync()
    expect(undo).toHaveBeenCalledTimes(1) // 点击走到了 store（兜底闸门在 undo 内部核对）
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_undo')).toBe(false)
    expect(descendants(result()).some(n => n.props['data-state'] === 'undo-confirming')).toBe(false)
    expect(byAction('undo-result')!.props.disabled).toBe(true)
    expect(descendants(result()).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('未保存的修改')
})

it('阻止按批次 + 动作记：别的批次或别的动作不拦本回执的撤销；冲突给对应文案', async() => {
    const { replace, result, byAction } = await mountResult()
    const undo = vi.spyOn(replace, 'undo')
    replace.lastOutcome = appliedOutcome()
    await settle()

    replace.batchBlocks.set('b_1:undo', {
        batchId: 'b_1',
        kind:    'undo',
        ids:     ['fr_1'],
        states:  { fr_1: 'conflict' },
        reason:  '有 1 个片段存在未解决的修改冲突，请先处理',
    })
    await settle()
    expect(byAction('undo-result')!.props.disabled).toBe(true)
    expect(descendants(result()).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('冲突')
    handler(byAction('undo-result')!, 'onClick')()
    expect(undo).not.toHaveBeenCalled() // 被拦时不进入确认态
    expect(descendants(result()).some(n => n.props['data-state'] === 'undo-confirming')).toBe(false)

    // 清掉本回执的阻止后，同批次不同动作、别的批次的记录都不拦本回执的撤销
    replace.batchBlocks.delete('b_1:undo')
    replace.batchBlocks.set('b_1:complete', {
        batchId: 'b_1',
        kind:    'complete',
        ids:     ['fr_1'],
        states:  { fr_1: 'conflict' },
        reason:  '有 1 个片段存在未解决的修改冲突，请先处理',
    })
    replace.batchBlocks.set('b_9:undo', {
        batchId: 'b_9',
        kind:    'undo',
        ids:     ['fr_9'],
        states:  { fr_9: 'conflict' },
        reason:  '有 1 个片段存在未解决的修改冲突，请先处理',
    })
    await settle()
    expect(byAction('undo-result')!.props.disabled).toBe(false)
    expect(descendants(result()).some(n => n.props['data-state'] === 'blocked')).toBe(false)
})

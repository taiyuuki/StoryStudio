// @vitest-environment merge-test
// 执行结果面板 — applied / stale / failed 三种回执的文案与动作（真实 replace store）
//
// 钉住的契约：applied 显示批次统计 + 「查看修改记录」（上抛 viewBatch）+ 「撤销
// 本次替换」（调 undo(batch.id)，冲突就地展开冲突片段列表）；stale 提示未执行；
// failed 按批次状态给三种说明（未写入任何内容 / 已全部回滚 / 部分片段需人工处理，
// 后者给进入历史恢复的入口）。
import { h } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    }),
}))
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
import { REPLACE_BATCHES } from './replace.fixture'
import { HostNode, descendants, handler, renderer, settle } from './host'
import { useReplaceStore } from '@/stores/replace'

async function mountResult() {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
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

    return { root, replace, result, byAction, onViewBatch }
}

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
        status:    'conflict',
        conflicts: [
            { fragmentId: 'fr_9', sceneId: 'sc_9', chapterTitle: '雾起', reason: '正文指纹不符' },
        ],
        message: '1 个片段与撤销记录不符，本次撤销没有执行',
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
        status:    'conflict',
        conflicts: [
            { fragmentId: 'fr_9', sceneId: 'sc_9', chapterTitle: '雾起', reason: '正文指纹与撤销批次不符' },
        ],
        message: '1 个片段与撤销记录不符，本次撤销没有执行',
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
    replace.lastOutcome = { status: 'failed', batch: null, message: '盘面校验失败' }
    await settle()

    expect(result().content).toContain('盘面校验失败')
    expect(result().content).toContain('未写入任何内容')
    expect(byAction('view-batch')).toBeUndefined()
    void onViewBatch
})

it('failed + rolledBack →「已全部回滚，正文未改动」；无恢复入口', async() => {
    const { replace, result, byAction } = await mountResult()
    replace.lastOutcome = { status: 'failed', batch: REPLACE_BATCHES[5]!, message: REPLACE_BATCHES[5]!.message! }
    await settle()

    expect(result().content).toContain('已全部回滚，正文未改动')
    expect(byAction('view-batch')).toBeUndefined()
})

it('failed + failedPartial →「部分片段已写入，需人工处理」+ 进入历史恢复', async() => {
    const { replace, result, byAction, onViewBatch } = await mountResult()
    replace.lastOutcome = { status: 'failed', batch: REPLACE_BATCHES[4]!, message: REPLACE_BATCHES[4]!.message! }
    await settle()

    expect(result().content).toContain('部分片段已写入，需人工处理')
    handler(byAction('view-batch')!, 'onClick')()
    expect(onViewBatch).toHaveBeenCalledWith('b_5')
})

it('撤销被未保存草稿阻止（batchBlock 命中本批次）：按钮禁用、显示原因、确认态复位', async() => {
    const { replace, result, byAction } = await mountResult()
    replace.lastOutcome = {
        status:             'applied',
        batch:              REPLACE_BATCHES[0]!,
        changedFragmentIds: [],
    }
    await settle()

    // 先进入撤销确认态
    handler(byAction('undo-result')!, 'onClick')()
    await settle()
    expect(descendants(result()).find(n => n.props['data-state'] === 'undo-confirming')).toBeDefined()

    // store 侧草稿防线命中 b_1（撤销会把片段写回，草稿会被顶掉）
    replace.batchBlock = {
        batchId: 'b_1',
        ids:     ['fr_1'],
        states:  { fr_1: 'dirty' },
        reason:  '有 1 个片段存在未保存的修改，请先保存或处理后再替换',
    }
    await settle()

    // 确认态复位；普通撤销按钮禁用 + 原因可见
    expect(descendants(result()).some(n => n.props['data-state'] === 'undo-confirming')).toBe(false)
    expect(byAction('undo-result')!.props.disabled).toBe(true)
    expect(descendants(result()).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('未保存的修改')

    // 草稿处理完（store 清空 batchBlock）→ 按钮恢复可用，原因退场
    replace.batchBlock = null
    await settle()
    expect(byAction('undo-result')!.props.disabled).toBe(false)
    expect(descendants(result()).some(n => n.props['data-state'] === 'blocked')).toBe(false)
})

it('冲突草稿阻止给对应文案；阻止只命中对应批次', async() => {
    const { replace, result, byAction } = await mountResult()
    replace.lastOutcome = {
        status:             'applied',
        batch:              REPLACE_BATCHES[0]!,
        changedFragmentIds: [],
    }
    await settle()

    replace.batchBlock = {
        batchId: 'b_1',
        ids:     ['fr_1'],
        states:  { fr_1: 'conflict' },
        reason:  '有 1 个片段存在未解决的修改冲突，请先处理',
    }
    await settle()
    expect(byAction('undo-result')!.props.disabled).toBe(true)
    expect(descendants(result()).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('冲突')

    // batchBlock 指向别的批次：本回执的撤销不受影响
    replace.batchBlock = {
        batchId: 'b_9',
        ids:     ['fr_9'],
        states:  { fr_9: 'conflict' },
        reason:  '有 1 个片段存在未解决的修改冲突，请先处理',
    }
    await settle()
    expect(byAction('undo-result')!.props.disabled).toBe(false)
    expect(descendants(result()).some(n => n.props['data-state'] === 'blocked')).toBe(false)
})

// @vitest-environment merge-test
// 修改历史 — 打开即拉取 / 列表字段与状态徽标 / 展开详情 / 撤销与恢复入口 /
// 内联二次确认 / 冲突片段列表 / 失败说明就地展开 / 拉取失败重试 / 保全的外部
// 稿件副本（行提示 + 展开详情的完整路径与人工核对提示）（真实 replace store）
//
// 钉住的契约：挂载即 loadHistory；行内显示时间、query → replacement（正则 /
// 区分大小写小标）、范围与统计、状态徽标（已替换 / 已撤销 / 已回滚 / 未完成
// 已写入 N / M / 需人工处理），撤销批次前缀「撤销了」；展开按需拉批次明细
// （片段 + 逐片段状态）；「撤销」只给 applied + replace；未完成 / 需人工处理给
// 「继续写入 / 回退已写入部分」并内联二次确认；busyBatchId 在途禁用转圈；冲突
// 就地展开冲突片段（章节 + 原因）；撤销 / 恢复返回 failed 就地展开失败说明全文
// （含保全路径与「需人工处理」）并重拉明细；historyError 显示错误与重试；
// expandId 进入即展开对应批次；批次带 preservedCopies 时行内给出「已保全 N 份
// 外部稿件副本」提示，展开详情按片段列出副本完整路径与 note（数据优先取详情，
// 详情未返回前用行数据；路径以当前项目位置为准——绝对路径原样显示、相对路径拼
// 当前 workspace.root，旧记录里的 Windows 反斜杠相对路径先按 `/` 规范化，
// absolutePath 仅在拿不到工作区根时兜底；数据只来自接口，重挂 / 重开重拉仍可见；
// 只展示不写回）。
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
import ReplaceHistory from './ReplaceHistory.vue'
import { PARTIAL_ROLLBACK_BATCH, PARTIAL_ROLLBACK_DETAIL, RACED_SAVE_BATCH, RACED_SAVE_DETAIL, REPLACE_BATCHES, REPLACE_BATCH_DETAIL } from './replace.fixture'
import { HostNode, descendants, flushAsync, handler, pending, renderer, settle } from './host'
import type { BatchDetailDto } from '@/api/backend'
import type { SaveState } from '@/stores/fragmentSaves'
import { useReplaceStore } from '@/stores/replace'
import { useWorkspaceStore } from '@/stores/workspace'

const detailOf = (batchId: string): BatchDetailDto =>
    batchId === 'b_1'
        ? REPLACE_BATCH_DETAIL
        : {
            summary:       REPLACE_BATCHES.find(b => b.id === batchId)!,
            fragments:     [],
            actionTargets: { undo: [], complete: [], rollback: [] },
        }

function defaultInvoke(cmd: string, args: { batchId?: string } = {}): Promise<unknown> {
    if (cmd === 'replace_batches') return Promise.resolve(REPLACE_BATCHES)
    if (cmd === 'replace_batch_detail') return Promise.resolve(detailOf(args.batchId ?? ''))

    return Promise.reject(new Error(`unexpected: ${cmd}`))
}

async function mountHistory(opts: {
    expandId?: string | null
    setup?:    (replace: ReturnType<typeof useReplaceStore>, workspace: ReturnType<typeof useWorkspaceStore>) => void
} = {}) {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    const workspace = useWorkspaceStore()
    workspace.root = '/book'
    opts.setup?.(replace, workspace)

    const root = new HostNode('root')
    const app = renderer.createApp({ render: () => h(ReplaceHistory, { expandId: opts.expandId ?? null }) })
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()
    await settle()

    const area = descendants(root).find(n => n.props['data-area'] === 'history')!
    const row = (batchId: string) => descendants(area).find(n => n.props['data-batch'] === batchId)

    return { area, replace, workspace, row }
}

function batchIdFromArgs(args: unknown): string {
    return (args as { batchId?: string }).batchId ?? ''
}

it('打开历史视图即拉取：列表渲染各状态批次与徽标', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { row } = await mountHistory()

    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_batches')).toBe(true)
    expect(row('b_1')).toBeDefined()

    // 行内容：query → replacement、范围与统计、正则 / 大小写小标
    expect(row('b_1')!.content).toContain('旧城')
    expect(row('b_1')!.content).toContain('新城')
    expect(row('b_1')!.content).toContain('全书 · 327 处 / 241 片段 / 86 章')

    // 状态徽标：各批次各一枚
    expect(row('b_1')!.content).toContain('已替换')
    expect(row('b_2')!.content).toContain('已撤销')
    expect(row('b_4')!.content).toContain('未完成（已写入 10 / 24）')
    expect(row('b_5')!.content).toContain('需人工处理')
    expect(row('b_5')!.content).toContain('正则')
    expect(row('b_5')!.content).toContain('区分大小写')
    expect(row('b_6')!.content).toContain('已回滚')

    // 撤销批次（kind = undo）前缀「撤销了」
    expect(row('b_3')!.content).toContain('撤销了')
})

it('「撤销」只给 applied + replace 的批次；未完成批次给恢复入口', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area } = await mountHistory()

    expect(descendants(area).find(n => n.props['data-action'] === 'undo:b_1')).toBeDefined()
    expect(descendants(area).find(n => n.props['data-action'] === 'undo:b_2')).toBeUndefined()
    expect(descendants(area).find(n => n.props['data-action'] === 'undo:b_3')).toBeUndefined()

    expect(descendants(area).find(n => n.props['data-action'] === 'recover-ask:b_4:complete')).toBeDefined()
    expect(descendants(area).find(n => n.props['data-action'] === 'recover-ask:b_4:rollback')).toBeDefined()
    expect(descendants(area).find(n => n.props['data-action'] === 'recover-ask:b_5:complete')).toBeDefined()
    expect(descendants(area).find(n => n.props['data-action'] === 'recover-ask:b_6:complete')).toBeUndefined()
})

it('已 applied 的撤销批次（kind = undo）不渲染 [撤销]，徽标仍是「已撤销」', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area, row } = await mountHistory()

    // b_3：state = applied 且 kind = undo。撤销一笔撤销批次没有意义——后端会拒绝，
    // 按钮不该出现；整个动作行（撤销 / 恢复入口的容器）都不给这一批次渲染
    const rowNode = row('b_3')!
    expect(descendants(area).find(n => n.props['data-action'] === 'undo:b_3')).toBeUndefined()
    expect(descendants(rowNode).find(n => n.props['data-actions'] === 'b_3')).toBeUndefined()

    // 完成态徽标照常：「已撤销」
    const badge = descendants(rowNode).find(n => n.props['data-badge'] === 'ok')!
    expect(badge, 'applied 的撤销批次应有完成态徽标').toBeDefined()
    expect(badge.props['data-state']).toBe('applied')
    expect(badge.content).toBe('已撤销')
    expect(rowNode.content).toContain('撤销了')

    // 对照：b_1（applied + replace）照常有 [撤销]
    expect(descendants(area).find(n => n.props['data-action'] === 'undo:b_1')).toBeDefined()
})

it('展开行：按需拉批次明细，逐片段状态渲染；再点收起', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area, row } = await mountHistory()

    handler(row('b_1')!.querySelector('[data-action="toggle:b_1"]')!, 'onClick')()
    await settle()
    await settle()

    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_batch_detail')).toBe(true)
    expect(descendants(area).find(n => n.props['data-detail'] === 'b_1')).toBeDefined()
    const frag = descendants(area).find(n => n.props['data-frag'] === 'fr_1')!
    expect(frag.content).toContain('雾起')
    expect(frag.content).toContain('2 处')
    expect(frag.content).toContain('冲突')

    handler(row('b_1')!.querySelector('[data-action="toggle:b_1"]')!, 'onClick')()
    await settle()
    expect(descendants(area).find(n => n.props['data-detail'] === 'b_1')).toBeUndefined()
})

it('恢复入口内联二次确认：第一次点击不请求，第二次才调 recover；busyBatchId 禁用转圈', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area, replace, row } = await mountHistory()

    const ask = () => row('b_4')!.querySelector('[data-action="recover-ask:b_4:complete"]')!
    handler(ask(), 'onClick')()
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_recover')).toBe(false)
    await settle()
    expect(row('b_4')!.content).toContain('继续写入剩余片段？')

    handler(row('b_4')!.querySelector('[data-action="recover:b_4:complete"]')!, 'onClick')()
    await flushAsync()
    const recoverCall = bridge.invoke.mock.calls.find(c => c[0] === 'replace_recover')
    expect(recoverCall, '确认后才发恢复请求').toBeDefined()
    expect((recoverCall![1] as { batchId: string }).batchId).toBe('b_4')

    // 在途批次：所有动作按钮禁用，撤销按钮转圈（先把上一次恢复的回执等完，
    // 免得 store 的 finally 把 busyBatchId 清掉）
    replace.busyBatchId = 'b_9'
    await settle()
    expect(ask().props.disabled).toBe(true)

    const undoBtn = descendants(area).find(n => n.props['data-action'] === 'undo:b_1')!
    expect(undoBtn.props.disabled).toBe(true)
    expect(descendants(undoBtn).some(n => String(n.props.class ?? '').includes('fa-spin'))).toBe(false)
    replace.busyBatchId = 'b_1'
    await settle()
    expect(descendants(undoBtn).some(n => String(n.props.class ?? '').includes('fa-spin'))).toBe(true)
    replace.busyBatchId = null
})

it('撤销 / 恢复返回 conflict：就地展开冲突片段（章节 + 原因）', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_undo') {
            return Promise.resolve({
                status:             'conflict',
                conflicts:          [
                    { fragmentId: 'fr_9', sceneId: 'sc_9', chapterTitle: '雾起', reason: '正文指纹不符' },
                ],
                message:            '1 个片段与撤销记录不符，本次撤销没有执行',
                changedFragmentIds: [],
            })
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory()

    handler(descendants(area).find(n => n.props['data-action'] === 'undo:b_1')!, 'onClick')()
    await settle()
    handler(descendants(area).find(n => n.props['data-action'] === 'undo-confirm:b_1')!, 'onClick')()

    // 撤销链路含明细预取与历史重拉（store 内 void loadHistory），等整条 await 链落地
    await flushAsync()

    const conflicts = descendants(area).find(n => n.props['data-state'] === 'conflict')!
    expect(conflicts.content).toContain('本次撤销没有执行')
    expect(conflicts.content).toContain('雾起 · 正文指纹不符')

    // 撤销请求带了批次 ID
    const undoCall = bridge.invoke.mock.calls.find(c => c[0] === 'replace_undo')!
    expect(batchIdFromArgs(undoCall[1])).toBe('b_1')
    void row
})

// ── 撤销 / 恢复返回 failed：就地展开失败说明（保全路径 +「需人工处理」）+ 重拉明细 ──

const UNDO_FAILED_OUTCOME = {
    status:             'failed' as const,
    batch:              REPLACE_BATCHES[5]!,
    message:            '片段 fr_1：正文在撤销前被外部修改，未写回；外部内容已保全到 /tmp/x/.novelstudio/replace/undo/f_0001.1.md，需人工处理',
    changedFragmentIds: [] as string[],
}

it('撤销返回 failed：行内展开失败说明全文（保全路径 + 需人工处理），并重拉详情', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_undo') return Promise.resolve(UNDO_FAILED_OUTCOME)

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area } = await mountHistory()

    handler(descendants(area).find(n => n.props['data-action'] === 'undo:b_1')!, 'onClick')()
    await settle()
    handler(descendants(area).find(n => n.props['data-action'] === 'undo-confirm:b_1')!, 'onClick')()

    // 撤销链路含明细重拉与历史重拉（store 内 void loadHistory），等整条 await 链落地
    await flushAsync()

    // 就地展开该批次，说明全文可见
    const detail = descendants(area).find(n => n.props['data-detail'] === 'b_1')!
    expect(detail, '失败回执应展开该批次').toBeDefined()
    expect(detail.content).toContain('/tmp/x/.novelstudio/replace/undo/f_0001.1.md')
    expect(detail.content).toContain('需人工处理')

    // 重拉详情：预核对已拉过一次 b_1，失败后再拉一次
    const detailCalls = bridge.invoke.mock.calls.filter(c =>
        c[0] === 'replace_batch_detail' && batchIdFromArgs(c[1]) === 'b_1')
    expect(detailCalls.length, '失败后应重拉批次明细').toBeGreaterThanOrEqual(2)
})

it('恢复（续做）返回 failed：行内展开失败说明全文并重拉详情；conflict 结构不出现', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_recover' && (args as { action?: string }).action === 'complete') {
            return Promise.resolve({
                status:             'failed',
                batch:              REPLACE_BATCHES[4]!,
                message:            '片段 f_0003：续做时正文与预期不符，未写入；外部内容已保全到 /tmp/x/.novelstudio/replace/recover/f_0003.1.md，需人工处理',
                changedFragmentIds: [] as string[],
            })
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory()

    handler(row('b_4')!.querySelector('[data-action="recover-ask:b_4:complete"]')!, 'onClick')()
    await settle()
    handler(row('b_4')!.querySelector('[data-action="recover:b_4:complete"]')!, 'onClick')()
    await flushAsync()

    const detail = descendants(area).find(n => n.props['data-detail'] === 'b_4')!
    expect(detail, '失败回执应展开该批次').toBeDefined()
    expect(detail.content).toContain('/tmp/x/.novelstudio/replace/recover/f_0003.1.md')
    expect(detail.content).toContain('需人工处理')

    // failed 与 conflict 是两种回执：冲突列表结构不出现
    expect(descendants(area).find(n => n.props['data-state'] === 'conflict')).toBeUndefined()
})

it('恢复（回退）返回 failed：行内展开失败说明全文并重拉详情', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_recover' && (args as { action?: string }).action === 'rollback') {
            return Promise.resolve({
                status:             'failed',
                batch:              REPLACE_BATCHES[4]!,
                message:            '恢复中止：片段 f_0002 进度记录失败: 磁盘写入失败；外部内容已保全到 /tmp/x/.novelstudio/replace/recover/f_0002.1.md，需人工处理',
                changedFragmentIds: [] as string[],
            })
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory()

    handler(row('b_4')!.querySelector('[data-action="recover-ask:b_4:rollback"]')!, 'onClick')()
    await settle()
    handler(row('b_4')!.querySelector('[data-action="recover:b_4:rollback"]')!, 'onClick')()
    await flushAsync()

    const detail = descendants(area).find(n => n.props['data-detail'] === 'b_4')!
    expect(detail, '失败回执应展开该批次').toBeDefined()
    expect(detail.content).toContain('/tmp/x/.novelstudio/replace/recover/f_0002.1.md')
    expect(detail.content).toContain('需人工处理')
})

it('撤销内联二次确认：第一次点击只进入确认态，第二次才调 undo；返回退回；在途禁用', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_undo') {
            return Promise.resolve({
                status:             'conflict',
                conflicts:          [
                    { fragmentId: 'fr_9', sceneId: 'sc_9', chapterTitle: '雾起', reason: '正文指纹不符' },
                ],
                message:            '1 个片段与撤销记录不符，本次撤销没有执行',
                changedFragmentIds: [],
            })
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, replace, row } = await mountHistory()

    const undoBtn = () => row('b_1')!.querySelector('[data-action="undo:b_1"]')!

    // 第一次点击：只进入确认态，撤销请求未发
    handler(undoBtn(), 'onClick')()
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_undo')).toBe(false)
    await settle()
    expect(row('b_1')!.content).toContain('确认撤销？')
    const confirmBtn = () => row('b_1')!.querySelector('[data-action="undo-confirm:b_1"]')!
    expect(confirmBtn(), '确认态应有 [确认撤销]').toBeDefined()
    expect(descendants(area).find(n => n.props['data-action'] === 'undo-cancel:b_1')).toBeDefined()
    expect(undoBtn(), '进入确认态后普通撤销按钮退场').toBeUndefined()

    // 在途：确认按钮禁用（busyBatchId 在途时不可发起第二笔）
    replace.busyBatchId = 'b_9'
    await settle()
    expect(confirmBtn().props.disabled).toBe(true)
    replace.busyBatchId = null
    await settle()

    // 返回：退回普通撤销按钮
    handler(descendants(area).find(n => n.props['data-action'] === 'undo-cancel:b_1')!, 'onClick')()
    await settle()
    expect(row('b_1')!.content).not.toContain('确认撤销？')
    expect(undoBtn()).toBeDefined()

    // 再点两次：第二次才发撤销请求（带批次 ID）；冲突落地后确认态已清掉
    handler(undoBtn(), 'onClick')()
    await settle()
    handler(confirmBtn(), 'onClick')()
    await flushAsync()

    const undoCall = bridge.invoke.mock.calls.find(c => c[0] === 'replace_undo')!
    expect(batchIdFromArgs(undoCall[1])).toBe('b_1')
    expect(descendants(area).find(n => n.props['data-state'] === 'conflict')).toBeDefined()
    expect(undoBtn(), '冲突后应回到普通撤销按钮').toBeDefined()
    expect(row('b_1')!.content).not.toContain('确认撤销？')
})

it('historyError：显示错误与重试；重试成功后错误退场', async() => {
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'replace_batches' ? Promise.reject(new Error('读取失败')) : Promise.reject(new Error(`unexpected: ${cmd}`)))
    const { area, replace } = await mountHistory()

    const errorState = descendants(area).find(n => n.props['data-state'] === 'error')!

    // call 包装层把异常串成 String(err)，这里如实断言
    expect(errorState.content).toContain('暂时无法读取修改记录：Error: 读取失败')

    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    handler(descendants(area).find(n => n.props['data-action'] === 'history-retry')!, 'onClick')()
    await settle()
    await settle()

    expect(replace.historyError).toBe('')
    expect(descendants(area).find(n => n.props['data-batch'] === 'b_1')).toBeDefined()
})

it('expandId：进入历史即展开对应批次并拉明细，不自动进入撤销确认态', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area } = await mountHistory({ expandId: 'b_1' })

    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_batch_detail')).toBe(true)
    expect(descendants(area).find(n => n.props['data-detail'] === 'b_1')).toBeDefined()

    // 定位展开只展开详情：确认态必须由用户自己点出来
    expect(area.content).not.toContain('确认撤销？')
    expect(descendants(area).find(n => n.props['data-action'] === 'undo-confirm:b_1')).toBeUndefined()
})

it('列表落地即预核对草稿：撤销按钮一开始就禁用并显示原因，点击不进入确认态、不发撤销请求', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area, replace, row } = await mountHistory({

        // b_1 的详情里三个片段都会被撤销写回，全部视为有未保存草稿
        setup: (_r, ws) => { vi.spyOn(ws, 'draftStateOf').mockReturnValue('dirty') },
    })
    await flushAsync() // 等列表落地后的 prepareRow → prepareBatchOperations 链路

    expect(replace.batchBlockFor('b_1', 'undo')).not.toBeNull()
    const undoBtn = () => descendants(area).find(n => n.props['data-action'] === 'undo:b_1')!
    expect(undoBtn().props.disabled).toBe(true)
    expect(descendants(area).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('未保存的修改')

    // 点击不进入确认态、不发撤销请求
    handler(undoBtn(), 'onClick')()
    await settle()
    expect(row('b_1')!.content).not.toContain('确认撤销？')
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_undo')).toBe(false)
})

it('列表落地后对各行的可用动作预核对，同批次多动作只拉一次详情', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { replace } = await mountHistory({ setup: r => { vi.spyOn(r, 'prepareBatchOperations') } })
    await flushAsync()

    const prep = vi.mocked(replace.prepareBatchOperations)
    expect(prep).toHaveBeenCalledWith('b_1', ['undo'])
    expect(prep).toHaveBeenCalledWith('b_4', ['complete', 'rollback'])
    expect(prep).toHaveBeenCalledWith('b_5', ['complete', 'rollback'])

    // 无动作入口的批次不核对
    expect(prep).not.toHaveBeenCalledWith('b_2', expect.anything())
    expect(prep).not.toHaveBeenCalledWith('b_3', expect.anything())
    expect(prep).not.toHaveBeenCalledWith('b_6', expect.anything())

    // 每个批次只拉一次详情（b_4 的两个动作共用一次）
    const detailCalls = bridge.invoke.mock.calls.filter(c => c[0] === 'replace_batch_detail')
    expect(detailCalls.length).toBe(3)
})

it('同一批次回退被拦后续做仍可点并发出 recover(complete)：恢复动作互不影响', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { replace, row } = await mountHistory()

    // 未完成批次 b_4：已写入片段（回退会碰）有草稿 → 回退被拦
    replace.batchBlocks.set('b_4:rollback', {
        batchId: 'b_4',
        kind:    'rollback',
        ids:     ['fr_1'],
        states:  { fr_1: 'dirty' },
        reason:  '有 1 个片段存在未保存的修改，请先保存或处理后再替换',
    })
    await settle()

    expect(row('b_4')!.querySelector('[data-action="recover-ask:b_4:rollback"]')!.props.disabled).toBe(true)
    const completeAsk = row('b_4')!.querySelector('[data-action="recover-ask:b_4:complete"]')!
    expect(completeAsk.props.disabled).toBe(false) // 续做只写待写片段：不受回退的阻止影响
    expect(descendants(row('b_4')!).find(n => n.props['data-state'] === 'blocked')!.content)
        .toContain('未保存的修改')

    // 续做照常两次点击发出 recover(complete)
    handler(completeAsk, 'onClick')()
    await settle()
    handler(row('b_4')!.querySelector('[data-action="recover:b_4:complete"]')!, 'onClick')()
    await flushAsync()
    const call = bridge.invoke.mock.calls.find(c => c[0] === 'replace_recover')
    expect(call, '回退被拦时续做照常发出').toBeDefined()
    expect((call![1] as { batchId: string }).batchId).toBe('b_4')
    expect((call![1] as { action: string }).action).toBe('complete')
})

it('同一批次续做被拦后回退仍可点并发出 recover(rollback)：互不影响（反向）', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { replace, row } = await mountHistory()

    // 待写入片段（续做会碰）有草稿 → 续做被拦
    replace.batchBlocks.set('b_4:complete', {
        batchId: 'b_4',
        kind:    'complete',
        ids:     ['fr_2'],
        states:  { fr_2: 'dirty' },
        reason:  '有 1 个片段存在未保存的修改，请先保存或处理后再替换',
    })
    await settle()

    expect(row('b_4')!.querySelector('[data-action="recover-ask:b_4:complete"]')!.props.disabled).toBe(true)
    const rollbackAsk = row('b_4')!.querySelector('[data-action="recover-ask:b_4:rollback"]')!
    expect(rollbackAsk.props.disabled).toBe(false)

    handler(rollbackAsk, 'onClick')()
    await settle()
    handler(row('b_4')!.querySelector('[data-action="recover:b_4:rollback"]')!, 'onClick')()
    await flushAsync()
    const call = bridge.invoke.mock.calls.find(c => c[0] === 'replace_recover')
    expect(call, '续做被拦时回退照常发出').toBeDefined()
    expect((call![1] as { batchId: string }).batchId).toBe('b_4')
    expect((call![1] as { action: string }).action).toBe('rollback')
})

it('冲突草稿阻止恢复入口：按钮一开始就禁用并显示原因；别的批次照常', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area, replace, row } = await mountHistory()

    replace.batchBlocks.set('b_4:complete', {
        batchId: 'b_4',
        kind:    'complete',
        ids:     ['fr_1'],
        states:  { fr_1: 'conflict' },
        reason:  '有 1 个片段存在未解决的修改冲突，请先处理',
    })
    await settle()

    expect(row('b_4')!.querySelector('[data-action="recover-ask:b_4:complete"]')!.props.disabled).toBe(true)
    const blocked = descendants(row('b_4')!).find(n => n.props['data-state'] === 'blocked')!
    expect(blocked.content).toContain('冲突')

    // b_1 的撤销不受 b_4 的阻止影响
    expect(descendants(area).find(n => n.props['data-action'] === 'undo:b_1')!.props.disabled).toBe(false)
})

// ── 部分回滚批次（b_7）：续做 / 回退的操作目标来自后端 actionTargets ──────
//
// 权威目标：续做 complete = ['f_0001'(rolledBack), 'f_0003'(pending)]，回退
// rollback = ['f_0002'(written)]。草稿防线、按钮禁用与请求全按它来。

const PARTIAL_REASON: Record<string, string> = {
    dirty:    '未保存的修改',
    saving:   '正在保存',
    error:    '未保存的修改',
    conflict: '冲突',
}

/** 挂一份只含 b_7 的历史，草稿状态由 draftOf 按片段 ID 给出 */
async function mountPartialHistory(draftOf: (id: string) => SaveState | null) {
    bridge.invoke.mockImplementation(async(cmd: string, args: { batchId?: string } = {}) => {
        if (cmd === 'replace_batches') return Promise.resolve([PARTIAL_ROLLBACK_BATCH])
        if (cmd === 'replace_batch_detail') return Promise.resolve(PARTIAL_ROLLBACK_DETAIL)
        if (cmd === 'replace_recover') {
            return Promise.resolve({ status: 'recovered', batch: PARTIAL_ROLLBACK_BATCH, changedFragmentIds: ['f_0001', 'f_0003'] })
        }

        return Promise.reject(new Error(`unexpected: ${cmd}(${JSON.stringify(args)})`))
    })

    return mountHistory({

        // 草稿按片段 ID 给出：prepareBatchOperations 的草稿防线据它拦 / 放
        setup: (_r, ws) => { vi.spyOn(ws, 'draftStateOf').mockImplementation(draftOf) },
    })
}

for (const state of ['dirty', 'saving', 'error', 'conflict'] as const) {
    it(`f_0001（rolledBack）草稿 ${state}：续做一开始就禁用，点击不进确认态、不发请求`, async() => {
        const { replace, row } = await mountPartialHistory(id => id === 'f_0001' ? state : null)
        await flushAsync() // 等列表落地后的 prepareRow → prepareBatchOperations 链路

        // 续做目标含 rolledBack 的 f_0001 → 它的草稿拦下续做（旧推断只看
        // pending，会放行这批请求绕过草稿保护）
        expect(replace.batchBlockFor('b_7', 'complete')?.ids).toEqual(['f_0001'])
        expect(replace.batchBlockFor('b_7', 'complete')?.states.f_0001).toBe(state)
        const completeAsk = row('b_7')!.querySelector('[data-action="recover-ask:b_7:complete"]')!
        expect(completeAsk.props.disabled).toBe(true)
        expect(descendants(row('b_7')!).find(n => n.props['data-state'] === 'blocked')!.content)
            .toContain(PARTIAL_REASON[state])

        // 点击不进入确认态、不发请求
        handler(completeAsk, 'onClick')()
        await settle()
        expect(row('b_7')!.content).not.toContain('继续写入剩余片段？')
        expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_recover')).toBe(false)

        // 回退只碰 written 的 f_0002（无草稿）：不被 f_0001 的草稿拦
        expect(replace.batchBlockFor('b_7', 'rollback')).toBeNull()
        expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:rollback"]')!.props.disabled).toBe(false)
    })
}

it('只在 f_0002（written）有草稿：续做可用并发 recover(complete)，回退禁用', async() => {
    const { replace, row } = await mountPartialHistory(id => id === 'f_0002' ? 'dirty' : null)
    await flushAsync()

    expect(replace.batchBlockFor('b_7', 'complete')).toBeNull() // f_0002 不在续做目标里
    expect(replace.batchBlockFor('b_7', 'rollback')?.ids).toEqual(['f_0002'])
    const rollbackAsk = row('b_7')!.querySelector('[data-action="recover-ask:b_7:rollback"]')!
    expect(rollbackAsk.props.disabled).toBe(true)

    // 续做照常两次点击发出 recover(complete)
    const completeAsk = row('b_7')!.querySelector('[data-action="recover-ask:b_7:complete"]')!
    expect(completeAsk.props.disabled).toBe(false)
    handler(completeAsk, 'onClick')()
    await settle()
    handler(row('b_7')!.querySelector('[data-action="recover:b_7:complete"]')!, 'onClick')()
    await flushAsync()
    const call = bridge.invoke.mock.calls.find(c => c[0] === 'replace_recover')
    expect(call, 'written 的草稿不拦续做').toBeDefined()
    expect((call![1] as { batchId: string }).batchId).toBe('b_7')
    expect((call![1] as { action: string }).action).toBe('complete')
})

it('只在 f_0003（pending）有草稿：续做禁用，回退可用', async() => {
    const { replace, row } = await mountPartialHistory(id => id === 'f_0003' ? 'dirty' : null)
    await flushAsync()

    expect(replace.batchBlockFor('b_7', 'complete')?.ids).toEqual(['f_0003'])
    expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:complete"]')!.props.disabled).toBe(true)
    expect(replace.batchBlockFor('b_7', 'rollback')).toBeNull()
    expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:rollback"]')!.props.disabled).toBe(false)
})

it('无关片段（不在批次里）有草稿不拦：两个恢复入口都可用', async() => {
    const { replace, row } = await mountPartialHistory(id => id === 'f_9999' ? 'dirty' : null)
    await flushAsync()

    expect(replace.batchBlockFor('b_7', 'complete')).toBeNull()
    expect(replace.batchBlockFor('b_7', 'rollback')).toBeNull()
    expect(descendants(row('b_7')!).some(n => n.props['data-state'] === 'blocked')).toBe(false)
    expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:complete"]')!.props.disabled).toBe(false)
    expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:rollback"]')!.props.disabled).toBe(false)
})

it('草稿处理后阻止解除：续做按钮恢复可用', async() => {
    const { replace, row } = await mountPartialHistory(id => id === 'f_0001' ? 'dirty' : null)
    await flushAsync()
    expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:complete"]')!.props.disabled).toBe(true)

    // store 在草稿不再存在时自动解除（store 层用例覆盖解除触发）；这里钉
    // 解除后按钮与说明即时恢复
    replace.batchBlocks.delete('b_7:complete')
    await settle()

    expect(row('b_7')!.querySelector('[data-action="recover-ask:b_7:complete"]')!.props.disabled).toBe(false)
    expect(descendants(row('b_7')!).some(n => n.props['data-state'] === 'blocked')).toBe(false)
})

// ── 保全的外部稿件副本：历史里持久展示路径与人工核对提示 ──────────────────
//
// 后端把副本记录持久化进批次清单：行数据（replace_batches 每行）与详情
// （replace_batch_detail 的 summary）都带 preservedCopies，旧批次记录没有该
// 字段（undefined）。展示只读接口数据：切页 / 重挂 / 重开项目后重拉仍可见；
// 只展示，不提供自动写回入口。路径以当前项目位置为准：path 是绝对路径（项目
// 外，含 Windows 盘符 / UNC）原样显示，相对路径拼当前 workspace.root，
// absolutePath（保全时的旧位置）只在拿不到工作区根时兜底。

it('行提示：批次保全 2 份副本 → 行内出现「已保全 2 份外部稿件副本」与「需人工核对」', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { row } = await mountHistory()

    const hint = row('b_8')!.querySelector('[data-preserve-hint]')
    expect(hint, '带副本的批次行应有醒目提示').toBeDefined()
    expect(hint!.content).toContain('已保全 2 份外部稿件副本')
    expect(hint!.content).toContain('需人工核对')
})

it('旧批次（preservedCopies 缺失）：行内无副本提示，展开详情无副本列表，片段明细渲染与以前一致', async() => {
    bridge.invoke.mockImplementation((cmd, args) => defaultInvoke(cmd as string, args as { batchId?: string }))
    const { area, row } = await mountHistory()

    expect(row('b_1')!.querySelector('[data-preserve-hint]'), '无副本批次不给行提示').toBeUndefined()
    expect(row('b_5')!.querySelector('[data-preserve-hint]')).toBeUndefined()
    expect(row('b_1')!.content).not.toContain('已保全')

    handler(row('b_1')!.querySelector('[data-action="toggle:b_1"]')!, 'onClick')()
    await flushAsync()

    expect(area.querySelector('[data-preserved-copies]'), '旧批次详情无副本列表').toBeUndefined()
    expect(area.querySelector('[data-frag="fr_1"]'), '既有片段明细照旧渲染').toBeDefined()
})

it('展开详情：路径以当前项目位置为准——项目挪走后显示新位置的完整路径，旧 absolutePath 不再显示', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_batch_detail' && (args as { batchId?: string }).batchId === 'b_8') {
            return Promise.resolve(RACED_SAVE_DETAIL)
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory({

        // 项目已从保全时的 /vault/book-2024 挪到 /moved/book-2024（详情里的
        // absolutePath 是搬迁前的旧位置）
        setup: (_r, ws) => { ws.root = '/moved/book-2024' },
    })

    handler(row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()

    const copies = area.querySelector('[data-preserved-copies]')
    expect(copies, '展开详情应有副本列表').toBeDefined()

    // f_2001：path 是相对路径 → 拼当前项目位置，不显示保全时的旧绝对路径
    const li1 = copies!.querySelector('[data-copy="f_2001"]')
    expect(li1, '每份副本一行，带片段 ID').toBeDefined()
    expect(li1!.content).toContain('f_2001')
    expect(li1!.content).toContain('/moved/book-2024/.novelstudio/replace/raced/f_2001.1.md')
    expect(li1!.content).toContain('请核对后自行合并')

    // f_2002：项目外的副本，path 本身是绝对路径 → 原样显示，不与项目根拼接
    const li2 = copies!.querySelector('[data-copy="f_2002"]')
    expect(li2).toBeDefined()
    expect(li2!.content).toContain('/tmp/storystudio-raced/f_2002.1.md')
    expect(li2!.content).toContain('请尽快取回核对')

    // 路径全文落在 .rp-his-rows 容器内（验收按容器 innerText 断言文件名可见）；
    // 旧位置字符串不得出现
    const rows = area.querySelector('[class="rp-his-rows"]')
    expect(rows, '行列表容器应存在').toBeDefined()
    expect(rows!.content).toContain('f_2001.1.md')
    expect(rows!.content).toContain('f_2002.1.md')
    expect(rows!.content).not.toContain('/vault/book-2024')
})

it('Windows 盘符 / UNC 绝对路径不拼项目根；项目根末尾带分隔符时拼接只有一个 /', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_batch_detail' && (args as { batchId?: string }).batchId === 'b_8') {
            return Promise.resolve({
                summary:   {
                    ...RACED_SAVE_BATCH,
                    preservedCopies: [
                        { fragmentId: 'f_3001', path: 'C:\\Users\\x\\.tmp\\f.md', note: 'Windows 盘符绝对路径' },
                        { fragmentId: 'f_3002', path: '\\\\server\\share\\f.md', note: 'UNC 绝对路径' },
                        { fragmentId: 'f_3003', path: '.novelstudio/replace/raced/f_3003.md', note: '项目内相对路径' },
                    ],
                },
                fragments:     [],
                actionTargets: { undo: [], complete: [], rollback: [] },
            })
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory({

        // 项目根末尾带分隔符（Windows 项目常见写法）
        setup: (_r, ws) => { ws.root = '/moved/book-2024/' },
    })

    handler(row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()

    const li1 = area.querySelector('[data-copy="f_3001"]')
    expect(li1, 'Windows 盘符绝对路径原样显示').toBeDefined()
    expect(li1!.content).toContain('C:\\Users\\x\\.tmp\\f.md')
    expect(li1!.content).not.toContain('/moved/book-2024/C:')

    const li2 = area.querySelector('[data-copy="f_3002"]')
    expect(li2, 'UNC 绝对路径原样显示').toBeDefined()
    expect(li2!.content).toContain('\\\\server\\share\\f.md')
    expect(li2!.content).not.toContain('/moved/book-2024/\\')

    const li3 = area.querySelector('[data-copy="f_3003"]')
    expect(li3, '相对路径拼上项目根，末尾分隔符去重后只有一个 /').toBeDefined()
    expect(li3!.content).toContain('/moved/book-2024/.novelstudio/replace/raced/f_3003.md')
    expect(li3!.content).not.toContain('/moved/book-2024//')
})

it('workspace.root 拿不到（空）时兜底显示保全时的 absolutePath', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_batch_detail' && (args as { batchId?: string }).batchId === 'b_8') {
            return Promise.resolve(RACED_SAVE_DETAIL)
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, replace, workspace, row } = await mountHistory()

    // 先展开并缓存详情（detail 里的 absolutePath 是保全时的旧位置）
    handler(row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()
    expect(area.querySelector('[data-copy="f_2001"]')).toBeDefined()

    // 项目根拿不到（理论边界）：换根会触发 store 的会话重置清空历史，先把列表
    // 按接口同款数据补回；组件的展开态与详情缓存仍在
    workspace.root = ''
    await flushAsync()
    replace.history = REPLACE_BATCHES
    await settle()
    await settle()

    const li1 = area.querySelector('[data-copy="f_2001"]')
    expect(li1, 'root 为空时仍渲染副本列表').toBeDefined()
    expect(li1!.content).toContain('/vault/book-2024/.novelstudio/replace/raced/f_2001.1.md')
    const li2 = area.querySelector('[data-copy="f_2002"]')
    expect(li2).toBeDefined()
    expect(li2!.content).toContain('/tmp/storystudio-raced/f_2002.1.md')
})

it('详情未返回前先用行数据：项目内相对路径拼上 workspace.root 显示完整路径', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_batch_detail' && (args as { batchId?: string }).batchId === 'b_8') return pending()

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory()

    handler(row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await settle()
    await settle()

    // 详情还在加载（片段明细 loading 态），副本列表已按行数据渲染
    const copies = area.querySelector('[data-preserved-copies]')
    expect(copies, '详情未返回时也应按行数据渲染副本列表').toBeDefined()
    const li1 = copies!.querySelector('[data-copy="f_2001"]')
    expect(li1, '行数据无 absolutePath：相对路径拼上 workspace.root').toBeDefined()
    expect(li1!.content).toContain('/book/.novelstudio/replace/raced/f_2001.1.md')
    expect(li1!.content).toContain('f_2001')
    const li2 = copies!.querySelector('[data-copy="f_2002"]')
    expect(li2, '行数据的绝对路径直接显示').toBeDefined()
    expect(li2!.content).toContain('/tmp/storystudio-raced/f_2002.1.md')
})

it('重挂载（模拟切页 / 重开项目）：重新拉取同样的接口数据后提示与路径仍在', async() => {
    const mocks = (cmd: string, args: { batchId?: string } = {}): Promise<unknown> =>
        cmd === 'replace_batch_detail' && args.batchId === 'b_8'
            ? Promise.resolve(RACED_SAVE_DETAIL)
            : defaultInvoke(cmd, args)

    // 第一挂：展开 b_8，副本可见
    bridge.invoke.mockImplementation((cmd, args) => mocks(cmd as string, args as { batchId?: string }))
    const first = await mountHistory()
    handler(first.row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()
    expect(first.area.querySelector('[data-preserved-copies]')).toBeDefined()

    // 第二挂：全新 store 与组件实例，只靠接口数据 → 提示与完整路径仍在
    bridge.invoke.mockImplementation((cmd, args) => mocks(cmd as string, args as { batchId?: string }))
    const second = await mountHistory()
    handler(second.row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()

    const hint = second.row('b_8')!.querySelector('[data-preserve-hint]')
    expect(hint, '重挂后行提示仍在').toBeDefined()
    expect(hint!.content).toContain('已保全 2 份外部稿件副本')
    const li1 = second.area.querySelector('[data-copy="f_2001"]')
    expect(li1, '重挂后详情路径仍在（相对路径拼当前项目根）').toBeDefined()
    expect(li1!.content).toContain('/book/.novelstudio/replace/raced/f_2001.1.md')
    const li2 = second.area.querySelector('[data-copy="f_2002"]')
    expect(li2).toBeDefined()
    expect(li2!.content).toContain('/tmp/storystudio-raced/f_2002.1.md')
})

// ── 旧记录里的 Windows 反斜杠相对路径（`.novelstudio\replace\raced\x.md`）：
//    直接 root + '/' + path 拼出的路径在 macOS 上不存在，展示前按 `/` 规范化 ──────

/** 把 RACED_SAVE_DETAIL 里项目内副本（f_2001）的 path 换成旧记录的反斜杠相对形态 */
function detailWithWin32RelativePath(): BatchDetailDto {
    return {
        ...RACED_SAVE_DETAIL,
        summary:   {
            ...RACED_SAVE_DETAIL.summary,
            preservedCopies: RACED_SAVE_DETAIL.summary.preservedCopies!.map(c =>
                c.fragmentId === 'f_2001' ? { ...c, path: '.novelstudio\\replace\\raced\\f_2001.1.md' } : c),
        },
    }
}

it('旧记录的反斜杠相对路径：规范化后拼上项目根显示，行文本里不出现反斜杠', async() => {
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_batch_detail' && (args as { batchId?: string }).batchId === 'b_8') {
            return Promise.resolve(detailWithWin32RelativePath())
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory({ setup: (_r, ws) => { ws.root = '/books/书' } })

    handler(row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()

    const li = area.querySelector('[data-copy="f_2001"]')
    expect(li).toBeDefined()
    expect(li!.content).toContain('/books/书/.novelstudio/replace/raced/f_2001.1.md')

    // 行列表容器的文本里不得残留反斜杠（验收按容器文本定位路径）
    expect(area.querySelector('[class="rp-his-rows"]')!.content).not.toContain('\\')
})

// app 没装 @types/node（tsconfig 的 types 只有 vite/client），直接 import 'node:fs'
// 过不了 vue-tsc；借 importActual 的泛型给用到的几个函数最小签名（运行时拿到的
// 是真模块）
interface NodeFs {
    mkdtempSync:   (prefix: string) => string
    mkdirSync:     (path: string, options: { recursive: true }) => unknown
    writeFileSync: (path: string, data: string) => void
    readFileSync:  (path: string, encoding: 'utf8') => string
    rmSync:        (path: string, options: { recursive: true; force: true }) => void
}

it('按显示出的路径能实际读到副本：临时目录里的项目 + 反斜杠相对路径，显示路径真读得到文件', async() => {
    const fs = await vi.importActual<NodeFs>('node:fs')
    const { join } = await vi.importActual<{ join: (...parts: string[]) => string }>('node:path')
    const { tmpdir } = await vi.importActual<{ tmpdir: () => string }>('node:os')

    // 系统临时目录下建一个「项目」（名字带空格与中文），副本文件落在
    // .novelstudio/replace/raced/；用例结束清理整个临时目录
    const dir = fs.mkdtempSync(join(tmpdir(), 'storystudio-replace-'))
    onTestFinished(() => fs.rmSync(dir, { recursive: true, force: true }))
    const project = join(dir, '项目搬迁 测试')
    const raced = join(project, '.novelstudio', 'replace', 'raced')
    fs.mkdirSync(raced, { recursive: true })
    const written = '外部稿件：提交窗口内被外部保存覆盖的内容'
    fs.writeFileSync(join(raced, 'f_2001.1.md'), written)

    // 清单里的 path 是旧记录的反斜杠形态；工作区根指向这个临时项目
    bridge.invoke.mockImplementation((cmd, args) => {
        if (cmd === 'replace_batch_detail' && (args as { batchId?: string }).batchId === 'b_8') {
            return Promise.resolve(detailWithWin32RelativePath())
        }

        return defaultInvoke(cmd as string, args as { batchId?: string })
    })
    const { area, row } = await mountHistory({ setup: (_r, ws) => { ws.root = project } })

    handler(row('b_8')!.querySelector('[data-action="toggle:b_8"]')!, 'onClick')()
    await flushAsync()

    // 未规范化时显示的是 root + '/' + '.novelstudio\replace\…'，在 macOS 上不存在
    const shown = area.querySelector('[data-copy="f_2001"]')!.querySelector('[class="rp-his-copy-path"]')!.content
    expect(shown).not.toContain('\\')
    expect(fs.readFileSync(shown, 'utf8')).toBe(written)
})

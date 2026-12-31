// @vitest-environment merge-test
// 底部固定操作区 — 影响范围一句话 / 阻塞原因 / 过期重试 / 两步确认 / 在途转圈
// （真实 replace + workspace store）
//
// 钉住的契约：影响范围一句话的数字来自 impact（受影响命中 / 章 / 片段）；本地
// 草稿阻止时显示 blockReason 且「确认替换」禁用；stale 显示「请重新预览」+ 重试
// 按钮；第一次点击只进入确认态（确认 N 处？+ 返回），第二次才调 execute，返回
// 可退回；executing 时按钮转圈禁用；「取消」收起 ui.replaceOpen。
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
import ReplaceActionBar from './ReplaceActionBar.vue'
import { REPLACE_PLAN } from './replace.fixture'
import { HostNode, descendants, handler, renderer, settle } from './host'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

async function mountBar(opts: { blockDraft?: boolean } = {}) {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    bridge.invoke.mockReset()
    bridge.invoke.mockImplementation(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    const ui = useUiStore()
    const workspace = useWorkspaceStore()
    workspace.root = '/book'

    // 阻塞场景：受影响片段一律记为未保存草稿（须在计划就位前装好，block 计算
    // 结果才落到 spy 上）
    if (opts.blockDraft) {
        vi.spyOn(workspace, 'draftStateOf')
            .mockReturnValue(opts.blockDraft ? 'dirty' : null)
    }

    const root = new HostNode('root')
    const app = renderer.createApp(ReplaceActionBar)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    // 挂载后的首拍会话重置（flush pre）已跑完，这里再放计划，避免被 invalidate 清掉
    replace.plan = REPLACE_PLAN
    replace.selectAll()
    await settle()

    const bar = descendants(root).find(n => n.props['data-area'] === 'action-bar')!
    const byAction = (action: string) => descendants(bar).find(n => n.props['data-action'] === action)
    const confirmBtn = () => descendants(bar).filter(n => n.props['data-action'] === 'confirm')
        .at(-1)!

    return { bar, replace, ui, workspace, byAction, confirmBtn }
}

it('影响范围一句话：数字来自 impact（勾选全部 → 4 处 / 2 章 / 2 片段）', async() => {
    const { bar, replace } = await mountBar()

    expect(descendants(bar).find(n => n.props['data-state'] === 'impact')!.content)
        .toContain('即将替换 4 处内容，涉及 2 章、2 个片段。此次操作将自动创建恢复记录。')

    // 勾选减少 → 一句话跟着变
    replace.toggleMatch('fr_3#0', false)
    await settle()
    expect(bar.content).toContain('即将替换 3 处内容，涉及 1 章、1 个片段')
})

it('取消按钮收起 ui.replaceOpen；无勾选时确认禁用', async() => {
    const { bar, replace, ui, confirmBtn, byAction } = await mountBar()

    expect(confirmBtn().props.disabled).toBe(false)
    handler(byAction('cancel')!, 'onClick')()
    expect(ui.replaceOpen).toBe(false)

    replace.selectNone()
    await settle()
    expect(confirmBtn().props.disabled).toBe(true)
    expect(bar.content).toContain('在清单里勾选要替换的内容')
})

it('本地草稿阻止：显示 blockReason，确认按钮禁用', async() => {
    const { bar, byAction, confirmBtn } = await mountBar({ blockDraft: true })

    const note = descendants(bar).find(n => n.props['data-state'] === 'blocked')!

    // 只拦会被真正改写的片段（fr_2 的命中替换后无变化，不在写入范围）
    expect(note.content).toContain('2 个片段存在未保存的修改')
    expect(confirmBtn().props.disabled).toBe(true)
    void byAction
})

it('stale：提示「请重新预览」，重试按钮调 runPreview，确认禁用', async() => {
    const { bar, replace, byAction, confirmBtn } = await mountBar()

    replace.stale = true
    await settle()
    const note = descendants(bar).find(n => n.props['data-state'] === 'stale')!
    expect(note.content).toContain('预览后正文有了变化，请重新预览')
    expect(confirmBtn().props.disabled).toBe(true)

    const runPreview = vi.spyOn(replace, 'runPreview').mockResolvedValue()
    handler(byAction('repreview')!, 'onClick')()
    expect(runPreview).toHaveBeenCalledTimes(1)
})

it('二次确认：第一次点击只进入确认态，第二次才调 execute；返回可退回', async() => {
    const { bar, replace, byAction, confirmBtn } = await mountBar()

    const execute = vi.spyOn(replace, 'execute').mockResolvedValue(null)

    // 第一次点击：只出现「确认替换 4 夀？」+ 返回，execute 未被调
    handler(confirmBtn(), 'onClick')()
    expect(execute).not.toHaveBeenCalled()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')!.content)
        .toContain('确认替换 4 处？')
    expect(byAction('confirm-cancel')).toBeDefined()

    // 返回：退回普通确认按钮
    handler(byAction('confirm-cancel')!, 'onClick')()
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)
    expect(byAction('confirm-cancel')).toBeUndefined()

    // 再点两次：第二次真正执行
    handler(confirmBtn(), 'onClick')()
    handler(confirmBtn(), 'onClick')()
    expect(execute).toHaveBeenCalledTimes(1)
})

it('executing：确认按钮转圈禁用，文案「正在替换…」', async() => {
    const { replace, confirmBtn } = await mountBar()

    replace.executing = true
    await settle()

    expect(confirmBtn().props.disabled).toBe(true)
    const icon = descendants(confirmBtn()).find(n => String(n.props.class ?? '').includes('fa-spin'))
    expect(icon, '在途应转圈').toBeDefined()
    expect(confirmBtn().content).toContain('正在替换…')
})

it('确认态在 canExecute 翻 false 时退场：计划失效后回普通按钮，一次点击只进确认不执行', async() => {
    const { bar, replace, byAction, confirmBtn } = await mountBar()
    const execute = vi.spyOn(replace, 'execute').mockResolvedValue(null)

    // 进入确认态
    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()

    // 计划失效（invalidate 是条件变化的同步清场：旧计划不可能被执行）→
    // canExecute 翻 false → 确认态必须退场，不残留「确认替换 N 处？」
    replace.invalidate()
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)
    expect(byAction('confirm-cancel')).toBeUndefined()
    expect(confirmBtn().props.disabled).toBe(true)

    // 新计划就位后：一次点击只进入确认态、execute 未被调——
    // 用户没对新计划再点过一次「确认替换」，就不能执行它
    replace.plan = REPLACE_PLAN
    replace.selectAll()
    await settle()
    handler(confirmBtn(), 'onClick')()
    expect(execute).not.toHaveBeenCalled()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')!.content)
        .toContain('确认替换 4 处？')
})

it('重新预览换计划（selectionKey 变）→ 确认态自动退回第一步；再点只重新进入第二步，不执行', async() => {
    const { bar, replace, byAction, confirmBtn } = await mountBar()
    const execute = vi.spyOn(replace, 'execute').mockResolvedValue(null)

    // 全选进入确认态
    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()

    // 重新预览：新计划落地、勾选重置全选（planId 变了，selectionKey 跟着变）——
    // 数量与勾选都回到表面相同，但确认针对的是旧计划，必须退回第一步
    replace.plan = { ...REPLACE_PLAN, planId: 'plan_2' }
    replace.selectAll()
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)
    expect(byAction('confirm-cancel')).toBeUndefined()

    // 此时再点一次只是对新计划进入第二步，绝不执行
    handler(confirmBtn(), 'onClick')()
    expect(execute).not.toHaveBeenCalled()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')!.content)
        .toContain('确认替换 4 处？')
})

it('相同数量交换勾选（selectionKey 变）→ 退回第一步；第二次点击不执行', async() => {
    const { bar, replace, confirmBtn } = await mountBar()
    const execute = vi.spyOn(replace, 'execute').mockResolvedValue(null)

    // 4 处命中取消最后一处（fr_3#0）→ 3 处进入第二步
    replace.toggleMatch('fr_3#0', false)
    await settle()
    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()
    const keyAtConfirm = replace.selectionKey

    // 取消第 3 处（fr_1#2）、勾回第 4 处：数量仍是 3、canExecute 始终为 true，
    // 但实际选中集合已换——确认必须作废
    replace.toggleMatch('fr_1#2', false)
    replace.toggleMatch('fr_3#0', true)
    await settle()
    expect(replace.canExecute).toBe(true)
    expect(replace.impact.matches).toBe(3)
    expect(replace.selectionKey).not.toBe(keyAtConfirm)
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)

    // 双保险：第二次点击不执行（退回第一步）
    handler(confirmBtn(), 'onClick')()
    expect(execute).not.toHaveBeenCalled()
})

it('关闭工作台（ui.replaceOpen = false）确认态退回；重开仍在第一步', async() => {
    const { bar, ui, confirmBtn } = await mountBar()
    ui.replaceOpen = true

    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()

    // 工作台是 v-show 常驻挂载：关闭不卸载组件，确认态必须自己退场
    ui.replaceOpen = false
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)

    ui.replaceOpen = true
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)
})

it('切换会话（workspace.root 变）→ 计划清场，确认态退回第一步', async() => {
    const { bar, workspace, confirmBtn } = await mountBar()

    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()

    workspace.root = '/book2'
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeUndefined()
})

it('正常路径不回退：第二步中什么都不动，再点恰执行一次', async() => {
    const { bar, replace, confirmBtn } = await mountBar()
    const execute = vi.spyOn(replace, 'execute').mockResolvedValue(null)
    const keyAtConfirm = replace.selectionKey

    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()
    expect(replace.selectionKey).toBe(keyAtConfirm) // 指纹未变

    handler(confirmBtn(), 'onClick')()
    expect(execute).toHaveBeenCalledTimes(1)
})

it('预览在途：确认态退回第一步、canExecute false；点击不执行；预览落地后恢复可用', async() => {
    let resolvePreview!: (plan: typeof REPLACE_PLAN) => void
    const { bar, replace, confirmBtn } = await mountBar()

    // mountBar 里的默认 invoke 一律抛错；这里把预览换成挂起的回执
    bridge.invoke.mockImplementation(async(cmd: string) => {
        if (cmd === 'replace_preview') return new Promise<typeof REPLACE_PLAN>(resolve => { resolvePreview = resolve })

        throw new Error(`unexpected: ${cmd}`)
    })
    const execute = vi.spyOn(replace, 'execute').mockResolvedValue(null)

    // 进入第二步
    handler(confirmBtn(), 'onClick')()
    await settle()
    expect(descendants(bar).find(n => n.props['data-state'] === 'confirming')).toBeDefined()

    // 预览在途（旧计划尚未被顶掉）：[previewing, canExecute, 确认态] = [true, false, 无]
    replace.query = '旧城'
    void replace.runPreview()
    await settle()
    expect(replace.previewing).toBe(true)
    expect(replace.canExecute).toBe(false)
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)

    // 预览在途点击「确认替换」：不执行、也不进入确认态
    handler(confirmBtn(), 'onClick')()
    expect(execute).not.toHaveBeenCalled()
    await settle()
    expect(descendants(bar).some(n => n.props['data-state'] === 'confirming')).toBe(false)

    // 预览落地：等待态复位、按钮恢复可用（selectionKey 已换，确认从头来）
    resolvePreview({ ...REPLACE_PLAN, planId: 'plan_2' })
    await settle()
    expect(replace.previewing).toBe(false)
    expect(replace.canExecute).toBe(true)
})

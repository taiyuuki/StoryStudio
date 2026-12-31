// @vitest-environment merge-test
// 查找替换工作台根视图 — 空查找引导 / 防抖预览 / 预览错误 / 顶栏与模式切换 /
// Esc 关闭（真实 store + 真实子组件，HelpTip 换桩避开 element-plus 的样式入口）
//
// 钉住的契约：查找内容为空显示引导空态且不发预览；输入后 400ms 防抖自动预览
// （store 编排），previewError 红字显示后端错误；「历史」切换按钮进入历史视图
// （打开即拉取）并可返回；「关闭」收起 ui.replaceOpen；Esc 在视图内关闭（焦点
// 在输入控件里时例外）；结果面板的「查看修改记录」切历史并展开该批次。
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))
vi.mock('@/components/common/HelpTip.vue', async() => {
    const { h } = await import('vue')

    return { default: { name: 'help-tip', inheritAttrs: false, render: () => h('span', { 'data-stub': 'help-tip' }) } }
})

vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ReplaceView from './ReplaceView.vue'
import { REPLACE_BATCHES, REPLACE_PLAN } from './replace.fixture'
import { HostNode, descendants, handler, pending, renderer, settle } from './host'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

// ── 挂载 ──────────────────────────────────────────────────

/** root 缺省为空项目：store 的编排依赖非空 root 才发请求 */
async function mountView(opts: { root?: string } = {}) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    const ui = useUiStore()
    const workspace = useWorkspaceStore()
    if (opts.root) workspace.root = opts.root
    const root = new HostNode('root')
    const app = renderer.createApp(ReplaceView)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const view = descendants(root).find(n => n.props['data-view'] === 'replace')!
    const byAction = (action: string) => descendants(view).find(n => n.props['data-action'] === action)

    return { root, view, replace, ui, workspace, byAction }
}

it('空查找：引导空态，不发起预览', async() => {
    const calls: string[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        calls.push(cmd)

        return pending()
    })
    const { view, replace, ui } = await mountView({ root: '/book' })
    ui.replaceOpen = true
    await settle()

    expect(descendants(view).some(n => n.props['data-state'] === 'empty-query')).toBe(true)
    expect(view.content).toContain('输入要查找的内容，预览全书命中')
    expect(calls).not.toContain('replace_preview')

    // 带着查找内容打开（搜索框入口带入）但为空白串：仍是引导态
    replace.setConditions({ query: '   ' })
    await settle()
    expect(descendants(view).some(n => n.props['data-state'] === 'empty-query')).toBe(true)
    expect(calls).not.toContain('replace_preview')
})

it('输入查找后 400ms 防抖自动预览；预览落地渲染清单与全选', async() => {
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'replace_preview' ? Promise.resolve(REPLACE_PLAN) : pending())
    const { view, replace } = await mountView({ root: '/book' })

    vi.useFakeTimers()
    onTestFinished(() => { vi.useRealTimers() })

    const queryInput = descendants(view).find(n => n.props['data-action'] === 'query')!
    handler(queryInput, 'onInput')({ target: { value: '旧城' } })
    expect(replace.query).toBe('旧城')
    await settle()
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_preview')).toBe(false)

    // 防抖窗口内预览未发；到点自动预览并渲染
    await vi.advanceTimersByTimeAsync(400)
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_preview')).toBe(true)
    await settle()
    expect(replace.plan?.planId).toBe('plan_1')
    expect(view.content).toContain('第1章 雾起')
    expect(view.content).toContain('他推开雾里的门，看见')

    // 预览成功即全选、游标落在第一条
    expect(replace.selectedCount).toBe(5)
    expect(replace.currentId).toBe('fr_1#0')
})

it('预览失败：previewError 红字显示后端错误，条件区可见', async() => {
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'replace_preview' ? Promise.reject(new Error('正则表达式无效： unmatched (')) : pending())
    const { view, replace } = await mountView({ root: '/book' })

    replace.setConditions({ query: '(' })
    await replace.runPreview()
    await settle()

    const error = descendants(view).find(n => n.props['data-state'] === 'error')
    expect(error, '条件区下方应有错误行').toBeDefined()
    expect(view.content).toContain('正则表达式无效： unmatched (')
    expect(replace.plan).toBeNull()
})

it('顶栏：「历史」进入历史视图（打开即拉取）并返回；「关闭」收起工作台', async() => {
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'replace_batches' ? Promise.resolve(REPLACE_BATCHES) : pending())
    const { view, ui, byAction } = await mountView({ root: '/book' })

    handler(byAction('history-toggle')!, 'onClick')()
    await settle()

    expect(view.props['data-mode']).toBe('history')
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_batches')).toBe(true)
    expect(descendants(view).some(n => n.props['data-area'] === 'history')).toBe(true)

    handler(byAction('history-toggle')!, 'onClick')()
    await settle()
    expect(view.props['data-mode']).toBe('workbench')

    handler(byAction('close')!, 'onClick')()
    expect(ui.replaceOpen).toBe(false)
})

it('Esc 在视图内关闭；焦点在输入控件里时不关；非 Esc 不触发', async() => {
    const { view, ui } = await mountView()
    ui.replaceOpen = true

    handler(view, 'onKeydown')({ key: 'Escape', target: { tagName: 'DIV' } })
    expect(ui.replaceOpen).toBe(false)

    // 输入控件里：按键归控件原生行为，不关工作台
    ui.replaceOpen = true
    handler(view, 'onKeydown')({ key: 'Escape', target: { tagName: 'INPUT' } })
    handler(view, 'onKeydown')({ key: 'Escape', target: { tagName: 'SELECT' } })
    expect(ui.replaceOpen).toBe(true)

    handler(view, 'onKeydown')({ key: 'Enter', target: null })
    expect(ui.replaceOpen).toBe(true)
})

it('结果面板「查看修改记录」：切历史视图并展开该批次', async() => {
    const calls: string[] = []
    bridge.invoke.mockImplementation((cmd: string) => {
        calls.push(cmd)

        return cmd === 'replace_batches' ? Promise.resolve(REPLACE_BATCHES) : pending()
    })
    const { view, replace, byAction } = await mountView({ root: '/book' })
    replace.lastOutcome = {
        status:             'applied',
        batch:              REPLACE_BATCHES[0]!,
        changedFragmentIds: ['fr_1'],
    }
    await settle()

    handler(byAction('view-batch')!, 'onClick')()
    await settle()
    await settle()

    expect(view.props['data-mode']).toBe('history')

    // 展开的批次拉了明细，片段列表渲染出来
    expect(calls).toContain('replace_batch_detail')
    expect(descendants(view).find(n => n.props['data-batch'] === 'b_1')).toBeDefined()
})

// @vitest-environment merge-test
// 审稿报告导出按钮 — 两个范围的下拉命令与导出一条龙（Vue 自定义渲染器挂真实组件）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 生成客户端 render 函数挂组件。
// ElDropdown / ElDropdownMenu / ElDropdownItem（unplugin 自动导入走 element-plus/es）
// 给可交互替身：菜单直接渲染出来，菜单项按钮点击即向 dropdown 发 command。
// 钉住的行为：全书 → review_report 的 issueKeys 传 null；筛选 → 传可见键数组；
// 无筛选 / 无可见问题时筛选项禁用且 title 说明原因；「后端产出 → 保存对话框 →
// 写盘 → 提示」成一条龙；取消 / 失败 / 重复点击 / 未打开项目的边界。
import { createRenderer, defineComponent, h, inject, nextTick, provide } from 'vue'
import { beforeEach, expect, it, onTestFinished, vi } from 'vitest'
import type { InjectionKey } from 'vue'

const bridge = vi.hoisted(() => ({
    invoke: vi.fn(),
    listen: vi.fn(),
    save:   vi.fn(),

    // script 里显式 import 的 ElMessage 与模板自动导入的组件都落 element-plus；
    // 两个入口共享同一组桩
    msg: { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
}))

// ui store 在模块加载期就读 localStorage（persist 配置）：必须先于 import 打桩。
// 本文件不会 unstubAllGlobals，打一次桩即可全程使用
vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: bridge.save }))
vi.mock('element-plus', () => ({
    ElMessage:    bridge.msg,
    ElMessageBox: {},
}))

// dropdown 系列替身：菜单项点击时经 inject 把 command 发回 dropdown（真实
// 组件经 inject 共享实例上下文，替身用同一机制保住「点击 → command」的契约）
const FIRE: InjectionKey<(cmd: unknown) => void> = Symbol('dropdown-fire')

vi.mock('element-plus/es/components/dropdown/style/css', () => ({}))
vi.mock('element-plus/es/components/dropdown-menu/style/css', () => ({}))
vi.mock('element-plus/es/components/dropdown-item/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es', () => ({
    ElMessage:    bridge.msg,
    ElMessageBox: {},
    ElDropdown:   defineComponent({
        props: { trigger: String, disabled: Boolean },
        emits: ['command'],
        setup(_, { slots, emit }) {
            provide(FIRE, (cmd: unknown) => emit('command', cmd))

            // 触发按钮与菜单都渲染出来：测试直接点菜单项
            return () => [slots.default?.(), slots.dropdown?.()]
        },
    }),
    ElDropdownMenu: defineComponent({
        setup(_, { slots }) {
            return () => slots.default?.()
        },
    }),
    ElDropdownItem: defineComponent({
        inheritAttrs: false,
        props:        { command: { type: [String, Number, Object], default: '' }, disabled: Boolean },
        setup(props, { attrs }) {
            const fire = inject(FIRE, null)

            return () => h('button', {
                ...attrs,
                'class':          'stub-item',
                'data-command': String(props.command),
                'disabled':       props.disabled,
                'onClick':        () => fire?.(props.command),
            })
        },
    }),
}))

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ReviewExportButton from './ReviewExportButton.vue'
import { useWorkspaceStore } from '@/stores/workspace'

// ── 宿主节点：只有树形结构与 props，没有任何布局 ──────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    style:    Record<string, string> = {}

    constructor(public tag: string, public _text = '') {
        super()

        // 渲染器只在更新时调 setText，初始文本在 createText 的参数里，直接落进 text
        this.text = _text
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    focus() {}
}

function insertNode(node: HostNode, parent: HostNode, anchor: HostNode | null): void {
    node.parent = parent
    const nodes = parent.children
    nodes.splice(anchor ? nodes.indexOf(anchor) : nodes.length, 0, node)
}

const renderer = createRenderer<HostNode, HostNode>({
    createElement: tag => new HostNode(tag),
    createText:    text => new HostNode('#text', text),
    createComment: () => new HostNode('#comment'),
    setText(node, text) { node.text = text },
    setElementText(node, text) { node.text = text },
    patchProp(node, key, _, value) { node.props[key] = value },
    parentNode:    node => node.parent,
    nextSibling(node) {
        const nodes = node.parent?.children ?? []

        return nodes[nodes.indexOf(node) + 1] ?? null
    },
    insert: insertNode,
    remove(node) {
        const nodes = node.parent!.children
        nodes.splice(nodes.indexOf(node), 1)
    },
    insertStaticContent(content, parent, anchor) {
        const node = new HostNode('#static', content.replace(/<[^>]+>/g, ''))
        insertNode(node, parent, anchor)

        return [node, node]
    },
})

// ── 挂载与查找辅助 ────────────────────────────────────────
function descendants(node: HostNode): HostNode[] {
    const out: HostNode[] = []
    for (const child of node.children) {
        out.push(child)
        out.push(...descendants(child))
    }

    return out
}

/** 微任务与渲染各滚几轮：invoke / save 的 resolve 链要跨多个 await 才落到 UI */
async function settle(rounds = 4): Promise<void> {
    for (let i = 0; i < rounds; i++) {
        await Promise.resolve()
        await nextTick()
    }
}

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag}（${String(node.props['data-command'] ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

const byCommand = (root: HostNode, cmd: string) =>
    descendants(root).find(n => n.props['data-command'] === cmd)

const clickItem = (root: HostNode, cmd: string) => handler(byCommand(root, cmd)!, 'onClick')()

const hasClass = (node: HostNode, cls: string) => String(node.props.class ?? '').split(' ')
    .includes(cls)

const triggerButton = (root: HostNode) => descendants(root).find(n => n.tag === 'button' && hasClass(n, 'ink-btn'))!

/** invoke 里第一条指定命令的参数（该命令必须被调用过） */
function firstInvoke(cmd: string): Record<string, unknown> {
    const hit = bridge.invoke.mock.calls.find(([c]) => c === cmd)
    expect(hit, `应调用过 ${cmd}`).toBeDefined()

    return hit![1] as Record<string, unknown>
}

const invokeCount = (cmd: string) => bridge.invoke.mock.calls.filter(([c]) => c === cmd).length

function stubBackend() {
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'review_report') return Promise.resolve({ content: '# 报告', filename: '审稿报告-雨夜行.md' })
        if (cmd === 'write_text_file') return Promise.resolve(undefined)

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
}

async function mountButton(opts?: { root?: string | null }) {
    const pinia = createPinia()
    setActivePinia(pinia)

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    stubBackend()
    bridge.save.mockResolvedValue('/out/审稿报告.md')

    const ws = useWorkspaceStore()
    ws.root = opts?.root === undefined ? '/book' : opts.root ?? ''

    const host = new HostNode('root')
    const app = renderer.createApp(ReviewExportButton, {
        visibleKeys: opts?.root === undefined ? ['k1', 'k2'] : [],
        hasFilter:   opts?.root === undefined,
    })
    app.use(pinia)
    app.mount(host)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { host, ws }
}

/** 按指定 props 挂一个实例（筛选项可用性要按 props 组合分别验证） */
async function mountWithProps(
    pinia: ReturnType<typeof createPinia>,
    props: { visibleKeys: string[], hasFilter: boolean },
) {
    setActivePinia(pinia) // store 在 mount 前就创建，必须先定 active 实例
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    stubBackend()
    const ws = useWorkspaceStore()
    ws.root = '/book'

    const host = new HostNode('root')
    const app = renderer.createApp(ReviewExportButton, props)
    app.use(pinia)
    app.mount(host)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return host
}

beforeEach(() => {
    vi.clearAllMocks()
})

it('全书报告：review_report 传 issueKeys=null，对话框与写盘成一条龙', async() => {
    const { host } = await mountButton()
    bridge.save.mockResolvedValue('/out/审稿报告-雨夜行.md')

    clickItem(host, 'full')
    await settle()

    expect(firstInvoke('review_report')).toEqual({ root: '/book', issueKeys: null })
    expect(bridge.save).toHaveBeenCalledWith({
        title:       '导出审稿报告',
        defaultPath: '审稿报告-雨夜行.md',
        filters:     [{ name: 'Markdown', extensions: ['md'] }],
    })
    expect(firstInvoke('write_text_file')).toEqual({
        path:    '/out/审稿报告-雨夜行.md',
        content: '# 报告',
    })
    expect(bridge.msg.success).toHaveBeenCalledWith('审稿报告已导出')
    expect(bridge.msg.error).not.toHaveBeenCalled()
})

it('当前筛选结果：issueKeys 传工作台可见键的数组', async() => {
    const { host } = await mountButton()
    bridge.save.mockResolvedValue('/out/审稿报告-筛选.md')

    clickItem(host, 'filtered')
    await settle()

    expect(firstInvoke('review_report')).toEqual({ root: '/book', issueKeys: ['k1', 'k2'] })
    expect(bridge.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: '审稿报告-雨夜行.md' }))
    expect(bridge.msg.success).toHaveBeenCalledWith('审稿报告已导出')
})

it('筛选项可用性：禁用与 title 说明（无筛选 / 无可见问题），点击也不发命令', async() => {

    // 无筛选（hasFilter=false）：禁用，title 指向「没有筛选条件」
    const host = await mountWithProps(createPinia(), { visibleKeys: ['k1'], hasFilter: false })
    const filtered = byCommand(host, 'filtered')!
    expect(filtered.props.disabled).toBe(true)
    expect(String(filtered.props.title)).toBe('没有筛选条件')

    // 筛选中但可见 0 条：禁用，title 指向「没有可见问题」
    const host2 = await mountWithProps(createPinia(), { visibleKeys: [], hasFilter: true })
    const filtered2 = byCommand(host2, 'filtered')!
    expect(filtered2.props.disabled).toBe(true)
    expect(String(filtered2.props.title)).toBe('没有可见问题')

    // 筛选中且可见问题非空：可用且不挂 title（说明只给禁用原因，不给可用项添噪音）
    const host3 = await mountWithProps(createPinia(), { visibleKeys: ['k1', 'k2'], hasFilter: true })
    const filtered3 = byCommand(host3, 'filtered')!
    expect(filtered3.props.disabled).toBe(false)
    expect(filtered3.props.title).toBeUndefined()

    // 禁用的菜单项点击也不发命令
    handler(filtered2, 'onClick')()
    await settle()
    expect(invokeCount('review_report')).toBe(0)
})

it('取消保存对话框：不写文件、不报错，busy 复位后可再次导出', async() => {
    const { host } = await mountButton()
    bridge.save.mockResolvedValue(null)

    clickItem(host, 'full')
    await settle()

    expect(bridge.save).toHaveBeenCalledTimes(1)
    expect(invokeCount('write_text_file')).toBe(0)
    expect(bridge.msg.error).not.toHaveBeenCalled()
    expect(bridge.msg.success).not.toHaveBeenCalled()
    expect(triggerButton(host).props.disabled).toBe(false)

    clickItem(host, 'full')
    await settle()
    expect(invokeCount('review_report')).toBe(2)
})

it('后端失败：提示错误信息，busy 复位', async() => {
    const { host } = await mountButton()
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'review_report' ? Promise.reject(new Error('磁盘不可用')) : Promise.resolve(undefined))

    clickItem(host, 'full')
    await settle()

    // backend 的 call 会把非字符串错误包装成 String(err) 再抛
    expect(bridge.msg.error).toHaveBeenCalledWith('Error: 磁盘不可用')
    expect(invokeCount('write_text_file')).toBe(0)
    expect(bridge.msg.success).not.toHaveBeenCalled()
    expect(triggerButton(host).props.disabled).toBe(false)
})

it('导出进行中重复点击：不发起第二次 review_report', async() => {
    const { host } = await mountButton()

    let release!: (v: { content: string, filename: string }) => void
    const gate = new Promise<{ content: string, filename: string }>(resolve => { release = resolve })
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'review_report' ? gate : Promise.resolve(undefined))
    bridge.save.mockResolvedValue(null)

    clickItem(host, 'full')
    await settle()
    expect(triggerButton(host).props.disabled).toBe(true) // 进行中按钮禁用

    clickItem(host, 'full') // 绕过禁用直调：函数入口兜底必须拦住
    clickItem(host, 'filtered') // 换一个命令同样拦住
    await settle()
    expect(invokeCount('review_report')).toBe(1)

    release({ content: '# 报告', filename: '审稿报告.md' })
    await settle()
    expect(triggerButton(host).props.disabled).toBe(false) // 结束后复位
})

it('未打开项目：触发按钮禁用，直调菜单项也不发命令', async() => {
    const { host } = await mountButton({ root: null })

    expect(triggerButton(host).props.disabled).toBe(true)

    clickItem(host, 'full')
    await settle()
    expect(invokeCount('review_report')).toBe(0)
    expect(bridge.save).not.toHaveBeenCalled()
})

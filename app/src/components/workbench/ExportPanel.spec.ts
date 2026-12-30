// @vitest-environment merge-test
// 导出面板 — HTML 格式接入与导出流程回归（Vue 自定义渲染器挂真实组件）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 环境生成客户端 render 函数，把
// ExportPanel 挂到自带的宿主节点上，直接调用编译产物放在节点上的事件处理器
// 来模拟点击、读取节点 props 断言禁用状态。钉住的行为：HTML 整本导出走
// export_html 且「后端产出 → 保存对话框 → 写盘 → 提示」成一条龙；HTML 不
// 支持按章（按钮禁用、绕过禁用直调也不发分章命令）；点击导出瞬间对格式 /
// 项目 / 选项做快照（导出中切换格式不得错配对话框）；取消 / 失败 / 重复点
// 击的边界；Markdown / TXT 的行为与改动前一致。
//
// 说明：宿主节点的写法参考 ThreadPanel.board-entry.spec.ts 的极简 HostNode
// （那份文件不归本任务所有，这里独立实现一份，不从它 import）。
import { createRenderer, defineComponent, h, nextTick } from 'vue'
import { beforeEach, expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({
    invoke: vi.fn(),
    listen: vi.fn(),
    save:   vi.fn(),
    open:   vi.fn(),
    reveal: vi.fn(),

    // 脚本里的 ElMessage 经 AutoImport 的 ElementPlusResolver 落到 element-plus/es，
    // 模板组件走同一入口；两个入口共享同一组桩，断言只用这一份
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
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: bridge.save, open: bridge.open }))
vi.mock('@tauri-apps/plugin-opener', () => ({ revealItemInDir: bridge.reveal }))
vi.mock('element-plus', () => ({
    ElMessage:    bridge.msg,
    ElMessageBox: {},
}))

// ElSwitch / ElPopover / ElMessage 经 unplugin（AutoImport + Components）解析为
// element-plus/es 的命名导入 + 各自的样式入口；样式表在 Node 里解析不了（也不
// 影响交互契约），mock 掉（HelpTip 的气泡还牵 tooltip / base 两个样式入口，见
// HelpTip.vue 顶部注释）。ElPopover 依赖布局 API 与 teleport，按
// HelpTip.mount.spec 的契约给个替身（收起时只渲染参照元素）；ElSwitch 给个可
// 点击切换的替身来驱动 v-model。
vi.mock('element-plus/es/components/switch/style/css', () => ({}))
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es', () => ({
    ElMessage:    bridge.msg,
    ElMessageBox: {},
    ElSwitch:     defineComponent({
        props: { modelValue: Boolean },
        emits: ['update:modelValue'],
        setup(props, { emit }) {
            return () => h('button', { class: 'stub-switch', onClick: () => emit('update:modelValue', !props.modelValue) })
        },
    }),
    ElPopover: defineComponent({
        inheritAttrs: false,
        props:        { visible: Boolean },
        emits:        ['update:visible'],
        setup(props, { slots }) {
            return () => [slots.reference?.(), props.visible ? slots.default?.() : null]
        },
    }),
}))

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ExportPanel from './ExportPanel.vue'
import type { CompileDto, DiagDto } from '@/api/backend'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'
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
    expect(fn, `${node.tag}（${String(node.props['data-action'] ?? node.props['data-fmt'] ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

const byData = (root: HostNode, key: string, value: string) =>
    descendants(root).find(n => n.props[key] === value)

const fmtButton = (root: HostNode, fmt: string) => byData(root, 'data-fmt', fmt)
const wholeButton = (root: HostNode) => byData(root, 'data-action', 'export-whole')
const chapterButton = (root: HostNode) => byData(root, 'data-action', 'export-chapter')
const optionRow = (root: HostNode, opt: string) => byData(root, 'data-opt', opt)

const clickFormat = (root: HostNode, fmt: string) => handler(fmtButton(root, fmt)!, 'onClick')()
const clickWhole = (root: HostNode) => handler(wholeButton(root)!, 'onClick')()
const clickChapter = (root: HostNode) => handler(chapterButton(root)!, 'onClick')()

const hasClass = (node: HostNode, cls: string) => String(node.props.class ?? '').split(' ')
    .includes(cls)

/** 切换一行选项里的开关（替身按钮点击即向外发 update:modelValue） */
async function toggleOption(root: HostNode, opt: string): Promise<void> {
    const row = optionRow(root, opt)
    expect(row, `应有 ${opt} 选项行`).toBeDefined()
    const sw = descendants(row!).find(n => hasClass(n, 'stub-switch'))
    expect(sw, `${opt} 行内应有开关`).toBeDefined()
    handler(sw!, 'onClick')()
    await settle()
}

/** invoke 里第一条指定命令的参数（该命令必须被调用过） */
function firstInvoke(cmd: string): Record<string, unknown> {
    const hit = bridge.invoke.mock.calls.find(([c]) => c === cmd)
    expect(hit, `应调用过 ${cmd}`).toBeDefined()

    return hit![1] as Record<string, unknown>
}

const invokeCount = (cmd: string) => bridge.invoke.mock.calls.filter(([c]) => c === cmd).length

/** 各格式的整本 / 分章回执（filename 与后端契约一致） */
function stubOutputs() {
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'export_html') return Promise.resolve({ content: '<html><body>雨夜行</body></html>', filename: 'manuscript.html' })
        if (cmd === 'export_markdown') return Promise.resolve({ content: '# 雨夜行', filename: 'manuscript.md' })
        if (cmd === 'export_txt') return Promise.resolve({ content: '雨夜行', filename: 'manuscript.txt' })
        if (cmd === 'export_chapters') return Promise.resolve([{ filename: 'ch-1.md', content: '一' }, { filename: 'ch-2.md', content: '二' }])
        if (cmd === 'export_chapters_txt') return Promise.resolve([{ filename: 'ch-1.txt', content: '一' }])
        if (cmd === 'write_text_file') return Promise.resolve(undefined)

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
}

async function mountPanel() {
    const pinia = createPinia()
    setActivePinia(pinia)

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    stubOutputs()
    bridge.save.mockResolvedValue('/out/book.html')
    bridge.open.mockResolvedValue('/out/dir')

    const ws = useWorkspaceStore()
    ws.root = '/book'

    const root = new HostNode('root')
    const app = renderer.createApp(ExportPanel)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, ws }
}

const helpTips = (root: HostNode) => descendants(root).filter(n => n.tag === 'button' && hasClass(n, 'helptip-btn'))

beforeEach(() => {
    vi.clearAllMocks()
})

it('选中 HTML：隐藏「段首缩进」，HTML 说明气泡出现，其余选项保留', async() => {
    const { root } = await mountPanel()
    expect(helpTips(root)).toHaveLength(2) // 内容范围说明 + 导出前检查说明
    expect(optionRow(root, 'paragraphIndent')).toBeUndefined() // Markdown 下就没有

    clickFormat(root, 'html')
    await settle()

    expect(hasClass(fmtButton(root, 'html')!, 'is-active')).toBe(true)
    expect(optionRow(root, 'paragraphIndent'), 'HTML 下不应有段首缩进（由内嵌 CSS 负责）').toBeUndefined()
    expect(optionRow(root, 'includeAppendix')).toBeDefined()
    expect(optionRow(root, 'sceneTitles')).toBeDefined()
    expect(optionRow(root, 'chapterNumbering')).toBeDefined()
    expect(helpTips(root)).toHaveLength(3) // 追加 HTML 导出说明
})

it('HTML 下「按章导出」禁用（原因在悬停提示），绕过禁用直调也不发任何导出命令', async() => {
    const { root } = await mountPanel()
    const hasNoteNode = () => descendants(root).some(n => hasClass(n, 'ep-chapter-note'))

    // Markdown 下：无悬停提示，也没有任何常驻说明节点
    expect(chapterButton(root)!.props.title).toBeUndefined()
    expect(hasNoteNode()).toBe(false)

    clickFormat(root, 'html')
    await settle()

    expect(chapterButton(root)!.props.disabled, 'HTML 下按章导出应禁用').toBe(true)
    expect(String(chapterButton(root)!.props.title)).toContain('暂不支持按章导出')
    expect(hasNoteNode()).toBe(false) // 禁用原因只进气泡与悬停提示，不落常驻文字

    clickChapter(root)
    await settle()

    // workspace store 挂载后有自身的后台轮询，这里钉住「不发任何导出命令」
    expect(invokeCount('export_chapters')).toBe(0)
    expect(invokeCount('export_chapters_txt')).toBe(0)
    expect(invokeCount('export_markdown')).toBe(0)
    expect(invokeCount('export_txt')).toBe(0)
    expect(invokeCount('export_html')).toBe(0)
})

it('HTML 导出整本：export_html 参数与开关一致，对话框 / 写盘 / 提示成一条龙', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'html')
    await settle()
    await toggleOption(root, 'includeAppendix')
    await toggleOption(root, 'sceneTitles')
    await toggleOption(root, 'chapterNumbering')

    bridge.save.mockResolvedValue('/out/小说.html')
    clickWhole(root)
    await settle()

    expect(firstInvoke('export_html')).toEqual({
        root:             '/book',
        includeAppendix:  true,
        sceneTitles:      true,
        chapterNumbering: true,
    })
    expect(bridge.save).toHaveBeenCalledWith({
        title:       '导出整本 HTML',
        defaultPath: 'manuscript.html',
        filters:     [{ name: 'HTML 网页', extensions: ['html'] }],
    })
    expect(firstInvoke('write_text_file')).toEqual({
        path:    '/out/小说.html',
        content: '<html><body>雨夜行</body></html>',
    })
    expect(bridge.msg.success).toHaveBeenCalledWith('整本导出完成')
    expect(bridge.msg.error).not.toHaveBeenCalled()
    expect(wholeButton(root)!.props.disabled).toBe(false) // 成功后 busy 复位
})

it('取消保存对话框：不写文件、不报错，busy 复位后可再次导出', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'html')
    await settle()
    bridge.save.mockResolvedValue(null)

    clickWhole(root)
    await settle()

    expect(bridge.save).toHaveBeenCalledTimes(1)
    expect(invokeCount('write_text_file')).toBe(0)
    expect(bridge.msg.error).not.toHaveBeenCalled()
    expect(bridge.msg.success).not.toHaveBeenCalled()
    expect(wholeButton(root)!.props.disabled).toBe(false)

    clickWhole(root)
    await settle()
    expect(invokeCount('export_html')).toBe(2)
})

it('后端失败：提示错误信息，busy 复位', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'html')
    await settle()
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'export_html' ? Promise.reject(new Error('磁盘不可用')) : Promise.resolve(undefined))

    clickWhole(root)
    await settle()

    // backend 的 call 会把非字符串错误包装成 String(err) 再抛
    expect(bridge.msg.error).toHaveBeenCalledWith('Error: 磁盘不可用')
    expect(invokeCount('write_text_file')).toBe(0)
    expect(bridge.msg.success).not.toHaveBeenCalled()
    expect(wholeButton(root)!.props.disabled).toBe(false)
})

it('导出进行中重复点击：不发起第二次 export_html', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'html')
    await settle()

    let release!: (v: { content: string, filename: string }) => void
    const gate = new Promise<{ content: string, filename: string }>(resolve => { release = resolve })
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'export_html' ? gate : Promise.resolve(undefined))
    bridge.save.mockResolvedValue(null)

    clickWhole(root)
    await settle()
    expect(wholeButton(root)!.props.disabled).toBe(true) // 进行中按钮禁用

    clickWhole(root) // 绕过禁用直调 handler：函数内兜底必须拦住
    await settle()
    expect(invokeCount('export_html')).toBe(1)

    release({ content: '<html>x</html>', filename: 'manuscript.html' })
    await settle()
    expect(wholeButton(root)!.props.disabled).toBe(false) // 结束后复位
})

it('导出进行中切换格式：保存对话框仍是点击时的 HTML', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'html')
    await settle()

    let release!: (v: { content: string, filename: string }) => void
    const gate = new Promise<{ content: string, filename: string }>(resolve => { release = resolve })
    bridge.invoke.mockImplementation((cmd: string) =>
        cmd === 'export_html' ? gate : Promise.resolve(undefined))
    bridge.save.mockResolvedValue(null)

    clickWhole(root)
    await settle()

    expect(fmtButton(root, 'txt')!.props.disabled).toBe(true) // 导出中格式按钮禁用
    clickFormat(root, 'txt') // 即便以任何途径把格式切走，也不得影响进行中的这次导出
    await settle()
    expect(hasClass(fmtButton(root, 'txt')!, 'is-active')).toBe(true) // 界面确实切走了

    release({ content: '<html>x</html>', filename: 'manuscript.html' })
    await settle()

    expect(bridge.save).toHaveBeenCalledTimes(1)
    expect(bridge.save.mock.calls[0][0]).toMatchObject({
        title:       '导出整本 HTML',
        defaultPath: 'manuscript.html',
        filters:     [{ name: 'HTML 网页', extensions: ['html'] }],
    })
})

it('回归 Markdown：整本导出仍走 export_markdown，参数与对话框不变', async() => {
    const { root } = await mountPanel()
    bridge.save.mockResolvedValue('/out/book.md')

    clickWhole(root)
    await settle()

    expect(firstInvoke('export_markdown')).toEqual({
        root:             '/book',
        includeAppendix:  false,
        sceneTitles:      false,
        chapterNumbering: false,
    })
    expect(bridge.save.mock.calls[0][0]).toMatchObject({
        title:       '导出整本 Markdown',
        defaultPath: 'manuscript.md',
        filters:     [{ name: 'Markdown', extensions: ['md'] }],
    })
    expect(bridge.msg.success).toHaveBeenCalledWith('整本导出完成')
    expect(optionRow(root, 'paragraphIndent')).toBeUndefined()
})

it('回归 TXT：整本导出携带 paragraphIndent，且「段首缩进」开关可关', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'txt')
    await settle()
    expect(optionRow(root, 'paragraphIndent'), 'TXT 下应有段首缩进选项').toBeDefined()

    await toggleOption(root, 'paragraphIndent') // 默认开 → 关
    bridge.save.mockResolvedValue('/out/book.txt')
    clickWhole(root)
    await settle()

    expect(firstInvoke('export_txt')).toEqual({
        root:             '/book',
        includeAppendix:  false,
        sceneTitles:      false,
        chapterNumbering: false,
        paragraphIndent:  false,
    })
    expect(bridge.save.mock.calls[0][0]).toMatchObject({
        title:   '导出整本 TXT',
        filters: [{ name: '纯文本', extensions: ['txt'] }],
    })
})

it('回归 Markdown 按章导出：export_chapters → 选目录 → 逐文件写入', async() => {
    const { root } = await mountPanel()
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'export_chapters') return Promise.resolve([{ filename: 'ch-1.md', content: '一' }, { filename: 'ch-2.md', content: '二' }])
        if (cmd === 'write_text_file') return Promise.resolve(undefined)

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    bridge.open.mockResolvedValue('/out/dir')

    expect(chapterButton(root)!.props.disabled).toBe(false) // Markdown 下按章可用
    clickChapter(root)
    await settle()

    expect(firstInvoke('export_chapters')).toEqual({
        root:             '/book',
        includeAppendix:  false,
        sceneTitles:      false,
        chapterNumbering: false,
    })
    expect(bridge.open).toHaveBeenCalledWith(expect.objectContaining({ directory: true }))
    expect(bridge.invoke.mock.calls.filter(([c]) => c === 'write_text_file')).toEqual([
        ['write_text_file', { path: '/out/dir/ch-1.md', content: '一' }],
        ['write_text_file', { path: '/out/dir/ch-2.md', content: '二' }],
    ])
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 2 个章节文件')
})

it('回归 TXT 按章导出：export_chapters_txt 携带 paragraphIndent', async() => {
    const { root } = await mountPanel()
    clickFormat(root, 'txt')
    await settle()
    await toggleOption(root, 'paragraphIndent') // 关掉缩进，验证参数透传

    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'export_chapters_txt') return Promise.resolve([{ filename: 'ch-1.txt', content: '一' }])
        if (cmd === 'write_text_file') return Promise.resolve(undefined)

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
    bridge.open.mockResolvedValue('/out/dir')

    clickChapter(root)
    await settle()

    expect(firstInvoke('export_chapters_txt')).toEqual({
        root:             '/book',
        includeAppendix:  false,
        sceneTitles:      false,
        chapterNumbering: false,
        paragraphIndent:  false,
    })
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 1 个章节文件')
})

// ══ 导出前检查（只提醒不拦截）════════════════════════════

/** 一条最小诊断（只有 severity 影响面板口径，其余字段补齐形状） */
function diag(severity: string): DiagDto {
    return {
        severity,
        code:          `code_${severity}`,
        message:       '问题',
        rule:          null,
        entity:        null,
        fragment:      null,
        source:        'compiler:rule',
        structure:     null,
        assertion:     null,
        ignorable:     severity !== 'error',
        ignoreBlocker: null,
        scenes:        [],
        timeRelated:   false,
    }
}

function compileResult(opts: { ok: boolean, errors?: number, warnings?: number }): CompileDto {
    const diagnostics: DiagDto[] = []
    for (let i = 0; i < (opts.errors ?? 0); i++) diagnostics.push(diag('error'))
    for (let i = 0; i < (opts.warnings ?? 0); i++) diagnostics.push(diag('warning'))

    return {
        ok:           opts.ok,
        error:        opts.ok ? null : '编译失败',
        diagnostics,
        ignoredCount: 0,
        stats:        { fragmentCount: 0, entityCount: 0, edgeCount: 0, assertionCount: 0, evidenceCount: 0 },
    }
}

const statusNode = (root: HostNode) => descendants(root).find(n => hasClass(n, 'ec-status'))!
const runCheckButton = (root: HostNode) => byData(root, 'data-action', 'run-check')
const openReviewButton = (root: HostNode) => byData(root, 'data-action', 'open-review')
const errorWarn = (root: HostNode) => byData(root, 'data-action', 'error-warn')
const exportAnyway = (root: HostNode) => byData(root, 'data-action', 'export-anyway')
const gotoReview = (root: HostNode) => byData(root, 'data-action', 'goto-review')

async function mountPanelWithResult(result: CompileDto | null) {
    const panel = await mountPanel()
    panel.ws.compileResult = result

    return panel
}

it('检查块四态：未检查 / 检查失败 / 未发现问题 / 错误与警告计数', async() => {

    // 未检查：compileResult 为 null
    const { root } = await mountPanel()
    expect(statusNode(root).props['data-status']).toBe('unchecked')
    expect(statusNode(root).content).toContain('尚未检查')
    expect(runCheckButton(root), '未检查时应有「检查」按钮').toBeDefined()
    expect(String(runCheckButton(root)!.content)).toContain('检查')
    expect(openReviewButton(root)).toBeDefined()

    // 检查失败：ok = false
    const { root: root2 } = await mountPanelWithResult(compileResult({ ok: false }))
    expect(statusNode(root2).props['data-status']).toBe('failed')
    expect(statusNode(root2).content).toContain('检查失败')
    expect(String(runCheckButton(root2)!.content)).toContain('重查')

    // 干净：ok 且零错误零警告
    const { root: root3 } = await mountPanelWithResult(compileResult({ ok: true }))
    expect(statusNode(root3).props['data-status']).toBe('clean')
    expect(statusNode(root3).content).toContain('未发现问题')
    expect(runCheckButton(root3), '干净时不设检查按钮').toBeUndefined()

    // 有问题：ok 且有错误警告（数字与诊断面板同口径）
    const { root: root4 } = await mountPanelWithResult(compileResult({ ok: true, errors: 2, warnings: 1 }))
    expect(statusNode(root4).props['data-status']).toBe('issues')
    expect(statusNode(root4).content).toContain('错误 2 · 警告 1')
    expect(runCheckButton(root4)).toBeUndefined()
})

it('「检查」按钮走工作台的 runCompile（诊断面板同源刷新）', async() => {
    const { root, ws } = await mountPanel()
    const spy = vi.fn(async() => {})
    ws.runCompile = spy

    handler(runCheckButton(root)!, 'onClick')()
    await settle()

    expect(spy).toHaveBeenCalledTimes(1)
})

it('「审稿」按钮：聚焦错误与警告并打开审稿工作台', async() => {
    const { root } = await mountPanel()
    const review = useReviewStore()
    const ui = useUiStore()
    expect(ui.reviewOpen).toBe(false)

    handler(openReviewButton(root)!, 'onClick')()
    await settle()

    expect(review.severities).toEqual(['error', 'warning'])
    expect(review.hasFilter).toBe(true)
    expect(ui.reviewOpen).toBe(true)
})

it('有未解决错误：点「导出整本」先出提示不导出，「仍要导出」走原流程', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 2, warnings: 0 }))

    clickWhole(root)
    await settle()

    // 第一次点击：只展示内联提示，不发任何导出命令
    expect(errorWarn(root), '动作区应出现错误提醒').toBeDefined()
    expect(errorWarn(root)!.content).toContain('当前有 2 个未解决的错误')
    expect(invokeCount('export_markdown')).toBe(0)
    expect(invokeCount('export_txt')).toBe(0)
    expect(invokeCount('export_html')).toBe(0)

    // 「仍要导出」：按原有流程继续（对话框 → 写盘 → 提示）
    bridge.save.mockResolvedValue('/out/book.md')
    handler(exportAnyway(root)!, 'onClick')()
    await settle()

    expect(firstInvoke('export_markdown')).toEqual({
        root:             '/book',
        includeAppendix:  false,
        sceneTitles:      false,
        chapterNumbering: false,
    })
    expect(firstInvoke('write_text_file')).toEqual({ path: '/out/book.md', content: '# 雨夜行' })
    expect(bridge.msg.success).toHaveBeenCalledWith('整本导出完成')
    expect(errorWarn(root), '导出完成后提示收起').toBeUndefined()
})

it('「去审稿」：收起提示并打开审稿工作台（只看错误与警告）', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    clickWhole(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    const review = useReviewStore()
    const ui = useUiStore()

    handler(gotoReview(root)!, 'onClick')()
    await settle()

    expect(errorWarn(root), '去审稿后提示收起').toBeUndefined()
    expect(review.severities).toEqual(['error', 'warning'])
    expect(ui.reviewOpen).toBe(true)
    expect(invokeCount('export_markdown')).toBe(0) // 不导出
})

it('按章导出同一口径：有错误先出提示不导出', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))

    clickChapter(root)
    await settle()

    expect(errorWarn(root)).toBeDefined()
    expect(invokeCount('export_chapters')).toBe(0)
})

it('只有警告 / 未检查 / 检查失败：导出不被拦截（回归）', async() => {

    // 三段共用一份 invoke mock，各自断言相对段首的增量
    // 只有警告：直接导出
    const warn = await mountPanelWithResult(compileResult({ ok: true, warnings: 3 }))
    bridge.save.mockResolvedValue('/out/book.md')
    const base = invokeCount('export_markdown')
    clickWhole(warn.root)
    await settle()
    expect(invokeCount('export_markdown')).toBe(base + 1)
    expect(errorWarn(warn.root)).toBeUndefined()

    // 未检查：直接导出
    const un = await mountPanelWithResult(null)
    const base2 = invokeCount('export_markdown')
    clickWhole(un.root)
    await settle()
    expect(invokeCount('export_markdown')).toBe(base2 + 1)
    expect(errorWarn(un.root)).toBeUndefined()

    // 检查失败：直接导出
    const fail = await mountPanelWithResult(compileResult({ ok: false }))
    const base3 = invokeCount('export_markdown')
    clickWhole(fail.root)
    await settle()
    expect(invokeCount('export_markdown')).toBe(base3 + 1)
    expect(errorWarn(fail.root)).toBeUndefined()
})

it('提示不常驻：切换格式后收起；再次点导出且错误仍在时重新出现', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))

    clickWhole(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    clickFormat(root, 'txt')
    await settle()
    expect(errorWarn(root), '切换格式后提示收起').toBeUndefined()

    // 错误仍在：再点导出重新提示
    clickWhole(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()
})

it('错误清零后提示不再出现（重查修复后直接导出）', async() => {
    const { root, ws } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    clickWhole(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    // 重查修复：错误消失
    ws.compileResult = compileResult({ ok: true })
    await settle()
    expect(errorWarn(root), '错误清零后过期提示收起').toBeUndefined()

    bridge.save.mockResolvedValue('/out/book.md')
    clickWhole(root)
    await settle()
    expect(invokeCount('export_markdown')).toBe(1)
})

// ══ 按章导出的确认口径：确认执行的是「被拦下时记录的方式」════════════

it('有未解决错误：点「按章导出」被拦，「仍要导出」执行按章流程（不再误走整本）', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 2, warnings: 0 }))

    clickChapter(root)
    await settle()

    // 第一次点击：只展示内联提示，不发任何导出命令
    expect(errorWarn(root), '动作区应出现错误提醒').toBeDefined()
    expect(invokeCount('export_chapters')).toBe(0)
    expect(invokeCount('export_markdown')).toBe(0)

    // 「仍要导出」：执行被拦下时记录的方式——按章，而不是写死的整本
    handler(exportAnyway(root)!, 'onClick')()
    await settle()

    expect(invokeCount('export_chapters')).toBe(1)
    expect(bridge.open).toHaveBeenCalledWith(expect.objectContaining({ directory: true }))
    expect(bridge.invoke.mock.calls.filter(([c]) => c === 'write_text_file')).toEqual([
        ['write_text_file', { path: '/out/dir/ch-1.md', content: '一' }],
        ['write_text_file', { path: '/out/dir/ch-2.md', content: '二' }],
    ])
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 2 个章节文件')
    expect(errorWarn(root), '确认后提示收起').toBeUndefined()

    // 整本路径完全没走：不发 export_markdown，也不弹保存对话框
    expect(invokeCount('export_markdown')).toBe(0)
    expect(bridge.save).not.toHaveBeenCalled()
})

it('TXT 按章被拦：「仍要导出」走 export_chapters_txt 并携带 paragraphIndent', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    clickFormat(root, 'txt')
    await settle()
    await toggleOption(root, 'paragraphIndent') // 关掉缩进，验证参数透传

    clickChapter(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    handler(exportAnyway(root)!, 'onClick')()
    await settle()

    expect(firstInvoke('export_chapters_txt')).toEqual({
        root:             '/book',
        includeAppendix:  false,
        sceneTitles:      false,
        chapterNumbering: false,
        paragraphIndent:  false,
    })
    expect(bridge.open).toHaveBeenCalledWith(expect.objectContaining({ directory: true }))
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 1 个章节文件')
    expect(errorWarn(root), '确认后提示收起').toBeUndefined()
    expect(invokeCount('export_txt')).toBe(0) // 不误走整本
    expect(bridge.save).not.toHaveBeenCalled()
})

it('HTML 整本被拦：「仍要导出」仍走 export_html + save（整本路径不回退）', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    clickFormat(root, 'html')
    await settle()
    expect(chapterButton(root)!.props.disabled, 'HTML 下按章仍禁用').toBe(true)

    clickWhole(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    bridge.save.mockResolvedValue('/out/小说.html')
    handler(exportAnyway(root)!, 'onClick')()
    await settle()

    expect(invokeCount('export_html')).toBe(1)
    expect(bridge.save).toHaveBeenCalledWith(expect.objectContaining({ title: '导出整本 HTML' }))
    expect(bridge.msg.success).toHaveBeenCalledWith('整本导出完成')
    expect(invokeCount('export_chapters')).toBe(0)
    expect(errorWarn(root), '确认后提示收起').toBeUndefined()
})

it('提示显示时再点「按章导出」：视作确认，执行按章并收起提示', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))

    clickChapter(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    clickChapter(root) // 提示挂着时再点同一按钮 = 确认
    await settle()

    expect(invokeCount('export_chapters')).toBe(1)
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 2 个章节文件')
    expect(errorWarn(root), '确认后提示收起').toBeUndefined()
    expect(invokeCount('export_markdown')).toBe(0)
    expect(bridge.save).not.toHaveBeenCalled()
})

it('提示显示时点另一导出按钮：执行所点按钮的方式并收起提示', async() => {

    // 按章先被拦 → 改点「导出整本」：执行整本
    const a = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    clickChapter(a.root)
    await settle()
    expect(errorWarn(a.root)).toBeDefined()
    bridge.save.mockResolvedValue('/out/book.md')
    clickWhole(a.root)
    await settle()
    expect(invokeCount('export_markdown')).toBe(1)
    expect(invokeCount('export_chapters')).toBe(0)
    expect(errorWarn(a.root), '改点整本后提示收起').toBeUndefined()

    // 整本先被拦 → 改点「按章导出」：执行按章
    const b = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    clickWhole(b.root)
    await settle()
    expect(errorWarn(b.root)).toBeDefined()
    clickChapter(b.root)
    await settle()
    expect(invokeCount('export_chapters')).toBe(1)
    expect(errorWarn(b.root), '改点按章后提示收起').toBeUndefined()
})

it('切换项目：收起提示且不发任何导出命令', async() => {
    const { root, ws } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))

    clickChapter(root)
    await settle()
    expect(errorWarn(root)).toBeDefined()

    ws.root = '/other-book' // 切换 / 关闭项目（root 变化）即收起过期提示
    await settle()

    expect(errorWarn(root), '切项目后提示收起').toBeUndefined()
    expect(invokeCount('export_chapters')).toBe(0)
    expect(invokeCount('export_markdown')).toBe(0)
})

it('确认后导出进行中：绕过禁用连点只发起一次（函数入口兜底）', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))

    let release!: (v: { filename: string, content: string }[]) => void
    const gate = new Promise<{ filename: string, content: string }[]>(resolve => { release = resolve })
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'export_chapters') return gate
        if (cmd === 'write_text_file') return Promise.resolve(undefined)

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })

    clickChapter(root)
    await settle()
    handler(exportAnyway(root)!, 'onClick')() // 确认 → 按章导出开始并挂起
    await settle()

    expect(invokeCount('export_chapters')).toBe(1)
    expect(errorWarn(root), '确认发起后提示收起').toBeUndefined()

    clickChapter(root) // 进行中：绕过禁用直调两个导出按钮，都不得发起第二次
    clickWhole(root)
    await settle()

    expect(invokeCount('export_chapters')).toBe(1)
    expect(invokeCount('export_markdown')).toBe(0)

    release([{ filename: 'ch-1.md', content: '一' }, { filename: 'ch-2.md', content: '二' }])
    await settle()
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 2 个章节文件')
    expect(chapterButton(root)!.props.disabled).toBe(false) // busy 复位
})

it('按章确认后取消目录对话框：不写文件、不报错、busy 复位', async() => {
    const { root } = await mountPanelWithResult(compileResult({ ok: true, errors: 1, warnings: 0 }))
    bridge.open.mockResolvedValue(null) // 用户在目录对话框点了取消

    clickChapter(root)
    await settle()
    handler(exportAnyway(root)!, 'onClick')()
    await settle()

    expect(bridge.open).toHaveBeenCalledTimes(1)
    expect(invokeCount('write_text_file')).toBe(0)
    expect(bridge.msg.error).not.toHaveBeenCalled()
    expect(bridge.msg.success).not.toHaveBeenCalled()
    expect(chapterButton(root)!.props.disabled).toBe(false) // busy 复位
    expect(errorWarn(root), '确认后提示收起').toBeUndefined()
})

it('按章导出进行中切换格式：目录对话框与写入仍按发起时的快照', async() => {
    const { root } = await mountPanel()

    let release!: (v: { filename: string, content: string }[]) => void
    const gate = new Promise<{ filename: string, content: string }[]>(resolve => { release = resolve })
    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'export_chapters') return gate
        if (cmd === 'write_text_file') return Promise.resolve(undefined)

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })

    clickChapter(root) // Markdown 按章发起，挂起
    await settle()
    clickFormat(root, 'txt') // 进行中切走格式
    await settle()
    expect(hasClass(fmtButton(root, 'txt')!, 'is-active')).toBe(true) // 界面确实切走了

    release([{ filename: 'ch-1.md', content: '一' }, { filename: 'ch-2.md', content: '二' }])
    await settle()

    expect(invokeCount('export_chapters_txt')).toBe(0) // 不因切格式改发 TXT 命令
    expect(bridge.open.mock.calls[0][0]).toMatchObject({
        directory: true,
        title:     '选择保存位置（将导出 2 个章节文件）',
    })
    expect(bridge.invoke.mock.calls.filter(([c]) => c === 'write_text_file')).toEqual([
        ['write_text_file', { path: '/out/dir/ch-1.md', content: '一' }],
        ['write_text_file', { path: '/out/dir/ch-2.md', content: '二' }],
    ])
    expect(bridge.msg.success).toHaveBeenCalledWith('已导出 2 个章节文件')
})

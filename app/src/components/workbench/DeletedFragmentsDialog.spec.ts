// @vitest-environment merge-test
import { createRenderer } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'
import { deletedList, listVersions, open, readVersion, restoreVer } from '@/stores/workspace.fixture'

vi.mock('element-plus/es/components/dialog/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es/components/loading/style/css', () => ({}))
vi.doMock('element-plus/es', () => ({
    ElDialog:           { inheritAttrs: false, template: '<slot /><slot name="footer" />' },
    ElLoadingDirective: {},
    ElMessage:          { error: vi.fn(), warning: vi.fn(), success: vi.fn() },
    ElMessageBox:       { confirm: vi.fn(() => Promise.resolve()) },
}))
const { default: DeletedFragmentsDialog } = await import('./DeletedFragmentsDialog.vue')

// Vitest 运行在 Node。用 Vue 渲染器挂真实对话框（ElementNode 宿主），
// 断言 #8/F9 的找回链路：场景页入口 → 版本历史（已删模式）→ 恢复。
class ElementNode extends EventTarget {
    children: ElementNode[] = []
    parent:   ElementNode | null = null
    props:    Record<string, unknown> = {}

    constructor(public tag: string, public text = '') {
        super()
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    find(tag: string, label = ''): ElementNode | undefined {
        if (this.tag === tag && this.content.includes(label)) return this
        for (const child of this.children) {
            const match = child.find(tag, label)
            if (match) return match
        }
    }
}

const renderer = createRenderer<ElementNode, ElementNode>({
    createElement: tag => new ElementNode(tag),
    createText:    text => new ElementNode('#text', text),
    createComment: () => new ElementNode('#comment'),
    setText(node, text) { node.text = text },
    setElementText(node, text) { node.text = text },
    patchProp(node, key, _, value) { node.props[key] = value },
    parentNode:    node => node.parent,
    nextSibling(node) {
        const nodes = node.parent?.children ?? []

        return nodes[nodes.indexOf(node) + 1] ?? null
    },
    insert(node, parent, anchor) {
        node.parent = parent
        const nodes = parent.children
        nodes.splice(anchor ? nodes.indexOf(anchor) : nodes.length, 0, node)
    },
    remove(node) {
        const nodes = node.parent!.children
        nodes.splice(nodes.indexOf(node), 1)
    },
})

it('接受删除后场景页仍可找回：入口列出已删段落，从版本历史恢复', async() => {
    const { ElMessageBox } = await import('element-plus/es')
    expect((ElMessageBox as unknown as Record<string, unknown>).confirm).toBeTypeOf('function')

    deletedList.mockResolvedValue([{
        fragmentId: 'f',
        sceneId:    's',
        position:   0,
        latest:     { timestamp: 42, words: 3, bytes: 20 },
    }])
    const store = await open()
    const root = new ElementNode('root')
    const app = renderer.createApp(DeletedFragmentsDialog, { modelValue: true })
    app.directive('loading', {})
    app.mount(root)
    onTestFinished(() => app.unmount())
    await vi.advanceTimersByTimeAsync(0)

    // 开窗即按当前项目重查；列表给出查看历史入口
    expect(deletedList).toHaveBeenCalledWith({ root: '/book' })
    expect(root.content).toContain('查看历史并恢复')

    async function click(label: string) {
        const button = root.find('button', label)!
        expect(button.props.disabled).toBeFalsy();
        (button.props.onClick as (e: { stopPropagation(): void }) => void)({ stopPropagation() {} })
        await vi.advanceTimersByTimeAsync(0)
    }

    await click('查看历史并恢复')
    expect(listVersions).toHaveBeenCalledWith({ root: '/book', fragmentId: 'f' })

    // 已删模式：无「与当前内容对比」（磁盘上已无正文可对比）
    expect(root.content).toContain('选择左侧版本查看内容')

    // 选中版本预览；已删模式没有「与当前内容对比」（磁盘上已无正文）
    const rows: ElementNode[] = [];
    (function collect(n: ElementNode) {
        if (n.tag === 'li' && typeof n.props.onClick === 'function') rows.push(n)
        n.children.forEach(collect)
    })(root)
    const row = rows[0]!;
    (row.props.onClick as () => void)()
    await vi.advanceTimersByTimeAsync(0)
    expect(readVersion).toHaveBeenCalledWith({ root: '/book', fragmentId: 'f', timestamp: 42 })
    expect(root.find('pre')?.content).toContain('历史稿')
    await click('⇄')
    expect(root.find('button', '与当前内容对比')).toBeUndefined()

    // 恢复：按当前项目根发出，挂回后场景重读、片段回来
    await click('恢复此版本')
    expect(restoreVer).toHaveBeenCalledWith({ root: '/book', fragmentId: 'f', timestamp: 42 })
    expect(store.scene?.fragments.map(f => f.id)).toEqual(['f', 'g'])
})

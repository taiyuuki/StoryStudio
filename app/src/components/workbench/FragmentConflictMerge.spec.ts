// @vitest-environment merge-test
import { createRenderer, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'
import { notify, open, read, resolve, scene, write } from '@/stores/workspace.fixture'

vi.mock('element-plus/es/components/dialog/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.doMock('element-plus/es', () => ({
    ElDialog:  { inheritAttrs: false, template: '<slot />' },
    ElMessage: { error: vi.fn() },
}))
const { default: FragmentConflictDialog } = await import('./FragmentConflictDialog.vue')

// Vitest 运行在 Node。用 Vue 渲染器挂载真实对话框和面板，只替代宿主节点与弹窗外壳。
class ElementNode extends EventTarget {
    children: ElementNode[] = []
    parent:   ElementNode | null = null
    props:    Record<string, unknown> = {}
    value = ''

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

async function editing() {
    const store = await open()
    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'L')
    const root = new ElementNode('root')
    const app = renderer.createApp(FragmentConflictDialog)
    app.mount(root)
    onTestFinished(() => app.unmount())
    store.openConflict('f')
    await nextTick()
    async function click(label: string) {
        const button = root.find('button', label)!
        expect(button.props.disabled).toBeFalsy()
        const handler = button.props.onClick as () => void
        handler()
        await vi.advanceTimersByTimeAsync(0)
    }
    expect(root.content).toContain('C')
    await click('编辑合并')
    const input = root.find('textarea')!
    expect(input.value).toBe('L')
    input.value = 'M'
    input.dispatchEvent(new Event('input'))
    await nextTick()

    return { root, click, store }
}

it('合并期间监听到 D 时，基于 C 的决定不提交，先展示 D 和合并稿再重新确认', async() => {
    const { root, click } = await editing()
    read.mockReturnValue(scene('D\n'))
    await notify()
    expect(root.content).toContain('D')
    expect(root.find('textarea')?.value).toBe('M')
    resolve.mockResolvedValue({ status: 'resolved', body: 'M\n' })
    await click('确认合并')
    expect(resolve).not.toHaveBeenCalled()
    expect(root.content).toContain('D')
    expect(root.content).toContain('M')
    expect(root.find('pre')?.content).toBe('L')
    await click('编辑合并')
    expect(root.find('textarea')?.value).toBe('M')
    await click('确认合并')
    expect(resolve).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ text: 'M', expectedDisk: 'D\n', originalLocal: 'L' }))
})

it('留档失败后可从本机同时取回原稿 L 与合并稿 M，重试仍携带 L', async() => {
    const { click } = await editing()
    resolve.mockRejectedValueOnce(new Error('无法创建版本历史目录'))
    await click('确认合并')
    read.mockReturnValue(scene('C\n'))
    const recovered = await open()
    expect.soft(recovered.draftFor('f')).toMatchObject({ local: 'M', originalLocal: 'L', disk: 'C\n' })
    expect.soft(resolve).toHaveBeenCalledWith(expect.objectContaining({ text: 'M', originalLocal: 'L', expectedDisk: 'C\n' }))
    resolve.mockResolvedValueOnce({ status: 'resolved', body: 'M2\n' })
    await recovered.resolveConflict('f', 'merge', 'M2', 'C\n')
    expect(resolve).toHaveBeenLastCalledWith(expect.objectContaining({ text: 'M2', originalLocal: 'L' }))
    expect(localStorage.getItem('ss-fragment-drafts-v1:/book')).toBeNull()
})

it('合并 IPC 在途时锁定输入，失败解锁后可以继续编辑并提交', async() => {
    const { root, click, store } = await editing()
    let fail!: (reason: Error) => void
    resolve.mockImplementationOnce(() => new Promise((_, reject) => { fail = reject }))
    await click('确认合并')
    expect(resolve).toHaveBeenCalledTimes(1)
    const input = root.find('textarea')!
    if (!input.props.readonly) {
        input.value = 'M2'
        input.dispatchEvent(new Event('input'))
        await nextTick()
    }
    expect([input.value, store.conflictTarget?.local]).toEqual(['M', 'M'])
    expect(input.props.readonly).toBe(true)
    fail(new Error('留档失败'))
    await vi.advanceTimersByTimeAsync(0)
    expect(input.props.readonly).toBeFalsy()
    expect(input.value).toBe('M')
    input.value = 'M2'
    input.dispatchEvent(new Event('input'))
    await nextTick()
    resolve.mockResolvedValueOnce({ status: 'resolved', body: 'M2\n' })
    await click('确认合并')
    expect(resolve).toHaveBeenLastCalledWith(expect.objectContaining({ text: 'M2', originalLocal: 'L' }))
    expect(store.conflictTarget).toBeNull()
})

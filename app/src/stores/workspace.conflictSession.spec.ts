import { compile, createRenderer, defineComponent, h, nextTick, ssrContextKey } from 'vue'
import { compileScript, parse } from 'vue/compiler-sfc'
import { expect, it, onTestFinished, vi } from 'vitest'
import { open, read, resolve, scene, write } from './workspace.fixture'
import FragmentConflictDialog from '@/components/workbench/FragmentConflictDialog.vue'
import dialogSource from '@/components/workbench/FragmentConflictDialog.vue?raw'
import FragmentConflictPanel from '@/components/workbench/FragmentConflictPanel.vue'
import panelSource from '@/components/workbench/FragmentConflictPanel.vue?raw'

vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('element-plus/es/components/dialog/style/css', () => ({}))

// 先加载夹具注册的 Element Plus mock，再控制异步确认。
const { ElMessageBox } = await import('element-plus')

// Vite 在 Node 下只提供 ssrRender，直接从同一 SFC 编译交互模板。
function clientRender(source: string) {
    const { descriptor } = parse(source)
    const { bindings } = compileScript(descriptor, { id: 'test' })

    return compile(descriptor.template!.content, { prefixIdentifiers: true, bindingMetadata: bindings })
}

Object.assign(FragmentConflictDialog, { render: clientRender(dialogSource) })
Object.assign(FragmentConflictPanel, { render: clientRender(panelSource) })

// Node 环境没有 DOM，用 Vue 自带渲染器挂载真实对话框和面板，按按钮文案点击。
class Host {
    children: Host[] = []
    parent:   Host | null = null
    props:    Record<string, unknown> = {}

    constructor(public tag: string, public text = '') {}

    click(label: string) {
        const button = this.find('button', label)!
        expect(button.props.disabled).toBe(false)
        const click = button.props.onClick as () => void
        click()
    }

    find(tag: string, text = ''): Host | undefined {
        if (this.tag === tag && (this.text || this.children.map(c => c.text).join('')).trim() === text) return this
        for (const child of this.children) {
            const match = child.find(tag, text)
            if (match) return match
        }
    }
}

function mountDialog() {
    const renderer = createRenderer<Host, Host>({
        createElement:  tag => new Host(tag),
        createText:     text => new Host('text', text),
        createComment:  () => new Host('comment'),
        setText:        (node, text) => { node.text = text },
        setElementText: (node, text) => { node.text = text },
        patchProp:      (node, key, _, value) => { node.props[key] = value },
        parentNode:     node => node.parent,
        nextSibling:    node => node.parent?.children[node.parent.children.indexOf(node) + 1] ?? null,
        insert(node, parent, anchor) {
            node.parent = parent
            parent.children.splice(anchor ? parent.children.indexOf(anchor) : parent.children.length, 0, node)
        },
        remove(node) {
            node.parent?.children.splice(node.parent.children.indexOf(node), 1)
        },
    })
    const root = new Host('root')
    const app = renderer.createApp(FragmentConflictDialog)
    app.provide(ssrContextKey, {})
    app.component('ElDialog', defineComponent({
        props:        { modelValue: Boolean },
        inheritAttrs: false,
        setup:        (props, { attrs, slots }) => () =>
            h('dialog', { ...attrs }, props.modelValue ? slots.default?.() : []),
    }))
    app.mount(root)
    onTestFinished(() => app.unmount())

    return root
}

async function deleted(store: Awaited<ReturnType<typeof open>>, text: string) {
    write.mockResolvedValueOnce({ status: 'conflict', disk: null })
    await store.saveFragment('f', text)
    store.openConflict('f')
    await nextTick()
}

function requestDeletion(root: Host) {
    let accept!: () => void
    const confirm = vi.fn(() => new Promise<void>(r => { accept = r }))
    Object.assign(ElMessageBox, { confirm })
    root.click('接受删除')
    expect(confirm).toHaveBeenCalledOnce()

    return accept
}

it('F2：A 的接受删除确认迟到，不能替同场景同片段的 B 提交', async() => {
    const store = await open('/A')
    const root = mountDialog()
    await deleted(store, 'A-local')
    const accept = requestDeletion(root)
    resolve.mockResolvedValueOnce({ status: 'resolved', body: null })

    await store.openRoot('/B')
    await deleted(store, 'B-local')
    accept()
    await vi.advanceTimersByTimeAsync(0)
    expect(resolve).not.toHaveBeenCalled()
    expect(store.conflictTarget).toMatchObject({ root: '/B', local: 'B-local' })
    expect(localStorage.getItem('ss-fragment-drafts-v1:/B')).toContain('B-local')
    expect(root.find('button', '接受删除')).toBeDefined()
})

it('F2：关闭再开同路径后即使复用了同一份草稿也要重新确认删除', async() => {
    const store = await open('/A')
    const root = mountDialog()
    await deleted(store, 'A-local')
    const accept = requestDeletion(root)

    store.closeProject()
    read.mockReturnValue(scene(null))
    await store.openRoot('/A')
    store.openConflict('f')
    accept()
    await vi.advanceTimersByTimeAsync(0)
    expect(resolve).not.toHaveBeenCalled()
    expect(store.conflictTarget?.local).toBe('A-local')
    expect(root.find('button', '接受删除')).toBeDefined()

    // 只允许本轮窗口内重新确认的决定。
    resolve.mockResolvedValueOnce({ status: 'resolved', body: null })
    requestDeletion(root)()
    await vi.advanceTimersByTimeAsync(0)
    expect(resolve).toHaveBeenCalledOnce()
    expect(resolve).toHaveBeenCalledWith(expect.objectContaining({ root: '/A', choice: 'take_disk', text: 'A-local' }))
    expect(store.conflictTarget).toBeNull()
})

it('F5：A 的决策成功迟到，B 的同名冲突框仍可操作，也不在 B 补读场景', async() => {
    const store = await open('/A')
    const root = mountDialog()
    await deleted(store, 'A-local')
    let finish!: (v: unknown) => void
    resolve.mockImplementationOnce(() => new Promise(r => { finish = r }))
    root.click('保留本地（重建片段）')
    expect(resolve).toHaveBeenCalledWith(expect.objectContaining({ root: '/A', choice: 'keep_local' }))

    read.mockReturnValue(scene('B正文'))
    await store.openRoot('/B')
    await deleted(store, 'B-local')
    expect(root.find('button', '接受删除')?.props.disabled).toBe(false)
    read.mockClear()
    finish({ status: 'resolved', body: 'A-local\n' })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.conflictTarget).toMatchObject({ root: '/B', local: 'B-local', disk: null })
    expect(root.find('button', '接受删除')?.props.disabled).toBe(false)
    expect(read).not.toHaveBeenCalled()
    expect(store.scene?.fragments[0].text).toBe('B正文')
})

it.each([
    ['/B', '正文'],
    ['/A', '正文'],
    ['/A', '场景不存在'],
])('F5：解决后 A/s 的迟到回读不能影响新会话 %s/s（%s）', async(project, outcome) => {
    const store = await open('/A')
    await deleted(store, 'A-local')
    let finish!: (v: unknown) => void
    read.mockImplementationOnce(() => new Promise(r => { finish = r }))
    resolve.mockResolvedValueOnce({ status: 'resolved', body: 'A-local\n' })
    await store.resolveConflict('f', 'keep_local', 'A-local', null)
    expect(read).toHaveBeenLastCalledWith({ root: '/A', sceneId: 's' })

    if (project === '/A') store.closeProject()
    read.mockReturnValue(scene('新会话正文'))
    await store.openRoot(project)
    finish(outcome === '正文' ? scene('A-OLD') : Promise.reject(new Error('场景 \'s\' 不存在')))
    await vi.advanceTimersByTimeAsync(0)
    expect(store.scene?.fragments[0].text).toBe('新会话正文')
})

it('F5：同路径重开后的新编辑和暂存不被旧决策回执清除', async() => {
    const store = await open('/A')
    await deleted(store, 'A-local')
    let finish!: (v: unknown) => void
    resolve.mockImplementationOnce(() => new Promise(r => { finish = r }))
    const pending = store.resolveConflict('f', 'keep_local', 'A-local', null)
    store.closeProject()
    read.mockReturnValue(scene('A-NEW'))
    await store.openRoot('/A')
    store.editFragment('f', 'A-续写')
    store.openConflict('f')
    finish({ status: 'resolved', body: 'A-local\n' })
    expect(await pending).toBe('resolved')
    expect(store.draftFor('f')?.local).toBe('A-续写')
    expect(localStorage.getItem('ss-fragment-drafts-v1:/A')).toContain('A-续写')
    expect(store.conflictTarget).toBe(store.draftFor('f'))
    expect(store.scene?.fragments[0].text).toBe('A-NEW')
})

it('F5：同一草稿关窗再打开，旧决策不能结束新一轮对比', async() => {
    const store = await open('/A')
    await deleted(store, 'A-local')
    let finish!: (v: unknown) => void
    resolve.mockImplementationOnce(() => new Promise(r => { finish = r }))
    const pending = store.resolveConflict('f', 'keep_local', 'A-local', null)
    store.closeConflict()
    store.openConflict('f')
    finish({ status: 'resolved', body: 'A-local\n' })
    await pending
    expect(store.conflictTarget?.local).toBe('A-local')
    expect(store.draftFor('f')).toBe(store.conflictTarget)
})

it('F5：回读期间新建的同名冲突保留自己的盘面', async() => {
    const store = await open('/A')
    await deleted(store, 'A-local')
    let finish!: (v: unknown) => void
    read.mockImplementationOnce(() => new Promise(r => { finish = r }))
    resolve.mockResolvedValueOnce({ status: 'resolved', body: 'A-local\n' })
    await store.resolveConflict('f', 'keep_local', 'A-local', null)
    await deleted(store, '新稿')
    finish(scene('A-OLD'))
    await vi.advanceTimersByTimeAsync(0)
    expect(store.conflictTarget).toMatchObject({ local: '新稿', disk: null })
})

it('F2：确认删除期间同一草稿已续写，旧文本不能再用于接受删除', async() => {
    const store = await open('/A')
    const root = mountDialog()
    await deleted(store, 'A-local')
    const accept = requestDeletion(root)
    store.editFragment('f', 'A-续写')
    accept()
    await vi.advanceTimersByTimeAsync(0)
    expect(resolve).not.toHaveBeenCalled()
    expect(store.conflictTarget?.local).toBe('A-续写')
})

it('F5：决策等待期间的续写不能跟着旧稿一起清理', async() => {
    const store = await open('/A')
    await deleted(store, 'A-local')
    let finish!: (v: unknown) => void
    resolve.mockImplementationOnce(() => new Promise(r => { finish = r }))
    const pending = store.resolveConflict('f', 'keep_local', 'A-local', null)
    store.editFragment('f', 'A-续写')
    finish({ status: 'resolved', body: 'A-local\n' })
    await pending
    expect(store.draftFor('f')?.local).toBe('A-续写')
    expect(store.conflictTarget).toBe(store.draftFor('f'))
})

it('F5：旧弹框的退出动画结束不能关闭新书的冲突框', async() => {
    const store = await open('/A')
    const root = mountDialog()
    await deleted(store, 'A-local')
    const old = { ...root.find('dialog')!.props }

    // mock 透传 attrs：捕获到的就是组件真正绑定的回调集合。关窗通道只有
    // before-close；退出动画尾的 closed / update:modelValue 没有监听者，
    // 迟到事件无处可去——补绑 @closed="close" 一类改动会让本用例变红。
    expect(typeof old['before-close']).toBe('function')
    expect(old.onClosed).toBeUndefined()
    expect(old['onUpdate:modelValue']).toBeUndefined()
    root.click('取消')
    expect(store.conflictTarget).toBeNull();
    (old['before-close'] as () => void)() // 旧实例的关窗回调迟到：此刻已无目标，安全返回
    expect(store.conflictTarget).toBeNull()

    await store.openRoot('/B')
    await deleted(store, 'B-local')
    const closed = old.onClosed as (() => void) | undefined
    closed?.() // 旧实例的退出动画结束事件迟到
    const update = old['onUpdate:modelValue'] as ((value: boolean) => void) | undefined
    update?.(false)
    await nextTick()
    expect(store.conflictTarget?.local).toBe('B-local')
    expect(root.find('button', '接受删除')).toBeDefined()
})

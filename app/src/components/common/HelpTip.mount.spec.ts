// @vitest-environment merge-test
// 说明气泡 — 交互回归（Vue 自定义渲染器挂真实 HelpTip，宿主节点自己提供）
//
// Vitest 跑在 Node、没有 DOM。ElPopover teleport 到 body 并依赖布局 API，这里
// 只模拟 HelpTip 依赖的那部分契约：点参照元素切换并向外发 update:visible，
// visible 为真时渲染默认插槽。钉住的行为：图标按钮的展开态跟随气泡开合、
// 正文只在展开时存在、Esc 关闭（气泡是纯文本、焦点留在图标上，ElPopover
// 自己不处理这个 Esc）、其它按键不关。
import { createRenderer, defineComponent, h, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.doMock('element-plus/es', () => ({
    ElPopover: defineComponent({
        inheritAttrs: false,
        props:        {
            visible:    Boolean,
            placement:  String,
            width:      [Number, String],
            persistent: Boolean,
            trigger:    String,
        },
        emits: ['update:visible'],
        setup(props, { slots, emit }) {
            return () => [
                h(
                    'span',
                    { class: 'stub-reference', onClick: () => emit('update:visible', !props.visible) },
                    slots.reference?.(),
                ),
                props.visible ? h('div', { class: 'stub-content' }, slots.default?.()) : null,
            ]
        },
    }),
}))
const { default: HelpTip } = await import('./HelpTip.vue')

// ── 宿主节点：只有树形结构与 props ──────────────────────────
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

    find(tag: string): ElementNode | undefined {
        if (this.tag === tag) return this
        for (const child of this.children) {
            const match = child.find(tag)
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

const NOTE = '气泡里的说明'

async function mountTip() {
    const root = new ElementNode('root')
    const app = renderer.createApp({ render: () => h(HelpTip, { label: '关于线索的说明' }, { default: () => h('p', NOTE) }) })
    app.mount(root)
    onTestFinished(() => app.unmount())
    await nextTick()

    return {
        root,
        button: () => root.find('button')!,
    }
}

/** 图标是否处于展开态（HelpTip 用 is-open 标记） */
function isOpen(button: ElementNode): boolean {
    return String(button.props.class).split(' ')
        .includes('is-open')
}

/** 点图标（经 ElPopover 的参照元素切换） */
async function clickIcon(root: ElementNode) {
    const onClick = root.find('span')!.props.onClick as () => void
    onClick()
    await nextTick()
}

/** 焦点在图标上时按键：只带 key，足以让 Vue 的按键修饰符判定 */
async function press(button: ElementNode, key: string) {
    const onKeydown = button.props.onKeydown as (e: { key: string; stopPropagation(): void }) => void
    onKeydown({ key, stopPropagation() {} })
    await nextTick()
}

it('展开态跟随气泡开合；正文只在展开时存在', async() => {
    const { root, button } = await mountTip()
    expect(button().props['aria-label']).toBe('关于线索的说明')
    expect(isOpen(button())).toBe(false)
    expect(root.content).not.toContain(NOTE)

    // 点图标：打开
    await clickIcon(root)
    expect(isOpen(button())).toBe(true)
    expect(root.content).toContain(NOTE)

    // 再点一次：关闭
    await clickIcon(root)
    expect(isOpen(button())).toBe(false)
    expect(root.content).not.toContain(NOTE)
})

it('Esc 关闭已展开的气泡，其它按键不关；收起时按 Esc 不会误开', async() => {
    const { root, button } = await mountTip()

    await press(button(), 'Escape')
    expect(isOpen(button())).toBe(false)

    await clickIcon(root)
    expect(isOpen(button())).toBe(true)

    await press(button(), 'Enter')
    expect(isOpen(button())).toBe(true)

    await press(button(), 'Escape')
    expect(isOpen(button())).toBe(false)
    expect(root.content).not.toContain(NOTE)
})

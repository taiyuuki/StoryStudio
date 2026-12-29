// @vitest-environment merge-test
// 审稿统计条 — 计数与激活态（Vue 自定义渲染器挂真实组件 + 真实 review store）
//
// 钉住的契约：五个片的数字与 overview.stats 一致；前四片点击即 toggleSeverity、
// 激活态跟随 severities；「已忽略」只是计数展示（不参与筛选，再点也不变）。
// 宿主节点的写法参考 ThreadBoard.mount.spec.ts（那份文件不归本目录所有，
// 这里独立实现一份，不从它 import）。
import { createRenderer, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    }), 
}))

// ui store 在模块加载期读 localStorage（persist 配置）、workspace 连带建 ui 需 document
vi.hoisted(() => {
    vi.stubGlobal('localStorage', {
        getItem:    () => null,
        setItem:    () => {},
        removeItem: () => {},
        clear:      () => {},
    })
})

import { createPinia, disposePinia, setActivePinia } from 'pinia'
import ReviewStats from './ReviewStats.vue'
import { REVIEW_OVERVIEW } from './review.fixture'
import { useReviewStore } from '@/stores/review'

// ── 宿主节点：只有树形结构与 props，没有任何布局 ──────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    style:    Record<string, string | undefined> = {}

    constructor(public tag: string, public _text = '') {
        super()
        this.text = _text
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }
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

function descendants(node: HostNode): HostNode[] {
    const out: HostNode[] = []
    for (const child of node.children) {
        out.push(child)
        out.push(...descendants(child))
    }

    return out
}

async function settle(): Promise<void> {
    await nextTick()
    await nextTick()
}

async function mountStats(overview: typeof REVIEW_OVERVIEW | null) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const review = useReviewStore()
    review.overview = overview
    const root = new HostNode('root')
    const app = renderer.createApp(ReviewStats)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, review }
}

const chipOf = (root: HostNode, sev: string) =>
    descendants(root).find(n => n.props['data-sev'] === sev)!

function handler(node: HostNode, name: string): () => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-sev'])} 片上应有 ${name}`).toBeTypeOf('function')

    return fn as () => void
}

it('五个片的计数与 overview.stats 一致；共 N 条用 counts.total', async() => {
    const { root } = await mountStats(REVIEW_OVERVIEW)
    const text = root.content
    expect(text).toContain('错误 2')
    expect(text).toContain('警告 3')
    expect(text).toContain('提示 2')
    expect(text).toContain('信息 1')
    expect(text).toContain('已忽略 1')
    expect(text).toContain('共 8 条')
})

it('无 overview 时整个统计条不渲染', async() => {
    const { root } = await mountStats(null)
    expect(descendants(root).some(n => n.props['data-sev'] === 'error')).toBe(false)
})

it('点击前四片 = toggleSeverity；激活态跟随 severities；再点恢复', async() => {
    const { root, review } = await mountStats(REVIEW_OVERVIEW)
    const errChip = chipOf(root, 'error')
    expect(errChip.props['aria-pressed']).toBe(false)

    handler(errChip, 'onClick')()
    await settle()
    expect(review.severities).toEqual(['error'])
    expect(chipOf(root, 'error').props['aria-pressed']).toBe(true)
    expect(String(chipOf(root, 'error').props.class).split(/\s+/)).toContain('is-active')

    // 第二片：多选并存
    handler(chipOf(root, 'warning'), 'onClick')()
    await settle()
    expect(review.severities).toEqual(['error', 'warning'])

    // 再点 error 恢复；全清后无激活态
    handler(errChip, 'onClick')()
    handler(chipOf(root, 'warning'), 'onClick')()
    await settle()
    expect(review.severities).toEqual([])
    expect(chipOf(root, 'error').props['aria-pressed']).toBe(false)
})

it('「已忽略」片只是展示：没有点击处理器，点了也不改筛选', async() => {
    const { root, review } = await mountStats(REVIEW_OVERVIEW)
    const ignored = chipOf(root, 'ignored')
    expect(ignored.props.onClick).toBeUndefined()

    handler(chipOf(root, 'error'), 'onClick')()
    await settle()
    expect(review.severities).toEqual(['error']) // 已忽略片未参与
})

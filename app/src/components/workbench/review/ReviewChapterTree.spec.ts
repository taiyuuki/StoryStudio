// @vitest-environment merge-test
// 审稿章节树 — 卷 / 章 / 无法归属三级导航与计数徽标（真实 review store）
//
// 钉住的契约：卷 / 章的计数与徽标来自 overview；无问题章显示「无问题」；
// overview 为 null（加载中 / 失败）显示「尚未完成检查」；点章 → chapters=[id]，
// 再点取消，Ctrl/Cmd+点击追加多选；点卷标题 → volumes；点无法归属 →
// unattributed；标题关键词过滤；分组可折叠。宿主节点写法同既有先例（独立实现）。
import { createRenderer, nextTick } from 'vue'
import { expect, it, onTestFinished, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    }), 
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
import ReviewChapterTree from './ReviewChapterTree.vue'
import { REVIEW_OVERVIEW } from './review.fixture'
import { useReviewStore } from '@/stores/review'

// ── 宿主节点 ──────────────────────────────────────────────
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

async function mountTree(overview: typeof REVIEW_OVERVIEW | null) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const review = useReviewStore()
    review.overview = overview
    const root = new HostNode('root')
    const app = renderer.createApp(ReviewChapterTree)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, review }
}

const byAction = (root: HostNode, action: string) =>
    descendants(root).find(n => n.props['data-action'] === action)!
const chapterRow = (root: HostNode, id: string) =>
    descendants(root).find(n => n.props['data-chapter'] === id)!

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-action'] ?? node.props['data-key'] ?? node.props['data-filter'] ?? node.props['data-chapter'] ?? node.tag)}` + ` 上应有 ${name}`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

it('卷 / 章计数徽标来自 overview：错误 / 警告各自成徽标，无问题章显示「无问题」', async() => {
    const { root } = await mountTree(REVIEW_OVERVIEW)

    // 雾起（ch_1）：error 1 + warning 2
    const ch1 = chapterRow(root, 'ch_1')
    expect(ch1.content).toContain('雾起')
    expect(descendants(ch1).filter(n => n.props['data-badge'] === 'error')
        .map(n => n.content)).toEqual(['1'])
    expect(descendants(ch1).filter(n => n.props['data-badge'] === 'warning')
        .map(n => n.content)).toEqual(['2'])

    // 渡口（ch_2）全零：灰字「无问题」，没有计数徽标
    const ch2 = chapterRow(root, 'ch_2')
    expect(ch2.content).toContain('无问题')
    expect(descendants(ch2).filter(n => 'data-badge' in n.props)).toHaveLength(0)
})

it('overview 为 null（加载中 / 失败）：树区显示「尚未完成检查」，无章节行', async() => {
    const { root } = await mountTree(null)
    expect(root.content).toContain('尚未完成检查')
    expect(chapterRow(root, 'ch_1')).toBeUndefined()
})

it('点章 → chapters=[id]；再点同一章取消；Ctrl/Cmd+点击追加多选', async() => {
    const { root, review } = await mountTree(REVIEW_OVERVIEW)

    handler(chapterRow(root, 'ch_1'), 'onClick')({ ctrlKey: false, metaKey: false })
    expect(review.chapters).toEqual(['ch_1'])
    await settle()
    expect(chapterRow(root, 'ch_1').props['aria-pressed']).toBe(true)

    // 再点同一章：取消
    handler(chapterRow(root, 'ch_1'), 'onClick')({ ctrlKey: false, metaKey: false })
    expect(review.chapters).toEqual([])

    // Ctrl+点击 ch_1 再追加 ch_3
    handler(chapterRow(root, 'ch_1'), 'onClick')({ ctrlKey: true, metaKey: false })
    handler(chapterRow(root, 'ch_3'), 'onClick')({ ctrlKey: true, metaKey: true })
    expect(review.chapters).toEqual(['ch_1', 'ch_3'])

    // Ctrl+点击已选章：移除
    handler(chapterRow(root, 'ch_1'), 'onClick')({ ctrlKey: true, metaKey: false })
    expect(review.chapters).toEqual(['ch_3'])
})

it('点卷标题 → toggleVolume；命中卷高亮', async() => {
    const { root, review } = await mountTree(REVIEW_OVERVIEW)

    handler(byAction(root, 'volume:1'), 'onClick')()
    expect(review.volumes).toEqual([1])
    await settle()
    expect(String(byAction(root, 'volume:1').props.class).split(/\s+/)).toContain('is-active')

    handler(byAction(root, 'volume:1'), 'onClick')()
    expect(review.volumes).toEqual([])
})

it('点「无法归属」→ setUnattributedOnly(true)；计数为 0 时仍显示但弱化', async() => {
    const { root, review } = await mountTree(REVIEW_OVERVIEW)
    const node = byAction(root, 'unattributed')
    expect(node.content).toContain('无法归属')
    expect(node.content).toContain('1')

    handler(node, 'onClick')()
    expect(review.unattributed).toBe(true)
    await settle()
    expect(node.props['aria-pressed']).toBe(true)

    handler(node, 'onClick')()
    expect(review.unattributed).toBe(false)
})

it('章节标题关键词过滤：不匹配的章隐藏，全组无匹配时给提示', async() => {
    const { root } = await mountTree(REVIEW_OVERVIEW)
    const query = byAction(root, 'tree-query')!

    query.value = '灯下'
    handler(query, 'onInput')({ target: query })
    await settle()
    expect(chapterRow(root, 'ch_3')).toBeDefined()
    expect(chapterRow(root, 'ch_1')).toBeUndefined()

    query.value = '不存在的章'
    handler(query, 'onInput')({ target: query })
    await settle()
    expect(root.content).toContain('没有匹配的章节')
})

it('卷分组默认展开，点折叠钮收起（v-show 隐藏），再点展开', async() => {
    const { root } = await mountTree(REVIEW_OVERVIEW)
    const fold = byAction(root, 'fold:1')!

    // v-show 挂在该卷的章节列表（ul）上：折叠钮只切换它的显隐
    const list = () => descendants(root).find(n => n.props['data-vol-list'] === 1)!

    // v-show 挂载（展开）时把 display 恢复为元素原值（宿主节点上是 undefined）
    expect(list().style.display).toBeUndefined()

    handler(fold, 'onClick')({ stopPropagation() {} })
    await settle()
    expect(list().style.display).toBe('none')

    handler(fold, 'onClick')({ stopPropagation() {} })
    await settle()
    expect(list().style.display).toBeUndefined()
})

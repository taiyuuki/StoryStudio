// @vitest-environment merge-test
// 审稿问题清单 — 分页 / 选中 / 键盘游标 / 空态 / 滚动锚点（真实 review store）
//
// 钉住的契约：首批 60 条 + 「显示更多」每次 +60、清单一变重置分页；点击行 →
// select(key)、当前条高亮；↑ / ↓ 调 prev / next（端点不动）；空态两种文案
// （有筛选给清除按钮）；滚动把首个可见条写回 setScrollAnchor（无布局环境退化为
// 首行）且节流。宿主节点写法同既有先例（独立实现）。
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
import ReviewIssueList from './ReviewIssueList.vue'
import { REVIEW_OVERVIEW, overviewWithIssues } from './review.fixture'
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

    /** data-* 属性视图（scrollToKey 读 row.dataset.key） */
    get dataset(): Record<string, string | undefined> {
        return new Proxy({}, {
            get: (_t, key: string) => {
                const v = this.props[`data-${key}`]

                return v === undefined ? undefined : String(v)
            },
        })
    }

    /** 与真实 DOM 同名的子树查找（组件依赖 [attr] 与 [attr="value"] 两种形式） */
    querySelectorAll(selector: string): HostNode[] {
        const attr = /^\[([\w-]+)(?:="([^"]*)")?]$/.exec(selector)
        if (!attr) return []

        return descendants(this).filter(n => {
            const v = n.props[attr[1]!]
            if (v === undefined) return false
            if (attr[2] === undefined) return true

            return String(v) === attr[2]
        })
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

async function mountList(overview: typeof REVIEW_OVERVIEW) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const review = useReviewStore()
    review.overview = overview
    const root = new HostNode('root')
    const app = renderer.createApp(ReviewIssueList)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const listEl = descendants(root).find(n => n.props.role === 'listbox')!
    const rows = () => descendants(root).filter(n => 'data-key' in n.props)
    const rowOf = (key: string) => descendants(root).find(n => n.props['data-key'] === key)!

    return { root, review, listEl, rows, rowOf }
}

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-action'] ?? node.props['data-key'] ?? node.props['data-filter'] ?? node.props['data-chapter'] ?? node.tag)}` + ` 上应有 ${name}`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

it('首批最多渲染 60 条，底部「显示更多」每次 +60；清单一变重置分页', async() => {
    const { root, rows, review } = await mountList(overviewWithIssues(70))
    expect(rows()).toHaveLength(60)
    expect(root.content).toContain('显示更多（还有 10 条）')

    const more = descendants(root).find(n => n.props['data-action'] === 'show-more')!
    handler(more, 'onClick')()
    await settle()
    expect(rows()).toHaveLength(70)
    expect(descendants(root).some(n => n.props['data-action'] === 'show-more')).toBe(false)

    // 筛选一变（这里用严重度）：分页重置回首批
    review.toggleSeverity('error')
    await settle()
    expect(rows()).toHaveLength(18) // 70 条里 error 占 18（i % 4 === 0：0..68 共 17 条 + 无）
    expect(rows().every(n => String(n.props.class).split(/\s+/)
        .includes('is-error'))).toBe(true)
})

it('点击行 → select(key) 并高亮当前条；meta 里给规则名 / 章节 / 无法归属', async() => {
    const { review, rowOf, rows } = await mountList(REVIEW_OVERVIEW)
    expect(rows()).toHaveLength(REVIEW_OVERVIEW.issues.length)

    handler(rowOf('k_warn_2'), 'onClick')()
    expect(review.currentKey).toBe('k_warn_2')
    await settle()
    expect(String(rowOf('k_warn_2').props.class).split(/\s+/)).toContain('is-current')
    expect(rowOf('k_warn_2').props['aria-selected']).toBe(true)

    // 跨两章的条：首章标题 + 等2章；无法归属条有独立标记
    expect(rowOf('k_warn_2').content).toContain('雾起')
    expect(rowOf('k_warn_2').content).toContain('等2章')
    expect(rowOf('k_lost_1').content).toContain('无法归属')
    expect(rowOf('k_lost_1').content).not.toContain('等')
})

it('键盘 ↑ / ↓ 移动游标；端点不动（也不 preventDefault）', async() => {
    const { root, review, rowOf } = await mountList(REVIEW_OVERVIEW)

    // 没有选中时 ↓：currentIndex=-1，next() 返回 false，游标不动
    const before = review.currentKey
    const keydownAt = (key: string, target: HostNode) => {
        let prevented = false
        handler(listRoot(), 'onKeydown')({ key, preventDefault: () => { prevented = true }, target })

        return prevented
    }
    const listRoot = () => descendants(root).find(n => n.props.role === 'listbox')!
    keydownAt('ArrowDown', rowOf('k_err_1'))
    expect(review.currentKey).toBe(before) // 没选中：不动

    review.select('k_warn_1')
    await settle()

    keydownAt('ArrowDown', rowOf('k_warn_1'))
    expect(review.currentKey).toBe('k_warn_2') // 阅读序的下一条
    keydownAt('ArrowDown', rowOf('k_warn_2'))
    expect(review.currentKey).toBe('k_hint_1')

    keydownAt('ArrowUp', rowOf('k_hint_1'))
    expect(review.currentKey).toBe('k_warn_2')

    // 移到末条后再 ↓：next() 返回 false，游标停在末条
    const lastKey = review.visible[review.visible.length - 1]!.key
    review.select(lastKey)
    await settle()
    const stopped = keydownAt('ArrowDown', rowOf(lastKey))
    expect(review.currentKey).toBe(lastKey)
    expect(stopped).toBe(false) // 到端点：不拦截，容器照常滚动
})

it('空态两种文案：有筛选给「清除筛选」；无筛选且全书干净给「很好，没有未解决的问题」', async() => {
    const { root, review } = await mountList(REVIEW_OVERVIEW)

    // 有筛选但没命中：说清是筛选没命中，给一键恢复
    review.setKeyword('绝不出现的关键词xyz')
    await settle()
    expect(root.content).toContain('没有符合条件的问题')
    const clear = descendants(root).find(n => n.props['data-action'] === 'clear-filter')!
    expect(clear).toBeDefined()
    handler(clear, 'onClick')()
    await settle()
    expect(review.hasFilter).toBe(false)
    expect(root.content).toContain('第二章的视角漂移到了配角身上') // 清单恢复
    expect(descendants(root).some(n => n.props['data-action'] === 'clear-filter')).toBe(false)

    // 全书干净（无筛选且零问题）：真正的空状态
    const empty = JSON.parse(JSON.stringify(REVIEW_OVERVIEW)) as typeof REVIEW_OVERVIEW
    empty.stats.counts = { error: 0, warning: 0, hint: 0, info: 0, total: 0 }
    empty.issues = []
    review.overview = empty
    await settle()
    expect(review.visible).toHaveLength(0)
    expect(review.hasFilter).toBe(false)
    expect(root.content).toContain('很好，没有未解决的问题')
    expect(descendants(root).some(n => n.props['data-action'] === 'clear-filter')).toBe(false)
})

it('滚动把首个可见条写回 setScrollAnchor；150ms 内节流', async() => {
    const { review, listEl } = await mountList(REVIEW_OVERVIEW)

    // 无布局环境（宿主节点没有 getBoundingClientRect）：退化为首行
    handler(listEl, 'onScroll')()
    expect(review.scrollAnchorKey).toBe(review.visible[0]!.key)

    // 节流窗口内的第二次滚动不更新（把 anchor 清掉后立刻再滚，值不会被重新写入）
    review.setScrollAnchor(null)
    handler(listEl, 'onScroll')()
    expect(review.scrollAnchorKey).toBeNull()
})

it('当前条变化与重开工作台时都尝试滚到对应行（scrollIntoView 可选调用，宿主节点无此方法时安静跳过）', async() => {
    const { review, rowOf } = await mountList(REVIEW_OVERVIEW)

    // 宿主节点没有 scrollIntoView / scrollTop 之外的布局 API：这两条路径不应抛错
    review.select('k_hint_2')
    await settle()
    review.setScrollAnchor('k_warn_2')
    await settle()
    expect(rowOf('k_hint_2')).toBeDefined()
})

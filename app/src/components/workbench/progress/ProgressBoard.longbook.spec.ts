// @vitest-environment merge-test
// 写作进度看板 — 长书渲染量与耗时（宿主节点自己提供，写法同 ProgressBoard.spec.ts）
//
// 长书样例 24 卷 × 50 章 = 1200 行。钉住的行为：初次渲染默认只展开一卷（可见
// 行数远小于 1200）、当前场景所在卷跟随展开、筛选「已完成」时全部命中行可见、
// 手动再展开一卷时行数按卷叠加。渲染耗时用 console.info 记录，不做硬性断言。
import { createRenderer, h, nextTick } from 'vue'
import { expect, it, onTestFinished } from 'vitest'
import ProgressBoard from './ProgressBoard.vue'
import { longBookOverview } from './progress.fixture'
import type { ProgressOverviewDto } from '@/api/backend'

// ── 宿主节点：只有树形结构与 props，没有任何布局 ──────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''

    constructor(public tag: string, public _text = '') {
        super()

        // 渲染器只在更新时调 setText，初始文本在 createText 的参数里，直接落进 text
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

// ── 挂载与查找辅助 ────────────────────────────────────────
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

interface ExtraProps {
    loading?:        boolean
    error?:          string
    stale?:          boolean
    currentSceneId?: string | null
    draftWords?:     number | null
}

async function mountBoard(overview: ProgressOverviewDto | null, extra: ExtraProps = {}): Promise<HostNode> {
    const root = new HostNode('root')
    const app = renderer.createApp({
        setup: () => () => h(ProgressBoard, {
            overview,
            loading:        extra.loading ?? false,
            error:          extra.error ?? '',
            stale:          extra.stale ?? false,
            currentSceneId: extra.currentSceneId ?? null,
            draftWords:     extra.draftWords ?? null,
            onEnter:        () => {},
            onRetry:        () => {},
            onRefresh:      () => {},
        }),
    })
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()

    return root
}

const allOf = (root: HostNode) => descendants(root)
const rowsOf = (root: HostNode) => allOf(root).filter(n => 'data-chapter-key' in n.props)
const volumeHeadsOf = (root: HostNode) => allOf(root).filter(n => n.props['data-action'] === 'toggle-volume')
const volumeHeadOf = (root: HostNode, key: string) => allOf(root).find(n => n.props['data-action'] === 'toggle-volume' && n.props['data-volume-key'] === key)!
const byAction = (root: HostNode, action: string) => allOf(root).find(n => n.props['data-action'] === action)!

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag} 上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

// ── 用例 ──────────────────────────────────────────────────

it('长书 1200 行：初次渲染只展开第一卷，卷头 24 个；耗时记录到日志', async() => {
    const overview = longBookOverview()

    const started = performance.now()
    const root = await mountBoard(overview)
    const elapsed = performance.now() - started

    // 24 个卷头都在，但行只渲染默认展开的第一卷（第 1–50 章）
    expect(volumeHeadsOf(root)).toHaveLength(24)
    const rows = rowsOf(root)
    expect(rows).toHaveLength(50)
    expect(rows.length).toBeLessThan(1200)
    expect(rows[0]!.props['data-chapter-key']).toBe('ch_1')
    expect(rows[49]!.props['data-chapter-key']).toBe('ch_50')

    console.info(`[ProgressBoard] 长书 1200 行（24 卷）初次渲染（挂载 + 展开第一卷 50 行）耗时 ${elapsed.toFixed(1)}ms`)

    // 手动展开第二卷：行数按卷叠加，其余卷仍收起
    const startToggle = performance.now()
    handler(volumeHeadOf(root, 'v2'), 'onClick')()
    await settle()
    const toggleElapsed = performance.now() - startToggle
    expect(rowsOf(root)).toHaveLength(100)
    expect(volumeHeadOf(root, 'v3')!.props['aria-expanded']).toBe(false)
    console.info(`[ProgressBoard] 长书展开第二卷（新增 50 行）耗时 ${toggleElapsed.toFixed(1)}ms`)
})

it('当前场景在第 13 卷：默认展开的是那一卷，行内带正在写标记', async() => {
    const root = await mountBoard(longBookOverview(), { currentSceneId: 'sc_613' })

    // sc_613 属于第 613 章 → 第 13 卷（(613-1)/50 + 1）
    expect(volumeHeadOf(root, 'v13')!.props['aria-expanded']).toBe(true)
    expect(volumeHeadOf(root, 'v1')!.props['aria-expanded']).toBe(false)
    expect(rowsOf(root)).toHaveLength(50)

    const current = allOf(root).find(n => n.props['data-chapter-key'] === 'ch_613')!
    expect(current.props['aria-current']).toBe('true')
    expect(current.content).toContain('正在写')
})

it('筛选「已完成」：全部命中行可见（跨所有卷），行都是已完成', async() => {
    const overview = longBookOverview()
    const completedKeys = overview.chapters
        .filter(r => r.plan?.status === 'completed')
        .map(r => r.chapterId!)

    const root = await mountBoard(overview)

    const started = performance.now()
    handler(byAction(root, 'filter-completed'), 'onClick')()
    await settle()
    const elapsed = performance.now() - started

    const rows = rowsOf(root)
    expect(rows).toHaveLength(completedKeys.length)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.every(n => n.props['data-status'] === 'completed')).toBe(true)
    expect(rows.map(n => n.props['data-chapter-key']).sort()).toEqual([...completedKeys].sort())

    console.info(`[ProgressBoard] 长书筛选「已完成」（${completedKeys.length} 行跨 24 卷全展开）耗时 ${elapsed.toFixed(1)}ms`)
})

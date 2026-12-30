// @vitest-environment merge-test
// 审稿问题清单 — 分页 / 选中 / 键盘游标 / 空态 / 滚动锚点（真实 review store）
//
// 钉住的契约：首批 60 条 + 「显示更多」每次 +60、清单一变重置分页；点击行 →
// select(key)、当前条高亮；↑ / ↓ 调 prev / next（端点不动）；空态两种文案
// （有筛选给清除按钮）；滚动把首个可见条写回 setScrollAnchor（无布局环境退化为
// 首行）且节流；可视区尺寸变化（布局切换）只补「变化前完整可见、变化后越出」
// 的当前条一次最小滚动。宿主节点写法同既有先例（独立实现）。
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
import { useUiStore } from '@/stores/ui'

// ── 宿主节点 ──────────────────────────────────────────────
class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    style:    Record<string, string | undefined> = {}

    /** 定位间谍：用例按需给行挂 vi.fn()，revealKey 走真实分支调用它 */
    scrollIntoView?: () => void

    /** 布局矩形（用例按需赋值）：undefined = 无布局环境，与真实宿主一致 */
    getBoundingClientRect?: () => { top: number; bottom: number }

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

    // 与真实 DOM 的 insertBefore 同语义：节点已在树里时先摘下再插入（移动而非
    // 复制）——排序触发 keyed diff 移动行时，不摘旧位会把同一节点数两次
    if (node.parent) {
        const siblings = node.parent.children
        siblings.splice(siblings.indexOf(node), 1)
    }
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
    const ui = useUiStore()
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

    return { root, review, ui, listEl, rows, rowOf }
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

it('清单一变重置分页：筛掉一批后新清单仍长于首批，渲染回到 60 行', async() => {
    const { root, review, rows } = await mountList(overviewWithIssues(200))
    const more = () => descendants(root).find(n => n.props['data-action'] === 'show-more')!
    handler(more(), 'onClick')()
    await settle()
    handler(more(), 'onClick')()
    await settle()
    expect(rows()).toHaveLength(180) // 手动展开两页：60 → 120 → 180

    // 筛掉 error（i % 4 === 0 共 50 条）：新清单 150 条仍长于首批——
    // 清单一变必须重置回首批 60；若 shown 停在 180，这里会渲染出全部 150 条
    review.toggleSeverity('warning')
    review.toggleSeverity('hint')
    review.toggleSeverity('info')
    await settle()
    expect(review.visible).toHaveLength(150)
    expect(rows()).toHaveLength(60)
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

// ── 定位跟随游标：渲染范围先覆盖目标，再滚动 ──────────────

/** 前 100 条 info、后 30 条 error 的长清单：筛选 / 排序会把游标挪进未渲染区间或筛掉它 */
function overviewInfosFirst(): typeof REVIEW_OVERVIEW {
    const base = overviewWithIssues(130)

    return { ...base, issues: base.issues.map((it, i) => ({ ...it, severity: i < 100 ? 'info' : 'error' })) }
}

it('游标走出首批：next() 后下一行已渲染且成为当前行（渲染范围扩到所在页）', async() => {
    const { review, rows, rowOf } = await mountList(overviewWithIssues(130))
    review.select('k_bulk_59') // 第 60 条（首批末行）
    await settle()
    expect(rows()).toHaveLength(60)

    expect(review.next()).toBe(true) // → 第 61 条（下标 60）：原实现没渲染这一行
    await settle()
    expect(review.currentKey).toBe('k_bulk_60')
    expect(rows()).toHaveLength(120) // 扩到所在页
    expect(rowOf('k_bulk_60')).toBeDefined()
    expect(String(rowOf('k_bulk_60').props.class).split(/\s+/)).toContain('is-current')

    review.select('k_bulk_119') // 第 120 条（已渲染范围内）
    await settle()
    expect(rows()).toHaveLength(120)

    expect(review.next()).toBe(true) // → 第 121 条：再扩一页（120 → 180）
    await settle()
    expect(review.currentKey).toBe('k_bulk_120')
    expect(rows()).toHaveLength(130) // 渲染行数以清单长度封顶：130 = min(shown, 130)
    expect(rowOf('k_bulk_120')).toBeDefined()
})

it('重拉后当前条在第 61 位及之后：分页重置后仍扩页渲染并尝试定位；重开工作台同样', async() => {
    const { review, rows, rowOf } = await mountList(overviewWithIssues(130))
    review.select('k_bulk_70') // 第 71 条
    await settle()
    expect(rows()).toHaveLength(120)

    // 重拉：总览换成新对象（清单一变 → 分页重置到首批），当前条仍在第 71 位
    review.overview = overviewWithIssues(131)
    await settle()
    expect(review.currentKey).toBe('k_bulk_70')
    expect(rows()).toHaveLength(120) // 重置到 60 后又扩回覆盖当前条
    expect(rowOf('k_bulk_70')).toBeDefined()
})

it('重开工作台（ui.reviewOpen false → true）：定位滚动锚点，锚点超出首批时扩页渲染', async() => {
    const { review, ui, rows, rowOf } = await mountList(overviewWithIssues(130))
    review.setScrollAnchor('k_bulk_100') // 第 101 条（超出首批）
    ui.reviewOpen = false
    await settle()

    ui.reviewOpen = true
    await settle()
    expect(rows()).toHaveLength(120)
    expect(rowOf('k_bulk_100')).toBeDefined()
})

// ── 锚点优先入口：先恢复浏览位置，再保证当前条在视野内 ────

/** 给当前已渲染的行挂定位间谍，记录调用顺序 */
function spyRows(rows: HostNode[]): void {
    for (const n of rows) n.scrollIntoView = vi.fn()
}

it('重开工作台：先按锚点恢复浏览位置，再把当前条补进视野（锚点行先滚、当前条后滚）', async() => {
    const { review, ui, rows, rowOf } = await mountList(overviewWithIssues(130))
    review.select('k_bulk_100')
    review.setScrollAnchor('k_bulk_90')
    await settle()
    spyRows(rows()) // 锚点与当前条都已渲染（第 91、101 行）

    ui.reviewOpen = false
    await settle()
    ui.reviewOpen = true
    await settle()
    await settle() // 第二段「补进当前条」的滚动在锚点滚动之后的微任务拍上，多等一拍

    const anchorRow = rowOf('k_bulk_90')
    const currentRow = rowOf('k_bulk_100')
    expect(anchorRow).not.toBe(currentRow) // 不同的两行
    expect(anchorRow.scrollIntoView).toHaveBeenCalled() // 先恢复浏览位置
    expect(currentRow.scrollIntoView).toHaveBeenCalled() // 再补进当前条
    expect(vi.mocked(currentRow.scrollIntoView!).mock.invocationCallOrder[0])
        .toBeGreaterThan(vi.mocked(anchorRow.scrollIntoView!).mock.invocationCallOrder[0])
})

it('清单一变（重拉）：先按锚点恢复浏览位置，再把当前条补进视野', async() => {
    const { review, rows, rowOf } = await mountList(overviewWithIssues(130))
    review.select('k_bulk_100')
    review.setScrollAnchor('k_bulk_90')
    await settle()
    spyRows(rows())

    // 清单一变（总览换成新对象）：分页重置后再恢复——keyed diff 复用同键行，
    // 行上的间谍保持有效
    review.overview = overviewWithIssues(131)
    await settle()
    await settle() // 第二段「补进当前条」的滚动在锚点滚动之后的微任务拍上，多等一拍

    const anchorRow = rowOf('k_bulk_90')
    const currentRow = rowOf('k_bulk_100')
    expect(anchorRow.scrollIntoView).toHaveBeenCalled() // 先恢复浏览位置
    expect(currentRow.scrollIntoView).toHaveBeenCalled() // 再补进当前条
    expect(vi.mocked(currentRow.scrollIntoView!).mock.invocationCallOrder[0])
        .toBeGreaterThan(vi.mocked(anchorRow.scrollIntoView!).mock.invocationCallOrder[0])
})

it('锚点与当前条重合或没有锚点：只定位一次，不重复滚动', async() => {
    const { review, ui, rows, rowOf } = await mountList(overviewWithIssues(130))
    review.select('k_bulk_100')

    // 锚点 == 当前条：恢复锚点即恢复当前条，不再补滚
    review.setScrollAnchor('k_bulk_100')
    await settle()
    spyRows(rows())
    ui.reviewOpen = false
    await settle()
    ui.reviewOpen = true
    await settle()
    expect(rowOf('k_bulk_100').scrollIntoView).toHaveBeenCalledTimes(1)

    // 没有锚点：只定位当前条
    review.setScrollAnchor(null)
    spyRows(rows())
    ui.reviewOpen = false
    await settle()
    ui.reviewOpen = true
    await settle()
    expect(rowOf('k_bulk_100').scrollIntoView).toHaveBeenCalledTimes(1)
})

it('筛选 / 排序后当前条仍可见但在第 60 位之后：渲染并定位；被筛掉则退回顶部', async() => {
    const { review, listEl, rows, rowOf } = await mountList(overviewInfosFirst())
    review.select('k_bulk_90') // info 段的第 91 条
    await settle()

    // 排序 severity：error 段排到前面，k_bulk_90 被挪到下标 120 → 分页重置后
    // 再扩页覆盖；渲染行数以清单长度（130）封顶
    review.setSort('severity')
    await settle()
    expect(review.visible.findIndex(i => i.key === 'k_bulk_90')).toBe(120)
    expect(rows()).toHaveLength(130)
    expect(rowOf('k_bulk_90')).toBeDefined()

    // 筛选 info：当前条落在第 91 位（超出首批 60），分页重置到首批后再扩页
    // 覆盖它；扩到 120 但清单只剩 100 条，渲染行数以清单长度封顶
    review.toggleSeverity('info')
    await settle()
    expect(review.currentKey).toBe('k_bulk_90')
    expect(rows()).toHaveLength(100)
    expect(rowOf('k_bulk_90')).toBeDefined()

    // 只留 error：当前条（info）被筛掉 → 找不到，退回顶部路径
    const listNode = listEl as unknown as { scrollTop: number }
    listNode.scrollTop = 42 // 模拟已滚动：退回路径要把它置 0
    review.resetFilters()
    review.toggleSeverity('error')
    await settle()
    expect(review.currentIndex).toBe(-1)
    expect(rowOf('k_bulk_90')).toBeUndefined()
    expect(rows()).toHaveLength(30)
    expect(listNode.scrollTop).toBe(0)
})

it('长列表连续导航：从第 55 条连续 next() 20 次，每一步当前行都已渲染', async() => {
    const { review, rowOf } = await mountList(overviewWithIssues(130))
    review.select('k_bulk_54') // 第 55 条（首批内）
    await settle()

    for (let step = 1; step <= 20; step++) {
        expect(review.next()).toBe(true)
        await settle()
        const key = `k_bulk_${54 + step}`
        expect(rowOf(key), `第 ${55 + step} 条（${key}）应已渲染`).toBeDefined()
        expect(String(rowOf(key).props.class).split(/\s+/)).toContain('is-current')
    }
    expect(review.currentKey).toBe('k_bulk_74')
})

// ── 可视区尺寸变化补滚：布局动态变化（窄窗口双栏 ↔ 上下两段）会把已完整可见
//    的当前条挤出视野。RO 桩捕获回调与 observe 的目标，用例给容器与各行挂可控
//    矩形、手动 fire 一次尺寸变化来驱动；断言只看宿主节点层面的调用语义 ──

/** ResizeObserver 桩：记录 observe / unobserve / disconnect，用例用 fire 手动投放回调 */
class StubResizeObserver {
    static all: StubResizeObserver[] = []

    disconnected = false
    observed: unknown[] = []

    constructor(private callback: (entries: { target: unknown; contentRect: { width: number; height: number } }[]) => void) {
        StubResizeObserver.all.push(this)
    }

    observe(target: unknown): void {

        // 与真实 ResizeObserver 同语义：重复 observe 同一目标是空操作
        if (this.observed.includes(target)) return
        this.observed.push(target)
    }

    unobserve(target: unknown): void {
        this.observed = this.observed.filter(t => t !== target)
    }

    disconnect(): void {
        this.disconnected = true
    }

    /** 手动投放一次回调：每个观察目标各带一份该尺寸的 contentRect */
    fire(width: number, height: number): void {
        this.callback(this.observed.map(target => ({ target, contentRect: { width, height } })))
    }
}

/** 给全局挂 RO 桩，测试结束后恢复原状（原来没有就删掉，不给后续用例留泄漏） */
function stubResizeObserver(): void {
    const saved = (globalThis as Record<string, unknown>).ResizeObserver
    StubResizeObserver.all = []
    vi.stubGlobal('ResizeObserver', StubResizeObserver)
    onTestFinished(() => {
        if (saved === undefined) delete (globalThis as Record<string, unknown>).ResizeObserver
        else (globalThis as Record<string, unknown>).ResizeObserver = saved
    })
}

const lastRO = (): StubResizeObserver => StubResizeObserver.all.at(-1)!

/** 最小可控布局：容器高 / 滚动位置可变，第 i 行的矩形由它推出（行高 40、行距 45） */
function attachGeometry(listEl: HostNode, rows: HostNode[], layout: { containerH: number; scrollTop: number }): void {
    listEl.getBoundingClientRect = () => ({ top: 0, bottom: layout.containerH, height: layout.containerH })
    rows.forEach((row, i) => {
        row.getBoundingClientRect = () => {
            const top = i * 45 - layout.scrollTop

            return { top, bottom: top + 40, height: 40 }
        }
    })
}

/** 尺寸变化用例的公共前置：RO 桩 + 140 条清单 + 选中第 121 条 + 可控几何与定位间谍 */
async function mountForResize() {
    stubResizeObserver()
    const mounted = await mountList(overviewWithIssues(140))
    const { review, listEl, rows, rowOf } = mounted

    // 同压力测试场景：选中第 121 条，定位把渲染范围扩到它所在页
    review.select('k_bulk_120')
    await settle()

    // 真实浏览器里定位到当前条会伴随滚动事件：用它把「此刻完整可见」测出来。
    // 行底贴着容器底边（行顶 560、底 600，容器高 600）——同真实 bug 场景：
    // 当前条完整可见但贴着底缘，收缩后首当其冲被挤出
    const layout = { containerH: 600, scrollTop: 120 * 45 + 40 - 600 }
    attachGeometry(listEl, rows(), layout)
    handler(listEl, 'onScroll')()
    const currentRow = rowOf('k_bulk_120')
    currentRow.scrollIntoView = vi.fn()

    const ro = lastRO()
    expect(ro, '应已创建 ResizeObserver 并观察清单容器（补滚入口存在的前提）').toBeDefined()
    expect(ro.observed, '观察的应是清单滚动容器 ul.rv-list-rows').toContain(listEl)

    // 首拍只是基线：observe 本身就会回调一次，不算「尺寸变化」
    ro.fire(760, 600)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()

    return { ...mounted, layout, currentRow, ro }
}

it('收缩后当前条越出底边：对当前条补一次 nearest 滚动；同尺寸重复回调不再滚', async() => {
    const { currentRow, layout, ro } = await mountForResize()

    // 中央工作区 760 → 650：审稿视图从双栏切上下两段，清单可视区 600 → 500，
    // 当前条（顶 560、底 600）被挤出 500 的底边 → 补一次最小滚动
    layout.containerH = 500
    ro.fire(650, 500)
    expect(currentRow.scrollIntoView).toHaveBeenCalledTimes(1)
    expect(vi.mocked(currentRow.scrollIntoView!).mock.calls[0]).toEqual([{ block: 'nearest' }])

    // 补滚只改 scrollTop 不改容器尺寸：同尺寸的重复回调（防循环）不再滚
    ro.fire(650, 500)
    expect(currentRow.scrollIntoView).toHaveBeenCalledTimes(1)
})

it('尺寸变化后当前条仍完整可见（清单变高）：不滚动', async() => {
    const { currentRow, ro } = await mountForResize()

    ro.fire(760, 700) // 变高：当前条离底边更远，仍在视野内
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()
})

it('尺寸变化前当前条已被用户滚出视野：不滚动（不打扰主动滚动）', async() => {
    const { listEl, currentRow, layout, ro } = await mountForResize()

    // 用户把当前条完全滚出容器顶缘（滚去更下面）：滚动事件把可见性测成 false
    layout.scrollTop = 120 * 45 + 41
    handler(listEl, 'onScroll')()
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()

    layout.containerH = 500
    ro.fire(650, 500)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()
})

it('高度 0 往返（关 / 重开工作台）不在本入口处理；同尺寸重复回调直接返回', async() => {
    const { currentRow, ro } = await mountForResize()

    // 关闭：v-show 使清单高度归 0 —— 重开已有锚点优先恢复入口，这里不抢
    ro.fire(760, 0)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()

    // 从 0 恢复有高度（重开）：同样跳过
    ro.fire(760, 600)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()

    // 同尺寸的重复回调（宽高都没变）：直接返回
    ro.fire(760, 600)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()
})

it('高度 0 往返在几何同步下也不滚：关闭不滚；重开瞬间（锚点恢复未跑）仍不滚', async() => {
    const { currentRow, layout, ro } = await mountForResize()

    // 关闭（v-show）：几何与回调尺寸同步——容器矩形高度真的归 0，守卫才
    // 会被观察到（几何不动的话测出来恒是「可见」，守卫在不在都一样）
    layout.containerH = 0
    ro.fire(760, 0)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()

    // 重开瞬间：容器恢复有高度，但锚点优先恢复还没跑——scrollTop 已回 0，
    // 当前条此刻不在视野内。补滚是重开入口的事，这里仍不滚
    layout.containerH = 600
    layout.scrollTop = 0
    ro.fire(760, 600)
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()
})

it('清单容器节点更换（空态 ↔ 列表）：重新观察新节点，尺寸变化补滚仍工作', async() => {
    stubResizeObserver()
    const { review, root, listEl, rows, rowOf } = await mountList(REVIEW_OVERVIEW)
    const ro = lastRO()

    // 筛选到空态：ul 被 v-if 卸掉，旧节点应解除观察
    review.setKeyword('绝不出现的关键词xyz')
    await settle()
    expect(descendants(root).some(n => n.props.role === 'listbox')).toBe(false)
    expect(ro.observed).not.toContain(listEl)

    // 清除筛选：ul 重新创建，必须重新观察新节点——漏了的话此后尺寸变化
    // 处理静默失效
    review.resetFilters()
    await settle()
    const freshList = descendants(root).find(n => n.props.role === 'listbox')!
    expect(freshList, '重新创建的应是新容器节点').not.toBe(listEl)
    expect(ro.observed, '新容器节点应重新被观察').toContain(freshList)
    expect(ro.observed).not.toContain(listEl)

    // 新节点上的补滚仍工作：选中当前条、挂几何滚到贴底缘，收缩把它挤出。
    // 8 条清单内容高 8×45=360，容器 200 裟得下「贴底缘 → 收缩被挤出」
    review.select('k_hint_2')
    await settle()
    const idx = review.visible.findIndex(i => i.key === 'k_hint_2')
    const layout = { containerH: 200, scrollTop: idx * 45 + 40 - 200 }
    attachGeometry(freshList, rows(), layout)
    handler(freshList, 'onScroll')() // 用滚动事件把「此刻完整可见」测出来
    const currentRow = rowOf('k_hint_2')
    currentRow.scrollIntoView = vi.fn()

    ro.fire(760, 200) // 首拍只是基线
    expect(currentRow.scrollIntoView).not.toHaveBeenCalled()

    layout.containerH = 120
    ro.fire(650, 120)
    expect(currentRow.scrollIntoView).toHaveBeenCalledTimes(1)
    expect(vi.mocked(currentRow.scrollIntoView!).mock.calls[0]).toEqual([{ block: 'nearest' }])
})

it('卸载时 disconnect 清掉观察，不泄漏', async() => {
    stubResizeObserver()

    // 这条清理回调先于 mountList 注册：LIFO 下它在 app.unmount 之后执行，
    // 正好能断言卸载后的观察器状态
    onTestFinished(() => {
        expect(StubResizeObserver.all.length, '应已创建 ResizeObserver').toBeGreaterThan(0)
        expect(lastRO().disconnected, '卸载时应 disconnect 观察器').toBe(true)
    })

    await mountList(REVIEW_OVERVIEW)
    expect(StubResizeObserver.all.length, '挂载后应已创建 ResizeObserver').toBeGreaterThan(0)
    expect(lastRO().observed.length, '挂载后应已观察清单容器').toBeGreaterThan(0)
})

it('没有 ResizeObserver 的环境：挂载与定位流程安静跳过，不抛错', async() => {

    // 本文件所在的 node 宿主本就没有 ResizeObserver；防上游用例泄漏桩，先确保没有
    delete (globalThis as Record<string, unknown>).ResizeObserver
    const { review, rowOf } = await mountList(REVIEW_OVERVIEW)
    review.select('k_hint_2')
    await settle()
    expect(rowOf('k_hint_2')).toBeDefined()
})

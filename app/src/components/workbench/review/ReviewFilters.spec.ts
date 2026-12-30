// @vitest-environment merge-test
// 审稿筛选行 — 控件动作落到 review store 对应状态（真实 store）
//
// 钉住的契约：严重度 / 卷 / 规则 chip 各自改 severities / volumes / rules；
// 关键词 250ms 防抖后才 setKeyword（清除筛选会取消在途防抖并同步输入框）；
// 排序切换改 sort；清除筛选恢复默认；「共 N 条」= visible.length；选中章节
// 以可删 chip 展示。宿主节点写法同 ThreadBoard.mount.spec.ts 的先例（独立实现）。
import { createRenderer, nextTick } from 'vue'
import { afterEach, expect, it, onTestFinished, vi } from 'vitest'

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
import ReviewFilters from './ReviewFilters.vue'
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

async function mountFilters(overview: typeof REVIEW_OVERVIEW = REVIEW_OVERVIEW) {

    // 真实 ui store 需要 document（applyTheme 改 classList）；workspace 建 store 时
    // 就会连带建 ui，必须在任何 store 之前静默。不能在模块加载期 stub：vue 的
    // runtime-dom 会在 import 期探测 document.createElement
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const review = useReviewStore()
    review.overview = overview
    const root = new HostNode('root')
    const app = renderer.createApp(ReviewFilters)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    return { root, review }
}

const byFilter = (root: HostNode, filter: string) =>
    descendants(root).find(n => n.props['data-filter'] === filter)!

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-action'] ?? node.props['data-key'] ?? node.props['data-filter'] ?? node.props['data-chapter'] ?? node.tag)}` + ` 上应有 ${name}`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

/** 模拟真实输入事件：值已由用例写在 node.value 上，事件只负责把它带进 target */
function inputOf(node: HostNode): { target: HostNode } {
    return { target: node }
}

afterEach(() => {
    vi.useRealTimers()
})

it('严重度 / 卷分段各自落到 store 的对应筛选', async() => {
    const { root, review } = await mountFilters()

    handler(byFilter(root, 'sev:error'), 'onClick')()
    expect(review.severities).toEqual(['error'])
    await settle()
    expect(byFilter(root, 'sev:error').props['aria-pressed']).toBe(true)

    handler(byFilter(root, 'volume:1'), 'onClick')()
    expect(review.volumes).toEqual([1])
    await settle()
    expect(String(byFilter(root, 'volume:1').props.class).split(/\s+/)).toContain('is-active')

    handler(byFilter(root, 'volume:0'), 'onClick')() // 未分卷也在选项里
    expect(review.volumes).toEqual([1, 0])
})

it('卷多于三个时收进多选下拉：选中集合写回 volumes，与 toggleVolume 等价', async() => {
    const many = JSON.parse(JSON.stringify(REVIEW_OVERVIEW)) as typeof REVIEW_OVERVIEW
    const counts = { error: 0, warning: 0, hint: 0, info: 0, total: 0 }
    many.volumes = [
        { order: 1, name: '第一卷·风起', counts: { ...counts }, chapterCount: 1 },
        { order: 2, name: '第二卷·云涌', counts: { ...counts }, chapterCount: 1 },
        { order: 3, name: '第三卷·潮生', counts: { ...counts }, chapterCount: 1 },
        { order: 4, name: '第四卷·归墟', counts: { ...counts }, chapterCount: 1 },
        { order: 0, name: '未分卷', counts: { ...counts }, chapterCount: 1 },
    ]
    const { root, review } = await mountFilters(many)

    // 分段按钮退场，出现带「卷」标签的 multiple select
    expect(byFilter(root, 'volume:1'), '多于三卷时不再是分段按钮').toBeUndefined()
    const select = byFilter(root, 'volume-select')!
    expect(select).toBeDefined()
    expect('multiple' in select.props).toBe(true) // 多选语义（编译产物里布尔属性记为空串）
    expect(select.props['aria-label']).toContain('多选')

    // 选中两卷：集合写回（顺序跟 overview.volumes，不跟点选顺序）
    handler(select, 'onChange')({ target: { selectedOptions: [{ value: '0' }, { value: '1' }] } })
    expect(review.volumes).toEqual([1, 0])

    // 取消一卷（等价 toggleVolume 的「再点取消」）：只剩卷一
    handler(select, 'onChange')({ target: { selectedOptions: [{ value: '1' }] } })
    expect(review.volumes).toEqual([1])

    // 全不选 = 不限卷
    handler(select, 'onChange')({ target: { selectedOptions: [] } })
    expect(review.volumes).toEqual([])
})

it('规则 chip 收在展开行里：展开后显示名称与计数，点击 toggleRule', async() => {
    const { root, review } = await mountFilters()
    expect(byFilter(root, 'rule:rule_pov'), '收起时规则 chip 不渲染').toBeUndefined()

    handler(byFilter(root, 'rules-toggle'), 'onClick')()
    await settle()
    const chip = byFilter(root, 'rule:rule_pov')
    expect(chip).toBeDefined()
    expect(chip.content).toContain('视角一致')
    expect(chip.content).toContain('1')

    handler(chip, 'onClick')()
    expect(review.rules).toEqual(['rule_pov'])

    handler(byFilter(root, 'rules-toggle'), 'onClick')() // 再点收起
    await settle()
    expect(byFilter(root, 'rule:rule_pov')).toBeUndefined()
    expect(review.rules).toEqual(['rule_pov']) // 收起不清筛选
})

it('关键词 250ms 防抖后才进 store；清除筛选取消在途防抖并同步输入框', async() => {
    vi.useFakeTimers()
    const { root, review } = await mountFilters()
    const kw = byFilter(root, 'keyword')

    kw.value = '铜镜'
    handler(kw, 'onInput')(inputOf(kw))
    await vi.advanceTimersByTimeAsync(100)
    expect(review.keyword).toBe('') // 防抖在途：store 未变

    await vi.advanceTimersByTimeAsync(150)
    expect(review.keyword).toBe('铜镜')

    // 再输入新词，防抖在途时外部清除：计时器被取消，输入框回到 store 值
    kw.value = '伏笔'
    handler(kw, 'onInput')(inputOf(kw))
    review.resetFilters()
    await vi.advanceTimersByTimeAsync(300)
    expect(review.keyword).toBe('')
    expect(String(byFilter(root, 'keyword').props.value)).toBe('')
})

it('无筛选时关键词框占满第二行整行；有筛选后让位给清除按钮与章节 chips', async() => {
    const { root, review } = await mountFilters()
    const kwLabel = () =>
        descendants(root).find(n => String(n.props.class ?? '').split(/\s+/)
            .includes('rvf-kw'))!

    // 无筛选：清除按钮与章节 chips 都不渲染，关键词框延伸到右边缘（is-full）
    expect(byFilter(root, 'clear')).toBeUndefined()
    expect(String(kwLabel().props.class).split(/\s+/)).toContain('is-full')

    // 有筛选：清除按钮出现，关键词框让出右侧（is-full 摘除）
    review.toggleSeverity('error')
    await settle()
    expect(byFilter(root, 'clear')).toBeDefined()
    expect(String(kwLabel().props.class).split(/\s+/)).not.toContain('is-full')

    // 选中章节也占第二行右侧：同样不让关键词框满行
    review.resetFilters()
    review.setChapters(['ch_1'])
    await settle()
    expect(String(kwLabel().props.class).split(/\s+/)).not.toContain('is-full')
})

it('排序切换改 sort；visible 顺序随之变化', async() => {
    const { root, review } = await mountFilters()

    handler(byFilter(root, 'sort:severity'), 'onClick')()
    expect(review.sort).toBe('severity')

    // 严重度排序：error 在前
    expect(review.visible[0]!.key).toBe('k_err_1')

    handler(byFilter(root, 'sort:reading'), 'onClick')()
    expect(review.sort).toBe('reading')
    expect(review.visible.map(i => i.key)[0]).toBe('k_err_1') // 阅读序本就 error 在前
    expect(byFilter(root, 'sort:severity').props['aria-pressed']).toBe(false)
})

it('清除筛选只在 hasFilter 时出现，点击恢复默认；「共 N 条」跟随 visible', async() => {
    const { root, review } = await mountFilters()
    expect(byFilter(root, 'clear'), '默认无筛选时没有清除按钮').toBeUndefined()
    expect(root.content).toContain(`共 ${review.visible.length} 条`)
    expect(review.visible.length).toBe(REVIEW_OVERVIEW.issues.length)

    handler(byFilter(root, 'sev:error'), 'onClick')()
    await settle()
    expect(review.visible.length).toBe(2)
    expect(root.content).toContain('共 2 条')

    const clear = byFilter(root, 'clear')!
    expect(clear).toBeDefined()
    handler(clear, 'onClick')()
    await settle()
    expect(review.severities).toEqual([])
    expect(review.visible.length).toBe(REVIEW_OVERVIEW.issues.length)
    expect(byFilter(root, 'clear')).toBeUndefined()
})

it('选中章节以可删 chip 展示：标题来自 overview.chapters，× 移除单个', async() => {
    const { root, review } = await mountFilters()
    review.setChapters(['ch_1', 'ch_3'])
    await settle()

    expect(root.content).toContain('雾起')
    expect(root.content).toContain('灯下旧约')

    handler(byFilter(root, 'chapter-x:ch_1'), 'onClick')()
    expect(review.chapters).toEqual(['ch_3'])

    handler(byFilter(root, 'chapter-x:ch_3'), 'onClick')()
    expect(review.chapters).toEqual([])
})

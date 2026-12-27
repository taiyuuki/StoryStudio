// @vitest-environment merge-test
// 伏笔追踪看板 — 交互回归（Vue 自定义渲染器挂真实组件，宿主节点自己提供）
//
// Vitest 跑在 Node、没有 DOM：用 merge-test 环境生成客户端 render 函数，把
// ThreadBoard 挂到自带的宿主节点上，直接调用编译产物放在节点上的事件处理器来
// 模拟用户操作。钉住的行为：点定位到的触点发 enter（参数是场景 ID）而失效引用
// 不可点、展开 / 收起、筛选控件改变列表与无匹配空态、Esc 关看板（原生下拉除外）、
// 选参照章与刷新 / 重试的事件参数。
//
// 说明：宿主节点的写法参考 timeline/heatmap/AppearanceHeatmap.mount.spec.ts 的
// 极简 HostNode（那份文件不归本目录所有，这里独立实现一份，不从它 import）。
// 看板没有虚拟列表与滚动量测，宿主节点不需要布局字段。
import { createRenderer, h, nextTick, ref } from 'vue'
import { expect, it, onTestFinished } from 'vitest'
import ThreadBoard from './ThreadBoard.vue'
import {
    SAMPLE_AT_SCENE_12,
    SAMPLE_NO_REFERENCE,
} from './threadBoard.fixture'
import type { ThreadBoardOverviewDto } from '@/api/backend'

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

    /** 与真实 DOM 同名的向上查找（含自身），只支持 [attr="value"] 一种选择器，
     *  供组件的 Esc 处理判断「按键是否来自查找框」 */
    closest(selector: string): HostNode | null {
        const attr = /^\[([\w-]+)="([^"]*)"]$/.exec(selector)
        if (!attr) return null
        const key = attr[1]!
        const value = attr[2]
        const hit = (n: HostNode): boolean => {
            const v = n.props[key]

            return v !== undefined && (value === undefined || String(v) === value)
        }
        if (hit(this)) return this
        let n = this.parent
        while (n) {
            if (hit(n)) return n
            n = n.parent
        }

        return null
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

interface Emitted {
    enter:       string[]
    retry:       number
    refresh:     number
    pickChapter: string[]
    close:       number
}

async function mountBoard(
    overview: ThreadBoardOverviewDto | null,
    extra: { loading?: boolean, error?: string, stale?: boolean, currentSceneId?: string | null } = {},
): Promise<{ root: HostNode; emitted: Emitted; setOverview: (ov: ThreadBoardOverviewDto | null) => Promise<void> }> {
    const emitted: Emitted = { enter: [], retry: 0, refresh: 0, pickChapter: [], close: 0 }
    const state = ref<{ overview: ThreadBoardOverviewDto | null }>({ overview })
    const root = new HostNode('root')
    const app = renderer.createApp({
        setup: () => () => h(ThreadBoard, {
            overview:       state.value.overview,
            loading:        extra.loading ?? false,
            error:          extra.error ?? '',
            stale:          extra.stale ?? false,
            currentSceneId: extra.currentSceneId ?? null,
            onEnter:        (sceneId: string) => emitted.enter.push(sceneId),
            onRetry:        () => { emitted.retry += 1 },
            onRefresh:      () => { emitted.refresh += 1 },
            onPickChapter:  (chapterId: string) => emitted.pickChapter.push(chapterId),
            onClose:        () => { emitted.close += 1 },
        }),
    })
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()

    // 模拟接入层重拉：同一组件实例（不重挂）换一份新引用的 overview
    const setOverview = async(ov: ThreadBoardOverviewDto | null) => {
        state.value = { overview: ov }
        await settle()
    }

    return { root, emitted, setOverview }
}

const allOf = (root: HostNode) => descendants(root)
const sectionOf = (root: HostNode) => allOf(root).find(n => n.tag === 'section' && n.props['data-view'] === 'thread-board')!
const cardsOf = (root: HostNode) => allOf(root).filter(n => 'data-thread-id' in n.props)
const cardOf = (root: HostNode, threadId: string) => allOf(root).find(n => 'data-thread-id' in n.props && n.props['data-thread-id'] === threadId)!
const byAction = (root: HostNode, action: string) => allOf(root).find(n => n.props['data-action'] === action)!

function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag}（${String(node.props['data-action'] ?? node.props['data-thread-id'] ?? '')}）上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

// ── 用例 ──────────────────────────────────────────────────

it('线索卡默认收起；点展开出触点行，再点收起（aria-expanded 跟随）', async() => {
    const { root } = await mountBoard(SAMPLE_AT_SCENE_12)
    expect(cardsOf(root)).toHaveLength(SAMPLE_AT_SCENE_12.threads.length)
    expect(allOf(root).filter(n => 'data-touch-scene' in n.props)).toHaveLength(0)

    const card = cardOf(root, 't_letter')
    const toggle = descendants(card).find(n => n.props['data-action'] === 'toggle')!
    expect(toggle.props['aria-expanded']).toBe(false)

    handler(toggle, 'onClick')()
    await settle()
    expect(toggle.props['aria-expanded']).toBe(true)
    const touches = descendants(card).filter(n => 'data-touch-scene' in n.props)
    expect(touches).toHaveLength(2) // 埋设 + 认知两条触点
    expect(touches.map(n => n.props['data-touch-scene'])).toEqual(['sc_02_1', 'sc_09_2'])

    handler(toggle, 'onClick')()
    await settle()
    expect(toggle.props['aria-expanded']).toBe(false)
    expect(descendants(card).filter(n => 'data-touch-scene' in n.props)).toHaveLength(0)
})

it('点定位到的触点发 enter 且参数是场景 ID；失效引用行不可点、不发 enter', async() => {
    const { root, emitted } = await mountBoard(SAMPLE_AT_SCENE_12)

    // 血书的秘密：埋设 / 揭示 / 回收三个触点都可跳
    const card = cardOf(root, 't_resolved')
    handler(descendants(card).find(n => n.props['data-action'] === 'toggle')!, 'onClick')()
    await settle()
    const buttons = descendants(card).filter(n => n.tag === 'button' && 'data-scene-id' in n.props)
    expect(buttons.map(n => n.props['data-scene-id'])).toEqual(['sc_03_1', 'sc_05_2', 'sc_08_1'])
    handler(buttons[1]!, 'onClick')()
    await settle()
    expect(emitted.enter).toEqual(['sc_05_2'])

    // 指向幽灵场景：触点行是失效引用，行里没有按钮可点
    const dangling = cardOf(root, 't_dangling')
    handler(descendants(dangling).find(n => n.props['data-action'] === 'toggle')!, 'onClick')()
    await settle()
    const deadRows = descendants(dangling).filter(n => n.props['data-located'] === 'false')
    expect(deadRows).toHaveLength(1)
    expect(deadRows[0]!.props['data-touch-scene']).toBe('sc_ghost')
    expect(descendants(deadRows[0]!).some(n => n.tag === 'button')).toBe(false)
    expect(emitted.enter).toEqual(['sc_05_2']) // 没有新增
})

it('筛选控件改变列表：主支线、只看沉寂、查找，无匹配时给出清空筛选', async() => {
    const { root } = await mountBoard(SAMPLE_AT_SCENE_12)

    // 主支线：支线剩 7 条
    handler(byAction(root, 'filter-priority'), 'onChange')({ target: { value: 'minor' } })
    await settle()
    expect(cardsOf(root)).toHaveLength(7)

    // 只看沉寂：支线里没有沉寂的 → 无匹配空态 + 清空筛选
    handler(byAction(root, 'dormant-only'), 'onClick')()
    await settle()
    expect(sectionOf(root).props['data-state']).toBe('no-match')
    expect(cardsOf(root)).toHaveLength(0)
    expect(allOf(root).some(n => n.content.includes('没有符合条件的线索'))).toBe(true)

    handler(byAction(root, 'clear-filter'), 'onClick')()
    await settle()
    expect(cardsOf(root)).toHaveLength(SAMPLE_AT_SCENE_12.threads.length)
    expect(sectionOf(root).props['data-state']).toBe('ready')

    // 查找：按 ID 命中（大小写不敏感）；值像真实输入一样落在 target.value 上
    const search = byAction(root, 'search')
    search.value = 'YUPEI'
    handler(search, 'onInput')({ target: search })
    await settle()
    expect(cardsOf(root).map(n => n.props['data-thread-id'])).toEqual(['t_yupei'])
})

it('Esc 发 close；焦点在原生下拉上时不发', async() => {
    const { root, emitted } = await mountBoard(SAMPLE_AT_SCENE_12)
    const section = sectionOf(root)

    handler(section, 'onKeydown')({ key: 'Escape', target: null })
    expect(emitted.close).toBe(1)

    handler(section, 'onKeydown')({ key: 'Escape', target: { tagName: 'SELECT' } })
    expect(emitted.close).toBe(1) // 原生下拉展开时按键归浏览器，不关看板

    handler(section, 'onKeydown')({ key: 'Enter', target: null })
    expect(emitted.close).toBe(1) // 非 Esc 不触发
})

it('选参照章发 pickChapter（参数是章 ID）；刷新与回到正文各发各的事件', async() => {
    const { root, emitted } = await mountBoard(SAMPLE_NO_REFERENCE)

    handler(byAction(root, 'pick-chapter'), 'onChange')({ target: { value: 'ch_30' } })
    expect(emitted.pickChapter).toEqual(['ch_30'])

    // 占位空值不当作选择
    handler(byAction(root, 'pick-chapter'), 'onChange')({ target: { value: '' } })
    expect(emitted.pickChapter).toEqual(['ch_30'])

    handler(byAction(root, 'refresh'), 'onClick')()
    handler(byAction(root, 'close'), 'onClick')()
    expect(emitted.refresh).toBe(1)
    expect(emitted.close).toBe(1)
})

it('有旧数据时刷新失败：横幅可重试，旧线索卡仍在', async() => {
    const { root, emitted } = await mountBoard(SAMPLE_AT_SCENE_12, { error: '索引重算失败' })
    expect(sectionOf(root).props['data-state']).toBe('refresh-error')
    expect(allOf(root).some(n => n.content.includes('下面还是修改前的内容：索引重算失败'))).toBe(true)
    expect(cardOf(root, 't_yupei')).toBeDefined()

    const retry = byAction(root, 'retry')
    handler(retry, 'onClick')()
    expect(emitted.retry).toBe(1)
    expect(emitted.refresh).toBe(0) // 横幅上的重试是 retry，不是 refresh
})

it('首次加载失败（overview 为 null）：整屏的重试按钮发 retry，不误发 refresh', async() => {
    const { root, emitted } = await mountBoard(null, { error: '后端没应答' })
    expect(sectionOf(root).props['data-state']).toBe('error')
    expect(allOf(root).some(n => n.content.includes('看板加载失败：后端没应答'))).toBe(true)

    // 整屏状态下只有这一个 retry 按钮，没有别的重试入口被误点
    const retries = allOf(root).filter(n => n.props['data-action'] === 'retry')
    expect(retries).toHaveLength(1)
    handler(retries[0]!, 'onClick')()
    expect(emitted.retry).toBe(1)
    expect(emitted.refresh).toBe(0)
})

it('数据刷新后展开态按线索 ID 保留（同 ID 的卡仍展开）', async() => {
    const { root, setOverview } = await mountBoard(SAMPLE_AT_SCENE_12)

    // 展开「旧信的来客」
    const card = cardOf(root, 't_letter')
    const toggle = descendants(card).find(n => n.props['data-action'] === 'toggle')!
    handler(toggle, 'onClick')()
    await settle()
    expect(toggle.props['aria-expanded']).toBe(true)

    // 模拟接入层自动重拉：线索推进后同一实例收到一份新引用的 overview
    const refreshed = JSON.parse(JSON.stringify(SAMPLE_AT_SCENE_12)) as ThreadBoardOverviewDto
    await setOverview(refreshed)

    const cardAfter = cardOf(root, 't_letter')
    expect(cardAfter).toBeDefined()
    expect(descendants(cardAfter).find(n => n.props['data-action'] === 'toggle')!.props['aria-expanded']).toBe(true)
    expect(descendants(cardAfter).filter(n => 'data-touch-scene' in n.props)).toHaveLength(2)

    // 未展开过的卡仍然收起（保留的是展开态，不是全展开）
    expect(descendants(cardOf(root, 't_yupei')).find(n => n.props['data-action'] === 'toggle')!.props['aria-expanded']).toBe(false)
})

it('查找框里按 Esc：有查找词时清空查找、不关看板；词为空才关', async() => {
    const { root, emitted } = await mountBoard(SAMPLE_AT_SCENE_12)
    const section = sectionOf(root)
    const search = byAction(root, 'search')

    // 有查找词：Esc 清空查找（列表恢复），看板不关
    search.value = 'YUPEI'
    handler(search, 'onInput')({ target: search })
    await settle()
    expect(cardsOf(root)).toHaveLength(1)
    handler(section, 'onKeydown')({ key: 'Escape', target: search, preventDefault: () => {} })
    await settle()
    expect(emitted.close).toBe(0)
    expect(cardsOf(root)).toHaveLength(SAMPLE_AT_SCENE_12.threads.length)

    // 查找词已空：Esc 照常关看板
    handler(section, 'onKeydown')({ key: 'Escape', target: search, preventDefault: () => {} })
    expect(emitted.close).toBe(1)
})

it('loading 在途：刷新与重试按钮置灰（disabled）', async() => {

    // 刷新失败重拉在途：横幅 retry 存在且置灰，刷新按钮置灰
    const { root } = await mountBoard(SAMPLE_AT_SCENE_12, { loading: true, error: '重拉失败' })
    expect(byAction(root, 'refresh').props.disabled).toBe(true)
    const retries = allOf(root).filter(n => n.props['data-action'] === 'retry')
    expect(retries.length).toBeGreaterThanOrEqual(1)
    expect(retries.every(n => n.props.disabled === true)).toBe(true)

    // 整屏错误态（不在途）：整屏 retry 可点
    const { root: errRoot } = await mountBoard(null, { error: '首次加载失败' })
    expect(byAction(errRoot, 'retry').props.disabled).toBeFalsy()
})

it('沉寂卡带醒目标记；正在编辑的场景对应的触点行标注「当前场景」', async() => {
    const { root } = await mountBoard(SAMPLE_AT_SCENE_12, { currentSceneId: 'sc_09_2' })

    // 沉寂 / 未沉寂的卡片标记（视觉由样式承担，这里钉数据标记与徽标文案）
    expect(cardOf(root, 't_yupei').props['data-dormant']).toBe('true')
    expect(cardOf(root, 't_letter').props['data-dormant']).toBe('false')
    expect(descendants(cardOf(root, 't_yupei')).some(n => n.content.includes('已沉寂 10 章'))).toBe(true)

    // 展开 t_letter：认知触点正落在当前场景 sc_09_2 → 该行带「当前场景」，埋设行不带
    const letter = cardOf(root, 't_letter')
    handler(descendants(letter).find(n => n.props['data-action'] === 'toggle')!, 'onClick')()
    await settle()
    const rows = descendants(letter).filter(n => 'data-touch-scene' in n.props)
    expect(descendants(rows.find(n => n.props['data-touch-scene'] === 'sc_09_2')!).some(n => n.content.includes('当前场景'))).toBe(true)
    expect(descendants(rows.find(n => n.props['data-touch-scene'] === 'sc_02_1')!).some(n => n.content.includes('当前场景'))).toBe(false)
})

it('同名卡的 ID 带可读色标记（is-duplicate），非同名卡不带', async() => {
    const { root } = await mountBoard(SAMPLE_AT_SCENE_12)
    const idSpanOf = (threadId: string) =>
        descendants(cardOf(root, threadId)).find(n => String(n.props.class ?? '').split(/\s+/)
            .includes('tb-card-id'))!

    // 两张同名「旧信」：ID 是唯一区分手段，必须带可读色标记
    expect(String(idSpanOf('t_dup_a').props.class).split(/\s+/)).toContain('is-duplicate')
    expect(String(idSpanOf('t_dup_b').props.class).split(/\s+/)).toContain('is-duplicate')

    // 非同名卡的 ID 只是辅助信息，保持淡色（不带标记）
    expect(String(idSpanOf('t_yupei').props.class).split(/\s+/)).not.toContain('is-duplicate')
})

// @vitest-environment merge-test
// 修改预览清单 — 卡片渲染 / 分页 / 键盘游标 / Space 勾选 / Enter 定位 / stale
// 徽标（真实 replace + workspace store，定位总线换桩）
//
// 钉住的契约：卡片渲染位置行与改前 / 改后（命中与新文本 mark 高亮），matched ===
// replaced 的卡片「替换后无变化」且勾选禁用；首批 60 条 + 「显示更多」（剩余数
// 正确，长清单不整树渲染）；↑ / ↓ 移动当前条并把未渲染的目标扩页滚到位；Space
// 切换当前条勾选；Enter 收起工作台 → selectScene → requestFragmentReveal（matched
// 作引文，带该条的 start/end 精确区间）；staleFragmentIds 命中的卡片标「预览后有
// 变化」；勾选单条不重建卡片
// 节点（keyed 复用）。
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn() }))

const reveal = vi.hoisted(() => ({ requestFragmentReveal: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
}))
vi.mock('@/composables/useFragmentReveal', () => ({
    requestFragmentReveal: reveal.requestFragmentReveal,
    requestFragmentFocus:  vi.fn(),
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
import ReplaceMatchList from './ReplaceMatchList.vue'
import { REPLACE_PLAN, planWithMatches } from './replace.fixture'
import { HostNode, descendants, handler, renderer, settle } from './host'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import type { SceneSelectResult } from '@/stores/workspace'

async function mountList(plan = REPLACE_PLAN) {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    const ui = useUiStore()
    const workspace = useWorkspaceStore()
    workspace.root = '/book'

    const root = new HostNode('root')
    const app = renderer.createApp(ReplaceMatchList)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    // 挂载后的首拍会话重置（flush pre）已跑完，这里再放计划，避免被 invalidate 清掉
    replace.plan = plan
    replace.selectAll()
    replace.currentId = plan.matches[0]?.id ?? null
    await settle()

    const area = descendants(root).find(n => n.props['data-area'] === 'match-list')!
    const listEl = descendants(area).find(n => n.props['aria-label'] === '修改预览清单')!
    const card = (id: string) => descendants(area).find(n => n.props['data-key'] === id)
    const cardRows = () => descendants(area).filter(n => typeof n.props['data-key'] === 'string')
    const checkOf = (id: string) => card(id) && descendants(card(id)!).find(n => n.props['data-check'] === id)

    return { area, listEl, replace, ui, workspace, card, cardRows, checkOf }
}

function keydownOf(e: Partial<KeyboardEvent> = {}): KeyboardEvent {
    return {
        key:            '',
        ctrlKey:        false,
        metaKey:        false,
        shiftKey:       false,
        altKey:         false,
        preventDefault: () => {},
        ...e,
    } as KeyboardEvent
}

it('卡片渲染：位置行、改前 / 改后与替换后无变化禁用勾选', async() => {
    const { card, checkOf } = await mountList()

    const c = card('fr_1#0')!
    expect(c.content).toContain('第1章 雾起 · 雾夜来客 · 第1处')
    expect(c.content).toContain('改前')
    expect(c.content).toContain('改后')

    // 改前 / 改后的上下文都在行内（mark 分段由组件按 context 渲染）
    expect(c.content).toContain('他推开雾里的门，看见')
    expect(c.content).toContain('还亮着灯。')

    // fr_2#0 替换后无变化：卡片淡标 + 勾选框禁用
    const quiet = card('fr_2#0')!
    expect(quiet.content).toContain('替换后无变化')
    expect(checkOf('fr_2#0')!.props.disabled).toBe(true)
    expect(quiet.content).toContain('第2章 渡口 · 渡口夜话 · 第1处')

    // 正常卡片勾选可用
    expect(checkOf('fr_1#0')!.props.disabled).toBe(false)
})

it('分页 60 + 显示更多：首批只渲染 60，剩余数正确，点两次到 130 后无按钮', async() => {
    const { area, cardRows } = await mountList(planWithMatches(130))

    // 长清单只渲染首批，不整树铺开
    expect(cardRows()).toHaveLength(60)
    const more = descendants(area).find(n => n.props['data-action'] === 'show-more')!
    expect(more.content).toContain('还有 70 条')

    handler(more, 'onClick')()
    await settle()
    expect(cardRows()).toHaveLength(120)

    handler(descendants(area).find(n => n.props['data-action'] === 'show-more')!, 'onClick')()
    await settle()
    expect(cardRows()).toHaveLength(130)
    expect(descendants(area).some(n => n.props['data-action'] === 'show-more')).toBe(false)
})

it('↑ / ↓ 移动当前条并滚到位；走出已渲染区间自动扩页', async() => {
    const { listEl, replace, card, cardRows } = await mountList(planWithMatches(130))

    const spy = vi.fn();
    (card('fr_1#1') as HostNode).scrollIntoView = spy
    handler(listEl, 'onKeydown')(keydownOf({ key: 'ArrowDown' }))
    expect(replace.currentId).toBe('fr_1#1')
    await settle()
    expect(spy, '已渲染行被滚动进视野').toHaveBeenCalledTimes(1)

    handler(listEl, 'onKeydown')(keydownOf({ key: 'ArrowUp' }))
    expect(replace.currentId).toBe('fr_1#0')

    // 游标跳到未渲染的第 80 条：shown 扩到所在页（120），目标行渲染出来
    replace.setCurrent('fr_1#80')
    await settle()
    expect(card('fr_1#80'), '扩页后目标行应已渲染').toBeDefined()
    expect(cardRows().length).toBeGreaterThanOrEqual(120)
})

it('Space 切换当前条勾选；点击卡片移动当前条', async() => {
    const { listEl, replace, card } = await mountList()

    handler(listEl, 'onKeydown')(keydownOf({ key: ' ' }))
    expect(replace.selectedIds.has('fr_1#0')).toBe(false)
    expect(replace.selectedCount).toBe(4)

    handler(listEl, 'onKeydown')(keydownOf({ key: ' ' }))
    expect(replace.selectedIds.has('fr_1#0')).toBe(true)

    // 点击另一张卡片 → 当前条移动（is-current 与 aria-selected 跟随）
    handler(card('fr_3#0')!, 'onClick')()
    expect(replace.currentId).toBe('fr_3#0')
    await settle()
    expect(String(card('fr_3#0')!.props.class).split(/\s+/)).toContain('is-current')
})

it('Enter 定位正文：收起工作台 → selectScene → 按命中区间精确高亮（matched 作引文）', async() => {
    const { listEl, replace, ui, workspace } = await mountList()

    const selectScene = vi.spyOn(workspace, 'selectScene')
        .mockResolvedValue('success' as SceneSelectResult)
    replace.setCurrent('fr_1#1')
    handler(listEl, 'onKeydown')(keydownOf({ key: 'Enter' }))
    await settle()

    expect(selectScene).toHaveBeenCalledWith('sc_1_1')

    // 直接定位同片段第 3 个相同命中：请求携带该条的精确区间（字节偏移）
    const m = replace.plan!.matches.find(x => x.id === 'fr_1#1')!
    expect(reveal.requestFragmentReveal).toHaveBeenCalledWith('fr_1', '旧城', { start: m.start, end: m.end })
    expect(ui.replaceOpen).toBe(false)
})

it('staleFragmentIds 命中的片段卡片标「预览后有变化」', async() => {
    const { card } = await mountList()
    useReplaceStore().staleFragmentIds = ['fr_1']
    await settle()

    expect(card('fr_1#0')!.content).toContain('预览后有变化')
    expect(card('fr_3#0')!.content).not.toContain('预览后有变化')
})

it('勾选单条只更新该卡片：节点对象复用，不整树重建', async() => {
    const { checkOf, card } = await mountList()

    const before = card('fr_1#0')!
    const check = checkOf('fr_1#0')!
    handler(check, 'onChange')({ target: { checked: false } })
    await settle()

    const after = card('fr_1#0')!
    expect(after).toBe(before)
    expect(check.props.checked).toBe(false)
})

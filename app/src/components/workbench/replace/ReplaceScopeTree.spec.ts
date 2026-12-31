// @vitest-environment merge-test
// 范围与命中分布树 — 卷 / 章 / 片段三层的计数、半选态、整组勾选与取消；
// 「无变化」标记；无法处理片段的折叠与展开（真实 replace store）
//
// 钉住的契约：每层一行的 selected/total 计数与勾选框状态（全选 / 半选 / 空）；
// 整组勾选只经 store.selectGroup（视图不自己算命中集合）；changes = 0 的片段
// 显示「无变化」；plan.unreadable 折叠在树底「无法处理（N）」，展开列出片段
// 与原因。
import { expect, it, onTestFinished, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({
    invoke: vi.fn(async(cmd: string) => {
        throw new Error(`unexpected: ${cmd}`)
    }),
}))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: {},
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
import ReplaceScopeTree from './ReplaceScopeTree.vue'
import { REPLACE_PLAN } from './replace.fixture'
import { HostNode, descendants, handler, renderer, settle } from './host'
import { useReplaceStore } from '@/stores/replace'

async function mountTree() {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    replace.plan = REPLACE_PLAN
    replace.selectAll()

    const root = new HostNode('root')
    const app = renderer.createApp(ReplaceScopeTree)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const tree = descendants(root).find(n => n.props['data-area'] === 'scope-tree')!
    const row = (level: string, key: string) =>
        descendants(tree).find(n => n.props['data-level'] === level && n.props['data-key'] === key)
    const checkOf = (node: HostNode) =>
        descendants(node).find(n => typeof n.props['data-check'] === 'string')

    return { tree, replace, row, checkOf }
}

it('三层渲染：卷 / 章 / 片段的标签与 selected/total 计数', async() => {
    const { checkOf, row } = await mountTree()

    const vol1 = row('volume', '1')!
    expect(vol1.content).toContain('第一卷·风起')
    expect(vol1.content).toContain('4/4')
    expect(checkOf(vol1)!.props.checked).toBe(true)

    const vol0 = row('volume', '0')!
    expect(vol0.content).toContain('未分卷')
    expect(vol0.content).toContain('1/1')

    const ch2 = row('chapter', 'ch_2')!
    expect(ch2.content).toContain('第2章 渡口')
    expect(ch2.content).toContain('1/1')

    const frag3 = row('fragment', 'fr_3')!
    expect(frag3.content).toContain('第2场')
    expect(frag3.content).toContain('1/1')
})

it('半选态：取消一条命中后所在层级转半选，计数即时跟上', async() => {
    const { replace, checkOf, row } = await mountTree()

    replace.toggleMatch('fr_2#0', false)
    await settle()

    // 卷 1 是 3/4 → 半选；ch_2 全组被取消 → 空态（不是半选）；fr_2 同步空态
    const vol1 = checkOf(row('volume', '1')!)!
    expect(vol1.props.indeterminate).toBe(true)
    expect(vol1.props.checked).toBe(false)
    expect(row('volume', '1')!.content).toContain('3/4')

    expect(checkOf(row('chapter', 'ch_2')!)!.props.checked).toBe(false)
    expect(checkOf(row('chapter', 'ch_2')!)!.props.indeterminate).toBe(false)
    expect(checkOf(row('fragment', 'fr_2')!)!.props.checked).toBe(false)
})

it('整组勾选与取消走 selectGroup：半选 → 全选 → 再点全取消，计数与勾选态还原', async() => {
    const { replace, checkOf, row } = await mountTree()

    // 取消整章 ch_2（1 条）：卷 1 变 3/4 半选
    handler(checkOf(row('chapter', 'ch_2')!)!, 'onChange')({})
    expect(replace.selectedCount).toBe(4)
    expect(replace.selectedIds.has('fr_2#0')).toBe(false)
    await settle()
    expect(checkOf(row('chapter', 'ch_2')!)!.props.checked).toBe(false)

    // 半选的卷整组勾回（含被单独取消的 ch_2）：回到全选
    handler(checkOf(row('volume', '1')!)!, 'onChange')({})
    expect(replace.selectedCount).toBe(5)
    expect(replace.selectedIds.has('fr_2#0')).toBe(true)
    await settle()
    expect(checkOf(row('volume', '1')!)!.props.checked).toBe(true)

    // 全选状态再点一次：整组取消，只剩未分卷的 1 条
    handler(checkOf(row('volume', '1')!)!, 'onChange')({})
    expect(replace.selectedCount).toBe(1)
    await settle()
    expect(checkOf(row('volume', '1')!)!.props.checked).toBe(false)
})

it('changes = 0 的片段显示「无变化」淡标，计数与勾选照常', async() => {
    const { row } = await mountTree()

    expect(row('fragment', 'fr_2')!.content).toContain('无变化')
    expect(row('fragment', 'fr_1')!.content).not.toContain('无变化')
})

it('无法处理片段：折叠在树底「无法处理（1）」，展开列出片段与原因', async() => {
    const { tree } = await mountTree()

    const toggle = descendants(tree).find(n => n.props['data-action'] === 'unreadable-toggle')!
    expect(toggle.content).toContain('无法处理（1）')
    expect(descendants(tree).some(n => n.props['data-unreadable'] === 'fr_bad')).toBe(false)

    handler(toggle, 'onClick')()
    await settle()
    const item = descendants(tree).find(n => n.props['data-unreadable'] === 'fr_bad')!
    expect(item.content).toContain('文件解析失败：损坏的场景头')

    handler(toggle, 'onClick')()
    await settle()
    expect(descendants(tree).some(n => n.props['data-unreadable'] === 'fr_bad')).toBe(false)
})

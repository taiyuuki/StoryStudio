// @vitest-environment merge-test
// 条件区 — 查找 / 替换输入写回、Aa / .* 开关、范围选择与 Enter 立即预览
// （真实 replace + workspace store）
//
// 钉住的契约：输入写回 store.query / store.replacement；开关写回 caseSensitive /
// regex 且条件变化触发防抖重预览（400ms 后 replace_preview 落到后端）；范围选项
// 按当前场景解析出 当前场景 / 当前章节 / 所在卷（volumeOrder 解析不到不显示），
// 切换写回 scope；Enter 跳过防抖立即预览。
import { expect, it, onTestFinished, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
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
import ReplaceConditions from './ReplaceConditions.vue'
import { REPLACE_PLAN } from './replace.fixture'
import { HostNode, descendants, handler, renderer, settle } from './host'
import { useReplaceStore } from '@/stores/replace'
import { useWorkspaceStore } from '@/stores/workspace'
import type { SceneDetailDto, WorkspaceDto } from '@/api/backend'

function sceneDetail(id: string, chapterId: string): SceneDetailDto {
    return {
        id,
        chapterId,
        chapterTitle:        '雾起',
        title:               '雾夜来客',
        pov:                 null,
        mood:                null,
        function:            null,
        summary:             null,
        storyTime:           null,
        unreadableFragments: [],
        fragments:           [],
    }
}

async function mountConditions(opts: { withChapter?: boolean } = {}) {
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const replace = useReplaceStore()
    const workspace = useWorkspaceStore()
    workspace.root = '/book'

    // 真实 store 只按 ChapterDto 取章节；volumeOrder 是设计阶段信息（ChapterDto
    // 上没有这个字段，解析不到就不显示），夹具里带一卷来覆盖「所在卷」分支
    workspace.ws = {
        root:     '/book',
        name:     '书',
        bookId:   'b_root',
        chapters: [{
            id:          'ch_1',
            title:       '雾起',
            volumeOrder: 1,
            scenes:      [{ id: 'sc_1_1', chapterId: 'ch_1', title: '雾夜来客', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }],
        }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     1,
    } as unknown as WorkspaceDto
    workspace.scene = sceneDetail('sc_1_1', opts.withChapter === false ? 'ch_missing' : 'ch_1')

    const root = new HostNode('root')
    const app = renderer.createApp(ReplaceConditions)
    app.use(pinia)
    app.mount(root)
    onTestFinished(() => {
        app.unmount()
        disposePinia(pinia)
    })
    await settle()

    const cond = descendants(root).find(n => n.props['data-area'] === 'conditions')!
    const byAction = (action: string) => descendants(cond).find(n => n.props['data-action'] === action)

    return { cond, replace, workspace, byAction }
}

it('输入查找 / 替换写回 store，400ms 防抖后自动预览（带全部条件与范围）', async() => {
    bridge.invoke.mockImplementation(() => Promise.resolve(REPLACE_PLAN))
    const { cond, replace } = await mountConditions()

    vi.useFakeTimers()
    onTestFinished(() => { vi.useRealTimers() })

    handler(descendants(cond).find(n => n.props['data-action'] === 'query')!, 'onInput')({ target: { value: '旧城' } })
    handler(descendants(cond).find(n => n.props['data-action'] === 'replacement')!, 'onInput')({ target: { value: '新城' } })
    expect(replace.query).toBe('旧城')
    expect(replace.replacement).toBe('新城')
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_preview')).toBe(false)

    await vi.advanceTimersByTimeAsync(400)
    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_preview')).toBe(true)
    const args = bridge.invoke.mock.calls.find(c => c[0] === 'replace_preview')![1] as { options: Record<string, unknown>; scope: Record<string, unknown> }
    expect(args.options).toEqual({ query: '旧城', replacement: '新城', caseSensitive: false, regex: false })
    expect(args.scope).toEqual({ kind: 'all' })
})

it('Aa / .* 开关写回 caseSensitive / regex 并重新预览', async() => {
    bridge.invoke.mockImplementation(() => Promise.resolve(REPLACE_PLAN))
    const { replace, byAction } = await mountConditions()

    vi.useFakeTimers()
    onTestFinished(() => { vi.useRealTimers() })
    replace.setConditions({ query: '旧城' })
    await vi.advanceTimersByTimeAsync(400)
    expect(bridge.invoke.mock.calls.filter(c => c[0] === 'replace_preview')).toHaveLength(1)

    handler(byAction('toggle-case')!, 'onClick')()
    expect(replace.caseSensitive).toBe(true)
    handler(byAction('toggle-regex')!, 'onClick')()
    expect(replace.regex).toBe(true)

    // 防抖窗口内的两次开关合并成一次重预览（conditionsChanged 每次清掉旧计时器）
    await vi.advanceTimersByTimeAsync(400)
    expect(bridge.invoke.mock.calls.filter(c => c[0] === 'replace_preview')).toHaveLength(2)
    const last = bridge.invoke.mock.calls.at(-1)![1] as { options: Record<string, unknown> }
    expect(last.options.caseSensitive).toBe(true)
    expect(last.options.regex).toBe(true)
})

it('范围选项按当前场景解析出 当前场景 / 当前章节 / 所在卷，切换写回 scope', async() => {
    bridge.invoke.mockImplementation(() => Promise.resolve(REPLACE_PLAN))
    const { replace, byAction } = await mountConditions()
    const select = byAction('scope')!
    const options = descendants(select).filter(n => n.tag === 'option')

    expect(options.map(o => o.content)).toEqual(['全书', '当前场景', '当前章节', '所在卷（第1卷）'])

    handler(select, 'onChange')({ target: { value: 'scene' } })
    expect(replace.scope).toEqual({ kind: 'scene', id: 'sc_1_1' })
    handler(select, 'onChange')({ target: { value: 'chapter' } })
    expect(replace.scope).toEqual({ kind: 'chapter', id: 'ch_1' })
    handler(select, 'onChange')({ target: { value: 'volume' } })
    expect(replace.scope).toEqual({ kind: 'volume', order: 1 })

    // 条件变化即失效旧计划（安全规则：旧计划不可能被执行）
    expect(replace.plan).toBeNull()
})

it('章节解析不到（当前场景不在 ws.chapters 里）：当前章节与所在卷不显示', async() => {
    bridge.invoke.mockImplementation(() => Promise.resolve(REPLACE_PLAN))
    const { byAction } = await mountConditions({ withChapter: false })

    expect(descendants(byAction('scope')!).filter(n => n.tag === 'option')
        .map(o => o.content))
        .toEqual(['全书', '当前场景'])
})

it('Enter 立即预览（不等防抖）', async() => {
    bridge.invoke.mockImplementation(() => Promise.resolve(REPLACE_PLAN))
    const { byAction } = await mountConditions()
    void byAction

    vi.useFakeTimers()
    onTestFinished(() => { vi.useRealTimers() })
    handler(byAction('query')!, 'onInput')({ target: { value: '旧城' } })
    handler(byAction('query')!, 'onKeydown')({ key: 'Enter' })

    expect(bridge.invoke.mock.calls.some(c => c[0] === 'replace_preview')).toBe(true)

    // 回车已发过预览：防抖计时器被清掉，不重复发
    await vi.advanceTimersByTimeAsync(400)
    expect(bridge.invoke.mock.calls.filter(c => c[0] === 'replace_preview')).toHaveLength(1)
})

// 一致性诊断定位 — 跳转/缺失/取消安全逻辑单测
//
// 诊断条目无引文：定位走 sceneOfFragment → 确认切换成功 → 整块聚焦，
// 不伪造行号也不依赖空引文匹配。这里只测编排逻辑，引文匹配见
// useFragmentReveal.spec.ts。
import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
    sceneOfFragment:  vi.fn(),
    selectScene:      vi.fn(),
    cancelNavigation: vi.fn(),
    error:            vi.fn(),
    warning:          vi.fn(),
}))

vi.mock('element-plus', () => ({ ElMessage: { error: mocks.error, warning: mocks.warning } }))
vi.mock('@/api/backend', () => ({ api: { sceneOfFragment: mocks.sceneOfFragment } }))

// 可变共享状态：各用例直接改 root/scene/ws 模拟运行中的切换与删除
const wsState = {
    root:  '/tmp/novel',
    scene: { id: 'sc_01' } as { id: string } | null,
    ws:    {
        entities: [
            { id: 'e_yin', kind: 'character', displayName: '银霜' },
            { id: 'e_moon', kind: 'location', displayName: '月台' },
        ],
    },
    selectScene:      mocks.selectScene,
    cancelNavigation: mocks.cancelNavigation,
}

const uiState = { activePanel: null as string | null }

vi.mock('@/stores/workspace', () => ({ useWorkspaceStore: () => wsState }))
vi.mock('@/stores/ui', () => ({ useUiStore: () => uiState }))

import { useDiagReveal, useEntityProfile } from '@/composables/useDiagReveal'
import { useFragmentReveal } from '@/composables/useFragmentReveal'

const reveal = useFragmentReveal()
const entityProfile = useEntityProfile()

beforeEach(() => {
    vi.clearAllMocks()
    wsState.root = '/tmp/novel'
    wsState.scene = { id: 'sc_01' }
    uiState.activePanel = null
    reveal.pending.value = null
    entityProfile.pending.value = null
})

describe('jumpToFragment（无引文定位）', () => {
    it('跨场景：先切场景，确认切换成功后发出整块聚焦请求', async() => {
        mocks.sceneOfFragment.mockResolvedValue('sc_02')
        mocks.selectScene.mockImplementation(async() => { wsState.scene = { id: 'sc_02' } })

        await useDiagReveal().jumpToFragment('f_0004')

        expect(mocks.selectScene).toHaveBeenCalledWith('sc_02')
        expect(reveal.pending.value).toMatchObject({
            fragmentId: 'f_0004',
            quote:      null,
        })
    })

    it('当前场景：不重复切换，直接聚焦', async() => {
        mocks.sceneOfFragment.mockResolvedValue('sc_01')

        await useDiagReveal().jumpToFragment('f_0001')

        expect(mocks.selectScene).not.toHaveBeenCalled()
        expect(mocks.cancelNavigation).toHaveBeenCalledTimes(1) // 作废更早的在途切换
        expect(reveal.pending.value).toMatchObject({ fragmentId: 'f_0001', quote: null })
    })

    it('片段已删除（目标消失）：提示定位失败，不切场景也不聚焦', async() => {
        mocks.sceneOfFragment.mockRejectedValue(new Error('Fragment \'f_0004\' 不属于任何场景'))

        await useDiagReveal().jumpToFragment('f_0004')

        expect(mocks.error).toHaveBeenCalledWith('定位失败：Fragment \'f_0004\' 不属于任何场景')
        expect(mocks.selectScene).not.toHaveBeenCalled()
        expect(reveal.pending.value).toBeNull()
    })

    it('场景切换失败（跳转被取消）：不聚焦，避免高亮落到旧场景', async() => {
        mocks.sceneOfFragment.mockResolvedValue('sc_02')
        mocks.selectScene.mockImplementation(async() => {

            // 失败：scene 保持原值（store 内部已提示，这里只验证不误跳）
        })

        await useDiagReveal().jumpToFragment('f_0004')

        expect(reveal.pending.value).toBeNull()
    })

    it('定位期间切书：放弃旧请求', async() => {
        let resolveScene!: (id: string) => void
        mocks.sceneOfFragment.mockImplementation(() => new Promise<string>(resolve => { resolveScene = resolve }))

        const jump = useDiagReveal().jumpToFragment('f_0004')
        wsState.root = '/tmp/another-book' // sceneOfFragment 返回前切书
        resolveScene('sc_02')
        await jump

        expect(mocks.selectScene).not.toHaveBeenCalled()
        expect(reveal.pending.value).toBeNull()
    })

    it('快速连点多条：只有最后一次点击的目标被定位', async() => {
        const deferred: Array<(id: string) => void> = []
        mocks.sceneOfFragment.mockImplementation(() => new Promise<string>(resolve => { deferred.push(resolve) }))
        mocks.selectScene.mockImplementation(async(id: string) => { wsState.scene = { id } })

        const first = useDiagReveal().jumpToFragment('f_0001')
        const second = useDiagReveal().jumpToFragment('f_0002')
        deferred[0]('sc_01') // 旧请求后到：已作废
        deferred[1]('sc_01')
        await Promise.all([first, second])

        expect(reveal.pending.value).toMatchObject({ fragmentId: 'f_0002', quote: null })
    })
})

describe('openEntity（实体档案）', () => {
    it('存在的实体：打开设定面板并发出档案请求', async() => {
        await useDiagReveal().openEntity('e_moon')

        expect(uiState.activePanel).toBe('entities')
        expect(useEntityProfile().pending.value).toMatchObject({ entityId: 'e_moon' })
    })

    it('实体已删除：提示并不打开面板', async() => {
        await useDiagReveal().openEntity('e_gone')

        expect(mocks.warning).toHaveBeenCalled()
        expect(uiState.activePanel).toBeNull()
        expect(useEntityProfile().pending.value).toBeNull()
    })
})

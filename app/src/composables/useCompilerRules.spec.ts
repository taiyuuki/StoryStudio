// 诊断规则管理 — 面板状态编排单测
//
// 覆盖：加载/切换的真实生效状态、切换后立即重编译、读写失败可见、
// 项目隔离（旧项目响应不污染新项目）。
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

const mocks = vi.hoisted(() => ({
    compilerRules:  vi.fn(),
    setCompilerRule: vi.fn(),
    runCompile:     vi.fn(),
    rootValue:      '',
}))

vi.mock('element-plus', () => ({ ElMessage: {} }))
vi.mock('@/api/backend', () => ({
    api: {
        compilerRules:   mocks.compilerRules,
        setCompilerRule: mocks.setCompilerRule,
    },
}))
vi.mock('@/stores/workspace', () => ({
    useWorkspaceStore: () => ({
        get root() { return mocks.rootValue },
        set root(v: string) { mocks.rootValue = v },
        runCompile: mocks.runCompile,
    }),
}))

import { useCompilerRules } from '@/composables/useCompilerRules'
import type { CompilerRuleDto } from '@/api/backend'

const RULES: CompilerRuleDto[] = [
    { id: 'orphan_reference', name: '引用完整性', defaultSeverity: 'error', severity: 'error', overridden: false },
    { id: 'thread_checks', name: '线索检查', defaultSeverity: 'error', severity: null, overridden: true },
]

beforeEach(() => {
    setActivePinia(createPinia())
    mocks.compilerRules.mockReset()
    mocks.setCompilerRule.mockReset()
    mocks.runCompile.mockReset()
    mocks.rootValue = '/tmp/novel'
})

describe('useCompilerRules', () => {
    it('load 填充真实生效状态（含已禁用规则）', async() => {
        mocks.compilerRules.mockResolvedValue(RULES)
        const c = useCompilerRules()
        await c.load()
        expect(mocks.compilerRules).toHaveBeenCalledWith('/tmp/novel')
        expect(c.rules.value).toEqual(RULES)
        expect(c.configError.value).toBe('')
    })

    it('setEnabled 调后端并立即重编译', async() => {
        mocks.setCompilerRule.mockResolvedValue(RULES)
        const c = useCompilerRules()
        await c.setEnabled('thread_checks', true)
        expect(mocks.setCompilerRule).toHaveBeenCalledWith('/tmp/novel', 'thread_checks', true)
        expect(mocks.runCompile).toHaveBeenCalledTimes(1)
        expect(c.rules.value).toEqual(RULES)
    })

    it('读写失败可见：错误入 configError，列表不假更新', async() => {
        mocks.compilerRules.mockRejectedValue(new Error('config/compiler.toml 已损坏，为避免覆盖不会修改它：x'))
        const c = useCompilerRules()
        await c.load()
        expect(c.rules.value).toEqual([])
        expect(c.configError.value).toContain('已损坏')

        mocks.setCompilerRule.mockRejectedValue(new Error('写入 config/compiler.toml 失败：权限不足'))
        await c.setEnabled('thread_checks', false)
        expect(c.configError.value).toContain('失败')
        expect(mocks.runCompile).not.toHaveBeenCalled()
    })

    it('项目隔离：load 在途切项目，旧响应不落地', async() => {
        let resolveOld!: (v: CompilerRuleDto[]) => void
        mocks.compilerRules.mockReturnValue(new Promise(r => { resolveOld = r }))
        const c = useCompilerRules()
        const pending = c.load()
        mocks.rootValue = '/tmp/novel2'      // 响应回来前切了项目
        resolveOld(RULES)
        await pending
        expect(c.rules.value).toEqual([])
        expect(mocks.compilerRules).not.toHaveBeenCalledWith('/tmp/novel2')
    })

    it('项目隔离：setEnabled 在途切项目，旧响应不落地且不触发重编译', async() => {
        let resolveOld!: (v: CompilerRuleDto[]) => void
        mocks.setCompilerRule.mockReturnValue(new Promise(r => { resolveOld = r }))
        const c = useCompilerRules()
        const pending = c.setEnabled('thread_checks', true)
        mocks.rootValue = '/tmp/novel2'
        resolveOld(RULES)
        await pending
        expect(c.rules.value).toEqual([])
        expect(mocks.runCompile).not.toHaveBeenCalled()
    })
})

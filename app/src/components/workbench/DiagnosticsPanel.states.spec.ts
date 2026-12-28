// 诊断面板 — 例外表状态徽标（#8/F15、F17）：与后端列表状态同口径。
//
// 升级为 Error 的例外保留记录但显示「暂停生效」；手写缺目标/原因的条目显示
// 「无效」；两者都不再显示「生效中」，且恢复入口保留。SSR 渲染单测。
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createPinia, setActivePinia } from 'pinia'
import { expect, it, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn() },
    ElMessageBox: { prompt: vi.fn(), confirm: vi.fn() },
}))

// 规则管理子面板里的说明气泡（HelpTip）按需引入 ElPopover 样式，Node 里解析不了
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
vi.mock('@/stores/ui', () => ({ useUiStore: () => ({ lastScene: {}, activePanel: null, rememberProject: vi.fn(), rememberScene: vi.fn() }) }))

import DiagnosticsPanel from './DiagnosticsPanel.vue'
import { useWorkspaceStore } from '@/stores/workspace'
import type { IgnoredDiagnosticDto } from '@/api/backend'

function entry(over: Partial<IgnoredDiagnosticDto> = {}): IgnoredDiagnosticDto {
    return {
        id:        'aa11',
        source:    'compiler:orphan_reference',
        code:      'orphan_pov_target',
        entity:    null,
        fragment:  null,
        structure: 'sc_01_01',
        assertion: null,
        evidence:  'Scene sc_01_01 的 pov 引用了不存在的角色 c_x',
        severity:  'warning',
        reason:    '回忆场景',
        ignoredAt: 1700000000000,
        active:    true,
        state:     'active',
        ...over,
    }
}

async function html(entries: IgnoredDiagnosticDto[], ignoredCount = 0) {
    setActivePinia(createPinia())
    const store = useWorkspaceStore()
    store.compileResult = {
        ok:          true,
        error:       null,
        diagnostics: [],
        ignoredCount,
        stats:       { fragmentCount: 2, entityCount: 1, edgeCount: 0, assertionCount: 0, evidenceCount: 0 },
    }
    store.ignoredDiagnostics = entries

    return renderToString(createSSRApp(DiagnosticsPanel))
}

it('升级为 Error 的例外显示暂停生效而不是生效中，记录与恢复入口保留', async() => {
    const out = await html([
        entry({ state: 'escalated', active: false, severity: 'warning' }),
        entry({ id: 'cc33' }),
    ])
    expect(out).toContain('已升为 Error，暂停生效')
    expect(out.match(/生效中/g)).toHaveLength(1) // 「暂停生效」不含「生效中」；另一条正常生效
    // 按行取容器再断言（SSR 把动态 class 排在前：is-gone ig-item / ig-item）：
    // 两行原因相同，普通行满足不了暂停行自己的记录与恢复入口
    const rows = out.split('ig-item"').slice(1)
    expect(rows).toHaveLength(2)
    const paused = rows.find(row => row.includes('已升为 Error，暂停生效'))!
    expect(paused).toContain('原因：回忆场景')
    expect(paused).toContain('恢复')
})

it('手写缺目标或原因的例外显示无效，不计入生效', async() => {
    const out = await html([entry({ state: 'invalid', active: false, structure: null, reason: '' })])
    expect(out).toContain('无效：缺具体目标或原因')
    expect(out).not.toContain('生效中')
    expect(out).toContain('恢复')
})

it('state 缺失时按 active 回退', async() => {
    const legacy = entry({ state: undefined })
    const out = await html([legacy])
    expect(out).toContain('生效中')
    expect(await html([{ ...legacy, active: false }])).toContain('问题已消失')
})


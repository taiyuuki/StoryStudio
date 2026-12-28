// 诊断面板 — 单条忽略/例外表渲染单测（SSR，沿用 FragmentConflictPanel 模式）
//
// 交互流（原因弹窗、提交、恢复）在 store 层单测覆盖；这里验证渲染边界：
// 仅可唯一识别的非 Error 单项出现忽略按钮、Error 与无目标项不出现、
// 例外表展示原因与恢复入口、问题消失标记、被吞计数提示。
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'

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
import type { DiagDto, IgnoredDiagnosticDto } from '@/api/backend'

function diag(over: Partial<DiagDto> = {}): DiagDto {
    return {
        severity:      'warning',
        code:          'thread_stalled',
        message:       '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
        rule:          'thread_checks',
        entity:        null,
        fragment:      'f_0001',
        source:        'compiler:thread_checks',
        structure:     null,
        assertion:     null,
        ignorable:     true,
        ignoreBlocker: null,
        scenes:        [],
        timeRelated:   false,
        ...over,
    }
}

function entry(over: Partial<IgnoredDiagnosticDto> = {}): IgnoredDiagnosticDto {
    return {
        id:        'aa11',
        source:    'compiler:thread_checks',
        code:      'thread_stalled',
        entity:    null,
        fragment:  'f_0001',
        structure: null,
        assertion: null,
        evidence:  '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
        severity:  'warning',
        reason:    '长线伏笔，末卷统一回收',
        ignoredAt: 1700000000000,
        active:    true,
        state:     'active',
        ...over,
    }
}

/** 直接置入 store 状态后 SSR 渲染（不经过后端） */
async function html(opts: {
    diagnostics?:  DiagDto[]
    ignoredCount?: number
    entries?:      IgnoredDiagnosticDto[]
    listError?:    string
}) {
    setActivePinia(createPinia())
    const store = useWorkspaceStore()
    store.compileResult = {
        ok:           true,
        error:        null,
        diagnostics:  opts.diagnostics ?? [],
        ignoredCount: opts.ignoredCount ?? 0,
        stats:        { fragmentCount: 2, entityCount: 1, edgeCount: 0, assertionCount: 0, evidenceCount: 0 },
    }
    store.ignoredDiagnostics = opts.entries ?? []
    store.ignoredListError = opts.listError ?? ''

    return renderToString(createSSRApp(DiagnosticsPanel))
}

beforeEach(() => {
    bridge.listen.mockReset()
    bridge.invoke.mockReset()
})

it('可忽略的非错误单项有独立忽略按钮；Error 与无目标项不出现按钮', async() => {
    const out = await html({
        diagnostics: [
            diag(),
            diag({ fragment: null, structure: 'sc_2', message: '场景结构类问题' }),
            diag({ severity: 'error', ignorable: false, ignoreBlocker: 'Error 级诊断不可忽略', fragment: null, entity: 'c_01', message: '引用的设定不存在' }),
            diag({ fragment: null, entity: null, structure: null, ignorable: false, ignoreBlocker: '该诊断没有具体目标，无法唯一辨别，不能忽略', message: '全书性提示' }),
        ],
    })

    // 两个忽略按钮：fragment 目标与仅 structure 目标的（后者无定位按钮也要能忽略）
    expect(out.match(/仅忽略这一条/g)).toHaveLength(2)

    // Error 条目照常整条渲染（不隐藏），但没有忽略入口
    expect(out).toContain('引用的设定不存在')
    expect(out).toContain('全书性提示')
})

it('例外表展示证据、原因、生效状态与恢复入口，问题消失的条目标记', async() => {
    const out = await html({
        diagnostics:  [],
        ignoredCount: 2,
        entries:      [
            entry(),
            entry({ id: 'bb22', evidence: '另一条已修复的问题', active: false, state: 'missing', reason: '旧版本残留' }),
        ],
    })

    expect(out).toContain('已忽略的问题')
    expect(out).toContain('另有 2 条非错误问题已按你的要求忽略')
    expect(out).toContain('线索「旧宅的钥匙」已埋下 3 卷仍未回收')
    expect(out).toContain('原因：长线伏笔，末卷统一回收')
    expect(out).toContain('生效中')
    expect(out).toContain('问题已消失')
    expect(out).toContain('恢复')
})

it('例外表读取失败可见并可重查，不显示假列表', async() => {
    const out = await html({ diagnostics: [], listError: 'config/compiler.toml 已损坏，为避免覆盖不会修改它：x' })
    expect(out).toContain('已损坏')
    expect(out).toContain('重查')
    expect(out).not.toContain('已忽略的问题')
})

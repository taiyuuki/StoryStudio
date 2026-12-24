// 诊断会话与请求有效性 — #8/F10、#8/F11、#8/F16 回归
//
// 复用 workspace.fixture（真实 store + 可控 Tauri 边界），只断言首查
// 基线之后的新请求：旧忽略弹窗不得写向新项目；同书逆序返回、同路径
// 重开、恢复后旧列表返回只采纳有效最新结果，不抹新 Error；空表起步
// 也能重查出外部新增的首条例外与损坏配置。
import { expect, it, vi } from 'vitest'
import { compile, ignoreDiag, listIgnores, open, restoreDiag } from './workspace.fixture'
import type { DiagDto, IgnoredDiagnosticDto } from '@/api/backend'

function diag(over: Partial<DiagDto> = {}): DiagDto {
    return {
        severity:      'warning',
        code:          'thread_stalled',
        message:       '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
        rule:          'thread_checks',
        entity:        null,
        fragment:      null,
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

function ignored(over: Partial<IgnoredDiagnosticDto> = {}): IgnoredDiagnosticDto {
    return {
        id:           'aa11',
        source:       'compiler:thread_checks',
        code:         'thread_stalled',
        entity:       null,
        fragment:     null,
        structure:    null,
        assertion:    null,
        evidence:     '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
        severity:     'warning',
        reason:       '长线伏笔，末卷统一回收',
        ignoredAt:    1700000000000,
        active:       true,
        ...over,
    }
}

it('忽略弹窗绑定发起时的项目：切书后确认不写向新书（F10）', async() => {
    const store = await open('/book')
    const boundRoot = store.root                    // 弹窗在 A 书打开时绑定项目
    await store.openRoot('/other')                  // 原因填写期间切到 B 书（含同键同级别诊断）
    ignoreDiag.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })

    // 弹窗此时才确认（面板流：askIgnore 捕获发起时 root，确认时提交）
    expect(await store.ignoreDiagnostic(diag(), '长线伏笔', boundRoot)).toBe(false)
    expect(ignoreDiag).not.toHaveBeenCalled()       // 写命令根本不发给 B 书
    expect(store.ignoredDiagnostics).toEqual([])    // B 书例外表不被 A 书弹窗写入
    expect(store.ignoredListError).toBe('')
})

it('同书逆序返回的旧编译回执不落地：新出现的 Error 不被抹掉（F11）', async() => {
    const store = await open()
    let stale!: (v: unknown) => void
    compile.mockImplementationOnce(() => new Promise(r => { stale = r }))
    void store.runCompile()                          // 首个编译挂起
    compile.mockResolvedValueOnce({                  // 第二个先返回：1 条 Error
        ok: true, error: null, diagnostics: [diag({ severity: 'error', ignorable: false, ignoreBlocker: 'Error 级诊断不可忽略' })],
        ignoredCount: 0, stats: {},
    })
    await store.runCompile()
    expect(store.errorCount).toBe(1)

    stale({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.errorCount).toBe(1)                 // 旧空结果不能把 Error 抹成通过
})

it('同路径重开：上一会话在途的编译/例外表回执不落地（F11）', async() => {
    const store = await open('/book')
    let staleCompile!: (v: unknown) => void
    let staleList!: (v: unknown) => void
    compile.mockImplementationOnce(() => new Promise(r => { staleCompile = r }))
    listIgnores.mockImplementationOnce(() => new Promise(r => { staleList = r }))
    void store.runCompile()
    void store.refreshIgnored()

    await store.closeProject()
    compile.mockResolvedValueOnce({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    listIgnores.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })   // 新会话盘面
    await store.openRoot('/book')                    // 重开同一路径：root 字符串相同
    await vi.advanceTimersByTimeAsync(0)             // 新会话首查落地
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['aa11'])

    staleCompile({ ok: true, error: null, diagnostics: [diag({ severity: 'error', ignorable: false })], ignoredCount: 0, stats: {} })
    staleList({ entries: [], suppressedCount: 0 })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.errorCount).toBe(0)                 // 旧会话的 Error 回执不落地
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['aa11'])   // 旧会话的空表不抹新例外
})

it('恢复后旧列表回执不覆盖较新的恢复结果（F11）', async() => {
    const store = await open()
    listIgnores.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })
    await store.refreshIgnored()
    expect(store.ignoredDiagnostics).toHaveLength(1)

    let stale!: (v: { entries: IgnoredDiagnosticDto[]; suppressedCount: number }) => void
    listIgnores.mockImplementationOnce(() => new Promise(r => { stale = r }))
    void store.refreshIgnored()                      // 恢复前的重读挂起（读到旧盘面前）
    restoreDiag.mockResolvedValueOnce({ entries: [], suppressedCount: 0 })
    compile.mockResolvedValueOnce({ ok: true, error: null, diagnostics: [diag()], ignoredCount: 0, stats: {} })
    listIgnores.mockResolvedValue({ entries: [], suppressedCount: 0 })   // 恢复后的盘面
    expect(await store.restoreIgnoredDiagnostic('aa11')).toBe(true)
    expect(store.ignoredDiagnostics).toEqual([])     // 恢复结果已落地

    stale({ entries: [ignored()], suppressedCount: 1 })   // 旧列表迟到（恢复前状态）
    await vi.advanceTimersByTimeAsync(0)
    expect(store.ignoredDiagnostics).toEqual([])     // 不把例外表倒回恢复前
})

it('空表起步的重查能发现外部新增首条例外（F16）', async() => {
    const store = await open()
    expect(store.ignoredDiagnostics).toEqual([])     // 基线：空表
    const listCalls = listIgnores.mock.calls.length

    compile.mockResolvedValueOnce({                  // 外部手改加了首条例外：ignoredCount 升为 1
        ok: true, error: null, diagnostics: [], ignoredCount: 1, stats: {},
    })
    listIgnores.mockResolvedValueOnce({ entries: [ignored()], suppressedCount: 1 })
    await store.runCompile()
    await vi.advanceTimersByTimeAsync(0)

    expect(store.ignoredCount).toBe(1)
    expect(listIgnores.mock.calls.length).toBeGreaterThan(listCalls)   // 新的 list 请求发出
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['aa11'])  // 原因与恢复入口可见
})

it('空表起步的重查能发现外部损坏的例外配置（F16）', async() => {
    const store = await open()
    expect(store.ignoredDiagnostics).toEqual([])

    compile.mockResolvedValueOnce({                  // 编译静默退回默认（不阻断），表面无异常
        ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {},
    })
    listIgnores.mockRejectedValueOnce(new Error('config/compiler.toml 已损坏，为避免覆盖不会修改它：x'))
    await store.runCompile()
    await vi.advanceTimersByTimeAsync(0)

    expect(store.ignoredListError).toContain('已损坏')   // 失败横幅可见，可手动重查
})

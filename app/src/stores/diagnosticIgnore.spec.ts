// 单条诊断忽略 — store 编排单测（RFC-0005 §6 前端接入）
//
// 经真实 Pinia 与 Tauri 边界夹具验证：忽略请求的稳定键、成功后列表与
// 计数同步、失败不假报成功、同码多目标互不影响、规则开关共存、
// 问题消失（active 状态）、重开项目隔离、恢复。
import { expect, it, vi } from 'vitest'
import { compile, ignoreDiag, listIgnores, open, restoreDiag } from './workspace.fixture'
import type { DiagDto } from '@/api/backend'

/** 一条可忽略的非 Error 诊断（fragment 目标） */
function diag(over: Partial<DiagDto> = {}): DiagDto {
    return {
        severity:  'warning',
        code:      'thread_stalled',
        message:   '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
        rule:      'thread_checks',
        entity:    null,
        fragment:  null,
        source:    'compiler:thread_checks',
        structure: null,
        assertion: null,
        ignorable: true,
        ignoreBlocker: null,
        scenes:        [],
        timeRelated:   false,
        ...over,
    }
}

function ignored(over: Record<string, unknown> = {}) {
    return {
        id: 'aa11',
        source: 'compiler:thread_checks',
        code: 'thread_stalled',
        entity: null,
        fragment: null,
        structure: null,
        assertion: null,
        evidence: '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
        severity: 'warning',
        reason: '长线伏笔，末卷统一回收',
        ignoredAt: 1700000000000,
        active: true,
        state:     'active',
        ...over,
    }
}

it('忽略一条诊断：按稳定键提交原因，成功后同步列表并重编译（计数跟新）', async() => {
    const store = await open()
    const d = diag()
    ignoreDiag.mockResolvedValueOnce({ entries: [ignored()], suppressedCount: 1 })
    compile.mockResolvedValueOnce({
        ok: true, error: null, diagnostics: [], ignoredCount: 1, stats: {},
    })
    listIgnores.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })

    expect(await store.ignoreDiagnostic(d, '长线伏笔，末卷统一回收')).toBe(true)
    expect(ignoreDiag).toHaveBeenCalledWith({
        root: '/book',
        request: {
            source: 'compiler:thread_checks',
            code:   'thread_stalled',
            entity: null,
            fragment: null,
            structure: null,
            assertion: null,
            evidence: '线索「旧宅的钥匙」已埋下 3 卷仍未回收',
            severity: 'warning',
            reason:  '长线伏笔，末卷统一回收',
        },
    })
    expect(store.ignoredDiagnostics).toEqual([ignored()])
    expect(store.ignoredCount).toBe(1)
    expect(compile).toHaveBeenLastCalledWith({ root: '/book' })
    // 重编译触发的例外表同步也落地（active 状态以盘面为准）
    expect(listIgnores).toHaveBeenLastCalledWith({ root: '/book' })
})

it('同码多目标：请求键带各自目标，忽略其中一条不吞另一条（诊断仍在）', async() => {
    const store = await open()
    const first = diag({ fragment: 'f_0001' })
    const other = diag({ fragment: 'f_0009' })
    ignoreDiag.mockResolvedValueOnce({ entries: [ignored({ fragment: 'f_0001' })], suppressedCount: 1 })
    compile.mockResolvedValueOnce({
        ok: true, error: null, diagnostics: [other], ignoredCount: 1, stats: {},
    })

    expect(await store.ignoreDiagnostic(first, '只忽略这一条')).toBe(true)
    const request = ignoreDiag.mock.calls[0]![0]!.request
    expect(request.fragment).toBe('f_0001')
    expect(request.code).toBe('thread_stalled')
    expect(store.errorCount).toBe(0)
    expect(store.warningCount).toBe(1)      // 同码另一条仍在报告中
    expect(store.ignoredCount).toBe(1)
})

it('同码多目标：实体/结构/断言目标各入其键（不互串）', async() => {
    const store = await open()
    ignoreDiag.mockResolvedValue({ entries: [], suppressedCount: 0 })
    await store.ignoreDiagnostic(diag({ entity: 'c_01' }), '人物设定如此')
    expect(ignoreDiag.mock.calls[0]![0]!.request.entity).toBe('c_01')

    await store.ignoreDiagnostic(diag({ structure: 'sc_2', fragment: null }), '场景设计如此')
    expect(ignoreDiag.mock.calls[1]![0]!.request.structure).toBe('sc_2')

    await store.ignoreDiagnostic(diag({ assertion: 'a_3' }), '事实成立')
    expect(ignoreDiag.mock.calls[2]![0]!.request.assertion).toBe('a_3')
})

it('恢复：按 id 撤销例外，列表同步且该问题重新进入诊断', async() => {
    const store = await open()
    listIgnores.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })
    compile.mockResolvedValue({
        ok: true, error: null, diagnostics: [], ignoredCount: 1, stats: {},
    })
    await store.refreshIgnored()
    expect(store.ignoredDiagnostics).toHaveLength(1)

    restoreDiag.mockResolvedValueOnce({ entries: [], suppressedCount: 0 })
    compile.mockResolvedValueOnce({
        ok: true,
        error: null,
        diagnostics: [diag()],
        ignoredCount: 0,
        stats: {},
    })
    // 恢复是写命令：落盘后的例外表就是空（重编译后的重读据此同步）
    listIgnores.mockResolvedValue({ entries: [], suppressedCount: 0 })
    expect(await store.restoreIgnoredDiagnostic('aa11')).toBe(true)
    expect(restoreDiag).toHaveBeenCalledWith({ root: '/book', id: 'aa11' })
    expect(store.ignoredDiagnostics).toEqual([])
    expect(store.ignoredCount).toBe(0)
    expect(store.warningCount).toBe(1)      // 恢复后问题重新可见
})

it('正文修改后重查并同步列表与计数：问题消失 → active=false、计数归零', async() => {
    const store = await open()
    listIgnores.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })
    compile.mockResolvedValue({
        ok: true, error: null, diagnostics: [diag()], ignoredCount: 1, stats: {},
    })
    await store.refreshIgnored()
    expect(store.ignoredDiagnostics[0]!.active).toBe(true)

    // 正文修改 → 保存 → 防抖重编译（问题已修好，例外仍在但不再吞）
    compile.mockResolvedValueOnce({
        ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {},
    })
    listIgnores.mockResolvedValueOnce({ entries: [ignored({ active: false })], suppressedCount: 0 })
    store.editFragment('f', '改好了')
    await store.saveFragment('f', '改好了')
    await vi.advanceTimersByTimeAsync(1300)

    expect(compile).toHaveBeenLastCalledWith({ root: '/book' })
    expect(store.ignoredCount).toBe(0)
    expect(store.ignoredDiagnostics).toHaveLength(1)          // 例外记录保留
    expect(store.ignoredDiagnostics[0]!.active).toBe(false)   // 但标记为问题已消失
})

it('失败不假报成功：列表与计数不变，错误可见', async() => {
    const store = await open()
    const d = diag()
    const compilesBefore = compile.mock.calls.length
    ignoreDiag.mockRejectedValueOnce(new Error('问题已不存在或已变化，无法忽略'))
    expect(await store.ignoreDiagnostic(d, '试试')).toBe(false)
    expect(store.ignoredDiagnostics).toEqual([])
    expect(compile).toHaveBeenCalledTimes(compilesBefore)
})

it('空原因直接拒绝：不发后端请求', async() => {
    const store = await open()
    expect(await store.ignoreDiagnostic(diag(), '   ')).toBe(false)
    expect(await store.ignoreDiagnostic(diag(), '')).toBe(false)
    expect(ignoreDiag).not.toHaveBeenCalled()
})

it('不可忽略（后端判定）不提交：给出后端原因', async() => {
    const store = await open()
    const blocked = diag({ ignorable: false, ignoreBlocker: 'Error 级诊断不可忽略', severity: 'error' })
    expect(await store.ignoreDiagnostic(blocked, '想忽略')).toBe(false)
    expect(ignoreDiag).not.toHaveBeenCalled()
})

it('项目隔离与重开：切书例外表随新书重载，旧书迟到响应不落地', async() => {
    let resolveBook!: (v: { entries: unknown[]; suppressedCount: number }) => void
    listIgnores.mockImplementation(({ root }) => {
        if (root === '/other') return Promise.resolve({ entries: [ignored({ id: 'bb22', reason: '新书的例外' })], suppressedCount: 1 })

        return new Promise(r => { resolveBook = r })
    })
    const store = await open('/book')          // /book 的例外表挂起
    await store.openRoot('/other')             // 切书：新书例外表立即重载
    await vi.advanceTimersByTimeAsync(0)       // flush 异步回读
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['bb22'])

    resolveBook({ entries: [ignored()], suppressedCount: 1 })   // 旧书响应迟到
    await vi.advanceTimersByTimeAsync(0)
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['bb22'])
})

it('忽略在途切项目：结果不落地、不假报成功', async() => {
    const store = await open()
    let finish!: (v: { entries: unknown[]; suppressedCount: number }) => void
    ignoreDiag.mockReturnValueOnce(new Promise(r => { finish = r }))
    const pending = store.ignoreDiagnostic(diag(), '长线伏笔')
    await store.openRoot('/other')             // 提交在途时切了书
    finish({ entries: [ignored()], suppressedCount: 1 })
    expect(await pending).toBe(false)
    await vi.advanceTimersByTimeAsync(0)
    expect(store.ignoredDiagnostics).toEqual([])   // 旧书例外不污染新书
})

it('规则开关共存：关掉规则不删例外，恢复规则后例外继续吞同一条、其余照报', async() => {
    const store = await open()
    listIgnores.mockResolvedValue({ entries: [ignored()], suppressedCount: 1 })
    await store.refreshIgnored()

    // 规则关闭（CompilerRulesPanel 切换后立即 runCompile）：诊断全无
    compile.mockResolvedValueOnce({
        ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {},
    })
    listIgnores.mockResolvedValueOnce({ entries: [ignored({ active: false })], suppressedCount: 0 })
    await store.runCompile()
    await vi.advanceTimersByTimeAsync(0)
    expect(store.ignoredDiagnostics).toHaveLength(1)              // 例外保留，不随规则开关清除
    expect(store.ignoredDiagnostics[0]!.active).toBe(false)

    // 规则恢复：同一条仍被吞（计数），其他同规则诊断照常报告
    compile.mockResolvedValueOnce({
        ok: true,
        error: null,
        diagnostics: [diag({ fragment: 'f_0009' })],
        ignoredCount: 1,
        stats: {},
    })
    listIgnores.mockResolvedValueOnce({ entries: [ignored()], suppressedCount: 1 })
    await store.runCompile()
    await vi.advanceTimersByTimeAsync(0)
    expect(store.ignoredCount).toBe(1)
    expect(store.warningCount).toBe(1)
    expect(store.ignoredDiagnostics[0]!.active).toBe(true)
})

// 跨功能回归 — 五项交接（安全保存 / 冲突解决 / 诊断定位 / 规则管理 / 单条忽略）
// 组合在同一份真实 store 状态上的交互用例，只覆盖各单测没碰的组合区：
// 未保存稿 × 跨场景诊断定位、冲突解决 × 历史恢复 × 重查、切书隔离 × 在途编译。
// 复用 workspace.fixture（Tauri 边界可控时序），生产逻辑分毫不动。
import { expect, it, vi } from 'vitest'
import { compile, listIgnores, open, read, resolve, restoreDiag, restoreVer, scene, sceneOfFragment, write }
    from './workspace.fixture'
import type { DiagDto } from '@/api/backend'
import { useDiagReveal } from '@/composables/useDiagReveal'
import { useFragmentReveal } from '@/composables/useFragmentReveal'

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

/** 跨场景读盘：s 场景可带冲突稿；s2 是另一场景（正文 S2） */
function twoScenes(s1 = 'A\n', s2 = 'S2\n') {
    return read.mockImplementation(({ sceneId }) => scene(sceneId === 's' ? s1 : s2, sceneId))
}

it('带着未保存稿跨场景诊断定位：不写盘、草稿跟随，跳回后仍在并可按原基线保存', async() => {
    twoScenes()
    sceneOfFragment.mockResolvedValue('s2')
    const store = await open()
    const reveal = useFragmentReveal()

    store.editFragment('f', '我的未保存稿')
    await vi.advanceTimersByTimeAsync(0) // 防抖尚未到期，模拟立即点击定位
    expect(write).not.toHaveBeenCalled()

    await useDiagReveal().jumpToFragment('g')

    expect(store.scene?.id).toBe('s2') // 场景切过去了
    expect(reveal.pending.value).toMatchObject({ fragmentId: 'g', quote: null })
    expect(store.draftFor('f')?.local).toBe('我的未保存稿') // 留在别的场景的草稿还在
    expect(store.pausedDrafts).toHaveLength(0) // 没有被误标成冲突
    expect(write).not.toHaveBeenCalled() // 切场景绝不替用户写盘

    sceneOfFragment.mockResolvedValue('s')
    await useDiagReveal().jumpToFragment('f')
    expect(store.scene?.id).toBe('s')
    expect(store.draftFor('f')?.local).toBe('我的未保存稿')
    expect(store.scene?.fragments[0].text).toBe('A\n') // store 正文保持盘面，草稿在编辑器层取回

    await store.saveFragment('f', '续写')
    expect(write).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', text: '续写', expected: 'A\n' })
})

it('冲突稿跨场景定位：焦点照发、冲突不被清除，回到原场景仍受保护', async() => {
    twoScenes('C\n') // 盘面读回与外部改写一致
    sceneOfFragment.mockResolvedValue('s2')
    const store = await open()
    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'B')

    await useDiagReveal().jumpToFragment('g')
    expect(store.scene?.id).toBe('s2')
    expect(store.conflicts.f).toMatchObject({ local: 'B', disk: 'C\n' })

    sceneOfFragment.mockResolvedValue('s')
    await useDiagReveal().jumpToFragment('f')
    expect(store.conflicts.f).toMatchObject({ local: 'B', disk: 'C\n' })
    expect(store.pausedDrafts).toHaveLength(1)
    await store.saveFragment('f', 'B3') // 冲突期保存被拒，不改稿
    expect(write).toHaveBeenCalledTimes(1)
    expect(store.draftFor('f')?.local).toBe('B')
})

it('解决冲突后自动重查：诊断与例外表随新盘面更新', async() => {
    const store = await open()
    await vi.advanceTimersByTimeAsync(0) // openRoot 的首查先落地
    const compileCalls = compile.mock.calls.length
    const listCalls = listIgnores.mock.calls.length

    // 决策后的盘面带一条首读没有的新例外：列表断言只有这次重读才能满足
    listIgnores.mockResolvedValue({ entries: [{ id: 'kk77', active: true }], suppressedCount: 1 })

    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'B')
    resolve.mockResolvedValueOnce({ status: 'resolved', body: '我的定稿\n' })
    read.mockReturnValue(scene('我的定稿\n'))
    compile.mockResolvedValueOnce({
        ok:           true,
        error:        null,
        diagnostics:  [diag({ fragment: 'f' })],
        ignoredCount: 0,
        stats:        {},
    })

    expect(await store.resolveConflict('f', 'keep_local', '我的定稿', 'C\n')).toBe('resolved')
    await vi.advanceTimersByTimeAsync(1300) // onSaved → scheduleCompile（1.2s 防抖）

    expect(compile.mock.calls.length).toBeGreaterThan(compileCalls)
    expect(compile).toHaveBeenLastCalledWith({ root: '/book' })
    expect(store.warningCount).toBe(1) // 面板列表随重查刷新
    expect(listIgnores.mock.calls.length).toBe(listCalls + 1) // 决策后的重查带动一次例外表重读
    expect(listIgnores).toHaveBeenLastCalledWith({ root: '/book' })
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['kk77']) // 首读没有的新记录随这次重读进入列表
})

it('冲突解除后历史恢复重新可用：换稿成功并触发重查；脏稿期仍被拦下', async() => {
    const store = await open()
    store.editFragment('f', '还没保存的新稿')
    expect(await store.restoreVersion('f', 1700000000000)).toBe(false) // 未保存稿优先
    expect(restoreVer).not.toHaveBeenCalled()

    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'B')
    resolve.mockResolvedValueOnce({ status: 'resolved', body: '我的定稿\n' })
    read.mockReturnValue(scene('我的定稿\n'))
    expect(await store.resolveConflict('f', 'keep_local', '我的定稿', 'C\n')).toBe('resolved')
    await vi.advanceTimersByTimeAsync(1300) // 解决冲突自身的重查先落地，取基线
    const compileCalls = compile.mock.calls.length

    expect(await store.restoreVersion('f', 1700000000000)).toBe(true)
    expect(restoreVer).toHaveBeenCalledWith({ root: '/book', fragmentId: 'f', timestamp: 1700000000000 })
    expect(store.scene?.fragments[0].text).toBe('历史稿\n') // 编辑器正文换成恢复的版本
    expect(store.scene?.fragments[0].wordCount).toBe(3)
    expect(compile.mock.calls.length).toBe(compileCalls) // 1.2s 防抖未到，尚未发出
    await vi.advanceTimersByTimeAsync(1300)
    expect(compile.mock.calls.length).toBe(compileCalls + 1) // 恢复也是一次正文变更：相对基线新增
    expect(compile).toHaveBeenLastCalledWith({ root: '/book' })
})

it('切书隔离：在途编译与旧书诊断整体作废，例外表随新书重载、冲突稿不跨书', async() => {
    compile.mockImplementation(({ root }) => Promise.resolve({
        ok:           true,
        error:        null,
        diagnostics:  [],
        ignoredCount: root === '/other' ? 2 : 0,
        stats:        {},
    }))
    listIgnores.mockImplementation(({ root }) => root === '/other'
        ? Promise.resolve({ entries: [{ id: 'bb22', active: true }], suppressedCount: 1 })
        : Promise.resolve({ entries: [], suppressedCount: 0 }))
    const store = await open()
    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'B')

    let finish!: (v: unknown) => void
    compile.mockImplementationOnce(() => new Promise(r => { finish = r })) // 旧书在途编译
    void store.runCompile()
    await store.openRoot('/other') // 切书：新书首查先行
    await vi.advanceTimersByTimeAsync(0)

    expect(store.conflicts.f).toBeUndefined() // 冲突稿留在旧书
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['bb22'])
    expect(store.compileResult).toMatchObject({ ignoredCount: 2 }) // 新书结果已落地

    finish({ ok: true, error: null, diagnostics: [diag()], ignoredCount: 99, stats: {} })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.compileResult).toMatchObject({ ignoredCount: 2 }) // 旧书迟到的编译不落地
})

it('解决冲突时切书：决策在旧书成立，新书盘面分毫不动', async() => {
    const store = await open()

    // 两本书都返回场景 s，但正文不同——凭 root 区分，避免夹具串书
    read.mockImplementation(({ root, sceneId }) =>
        scene(root === '/other' ? '新书正文' : 'C\n', sceneId))
    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'B')

    let finish!: (v: unknown) => void
    resolve.mockImplementationOnce(() => new Promise(r => { finish = r }))
    const pending = store.resolveConflict('f', 'merge', '合并稿', 'C\n')
    await store.openRoot('/other')
    finish({ status: 'resolved', body: '合并稿\n' })
    expect(await pending).toBe('resolved')

    expect(store.scene?.fragments[0].text).toBe('新书正文') // 新书场景不被旧书决策改写
    expect(store.conflicts.f).toBeUndefined() // 旧书草稿就此了结
})

const rootOf = (call: unknown[]) => (call[0] as { root: string }).root
const compilesFor = (r: string) => compile.mock.calls.filter(c => rootOf(c) === r).length

it('切书后的重查只认当前书：旧书挂起的防抖到期落在新书，旧书重查计数不再增长', async() => {

    // 新书盘面上预置一条可恢复例外：恢复子步骤操作的是真实存在的记录
    let restored = false
    listIgnores.mockImplementation(({ root }) => Promise.resolve(root === '/other' && !restored
        ? { entries: [{ id: 'x1', active: true }], suppressedCount: 1 }
        : { entries: [], suppressedCount: 0 }))
    compile.mockImplementation(({ root }) => Promise.resolve({
        ok:           true,
        error:        null,
        diagnostics:  [],
        ignoredCount: root === '/other' ? 2 : 0,
        stats:        {},
    }))
    const store = await open()
    await vi.advanceTimersByTimeAsync(0) // 开书首查先落地
    const oldBook = compilesFor('/book')
    expect(oldBook).toBeGreaterThan(0)

    store.editFragment('f', '旧书的输入')
    await vi.advanceTimersByTimeAsync(900) // 自动保存落盘 → onSaved 挂起一次 1.2s 防抖重查
    expect(write).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', text: '旧书的输入', expected: 'A\n' })

    await store.openRoot('/other') // 防抖到期前切书：新书首查先行
    const newBookFirst = compilesFor('/other')
    expect(newBookFirst).toBeGreaterThan(0)

    await vi.advanceTimersByTimeAsync(1300) // 旧书活动挂起的防抖此刻到期
    expect(compilesFor('/book')).toBe(oldBook) // 旧书重查不再增长
    expect(compile).toHaveBeenLastCalledWith({ root: '/other' }) // 读的是当前书
    expect(compilesFor('/other')).toBe(newBookFirst + 1) // 相对新书首查新增这一次
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['x1']) // 预置的例外随新书首读可见

    restoreDiag.mockImplementation(async() => {
        restored = true // 恢复 = 例外摘出盘面

        return { entries: [], suppressedCount: 0 }
    })
    expect(await store.restoreIgnoredDiagnostic('x1')).toBe(true)
    expect(restoreDiag).toHaveBeenLastCalledWith({ root: '/other', id: 'x1' })
    expect(store.ignoredDiagnostics).toEqual([]) // 恢复的是盘面上真实存在的记录：摘除后列表为空
    expect(compilesFor('/other')).toBe(newBookFirst + 2) // 新书内动作的重查同样落在新书
})

it('解决冲突后场景延迟回读：重查不等回读照常发出，回读落地只对齐盘面不再追加编译', async() => {
    const store = await open()
    await vi.advanceTimersByTimeAsync(0) // 开书首查先落地
    const compileCalls = compile.mock.calls.length

    write.mockResolvedValueOnce({ status: 'conflict', disk: 'C\n' })
    await store.saveFragment('f', 'B')
    resolve.mockResolvedValueOnce({ status: 'resolved', body: '已落盘稿\n' })
    let finishRead!: (v: unknown) => void
    read.mockImplementationOnce(() => new Promise(r => { finishRead = r })) // 场景回读挂起

    expect(await store.resolveConflict('f', 'keep_local', '已落盘稿', 'C\n')).toBe('resolved')
    expect(store.scene?.fragments[0].text).toBe('已落盘稿\n') // 回读未到：编辑器是决策回执稿
    await vi.advanceTimersByTimeAsync(1300) // 重查防抖先于回读到期
    expect(compile.mock.calls.length).toBe(compileCalls + 1)
    expect(compile).toHaveBeenLastCalledWith({ root: '/book' })

    finishRead(scene('回读稿\n'))
    await vi.advanceTimersByTimeAsync(0) // 延迟的回读落地
    expect(store.scene?.fragments[0].text).toBe('回读稿\n') // 锚点与基线随盘面对齐

    await vi.advanceTimersByTimeAsync(1300) // 跨过第二个完整防抖窗口
    expect(compile.mock.calls.length).toBe(compileCalls + 1) // 回读落地没有再挂起一次重查
})

it('例外配置损坏：编译不阻断但吞掉数随盘面归零，例外表重读与恢复都被拒绝且横幅可见', async() => {

    // 有效表起步：盘面上的一条例外确实吞掉了 1 条 warning（真实后端口径）
    compile.mockResolvedValue({ ok: true, error: null, diagnostics: [], ignoredCount: 1, stats: {} })
    listIgnores.mockResolvedValue({ entries: [{ id: 'zz90', active: true }], suppressedCount: 1 })
    const store = await open()
    await vi.advanceTimersByTimeAsync(0) // 开书首查先落地
    expect(store.ignoredCount).toBe(1)
    expect(store.warningCount).toBe(0)
    const compileCalls = compile.mock.calls.length
    const listCalls = listIgnores.mock.calls.length

    // 用户手改配置把例外表写坏（ignored_diagnostics = "坏值"）：真实后端
    // 编译仍 ok（回退默认、诊断照报、吞掉数归零），例外表读/写均拒绝
    const broken = 'config/compiler.toml 已损坏，为避免覆盖不会修改它：x'
    compile.mockResolvedValue({ ok: true, error: null, diagnostics: [diag()], ignoredCount: 0, stats: {} })
    listIgnores.mockRejectedValue(new Error(broken))
    restoreDiag.mockRejectedValue(new Error(broken))
    await store.runCompile()
    await vi.advanceTimersByTimeAsync(0) // 重查与随之的重读落地

    expect(store.compileResult).toMatchObject({ ok: true }) // 坏表不阻断编译
    expect(store.warningCount).toBe(1) // 被吞的 warning 重现：吞掉数真的归零，而非恒 0 常量
    expect(store.ignoredCount).toBe(0)
    expect(listIgnores.mock.calls.length).toBe(listCalls + 1) // 重查仍带例外表重读，但被拒绝
    expect(store.ignoredListError).toContain('已损坏') // 失败横幅可见
    expect(store.ignoredDiagnostics.map(e => e.id)).toEqual(['zz90']) // 旧列表留作兜底数据

    expect(await store.restoreIgnoredDiagnostic('zz90')).toBe(false) // 坏表上的恢复同样被拒绝
    expect(restoreDiag).toHaveBeenLastCalledWith({ root: '/book', id: 'zz90' })
    expect(compile.mock.calls.length).toBe(compileCalls + 1) // 失败的恢复不触发立即重查
    expect(listIgnores.mock.calls.length).toBe(listCalls + 1) // 也不追加例外表读
    expect(store.ignoredListError).toContain('已损坏') // 横幅不消失
})

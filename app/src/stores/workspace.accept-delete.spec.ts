// 回归 #8/F19（复核 #7/F1）：监听不可用时接受删除，也要走已有的主动重查
// 入口（scheduleCompile + refreshStats），诊断与统计不能等下一次外部事件。
// 断言相对首次开书的检查新增调用，不被开书首查冒充。
import { expect, it, vi } from 'vitest'
import { open, read, resolve, scene, write } from './workspace.fixture'

// 夹具在本模块体执行后才登记 Tauri 桥的替身，须在用例内动态取 mocked invoke
async function counter() {
    const { invoke } = await import('@tauri-apps/api/core')
    const mocked = vi.mocked(invoke)

    return (cmd: string) => mocked.mock.calls.filter(([name]) => name === cmd).length
}

it('监听不可用时接受删除：诊断与统计相对开书首查新增重查，片段移出场景', async() => {
    const calls = await counter()
    const store = await open()
    await vi.advanceTimersByTimeAsync(0) // 开书首查先落地
    const compiles = calls('compile_project')
    const stats = calls('stats_summary')
    expect(compiles).toBeGreaterThan(0)
    expect(stats).toBeGreaterThan(0)

    write.mockResolvedValueOnce({ status: 'conflict', disk: null })
    await store.saveFragment('f', 'B')
    resolve.mockResolvedValueOnce({ status: 'resolved', body: null })
    read.mockReturnValue(scene(null))

    expect(await store.resolveConflict('f', 'take_disk', '', null)).toBe('resolved')
    expect(store.scene?.fragments.map(f => f.id)).toEqual(['g'])
    expect(calls('compile_project')).toBe(compiles) // 编译走 1.2s 防抖，尚未发出
    expect(calls('stats_summary')).toBe(stats + 1) // 统计立即重读
    await vi.advanceTimersByTimeAsync(1300)

    expect(calls('compile_project')).toBe(compiles + 1)
    expect(calls('stats_summary')).toBe(stats + 1)
})

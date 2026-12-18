// 回归 #8/F18：跨场景移动未改正文的片段不能被当作已删除。
// 复用 workspace.fixture：s 是开书场景（f 留脏稿），外部把 f 的归属移到 s2、
// 文件正文仍是原基线 A\n；另加移动伴随外改的对照。
import { expect, it, vi } from 'vitest'
import { notify, open, read, resolve, scene, sceneOfFragment, write } from './workspace.fixture'

/** s 已看不到 f（归属移走）；s2 现在持有 f，正文为 moved */
function moved(moved = 'A\n') {
    return read.mockImplementation(({ sceneId }) => scene(sceneId === 's' ? null : moved, sceneId))
}

it('重读原场景时查现归属：片段只是移到 s2，草稿不暂停、归属跟随并照常保存', async() => {
    sceneOfFragment.mockResolvedValue('s2')
    const store = await open()
    store.editFragment('f', 'B')
    moved()

    await notify() // 重读 s：f 不在 → 查归属 s2 → 读 s2 → 文件仍是基线
    expect(sceneOfFragment).toHaveBeenCalledWith({ root: '/book', fragmentId: 'f' })
    expect(store.conflicts.f).toBeUndefined() // 没有被误标成已删除
    expect(store.pausedDrafts).toHaveLength(0)
    expect(store.draftFor('f')).toMatchObject({ sceneId: 's2', local: 'B' })
    expect(store.draftFor('f')?.disk).toBeUndefined()
    expect(store.scene?.id).toBe('s') // 编辑器不跳场景

    await vi.advanceTimersByTimeAsync(800)
    expect(write).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', text: 'B', expected: 'A\n' })
    expect(store.fragmentSave.f).toBe('saved')
})

it('已按删除暂停的草稿，切到片段现归属的场景后恢复保存；正文没变就不算冲突', async() => {
    const store = await open()
    store.editFragment('f', 'B')

    // Tauri 拒绝给的是字符串（call 原样转成 message）
    sceneOfFragment.mockRejectedValue('未找到: Fragment \'f\' 不属于任何场景') // 确认无场景持有
    read.mockImplementation(({ sceneId }) => sceneId === 's'
        ? Promise.reject('场景 \'s\' 不存在')
        : scene('A\n', sceneId))
    await notify()
    expect(store.conflicts.f).toMatchObject({ local: 'B', disk: null, sceneId: 's' })
    expect(store.scene).toBeNull()

    // 随后外部把 f 放回 s2（正文仍是原基线）：在这里看到它就该恢复
    await store.selectScene('s2')
    expect(store.conflicts.f).toBeUndefined()
    expect(store.pausedDrafts).toHaveLength(0)
    expect(store.draftFor('f')).toMatchObject({ sceneId: 's2', local: 'B' })
    expect(store.draftFor('f')?.disk).toBeUndefined()
    await vi.advanceTimersByTimeAsync(800)
    expect(write).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', text: 'B', expected: 'A\n' })
})

it('移动伴随正文变化仍保护冲突：归属更新为 s2、磁盘稿是现正文、不写盘', async() => {
    sceneOfFragment.mockResolvedValue('s2')
    const store = await open()
    store.editFragment('f', 'B')
    moved('C\n')

    await notify()
    expect(store.conflicts.f).toMatchObject({ sceneId: 's2', local: 'B', base: 'A\n', disk: 'C\n' })
    expect(store.pausedDrafts).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(1000)
    expect(write).not.toHaveBeenCalled()

    // 决策按现归属提交：后端的留档与挂回落在 s2，而不是早已没有它的 s
    resolve.mockResolvedValueOnce({ status: 'resolved', body: 'B\n' })
    expect(await store.resolveConflict('f', 'keep_local', 'B', 'C\n')).toBe('resolved')
    expect(resolve).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', sceneId: 's2', choice: 'keep_local', text: 'B', expectedDisk: 'C\n' })
})

it('归属查询还没返回就切到目的场景：按已读盘面挂接并报告外改，迟到查询不再处理', async() => {
    const store = await open()
    store.editFragment('f', 'B')
    moved('C\n')
    let answer!: (owner: string) => void
    sceneOfFragment.mockImplementation(() => new Promise<string>(r => { answer = r }))

    await notify() // 重读 s：f 不在 → 查归属，挂起
    expect(sceneOfFragment).toHaveBeenCalledTimes(1)
    expect(store.conflicts.f).toBeUndefined()

    await store.selectScene('s2') // 读到的 s2 已含 f（正文 C）
    expect(store.conflicts.f).toMatchObject({ sceneId: 's2', local: 'B', base: 'A\n', disk: 'C\n' })
    expect(store.pausedDrafts).toHaveLength(1)
    expect(store.scene?.id).toBe('s2')

    answer('s2') // 旧查询迟到：已被导航作废
    await vi.advanceTimersByTimeAsync(1000)
    expect(write).not.toHaveBeenCalled()
    expect(store.conflicts.f).toMatchObject({ sceneId: 's2', disk: 'C\n' })
    expect(sceneOfFragment).toHaveBeenCalledTimes(1)

    resolve.mockResolvedValueOnce({ status: 'resolved', body: 'B\n' })
    expect(await store.resolveConflict('f', 'keep_local', 'B', 'C\n')).toBe('resolved')
    expect(resolve).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', sceneId: 's2', choice: 'keep_local', text: 'B', expectedDisk: 'C\n' })
})

it('归属查询还没返回就切到目的场景且正文未变：归属到当前场景并照常保存', async() => {
    const store = await open()
    store.editFragment('f', 'B')
    moved()
    sceneOfFragment.mockImplementation(() => new Promise<string>(() => {}))

    await notify()
    expect(sceneOfFragment).toHaveBeenCalledTimes(1)
    await store.selectScene('s2')
    expect(store.conflicts.f).toBeUndefined()
    expect(store.draftFor('f')).toMatchObject({ sceneId: 's2', local: 'B' })
    expect(store.draftFor('f')?.disk).toBeUndefined()
    await vi.advanceTimersByTimeAsync(800)
    expect(write).toHaveBeenLastCalledWith({ root: '/book', fragmentId: 'f', text: 'B', expected: 'A\n' })
    expect(store.fragmentSave.f).toBe('saved')
})

it('归属查询失败或原场景读不到时不按删除处理，草稿原样保留', async() => {
    const store = await open()
    store.editFragment('f', 'B')
    sceneOfFragment.mockRejectedValue(new Error('解析 structure.toml 失败'))
    moved()
    await notify()
    expect(store.conflicts.f).toBeUndefined() // 不知道是移动还是删除：不暂停
    expect(store.draftFor('f')).toMatchObject({ sceneId: 's', local: 'B' })

    // 现归属查到 s2 但那边读不到：同样不暂停、不改归属
    read.mockImplementation(({ sceneId }) => sceneId === 's2'
        ? Promise.reject('读取失败')
        : scene(null, sceneId))
    sceneOfFragment.mockResolvedValue('s2')
    await notify()
    expect(store.conflicts.f).toBeUndefined()
    expect(store.draftFor('f')).toMatchObject({ sceneId: 's', local: 'B' })
})

it('归属确认已删除（文件不在、无场景持有）才按删除暂停', async() => {
    const store = await open()
    store.editFragment('f', 'B')
    sceneOfFragment.mockRejectedValue('未找到: Fragment \'f\' 不属于任何场景')
    read.mockReturnValue(scene(null))
    await notify()
    expect(store.conflicts.f).toMatchObject({ local: 'B', disk: null, sceneId: 's' })
})

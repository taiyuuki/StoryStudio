// 回归 #8/F9：接受删除后片段从场景里消失（FragmentBlock 卸载，唯一的
// 版本历史入口随之消失）。桌面须保留独立可达的找回入口：删除后凭
// tombstone + 版本历史列出已删片段，重开项目仍可列出，恢复后片段回到
// 场景、列表清空。恢复只走当前项目，挂回失败要可见。
import { expect, it, vi } from 'vitest'
import { deletedList, open, read, resolve, restoreVer, scene, write } from './workspace.fixture'

const entry = (id: string, sceneId = 's') => ({
    fragmentId: id,
    sceneId,
    position:   0,
    latest:     { timestamp: 42, words: 3, bytes: 20 },
})

it('接受删除后找回列表可达：重开项目仍列出，恢复后片段回到场景', async() => {
    const store = await open()
    write.mockResolvedValueOnce({ status: 'conflict', disk: null })
    await store.saveFragment('f', '本地稿')
    resolve.mockResolvedValueOnce({ status: 'resolved', body: null })
    read.mockReturnValue(scene(null))
    expect(await store.resolveConflict('f', 'take_disk', '本地稿', null)).toBe('resolved')
    expect(store.scene?.fragments.map(f => f.id)).toEqual(['g'])
    expect(deletedList).toHaveBeenLastCalledWith({ root: '/book' })

    deletedList.mockResolvedValue([entry('f')])
    await store.refreshDeletedFragments()
    expect(store.deletedFragments).toEqual([entry('f')])
    expect(store.deletedInScene?.map(d => d.fragmentId)).toEqual(['f'])

    // 重开项目：入口数据来自磁盘上的 tombstone/版本目录，不依赖内存
    const reopened = await open()
    expect(reopened.deletedFragments).toEqual([entry('f')])

    // 恢复前磁盘上没有该片段（场景里只有 g）；restoreVer 落地即写盘，
    // 场景重读才见恢复后的正文
    restoreVer.mockImplementation(async() => {
        read.mockImplementation(({ sceneId }) => scene('历史稿\n', sceneId))

        return { id: 'f', text: '历史稿\n', anchors: [], wordCount: 3 }
    })
    deletedList.mockResolvedValue([])
    expect(await reopened.restoreVersion('f', 42)).toBe(true)
    await vi.advanceTimersByTimeAsync(0)
    expect(restoreVer).toHaveBeenCalledWith({ root: '/book', fragmentId: 'f', timestamp: 42 })
    expect(reopened.scene?.fragments.map(f => f.id)).toEqual(['f', 'g'])
    expect(reopened.scene?.fragments[0].text).toBe('历史稿\n') // 恢复后重读到的正文
    expect(reopened.deletedFragments).toEqual([])
})

it('恢复失败如实报错；跨项目的迟到恢复回执不落进新项目', async() => {
    const { ElMessage } = await import('element-plus')
    const store = await open()
    deletedList.mockImplementation(({ root }) => root === '/book' ? [entry('f')] : [])
    await store.refreshDeletedFragments()
    expect(store.deletedFragments.map(d => d.fragmentId)).toEqual(['f'])

    // 恢复失败：错误可见，列表原样保留（入口不消失）
    restoreVer.mockRejectedValueOnce('片段 \'f\' 的版本 42 不存在')
    expect(await store.restoreVersion('f', 42)).toBe(false)
    expect(ElMessage.error).toHaveBeenCalledWith('片段 \'f\' 的版本 42 不存在')
    expect(store.deletedFragments.map(d => d.fragmentId)).toEqual(['f'])

    // 甲书的恢复 IPC 挂起期间切到乙书：回执释放后不得改写乙书
    let release!: (v: { id: string, text: string, anchors: unknown[], wordCount: number }) => void
    restoreVer.mockImplementationOnce(() => new Promise(r => { release = r }))
    const restoring = store.restoreVersion('f', 42)
    await store.openRoot('/book2')
    expect(store.deletedFragments).toEqual([]) // 乙书重查，甲书条目不残留
    release({ id: 'f', text: '甲书历史稿\n', anchors: [], wordCount: 5 })
    await vi.advanceTimersByTimeAsync(0)
    expect(await restoring).toBe(false)
    expect(store.scene?.fragments.map(f => f.id)).toEqual(['f', 'g'])
    expect(store.scene?.fragments[0].text).toBe('A\n') // 乙书场景未被甲书回执改写
})

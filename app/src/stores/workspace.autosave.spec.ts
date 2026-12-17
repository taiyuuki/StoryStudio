import { expect, it, vi } from 'vitest'
import { open, read, scene, write } from './workspace.fixture'

it('在途 B 改成 BX 又撤回 B 不补写，回执后输入的 B! 在防抖前退出仍能取回', async() => {
    const store = await open()
    let finish!: (value: unknown) => void
    const saved = { status: 'saved', text: 'B\n' }

    // 若错误地补写 B，让它的回执晚于下一次输入。
    write.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
        .mockImplementationOnce(() => new Promise(resolve => setTimeout(() => resolve(saved), 0)))
    const first = store.saveFragment('f', 'B')
    store.editFragment('f', 'BX')
    store.editFragment('f', 'B')
    await vi.advanceTimersByTimeAsync(800)
    expect(write).toHaveBeenCalledTimes(1)
    finish(saved)
    await first
    expect(store.fragmentSave.f).toBe('saved')
    expect(localStorage.getItem('ss-fragment-drafts-v1:/book')).toBeNull()

    store.editFragment('f', 'B!')
    await vi.advanceTimersByTimeAsync(0)
    expect.soft(write).toHaveBeenCalledTimes(1)
    expect.soft(store.fragmentSave.f).toBe('dirty')
    expect.soft(store.draftFor('f')).toMatchObject({ base: 'B\n', local: 'B!' })
    expect(store.closeProject()).toBe(true)
    vi.clearAllTimers()
    read.mockReturnValue(scene('B\n'))
    const reopened = await open()
    await vi.advanceTimersByTimeAsync(800)
    expect(reopened.draftFor('f')).toMatchObject({ base: 'B\n', local: 'B!', state: 'error' })
    expect(write).toHaveBeenCalledTimes(1)
})

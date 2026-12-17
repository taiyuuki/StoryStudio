// 诊断定位 × 场景导航回归（#8/F12）：最后一次定位决定场景与高亮。
// 真实 Pinia store + useDiagReveal，只在 Tauri 边界（getScene / sceneOfFragment）控制时序。
import { beforeEach, expect, it, vi } from 'vitest'
import { open, read, scene, sceneOfFragment, write } from './workspace.fixture'
import { useDiagReveal } from '@/composables/useDiagReveal'
import { useFragmentReveal } from '@/composables/useFragmentReveal'

/** 聚焦总线是模块级单例：用例之间清掉上一条残留的请求 */
beforeEach(() => {
    useFragmentReveal().pending.value = null
})

/** 挂起对 target 的场景读取，返回放行函数 */
function holdRead(target: string) {
    let release!: () => void
    read.mockImplementation(({ sceneId }) => {
        if (sceneId !== target) return Promise.resolve(scene('A\n', sceneId))

        return new Promise<void>(resolve => { release = resolve }).then(() => scene('S2\n', sceneId))
    })

    return () => release()
}

it('较早的跨场景定位未读完时点回当前场景：留在当前场景并高亮后者，旧读作废', async() => {
    const store = await open()
    const reveal = useFragmentReveal()
    sceneOfFragment.mockResolvedValue('s2')
    const release = holdRead('s2')

    const first = useDiagReveal().jumpToFragment('g') // → s2，getScene(s2) 挂起
    await vi.advanceTimersByTimeAsync(0)
    expect(read).toHaveBeenCalledWith({ root: '/book', sceneId: 's2' })

    sceneOfFragment.mockResolvedValue('s')
    await useDiagReveal().jumpToFragment('f') // → 当前场景 s，直接聚焦
    expect(reveal.pending.value).toMatchObject({ fragmentId: 'f', quote: null })

    release()
    await first

    expect(store.scene?.id).toBe('s') // 最后一次定位说了算
    expect(store.scene?.fragments.map(x => x.text)).toEqual(['A\n', 'G\n'])
    expect(reveal.pending.value).toMatchObject({ fragmentId: 'f', quote: null })
})

it('较早的跨场景定位未读完时再点另一场景：后者的场景与高亮生效', async() => {
    const store = await open()
    const reveal = useFragmentReveal()
    sceneOfFragment.mockResolvedValue('s2')
    const release = holdRead('s2')
    const first = useDiagReveal().jumpToFragment('g')
    await vi.advanceTimersByTimeAsync(0)

    sceneOfFragment.mockResolvedValue('s3')
    await useDiagReveal().jumpToFragment('f')

    release()
    await first

    expect(store.scene?.id).toBe('s3')
    expect(reveal.pending.value).toMatchObject({ fragmentId: 'f', quote: null })
    expect(read).toHaveBeenCalledTimes(3) // 开书首读 + s2、s3 各一次，旧读没有触发重读
})

it('较早的跨场景定位未读完时切书：旧读放行后不落进新书，也不高亮', async() => {
    const store = await open()
    const reveal = useFragmentReveal()
    sceneOfFragment.mockResolvedValue('s2')
    const release = holdRead('s2')
    const first = useDiagReveal().jumpToFragment('g')
    await vi.advanceTimersByTimeAsync(0)

    expect(await store.openRoot('/book2')).toBe(true)
    release()
    await first

    expect(store.root).toBe('/book2')
    expect(store.scene?.id).toBe('s') // 新书自己的首场景，而不是旧定位的 s2
    expect(store.scene?.fragments[0].text).toBe('A\n')
    expect(reveal.pending.value).toBeNull()
})

it('带着未保存稿点回当前场景：旧切换作废后草稿原样保留、不写盘', async() => {
    const store = await open()
    sceneOfFragment.mockResolvedValue('s2')
    const release = holdRead('s2')
    const first = useDiagReveal().jumpToFragment('g')
    await vi.advanceTimersByTimeAsync(0)

    store.editFragment('f', '我的未保存稿')
    sceneOfFragment.mockResolvedValue('s')
    await useDiagReveal().jumpToFragment('f')
    release()
    await first

    expect(store.scene?.id).toBe('s')
    expect(store.draftFor('f')?.local).toBe('我的未保存稿')
    expect(store.pausedDrafts).toHaveLength(0)
    expect(write).not.toHaveBeenCalled()
})

it('普通导航不受影响：作废只针对当时在途的那一次，之后的切换照常', async() => {
    const store = await open()
    sceneOfFragment.mockResolvedValue('s2')
    const release = holdRead('s2')
    const first = useDiagReveal().jumpToFragment('g')
    await vi.advanceTimersByTimeAsync(0)
    sceneOfFragment.mockResolvedValue('s')
    await useDiagReveal().jumpToFragment('f')
    release()
    await first
    expect(store.scene?.id).toBe('s')

    read.mockImplementation(({ sceneId }) => Promise.resolve(scene('S2\n', sceneId)))
    await store.selectScene('s2') // 作者从目录主动切场景
    expect(store.scene?.id).toBe('s2')
    expect(store.scene?.fragments[0].text).toBe('S2\n')
})

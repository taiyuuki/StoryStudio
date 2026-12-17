// 诊断定位 × 场景导航回归（#8/F12）：最后一次定位决定场景与高亮。
// 真实 Pinia store + useDiagReveal，只在 Tauri 边界（getScene / sceneOfFragment）控制时序。
import { expect, it, vi } from 'vitest'
import { open, read, scene, sceneOfFragment } from './workspace.fixture'
import { useDiagReveal } from '@/composables/useDiagReveal'
import { useFragmentReveal } from '@/composables/useFragmentReveal'

/** 挂起对 target 的场景读取，返回放行函数 */
function holdRead(target: string) {
    let release!: () => void
    read.mockImplementation(({ sceneId }) => (sceneId === target
        ? new Promise<void>(resolve => { release = resolve }).then(() => scene('S2\n', sceneId))
        : Promise.resolve(scene('A\n', sceneId))))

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

import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { expect, it } from 'vitest'
import FragmentConflictPanel from './FragmentConflictPanel.vue'
import type { FragmentDraft } from '@/stores/fragmentSaves'

function draft(over: Partial<FragmentDraft> = {}): FragmentDraft {
    return { root: '/book', sceneId: 's', fragmentId: 'f', base: '甲\n乙\n丙\n', local: '甲\n乙改\n丁\n', disk: '甲\n乙外\n丙\n', state: 'conflict', ...over }
}

async function html(d: FragmentDraft, notice = '') {
    return renderToString(createSSRApp(FragmentConflictPanel, { draft: d, notice }))
}

it('标出磁盘与本地、突出增删行，提供三种决定与取消/另存', async() => {
    const out = await html(draft())
    expect(out).toContain('磁盘版本')
    expect(out).toContain('本地草稿（你的编辑，3 字）')
    expect(out).toMatch(/cp-removed[^>]*>.*乙外/)
    expect(out).toMatch(/cp-added[^>]*>.*丁/)
    for (const label of ['取消', '另存草稿', '编辑合并', '采用磁盘版本', '保留本地版本']) expect(out).toContain(label)
})

it('磁盘已删除时明确说明，不显示采用磁盘而是接受删除与重建', async() => {
    const out = await html(draft({ disk: null }))
    expect(out).toContain('磁盘上已被删除')
    expect(out).toContain('磁盘上没有这段正文了')
    expect(out).toContain('甲')
    expect(out).toContain('接受删除')
    expect(out).toContain('保留本地（重建片段）')
    expect(out).not.toContain('采用磁盘版本')
    expect(out).not.toContain('编辑合并')
})

it('再次外改或失败后说明状态，草稿仍是新的本地稿', async() => {
    const out = await html(draft({ local: '合并稿\n', disk: '新磁盘\n' }), '磁盘正文在你决定期间又变了')
    expect(out).toContain('又变了')
    expect(out).toContain('合并稿')
    expect(out).toContain('新磁盘')
})

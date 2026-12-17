import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { expect, it } from 'vitest'
import DeletedFragmentsPanel from './DeletedFragmentsPanel.vue'
import type { DeletedFragmentDto } from '@/api/backend'

function entry(over: Partial<DeletedFragmentDto> = {}): DeletedFragmentDto {
    return {
        fragmentId: 'f',
        sceneId:    's',
        position:   0,
        latest:     { timestamp: 1700000000000, words: 12, bytes: 40 },
        ...over,
    }
}

async function html(entries: DeletedFragmentDto[]): Promise<string> {
    return renderToString(createSSRApp(DeletedFragmentsPanel, { entries }))
}

it('列出已删段落的最新留底与放回位置，提供查看历史入口', async() => {
    const out = await html([entry({ position: 2 })])
    expect(out).toContain('12 字')
    expect(out).toContain('放回后是第 3 段')
    expect(out).toContain('查看历史并恢复')
})

it('空列表说明没有可找回的段落，不显示恢复入口', async() => {
    const out = await html([])
    expect(out).toContain('没有可找回的段落')
    expect(out).not.toContain('查看历史并恢复')
})

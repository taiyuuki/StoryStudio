// 叙事结构视图 — node 环境 SSR 渲染单测（沿用 TimelineCard.spec 的做法）
//
// 证明组件在 node 里能被 SSR 渲染：setup 阶段不碰 document / window（node 里
// 也没有，碰了就挂不上）。虚拟列表要等滚动容器挂出来才有行，所以 SSR 输出里
// 只有汇总条与整屏空态；行与交互见 narrativeStructure.spec.ts（自定义渲染器）。
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { expect, it } from 'vitest'
import NarrativeStructure from './NarrativeStructure.vue'
import { all, book, chapter, chapterIdsOf, sc } from './narrative.fixture'
import type { TimelineOverviewDto } from '@/api/backend'

async function html(
    overview: TimelineOverviewDto,
    visibleIndices: readonly number[] = all(overview),
    chapterIds: readonly string[] = chapterIdsOf(overview),
): Promise<string> {
    return renderToString(createSSRApp(NarrativeStructure, { overview, visibleIndices, chapterIds }))
}

/** 去掉标签与片段锚点后的纯文本 */
function text(out: string): string {
    return out.replace(/<!--.*?-->/g, '').replace(/<[^>]+>/g, '')
}

it('有数据：渲染汇总条（可见章数 / 场景数 / 已填 / 未填）与「只看未填」开关', async() => {
    const ov = book({
        chapters: [chapter('c1', '一'), chapter('c2', '二'), chapter('c3', '三')],
        scenes:   [sc('s1', 'c1', '铺垫'), sc('s2', 'c1', null), sc('s3', 'c2', '转折')],
    })
    const out = await html(ov, [0, 1], ['c1', 'c2', 'c3'])
    expect(out).toContain('data-view="narrative-structure"')
    expect(out).toContain('data-action="only-blank"')
    expect(out).toContain('aria-pressed="false"')
    expect(out).toContain('只看未填')

    const bar = text(out)
    expect(bar).toContain('1 章2 个场景已填 1未填 1')
    expect(bar).not.toContain('这本书还没有场景')
    expect(bar).not.toContain('没有符合条件的场景')
})

it('空态在 SSR 里也能出：全书没有场景 / 筛选无结果，两种文案分开', async() => {
    const empty = await html(book({ chapters: [chapter('c1', '一')], scenes: [] }))
    expect(empty).toContain('data-empty-reason="no-scenes"')
    expect(text(empty)).toContain('这本书还没有场景')
    expect(text(empty)).not.toContain('没有符合条件的场景')

    const ov = book({ chapters: [chapter('c1', '一')], scenes: [sc('s1', 'c1', '铺垫')] })
    const none = await html(ov, [], ['c1'])
    expect(none).toContain('data-empty-reason="no-match"')
    expect(text(none)).toContain('没有符合条件的场景')
    expect(text(none)).not.toContain('这本书还没有场景')

    // 章节范围为空同样是没有符合条件的结果
    const noChapter = await html(ov, [0], [])
    expect(noChapter).toContain('data-empty-reason="no-match"')
})

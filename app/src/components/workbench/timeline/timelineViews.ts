// 时间线入口下三个视图（时间线 / 出场热度 / 叙事结构）共用的纯函数 — 视图模式与章节范围
//
// 热度图与叙事结构组件只认三个 props（overview、visibleIndices、chapterIds），不认筛选
// 条件本身。chapterIdsFor 把 store 里的卷 / 章筛选翻成「要显示哪些章」，rangeLabel 把
// 同一份范围说成人话。两个函数必须对同一组输入给出一致的答案（范围条说的就是组件
// 实际拿到的章节），所以 rangeLabel 直接拿 chapterIdsFor 的结果判断自己在说哪一种范围。
import type { TimelineOverviewDto } from '@/api/backend'

export type TimelineViewMode = 'heatmap' | 'narrative' | 'timeline'

/** 筛选的章节 ID（overview.chapters 的阅读序）：只按卷 / 章筛选推导；未选卷章时是全部章节。
 *  overview 为空（项目没打开、切书途中索引被清空）时是空集——派生值不跨项目残留 */
export function chapterIdsFor(
    overview: TimelineOverviewDto | null,
    volume: number | null,
    chapter: string | null,
): string[] {
    if (!overview) return []
    const chapters = overview.chapters

    // 只选章，或卷章都选且该章属于这一卷：只看这一章
    if (chapter != null) {
        const picked = chapters.find(c => c.id === chapter)
        if (picked && (volume == null || picked.volumeOrder === volume)) return [picked.id]
    }

    // 只选卷；或防御：选中的章不在这一卷里（store 换卷时会清掉不属于新卷的章，这里只是兜底）
    if (volume != null) return chapters.filter(c => c.volumeOrder === volume).map(c => c.id)

    return chapters.map(c => c.id)
}

/** 当前范围的人话文案：「全部章节 · 12 章」「卷一·启程 · 3 章」「第2章 渡口」。
 *  章号沿用筛选行的口径（overview.chapters 里的阅读序号，下标 + 1）；overview 为空时没有范围可说 */
export function rangeLabel(
    overview: TimelineOverviewDto | null,
    volume: number | null,
    chapter: string | null,
): string {
    if (!overview) return ''

    const ids = chapterIdsFor(overview, volume, chapter)

    // 范围恰好就是选中的那一章：说「第N章 标题」（卷章都选且匹配也是这一种）
    if (ids.length === 1 && ids[0] === chapter) {
        const picked = overview.chapters.find(c => c.id === chapter)
        if (picked) {
            const no = overview.chapters.indexOf(picked) + 1
            const title = picked.title.trim()

            return `第${no}章${title ? ` ${title}` : ''}`
        }
    }

    if (volume != null) {
        const name = overview.volumes.find(v => v.order === volume)?.name.trim() || `卷${volume}`

        return `${name} · ${ids.length} 章`
    }

    return `全部章节 · ${ids.length} 章`
}

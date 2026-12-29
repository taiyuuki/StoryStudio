// 全书审稿工作台 — 数据与视图状态
//
// 契约版：筛选 / 排序 / 关键词 / 游标与基础加载已实现；加载编排（会话纪元、
// 请求序号、过期标记、重拉后的游标保持、换书重置）由 feat/review-bridge 补齐。
// 业务判断（统计、归属、规则名与建议）全部来自后端 ReviewOverview，这里只决定
// 「看哪些、按什么顺序、选中哪一条」。
import { defineStore } from 'pinia'
import { computed, ref, shallowRef } from 'vue'
import { useWorkspaceStore } from './workspace'
import type { ReviewIssueDto, ReviewOverviewDto, ReviewSeverity } from '@/api/backend'
import { api } from '@/api/backend'

export type ReviewSort = 'reading' | 'severity'

const SEVERITY_RANK: Record<ReviewSeverity, number> = {
    error:   0,
    warning: 1,
    hint:    2,
    info:    3,
}

export const useReviewStore = defineStore('review', () => {
    const workspace = useWorkspaceStore()

    // ── 数据 ────────────────────────────────────────────────
    const overview = shallowRef<ReviewOverviewDto | null>(null)

    /** 首次加载或重拉进行中 */
    const loading = ref(false)

    /** 加载失败信息（空 = 正常）；失败时旧 overview 保留可见 */
    const error = ref('')

    /** 数据过期：compileResult 已变化但尚未重拉完成，或最近一次重拉失败 */
    const stale = ref(false)

    // ── 筛选（关掉工作台再开保留；换书 / 同路径重开重置） ─────
    /** 空 = 全部 */
    const severities = ref<ReviewSeverity[]>([])

    /** 卷序号（0 = 未分卷） */
    const volumes = ref<number[]>([])

    /** 章节 ID */
    const chapters = ref<string[]>([])

    /** 规则类型键（与 ReviewRuleDto.id 对应） */
    const rules = ref<string[]>([])

    /** 只看无法归属章节的问题（on 时清空 chapters） */
    const unattributed = ref(false)

    /** 关键词：不区分大小写，匹配 message / code / ruleName / entityName / 相关场景与章节标题 */
    const keyword = ref('')

    const sort = ref<ReviewSort>('reading')

    // ── 游标 ────────────────────────────────────────────────
    /** 当前选中的问题（连续修订位置） */
    const currentKey = ref<string | null>(null)

    /** 列表首个可见问题的 key（回到工作台时恢复浏览位置） */
    const scrollAnchorKey = ref<string | null>(null)

    // ── 派生 ────────────────────────────────────────────────
    const chapterTitles = computed(() =>
        new Map((overview.value?.chapters ?? []).map(c => [c.id, c.title])))

    const chapterVolumes = computed(() =>
        new Map((overview.value?.chapters ?? []).map(c => [c.id, c.volumeOrder])))

    /** 过滤 + 排序后的清单 */
    const visible = computed<ReviewIssueDto[]>(() => {
        const kw = keyword.value.trim().toLowerCase()
        const titles = chapterTitles.value

        return (overview.value?.issues ?? []).filter(issue => {
            if (severities.value.length && !severities.value.includes(issue.severity)) return false
            if (unattributed.value) {
                if (issue.chapterIds.length) return false
            }
            else if (chapters.value.length && !issue.chapterIds.some(id => chapters.value.includes(id))) {
                return false
            }
            if (volumes.value.length) {
                const hit = issue.chapterIds.some(id => volumes.value.includes(chapterVolumes.value.get(id) ?? 0))

                if (!hit) return false
            }
            if (rules.value.length && !rules.value.includes(issue.ruleKey)) return false
            if (kw) {
                const haystack = [
                    issue.message,
                    issue.code,
                    issue.ruleName,
                    issue.entityName ?? '',
                    ...issue.scenes.map(s => s.title ?? ''),
                    ...issue.chapterIds.map(id => titles.get(id) ?? ''),
                ].join('\n').toLowerCase()

                if (!haystack.includes(kw)) return false
            }

            return true
        }).sort((a, b) => sort.value === 'severity'
            ? SEVERITY_RANK[a.severity] - SEVERITY_RANK[b.severity]
            : 0) // Array.prototype.sort 稳定：同级保持阅读序
    })

    /** currentKey 在 visible 中的下标；-1 = 不在 */
    const currentIndex = computed(() =>
        visible.value.findIndex(issue => issue.key === currentKey.value))

    /** 任一筛选条件非默认（关键词非空也算） */
    const hasFilter = computed(() =>
        severities.value.length > 0
        || volumes.value.length > 0
        || chapters.value.length > 0
        || rules.value.length > 0
        || unattributed.value
        || keyword.value.trim() !== '')

    // ── 加载（契约版：请求序号 + 项目绑定；纪元 / 过期标记见 feat/review-bridge） ──
    let seq = 0

    async function load(): Promise<void> {
        const root = workspace.root
        if (!root) return
        const mine = ++seq
        const previous = overview.value?.issues ?? []
        const prevIndex = (key: string | null) => previous.findIndex(issue => issue.key === key)
        const currentIndexBefore = prevIndex(currentKey.value)
        const anchorIndexBefore = prevIndex(scrollAnchorKey.value)
        loading.value = true
        try {
            const data = await api.reviewOverview(root)
            if (mine !== seq || workspace.root !== root) return
            overview.value = data
            error.value = ''
            stale.value = false

            // 已解决的问题消失后保持连续审稿位置：key 还在就原样保留；不在了就
            // 落到同一位置的条目上（清单变短则落到末条；清空则置空）
            const keys = data.issues.map(issue => issue.key)
            const settle = (key: string | null, indexBefore: number): string | null => {
                if (!key) return key

                return keys.includes(key) ? key : keys[Math.min(Math.max(indexBefore, 0), keys.length - 1)] ?? null
            }
            currentKey.value = settle(currentKey.value, currentIndexBefore)
            scrollAnchorKey.value = settle(scrollAnchorKey.value, anchorIndexBefore)
        }
        catch(err) {
            if (mine !== seq || workspace.root !== root) return
            error.value = (err as Error).message
        }
        finally {
            if (mine === seq) loading.value = false
        }
    }

    /** 手动重新检查：先走工作台现有编译（诊断面板 / 时间线同步刷新），再拉总览 */
    async function refresh(): Promise<void> {
        await workspace.runCompile()
        await load()
    }

    // ── 筛选动作 ────────────────────────────────────────────
    function resetFilters(): void {
        severities.value = []
        volumes.value = []
        chapters.value = []
        rules.value = []
        unattributed.value = false
        keyword.value = ''
    }

    function toggleSeverity(severity: ReviewSeverity): void {
        severities.value = severities.value.includes(severity)
            ? severities.value.filter(s => s !== severity)
            : [...severities.value, severity]
    }

    function toggleVolume(order: number): void {
        volumes.value = volumes.value.includes(order)
            ? volumes.value.filter(v => v !== order)
            : [...volumes.value, order]
    }

    function setChapters(ids: string[]): void {
        chapters.value = [...new Set(ids)]
        if (chapters.value.length) unattributed.value = false
    }

    function toggleRule(id: string): void {
        rules.value = rules.value.includes(id)
            ? rules.value.filter(r => r !== id)
            : [...rules.value, id]
    }

    function setUnattributedOnly(on: boolean): void {
        unattributed.value = on
        if (on) chapters.value = []
    }

    function setKeyword(kw: string): void {
        keyword.value = kw
    }

    function setSort(next: ReviewSort): void {
        sort.value = next
    }

    // ── 游标动作 ────────────────────────────────────────────
    function select(key: string | null): void {
        currentKey.value = key
    }

    /** 在 visible 内移到下一条；已到末尾返回 false 且不动 */
    function next(): boolean {
        const list = visible.value
        const index = currentIndex.value
        if (index < 0 || index + 1 >= list.length) return false
        currentKey.value = list[index + 1].key

        return true
    }

    /** 在 visible 内移到上一条；已在第一条返回 false 且不动 */
    function prev(): boolean {
        const list = visible.value
        const index = currentIndex.value
        if (index <= 0) return false
        currentKey.value = list[index - 1].key

        return true
    }

    function setScrollAnchor(key: string | null): void {
        scrollAnchorKey.value = key
    }

    /** 导出前检查入口：只看错误与警告，清掉其余筛选 */
    function focusErrorsAndWarnings(): void {
        resetFilters()
        severities.value = ['error', 'warning']
    }

    return {
        overview,
        loading,
        error,
        stale,
        severities,
        volumes,
        chapters,
        rules,
        unattributed,
        keyword,
        sort,
        currentKey,
        scrollAnchorKey,
        visible,
        currentIndex,
        hasFilter,
        load,
        refresh,
        resetFilters,
        toggleSeverity,
        toggleVolume,
        setChapters,
        toggleRule,
        setUnattributedOnly,
        setKeyword,
        setSort,
        select,
        next,
        prev,
        setScrollAnchor,
        focusErrorsAndWarnings,
    }
})

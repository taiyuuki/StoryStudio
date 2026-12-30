// 全书审稿工作台 — 数据与视图状态
//
// 业务判断（统计、归属、规则名与建议）全部来自后端 ReviewOverview，这里只决定
// 「看哪些、按什么顺序、选中哪一条、什么时候拉」。加载编排与不变量沿用
// stores/threadBoard.ts / stores/timeline.ts 的同一套成熟写法，三重守卫各防一类竞态：
// - 请求序号 seq：防同一会话内的逆序回执（防抖补拉、手动重试、refresh 的编译
//   兜底拉取并发时），只有最新一次请求的回执才作数；
// - 会话纪元 epoch：防换书与同路径重开（openRoot 提交 / closeProject）——root
//   字符串相同也拦不住，只有会话号知道这已是新会话；旧会话在途的回执一律作废；
// - 发起时的 root：防御性冗余（root 直改不经 openRoot 的调用方）；
// - 编译指纹（发起时的 compileResult 引用）：防「回执早于修改」——在途回执
//   落地时编译结果已换成新的一代，这份数据是旧编译的产物，不得清掉过期标记。
//
// 游标保持（已解决条目消失后接着审下一条）的位置记录与守卫同拍：回执通过守卫、
// 替换总览之前才记下当前条与锚点在当时可见清单里的下标——发起时就记，回执延迟
// 期间的选中 / 筛选 / 排序 / 滚动会被旧位置覆盖（等待期间选中的新条被解决后
// 跳回旧条、详情空白）。
//
// 触发面（与诊断面板 / 时间线共用同一份 workspace.compileResult，同一拍一起失效）：
// - 打开工作台：由关变开且（没有数据或已过期）→ 立即拉；关着从不后台拉；
// - compileResult 一变（正文保存重检、换书后首编）：旧总览立即标过期（sync），
//   开着防抖 300ms 重拉，关着保持 stale 等下次打开；
// - 会话切换：数据、错误、过期标记、筛选与游标全部重置（筛选跟书走，跨书
//   残留会拿上一本的章节 ID 过滤新书），工作台开着就重新拉。
// stale 的语义：编译结果已变化还没重拉完成，或最近一次重拉失败。失败保留旧
// 总览但绝不静默——界面给出「更新失败」并可重试。
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { useUiStore } from './ui'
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
    const ui = useUiStore()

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

    // ── 加载编排（请求序号 + 会话纪元 + 发起时 root + 编译指纹，见文件头） ──
    let seq = 0

    async function load(): Promise<void> {
        const project = workspace.root
        if (!project) return
        const request = ++seq
        const sessionAtCall = epoch
        const compileAtCall = workspace.compileResult

        // 回执仍然属于发起时的项目、会话，且没有被更新的请求取代，才作数
        const current = () =>
            workspace.root === project && sessionAtCall === epoch && request === seq

        // 这次请求读的是哪一次编译的产物：回执到达时编译结果已换（正文保存重检），
        // 说明数据是旧一代算的，不能拿它清掉过期标记——哪怕工作台关着
        const freshCompile = () => workspace.compileResult === compileAtCall

        // 真正发起加载，挂着的防抖重拉就没有存在意义了：这次读的就是当前一代
        // （refresh 的场景：runCompile 成功 → watcher 已排一次防抖重拉，这里的
        // 请求顶到最新序号并清掉防抖，回执只落地一次，不闪两次 loading）
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }

        loading.value = true
        try {
            const data = await api.reviewOverview(project)
            if (!current()) return

            // 游标恢复按「可见清单」（已应用筛选与排序）的下标走：在守卫放行后、
            // 替换总览前记录——此刻 visible 还是旧总览 + 最新的筛选与排序，
            // currentKey / scrollAnchorKey 是用户等待期间的最新值，按这一拍记下
            // 两者的下标，替换总览后在「新数据的可见清单」里恢复。发起时就记下
            // 会用回执延迟期间的旧位置恢复（等待期间改选的条目被解决后跳回旧条、
            // 等待期间才选中的落到 -1 详情空白）；按全量清单下标恢复则在筛选后
            // 错位（全量下标可能对应被筛掉的条目）
            const currentIndexBefore = visible.value.findIndex(issue => issue.key === currentKey.value)
            const anchorIndexBefore = visible.value.findIndex(issue => issue.key === scrollAnchorKey.value)

            overview.value = data
            error.value = ''
            stale.value = !freshCompile()

            // 已解决的问题消失后保持连续审稿位置（按可见清单恢复）：key 仍在
            // 可见清单就原样保留（用户等待期间的最新意图优先）；不在且记录时
            // 可见（下标 ≥ 0）就落到新可见清单的同一位置（变短落末条、清空置
            // null）；记录时就不可见（被筛掉 / 不是可见行）且新可见清单里也没
            // 有，保持原值不乱跳
            const settled = (key: string | null, indexBefore: number): string | null => {
                if (!key) return key
                const list = visible.value
                if (list.some(issue => issue.key === key)) return key
                if (indexBefore < 0) return key

                return list[Math.min(indexBefore, list.length - 1)]?.key ?? null
            }
            currentKey.value = settled(currentKey.value, currentIndexBefore)
            scrollAnchorKey.value = settled(scrollAnchorKey.value, anchorIndexBefore)
        }
        catch(err) {

            // 失败保留旧数据，但绝不能静默：标过期 + 记原因，界面给出「更新失败」
            // 与重试。不自动再发——重试只在用户点重试、编译再变、重开工作台时发生
            if (!current()) return
            error.value = (err as Error).message
            stale.value = true
        }
        finally {
            if (current()) loading.value = false
        }
    }

    let reloadTimer: ReturnType<typeof setTimeout> | null = null

    function scheduleReload(): void {
        if (reloadTimer) clearTimeout(reloadTimer)
        reloadTimer = setTimeout(() => {
            reloadTimer = null
            if (!ui.reviewOpen) return // 关着不自动重拉：重开时 open watcher 见过期立即拉
            if (!stale.value) return // 已有请求把当前一代拉回来了：这次意图已达成

            // 在途请求不重复发：等它落地（成功清过期 / 失败保留过期），
            // 落地后仍过期就再等一个防抖窗口补拉
            if (loading.value) {
                scheduleReload()

                return
            }
            void load()
        }, 300)
    }

    // 会话纪元：项目一变或 workspace 的会话一变（openRoot 提交 / closeProject）都
    // 同步 +1，上一会话的在途回执一律作废。起作用的是会话号：同路径重开时 root
    // 不变（GitPanel 恢复存档、首页再次打开同一本书），只有会话号知道这已是新会话。
    // root 一并盯上是防御性的冗余——store 里 root 每次变化都先走 nextSession，
    // 但直接改 root 的调用方（测试、将来的新入口）不该因此漏掉作废
    let epoch = 0
    watch(
        [() => workspace.root, () => workspace.sessionVersion],
        () => { epoch++ },
        { flush: 'sync' },
    )

    // 编译结果一变，旧总览立即失效（sync flush，不给「开着时从不标过期」留窗口）；
    // 开着防抖重拉，关着保持 stale 等下次打开。compileResult 是 shallowRef，引用
    // 变化即一次新编译回执（诊断面板 / 时间线同一份，三处同一拍一起失效）。
    // 换书 / 关项目时它先被置 null 触发本 watcher，随后被下面的会话重置接住，
    // 最终状态由新会话决定——这里不必区分
    watch(() => workspace.compileResult, () => {
        if (!workspace.root) return
        stale.value = true
        if (ui.reviewOpen) scheduleReload()
    }, { flush: 'sync' })

    // 打开工作台：没有数据或已过期 → 立即拉取（过期含刷新失败：重开必须重试）。
    // immediate：store 创建时开关已开着（防御）也不漏首拉
    watch(() => ui.reviewOpen, open => {
        if (!open) return
        if (!workspace.root) return

        // 在途请求不重复发；但「开着 + 在途 + 过期」的回执可能早于更新的编译，
        // 落地后仍然过期——排一次防抖补拉把不变量接住：到点时不再过期就什么都不
        // 做，仍过期就补拉，仍在途就继续等
        if (loading.value) {
            scheduleReload()

            return
        }
        if (!overview.value || stale.value) void load()
    }, { immediate: true })

    // 切换会话：换了项目，或同一项目重开（恢复存档后磁盘内容可能已不同）——数据、
    // 错误、过期标记、筛选与游标全部重置（筛选跟书走；游标指向的 key 属于旧书），
    // 工作台开着就重新加载；在途回执由纪元守卫作废——旧会话 / 旧书的结果不能
    // 覆盖新书。loading 一并复位：旧会话在途回执落地时纪元守卫已不放行，
    // 不复位会卡住新会话的「在途不重复发」判断
    watch([() => workspace.root, () => workspace.sessionVersion], ([root]) => {
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }
        overview.value = null
        loading.value = false
        error.value = ''
        stale.value = false
        resetFilters()
        sort.value = 'reading'
        currentKey.value = null
        scrollAnchorKey.value = null
        if (root && ui.reviewOpen) void load()
    })

    /** 手动重新检查：先走工作台现有编译（诊断面板 / 时间线同步刷新），再拉总览。
     *  runCompile 成功本身会经上面的 watcher 排一次防抖重拉——load() 发起时清掉
     *  挂着的防抖并顶到最新序号，回执只落地一次，界面不闪两次 loading */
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

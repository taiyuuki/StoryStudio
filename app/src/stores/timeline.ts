// 全书故事时间线 — 只读派生视图的前端编排
//
// 所有时间语义（排序 / 分组 / 步进 / 跨度文案）都镜像 Rust 核心给出的
// ordinal / days 整数结果，前端绝不解析历法文本、绝不自行排序。
// 时间问题集合只跟随 workspace.compileResult（规则关闭与单条忽略已在
// 编译结果里生效），时间线与诊断面板的结论天然一致。
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import type {
    DiagDto,
    StoryGroupDto,
    TimePrecision,
    TimeRangeDto,
    TimeStepDto,
    TimelineOverviewDto,
    TimelineSceneDto,
} from '@/api/backend'
import { api } from '@/api/backend'

export type TimelineOrder = 'reading' | 'story'
export type TimelineTimeState = 'any' | 'dated' | 'unplaced' | 'unset'

/** 筛选条件（语义与 Rust TimelineFilter::matches 一致；时间范围是前端独占项） */
export interface TimelineFilterState {
    volume:                 number | null
    chapter:                string | null
    character:              string | null
    characterConfirmedOnly: boolean
    pov:                    string | null
    timeFrom:               number | null
    timeTo:                 number | null
    timeState:              TimelineTimeState
    issuesOnly:             boolean
    keyword:                string
}

/** 虚拟列表的扁平行：分组标题 / 章节标题 / 事件卡片 */
export type TimelineRow
    = | { kind: 'card'; key: string; scene: TimelineSceneDto; step: TimeStepDto | null }
        | { kind: 'chapter'; key: string; chapterId: string; no: number; title: string; volumeName: string | null }
        | { kind: 'group'; key: string; group: StoryGroupDto; scenes: TimelineSceneDto[]; gapDays: number | null; gapExact: boolean }

/** 跨度文案 — timeline::format_span 的镜像（30 天进位月、360 天进位年，四舍五入） */
export function formatSpan(days: number): string {
    const abs = Math.abs(days)
    if (abs >= 360) return `约 ${Math.round(abs / 360)} 年`
    if (abs >= 30) return `约 ${Math.round(abs / 30)} 个月`

    return `${abs} 天`
}

/** 跨度下限文案 — timeline::format_span_lower 的镜像：向下取整，「至少」必须成立
 *  （59 天是「至少 1 个月」；满一年按 365 天算） */
export function formatSpanLower(days: number): string {
    const abs = Math.abs(days)
    if (abs >= 365) return `${Math.floor(abs / 365)} 年`
    if (abs >= 30) return `${Math.floor(abs / 30)} 个月`

    return `${abs} 天`
}

/** 间隔怎么说 — timeline::gap_label 的镜像：精确值照实说，只能确定下限的说「至少」 */
export function gapLabel(days: number, exact: boolean): string {
    return exact ? formatSpan(days) : `至少 ${formatSpanLower(days)}`
}

/** 同一级上的两个时间 — timeline::shared_time_label 的镜像：到日是同一时间，
 *  只到月 / 年只能说同月 / 同年 */
export function sharedTimeLabel(precision: TimePrecision | null): string {
    if (precision === 'year') return '同年'
    if (precision === 'month') return '同月'

    return '同一时间'
}

/** 同一组里的场景是什么关系 — timeline::same_time_phrase 的镜像 */
export function sameTimePhrase(precision: TimePrecision): string {
    if (precision === 'year') return '发生在同年'
    if (precision === 'month') return '发生在同月'

    return '同时发生'
}

/** 精度由细到粗（TimePrecisionInfo::coarser 的镜像）：取较粗的一端作共同精度 */
const PRECISION_RANK: Record<TimePrecision, number> = { none: 0, day: 1, month: 2, year: 3 }

/** 步进比较的输入形态（SceneEntry 的 time + flashback 子集） */
export interface StepInputLike {
    id:        string
    range:     TimeRangeDto | null
    precision: TimePrecision
    flashback: boolean
}

/** 阅读序时间步 — Rust classify_step 的镜像，只许用核心层给出的范围（日序号）做整数比较。
 *  没有范围 → unknown（且不改变参照）；首个可比 → first；范围完全重合 → same；
 *  完全分开才是 forward / backward；其余重叠 → undetermined（先后未定）。 */
export function timelineStep(prev: StepInputLike | null, cur: StepInputLike, largeJumpDays: number): TimeStepDto {
    const rest = { days: null, exact: false, large: false, narrative: false, precision: null }
    if (!cur.range) return { kind: 'unknown', prev: prev?.id ?? null, ...rest }
    if (!prev) return { kind: 'first', prev: null, ...rest }
    if (!prev.range) return { kind: 'unknown', prev: prev.id, ...rest }

    const coarser = PRECISION_RANK[cur.precision] >= PRECISION_RANK[prev.precision] ? cur.precision : prev.precision
    const sameSpan = cur.range.start === prev.range.start && cur.range.end === prev.range.end
    if (sameSpan) {
        return {
            kind:       'same',
            prev:       prev.id,
            days:       0,
            exact:      cur.range.start === cur.range.end,
            large:      false,
            narrative:  false,
            precision:  coarser,
        }
    }

    // 两端都到日，间隔才是精确值；有一端只到月 / 年，只能说「至少」
    const exact = cur.range.start === cur.range.end && prev.range.start === prev.range.end
    if (cur.range.end < prev.range.start) {
        const gap = prev.range.start - cur.range.end

        // 回退落在倒叙 / 插叙场景上，或离开一段倒叙回到主线：都是叙事结构提示
        return {
            kind:      'backward',
            prev:      prev.id,
            days:      -gap,
            exact,
            large:     gap >= largeJumpDays,
            narrative: cur.flashback || prev.flashback,
            precision: null,
        }
    }
    if (cur.range.start > prev.range.end) {
        const gap = cur.range.start - prev.range.end

        return { kind: 'forward', prev: prev.id, days: gap, exact, large: gap >= largeJumpDays, narrative: false, precision: null }
    }

    return { kind: 'undetermined', prev: prev.id, ...rest, precision: coarser }
}

/** 时间范围筛选所选端点的范围（只到年 / 月的端点自己也是一个范围） */
export interface TimeRangeBounds {
    from: TimeRangeDto | null
    to:   TimeRangeDto | null
}

/** 筛选语义 — TimelineFilter::matches 的镜像（timeFrom / timeTo 是前端独占范围） */
export function timelineFilterMatches(
    scene: TimelineSceneDto,
    f: TimelineFilterState,
    chapterVolume: (chapterId: string) => number,
    withIssues: ReadonlySet<string>,
    bounds?: TimeRangeBounds,
): boolean {
    if (f.volume != null && chapterVolume(scene.chapterId) !== f.volume) return false
    if (f.chapter != null && scene.chapterId !== f.chapter) return false
    if (f.character != null) {

        // 「涉及」= POV 或 appears / mentioned / referenced 任一命中；「仅确认出场」= 只看 appears
        const confirmed = scene.appears.includes(f.character)
        const involved = confirmed
            || scene.pov === f.character
            || scene.mentioned.includes(f.character)
            || scene.referenced.includes(f.character)
        if (!(f.characterConfirmedOnly ? confirmed : involved)) return false
    }
    if (f.pov != null && scene.pov !== f.pov) return false
    const stateOk = f.timeState === 'any'
        || f.timeState === 'dated' && scene.time.ordinal != null
        || f.timeState === 'unplaced' && scene.time.kind === 'fuzzy'
        || f.timeState === 'unset' && (scene.time.kind === 'unset' || scene.time.kind === 'gapOnly')
    if (!stateOk) return false
    if (f.timeFrom != null || f.timeTo != null) {

        // 设了范围时无法比较的场景不命中。可比的场景按「覆盖的范围与筛选窗口相交」判断：
        // 只到年 / 月的时间是一个范围，不能只拿它的起点去比（「2025 年」该落在
        // 以「2025 年 3 月」开头的窗口里）
        if (!scene.time.range) return false
        if (bounds?.from) {
            if (scene.time.range.end < bounds.from.start) return false
        }
        else if (f.timeFrom != null && scene.time.ordinal != null && scene.time.ordinal < f.timeFrom) return false
        if (bounds?.to) {
            if (scene.time.range.start > bounds.to.end) return false
        }
        else if (f.timeTo != null && scene.time.ordinal != null && scene.time.ordinal > f.timeTo) return false
    }
    if (f.issuesOnly && !withIssues.has(scene.id)) return false
    const kw = f.keyword.trim().toLowerCase()
    if (kw) {

        // 关键词对标题 + 摘要 + ID 做不区分大小写的子串匹配
        const hay = `${scene.title ?? ''} ${scene.summary ?? ''} ${scene.id}`.toLowerCase()
        if (!hay.includes(kw)) return false
    }

    return true
}

/** 按命中集合裁剪故事顺序分组 — restrict_story_groups 的镜像：
 *  保持组序与组内顺序、丢掉空组，间隔按裁剪后相邻的时间组重算 */
export function restrictStoryGroups(
    groups: StoryGroupDto[],
    keep: ReadonlySet<number>,
): StoryGroupDto[] {
    const kept: StoryGroupDto[] = []
    for (const g of groups) {
        const scenes = g.scenes.filter(i => keep.has(i))
        if (scenes.length === 0) continue
        kept.push({ ...g, scenes, gapDays: null, gapExact: false })
    }
    for (let i = 1; i < kept.length; i++) {
        const prev = kept[i - 1].time
        const cur = kept[i].time
        kept[i].gapDays = null
        kept[i].gapExact = false

        // 两组范围完全分开才有确定的间隔；重叠说明先后未定（「2025 年」之后是它年内的一天）
        if (prev && cur && cur.range.start > prev.range.end) {
            kept[i].gapDays = cur.range.start - prev.range.end
            kept[i].gapExact = cur.range.start === cur.range.end && prev.range.start === prev.range.end
        }
    }

    return kept
}

export const useTimelineStore = defineStore('timeline', () => {
    const workspace = useWorkspaceStore()
    const ui = useUiStore()

    // ── 数据与视图状态 ──────────────────────────────────────
    const overview = shallowRef<TimelineOverviewDto | null>(null)
    const loading = ref(false)
    const error = ref('')

    /** 数据过期（索引变了还没重拉，或最近一次重拉失败）：开着就防抖重拉，
     *  关着等重开或下次变化；界面据此显示「正在更新…」与过期横幅 */
    const stale = ref(false)

    const order = ref<TimelineOrder>('story')
    const selectedId = ref<string | null>(null)
    const scrollTops = ref<Record<TimelineOrder, number>>({ story: 0, reading: 0 })

    // ── 筛选条件（全部可组合） ──────────────────────────────
    const volume = ref<number | null>(null)
    const chapter = ref<string | null>(null)
    const character = ref<string | null>(null)
    const characterConfirmedOnly = ref(false)
    const pov = ref<string | null>(null)
    const timeFrom = ref<number | null>(null)
    const timeTo = ref<number | null>(null)
    const timeState = ref<TimelineTimeState>('any')
    const issuesOnly = ref(false)
    const keyword = ref('')

    const filterState = computed<TimelineFilterState>(() => ({
        volume:                 volume.value,
        chapter:                chapter.value,
        character:              character.value,
        characterConfirmedOnly: characterConfirmedOnly.value,
        pov:                    pov.value,
        timeFrom:               timeFrom.value,
        timeTo:                 timeTo.value,
        timeState:              timeState.value,
        issuesOnly:             issuesOnly.value,
        keyword:                keyword.value,
    }))

    /** 是否有任何筛选在生效（清空按钮与空态判断用） */
    const hasActiveFilters = computed(() =>
        volume.value != null
        || chapter.value != null
        || character.value != null
        || character.value != null && characterConfirmedOnly.value
        || pov.value != null
        || timeFrom.value != null
        || timeTo.value != null
        || timeState.value !== 'any'
        || issuesOnly.value
        || keyword.value.trim() !== '')

    /** 清空筛选；顺序与选中保持不动 */
    function clearFilters(): void {
        volume.value = null
        chapter.value = null
        character.value = null
        characterConfirmedOnly.value = false
        pov.value = null
        timeFrom.value = null
        timeTo.value = null
        timeState.value = 'any'
        issuesOnly.value = false
        keyword.value = ''
    }

    /** 新索引生效（一次成功加载落地）时对齐筛选：只清「能证实失效」的选择。
     *  证实依据只有新 overview 自己——章 ID 不在 chapters、卷序号不在 volumes、
     *  实体 ID 不在 entities、时间序数不在 story 的 dated 组里。这些值原本都取自
     *  下拉选项，新索引里已无处显示（下拉没有这个选项），留着只会「文案说 A、
     *  结果没有」；关键词、时间状态、仅看问题这类无法证实失效的，一律保留
     *  （含恰好零命中，那是筛选语义，不是筛选失效）。 */
    function reconcileFilters(ov: TimelineOverviewDto): void {
        const chapterIds = new Set(ov.chapters.map(c => c.id))
        const volumeOrders = new Set(ov.volumes.map(v => v.order))
        const entityIds = new Set(ov.entities.map(e => e.id))
        const timeOrdinals = new Set(ov.story.flatMap(g => g.kind === 'dated' && g.time ? [g.time.ordinal] : []))

        // 章先清：卷的合法性不受章影响，卷章冲突分支只在两者都合法时才走。
        // 卷以 volumes 为准——那是卷下拉的数据源（outline.toml 声明的全部卷，
        // 允许还没放章节的空卷），按 chapters 判断会把合法的空卷选择误清
        if (chapter.value != null && !chapterIds.has(chapter.value)) chapter.value = null
        if (volume.value != null && !volumeOrders.has(volume.value)) volume.value = null

        // 卷章都还合法但章已换卷：保章清卷——章是更窄的那条意图且仍存在（保住它，
        // 下拉 / 范围 / 结果都能落在它身上）；反过来保卷清章会让仍有效的章选择凭空消失
        if (volume.value != null && chapter.value != null) {
            const picked = ov.chapters.find(c => c.id === chapter.value)
            if (picked && picked.volumeOrder !== volume.value) volume.value = null
        }

        if (character.value != null && !entityIds.has(character.value)) character.value = null
        if (pov.value != null && !entityIds.has(pov.value)) pov.value = null
        if (timeFrom.value != null && !timeOrdinals.has(timeFrom.value)) timeFrom.value = null
        if (timeTo.value != null && !timeOrdinals.has(timeTo.value)) timeTo.value = null
    }

    // ── 时间问题集合（只来自编译结果，前端绝不自行判断某问题是否算数） ──
    /** timeRelated 诊断按 scenes 归到各场景；ok === false（解析失败）为空集合 */
    const issuesByScene = computed<Map<string, DiagDto[]>>(() => {
        const map = new Map<string, DiagDto[]>()
        const result = workspace.compileResult
        if (!result?.ok) return map
        for (const d of result.diagnostics) {
            if (!d.timeRelated) continue
            for (const id of d.scenes ?? []) {
                const list = map.get(id)
                if (list) list.push(d)
                else map.set(id, [d])
            }
        }

        return map
    })
    const scenesWithIssues = computed(() => new Set(issuesByScene.value.keys()))

    /** 一致性检查未完成（尚未编译完 / 解析失败）：界面上提示时间问题暂不可用 */
    const issuesUnavailable = computed(() =>
        workspace.root !== '' && workspace.compileResult?.ok !== true)

    // ── 加载（序号 + 会话纪元 + 索引版本三重守卫，迟到的回执不覆盖新状态） ────
    let seq = 0

    // 会话纪元：项目一变或 workspace 的会话一变（openRoot 提交 / closeProject）都同步 +1，
    // 上一会话的在途回执一律作废。起作用的是会话号：同路径重开时 root 不变（GitPanel
    // 恢复存档、首页再次打开同一本书），只有会话号知道这已是新会话。root 一并盯上是
    // 防御性的冗余——store 里 root 每次变化都先走 nextSession，但直接改 root 的调用方
    // （测试、将来的新入口）不该因此漏掉作废
    let epoch = 0
    watch(
        [() => workspace.root, () => workspace.sessionVersion],
        () => { epoch++ },
        { flush: 'sync' },
    )

    // 打开周期：时间线每次由关变开 +1。enterScene 发起时记下周期，回执到达时周期
    // 已变 = 用户关掉又重新打开过——迟到的跳转成功不得关掉这个新打开的时间线
    // （会话纪元拦不住这种：项目没变，只是开关了一圈）。同步 flush：enterScene
    // 可能在开关赋值之后立刻发起，计数必须赶在它取值之前落地
    let openCycle = 0
    watch(() => ui.timelineOpen, open => {
        if (open) openCycle++
    }, { flush: 'sync' })

    async function load(): Promise<void> {
        const project = workspace.root
        if (!project) return
        const request = ++seq
        const sessionAtCall = epoch

        // 回执仍然属于发起时的项目、会话，且没有被更新的请求取代，才作数
        const current = () =>
            workspace.root === project && sessionAtCall === epoch && request === seq

        // 这次请求读的是第几版索引：回执到达时索引已经变过，说明数据是修改之前算的，
        // 不能拿它清掉过期标记——哪怕视图关着、没有更新的请求接手
        const version = workspace.indexVersion

        // 真正发起加载，挂着的防抖重拉就没有存在意义了：这次读的就是当前版本
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }

        loading.value = true
        error.value = ''
        try {
            const data = await api.timelineOverview(project)
            if (!current()) return
            overview.value = data
            stale.value = workspace.indexVersion !== version
            reconcileFilters(data) // 新索引生效：清掉失效的筛选（合法筛选原样保留）
        }
        catch(err) {

            // 失败保留旧数据，但绝不能静默：标过期 + 记原因，界面给出横幅与重试。
            // 不自动再发——重试只在用户点重试、索引再变、重开视图时发生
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
            if (!ui.timelineOpen) return // 关着不自动重拉：重开时 open watcher 见过期立即拉
            if (!stale.value) return // 已有请求把当前版本拉回来了：这次意图已达成

            // 在途请求不重复发：等它落地（成功清过期 / 失败保留过期），
            // 落地后仍过期就再等一个防抖窗口补拉
            if (loading.value) {
                scheduleReload()

                return
            }
            void load()
        }, 150)
    }

    // 视图打开：没有数据或已过期 → 立即拉取（过期含刷新失败：重开必须重试）
    watch(() => ui.timelineOpen, open => {
        if (!open || !workspace.root) return

        // 在途请求不重复发；但「开着 + 在途 + 过期」的回执可能早于更新的修改，落地后
        // 仍然过期——裸 return 会把这个状态永久留在界面上（无提示也无横幅）。排一次
        // 防抖补拉把不变量接住：到点时不再过期就什么都不做，仍过期就补拉，仍在途就继续等
        if (loading.value) {
            scheduleReload()

            return
        }
        if (!overview.value || stale.value) void load()
    })

    // 索引变化：旧数据立即失效——开着关着都立刻标过期（同步 flush，不给「开着时
    // 从不标过期」留窗口）；开着再防抖重拉（重拉中旧内容保留不闪空），关着等重开
    watch(() => workspace.indexVersion, () => {
        if (!workspace.root) return
        stale.value = true
        if (ui.timelineOpen) scheduleReload()
    }, { flush: 'sync' })

    // 切换会话：换了项目，或同一项目重开（恢复存档后磁盘内容可能已不同）——数据、
    // 筛选、选中与滚动记忆清空，视图开着就重新加载；在途回执由纪元守卫作废
    watch([() => workspace.root, () => workspace.sessionVersion], ([root]) => {
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }
        overview.value = null
        loading.value = false
        error.value = ''
        stale.value = false
        selectedId.value = null
        clearFilters()
        scrollTops.value = { story: 0, reading: 0 }
        if (root && ui.timelineOpen) void load()
    })

    // ── 派生：筛选命中 → 可见的阅读序下标 ────────────────────
    const visibleIndices = computed<number[]>(() => {
        const ov = overview.value
        if (!ov) return []
        const volOf = new Map(ov.chapters.map(c => [c.id, c.volumeOrder]))
        const f = filterState.value
        const issues = scenesWithIssues.value

        // 时间范围所选端点的范围：只到年 / 月的端点自己也是一个范围
        const rangeOf = (ordinal: number | null) =>
            timeOptions.value.find(o => o.ordinal === ordinal)?.range ?? null
        const bounds = { from: rangeOf(f.timeFrom), to: rangeOf(f.timeTo) }
        const out: number[] = []
        for (const s of ov.scenes) {
            if (timelineFilterMatches(s, f, id => volOf.get(id) ?? 0, issues, bounds)) out.push(s.readingIndex)
        }

        return out
    })

    // ── 派生：虚拟列表行 ────────────────────────────────────
    // 故事顺序：overview.story 裁剪到可见集合（组序与组内顺序不变、空组丢弃、
    // gapDays 重算），每组一个分组标题行 + 若干卡片行
    const storyRows = computed<TimelineRow[]>(() => {
        const ov = overview.value
        if (!ov) return []
        const keep = new Set(visibleIndices.value)
        const groups = restrictStoryGroups(ov.story, keep)
        const out: TimelineRow[] = []
        groups.forEach((g, i) => {
            out.push({
                kind:     'group',
                key:      `g${i}`,
                group:    g,
                scenes:   g.scenes.map(idx => ov.scenes[idx]),
                gapDays:  g.gapDays,
                gapExact: g.gapExact,
            })
            for (const idx of g.scenes) {
                out.push({ kind: 'card', key: `card:${ov.scenes[idx].id}`, scene: ov.scenes[idx], step: null })
            }
        })

        return out
    })

    // 阅读顺序：章节变化处插一个章节行，卡片行内带该场景的时间步。
    // 时间步在「可见序列」上重算：筛掉的场景不参与比较，未设 / 模糊时间不改变参照
    const readingRows = computed<TimelineRow[]>(() => {
        const ov = overview.value
        if (!ov) return []
        const volName = new Map(ov.volumes.map(v => [v.order, v.name]))
        const input = (s: TimelineSceneDto) => ({
            id:        s.id,
            range:     s.time.range,
            precision: s.time.precision,
            flashback: s.flashback,
        })
        const out: TimelineRow[] = []
        let prevChapter: string | null = null
        let prev: TimelineSceneDto | null = null
        for (const idx of visibleIndices.value) {
            const s = ov.scenes[idx]
            if (s.chapterId !== prevChapter) {
                const ch = ov.chapters.find(c => c.id === s.chapterId)
                out.push({
                    kind:       'chapter',
                    key:        `ch:${s.chapterId}`,
                    chapterId:  s.chapterId,
                    no:         s.chapterNo,
                    title:      ch?.title ?? '',
                    volumeName: ch && ch.volumeOrder !== 0 ? volName.get(ch.volumeOrder) ?? null : null,
                })
                prevChapter = s.chapterId
            }
            const step = timelineStep(prev ? input(prev) : null, input(s), ov.largeJumpDays)
            out.push({ kind: 'card', key: `card:${s.id}`, scene: s, step })
            if (s.time.range) prev = s
        }

        return out
    })

    const rows = computed<TimelineRow[]>(() => order.value === 'story' ? storyRows.value : readingRows.value)

    // ── 派生：筛选选项与统计 ────────────────────────────────
    /** 时间范围下拉的选项：全部 dated 组去重后的时间，按 ordinal 升序；
     *  带上各自覆盖的范围，供范围筛选按「相交」判断 */
    const timeOptions = computed<{ ordinal: number; label: string; range: TimeRangeDto }[]>(() => {
        const ov = overview.value
        if (!ov) return []
        const seen = new Map<number, { label: string; range: TimeRangeDto }>()
        for (const g of ov.story) {
            if (g.kind !== 'dated' || !g.time) continue
            if (!seen.has(g.time.ordinal)) seen.set(g.time.ordinal, { label: g.time.label, range: g.time.range })
        }

        return [...seen.entries()]
            .map(([o, v]) => ({ ordinal: o, label: v.label, range: v.range }))
            .sort((a, b) => a.ordinal - b.ordinal)
    })

    const issueSceneCount = computed(() => scenesWithIssues.value.size)
    const issueDiagCount = computed(() => {
        let n = 0
        for (const list of issuesByScene.value.values()) n += list.length

        return n
    })
    const visibleCount = computed(() => visibleIndices.value.length)
    const totalCount = computed(() => overview.value?.scenes.length ?? 0)

    /** 卷 / 章文案「第N章 标题」用：全量章节（组件里按所选卷过滤选项） */
    const chapters = computed(() => overview.value?.chapters ?? [])
    const volumes = computed(() => overview.value?.volumes ?? [])

    // 换卷后原选的章不在这一卷里：章下拉会显示成空白，筛选却还认它——
    // 结果为空又看不出原因。换卷（或切回全部）时清掉不属于新卷的章
    watch(volume, next => {
        const picked = chapter.value
        if (picked == null) return
        const belongs = next == null
            || chapters.value.some(c => c.id === picked && c.volumeOrder === next)
        if (!belongs) chapter.value = null
    })

    /** 角色下拉选项（按显示名排序）；POV 下拉共用同一份 */
    const characters = computed(() => {
        const list = (overview.value?.entities ?? []).filter(e => e.kind === 'character')
        list.sort((a, b) => a.displayName.localeCompare(b.displayName, 'zh'))

        return list
    })

    const entityName = computed(() => {
        const map = new Map((overview.value?.entities ?? []).map(e => [e.id, e.displayName]))

        return (id: string) => map.get(id) ?? id
    })
    const entityKind = computed(() => {
        const map = new Map((overview.value?.entities ?? []).map(e => [e.id, e.kind]))

        return (id: string) => map.get(id) ?? ''
    })

    // ── 动作 ────────────────────────────────────────────────
    /** 时间线自己的选中态：不改 workspace.scene，保住编辑位置 */
    function select(id: string | null): void {
        selectedId.value = id
    }

    function setOrder(o: TimelineOrder): void {
        order.value = o
    }

    function rememberScroll(o: TimelineOrder, top: number): void {
        scrollTops.value = { ...scrollTops.value, [o]: top }
    }

    /** 从时间线回到正文：只有「本次导航成功、仍是发起时的会话（纪元未变）、
     *  且还是同一次视图打开（打开周期未变）」才关时间线——selectScene 返回明确
     *  结果，不再拿「当前场景 ID 是否等于目标」推断成败（跨书同 ID、同场景重读
     *  失败、关了又重开的迟到成功都会误判）。失败 / 被作废留在时间线（失败提示
     *  由 workspace.selectScene 自己给出） */
    async function enterScene(id: string): Promise<void> {
        const sessionAtCall = epoch
        const openAtCall = openCycle
        const result = await workspace.selectScene(id)
        if (result !== 'success') return
        if (epoch !== sessionAtCall || openCycle !== openAtCall) return
        if (!ui.timelineOpen) return
        ui.timelineOpen = false
    }

    return {
        overview,
        loading,
        error,
        stale,
        order,
        selectedId,
        scrollTops,
        volume,
        chapter,
        character,
        characterConfirmedOnly,
        pov,
        timeFrom,
        timeTo,
        timeState,
        issuesOnly,
        keyword,
        filterState,
        hasActiveFilters,
        clearFilters,
        issuesByScene,
        scenesWithIssues,
        issuesUnavailable,
        visibleIndices,
        visibleCount,
        totalCount,
        rows,
        timeOptions,
        issueSceneCount,
        issueDiagCount,
        chapters,
        volumes,
        characters,
        entityName,
        entityKind,
        load,
        select,
        setOrder,
        rememberScroll,
        enterScene,
    }
})

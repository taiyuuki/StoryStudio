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
        | { kind: 'group'; key: string; group: StoryGroupDto; scenes: TimelineSceneDto[]; gapDays: number | null }

/** 跨度文案 — timeline::format_span 的镜像（30 天进位月、360 天进位年，四舍五入） */
export function formatSpan(days: number): string {
    const abs = Math.abs(days)
    if (abs >= 360) return `约 ${Math.round(abs / 360)} 年`
    if (abs >= 30) return `约 ${Math.round(abs / 30)} 个月`

    return `${abs} 天`
}

/** 步进比较的输入形态（SceneEntry 的 time + flashback 子集） */
export interface StepInputLike {
    id:        string
    ordinal:   number | null
    days:      number | null
    flashback: boolean
}

/** 阅读序时间步 — Rust classify_step 的镜像，只许用 ordinal / days / flashback / largeJumpDays。
 *  无 ordinal → unknown（且不改变参照）；首个可比 → first；ordinal 相等 → same；
 *  否则按 ordinal 比较得 forward / backward。 */
export function timelineStep(prev: StepInputLike | null, cur: StepInputLike, largeJumpDays: number): TimeStepDto {
    if (cur.ordinal == null || cur.days == null) {
        return { kind: 'unknown', prev: prev?.id ?? null, approxDays: null, large: false, narrative: false }
    }
    if (!prev) {
        return { kind: 'first', prev: null, approxDays: null, large: false, narrative: false }
    }
    if (prev.ordinal == null || prev.days == null) {
        return { kind: 'unknown', prev: prev.id, approxDays: null, large: false, narrative: false }
    }
    const span = cur.days - prev.days
    if (cur.ordinal === prev.ordinal) {
        return { kind: 'same', prev: prev.id, approxDays: 0, large: false, narrative: false }
    }
    if (cur.ordinal < prev.ordinal) {

        // 回退落在倒叙 / 插叙场景上，或离开一段倒叙回到主线：都是叙事结构提示
        return {
            kind:       'backward',
            prev:       prev.id,
            approxDays: span,
            large:      Math.abs(span) >= largeJumpDays,
            narrative:  cur.flashback || prev.flashback,
        }
    }

    return { kind: 'forward', prev: prev.id, approxDays: span, large: span >= largeJumpDays, narrative: false }
}

/** 筛选语义 — TimelineFilter::matches 的镜像（timeFrom / timeTo 是前端独占范围） */
export function timelineFilterMatches(
    scene: TimelineSceneDto,
    f: TimelineFilterState,
    chapterVolume: (chapterId: string) => number,
    withIssues: ReadonlySet<string>,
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

        // 设了范围时无法比较的场景不命中
        if (scene.time.ordinal == null) return false
        if (f.timeFrom != null && scene.time.ordinal < f.timeFrom) return false
        if (f.timeTo != null && scene.time.ordinal > f.timeTo) return false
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
        kept.push({ ...g, scenes, gapDays: null })
    }
    for (let i = 1; i < kept.length; i++) {
        const prev = kept[i - 1]
        const cur = kept[i]
        if (prev.time && cur.time) cur.gapDays = (cur.time.days ?? 0) - (prev.time.days ?? 0)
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

    /** 数据过期（索引变了但还没重拉）：视图开着就防抖重拉，关着只标记 */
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

    // ── 加载（序号 + root 双重守卫，切书后迟到的回执丢弃） ────
    let seq = 0

    async function load(): Promise<void> {
        const project = workspace.root
        if (!project) return
        const request = ++seq
        loading.value = true
        error.value = ''
        try {
            const data = await api.timelineOverview(project)
            if (workspace.root !== project || request !== seq) return
            overview.value = data
            stale.value = false
        }
        catch(err) {

            // 失败保留旧数据，界面上给出错误与重试
            if (workspace.root !== project || request !== seq) return
            error.value = (err as Error).message
        }
        finally {
            if (workspace.root === project && request === seq) loading.value = false
        }
    }

    let reloadTimer: ReturnType<typeof setTimeout> | null = null

    function scheduleReload(): void {
        if (reloadTimer) clearTimeout(reloadTimer)
        reloadTimer = setTimeout(() => {
            reloadTimer = null
            void load()
        }, 150)
    }

    // 视图打开：没有数据或已过期 → 立即拉取
    watch(() => ui.timelineOpen, open => {
        if (!open || !workspace.root) return
        if (!overview.value || stale.value) void load()
    })

    // 索引变化：打开时防抖重拉（重拉中旧内容保留不闪空）；未打开只标过期
    watch(() => workspace.indexVersion, () => {
        if (!workspace.root) return
        if (ui.timelineOpen) scheduleReload()
        else stale.value = true
    })

    // 切书：数据、筛选、选中与滚动记忆清空；在途回执由 root 守卫丢弃
    // （同路径重开的旧回执靠「切书必经空 root」的等式破坏兜底）
    watch(() => workspace.root, root => {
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
        const out: number[] = []
        for (const s of ov.scenes) {
            if (timelineFilterMatches(s, f, id => volOf.get(id) ?? 0, issues)) out.push(s.readingIndex)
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
                kind:    'group',
                key:     `g${i}`,
                group:   g,
                scenes:  g.scenes.map(idx => ov.scenes[idx]),
                gapDays: g.gapDays,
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
            ordinal:   s.time.ordinal,
            days:      s.time.days,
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
            if (s.time.ordinal != null && s.time.days != null) prev = s
        }

        return out
    })

    const rows = computed<TimelineRow[]>(() => order.value === 'story' ? storyRows.value : readingRows.value)

    // ── 派生：筛选选项与统计 ────────────────────────────────
    /** 时间范围下拉的选项：全部 dated 组去重后的时间点，按 ordinal 升序 */
    const timeOptions = computed<{ ordinal: number; label: string }[]>(() => {
        const ov = overview.value
        if (!ov) return []
        const seen = new Map<number, string>()
        for (const g of ov.story) {
            if (g.kind !== 'dated' || !g.time) continue
            if (!seen.has(g.time.ordinal)) seen.set(g.time.ordinal, g.time.label)
        }

        return [...seen.entries()].map(([o, label]) => ({ ordinal: o, label })).sort((a, b) => a.ordinal - b.ordinal)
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

    /** 从时间线回到正文：切换成功落地才关视图；失败 / 被作废留在时间线
     *  （失败提示由 workspace.selectScene 自己给出） */
    async function enterScene(id: string): Promise<void> {
        await workspace.selectScene(id)
        if (workspace.scene?.id === id) ui.timelineOpen = false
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

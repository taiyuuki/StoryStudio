// 后端 API — invoke 封装 + 全部 DTO 类型（与 src-tauri/src/dto.rs 一一对应）
import { Channel, invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

// ============================================================================
// 类型
// ============================================================================

export interface ProfileDto {
    race:        string | null
    gender:      string | null
    occupation:  string | null
    birthYear:   number | null
    appearance:  string | null
    background:  string | null
    personality: string | null
    habits:      string | null
}

export interface GeographyDto {
    parent:   string | null
    kind:     string | null
    position: string | null
    features: string | null
    summary:  string | null
}

export interface OrgDto {
    kind:      string | null
    leader:    string | null
    territory: string | null
    ideology:  string | null
    summary:   string | null
    location:  string | null
}

export interface ItemDto {
    kind:        string | null
    grade:       string | null
    description: string | null
    abilities:   string | null
    unique:      boolean
}

export type EntityKind = 'character' | 'item' | 'location' | 'organization'

export interface EntityDto {
    id:          string
    kind:        EntityKind | string
    displayName: string
    symbol:      string | null
    aliases:     string[]

    /** 真名遮蔽中的预定真名（displayName 为正文代称）；null = 未遮蔽/已揭露 */
    secretName: string | null

    /** 真名揭露记录（如「第 7 章」） */
    nameRevealedIn: string | null
    profile:        ProfileDto | null
    geography:      GeographyDto | null
    item:           ItemDto | null
    org:            OrgDto | null
    attributes:     Record<string, string>
}

/** 关系生效边界：绝对历法（year/month/day）或场景锚（scene），二者互斥 */
export interface RelationStoryTimeDto {
    year?:  number | null
    month?: number | null
    day?:   number | null

    /** 叙事锚：场景/片段 ID（按阅读序比较） */
    scene?: string | null
}

/** 关系生效区间（null 边界 = 无界） */
export interface RelationValidityDto {
    from?:  RelationStoryTimeDto | null
    until?: RelationStoryTimeDto | null
}

export interface RelationDto {
    id:       string
    from:     string
    to:       string
    relation: string

    /** 时变窗口（add_relation/update_relation 声明；null = 全时段） */
    valid?: RelationValidityDto | null
}

export interface ThreadDto {
    id:          string
    title:       string
    description: string | null
    goal:        string | null
    priority:    string | 'main' | 'minor'

    /** 可见性范围：reader（默认，明线）| pov（暗线：回收不要求先揭示） */
    scope: 'pov' | 'reader' | null

    /** 计划埋设卷号（null = 全书长线） */
    dueVolume:  number | null
    tags:       string[]
    plantedAt:  string | null
    revealedAt: string | null
    resolvedAt: string | null
    abandoned:  boolean

    /** 知识可见性（观察者 → 状态时间线） */
    knowledge: ThreadKnowledgeDto[]
}

/** 线索可见性条目：一个观察者的知晓状态时间线 */
export interface ThreadKnowledgeDto {

    /** reader | author | omniscient | character | organization */
    observerKind: string

    /** character / organization 观察者的实体 ID（内置观察者为 null） */
    observerEntity: string | null

    /** 状态时间线（后端按场景 ID 排序，展示时按阅读顺序重排） */
    stateTimeline: { scene: string; state: string | 'known' | 'suspected' | 'unknown' }[]
}

// ── 知识断言 ────────────────────────────────────────────

/** 知识面板数据：断言列表 + 可作证据的片段清单 */
export interface KnowledgeDto {
    assertions: AssertionDto[]

    /** 可作证据的片段（按阅读顺序，附「章节 · 场景」定位标签） */
    fragments: FragmentRefDto[]
}

export interface AssertionDto {
    id: string

    /** 断言主体（实体 ID） */
    subject: string

    /** alive / age / holds / located_at / member_of / identity / status / 自定义 */
    predicate: string

    /** 展示用值字符串（布尔/整数/文本统一转字符串） */
    object: string

    /** active | superseded | contradicted */
    status: string | 'active' | 'contradicted' | 'superseded'

    /** 来源：manual / ai:模型名 / 空 */
    extractedBy: string
    evidence:    EvidenceRefDto[]

    /** 有效期起止（"1023年9月" 样式，无则 null） */
    validFrom:  string | null
    validUntil: string | null
}

export interface EvidenceRefDto {

    /** 证据 ID（ev_XXXX） */
    id: string

    /** 片段 ID（f_XXXX） */
    fragment: string

    /** 定位标签「章节 · 场景」 */
    label: string
}

export interface FragmentRefDto {
    id:    string
    label: string
}

/** addAssertion 的回执 */
export interface AssertionOutcomeDto {
    id: string

    /** 被自动废弃（status → superseded）的旧断言 ID */
    superseded: string[]

    /** 与已有 active 断言完全相同，直接复用未新建 */
    deduplicated: boolean

    /** 同主体同谓词下仍处 active 的其他旧值（可多值谓词） */
    coexisting: string[]
}

/** 未锚定指代台账记录（anchoring.toml） */
export interface UnresolvedRefDto {
    fragmentId: string
    quote:      string
    hint:       string

    /** pending | ignored | resolved */
    status: string
    target: string | null
}

// ── 世界观（概念 / 体系 / 历法；地理与势力走实体） ──────────

export interface ConceptDto {
    name:     string
    category: string | null
    summary:  string | null
    details:  string | null
}

export interface SystemDto {
    name:    string
    kind:    string | null
    levels:  string | null
    rules:   string | null
    summary: string | null
}

export interface WorldviewDto {
    concepts: ConceptDto[]
    systems:  SystemDto[]
    eras:     string[]
}

// ── 提示词自定义（项目级覆盖，prompts/{id}.md） ──────────────

export interface PromptDto {
    id:          string
    label:       string
    group:       string
    description: string

    /** 必需占位符（保存时校验齐全） */
    placeholders: string[]

    /** 内置提示词全文 */
    builtin: string

    /** 项目覆盖内容（存在且非空时） */
    custom: string | null
}

// ── 书籍信息（outline.toml [story] 段的表单字段） ────────────

export interface BookMetaDto {
    genre: string | null

    /** 一句话卖点（建书向导落盘） */
    tagline: string | null

    /** 给读者看的简介 */
    blurb:        string | null
    premise:      string | null
    theme:        string | null
    audience:     string | null
    pov:          string | null
    style:        string | null
    targetWords:  number | null
    chapterWords: number | null
}

// ── 章节脉络（chapters.toml：卷分组 + 逐章脉络） ─────────────

export interface VolumeGroupDto {
    name:    string
    order:   number
    theme:   string | null
    summary: string | null
}

export interface ChapterOutlineItemDto {

    /** 对齐 structure.toml 的章节 ID；设计阶段（虚拟章）为 null */
    chapterId: string | null
    title:     string

    /** 所属卷序号（1-based）；0 = 未分卷 */
    volumeOrder: number
    summary:     string | null
    goal:        string | null
    beats:       string[]

    /** 涉及角色 ID */
    characters: string[]

    /** 涉及线索 ID */
    threads: string[]

    /** 场景规划（流水线回填，前端只读透传） */
    scenes: string[]
    hook:   string | null
    notes:  string | null

    /** planned / writing / completed */
    status: string
}

export interface ChaptersOutlineDto {
    volumes:  VolumeGroupDto[]
    chapters: ChapterOutlineItemDto[]
}

export interface SceneDto {
    id:            string
    chapterId:     string
    title:         string | null
    pov:           string | null
    mood:          string | null
    summary:       string | null
    fragmentCount: number
    wordCount:     number
}

export interface ChapterDto {
    id:    string
    title: string

    /** 所属卷序号（1 起）；0 = 未分卷。旧后端 / 夹具可能缺失，缺失视为未分卷 */
    volumeOrder?: number
    scenes:       SceneDto[]
}

export interface WorkspaceDto {
    root:           string
    name:           string
    author:         string | null
    language:       string | null
    bookId:         string
    bookTitle:      string
    chapters:       ChapterDto[]
    entities:       EntityDto[]
    relations:      RelationDto[]
    threads:        ThreadDto[]
    unresolvedRefs: UnresolvedRefDto[]
    totalWords:     number
}

/** 首页书案：项目轻量概览（不建 IR，批量拉取） */
export interface ProjectPeekDto {
    root: string
    name: string

    /** 目标字数（outline.toml [story]，未设为 null） */
    targetWords:   number | null
    chapterCount:  number
    sceneCount:    number
    fragmentCount: number

    /** 当前正文总字数（frontmatter 与锚点注释剥离后） */
    wordCount:  number
    today:      DayCountDto
    streakDays: number
    dailyGoal:  number
    total:      DayCountDto
}

export interface PeekEntryDto {
    root: string

    /** 目录不存在/损坏时为 null */
    peek: ProjectPeekDto | null
}

export interface AnchorDto {
    entity: string
    role:   string
}

/** AI 锚定单片段的回执：本次并入数 + 落盘后的权威锚点集 + 仍待处置的指代（[原文, 提示]） */
export interface AnchorApplyResultDto {
    applied:    number
    anchors:    AnchorDto[]
    unresolved: [string, string][]
}

/** 全文检索单条命中：摘录中命中段以【】标记（高亮渲染与跳转定位复用） */
export interface SearchHitDto {
    fragmentId:   string
    sceneId:      string
    chapterTitle: string
    sceneTitle:   string
    excerpt:      string
    occurrences:  number
}

// ── 全书查找替换（RFC-0020）────────────────────────────────
// 与 Rust 侧 replace_engine / replace_batch 的类型逐一对应（camelCase）。
// 计划由后端计算并保管，前端只回传 planId 与勾选的匹配项 ID；不传路径、偏移或正文。

/** 匹配与替换条件 */
export interface MatchOptionsDto {

    /** 查找内容：普通文本按字面、正则按表达式解释 */
    query: string

    /** 替换内容：普通文本按字面、正则支持 $1 / ${name} / $$ */
    replacement:   string
    caseSensitive: boolean
    regex:         boolean
}

/** 作用范围：全书 / 指定卷（order，0 = 未分卷）/ 指定章节 / 指定场景 */
export type ReplaceScopeDto
    = { kind: 'all' } | { kind: 'chapter', id: string } | { kind: 'scene', id: string } | { kind: 'volume', order: number }

export interface PlanSummaryDto {
    totalMatches:     number
    matchedFragments: number

    /** 替换后正文真的会变的片段数（= 写入范围） */
    changedFragments: number
    scenes:           number
    chapters:         number
    volumes:          number

    /** 有命中但替换前后正文完全相同的片段数（不写入） */
    unchangedFragments:  number
    unreadableFragments: number
}

export interface PlanFragmentDto {
    fragmentId:   string
    sceneId:      string
    sceneTitle:   string | null
    sceneNo:      number
    chapterId:    string
    chapterTitle: string
    chapterNo:    number

    /** 1 起；0 = 未分卷 */
    volumeOrder: number
    volumeName:  string | null

    /** 整个片段文件内容的指纹 */
    fingerprint: string
    matchCount:  number

    /** 应用全部命中后正文是否真的改变（false = 不进入写入范围） */
    changes: boolean
}

/** 一个匹配项（start / end 是片段正文的字节偏移，仅供展示，执行不依赖前端回传） */
export interface PlanMatchDto {

    /** `<fragmentId>#<ordinal>` */
    id:         string
    fragmentId: string
    ordinal:    number
    start:      number
    end:        number
    matched:    string

    /** 替换后的文本（正则已展开分组引用） */
    replaced:      string
    contextBefore: string
    contextAfter:  string
}

export interface UnreadableFragmentDto {
    fragmentId: string
    sceneId:    string
    chapterId:  string
    reason:     string
}

/** 替换计划：一次预览的完整结果，不截断 */
export interface ReplacePlanDto {
    planId:      string
    projectRoot: string
    bookId:      string
    createdMs:   number
    options:     MatchOptionsDto
    scope:       ReplaceScopeDto
    summary:     PlanSummaryDto
    fragments:   PlanFragmentDto[]
    matches:     PlanMatchDto[]
    unreadable:  UnreadableFragmentDto[]
    planHash:    string
}

export type BatchKindDto = 'replace' | 'undo'

/** applying = 未完成（进程崩溃会停在这里）；failedPartial = 需人工恢复 */
export type BatchStateDto = 'applied' | 'applying' | 'failedPartial' | 'rolledBack' | 'undone'

export type FragmentBatchStatusDto = 'conflict' | 'pending' | 'rolledBack' | 'written'

export interface BatchFragmentDto {
    fragmentId:   string
    sceneId:      string
    chapterId:    string
    chapterTitle: string
    matchCount:   number
    status:       FragmentBatchStatusDto
}

/** 批次提交窗口被外部保存换稿时保全的外部稿件副本（只展示，不自动写回） */
export interface PreservedCopyDto {
    fragmentId: string

    /** 副本实际所在路径：项目内为相对项目根的路径；不在项目内时为绝对路径 */
    path: string

    /** 保全时的绝对路径（用户可直接定位；项目被移动后可能失效）；更早的记录没有 */
    absolutePath?: string

    /** 人工处理提示 */
    note: string
}

export interface BatchSummaryDto {
    id:               string
    kind:             BatchKindDto
    createdMs:        number
    finishedMs:       number | null
    state:            BatchStateDto
    options:          MatchOptionsDto
    scope:            ReplaceScopeDto
    totalMatches:     number
    totalFragments:   number
    writtenFragments: number
    chapters:         number
    message:          string | null
    undoneBy:         string | null
    undoes:           string | null

    /** 提交窗口被外部保存换稿时保全的副本（旧批次记录没有 → undefined，按无副本处理） */
    preservedCopies?: PreservedCopyDto[]

    /** 这份回执 / 摘要里的 preservedCopies 是否已确认写进盘上的批次清单。确认写入时
     *  后端不输出该键（undefined 等同 true）；只有「有副本记录」且「最后一次清单写入
     *  失败」（批次目录只读等）时为 false——副本记录只留在回执里，修改记录里看不到，
     *  界面须当场列出全部副本位置，不能再指引用户去历史里找 */
    recordSaved?: boolean
}

export interface BatchDetailDto {
    summary:   BatchSummaryDto
    fragments: BatchFragmentDto[]

    /** 权威操作目标：按当前盘面算出的「这次动作会改写的片段 ID」。undo 只对已替换批次非空 */
    actionTargets: { undo: string[]; complete: string[]; rollback: string[] }
}

export interface FragmentConflictDto {
    fragmentId:   string
    sceneId:      string
    chapterTitle: string
    reason:       string
}

/** failed / conflict 变体的 changedFragmentIds：本次调用实际造成的净改动片段
 *  （盘面与调用前不同），后端权威给出；全部回滚的失败为 [] */
export type ExecuteOutcomeDto
    = { status: 'applied', batch: BatchSummaryDto, changedFragmentIds: string[] } | { status: 'failed', batch: BatchSummaryDto | null, message: string, changedFragmentIds: string[] } | { status: 'stale', changedFragmentIds: string[] }

export type UndoOutcomeDto
    = { status: 'conflict', conflicts: FragmentConflictDto[], message: string, changedFragmentIds: string[] } | { status: 'failed', batch: BatchSummaryDto | null, message: string, changedFragmentIds: string[] } | { status: 'undone', batch: BatchSummaryDto, undoBatchId: string, changedFragmentIds: string[] }

export type RecoverActionDto = 'complete' | 'rollback'

export type RecoverOutcomeDto
    = { status: 'conflict', conflicts: FragmentConflictDto[], message: string, changedFragmentIds: string[] } | { status: 'failed', batch: BatchSummaryDto | null, message: string, changedFragmentIds: string[] } | { status: 'recovered', batch: BatchSummaryDto, changedFragmentIds: string[] }

/** 整章阅读的单场景正文（片段以空行连接） */
export interface ChapterSceneTextDto {
    sceneId:   string
    title:     string | null
    text:      string
    wordCount: number
}

export interface ChapterReadDto {
    chapterId: string
    title:     string
    scenes:    ChapterSceneTextDto[]
    wordCount: number
}

export type FragmentWrite
    = { status: 'conflict'; disk: string | null } | { status: 'saved'; text: string }

/** 冲突决策结果；body 为 null 表示已接受删除 */
export type FragmentResolve
    = { status: 'conflict'; disk: string | null } | { status: 'resolved'; body: string | null }

export type ConflictChoice = 'keep_local' | 'merge' | 'take_disk'

export interface FragmentDto {
    id:        string
    text:      string
    anchors:   AnchorDto[]
    wordCount: number
}

/** 故事时间（Rust StoryTimeDef）：全部可空、缺省不出现；数值锚填年月日，标签锚填 anchor */
export interface StoryTimeDto {
    year?:  number | null
    month?: number | null
    day?:   number | null

    /** 历法 / 相对标签（如「灵历3217年」「某个雨夜」） */
    anchor?: string | null

    /** 与上一场景的间隔标注（如「3天」「十年」） */
    gap?: string | null
}

export interface SceneDetailDto {
    id:                   string
    chapterId:            string
    chapterTitle:         string
    title:                string | null
    pov:                  string | null
    mood:                 string | null
    function:             string | null
    summary:              string | null
    storyTime:            StoryTimeDto | null
    unreadableFragments?: string[]
    fragments:            FragmentDto[]
}

// ── 全书故事时间线（timeline_overview 一次返回整份只读索引） ──────────

/** 时间点（统计条最早 / 最晚） */
export interface TimePointDto {
    scene: string
    label: string
}

export interface TimelineStatsDto {
    total:    number
    dated:    number
    unplaced: number
    unset:    number
    earliest: TimePointDto | null
    latest:   TimePointDto | null
}

export interface TimelineVolumeDto {
    order: number
    name:  string
}

export interface TimelineChapterDto {

    /** 阅读序；volumeOrder 0 = 未分卷 */
    id:          string
    title:       string
    volumeOrder: number
}

export interface TimelineEntityDto {
    id:          string
    kind:        string
    displayName: string
    symbol?:     string | null
}

/** 时间精度：day / month / year 可比较；none 未设置或无法定位 */
export type TimePrecision = 'day' | 'month' | 'none' | 'year'

export interface SceneTimeInfoDto {

    /** numeric 数值年月日；label 历法标签且可比较；fuzzy 有标注但历法解析不了；
     *  gapOnly 只标了间隔；unset 未设置 */
    kind:      'fuzzy' | 'gapOnly' | 'label' | 'numeric' | 'unset'
    precision: TimePrecision

    /** 可比较序数；null = 未设置或无法可靠比较。只管排序与分组，只许做整数比较 */
    ordinal: number | null

    /** 这个时间覆盖的范围（绝对日序号的闭区间），与 ordinal 同起同落。到日的时间
     *  start === end；只到月的覆盖整月，只到年的覆盖整年。先后关系与间隔都按它比，
     *  前端只做整数比较，不算历法 */
    range: TimeRangeDto | null

    /** 展示标签（数值锚格式化，标签锚用作者原文，未设置为 ""） */
    label: string

    /** 作者原值 */
    year:   number | null
    month:  number | null
    day:    number | null
    anchor: string | null
    gap:    string | null
}

/** 时间线索引里的场景条目（阅读序，下标即 readingIndex） */
export interface TimelineSceneDto {
    id:            string
    chapterId:     string
    chapterNo:     number
    sceneNo:       number
    readingIndex:  number
    title:         string | null
    summary:       string | null
    pov:           string | null
    mood:          string | null
    function:      string | null
    fragmentCount: number
    firstFragment: string | null

    /** 标题 / 功能带倒叙·插叙标记（与编译豁免同一判定） */
    flashback: boolean
    time:      SceneTimeInfoDto

    /** 显式锚点：appears 确认出场（含角色与地点等各类实体）、mentioned 被提及、referenced 间接指代 */
    appears:    string[]
    mentioned:  string[]
    referenced: string[]
}

/** 时间覆盖的范围：绝对日序号的闭区间。到日的时间 start === end；
 *  只到月的覆盖整月，只到年的覆盖整年 */
export interface TimeRangeDto {
    start: number
    end:   number
}

export interface GroupTimeDto {
    ordinal:   number
    range:     TimeRangeDto
    label:     string
    precision: TimePrecision
}

export interface StoryGroupDto {

    /** dated 有可比较时间（同一时间 / 同月 / 同年成组）；unplaced 有标注但无法定位；
     *  unset 未设置 */
    kind: 'dated' | 'unplaced' | 'unset'
    time: GroupTimeDto | null

    /** 组内场景的 readingIndex（阅读序稳定排列） */
    scenes: number[]

    /** 与上一个有时间组之间至少相隔的天数。两组时间范围重叠时（「2025 年」之后是
     *  它年内的一天）先后未定，为 null；只对非首个 dated 组有值 */
    gapDays: number | null

    /** gapDays 是不是精确值：两组都到日才是；否则只能说「至少」 */
    gapExact: boolean
}

export type TimelineStepKind
    = | 'backward'
        | 'first'
        | 'forward'
        | 'same'
        | 'undetermined'
        | 'unknown'

/** 阅读序时间步：相对「阅读序在先的最近一个可比场景」 */
export interface TimeStepDto {
    kind: TimelineStepKind
    prev: string | null

    /** 与参照相隔的天数（负数 = 回退）；first / unknown / undetermined 为 null，same 为 0。
     *  forward / backward 是可以确定的最少天数 */
    days: number | null

    /** days 是不是精确值：两端都到日才是；否则只能说「至少」 */
    exact: boolean

    /** 可以确定的间隔 >= largeJumpDays */
    large: boolean

    /** 时间回退落在倒叙 / 插叙场景（叙事结构提示，不是问题） */
    narrative: boolean

    /** same / undetermined 时两者的共同精度：year → 同年，month → 同月，day → 同一时间；
     *  其余为 null */
    precision: TimePrecision | null
}

/** timeline_overview 返回的整份时间线索引 */
export interface TimelineOverviewDto {
    bookTitle:     string
    eras:          string[]
    volumes:       TimelineVolumeDto[]
    chapters:      TimelineChapterDto[]
    entities:      TimelineEntityDto[]
    scenes:        TimelineSceneDto[]
    story:         StoryGroupDto[]
    reading:       TimeStepDto[]
    stats:         TimelineStatsDto
    largeJumpDays: number

    /** 不阻断的数据问题 */
    warnings: string[]
}

/** 三态补丁：undefined=不改 / null=清空 / 值=设置 */
export interface ScenePatch {
    title?:     string | null
    pov?:       string | null
    mood?:      string | null
    function?:  string | null
    summary?:   string | null
    storyTime?: StoryTimeDto | null
}

export interface DiagDto {
    severity: string | 'error' | 'hint' | 'info' | 'warning'
    code:     string
    message:  string
    rule:     string | null
    entity:   string | null
    fragment: string | null

    /** 稳定来源："parser" / "compiler:<rule_id>" / "validator:<name>"（单条忽略的键） */
    source: string

    /** 具体目标（稳定 ID；忽略键的一部分） */
    structure: string | null
    assertion: string | null

    /** 是否可被单条忽略（非 Error、有具体目标、未修复）；由后端判定，前端不自行推断 */
    ignorable: boolean

    /** 不可忽略的原因（ignorable = false 时有值） */
    ignoreBlocker: string | null

    /** 诊断落到的场景 ID（去重、阅读序；结构 / 片段 / 断言定位归并） */
    scenes: string[]

    /** 是否时间相关诊断（timeline::is_time_diagnostic），时间线视图据此取问题集 */
    timeRelated: boolean
}

export interface StatsDto {
    fragmentCount:  number
    entityCount:    number
    edgeCount:      number
    assertionCount: number
    evidenceCount:  number
}

export interface CompileDto {
    ok:          boolean
    error:       string | null
    diagnostics: DiagDto[]

    /** 被项目级单条忽略吞掉的非 Error 诊断数（RFC-0005 §6） */
    ignoredCount: number
    stats:        StatsDto
}

// ── 单条诊断忽略（RFC-0005 §6；config/compiler.toml 的例外表） ──

/** 一条被忽略的诊断（含当前是否仍在吞着该问题） */
export interface IgnoredDiagnosticDto {

    /** 稳定键的内容哈希（restore 用） */
    id: string

    /** 稳定来源："parser" / "compiler:<rule_id>" / "validator:<name>" */
    source: string
    code:   string

    /** 具体目标（忽略时的键，至少一项非空） */
    entity:    string | null
    fragment:  string | null
    structure: string | null
    assertion: string | null

    /** 忽略时的诊断消息（键的一部分：消息变了视为新问题，不再吞） */
    evidence: string

    /** 忽略时的级别（Error 永不可忽略；升级为 Error 后不再吞） */
    severity: string

    /** 作者填写的原因（非空） */
    reason: string

    /** 忽略时间（Unix 毫秒） */
    ignoredAt: number

    /** 问题仍在（当前正吞着一条诊断）；等于 state === 'active' */
    active: boolean

    /** 当前状态（与编译的实际过滤同口径）；缺省时按 active 回退 */
    state?: IgnoreEntryState
}

/** 一条例外的状态：生效中 / 已升为 Error 暂停（记录保留）/ 问题已消失 / 手写缺目标或原因从不生效 */
export type IgnoreEntryState = 'active' | 'escalated' | 'invalid' | 'missing'

export interface IgnoreListDto {
    entries: IgnoredDiagnosticDto[]

    /** 当前被吞掉的总条数 */
    suppressedCount: number
}

/** ignore_diagnostic 的请求体：完整稳定键 + 当前级别 + 非空原因 */
export interface IgnoreDiagnosticRequest {
    source: string
    code:   string

    /** 具体目标（与忽略时一致，全部可选但须有非 undefined 项） */
    entity?:    string | null
    fragment?:  string | null
    structure?: string | null
    assertion?: string | null

    /** 忽略时的诊断消息 */
    evidence: string

    /** 调用方看到的级别（须与当前编译结果一致） */
    severity: string

    /** 作者填写的原因（后端校验非空） */
    reason: string
}

// ── 诊断规则管理（config/compiler.toml） ───────────────────

export interface CompilerRuleDto {

    /** 规则 ID（compiler.toml 的键） */
    id: string

    /** 中文显示名 */
    name: string

    /** 默认严重级别（error | warning | hint | info） */
    defaultSeverity: string

    /** 生效级别；null = 已关闭（全项目不再产出该规则诊断） */
    severity: string | null

    /** 生效级别是否来自配置覆盖（≠ 默认） */
    overridden: boolean
}

export interface ProfileTestRecordDto {
    ok: boolean

    /** 测试时间（毫秒时间戳） */
    at:        number
    latencyMs: number
    detail:    string
}

export interface AiProfileDto {
    id: string

    /** 来源预设 id（deepseek 等；null = 手动配置） */
    preset:     string | null
    name:       string
    provider:   string | null
    model:      string | null
    apiKey:     string | null
    apiUrl:     string | null
    apiUrlFull: boolean | null

    /** 思考深度：auto | off | low | medium | high（auto = 不传参数跟随模型默认） */
    thinking: string | null

    /** 单次生成请求超时（秒）；null = 默认 300 */
    timeoutSecs: number | null

    /** 单次生成的输出 token 上限（含思考型模型的思考配额）；null = 各功能默认值 */
    maxTokens: number | null

    /** 模型是否支持 100 万 token 长上下文；null = 跟随默认预算（影响妙笔对话的记忆压缩时机） */
    longContext: boolean | null

    /** OpenAI 接口模式：chat = Chat Completions（兼容最广）| responses = OpenAI 原生（GPT-5/o 系列）；仅 openai 档案有效 */
    apiMode: 'chat' | 'responses' | null

    /** 私有参数（深合并进请求体，支持 provider 私有字段） */
    extraBody: Record<string, unknown> | null

    /** 自定义请求头（追加，不覆盖认证头） */
    extraHeaders: Record<string, string> | null

    /** 上次连接测试结果 */
    lastTest: ProfileTestRecordDto | null
}

export interface ProviderPresetDto {
    id:   string
    name: string

    /** anthropic | openai */
    provider:     string
    apiUrl:       string | null
    apiUrlFull:   boolean
    defaultModel: string | null
    note:         string | null
}

export interface AiConfigDto {
    profiles:      AiProfileDto[]
    activeProfile: string | null

    /** 用途 → 档案 id（write / agent / workflow…），未列出的用途回退激活档案 */
    purposeProfiles: Record<string, string> | null

    /** 妙笔每轮对话的最大工具调用轮数（null = 默认 40，生效时 clamp 1–200） */
    agentMaxToolTurns: number | null
}

/** MCP HTTP 服务状态（外部 Agent 接入） */
export interface McpServerStatusDto {
    running: boolean

    /** 接入 URL（未运行时为空串） */
    url:  string
    port: number

    /** 本次启动随机生成的 Bearer Token */
    token:      string
    readOnly:   boolean
    projectDir: string
    toolCount:  number
}

/** 文件监听状态（RFC-0019 §6.4） */
export interface WatchStatusDto {

    /** "running" | "retrying" | "stopped" */
    state: string | 'retrying' | 'running' | 'stopped'

    /** 监听的项目根（未运行时为空串） */
    root: string

    /** 退避重建的失败序号（0 = 无失败） */
    attempt: number

    /** 停止 / 重建原因（用户主动停止为 null） */
    reason: string | null
}

/** 磁盘变更批次（RFC-0019 §6.5：只携带路径，不携带数据） */
export interface FsChangedEvent { files: string[] }

export interface ExportOutputDto {
    content:  string
    filename: string
}

export interface ChapterFileDto {
    filename: string
    content:  string
}

// ── 全书审稿工作台（studio-lib review：编译结果 + 场景索引的只读派生模型） ──

/** error | warning | hint | info */
export type ReviewSeverity = 'error' | 'hint' | 'info' | 'warning'

/** 各级问题计数（卷 / 章 / 规则 / 全书共用）；total = 四者之和 */
export interface ReviewCountsDto {
    error:   number
    warning: number
    hint:    number
    info:    number
    total:   number
}

export interface ReviewStatsDto {

    /** 当前未解决、未被忽略的问题（与桌面诊断面板同口径） */
    counts: ReviewCountsDto

    /** 生效中的单条忽略吞掉的非 Error 诊断数 */
    ignored: number

    /** 无法归属章节的问题数 */
    unattributed:  number
    chapterCount:  number
    sceneCount:    number
    fragmentCount: number
}

export interface ReviewVolumeDto {

    /** 卷序号（1 起）；0 = 未分卷 */
    order: number
    name:  string

    /** 涉及本卷的问题（按条去重） */
    counts:       ReviewCountsDto
    chapterCount: number
}

/** 编译成功即全部章节检查完毕；「尚未完成检查」是前端加载中 / 编译失败时的展示态 */
export type ReviewChapterState = 'clean' | 'issues'

export interface ReviewChapterDto {
    id:    string
    title: string

    /** 所属卷序号（1 起）；0 = 未分卷 */
    volumeOrder: number

    /** 阅读序章号（1 起） */
    chapterNo: number

    /** 涉及本章的问题（按条去重） */
    counts: ReviewCountsDto
    state:  ReviewChapterState
}

export interface ReviewSceneRefDto {
    id:        string
    title:     string | null
    chapterId: string
    chapterNo: number
    sceneNo:   number
}

/** 一条待审问题（= 一条未被忽略的诊断 + 归属信息） */
export interface ReviewIssueDto {

    /** 稳定键 source|code|entity|fragment|structure|assertion|<证据摘要>[#重复序号]：同一份总览内
     *  逐条唯一；前端只做相等比较（不解析、不自行拼接），报告按它回传筛选结果 */
    key:      string
    severity: ReviewSeverity
    code:     string

    /** 规则 ID（解析器 / 语义校验器产出时为 null） */
    rule: string | null

    /** 规则类型键，与 ReviewRuleDto.id 对应：编译规则 ID / "parser" / "validator:<name>" */
    ruleKey:  string
    ruleName: string

    /** 稳定来源串（单条忽略的键） */
    source:        string
    message:       string
    entity:        string | null
    entityName:    string | null
    fragment:      string | null
    structure:     string | null
    assertion:     string | null
    ignorable:     boolean
    ignoreBlocker: string | null
    timeRelated:   boolean

    /** 相关场景（阅读序去重） */
    scenes: ReviewSceneRefDto[]

    /** 涉及的章节 ID（阅读序去重）；空 = 无法归属 */
    chapterIds: string[]
}

export interface ReviewRuleDto {

    /** 规则 ID；解析器诊断归为 "parser" */
    id:   string
    name: string

    /** 修复建议（按规则静态给出） */
    advice: string
    counts: ReviewCountsDto
}

export interface ReviewOverviewDto {
    bookTitle: string
    stats:     ReviewStatsDto

    /** 卷序号升序；有未分卷章节时末尾附 order = 0 的「未分卷」 */
    volumes: ReviewVolumeDto[]

    /** 全部章节，阅读序（含没有问题的） */
    chapters: ReviewChapterDto[]

    /** 问题清单，阅读序（无法归属的在最后） */
    issues: ReviewIssueDto[]

    /** 出现过问题的规则类型（规则 ID 升序） */
    rules: ReviewRuleDto[]

    /** 不阻断的数据问题 */
    warnings: string[]
}

export interface AiWriteResultDto {
    fragmentIds: string[]
    tokensUsed:  number
}

export interface AiCompleteResultDto {
    text:       string
    tokensUsed: number
}

// ── AI 味检测（手动触发） ─────────────────────────────────

export interface AiCheckItemDto {

    /** 命中处原文引用 */
    quote: string

    /** 特征编号（如 "A"、"14"） */
    featureId: string

    /** 特征名称 */
    featureName: string

    /** Strong | Medium | Weak */
    severity: string | 'Medium' | 'Strong' | 'Weak'

    /** 一两句话说明问题 */
    explanation: string

    /** 命中所在片段（单片段检测时为被检片段） */
    fragmentId?: string

    /** 片段归属是否为推测（引文未能匹配回原文时 true，跳转/改进前建议先核对） */
    fragmentUncertain: boolean
}

export interface AiCheckResultDto {

    /** "fragment" | "scene" | "chapter" */
    scope:      string
    scopeId:    string
    summary:    string
    tokensUsed: number
    items:      AiCheckItemDto[]
}

// ── 片段版本历史 / 码字统计 / AI 账本 ─────────────────────

export interface FragmentVersionDto {

    /** 快照时间（毫秒时间戳） */
    timestamp: number
    words:     number
    bytes:     number
}

/** 已删片段找回条目（tombstone 归属 + 最新一版快照） */
export interface DeletedFragmentDto {
    fragmentId: string

    /** 删除时所在场景（恢复时挂回的目标） */
    sceneId: string

    /** 恢复时插入的位置（0-based，已按当前场景长度收敛） */
    position: number

    /** 最新一版快照 */
    latest: FragmentVersionDto
}

/** 版本差异行（kind: same | added | removed | skipped） */
export interface FragmentDiffLineDto {
    kind:  'added' | 'removed' | 'same' | 'skipped'
    oldLn: number | null
    newLn: number | null
    text:  string
    count: number
}

// ── 线索认知矩阵 ──────────────────────────────────────────

export interface MatrixThreadDto {
    id:       string
    title:    string
    status:   'abandoned' | 'planned' | 'planted' | 'resolved' | 'revealed'
    priority: string
}

export interface MatrixObserverDto {
    label: string
    kind:  'character' | 'organization' | 'other' | 'reader'
}

export interface MatrixCellDto {

    /** unknown | suspected | known；空串 = 无记录 */
    state:      string
    scene:      string | null
    sceneLabel: string | null
}

export interface KnowledgeMatrixDto {
    threads:   MatrixThreadDto[]
    observers: MatrixObserverDto[]

    /** cells[观察者行][线索列] */
    cells: MatrixCellDto[][]
}

// ── 伏笔追踪看板（thread_board_overview 一次返回） ──────────
// 判断全部在 Rust 核心层（studio-lib::thread_activity），与 Agent 备稿的「伏笔沉寂预警」
// 共用同一份分析：前端只负责筛选与展示，不自行推导状态、不自行算沉寂。

/** 参照位置（写作前沿）是怎么定的 */
export type BoardReferenceSource = 'chapter' | 'none' | 'scene'

export interface BoardReferenceDto {

    /** scene = 当前场景所在章；chapter = 指定的章；none = 没有参照（沉寂无从谈起） */
    source:    BoardReferenceSource | string
    sceneId:   string | null
    chapterId: string | null

    /** 阅读序章号（下标 + 1）；没有参照时为 null */
    chapterNo:     number | null
    totalChapters: number
}

/** 触点种类：叙事锚点（planted / revealed / resolved）或一次认知变化（knowledge） */
export type ThreadAnchorKind = 'knowledge' | 'planted' | 'resolved' | 'revealed'

export interface ThreadAnchorDto {
    kind: ThreadAnchorKind | string

    /** threads.toml 里的原文场景 ID；在结构里找不到时 located = false（失效引用，可见不可跳） */
    scene:         string
    observerKind:  string | null
    observerId:    string | null
    observerLabel: string | null

    /** 认知状态（known / suspected / unknown）；叙事锚点为 null */
    state:     string | null
    located:   boolean
    chapterId: string | null

    /** 阅读序章号 / 章内场景号；定位不到时为 null */
    chapterNo:  number | null
    sceneNo:    number | null
    sceneTitle: string | null

    /** 在参照章之后（预告、倒填的触点）：不算沉寂 */
    future: boolean
}

/** 最近一动：落在同一个场景上的全部来源 */
export interface ThreadTouchDto {
    sceneId:    string
    sceneTitle: string | null
    sceneNo:    number
    chapterId:  string
    chapterNo:  number
    sources:    ThreadAnchorDto[]
}

export type ThreadActivityStatus = 'abandoned' | 'planned' | 'planted' | 'resolved' | 'revealed'

export interface ThreadActivityDto {

    /** 稳定线索 ID（threads.toml 的 id） */
    id:          string
    title:       string
    description: string | null

    /** 原样：main | minor */
    priority: string
    isMain:   boolean

    /** 与 Agent 的 get_threads 同一推导：弃用 > 已回收 > 已揭示 > 已埋设 > 构想 */
    status: ThreadActivityStatus | string
    scope:  string | null

    /** 计划埋设卷——只是计划，不是回收期限，不参与沉寂判断 */
    dueVolume: number | null

    /** 全部触点（含失效引用），已定位的按阅读序在前 */
    anchors: ThreadAnchorDto[]

    /** 全部触点都定位不到时为 null */
    latest: ThreadTouchDto | null

    /** 参照章 − 最近动静所在章（饱和到 0，不出现负数）；没有参照或没有可定位触点时为 null */
    dormantChapters: number | null

    /** 主线 10、支线 20 */
    threshold: number

    /** 已埋设 / 已揭示且未回收，且 dormantChapters ≥ threshold */
    dormant: boolean

    /** 同标题的线索不止一条（看板显示 ID 区分） */
    duplicateTitle: boolean
}

export interface ThreadBoardOverviewDto {
    reference: BoardReferenceDto

    /** 阅读序章节（与时间线索引同一份），供选章与章号 */
    chapters: TimelineChapterDto[]

    /** 待关注的排前面：沉寂者（沉寂章数降序、同数主线优先）→ 未沉寂的已埋设 / 已揭示 → 构想 → 已回收 → 弃用 */
    threads:    ThreadActivityDto[]
    thresholds: { main: number, minor: number }

    /** 不阻断的数据问题（片段读不出等） */
    warnings: string[]
}

export interface DayCountDto {
    manual: number
    ai:     number
}

export interface RecentDayDto {
    date:  string
    count: DayCountDto
}

export interface WordStatsSummaryDto {
    dailyGoal:  number
    today:      DayCountDto
    streakDays: number

    /** 近 7 天（旧 → 新，空日补零） */
    recentDays: RecentDayDto[]
    total:      DayCountDto
}

export interface AiCallRecordDto {
    ts:       number
    scene:    string
    provider: string

    /** 模型名（旧账本记录无此字段，展示时回退 provider） */
    model:      string
    tokens:     number
    durationMs: number
    ok:         boolean
    error:      string | null
}

export interface AiLedgerSummaryDto {
    totalCalls:      number
    totalTokens:     number
    totalDurationMs: number

    /** 全部保留条目（新 → 旧，最多 500 条，前端分页展示） */
    recent: AiCallRecordDto[]
}

// ── Agent / 流式 ──────────────────────────────────────────

export interface WriteStreamMsg {
    kind: string | 'delta' | 'done'
    text: string
}

export type AgentEventKind
    = 'ai' | 'ask' | 'compacted' | 'error' | 'plan' | 'planProgress' | 'reasoning' | 'retrying' | 'toolCall' | 'toolResult' | 'user'

/** Agent 流式事件。
 *  toolCallId 是工具调用 ID：toolCall / toolResult / 工具失败的 error 事件带同一个值，
 *  据此把调用与结果精确配对（同一轮可能有多个同名工具并发执行） */
export interface AgentEventDto {
    kind:       AgentEventKind | string
    text:       string
    tool:       string | null
    toolCallId: string | null
    detail:     string | null
    options:    string[]
    promptId:   string | null
    extra:      Record<string, unknown> | null
}

export interface AgentTraceDto {
    totalTokens:   number
    toolCallCount: number
}

// ── Git 版本档案 ───────────────────────────────────────────

export interface GitStatusDto {

    /** 系统是否装有 git */
    available: boolean

    /** 项目目录本身是否已是 git 仓库 */
    initialized: boolean

    /** 是否嵌在别的 git 仓库里（不接管，仅提示） */
    nested: boolean

    /** 有无未存档变更 */
    dirty: boolean
}

export interface GitCommitDto {

    /** 短哈希 */
    id: string

    /** Unix 时间戳（秒） */
    timestamp: number
    message:   string
}

export interface GitCommitResultDto {

    /** 是否真的产生了新提交（无变更时 false） */
    committed: boolean
    id:        string | null
    detail:    string
}

// ── Git 改动对比 ───────────────────────────────────────────

export interface GitDiffFileDto {

    /** 仓库相对路径（如 fragments/f_0001.md） */
    path: string

    /** A=新增 / M=修改 / D=删除 */
    status:  string | 'A' | 'D' | 'M'
    added:   number
    deleted: number
}

export interface GitDiffLineDto {

    /** ctx | add | del */
    kind: string | 'add' | 'ctx' | 'del'
    text: string
}

export interface GitDiffHunkDto {
    header: string
    lines:  GitDiffLineDto[]
}

export interface GitDiffDetailDto {
    path:      string
    hunks:     GitDiffHunkDto[]
    binary:    boolean
    truncated: boolean
}

// ── 妙笔会话历史 ──────────────────────────────────────────

export interface ChatMetaDto {
    id:        string
    title:     string
    updatedAt: number
}

export interface ChatFileDto {
    id:        string
    title:     string
    updatedAt: number

    /** 时间线条目（前端自有结构，原样存取） */
    items: Record<string, unknown>[]
}

// ── AI 建书（分步向导）──────────────────────────────────────

export interface BookCreationOptionsDto {
    idea:         string
    genre:        string | null
    chapterCount: number

    /** 设定阶段生成的角色数（3-12；null = 默认 6） */
    characterCount: number | null
    targetWords:    number | null
    chapterWords:   number | null
    audience:       string | null
    pov:            string | null
    style:          string | null
}

export interface BookConceptDto {
    title:   string
    tagline: string
    blurb:   string
    premise: string
    theme:   string
    setting: string
}

export interface ConceptItemDto {
    name:     string
    category: string
    summary:  string
}

export interface SystemItemDto {
    name:    string
    kind:    string
    levels:  string
    rules:   string
    summary: string
}

export interface CharacterItemDto {
    name:        string
    role:        string
    gender:      string
    occupation:  string
    personality: string
    background:  string
    aliases:     string[]
}

export interface LocationItemDto {
    name: string
    kind: string

    /** 上级地点名（保存时解析为 Location 实体 ID） */
    parent:   string
    features: string
    summary:  string
}

export interface OrganizationItemDto {
    name:      string
    kind:      string
    leader:    string
    territory: string
    ideology:  string
    summary:   string
}

export interface RelationItemDto {
    from:     string
    to:       string
    relation: string
}

export interface ThreadItemDto {
    title:       string
    description: string
    priority:    string
}

export interface WorldDraftDto {
    concepts:      ConceptItemDto[]
    systems:       SystemItemDto[]
    eras:          string[]
    characters:    CharacterItemDto[]
    locations:     LocationItemDto[]
    organizations: OrganizationItemDto[]
    relations:     RelationItemDto[]
    threads:       ThreadItemDto[]
}

export interface WorldSaveReportDto {
    characters:    number
    locations:     number
    organizations: number
    relations:     number
    threads:       number
}

export interface VolumeItemDto {
    name:    string
    order:   number
    theme:   string
    summary: string
}

export interface ChapterItemDto {
    title:       string
    volumeOrder: number
    summary:     string
    goal:        string
    beats:       string[]
    characters:  string[]
    hook:        string
}

export interface OutlineBatchDraftDto {
    volumes:  VolumeItemDto[]
    chapters: ChapterItemDto[]
}

// ── 逐章成书流水线 ─────────────────────────────────────────

export interface WorkflowIssueDto {

    /** word_count | truncated | dup_paragraph | compile_error | compile_warning */
    code: string

    /** 硬伤（需要停下来等作者决定） */
    hard:    boolean
    message: string
}

export interface WorkflowEventDto {

    /** runStarted | chapterStarted | beats | materialized | delta
   *  | committed | qualityCheck | chapterCompleted | paused | cancelled | finished */
    kind:             string
    index:            number | null
    title:            string | null
    text:             string | null
    beats:            string[]
    words:            number | null
    passed:           boolean | null
    issues:           WorkflowIssueDto[]
    pending:          number | null
    resume:           boolean | null
    completedThisRun: number | null
    remaining:        number | null
}

export interface WorkflowReportDto {

    /** done | paused | cancelled | batch_limit */
    outcome:          string
    completedThisRun: number
    remaining:        number
    pausedIndex:      number | null
    pausedTitle:      string | null
}

export interface WorkflowStateDto {

    /** idle | paused | done */
    phase:        string
    pausedIndex:  number | null
    pausedTitle:  string | null
    pausedIssues: WorkflowIssueDto[]
    targetWords:  number
}

export interface ChapterProgressDto {
    index: number
    title: string

    /** planned | writing | completed */
    status: string
}

// ── 写作进度看板（progress_overview 一次带回整份只读快照） ──────────
//
// 与 crates/studio-lib/src/progress.rs 的结构一一对应（camelCase）。不变量：
// - 只读：不进写闸、不迁移、不写盘、不调 AI；
// - 字数沿用 count_words，按阅读结构里的实际正文统计（与章节树 / 编辑器同口径），
//   与码字统计的手写 / AI 历史累计量无关；
// - 计划与正文只按 chapterId 关联（不按标题、不按位置）；计划完成度只看计划的
//   status，不因为有字就推断完稿；字数进度只看正文；
// - 同一片段 / 同一正文被重复引用只累计一次并给出提示；
// - 片段读不出、配置损坏都进 warnings；字数因此偏少时 complete 为 false。

export interface ProgressPlanStatsDto {

    /** 以下四个数都是 chapters.toml 的条数 */
    total:     number
    planned:   number
    writing:   number
    completed: number
}

export interface ProgressVolumeDto {

    /** 卷序号（1-based，数组序） */
    order:   number
    name:    string
    theme:   string | null
    summary: string | null

    /** 落在这一卷的计划章数 / 这一卷已关联正文的总字数 */
    chapterCount: number
    wordCount:    number
}

export interface ProgressPlanDto {

    /** 在 chapters.toml 里的序号（1-based）；同名章靠它区分 */
    index: number
    title: string

    /** planned | writing | completed（非法值按 planned 计并给提示） */
    status:  string
    summary: string | null
    goal:    string | null
    beats:   string[]
    hook:    string | null
    notes:   string | null
}

export interface ProgressSceneDto {
    id:        string
    chapterId: string
    title:     string | null

    /** structure 里列出的片段数（含读不出的） */
    fragmentCount: number
    wordCount:     number
}

export interface ProgressChapterDto {

    /** structure.toml 的章节 ID；虚拟计划章为 null；计划指向了不存在的章节时保留计划里写的 ID */
    chapterId: string | null

    /** 显示标题：有正文取 structure 的章节标题，否则取计划标题 */
    title: string

    /** 阅读序下标（0-based）；没有正文为 null */
    readingIndex: number | null

    /** 所属卷序号；0 = 未分卷（计划没分卷，或根本没有计划） */
    volumeOrder:   number
    wordCount:     number
    fragmentCount: number

    /** 本章场景（阅读序）；没有正文为空数组。「继续写作」从这里挑场景 */
    scenes: ProgressSceneDto[]

    /** 计划信息；没有计划章指向本章为 null */
    plan: ProgressPlanDto | null

    /** 除本行挂的那一条之外，还有几条计划章绑到同一正文 */
    duplicatePlanCount: number
}

export interface ProgressWarningDto {

    /** unreadable_fragment | missing_fragment | duplicate_fragment_binding | duplicate_plan_binding
     *  | dangling_plan_ref | invalid_plan_status | unknown_volume | plan_unreadable | meta_unreadable */
    kind: string

    /** 涉及的对象（片段 / 场景 / 章节 ID、计划章标题等）；没有就 null */
    subject: string | null
    message: string
}

export interface ProgressOverviewDto {

    /** 书名（structure.toml `[book] title`） */
    bookTitle: string

    /** 全书目标字数（outline.toml `[story] target_words`）；未设或书籍信息读不出为 null */
    targetWords: number | null

    /** 单章目标字数（outline.toml `[story] chapter_words`）；未设为 null */
    chapterTargetWords: number | null

    /** 按阅读结构实际正文统计的全书字数（含没有计划的正文章；不重复累计） */
    totalWords:   number
    chapterCount: number
    sceneCount:   number

    /** 计划章指标；chapters.toml 存在但读不出为 null */
    plan: ProgressPlanStatsDto | null

    /** 已声明的卷（outline.toml `[[volumes]]`）；未分卷不在这里，由行的 volumeOrder = 0 表达 */
    volumes: ProgressVolumeDto[]

    /** 全部行，一行一章、不重复：先按卷（未分卷最后），卷内先计划章（按计划序号）再无计划的正文章（按阅读序） */
    chapters: ProgressChapterDto[]

    /** 统计不完整 / 计划与正文对不上的提示 */
    warnings: ProgressWarningDto[]

    /** false = 有片段读不出，全书与相关章的字数偏少 */
    complete: boolean
}

/** 一批片段变更之后受影响场景的最新字数（scene_words_for_fragments：只读这些场景的片段） */
export interface SceneWordsEntryDto {
    sceneId:   string
    chapterId: string

    /** structure 里列出的片段数（含读不出的） */
    fragmentCount: number
    wordCount:     number
}

export interface SceneWordsReportDto {

    /** 每个受影响场景一条（去重，阅读序） */
    scenes: SceneWordsEntryDto[]

    /** 不在阅读结构任何场景里的片段（孤儿文件 / 已从结构移除） */
    unknownFragmentIds: string[]

    /** 列在结构里但读不出的片段（对应场景的字数偏少） */
    unreadableFragmentIds: string[]
}

// ============================================================================
// invoke 封装 — 统一错误为 Error
// ============================================================================

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    try {
        return await invoke<T>(cmd, args)
    }
    catch(err) {
        throw new Error(typeof err === 'string' ? err : String(err), { cause: err })
    }
}

// ── 项目 ────────────────────────────────────────────────────
export const api = {
    createProject(parentDir: string, bookName: string) {
        return call<string>('create_project', { parentDir, bookName })
    },
    openProject(root: string) {
        return call<WorkspaceDto>('open_project', { root })
    },
    refreshWorkspace(root: string) {
        return call<WorkspaceDto>('refresh_workspace', { root })
    },
    peekProjects(roots: string[]) {
        return call<PeekEntryDto[]>('peek_projects', { roots })
    },

    // ── 结构 ──────────────────────────────────────────────
    createChapter(root: string, title: string) {
        return call<ChapterDto>('create_chapter', { root, title })
    },
    renameChapter(root: string, chapterId: string, title: string) {
        return call<void>('rename_chapter', { root, chapterId, title })
    },
    deleteChapter(root: string, chapterId: string) {
        return call<void>('delete_chapter', { root, chapterId })
    },
    createScene(root: string, chapterId: string, title: string, pov?: string | null) {
        return call<SceneDetailDto>('create_scene', { root, chapterId, title, pov: pov ?? null })
    },
    renameScene(root: string, sceneId: string, title: string) {
        return call<void>('rename_scene', { root, sceneId, title })
    },
    deleteScene(root: string, sceneId: string) {
        return call<void>('delete_scene', { root, sceneId })
    },
    updateScene(root: string, sceneId: string, patch: ScenePatch) {
        return call<string[]>('update_scene', { root, sceneId, patch })
    },
    getScene(root: string, sceneId: string) {
        return call<SceneDetailDto>('get_scene', { root, sceneId })
    },

    /** 全书故事时间线索引（一次返回；含排序、分组与统计，前端不自行解析历法） */
    timelineOverview(root: string) {
        return call<TimelineOverviewDto>('timeline_overview', { root })
    },

    /** 设置场景故事时间；anchor/gap 传 undefined / null = 不改，'' = 清除 */
    setSceneStoryTime(root: string, sceneId: string, anchor?: string | null, gap?: string | null) {
        return call<StoryTimeDto | null>('set_scene_story_time', { root, sceneId, anchor: anchor ?? null, gap: gap ?? null })
    },

    /** 整章连读：章内全部场景正文合并（阅读视图用，只读） */
    readChapter(root: string, chapterId: string) {
        return call<ChapterReadDto>('read_chapter', { root, chapterId })
    },
    insertFragment(root: string, sceneId: string, afterId: string | null, text: string) {
        return call<FragmentDto>('insert_fragment', { root, sceneId, afterId, text })
    },
    writeFragment(root: string, fragmentId: string, text: string, expected: string) {
        return call<FragmentWrite>('write_fragment', { root, fragmentId, text, expected })
    },

    /** 解决保存冲突：写闸内按用户看到的磁盘版本（expectedDisk，null=已删）再次核对 */
    resolveFragmentConflict(
        root: string,
        fragmentId: string,
        sceneId: string | null,
        choice: ConflictChoice,
        text: string,
        expectedDisk: string | null,
        originalLocal?: string,
    ) {
        return call<FragmentResolve>('resolve_fragment_conflict', { root, fragmentId, sceneId, choice, text, expectedDisk, originalLocal })
    },
    deleteFragment(root: string, sceneId: string, fragmentId: string) {
        return call<void>('delete_fragment', { root, sceneId, fragmentId })
    },
    moveFragment(root: string, sceneId: string, fragmentId: string, newIndex: number) {
        return call<void>('move_fragment', { root, sceneId, fragmentId, newIndex })
    },

    /** 为片段设置/更新锚点（同实体更新 role）；返回落盘后的权威锚点集 */
    setFragmentAnchor(root: string, fragmentId: string, entityId: string, role: string) {
        return call<AnchorDto[]>('set_fragment_anchor', { root, fragmentId, entityId, role })
    },

    /** 移除片段上某实体的锚点；返回落盘后的权威锚点集 */
    removeFragmentAnchor(root: string, fragmentId: string, entityId: string) {
        return call<AnchorDto[]>('remove_fragment_anchor', { root, fragmentId, entityId })
    },
    fragmentVersions(root: string, fragmentId: string) {
        return call<FragmentVersionDto[]>('fragment_versions', { root, fragmentId })
    },

    /** 已删片段找回列表（凭 tombstone + 版本历史，恢复入口用） */
    deletedFragments(root: string) {
        return call<DeletedFragmentDto[]>('deleted_fragments', { root })
    },
    fragmentVersionRead(root: string, fragmentId: string, timestamp: number) {
        return call<string>('fragment_version_read', { root, fragmentId, timestamp })
    },
    fragmentRestoreVersion(root: string, fragmentId: string, timestamp: number) {
        return call<FragmentDto>('fragment_restore_version', { root, fragmentId, timestamp })
    },

    /** 版本差异；oldTs/newTs 传 null 表示当前磁盘内容 */
    fragmentVersionDiff(
        root: string,
        fragmentId: string,
        oldTs: number | null,
        newTs: number | null,
    ) {
        return call<FragmentDiffLineDto[]>('fragment_version_diff', {
            root,
            fragmentId,
            oldTs,
            newTs,
        })
    },

    /** 线索认知矩阵：行=观察者、列=线索、格=最新认知 */
    threadKnowledgeMatrix(root: string) {
        return call<KnowledgeMatrixDto>('thread_knowledge_matrix', { root })
    },

    /** 伏笔追踪看板（只读）：全书线索的活动与沉寂分析。参照位置由调用方明确给出——
     *  referenceScene（当前场景所在章）优先，其次 referenceChapter；都为 null = 没有参照 */
    threadBoardOverview(root: string, referenceScene: string | null, referenceChapter: string | null) {
        return call<ThreadBoardOverviewDto>('thread_board_overview', { root, referenceScene, referenceChapter })
    },
    statsSummary(root: string) {
        return call<WordStatsSummaryDto>('stats_summary', { root })
    },
    statsSetGoal(root: string, goal: number) {
        return call<void>('stats_set_goal', { root, goal })
    },
    statsSyncClock(root: string, tzOffsetMin: number) {
        return call<void>('stats_sync_clock', { root, tzOffsetMin })
    },
    aiLedgerSummary(root: string) {
        return call<AiLedgerSummaryDto>('ai_ledger_summary', { root })
    },

    // ── 实体 / 关系 ───────────────────────────────────────
    createEntity(root: string, kind: EntityKind, name: string) {
        return call<EntityDto>('create_entity', { root, kind, name })
    },
    deleteEntity(root: string, entityId: string) {
        return call<void>('delete_entity', { root, entityId })
    },
    saveEntity(root: string, entity: EntityDto) {
        return call<EntityDto>('save_entity', { root, entity })
    },
    mergeEntities(root: string, fromEntityId: string, intoEntityId: string) {
        return call<string>('merge_entities', { root, fromEntityId, intoEntityId })
    },
    resolveUnresolved(
        root: string,
        fragmentId: string,
        quote: string,
        action: 'create' | 'ignore' | 'merge',
        opts?: { targetEntityId?: string; name?: string; kind?: EntityKind },
    ) {
        return call<string>('resolve_unresolved', {
            root,
            fragmentId,
            quote,
            action,
            targetEntityId: opts?.targetEntityId,
            name:           opts?.name,
            kind:           opts?.kind,
        })
    },

    /** 批量忽略未锚定指代；refs 为 [fragmentId, quote] 数组 */
    ignoreUnresolvedRefs(root: string, refs: [string, string][]) {
        return call<string>('ignore_unresolved_refs', { root, refs })
    },

    /** 批量删除未锚定指代记录（仅清台账；正文仍含该 quote 时下次锚定会重新出现） */
    deleteUnresolvedRefs(root: string, refs: [string, string][]) {
        return call<string>('delete_unresolved_refs', { root, refs })
    },
    addRelation(root: string, from: string, to: string, relation: string) {
        return call<RelationDto>('add_relation', { root, from, to, relation })
    },
    removeRelation(root: string, relationId: string) {
        return call<void>('remove_relation', { root, relationId })
    },

    /** 更新关系生效区间；null = 清除该边界（无界） */
    updateRelation(
        root: string,
        relationId: string,
        validFromScene: string | null,
        validUntilScene: string | null,
    ) {
        return call<RelationDto>('update_relation', {
            root,
            relationId,
            validFromScene,
            validUntilScene,
        })
    },

    // ── 叙事线索 ──────────────────────────────────────────
    createThread(
        root: string,
        title: string,
        description: string,
        priority: string,
        dueVolume?: number | null,
    ) {
        return call<ThreadDto>('create_thread', {
            root,
            title,
            description,
            priority,
            dueVolume: dueVolume ?? null,
        })
    },
    updateThread(
        root: string,
        threadId: string,
        patch: {
            title?:       string
            description?: string
            goal?:        string
            priority?:    string

            /** 可见性范围：reader（明线）/ pov（暗线） */
            scope?: string

            /** 传 0 表示清除（恢复全书长线） */
            dueVolume?: number
        },
    ) {
        return call<void>('update_thread', { root, threadId, ...patch })
    },
    deleteThread(root: string, threadId: string) {
        return call<void>('delete_thread', { root, threadId })
    },

    /** 推进线索叙事状态（埋下/揭示/回收/放弃）；前三个需场景锚点，单向不可回退 */
    advanceThread(root: string, threadId: string, status: string, sceneId: string | null) {
        return call<ThreadDto>('advance_thread', { root, threadId, status, sceneId })
    },

    /** 手动记录线索可见性；observer 为 reader/author/omniscient 或实体 ID（c_xx/o_xx） */
    setThreadKnowledge(
        root: string,
        threadId: string,
        observer: string,
        state: string | 'known' | 'suspected' | 'unknown',
        sceneId: string,
    ) {
        return call<void>('set_thread_knowledge', { root, threadId, observer, state, sceneId })
    },

    /** 删除线索可见性记录；sceneId 省略删整条观察者记录 */
    removeThreadKnowledge(root: string, threadId: string, observer: string, sceneId?: string) {
        return call<void>('remove_thread_knowledge', {
            root,
            threadId,
            observer,
            sceneId: sceneId ?? null,
        })
    },

    // ── 知识断言 ──────────────────────────────────────────
    /** 断言列表 + 可作证据的片段清单 */
    listKnowledge(root: string) {
        return call<KnowledgeDto>('list_knowledge', { root })
    },

    /** 手动添加断言；evidenceFragment 传片段 ID 时自动登记证据条目 */
    addAssertion(
        root: string,
        subject: string,
        predicate: string,
        object: string,
        evidenceFragment?: string,
    ) {
        return call<AssertionOutcomeDto>('add_assertion', {
            root,
            subject,
            predicate,
            object,
            evidenceFragment: evidenceFragment ?? null,
        })
    },

    /** 原地更新断言（保留 ID/状态/来源/有效期）；evidenceFragment 传片段 ID 时登记并追加证据，不传则保留现有证据 */
    updateAssertion(
        root: string,
        assertionId: string,
        subject: string,
        predicate: string,
        object: string,
        evidenceFragment?: string,
    ) {
        return call<AssertionOutcomeDto>('update_assertion', {
            root,
            assertionId,
            subject,
            predicate,
            object,
            evidenceFragment: evidenceFragment ?? null,
        })
    },

    /** 移除断言上的证据引用（按片段 ID）；证据条目不再被引用时级联删除 */
    removeAssertionEvidence(root: string, assertionId: string, fragmentId: string) {
        return call<void>('remove_assertion_evidence', { root, assertionId, fragmentId })
    },

    /** 修改断言状态：active / superseded / contradicted */
    setAssertionStatus(root: string, assertionId: string, status: string) {
        return call<void>('set_assertion_status', { root, assertionId, status })
    },
    deleteAssertion(root: string, assertionId: string) {
        return call<void>('delete_assertion', { root, assertionId })
    },

    // ── 世界观 ────────────────────────────────────────────
    getWorldview(root: string) {
        return call<WorldviewDto>('get_worldview', { root })
    },
    saveWorldview(root: string, worldview: WorldviewDto) {
        return call<void>('save_worldview', { root, worldview })
    },

    // ── 提示词自定义 ─────────────────────────────────────
    /** 列出全部可自定义提示词（meta + 内置全文 + 当前覆盖） */
    listPrompts(root: string) {
        return call<PromptDto[]>('list_prompts', { root })
    },

    /** 保存项目覆盖（后端校验 id / 占位符） */
    savePrompt(root: string, id: string, content: string) {
        return call<void>('save_prompt', { root, id, content })
    },

    /** 删除覆盖恢复内置；返回覆盖文件是否原本存在 */
    resetPrompt(root: string, id: string) {
        return call<boolean>('reset_prompt', { root, id })
    },

    // ── 书籍信息 ─────────────────────────────────────────
    /** 读取书籍信息（手动项目无 outline.toml 时返回空值） */
    getBookMeta(root: string) {
        return call<BookMetaDto>('get_book_meta', { root })
    },

    /** 保存书籍信息（仅替换表单字段，其余保留） */
    saveBookMeta(root: string, meta: BookMetaDto) {
        return call<void>('save_book_meta', { root, meta })
    },

    // ── 章节脉络 ──────────────────────────────────────────
    getChapterOutline(root: string) {
        return call<ChaptersOutlineDto>('get_chapter_outline', { root })
    },
    saveChapterOutline(root: string, outline: ChaptersOutlineDto) {
        return call<void>('save_chapter_outline', { root, outline })
    },

    // ── 编译 / 导出 ───────────────────────────────────────
    compileProject(root: string) {
        return call<CompileDto>('compile_project', { root })
    },

    /** 诊断规则管理：全部可配规则的真实生效状态（读） */
    compilerRules(root: string) {
        return call<CompilerRuleDto[]>('compiler_rules', { root })
    },

    /** 诊断规则管理：关闭/恢复一条规则；返回落盘后的最新规则列表 */
    setCompilerRule(root: string, ruleId: string, enabled: boolean) {
        return call<CompilerRuleDto[]>('set_compiler_rule', { root, ruleId, enabled })
    },

    /** 单条诊断忽略：全部例外及当前状态（读；问题消失的条目 active=false） */
    listIgnoredDiagnostics(root: string) {
        return call<IgnoreListDto>('list_ignored_diagnostics', { root })
    },

    /** 单条诊断忽略：按稳定键忽略一条非 Error 诊断（须填非空原因）；成功返回最新列表 */
    ignoreDiagnostic(root: string, request: IgnoreDiagnosticRequest) {
        return call<IgnoreListDto>('ignore_diagnostic', { root, request })
    },

    /** 单条诊断忽略：撤销一条例外；成功返回最新列表 */
    restoreIgnoredDiagnostic(root: string, id: string) {
        return call<IgnoreListDto>('restore_ignored_diagnostic', { root, id })
    },
    exportMarkdown(
        root: string,
        includeAppendix: boolean,
        sceneTitles: boolean,
        chapterNumbering: boolean,
    ) {
        return call<ExportOutputDto>('export_markdown', {
            root,
            includeAppendix,
            sceneTitles,
            chapterNumbering,
        })
    },
    exportChapters(
        root: string,
        includeAppendix: boolean,
        sceneTitles: boolean,
        chapterNumbering: boolean,
    ) {
        return call<ChapterFileDto[]>('export_chapters', {
            root,
            includeAppendix,
            sceneTitles,
            chapterNumbering,
        })
    },
    exportTxt(
        root: string,
        includeAppendix: boolean,
        sceneTitles: boolean,
        chapterNumbering: boolean,
        paragraphIndent: boolean,
    ) {
        return call<ExportOutputDto>('export_txt', {
            root,
            includeAppendix,
            sceneTitles,
            chapterNumbering,
            paragraphIndent,
        })
    },
    exportChaptersTxt(
        root: string,
        includeAppendix: boolean,
        sceneTitles: boolean,
        chapterNumbering: boolean,
        paragraphIndent: boolean,
    ) {
        return call<ChapterFileDto[]>('export_chapters_txt', {
            root,
            includeAppendix,
            sceneTitles,
            chapterNumbering,
            paragraphIndent,
        })
    },

    /** 导出为单个可离线阅读的 HTML（整本，含目录与内嵌样式；本轮不分章） */
    exportHtml(root: string, includeAppendix: boolean, sceneTitles: boolean, chapterNumbering: boolean) {
        return call<ExportOutputDto>('export_html', { root, includeAppendix, sceneTitles, chapterNumbering })
    },

    // ── 全书审稿 ──────────────────────────────────────────
    /** 审稿总览：编译项目 + 场景索引 → 统计 / 卷章分布 / 问题清单（与诊断面板同一编译管线） */
    reviewOverview(root: string) {
        return call<ReviewOverviewDto>('review_overview', { root })
    },

    /** 审稿报告（Markdown）：issueKeys 为 null = 全书报告；否则只列这些稳定键的问题（当前筛选结果） */
    reviewReport(root: string, issueKeys: string[] | null) {
        return call<ExportOutputDto>('review_report', { root, issueKeys })
    },
    writeTextFile(path: string, content: string) {
        return call<void>('write_text_file', { path, content })
    },

    // ── AI ────────────────────────────────────────────────
    getAiConfig() {
        return call<AiConfigDto>('get_ai_config')
    },
    setAiConfig(config: AiConfigDto) {
        return call<void>('set_ai_config', { config })
    },

    /** 内置服务商预设 */
    providerPresets() {
        return call<ProviderPresetDto[]>('provider_presets')
    },

    /** 拉取模型列表（用编辑中的档案参数，不必先保存） */
    /** 测试档案连通性（先试零消耗的模型列表，失败退最小生成调用） */
    aiTestProfile(profile: AiProfileDto) {
        return call<ProfileTestRecordDto>('ai_test_profile', { profile })
    },
    aiListModels(
        provider: string,
        apiUrl: string | null,
        apiUrlFull: boolean,
        apiKey: string | null,
    ) {
        return call<string[]>('ai_list_models', { provider, apiUrl, apiUrlFull, apiKey })
    },

    /** 流式续写：增量与完成信号均经 Channel 推送（done.text 为新段落 id 逗号分隔），
   *  返回 Promise 作兜底；两条通路谁先到谁生效 */
    aiWriteScene(
        root: string,
        sceneId: string,
        instruction: string | null,
        onEvent: (msg: WriteStreamMsg) => void,
    ) {
        const channel = new Channel<WriteStreamMsg>()
        channel.onmessage = onEvent

        return call<AiWriteResultDto>('ai_write_scene', {
            root,
            sceneId,
            instruction,
            onEvent: channel,
        })
    },

    /** 行内补全结果（幽灵补全，不落盘） */
    aiCompleteFragment(
        root: string,
        fragmentId: string,
        before: string,
        after: string | null,
        onDelta: (delta: string) => void,
    ) {
        const channel = new Channel<WriteStreamMsg>()
        channel.onmessage = msg => {
            if (msg.kind === 'delta') onDelta(msg.text)
        }

        return call<AiCompleteResultDto>('ai_complete_fragment', {
            root,
            fragmentId,
            before,
            after,
            onEvent: channel,
        })
    },

    /** 取消进行中的行内补全（继续打字 / 关闭幽灵时） */
    aiCompleteCancel() {
        return call<boolean>('ai_complete_cancel')
    },

    /** AI 味检测（单片段 / 整场景 / 整章），结果结构化回传 */
    aiCheck(root: string, scope: 'chapter' | 'fragment' | 'scene', id: string) {
        return call<AiCheckResultDto>('ai_check', { root, scope, id })
    },

    /** AI 理解锚定单片段（指代消解补锚，合并语义保留手动锚点） */
    aiAnchorFragment(root: string, fragmentId: string) {
        return call<AnchorApplyResultDto>('ai_anchor_fragment', { root, fragmentId })
    },

    /** 定位片段所属场景（审校报告精确跳转用） */
    sceneOfFragment(root: string, fragmentId: string) {
        return call<string>('scene_of_fragment', { root, fragmentId })
    },

    /** 全书正文关键词检索（按阅读顺序返回命中片段与上下文摘录） */
    searchText(root: string, query: string) {
        return call<SearchHitDto[]>('search_text', { root, query })
    },

    // ── 全书查找替换（RFC-0020）：计划在后端计算并保管，执行只回传 planId 与勾选项 ──
    /** 预览（只读，不改正文）：完整匹配集合、上下文与影响范围 */
    replacePreview(root: string, options: MatchOptionsDto, scope: ReplaceScopeDto) {
        return call<ReplacePlanDto>('replace_preview', { root, options, scope })
    },

    /** 执行：matchIds 为 null = 全部匹配项；后端按指纹复核计划，过期返回 stale */
    replaceExecute(root: string, planId: string, matchIds: string[] | null) {
        return call<ExecuteOutcomeDto>('replace_execute', { root, planId, matchIds })
    },

    /** 撤销一笔已完成的替换（全有或全无；内容已被继续修改则 conflict） */
    replaceUndo(root: string, batchId: string) {
        return call<UndoOutcomeDto>('replace_undo', { root, batchId })
    },

    /** 批量替换历史（按时间倒序，含未完成批次） */
    replaceBatches(root: string) {
        return call<BatchSummaryDto[]>('replace_batches', { root })
    },
    replaceBatchDetail(root: string, batchId: string) {
        return call<BatchDetailDto>('replace_batch_detail', { root, batchId })
    },

    /** 恢复未完成批次：续做或回退 */
    replaceRecover(root: string, batchId: string, action: RecoverActionDto) {
        return call<RecoverOutcomeDto>('replace_recover', { root, batchId, action })
    },

    /** Agent 对话：步骤经回调实时推送 */
    agentChat(
        root: string,
        sessionId: string,
        message: string,
        onEvent: (ev: AgentEventDto) => void,
    ) {
        const channel = new Channel<AgentEventDto>()
        channel.onmessage = onEvent

        return call<AgentTraceDto>('agent_chat', { root, sessionId, message, onEvent: channel })
    },
    agentRespond(sessionId: string, answer: string) {
        return call<boolean>('agent_respond', { sessionId, answer })
    },
    agentCancel(sessionId: string) {
        return call<boolean>('agent_cancel', { sessionId })
    },
    agentDropSession(sessionId: string) {
        return call<void>('agent_drop_session', { sessionId })
    },

    // ── 妙笔会话历史 ─────────────────────────────────────
    chatList(root: string) {
        return call<ChatMetaDto[]>('chat_list', { root })
    },
    chatLoad(root: string, id: string) {
        return call<ChatFileDto>('chat_load', { root, id })
    },
    chatSave(root: string, chat: ChatFileDto) {
        return call<void>('chat_save', { root, chat })
    },
    chatDelete(root: string, id: string) {
        return call<void>('chat_delete', { root, id })
    },

    // ── Git 版本档案 ────────────────────────────────────────
    gitStatus(root: string) {
        return call<GitStatusDto>('git_status', { root })
    },
    gitInit(root: string) {
        return call<GitStatusDto>('git_init', { root })
    },
    gitCommit(root: string, message?: string) {
        return call<GitCommitResultDto>('git_commit', { root, message: message ?? null })
    },
    gitLog(root: string, limit?: number) {
        return call<GitCommitDto[]>('git_log', { root, limit: limit ?? 50 })
    },
    gitRestore(root: string, commitId: string) {
        return call<GitCommitResultDto>('git_restore', { root, commitId })
    },

    /** 文件级改动统计：from → to（to 省略为对比工作区未存档改动） */
    gitDiffSummary(root: string, from: string, to: string | null) {
        return call<GitDiffFileDto[]>('git_diff_summary', { root, from, to })
    },

    /** 单文件 diff 明细（hunk + 增删行） */
    gitDiffFile(root: string, from: string, to: string | null, path: string) {
        return call<GitDiffDetailDto>('git_diff_file', { root, from, to, path })
    },

    // ── AI 建书（分步向导）──────────────────────────────────
    /** 第 1 步：构思候选（3 个方向） */
    aiBookConcepts(options: BookCreationOptionsDto) {
        return call<BookConceptDto[]>('ai_book_concepts', { options })
    },

    /** 第 2 步：确认概念后建项目，返回根目录 */
    createBookProject(parentDir: string, concept: BookConceptDto, options: BookCreationOptionsDto) {
        return call<string>('create_book_project', { parentDir, concept, options })
    },

    /** 第 3 步：生成设定草稿（可编辑，保存前不落盘；调用记入项目 AI 账本） */
    aiBookWorld(root: string, concept: BookConceptDto, options: BookCreationOptionsDto) {
        return call<WorldDraftDto>('ai_book_world', { root, concept, options })
    },

    /** 第 3 步确认：保存设定 */
    saveBookWorld(root: string, draft: WorldDraftDto) {
        return call<WorldSaveReportDto>('save_book_world', { root, draft })
    },

    /** 第 4 步 / 续排：生成下一批章节脉络草稿 */
    aiBookOutlineBatch(root: string, count: number) {
        return call<OutlineBatchDraftDto>('ai_book_outline_batch', { root, count })
    },

    /** 保存章节批次（追加 chapters.toml） */
    saveBookOutlineBatch(root: string, draft: OutlineBatchDraftDto) {
        return call<number>('save_book_outline_batch', { root, draft })
    },
    aiBookCancel() {
        return call<boolean>('ai_book_cancel')
    },

    // ── 逐章成书流水线 ─────────────────────────────────────
    /** 运行流水线：事件经 Channel 推送（delta 为正文增量），返回值作兜底 */
    workflowRun(
        root: string,
        action: 'approve' | 'rewrite' | 'run' | 'skip',
        targetWords: number | null,
        maxChapters: number | null,
        onEvent: (ev: WorkflowEventDto) => void,
    ) {
        const channel = new Channel<WorkflowEventDto>()
        channel.onmessage = onEvent

        return call<WorkflowReportDto>('workflow_run', {
            root,
            action,
            targetWords,
            maxChapters,
            onEvent: channel,
        })
    },
    workflowCancel() {
        return call<boolean>('workflow_cancel')
    },
    workflowStatus(root: string) {
        return call<WorkflowStateDto>('workflow_status', { root })
    },
    chapterProgress(root: string) {
        return call<ChapterProgressDto[]>('chapter_progress', { root })
    },

    // ── 写作进度看板（只读） ───────────────────────────────
    /** 整份进度快照：计划与正文按 chapterId 关联；后端在线程池里读，不占主线程 */
    progressOverview(root: string) {
        return call<ProgressOverviewDto>('progress_overview', { root })
    },

    /** 一批片段变更后受影响场景的最新字数（只读这些场景，不扫全书） */
    sceneWordsForFragments(root: string, fragmentIds: string[]) {
        return call<SceneWordsReportDto>('scene_words_for_fragments', { root, fragmentIds })
    },

    // ── MCP 服务（外部 Agent 接入）─────────────────────────
    /** 启动 MCP HTTP 服务（幂等；项目/参数变化时后端自动重启） */
    mcpServerStart(root: string, port: number, readOnly: boolean) {
        return call<McpServerStatusDto>('mcp_server_start', { root, port, readOnly })
    },
    mcpServerStop() {
        return call<void>('mcp_server_stop')
    },
    mcpServerStatus() {
        return call<McpServerStatusDto>('mcp_server_status')
    },

    // ── 文件监听（RFC-0019：磁盘 → 前端实时同步）─────────────
    /** 启动项目文件监听（幂等；项目变化时后端自动停旧启新） */
    watchStart(root: string) {
        return call<WatchStatusDto>('watch_start', { root })
    },
    watchStop() {
        return call<void>('watch_stop')
    },
    watchStatus() {
        return call<WatchStatusDto>('watch_status')
    },
}

// ============================================================================
// 文件监听事件订阅（RFC-0019 §6.4/§6.5）
// ============================================================================

/** 订阅磁盘变更批次（files 为相对项目的 '/' 分隔路径）；返回取消订阅 */
export function onFsChanged(cb: (files: string[]) => void): Promise<() => void> {
    return listen<FsChangedEvent>('project-fs-changed', e => cb(e.payload.files))
}

/** 订阅监听状态迁移（running/retrying/stopped）；返回取消订阅 */
export function onWatchState(cb: (st: WatchStatusDto) => void): Promise<() => void> {
    return listen<WatchStatusDto>('project-watch-state', e => cb(e.payload))
}

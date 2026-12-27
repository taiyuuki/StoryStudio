<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import ProgressChapterRow from './ProgressChapterRow.vue'
import type { ProgressChapterDto, ProgressOverviewDto, ProgressVolumeDto, ProgressWarningDto } from '@/api/backend'

// 写作进度看板 — 只读分析的纯展示组件：全书概览（字数与计划是两种独立指标，
// 互不推断）、按卷的章节表、状态筛选与「继续写作」入口。数据全部来自
// progress_overview 的只读快照：概览数字直接用 DTO 字段（不前端重算、不逐行
// 累计），筛选只影响行的显示；这里不调 api、不碰 store、不提供任何写操作，
// 加载编排与右栏接入由上层完成。
//
// 长书策略：默认只展开当前场景所在卷（没有当前场景则展开第一卷），其余折叠，
// 初次渲染量与展开行数成正比；筛选状态下匹配行全部展开。卷头不做逐行汇总。
const props = defineProps<{

    /** null = 还没有任何数据 */
    overview: ProgressOverviewDto | null

    /** 加载 / 重拉在途（有旧数据时仍显示旧数据并提示「正在更新」） */
    loading: boolean

    /** 非空 = 最近一次拉取失败；有旧数据时顶部横幅说明下面是旧数据 */
    error: string

    /** 数据已过期（文件变了还没重拉） */
    stale: boolean

    /** 当前正在编辑的场景 ID（所在行标「正在写」） */
    currentSceneId: string | null

    /** 当前场景尚未保存的草稿字数；null = 没有草稿（只做行内标注） */
    draftWords: number | null
}>()

const emit = defineEmits<{

    /** 「继续写作」——参数是该章目标场景的 ID */
    enter: [sceneId: string]

    /** 失败后重试 */
    retry: []

    /** 手动刷新 */
    refresh: []
}>()

// ── 状态筛选（只缩小行，不动概览数字） ────────────────────────
type StatusFilter = 'all' | 'completed' | 'none' | 'planned' | 'writing'

const FILTER_LABELS: Record<StatusFilter, string> = {
    all:       '全部',
    planned:   '待写',
    writing:   '写作中',
    completed: '已完成',
    none:      '无计划',
}

const FILTER_KEYS = Object.keys(FILTER_LABELS) as StatusFilter[]

const filter = ref<StatusFilter>('all')

const filterActive = computed(() => filter.value !== 'all')

/** 行的筛选归类：计划状态直通；没有计划（或状态读不出）归「无计划」 */
function statusOf(ch: ProgressChapterDto): StatusFilter {
    const st = ch.plan?.status

    return st === 'planned' || st === 'writing' || st === 'completed' ? st : 'none'
}

function rowMatched(ch: ProgressChapterDto): boolean {
    return filter.value === 'all' || statusOf(ch) === filter.value
}

/** 各筛选的行数（按全部行计，不受当前筛选影响） */
const filterCounts = computed<Record<StatusFilter, number>>(() => {
    const counts: Record<StatusFilter, number> = { all: 0, planned: 0, writing: 0, completed: 0, none: 0 }
    for (const ch of props.overview?.chapters ?? []) {
        counts.all += 1
        counts[statusOf(ch)] += 1
    }

    return counts
})

// ── 按卷分组 ──────────────────────────────────────────────
interface VolumeGroup {

    /** 折叠键（声明卷 'v<order>'；未分卷组 'loose'） */
    key:   string
    order: number

    /** 卷头标题（卷名，或「未分卷」） */
    name: string

    /** 卷 DTO；未分卷组为 null */
    volume:       ProgressVolumeDto | null
    chapterCount: number
    wordCount:    number
    rows:         ProgressChapterDto[]
}

/** 行键：有正文（在阅读序里）用章节 ID；无正文一律用计划序号——多条失效计划
 *  指向同一个不存在的章节时键不撞车，同名章也靠计划序号区分 */
function rowKey(ch: ProgressChapterDto): string {
    if (ch.readingIndex !== null) return ch.chapterId ?? `row-${ch.readingIndex}`

    return ch.plan ? `plan-${ch.plan.index}` : `row-${ch.title}`
}

/** 按卷分组：声明卷按卷序排，volumeOrder 不在已声明卷里的行（含 0）全归「未分卷」，
 *  排最后；组内行保持后端给的顺序 */
const groups = computed<VolumeGroup[]>(() => {
    const ov = props.overview
    if (!ov) return []
    const declared = new Set(ov.volumes.map(v => v.order))
    const byOrder = new Map<number, ProgressChapterDto[]>()
    for (const ch of ov.chapters) {
        const list = byOrder.get(ch.volumeOrder)
        if (list) list.push(ch)
        else byOrder.set(ch.volumeOrder, [ch])
    }
    const out: VolumeGroup[] = []
    for (const v of ov.volumes) {
        const rows = byOrder.get(v.order)
        if (!rows || rows.length === 0) continue
        out.push({ key: `v${v.order}`, order: v.order, name: v.name, volume: v, chapterCount: v.chapterCount, wordCount: v.wordCount, rows })
    }
    const looseRows = ov.chapters.filter(ch => ch.volumeOrder === 0 || !declared.has(ch.volumeOrder))
    if (looseRows.length > 0) {
        out.push({
            key:          'loose',
            order:        0,
            name:         '未分卷',
            volume:       null,
            chapterCount: looseRows.length,
            wordCount:    looseRows.reduce((s, r) => s + r.wordCount, 0),
            rows:         looseRows,
        })
    }

    return out
})

/** 展示中的卷与行：筛选命中的行；某卷没有命中行就整卷隐藏 */
const visibleGroups = computed<VolumeGroup[]>(() => groups.value
    .map(g => ({ ...g, rows: g.rows.filter(rowMatched) }))
    .filter(g => g.rows.length > 0))

const matchedCount = computed(() => visibleGroups.value.reduce((s, g) => s + g.rows.length, 0))

/** 当前场景所在行（父组件统一判断，行内不做跨行查找） */
function isRowCurrent(r: ProgressChapterDto): boolean {
    return props.currentSceneId !== null && r.scenes.some(s => s.id === props.currentSceneId)
}

// ── 卷折叠（长书默认只展开一卷） ──────────────────────────────
/** 用户手动展开过的卷（意图为「开」，优先于默认策略） */
const expandedVolumes = reactive(new Set<string>())

/** 用户手动收起的卷（意图为「收」，优先于一切） */
const collapsedVolumes = reactive(new Set<string>())

/** 默认展开的卷：当前场景所在卷；没有当前场景则第一卷 */
const defaultKey = computed<string | null>(() => {
    const gs = groups.value
    if (gs.length === 0) return null
    if (props.currentSceneId !== null) {
        const hit = gs.find(g => g.rows.some(r => r.scenes.some(s => s.id === props.currentSceneId)))
        if (hit) return hit.key
    }

    return gs[0]!.key
})

function volumeOpen(g: VolumeGroup): boolean {
    if (collapsedVolumes.has(g.key)) return false
    if (expandedVolumes.has(g.key)) return true

    // 没动过的卷：筛选状态下全部展开（匹配行都看得到）；否则按默认策略（初见只开一卷）
    if (filterActive.value) return true

    return g.key === defaultKey.value
}

function onVolumeToggle(g: VolumeGroup): void {
    if (volumeOpen(g)) {
        collapsedVolumes.add(g.key)
        expandedVolumes.delete(g.key)
    }
    else {
        expandedVolumes.add(g.key)
        collapsedVolumes.delete(g.key)
    }
}

// ── 全书概览（数字直接用 DTO 字段） ───────────────────────────
/** 字数进度百分比；未设目标为 null（不出百分比与差额） */
const wordPercent = computed<number | null>(() => {
    const ov = props.overview
    if (!ov || ov.targetWords === null || ov.targetWords <= 0) return null

    return Math.round(ov.totalWords / ov.targetWords * 100)
})

const isOverTarget = computed(() => {
    const ov = props.overview

    return ov !== null && ov.targetWords !== null && ov.totalWords > ov.targetWords
})

const wordDiffText = computed<string | null>(() => {
    const ov = props.overview
    if (!ov || ov.targetWords === null) return null
    const diff = ov.totalWords - ov.targetWords

    return diff >= 0 ? `超出 ${diff} 字` : `剩余 ${-diff} 字`
})

/** 进度条宽度：封顶 100%，真实比例看数字 */
const barWidth = computed(() =>
    wordPercent.value === null ? null : `${Math.min(100, wordPercent.value)}%`)

/** 该卷占全书目标的比例（可选指标；没设目标不出） */
function volumeShare(g: VolumeGroup): number | null {
    const ov = props.overview
    if (!ov || ov.targetWords === null || ov.targetWords <= 0 || g.wordCount <= 0) return null

    return Math.round(g.wordCount / ov.targetWords * 100)
}

// ── 提示 ──────────────────────────────────────────────────
const warningsOpen = ref(true)

const WARN_KIND_LABELS: Record<string, string> = {
    unreadable_fragment:        '片段读不出',
    missing_fragment:           '片段缺失',
    duplicate_fragment_binding: '片段重复引用',
    duplicate_plan_binding:     '计划重复绑定',
    dangling_plan_ref:          '计划指向失效',
    invalid_plan_status:        '计划状态非法',
    unknown_volume:             '卷未声明',
    plan_unreadable:            '计划读不出',
    meta_unreadable:            '书籍信息读不出',
}

function warnKindLabel(w: ProgressWarningDto): string {
    return WARN_KIND_LABELS[w.kind] ?? '提示'
}

/** 展开的计划行（行内「计划」详情），按行键记 */
const expandedPlans = reactive(new Set<string>())

function isPlanOpen(key: string): boolean {
    return expandedPlans.has(key)
}

function togglePlan(key: string): void {
    if (expandedPlans.has(key)) expandedPlans.delete(key)
    else expandedPlans.add(key)
}

// ── 整体状态 ──────────────────────────────────────────────
type ViewState = 'empty-book' | 'error' | 'idle' | 'loading' | 'no-match' | 'ready'

const viewState = computed<ViewState>(() => {
    const ov = props.overview
    if (!ov) return props.loading ? 'loading' : props.error ? 'error' : 'idle'
    if (ov.chapters.length === 0) return 'empty-book'
    if (filterActive.value && matchedCount.value === 0) return 'no-match'

    return 'ready'
})
</script>

<template>
  <section
    class="pw-view"
    data-view="progress-board"
    :data-state="viewState"
    aria-label="写作进度"
  >
    <!-- 顶栏：书名 + 面板名 + 刷新 -->
    <header class="pw-top">
      <div class="pw-title-row">
        <h2 class="pw-title">
          <span
            v-if="overview"
            class="pw-book"
          >{{ overview.bookTitle }}</span>
          <span class="pw-label">写作进度</span>
        </h2>
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="refresh"
          title="重新统计一遍全书进度"
          :disabled="loading"
          @click="emit('refresh')"
        >
          刷新
        </button>
      </div>
    </header>

    <!-- 更新失败但有旧数据：横幅说明下面是旧数据，可重试 -->
    <div
      v-if="overview && error"
      class="pw-banner"
      role="status"
      data-state="refresh-error"
    >
      <i class="fa-solid fa-circle-exclamation" />
      <p>更新失败，以下为旧数据：{{ error }}</p>
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="retry"
        :disabled="loading"
        @click="emit('retry')"
      >
        重试
      </button>
    </div>

    <!-- 有旧数据时的在途 / 过期小标记 -->
    <p
      v-if="overview && stale && !error"
      class="pw-mark"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />数据已变化，正在更新…
    </p>
    <p
      v-else-if="overview && loading"
      class="pw-mark"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />正在更新…
    </p>

    <!-- 首次加载 -->
    <div
      v-if="viewState === 'loading'"
      class="pw-state"
      data-state="loading"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />
      <p>正在统计…</p>
    </div>

    <!-- 首次加载失败：整屏重试 -->
    <div
      v-else-if="viewState === 'error'"
      class="pw-state"
      data-state="error"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>统计失败：{{ error }}</p>
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="retry"
        :disabled="loading"
        @click="emit('retry')"
      >
        重试
      </button>
    </div>

    <!-- 没有数据也不在途、无错：等待第一次统计 -->
    <div
      v-else-if="viewState === 'idle'"
      class="pw-state"
      data-state="idle"
    >
      <i class="fa-solid fa-feather" />
      <p>还没有统计数据</p>
      <span class="pw-state-sub">点右上角「刷新」试一次</span>
    </div>

    <template v-else-if="overview">
      <!-- 字数统计不完整：横幅说明字数偏少 -->
      <div
        v-if="!overview.complete"
        class="pw-banner is-incomplete"
        role="status"
      >
        <i class="fa-solid fa-triangle-exclamation" />
        <p>统计不完整：有片段读不出，字数偏少</p>
      </div>

      <!-- 全书概览：字数指标与计划指标并列，互不推断 -->
      <div class="pw-overview">
        <div
          class="pw-metric"
          data-metric="words"
        >
          <template v-if="overview.targetWords !== null">
            <p class="pw-metric-line">
              已写 <span class="pw-num">{{ overview.totalWords }}</span> / 目标 <span class="pw-num">{{ overview.targetWords }}</span> 字
            </p>
            <div
              class="pw-bar"
              role="progressbar"
              :aria-valuenow="wordPercent ?? undefined"
              aria-valuemin="0"
              aria-valuemax="100"
              aria-label="字数进度"
            >
              <div
                class="pw-bar-fill"
                :style="{ width: barWidth ?? undefined }"
              />
            </div>
            <p class="pw-metric-sub">
              <span
                class="pw-percent"
                :class="{ 'is-over': isOverTarget }"
              >{{ wordPercent }}%</span> · {{ wordDiffText }}
            </p>
          </template>
          <template v-else>
            <p class="pw-metric-line">
              已写 <span class="pw-num">{{ overview.totalWords }}</span> 字
              <span class="pw-no-target">未设目标</span>
            </p>
          </template>
        </div>
        <div
          class="pw-metric"
          data-metric="plan"
        >
          <template v-if="overview.plan">
            <p class="pw-metric-line">
              计划完成 <span class="pw-num">{{ overview.plan.completed }}</span> / <span class="pw-num">{{ overview.plan.total }}</span>
            </p>
            <p class="pw-metric-sub">
              已完成 {{ overview.plan.completed }} · 写作中 {{ overview.plan.writing }} · 待写 {{ overview.plan.planned }}
            </p>
          </template>
          <p
            v-else
            class="pw-metric-line is-missing"
          >
            计划进度不可用
          </p>
        </div>
        <p class="pw-scope">
          共 {{ overview.chapterCount }} 章 · {{ overview.sceneCount }} 场景
        </p>
      </div>

      <!-- 数据问题提示：默认逐条列出，可收起 -->
      <div
        v-if="overview.warnings.length > 0"
        class="pw-warn"
      >
        <button
          type="button"
          class="pw-warn-toggle"
          data-action="toggle-warnings"
          :aria-expanded="warningsOpen"
          aria-controls="pw-warnings"
          @click="warningsOpen = !warningsOpen"
        >
          <i class="fa-solid fa-triangle-exclamation" />
          <span>{{ overview.warnings.length }} 条提示</span>
          <span class="pw-warn-action">· {{ warningsOpen ? '收起' : '展开' }}</span>
        </button>
        <ul
          v-if="warningsOpen"
          id="pw-warnings"
          class="pw-warn-list"
        >
          <li
            v-for="(w, i) in overview.warnings"
            :key="i"
          >
            <span class="pw-warn-kind">{{ warnKindLabel(w) }}</span>{{ w.message }}
          </li>
        </ul>
      </div>

      <!-- 空书：既无章节也无计划，不提供自动创建 -->
      <div
        v-if="viewState === 'empty-book'"
        class="pw-state"
        data-state="empty-book"
      >
        <i class="fa-solid fa-feather" />
        <p>这本书还没有章节与计划</p>
        <span class="pw-state-sub">在工作台的章节面板建章、写计划之后，这里会摊开成进度看板</span>
      </div>

      <template v-else>
        <!-- 状态筛选（数量按全部行计） -->
        <div
          class="pw-filters"
          role="group"
          aria-label="状态筛选"
        >
          <button
            v-for="key in FILTER_KEYS"
            :key="key"
            type="button"
            class="pw-chip"
            :class="{ 'is-active': filter === key }"
            :aria-pressed="filter === key"
            :data-action="`filter-${key}`"
            @click="filter = key"
          >
            {{ FILTER_LABELS[key] }} {{ filterCounts[key] }}
          </button>
        </div>

        <!-- 筛选无匹配 -->
        <div
          v-if="viewState === 'no-match'"
          class="pw-state"
          data-state="no-match"
        >
          <i class="fa-solid fa-filter" />
          <p>没有匹配的章节</p>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="clear-filter"
            @click="filter = 'all'"
          >
            清空筛选
          </button>
        </div>

        <!-- 按卷的章节表 -->
        <template v-else>
          <section
            v-for="g in visibleGroups"
            :key="g.key"
            class="pw-volume"
            :data-volume-key="g.key"
          >
            <button
              type="button"
              class="pw-volume-head"
              data-action="toggle-volume"
              :data-volume-key="g.key"
              :aria-expanded="volumeOpen(g)"
              :aria-controls="`pw-vol-${g.key}`"
              @click="onVolumeToggle(g)"
            >
              <i
                class="fa-solid fa-angle-down pw-caret"
                :class="{ 'is-collapsed': !volumeOpen(g) }"
              />
              <span class="pw-volume-name">{{ g.name }}</span>
              <span class="pw-volume-meta">
                {{ g.chapterCount }} 章 · {{ g.wordCount }} 字<template v-if="volumeShare(g) !== null"> · 占 {{ volumeShare(g) }}%</template>
              </span>
            </button>
            <div
              v-if="volumeOpen(g)"
              :id="`pw-vol-${g.key}`"
              class="pw-volume-rows"
            >
              <ProgressChapterRow
                v-for="r in g.rows"
                :key="rowKey(r)"
                :row="r"
                :row-key="rowKey(r)"
                :chapter-target-words="overview.chapterTargetWords"
                :current="isRowCurrent(r)"
                :draft-words="isRowCurrent(r) ? draftWords : null"
                :plan-open="isPlanOpen(rowKey(r))"
                @enter="emit('enter', $event)"
                @toggle-plan="togglePlan(rowKey(r))"
              />
            </div>
          </section>
        </template>
      </template>
    </template>
  </section>
</template>

<style scoped lang="scss">
// 右栏宽度 300–600px（默认 360）：一切可换行、min-width: 0、不设固定宽度；
// 颜色全部走主题变量，暗色主题靠变量自动适配。小字强调色与伏笔看板同一调法
// （纯 token 过不了 AA，向正文墨色调两成）
.pw-view {
  flex: 1 1 auto;
  width: 100%;
  min-width: 0;
  display: flex;
  flex-direction: column;
  overflow-y: auto;
  background: var(--surface-solid);
  color: var(--ink-main);
  --pw-accent-ink: color-mix(in srgb, var(--ink-accent) 80%, var(--ink-main));
  --pw-danger-ink: color-mix(in srgb, var(--state-danger) 82%, var(--ink-main));
}

// ── 顶栏 ──────────────────────────────────────────────────
.pw-top {
  flex-shrink: 0;
  padding: 10px 14px 8px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 60%, transparent);
}

.pw-title-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 4px 10px;
  min-width: 0;
}

.pw-title {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 8px;
  min-width: 0;
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  letter-spacing: 0.08em;
  color: var(--ink-main);
}

.pw-book {
  min-width: 0;
  overflow-wrap: anywhere;
}

.pw-label {
  flex-shrink: 0;
  font-size: 11px;
  font-weight: normal;
  letter-spacing: 0.14em;
  color: var(--ink-muted);
}

// ── 横幅与小标记 ───────────────────────────────────────────
.pw-banner {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  flex-shrink: 0;
  padding: 6px 14px;
  border-bottom: 1px solid var(--divider);
  color: var(--pw-danger-ink);
  background: color-mix(in srgb, var(--state-danger) 8%, transparent);
  font-size: 11.5px;

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  p {
    flex: 1;
    min-width: 0;
    margin: 0;
    overflow-wrap: anywhere;
  }

  // 统计不完整是提醒不是错误：换警示色，措辞也轻一档
  &.is-incomplete {
    color: var(--ink-warning);
    background: color-mix(in srgb, var(--ink-warning) 10%, transparent);
  }
}

.pw-mark {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-shrink: 0;
  margin: 0;
  padding: 6px 14px;
  border-bottom: 1px dashed var(--divider);
  color: var(--ink-muted);
  font-size: 11px;
}

// ── 全书概览 ──────────────────────────────────────────────
.pw-overview {
  flex-shrink: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 8px 24px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--divider);
}

.pw-metric {
  flex: 1 1 200px;
  min-width: 0;
}

.pw-metric-line {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 5px;
  margin: 0;
  font-size: 12px;
  color: var(--ink-sec);
  overflow-wrap: anywhere;
}

.pw-num {
  font-size: 17px;
  font-weight: 600;
  color: var(--ink-main);
}

.pw-metric-sub {
  margin: 4px 0 0;
  font-size: 11.5px;
  color: var(--ink-muted);
  overflow-wrap: anywhere;
}

.pw-percent {
  color: var(--pw-accent-ink);
  font-weight: 600;

  // 超过目标：百分比换正向色（数字真实、条已封顶，颜色说明「多写了」）
  &.is-over {
    color: var(--ink-positive);
  }
}

.pw-no-target {
  flex-shrink: 0;
  padding: 0 6px;
  border: 1px dashed var(--ink-muted);
  border-radius: 6px;
  color: var(--ink-muted);
  font-size: 10.5px;
  white-space: nowrap;
}

.pw-metric-line.is-missing {
  color: var(--ink-muted);
  font-size: 11.5px;
}

.pw-bar {
  height: 6px;
  margin-top: 6px;
  border-radius: 3px;
  background: color-mix(in srgb, var(--ink-disabled) 22%, transparent);
  overflow: hidden;
}

.pw-bar-fill {
  height: 100%;
  min-width: 0;
  border-radius: 3px;
  background: var(--ink-accent);
  transition: width 0.3s ease;
}

.pw-scope {
  flex-basis: 100%;
  margin: 0;
  font-size: 10.5px;
  color: var(--ink-disabled);
}

// ── 提示列表 ──────────────────────────────────────────────
.pw-warn {
  flex-shrink: 0;
  background: color-mix(in srgb, var(--ink-warning) 8%, transparent);
  border-bottom: 1px solid var(--divider);
}

.pw-warn-toggle {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 6px 14px;
  border: none;
  background: transparent;
  color: var(--ink-warning);
  font-family: inherit;
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  &:hover {
    background: color-mix(in srgb, var(--ink-warning) 12%, transparent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.pw-warn-action {
  color: var(--ink-muted);
}

.pw-warn-list {
  margin: 0;
  padding: 2px 14px 8px 14px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 11.5px;
  color: var(--ink-sec);

  li {
    overflow-wrap: anywhere;
  }
}

.pw-warn-kind {
  margin-right: 7px;
  padding: 0 6px;
  border: 1px solid color-mix(in srgb, var(--ink-warning) 45%, transparent);
  border-radius: 6px;
  color: var(--ink-warning);
  font-size: 10px;
  white-space: nowrap;
}

// ── 筛选 chips ────────────────────────────────────────────
.pw-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  padding: 8px 14px;
  border-bottom: 1px solid var(--divider);
}

.pw-chip {
  display: inline-flex;
  align-items: center;
  height: 24px;
  padding: 0 9px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  &:hover {
    background: var(--surface-2);
    color: var(--ink-main);
  }

  &.is-active {
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
    color: var(--pw-accent-ink);
    font-weight: 600;
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}

// ── 卷区块 ────────────────────────────────────────────────
.pw-volume {
  flex-shrink: 0;
  border-bottom: 1px solid var(--divider);
}

.pw-volume-head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 8px;
  width: 100%;
  padding: 8px 14px;
  border: none;
  background: transparent;
  color: var(--ink-main);
  font-family: inherit;
  font-size: 12px;
  font-weight: 600;
  text-align: left;
  cursor: pointer;

  &:hover {
    background: color-mix(in srgb, var(--surface-2) 60%, transparent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.pw-caret {
  align-self: center;
  flex-shrink: 0;
  font-size: 10px;
  color: var(--ink-muted);
  transition: transform 0.15s;

  &.is-collapsed {
    transform: rotate(-90deg);
  }
}

.pw-volume-name {
  flex-shrink: 0;
  overflow-wrap: anywhere;
}

.pw-volume-meta {
  min-width: 0;
  font-size: 10.5px;
  font-weight: normal;
  color: var(--ink-muted);
  overflow-wrap: anywhere;
}

.pw-volume-rows {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 0 10px 10px;
}

// ── 整屏状态 ──────────────────────────────────────────────
.pw-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  flex-shrink: 0;
  padding: 32px 16px;
  color: var(--ink-muted);
  font-size: 13px;
  letter-spacing: 0.1em;
  text-align: center;

  > i {
    font-size: 26px;
    color: var(--ink-disabled);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
}

.pw-state-sub {
  font-size: 11.5px;
  letter-spacing: 0.04em;
  color: var(--ink-muted);
}

.ink-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>

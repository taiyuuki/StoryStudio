<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import ThreadTouchRow from './ThreadTouchRow.vue'
import {
    EMPTY_FILTER,
    STATUS_LABEL,
    boardCounts,
    boardViewState,
    chapterOptionLabel,
    dormantTitle,
    filterThreads,
    hasReference,
    latestLine,
    plannedText,
    referenceText,
    threadFilterLabel,
} from './threadBoard'
import type { BoardViewState, ThreadFilter } from './threadBoard'
import type { ThreadBoardOverviewDto, TimelineChapterDto } from '@/api/backend'

// 伏笔追踪看板 — 纯展示组件：作者在写某一章时，一眼找出尚未回收、长期没有动静的
// 线索，展开看每个触点，点触点跳回正文。
//
// 业务判断全部来自后端（thread_board_overview 一次带回：状态、沉寂、排序、阈值），
// 这里只做筛选与展示——不自行推导状态、不自行算沉寂、不重新排序、不加载任何数据、
// 不碰 store。加载编排与入口由上层接入（E）完成。
const props = defineProps<{

    /** null = 还没有数据 */
    overview: ThreadBoardOverviewDto | null

    /** 加载 / 重拉在途 */
    loading: boolean

    /** 加载失败原因（空串 = 没有错误）；有旧数据时 = 刷新失败 */
    error: string

    /** 数据过期（线索或章节变了还没重拉，或重拉失败） */
    stale: boolean

    /** 编辑器当前场景（参照由它而定；用于标注触点行） */
    currentSceneId: string | null
}>()

const emit = defineEmits<{

    /** 跳回正文——只对 located === true 的触点发 */
    enter: [sceneId: string]

    /** 重新加载 */
    retry: []

    /** 手动刷新 */
    refresh: []

    /** 用户选了参照章（没有参照时必选；有参照时也可换一章） */
    pickChapter: [chapterId: string]

    /** 关闭看板 */
    close: []
}>()

// ── 视图自己的临时状态 ──────────────────────────────────────
/** 筛选条件（只缩小列表，顺序沿用后端给的顺序） */
const filter = reactive<ThreadFilter>({ ...EMPTY_FILTER })

/** 展开着的线索卡（默认收起），按线索 ID 记。数据刷新（线索推进 / 认知修改触发的
 *  自动重拉）后同 ID 的卡仍保持展开——作者展开一张卡去推进线索，回来看板不应被
 *  收起；换书时由上层重新挂载组件（:key）来重置 */
const expanded = reactive(new Set<string>())

/** 索引警告是否展开 */
const warningsOpen = ref(false)

// ── 派生（全部经纯函数，组件只搬运） ────────────────────────
const visible = computed(() => props.overview ? filterThreads(props.overview.threads, filter) : [])

/** 主体该显示哪种内容（不含「刷新失败」横幅——横幅叠在主体上方，两者同时可见） */
const bodyState = computed<BoardViewState>(() => boardViewState(props.overview, props.loading, '', visible.value.length))

/** 根元素 data-state：七种互斥（refresh-error = 有旧数据但刷新失败） */
const viewState = computed<BoardViewState>(() => boardViewState(props.overview, props.loading, props.error, visible.value.length))

const chapters = computed<TimelineChapterDto[]>(() => props.overview?.chapters ?? [])

// 阈值不做前端兜底：业务判断全部来自共享查询，前端出现第二份常量会被当成标准
const thresholds = computed(() => props.overview?.thresholds)
const counts = computed(() => props.overview ? boardCounts(props.overview) : { total: 0, dormant: 0, main: 0, minor: 0 })
const warnings = computed<string[]>(() => props.overview?.warnings ?? [])

const hasRef = computed(() => props.overview ? hasReference(props.overview.reference) : false)
const refText = computed(() => props.overview ? referenceText(props.overview.reference, props.overview.chapters) : null)
const isSceneRef = computed(() => props.overview?.reference.source === 'scene')

// ── 交互 ──────────────────────────────────────────────────
function isExpanded(id: string): boolean {
    return expanded.has(id)
}

function toggleExpand(id: string): void {
    if (expanded.has(id)) expanded.delete(id)
    else expanded.add(id)
}

function clearFilter(): void {
    Object.assign(filter, EMPTY_FILTER)
}

/** 筛选控件一律显式 :value + 事件绑定（不用 v-model 指令）：指令在自定义渲染器
 *  的宿主节点上依赖真实 DOM 的 addEventListener，显式绑定让交互测试可以直接调
 *  编译产物放在节点上的处理器 */
function onPriorityChange(e: Event): void {
    filter.priority = (e.target as HTMLSelectElement).value as ThreadFilter['priority']
}

function onStatusChange(e: Event): void {
    filter.status = (e.target as HTMLSelectElement).value
}

function onQueryInput(e: Event): void {
    filter.query = (e.target as HTMLInputElement).value
}

/** 参照章下拉：选中当前参照章；用户换章就交给上层重算（组件不自行改参照） */
function onPickChapter(e: Event): void {
    const id = (e.target as HTMLSelectElement | null)?.value ?? ''
    if (id) emit('pickChapter', id)
}

/** Esc 在看板内任意位置关闭。两个例外：原生下拉展开时按键归浏览器（收起下拉）；
 *  查找框里有查找词时 Esc 是「清空查找」（preventDefault 拦掉 WebKit 的原生清空，
 *  由这里统一清，避免重复触发），不关看板——词已为空才照常关 */
function onKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return
    const target = e.target as { tagName?: string, closest?: (s: string) => unknown } | null
    if (target && target.tagName === 'SELECT') return
    const inSearch = !!target && typeof target.closest === 'function' && !!target.closest('[data-action="search"]')
    if (inSearch && filter.query.trim() !== '') {
        e.preventDefault()
        filter.query = ''

        return
    }
    emit('close')
}
</script>

<template>
  <section
    class="tb-view"
    data-view="thread-board"
    :data-state="viewState"
    aria-label="伏笔追踪"
    @keydown="onKeydown"
  >
    <!-- 顶栏：标题 + 参照说明与选章 + 动作 -->
    <header class="tb-top">
      <div class="tb-title-row">
        <h2 class="tb-title">
          伏笔追踪
        </h2>
        <div class="tb-actions">
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="refresh"
            title="重新拉一遍线索与章节"
            :disabled="loading"
            @click="emit('refresh')"
          >
            刷新
          </button>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="close"
            title="收起看板，回到正文"
            @click="emit('close')"
          >
            回到正文
          </button>
        </div>
      </div>
      <div
        v-if="overview"
        class="tb-ref-row"
      >
        <template v-if="refText">
          <span class="tb-ref-text">参照：{{ refText }}</span>
          <span
            v-if="isSceneRef"
            class="tb-ref-note"
          >当前场景所在章</span>
        </template>
        <span
          v-else
          class="tb-ref-missing"
        >还没有参照章——选一章开始看</span>
        <select
          class="tb-select tb-ref-select"
          data-action="pick-chapter"
          aria-label="选择参照章"
          @change="onPickChapter"
        >
          <option
            v-if="!hasRef"
            value=""
            :selected="true"
          >
            选一章
          </option>
          <option
            v-for="(c, i) in chapters"
            :key="c.id"
            :value="c.id"
            :selected="c.id === overview.reference.chapterId"
          >
            {{ chapterOptionLabel(c, i) }}
          </option>
        </select>
      </div>
    </header>

    <!-- 索引警告：不阻断，可展开看明细 -->
    <div
      v-if="warnings.length > 0"
      class="tb-warn"
    >
      <button
        type="button"
        class="tb-warn-toggle"
        :aria-expanded="warningsOpen"
        @click="warningsOpen = !warningsOpen"
      >
        <i class="fa-solid fa-triangle-exclamation" />
        <span>索引有 {{ warnings.length }} 处数据问题，统计可能不完整</span>
        <span class="tb-warn-action">· {{ warningsOpen ? '收起' : '展开' }}</span>
      </button>
      <ul
        v-if="warningsOpen"
        class="tb-warn-list"
      >
        <li
          v-for="(w, i) in warnings"
          :key="i"
        >
          {{ w }}
        </li>
      </ul>
    </div>

    <!-- 首次加载 -->
    <div
      v-if="viewState === 'loading'"
      class="tb-state"
      data-state="loading"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />
      <p>正在铺开线索看板…</p>
    </div>

    <!-- 加载失败且没有旧数据：整屏重试 -->
    <div
      v-else-if="viewState === 'error'"
      class="tb-state"
      data-state="error"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>看板加载失败：{{ error }}</p>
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

    <template v-else>
      <!-- 刷新失败：横幅说明「下面还是修改前的内容」，不遮挡内容 -->
      <div
        v-if="error"
        class="tb-banner"
        role="status"
        data-state="refresh-error"
      >
        <i class="fa-solid fa-triangle-exclamation" />
        <p>线索数据刷新失败，下面还是修改前的内容：{{ error }}</p>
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

      <!-- 数据过期且正在重拉 -->
      <p
        v-if="stale && loading"
        class="tb-updating"
      >
        <i class="fa-solid fa-circle-notch fa-spin" />正在更新…
      </p>

      <!-- 概览一行（阈值直接来自 overview.thresholds，无前端兜底） -->
      <p class="tb-overview">
        {{ counts.total }} 条线索 · 沉寂 {{ counts.dormant }} 条 · 主线 {{ counts.main }} / 支线 {{ counts.minor }} · 阈值 主线 {{ thresholds?.main }} 章 / 支线 {{ thresholds?.minor }} 章
      </p>

      <!-- 筛选行 -->
      <div
        class="tb-filters"
        role="group"
        aria-label="线索筛选"
      >
        <select
          class="tb-select"
          data-action="filter-priority"
          aria-label="主支线"
          :value="filter.priority"
          @change="onPriorityChange"
        >
          <option
            v-for="opt in threadFilterLabel.priorityOptions"
            :key="opt.value"
            :value="opt.value"
          >
            {{ opt.label }}
          </option>
        </select>
        <select
          class="tb-select"
          data-action="filter-status"
          aria-label="状态"
          :value="filter.status"
          @change="onStatusChange"
        >
          <option
            v-for="opt in threadFilterLabel.statusOptions"
            :key="opt.value"
            :value="opt.value"
          >
            {{ opt.label }}
          </option>
        </select>
        <button
          type="button"
          class="tb-switch"
          data-action="dormant-only"
          :class="{ 'is-active': filter.dormantOnly }"
          :aria-pressed="filter.dormantOnly"
          title="只列出后端判定沉寂的线索"
          @click="filter.dormantOnly = !filter.dormantOnly"
        >
          只看沉寂
        </button>
        <input
          class="tb-search"
          type="search"
          data-action="search"
          aria-label="查找线索"
          placeholder="查找线索"
          :value="filter.query"
          @input="onQueryInput"
        >
      </div>

      <!-- 空书 / 没有线索 / 筛选无结果：三种原因分开说 -->
      <div
        v-if="bodyState === 'empty-book'"
        class="tb-state"
        data-empty-reason="empty-book"
      >
        <i class="fa-solid fa-feather" />
        <p>这本书还没有章节</p>
      </div>
      <div
        v-else-if="bodyState === 'no-data'"
        class="tb-state"
        data-empty-reason="no-data"
      >
        <i class="fa-solid fa-feather" />
        <p>这本书还没有线索</p>
        <span class="tb-state-sub">在线索面板里创建线索、登记触点后，这里会摊开成看板</span>
      </div>
      <div
        v-else-if="bodyState === 'no-match'"
        class="tb-state"
        data-empty-reason="no-match"
      >
        <i class="fa-solid fa-filter" />
        <p>没有符合条件的线索</p>
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="clear-filter"
          @click="clearFilter"
        >
          清空筛选
        </button>
      </div>

      <!-- 线索卡列表（顺序沿用后端给的顺序） -->
      <ul
        v-else
        class="tb-list"
        aria-label="线索卡"
      >
        <li
          v-for="t in visible"
          :key="t.id"
        >
          <article
            class="tb-card"
            :class="{ 'is-dormant': t.dormant }"
            :data-thread-id="t.id"
            :data-dormant="t.dormant ? 'true' : 'false'"
          >
            <div class="tb-card-head">
              <h3 class="tb-card-title">
                {{ t.title }}<span
                  class="tb-card-id"
                  :class="{ 'is-duplicate': t.duplicateTitle }"
                  :title="t.duplicateTitle ? '有同名的线索，用 ID 区分' : undefined"
                >{{ t.id }}</span>
              </h3>
              <span class="tb-badge is-priority">{{ t.isMain ? '主线' : '支线' }}</span>
              <span
                class="tb-badge is-status"
                :data-status="t.status"
              >{{ STATUS_LABEL[t.status] ?? t.status }}</span>
              <span
                v-if="t.dormant"
                class="tb-badge is-dormant"
                :title="dormantTitle(t)"
              >已沉寂 {{ t.dormantChapters }} 章<span class="tb-dormant-th">阈值 {{ t.threshold }} 章</span></span>
              <button
                type="button"
                class="tb-toggle"
                data-action="toggle"
                :aria-expanded="isExpanded(t.id)"
                @click="toggleExpand(t.id)"
              >
                {{ isExpanded(t.id) ? '收起触点' : '展开触点' }}
              </button>
            </div>
            <p
              v-if="t.status === 'planned'"
              class="tb-plan"
            >
              {{ plannedText(t) }}
            </p>
            <p class="tb-summary">
              {{ latestLine(t, hasRef) }}
            </p>
            <ul
              v-if="isExpanded(t.id)"
              class="tb-touches"
              :aria-label="`触点：${t.title}`"
            >
              <ThreadTouchRow
                v-for="(a, i) in t.anchors"
                :key="i"
                :anchor="a"
                :is-current="a.scene === currentSceneId"
                @enter="emit('enter', $event)"
              />
            </ul>
          </article>
        </li>
      </ul>
    </template>
  </section>
</template>

<style scoped lang="scss">
// 看板会盖在工作台中央栏上（可能只有 344–420px 宽）：一切可换行、min-width: 0、
// 不设固定宽度；作为覆盖层要撑满父容器（验收实测发现不加 flex: 1 / width: 100%
// 时，在 flex 容器里会收缩到内容宽）。小字号强调色与叙事结构视图同一种调法
// （纯 token 过不了 AA，向正文墨色调两成，仍全部由主题 token 调出）
.tb-view {
  flex: 1 1 auto;
  width: 100%;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  max-height: 100%;
  overflow-y: auto;
  background: var(--surface-solid);
  color: var(--ink-main);
  --tb-accent-ink: color-mix(in srgb, var(--ink-accent) 80%, var(--ink-main));
  --tb-danger-ink: color-mix(in srgb, var(--state-danger) 82%, var(--ink-main));
}

// ── 顶栏 ──────────────────────────────────────────────────
// 在途时刷新 / 重试置灰：接入层会对在途请求去重，置灰只是让作者看清状态
.ink-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
.tb-top {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 10px 14px 8px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 60%, transparent);
}

.tb-title-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 4px 10px;
  min-width: 0;
}

.tb-title {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  letter-spacing: 0.14em;
  color: var(--ink-main);
}

.tb-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-left: auto;
}

.tb-ref-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  min-width: 0;
  font-size: 11.5px;
  color: var(--ink-sec);
}

.tb-ref-text {
  min-width: 0;
  overflow-wrap: anywhere;
}

.tb-ref-note {
  flex-shrink: 0;
  padding: 0 6px;
  border: 1px dashed var(--ink-muted);
  border-radius: 6px;
  color: var(--ink-muted);
  font-size: 10.5px;
  white-space: nowrap;
}

.tb-ref-missing {
  min-width: 0;
  color: var(--tb-danger-ink);
  overflow-wrap: anywhere;
}

// ── 下拉与查找（原生控件保键盘可达） ────────────────────────
.tb-select,
.tb-search {
  max-width: 100%;
  min-width: 0;
  height: 26px;
  padding: 0 6px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: var(--input-bg);
  color: var(--ink-main);
  font-family: inherit;
  font-size: 11.5px;

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

.tb-ref-select {
  flex-shrink: 1;
}

.tb-search {
  flex: 1;
  min-width: 120px;
}

// ── 索引警告（写法参考时间线的 .tl-warn，类名独立） ──────────
.tb-warn {
  flex-shrink: 0;
  background: color-mix(in srgb, var(--ink-warning) 8%, transparent);
  border-bottom: 1px solid var(--divider);
}

.tb-warn-toggle {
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

.tb-warn-action {
  color: var(--ink-muted);
}

.tb-warn-list {
  margin: 0;
  padding: 2px 14px 8px 34px;
  font-size: 11.5px;
  color: var(--ink-sec);

  li {
    overflow-wrap: anywhere;
  }
}

// ── 概览与筛选 ────────────────────────────────────────────
.tb-overview {
  margin: 0;
  padding: 8px 14px 0;
  font-size: 11.5px;
  color: var(--ink-muted);
  overflow-wrap: anywhere;
}

.tb-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  padding: 8px 14px;
  border-bottom: 1px solid var(--divider);
}

.tb-switch {
  display: inline-flex;
  align-items: center;
  height: 26px;
  padding: 0 9px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11.5px;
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
    color: var(--tb-accent-ink);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}

// ── 刷新失败横幅（时间线「索引刷新失败」同款语言） ───────────
.tb-banner {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  padding: 6px 14px;
  border-bottom: 1px solid var(--divider);
  color: var(--tb-danger-ink);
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
}

.tb-updating {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 0;
  padding: 6px 14px;
  color: var(--ink-muted);
  font-size: 11.5px;
}

// ── 整屏状态 ──────────────────────────────────────────────
.tb-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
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

.tb-state-sub {
  font-size: 11.5px;
  letter-spacing: 0.04em;
  color: var(--ink-muted);
}

// ── 线索卡 ────────────────────────────────────────────────
.tb-list {
  margin: 0;
  padding: 10px 14px 24px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  list-style: none;
}

.tb-card {
  min-width: 0;
  padding: 8px 10px;
  border: 1px solid var(--divider);
  border-radius: 10px;
  background: color-mix(in srgb, var(--surface-1) 70%, transparent);

  // 沉寂线索一眼可辨：危险色描边 + 淡底（后端已把沉寂者排在最前，这里只做视觉）
  &.is-dormant {
    border-color: color-mix(in srgb, var(--state-danger) 55%, var(--divider));
    background: color-mix(in srgb, var(--state-danger) 6%, transparent);
  }
}

.tb-card-head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 8px;
  min-width: 0;
}

.tb-card-title {
  flex: 1 1 100%;
  min-width: 0;
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  color: var(--ink-main);
  overflow-wrap: anywhere;
}

.tb-card-id {
  margin-left: 6px;
  font-size: 10.5px;
  font-weight: normal;
  color: var(--ink-disabled);
  overflow-wrap: anywhere;

  // 同名线索只能靠 ID 区分（任务书「支持重名」）：ID 淡到认不出等于没区分，
  // 改用正文次级色保证两套主题下都读得清；非同名卡的 ID 只是辅助信息，保持淡色
  &.is-duplicate {
    color: var(--ink-sec);
  }
}

.tb-badge {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 5px;
  flex-shrink: 0;
  max-width: 100%;
  padding: 1px 8px;
  border-radius: 6px;
  font-size: 10.5px;
  white-space: nowrap;
}

.tb-badge.is-priority {
  border: 1px solid var(--divider);
  color: var(--ink-sec);
}

// 状态徽标用中性色：红色留给沉寂警示（危险语义在卡上只有一种）
.tb-badge.is-status {
  border: 1px solid var(--divider);
  color: var(--ink-sec);
}

// 沉寂徽标：醒目 + 阈值小字
.tb-badge.is-dormant {
  border: 1px solid color-mix(in srgb, var(--state-danger) 60%, transparent);
  background: color-mix(in srgb, var(--state-danger) 12%, transparent);
  color: var(--tb-danger-ink);
  font-weight: 600;
}

.tb-dormant-th {
  font-size: 10px;
  font-weight: normal;
  color: var(--ink-muted);
}

.tb-toggle {
  margin-left: auto;
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  height: 22px;
  padding: 0 8px;
  border: 1px solid var(--divider);
  border-radius: 8px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  &:hover,
  &:focus-visible {
    color: var(--tb-accent-ink);
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}

.tb-plan {
  margin: 4px 0 0;
  font-size: 11.5px;
  color: var(--ink-muted);

  // 明确这是计划埋设的卷，不是回收期限——用中性色，不冒充倒计时
  &::before {
    content: '· ';
    color: var(--ink-disabled);
  }
}

.tb-summary {
  margin: 4px 0 0;
  font-size: 12px;
  color: var(--ink-sec);
  overflow-wrap: anywhere;
}

// ── 触点列表 ──────────────────────────────────────────────
.tb-touches {
  margin: 6px 0 0;
  padding: 4px 0 0;
  border-top: 1px dashed var(--divider);
  display: flex;
  flex-direction: column;
  gap: 2px;
  list-style: none;
}
</style>

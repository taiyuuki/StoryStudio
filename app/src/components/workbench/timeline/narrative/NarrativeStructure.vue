<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useVirtualList } from '@vueuse/core'
import {
    CLAMP_LINES,
    chapterNote,
    deriveNarrativeStructure,
    estimateRowHeight,
    narrativeEmptyState,
    narrativeRows,
    sceneOrdinal,
} from './narrativeStructure'
import type {
    NarrativeChapterState,
    NarrativeEmptyState,
    NarrativeRow,
    NarrativeRowState,
    NarrativeScene,
} from './narrativeStructure'
import type { TimelineOverviewDto } from '@/api/backend'

// 叙事结构 — 时间线入口下的只读视图：按阅读顺序看每一章的场景分别承担什么叙事
// 功能、哪里还没填。数据与筛选全部来自 props，组件只派生、只渲染，唯一的动作是
// emit('enter', 场景 ID)——进入正文的跳转由父组件完成。
//
// 不猜叙事功能类别、不评价节奏：作者填什么就显示什么（长文默认收起，可展开看全文）。
// 长列表沿用 TimelineView 的做法：useVirtualList + ResizeObserver 实测行高写回，
// 上千场景时挂载的行保持在几十行的量级。
const props = defineProps<{
    overview:       TimelineOverviewDto
    visibleIndices: readonly number[]
    chapterIds:     readonly string[]
}>()

const emit = defineEmits<{ enter: [sceneId: string] }>()

// ── 视图自己的临时状态 ──────────────────────────────────────
/** 只看未填：只列出没填叙事功能的场景（章节头与计数不受影响） */
const onlyBlank = ref(false)

// 下面三个都按场景 ID / 行键记住东西；props.overview 换引用时整体清掉（见下面「换了数据」的 watch）
/** 展开着的长文 */
const expanded = reactive(new Set<string>())

/** 实测确认「收起时会被截断」的场景：单段长文没有换行，行数只有布局知道 */
const clamped = reactive(new Set<string>())

/** 实测行高 */
const measured = reactive(new Map<string, number>())

// ── 派生 ──────────────────────────────────────────────────
const structure = computed(() =>
    deriveNarrativeStructure(props.overview, props.visibleIndices, props.chapterIds, { onlyBlank: onlyBlank.value }))
const rows = computed<NarrativeRow[]>(() => narrativeRows(structure.value))
const emptyState = computed(() => narrativeEmptyState(props.overview, structure.value, onlyBlank.value))

// ── 虚拟列表：实测行高优先，按行类型估算兜底 ────────────────
function rowState(row: NarrativeRow): NarrativeRowState {
    if (row.kind !== 'scene') return { expanded: false, toggleable: false }

    return { expanded: expanded.has(row.scene.id), toggleable: clamped.has(row.scene.id) }
}

// 行列表必须以引用（而不是解包后的数组）交给虚拟列表，原因同 TimelineView：
// 解包出来的是当时的快照，筛选 / 换数据后虚拟列表不会再更新
const { list, containerProps, wrapperProps } = useVirtualList(rows, {
    itemHeight: (index: number) => {
        const row = rows.value[index]
        if (!row) return 0

        return measured.get(row.key) ?? estimateRowHeight(row, rowState(row))
    },
    overscan: 6,
})

// ── 长文展开 ──────────────────────────────────────────────
function isExpanded(id: string): boolean {
    return expanded.has(id)
}

function toggleExpand(id: string): void {
    if (expanded.has(id)) expanded.delete(id)
    else expanded.add(id)
}

/** 「展开 / 收起」按钮出现的条件：已填，且（显式就超过收起行数 / 实测确认被截断 / 正展开着） */
function showToggle(scene: NarrativeScene): boolean {
    return scene.filled && (expanded.has(scene.id) || clamped.has(scene.id) || scene.lines > CLAMP_LINES)
}

// ── 行高实测与截断判断：ResizeObserver 量测已渲染的行 ────────
let ro: ResizeObserver | null = null
const observed = new Map<string, HTMLElement>()

/** 让观察表跟上当前渲染出来的行：只对换进换出的行增删观察。
 *  滚动时虚拟窗口每帧都在变，整表重挂等于每帧几十次 observe / unobserve */
function syncObserver(): void {
    const rootEl = containerProps.ref.value
    if (!rootEl || !ro) return
    const current = new Map<string, HTMLElement>()
    for (const node of rootEl.querySelectorAll<HTMLElement>('[data-row-key]')) {
        const key = node.dataset.rowKey ?? ''
        if (key) current.set(key, node)
    }
    for (const [key, el] of observed) {
        if (current.get(key) !== el) {
            ro.unobserve(el)
            observed.delete(key)
        }
    }
    for (const [key, el] of current) {
        if (observed.has(key)) continue
        observed.set(key, el)
        ro.observe(el)
    }
}

/** 量测已渲染的行。行高写回虚拟列表，展开长文后总高才跟得上；收起状态的功能
 *  文本再量一下是否真的被截断——按字数猜会在宽窗口下冒出点了没反应的「展开」 */
function measureRendered(): void {
    const rootEl = containerProps.ref.value
    if (!rootEl) return
    for (const node of rootEl.querySelectorAll<HTMLElement>('[data-row-key]')) {
        const key = node.dataset.rowKey ?? ''
        const h = node.offsetHeight
        if (key && h > 0) measured.set(key, Math.ceil(h))

        const textEl = node.querySelector<HTMLElement>('[data-field="function"]')
        const sceneEl = textEl?.closest<HTMLElement>('[data-scene-id]')
        if (!textEl || !sceneEl?.dataset.sceneId) continue

        // 展开着量不出「收起时够不够」，保留上次的判断
        if (expanded.has(sceneEl.dataset.sceneId)) continue
        if (textEl.scrollHeight > textEl.clientHeight + 1) clamped.add(sceneEl.dataset.sceneId)
        else clamped.delete(sceneEl.dataset.sceneId)
    }
}

watch(() => list.value.map(x => x.data.key), () => {
    void nextTick(() => {
        syncObserver()
        measureRendered()
    })
})

onMounted(() => {
    if (typeof ResizeObserver === 'undefined') return
    ro = new ResizeObserver(measureRendered)
    const rootEl = containerProps.ref.value
    if (!rootEl) return

    // 容器变宽变窄时截断与否会变（行高可能没变，行自己的观察不会触发），整批重量
    ro.observe(rootEl)
    void nextTick(() => {
        syncObserver()
        measureRendered()
    })
})

onBeforeUnmount(() => {
    ro?.disconnect()
    ro = null
    observed.clear()
})

// 换了数据（索引更新 / 切书 / 删场景）：按场景 ID 记住的临时状态一律清掉，免得
// 同 ID 的场景在新数据里继承旧的展开态、截断判断与行高；「只看未填」是视图偏好，保留
watch(() => props.overview, () => {
    expanded.clear()
    clamped.clear()
    measured.clear()
})

// ── 展示辅助 ──────────────────────────────────────────────
function nodeClass(row: NarrativeRow): string[] {
    if (row.kind === 'chapter') return ['ns-node-chapter', `is-${row.chapter.state}`]

    return ['ns-node-scene', row.scene.filled ? 'is-filled' : 'is-blank']
}

/** 空章 / 被筛掉的章：说明行各配一个图标（不靠颜色传达） */
const CHAPTER_NOTE_ICON: Record<NarrativeChapterState, string> = {
    empty:    'fa-solid fa-feather',
    filtered: 'fa-solid fa-filter',
    visible:  'fa-solid fa-circle-check',
}

const STATE_ICON: Record<NarrativeEmptyState, string> = {
    'no-scenes':  'fa-solid fa-feather',
    'no-match':   'fa-solid fa-filter',
    'all-filled': 'fa-solid fa-circle-check',
}

const STATE_TEXT: Record<NarrativeEmptyState, string> = {
    'no-scenes':  '这本书还没有场景',
    'no-match':   '没有符合条件的场景',
    'all-filled': '可见场景都已填写叙事功能',
}

const STATE_HINT: Record<NarrativeEmptyState, string> = {
    'no-scenes':  '在正文里写下第一个场景后，这里会按章列出它的叙事功能',
    'no-match':   '调整或清空筛选后再看',
    'all-filled': '关掉「只看未填」可以看到每一场填了什么',
}
</script>

<template>
  <section
    class="ns-view"
    data-view="narrative-structure"
    aria-label="叙事结构"
  >
    <!-- 汇总条 + 只看未填 -->
    <!-- 带文字的元素尽量写成单行：Vue 会把跨行留白压成一个空格落进文本，验收脚本读 textContent 时不多出空格 -->
    <div
      class="ns-bar"
      role="group"
      aria-label="叙事结构汇总"
    >
      <span class="ns-cap">可见</span>
      <span class="ns-stat"><span class="num">{{ structure.totals.visibleChapters }}</span> 章</span>
      <span class="ns-stat"><span class="num">{{ structure.totals.scenes }}</span> 个场景</span>
      <span class="ns-stat">已填 <span class="num">{{ structure.totals.filled }}</span></span>
      <span :class="['ns-stat', { 'is-blank': structure.totals.blank > 0 }]">未填 <span class="num">{{ structure.totals.blank }}</span></span>

      <span class="ns-hint">按阅读顺序 · 点击场景标题进入正文</span>

      <button
        type="button"
        class="ns-switch"
        :class="{ 'is-active': onlyBlank }"
        data-action="only-blank"
        :aria-pressed="onlyBlank"
        title="只列出还没填写叙事功能的场景"
        @click="onlyBlank = !onlyBlank"
      >
        <i class="fa-solid fa-filter" />
        <span>只看未填</span>
      </button>
    </div>

    <!-- 整屏空态：三种原因分开说 -->
    <div
      v-if="emptyState"
      class="ns-state"
      role="status"
      data-state="empty"
      :data-empty-reason="emptyState"
    >
      <i :class="STATE_ICON[emptyState]" />
      <p>{{ STATE_TEXT[emptyState] }}</p>
      <span class="ns-state-sub">
        {{ STATE_HINT[emptyState] }}
      </span>
      <template v-if="emptyState === 'all-filled' && structure.totals.filteredChapters > 0">
        <span class="ns-state-sub">另有 <span class="num">{{ structure.totals.filteredChapters }}</span> 章的场景被当前筛选筛掉</span>
      </template>
      <button
        v-if="emptyState === 'all-filled'"
        type="button"
        class="ink-btn ink-btn--sm"
        @click="onlyBlank = false"
      >
        显示已填场景
      </button>
    </div>

    <!-- 主体（虚拟列表 + 左侧轴线） -->
    <div
      v-else
      class="ns-body"
    >
      <div
        v-bind="containerProps"
        class="ns-scroll"
      >
        <div
          v-bind="wrapperProps"
          class="ns-list"
        >
          <div
            class="ns-axis"
            aria-hidden="true"
          />
          <div
            v-for="item in list"
            :key="item.data.key"
            :data-row-key="item.data.key"
            class="ns-row"
          >
            <span
              class="ns-node"
              :class="nodeClass(item.data)"
              aria-hidden="true"
            />

            <!-- 章节头 -->
            <div
              v-if="item.data.kind === 'chapter'"
              class="ns-chapter"
              :class="`is-${item.data.chapter.state}`"
              :data-chapter-id="item.data.chapter.id"
              :data-chapter-state="item.data.chapter.state"
            >
              <div class="ns-chapter-head">
                <span class="ns-chapter-no seal-font">第{{ item.data.chapter.no }}章</span>
                <span class="ns-chapter-title">{{ item.data.chapter.title }}</span>
                <template v-if="item.data.chapter.volumeName">
                  <span class="ns-chapter-vol">· {{ item.data.chapter.volumeName }}</span>
                </template>
                <span class="ns-chapter-counts">已填 <span class="num">{{ item.data.chapter.filled }}</span> · 未填 <span :class="['num', { 'is-blank': item.data.chapter.blank > 0 }]">{{ item.data.chapter.blank }}</span></span>
              </div>
              <p
                v-if="chapterNote(item.data.chapter)"
                class="ns-chapter-note"
              >
                <i :class="CHAPTER_NOTE_ICON[item.data.chapter.state]" />{{ chapterNote(item.data.chapter) }}
              </p>
            </div>

            <!-- 场景行：标题按钮进入正文；叙事功能原文在下面 -->
            <article
              v-else
              class="ns-scene"
              :class="{ 'is-blank': !item.data.scene.filled, 'is-expanded': isExpanded(item.data.scene.id) }"
              :data-scene-id="item.data.scene.id"
              :data-filled="item.data.scene.filled ? 'true' : 'false'"
              :data-chapter-id="item.data.chapter.id"
            >
              <span class="ns-ordinal">{{ sceneOrdinal(item.data.scene.sceneNo) }}</span>
              <div class="ns-scene-main">
                <button
                  type="button"
                  class="ns-scene-enter"
                  data-action="enter"
                  :data-scene-id="item.data.scene.id"
                  title="进入这一场的正文"
                  @click.stop="emit('enter', item.data.scene.id)"
                >
                  <span class="ns-scene-title">{{ item.data.scene.title }}</span>
                  <template v-if="!item.data.scene.filled">
                    <span class="ns-blank-badge"><i class="fa-solid fa-pen-nib" />未填写叙事功能</span>
                  </template>
                </button>

                <div
                  v-if="item.data.scene.filled"
                  class="ns-fn-wrap"
                >
                  <!-- 原文逐字渲染（保留换行）；收起只是 CSS 截断，数据与 DOM 都不动。
                       元素里只放这一个插值：编译器会删掉首尾的纯空白节点，文本不多不少 -->
                  <div
                    class="ns-fn"
                    :class="{ 'is-clamped': !isExpanded(item.data.scene.id) }"
                    data-field="function"
                  >
                    {{ item.data.scene.func }}
                  </div>
                  <button
                    v-if="showToggle(item.data.scene)"
                    type="button"
                    class="ns-mini"
                    data-action="toggle"
                    :aria-expanded="isExpanded(item.data.scene.id)"
                    :title="isExpanded(item.data.scene.id) ? '收起叙事功能全文' : '展开叙事功能全文'"
                    @click.stop="toggleExpand(item.data.scene.id)"
                  >
                    <i :class="isExpanded(item.data.scene.id) ? 'fa-solid fa-angles-up' : 'fa-solid fa-angles-down'" />{{ isExpanded(item.data.scene.id) ? '收起' : '展开' }}
                  </button>
                </div>
              </div>
            </article>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped lang="scss">
.ns-view {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;

  // 小字号文字用的强调色 / 提醒色。纯 token 有一端对比度不到 4.5:1（暗色主题的强调色 4.16、
  // 亮色主题的提醒色 4.08），各向正文墨色调两成左右，两套主题都过 AA；仍全部由主题 token 调出
  --ns-accent-ink: color-mix(in srgb, var(--ink-accent) 80%, var(--ink-main));
  --ns-warn-ink: color-mix(in srgb, var(--ink-warning) 78%, var(--ink-main));
}

// ── 汇总条（时间线统计条同款语言） ────────────────────────
.ns-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 10px;
  padding: 7px 16px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 55%, transparent);
  font-size: 11.5px;
  color: var(--ink-muted);
}

.ns-cap {
  margin-right: 2px;
  color: var(--ns-accent-ink);
  letter-spacing: 0.2em;
}

.ns-stat {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }

  // 有未填的场景：数字换成提醒色（文字本身仍是「未填」）
  &.is-blank .num {
    color: var(--ns-warn-ink);
  }
}

.ns-hint {
  margin-left: auto;
  font-size: 11px;
  color: var(--ink-muted);
  white-space: nowrap;
}

.ns-switch {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 24px;
  padding: 0 9px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.15s;
  white-space: nowrap;

  i {
    font-size: 10px;
  }

  &:hover {
    background: var(--surface-2);
    color: var(--ink-main);
  }

  &.is-active {
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
    color: var(--ns-accent-ink);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}

// ── 整屏空态（时间线 .tl-state 同款） ─────────────────────
.ns-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  color: var(--ink-muted);
  font-size: 13px;
  letter-spacing: 0.1em;

  > i {
    font-size: 26px;
    color: var(--ink-disabled);
  }

  p {
    margin: 0;
  }
}

// 补充说明（可能有两行：原因提示 + 被筛掉的章数）
.ns-state-sub {
  font-size: 11.5px;
  letter-spacing: 0.04em;
  color: var(--ink-muted);

  .num {
    color: var(--ink-sec);
  }
}

// ── 主体 ──────────────────────────────────────────────────
.ns-body {
  flex: 1;
  min-height: 0;
  display: flex;
}

.ns-scroll {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
}

.ns-list {
  position: relative;
  padding: 12px 0 40px;
}

// 左侧竖向轴线（随内容滚动）
.ns-axis {
  position: absolute;
  left: 25px;
  top: 0;
  bottom: 0;
  width: 2px;
  background: color-mix(in srgb, var(--ink-accent) 28%, transparent);
  pointer-events: none;
}

.ns-row {
  position: relative;
  padding: 0 24px 0 56px;
}

// 轴上节点
.ns-node {
  position: absolute;
  left: 21px;
  top: 14px;
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: var(--bg-main);
  border: 2px solid color-mix(in srgb, var(--ink-accent) 55%, transparent);

  // 未填：实心提醒色
  &.is-blank {
    background: var(--ink-warning);
    border-color: var(--ink-warning);
  }

  // 章节头：实心强调色
  &.ns-node-chapter {
    left: 20px;
    top: 20px;
    width: 12px;
    height: 12px;
    background: var(--ink-accent);
    border-color: var(--ink-accent);

    // 空章：灰色空心；场景全被筛掉：虚线空心
    &.is-empty {
      background: var(--bg-main);
      border-color: var(--ink-disabled);
    }

    &.is-filtered {
      background: var(--bg-main);
      border-style: dashed;
      border-color: var(--ink-muted);
    }
  }
}

// ── 章节头（时间线 .tl-chapter 同款） ─────────────────────
.ns-chapter {
  padding: 10px 0 2px;
}

.ns-chapter-head {
  display: flex;
  align-items: baseline;
  gap: 10px;
  min-height: 28px;
  min-width: 0;
}

.ns-chapter-no {
  flex-shrink: 0;
  font-size: 12px;
  color: var(--ns-accent-ink);
}

.ns-chapter-title {
  min-width: 0;
  font-size: 13px;
  font-weight: 600;
  color: var(--ink-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ns-chapter-vol {
  flex-shrink: 1;
  min-width: 0;
  font-size: 11px;
  color: var(--ink-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ns-chapter-counts {
  flex-shrink: 0;
  margin-left: auto;
  font-size: 11.5px;
  color: var(--ink-muted);
  white-space: nowrap;

  .num {
    color: var(--ink-sec);

    // 本章有未填的场景：数字换成提醒色
    &.is-blank {
      color: var(--ns-warn-ink);
    }
  }
}

.ns-chapter-note {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 2px 0 4px;
  font-size: 11.5px;
  color: var(--ink-muted);

  i {
    font-size: 10px;
  }
}

// 空章 / 被筛掉的章：标题退为次要色，说明行各带图标
.ns-chapter.is-empty,
.ns-chapter.is-filtered {
  .ns-chapter-title,
  .ns-chapter-counts {
    color: var(--ink-muted);

    .num {
      color: var(--ink-muted);
    }
  }
}

.ns-chapter.is-empty .ns-chapter-note {
  color: var(--ink-muted);
}

.ns-chapter.is-filtered .ns-chapter-note {
  color: var(--ink-sec);
}

// ── 场景行 ────────────────────────────────────────────────
.ns-scene {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 6px 10px 6px 0;
  border-radius: 10px;
  transition: background-color 0.15s;

  &:hover {
    background: color-mix(in srgb, var(--surface-2) 70%, transparent);
  }

  // 未填：淡提醒色底 + 徽标，一眼看得到
  &.is-blank {
    background: color-mix(in srgb, var(--ink-warning) 6%, transparent);

    &:hover {
      background: color-mix(in srgb, var(--ink-warning) 10%, transparent);
    }
  }
}

.ns-ordinal {
  flex-shrink: 0;
  width: 20px;
  margin-top: 2px;
  font-size: 12px;
  line-height: 1.6;
  text-align: center;
  color: var(--ns-accent-ink);
}

.ns-scene-main {
  flex: 1;
  min-width: 0;
}

// 标题按钮：整行唯一的进入入口（原生 button，Tab 可达，Enter / 空格触发）
.ns-scene-enter {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 10px;
  max-width: 100%;
  min-width: 0;
  padding: 1px 6px;
  margin: -1px -6px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-main);
  font-family: inherit;
  font-size: 13px;
  font-weight: 600;
  text-align: left;
  cursor: pointer;
  transition: background-color 0.15s, color 0.15s;

  &:hover {
    background: var(--ink-accent-soft);
    color: var(--ns-accent-ink);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}

.ns-scene-title {
  min-width: 0;
  overflow-wrap: anywhere;
}

.ns-blank-badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 1px 8px;
  border: 1px dashed var(--ns-warn-ink);
  border-radius: 6px;
  background: color-mix(in srgb, var(--ink-warning) 14%, transparent);
  color: var(--ink-main);
  font-size: 11px;
  font-weight: normal;
  white-space: nowrap;

  i {
    font-size: 9px;
    color: var(--ns-warn-ink);
  }
}

// ── 叙事功能原文 ──────────────────────────────────────────
.ns-fn-wrap {
  margin-top: 4px;
}

.ns-fn {
  font-size: 12.5px;
  line-height: 1.7;
  color: var(--ink-sec);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: text;

  // 收起：按行数截断（纯视觉；DOM 里的原文是完整的）
  &.is-clamped {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    max-height: calc(1.7em * 3);
    overflow: hidden;
  }
}

// 展开 / 收起（时间线卡片 .tl-mini-btn 同款）
.ns-mini {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-top: 4px;
  padding: 1px 8px;
  border: 1px solid var(--divider);
  border-radius: 8px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11px;
  cursor: pointer;
  transition: all 0.15s;

  i {
    font-size: 9px;
  }

  &:hover,
  &:focus-visible {
    color: var(--ns-accent-ink);
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
    outline: none;
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}
</style>

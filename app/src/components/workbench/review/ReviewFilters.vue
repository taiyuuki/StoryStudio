<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import type { ReviewSeverity } from '@/api/backend'
import { useReviewStore } from '@/stores/review'
import type { ReviewSort } from '@/stores/review'

// 审稿筛选工具条 — 严重度 / 卷 / 规则类型 / 关键词 / 排序全部落在 review store；
// 这里只做选项与控件的搬运。布局是固定槽位的两行 grid（窄容器折三行，行内对齐、
// 不出现孤立 chip）：第一行 严重度分段｜卷｜规则｜右端排序+计数，第二行 关键词
// （占满）｜清除筛选｜已选章节。关键词防抖在组件内做（store.setKeyword 即时生效），
// 清除筛选等外部改动会取消在途防抖并同步回输入框。
const review = useReviewStore()

const SEVERITIES: readonly { sev: ReviewSeverity; label: string }[] = [
    { sev: 'error', label: '错误' },
    { sev: 'warning', label: '警告' },
    { sev: 'hint', label: '提示' },
    { sev: 'info', label: '信息' },
]

const SORTS: readonly { value: ReviewSort; label: string; title: string }[] = [
    { value: 'reading', label: '阅读顺序', title: '按章节阅读顺序排列（同级保持原序）' },
    { value: 'severity', label: '严重程度', title: '错误在前，同级保持阅读序' },
]

const volumeOptions = computed(() => review.overview?.volumes ?? [])
const ruleOptions = computed(() => review.overview?.rules ?? [])

/** 卷数少时用连体分段（每段即点即切）；多于三卷收进带「卷」标签的多选下拉 */
const volumeSelectMode = computed(() => volumeOptions.value.length > 3)

/** 卷显示名：0 = 未分卷 */
function volumeLabel(order: number): string {
    return order === 0 ? '未分卷' : volumeOptions.value.find(v => v.order === order)?.name ?? `第${order}卷`
}

/** 多选下拉的选中集合 → store.volumes：与 toggleVolume 等价（集合内 = 只看这些卷） */
function onVolumeChange(e: Event): void {
    const select = e.target as HTMLSelectElement
    const picked = new Set([...select.selectedOptions].map(o => Number(o.value)))
    review.volumes = volumeOptions.value.filter(v => picked.has(v.order)).map(v => v.order)
}

// ── 规则类型：选项可能很多，收进可展开的 chip 行 ─────────────
const rulesOpen = ref(false)

const selectedRuleCount = computed(() => review.rules.length)

// ── 关键词：草稿留在输入框，250ms 防抖后才进 store ───────────
const keywordDraft = ref(review.keyword)
let keywordTimer: ReturnType<typeof setTimeout> | null = null

function onKeywordInput(e: Event): void {
    const value = (e.target as HTMLInputElement).value
    keywordDraft.value = value
    if (keywordTimer) clearTimeout(keywordTimer)
    keywordTimer = setTimeout(() => {
        keywordTimer = null
        review.setKeyword(value)
    }, 250)
}

// 清除筛选等外部改动：取消在途防抖，草稿跟随 store（自己防抖落进去的值不变）
watch(() => review.keyword, kw => {
    if (keywordTimer) {
        clearTimeout(keywordTimer)
        keywordTimer = null
    }
    if (kw !== keywordDraft.value) keywordDraft.value = kw
})

onBeforeUnmount(() => {
    if (keywordTimer) clearTimeout(keywordTimer)
})

// ── 选中章节 chip（标题从 overview.chapters 查） ─────────────
const chapterTitleOf = (id: string): string =>
    review.overview?.chapters.find(c => c.id === id)?.title ?? id

function removeChapter(id: string): void {
    review.setChapters(review.chapters.filter(c => c !== id))
}
</script>

<template>
  <div
    class="rv-filters"
    role="search"
    aria-label="审稿筛选"
  >
    <!-- 第一行：严重度分段（四段连体） -->
    <div
      class="rvf-seg rvf-sev"
      role="group"
      aria-label="严重度"
    >
      <button
        v-for="s in SEVERITIES"
        :key="s.sev"
        type="button"
        class="rvf-seg-item"
        :class="[`is-${s.sev}`, { 'is-active': review.severities.includes(s.sev) }]"
        :data-filter="`sev:${s.sev}`"
        :aria-pressed="review.severities.includes(s.sev)"
        @click="review.toggleSeverity(s.sev)"
      >
        {{ s.label }}
      </button>
    </div>

    <!-- 卷：≤3 卷连体分段；>3 卷收进带「卷」标签的多选下拉（行为等价 toggleVolume） -->
    <div
      v-if="volumeOptions.length"
      class="rvf-volume"
      role="group"
      aria-label="卷"
    >
      <template v-if="!volumeSelectMode">
        <button
          v-for="v in volumeOptions"
          :key="v.order"
          type="button"
          class="rvf-seg-item"
          :class="{ 'is-active': review.volumes.includes(v.order) }"
          :data-filter="`volume:${v.order}`"
          :aria-pressed="review.volumes.includes(v.order)"
          title="只看这一卷的问题（再点一次恢复全部）"
          @click="review.toggleVolume(v.order)"
        >
          {{ volumeLabel(v.order) }}
        </button>
      </template>
      <label
        v-else
        class="rvf-item"
      >
        <span class="rvf-label">卷</span>
        <select
          multiple
          data-filter="volume-select"
          aria-label="选择卷（可多选）"
          title="按住 Cmd/Ctrl 点选多卷；全部不选 = 不限卷"
          @change="onVolumeChange"
        >
          <option
            v-for="v in volumeOptions"
            :key="v.order"
            :value="String(v.order)"
            :selected="review.volumes.includes(v.order)"
          >
            {{ volumeLabel(v.order) }}
          </option>
        </select>
      </label>
    </div>

    <!-- 规则类型：展开后逐类切换，徽标显示该类问题数（展开时独占一条，不挤第一行） -->
    <div
      v-if="ruleOptions.length"
      class="rvf-rules"
      :class="{ 'is-open': rulesOpen }"
    >
      <button
        type="button"
        class="rvf-chip rvf-rules-toggle"
        :class="{ 'is-active': rulesOpen || selectedRuleCount > 0 }"
        data-filter="rules-toggle"
        :aria-expanded="rulesOpen"
        title="按规则类型筛选"
        @click="rulesOpen = !rulesOpen"
      >
        <i class="fa-solid fa-sliders" />
        规则<template v-if="selectedRuleCount > 0">
          · {{ selectedRuleCount }}
        </template>
      </button>
      <template v-if="rulesOpen">
        <button
          v-for="r in ruleOptions"
          :key="r.id"
          type="button"
          class="rvf-chip rvf-rule"
          :class="{ 'is-active': review.rules.includes(r.id) }"
          :data-filter="`rule:${r.id}`"
          :aria-pressed="review.rules.includes(r.id)"
          :title="`${r.name}：${r.counts.total} 条`"
          @click="review.toggleRule(r.id)"
        >
          {{ r.name }} <span class="num">{{ r.counts.total }}</span>
        </button>
      </template>
    </div>

    <!-- 第一行右端：排序分段 + 计数 -->
    <div class="rvf-sortbox">
      <div
        class="rvf-seg"
        role="group"
        aria-label="排序"
      >
        <button
          v-for="s in SORTS"
          :key="s.value"
          type="button"
          class="rvf-seg-item"
          :class="{ 'is-active': review.sort === s.value }"
          :data-filter="`sort:${s.value}`"
          :aria-pressed="review.sort === s.value"
          :title="s.title"
          @click="review.setSort(s.value)"
        >
          {{ s.label }}
        </button>
      </div>
      <span class="rvf-count">共 <span class="num">{{ review.visible.length }}</span> 条</span>
    </div>

    <!-- 第二行：关键词（占满剩余宽度） -->
    <label
      class="rvf-kw"
      :class="{ 'is-full': !review.hasFilter && review.chapters.length === 0 }"
    >
      <i class="fa-solid fa-magnifying-glass" />
      <input
        type="search"
        data-filter="keyword"
        aria-label="按关键词过滤问题"
        placeholder="消息 / 规则 / 章节标题…"
        :value="keywordDraft"
        @input="onKeywordInput"
      >
    </label>

    <button
      v-if="review.hasFilter"
      type="button"
      class="rvf-clear"
      data-filter="clear"
      title="恢复默认：全部严重度 / 全部章节 / 全部规则"
      @click="review.resetFilters()"
    >
      <i class="fa-solid fa-rotate-left" /> 清除筛选
    </button>

    <!-- 选中章节：可单个移除；清空走「清除筛选」 -->
    <div
      v-if="review.chapters.length"
      class="rvf-chapters"
      aria-label="已选章节"
    >
      <span
        v-for="id in review.chapters"
        :key="id"
        class="rvf-chapter"
      >
        {{ chapterTitleOf(id) }}
        <button
          type="button"
          class="rvf-chapter-x"
          :data-filter="`chapter-x:${id}`"
          title="移除这个章节筛选"
          @click="removeChapter(id)"
        >
          <i class="fa-solid fa-xmark" />
        </button>
      </span>
    </div>
  </div>
</template>

<style scoped lang="scss">
// 固定槽位的两行 grid（筛选条横跨清单 + 详情，宽度 ≈ 中央栏或中央栏 − 240；
// <720px 折三行）；行内 nowrap，不出现孤立 chip。边框与左右内边距由接入层的
// .rv-filter-row（横跨整行）承担，这里只管槽位。控件视觉沿用时间线筛选行
// .tlf-item / .tlf-scope 的语言
.rv-filters {
  flex-shrink: 0;
  display: grid;
  grid-template-columns: auto auto auto minmax(120px, 1fr) auto auto;
  grid-template-areas:
    'seg volume rules . . sortbox'
    'kw kw kw kw clear chapters';
  align-items: center;
  gap: 6px 8px;
  font-size: 11.5px;
  min-width: 0;
}

.rvf-sev {
  grid-area: seg;
}

.rvf-volume {
  grid-area: volume;
}

.rvf-rules {
  grid-area: rules;
}

.rvf-sortbox {
  grid-area: sortbox;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  justify-self: end;
}

.rvf-kw {
  grid-area: kw;
}

.rvf-clear {
  grid-area: clear;
  justify-self: start;
}

.rvf-chapters {
  grid-area: chapters;
  justify-self: end;
}

// ── 连体分段控件（.tlf-scope 同款）：即点即切的一组 ──────────
.rvf-seg {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 3px;
  border-radius: 8px;
  background: var(--surface-2);
}

.rvf-seg-item {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 22px;
  padding: 0 9px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.2s;

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }

  // 严重度段激活时字着本严重度的色（底仍是轻底，与统计条一致）
  &.is-error.is-active {
    color: var(--rv-sev-error);
  }

  &.is-warning.is-active {
    color: var(--rv-sev-warning);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

// ── 带「卷」标签的下拉（>3 卷）：时间线筛选行 .tlf-item 同款 ──
.rvf-item {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;

  .rvf-label {
    flex-shrink: 0;
    color: var(--ink-muted);
    letter-spacing: 0.08em;
  }

  select {
    height: 28px;
    padding: 0 8px;
    border-radius: 7px;
    border: 1px solid var(--ui-border);
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 12px;
    max-width: 220px;
    outline: none;
    transition: border-color 0.2s;

    &:focus {
      border-color: var(--ink-accent);
    }
  }
}

// ── 规则按钮与展开的规则 chips（展开态落到独立的整行，不挤第一行） ──
.rvf-rules {
  grid-area: rules;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  min-width: 0;

  &.is-open {
    grid-area: auto;
    grid-column: 1 / -1;
    flex-wrap: wrap;
  }
}

.rvf-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 22px;
  padding: 0 8px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  .num {
    color: var(--ink-muted);
  }

  &:hover {
    background: var(--surface-2);
    color: var(--ink-main);
  }

  &.is-active {
    border-color: color-mix(in srgb, var(--ink-accent) 55%, var(--divider));
    background: var(--ink-accent-soft);
    color: var(--ink-accent);

    .num {
      color: var(--ink-accent);
    }
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

.rvf-rules-toggle {
  border-color: var(--ui-border);
}

.rvf-rule {
  height: 20px;
  font-size: 10.5px;
}

// ── 第二行：关键词（占满） / 清除筛选 / 章节 chips ───────────
.rvf-kw {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  height: 28px;
  color: var(--ink-muted);

  // 「清除筛选」与章节 chips 都不出现（无筛选）时，关键词框一直延伸到右边缘，
  // 不在第二行右侧留空
  &.is-full {
    grid-column: 1 / -1;
  }

  input {
    flex: 1;
    min-width: 0;
    width: 100%;
    height: 28px;
    padding: 0 8px;
    border: 1px solid var(--ui-border);
    border-radius: 7px;
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 12px;

    &::placeholder {
      color: var(--ink-disabled);
    }

    &:focus {
      border-color: var(--ink-accent);
      outline: none;
    }
  }
}

.rvf-clear {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 10px;
  border: 1px solid var(--ui-border);
  border-radius: 7px;
  background: var(--input-bg);
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  &:hover {
    color: var(--ink-main);
    border-color: var(--ink-accent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

.rvf-count {
  color: var(--ink-muted);
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }
}

.rvf-chapters {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px;
  max-width: 100%;
  min-width: 0;
}

.rvf-chapter {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 160px;
  height: 20px;
  padding: 0 4px 0 8px;
  border: 1px solid color-mix(in srgb, var(--ink-accent) 40%, var(--divider));
  border-radius: 7px;
  background: var(--ink-accent-soft);
  color: var(--ink-accent);
  font-size: 10.5px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.rvf-chapter-x {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  padding: 0;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: inherit;
  font-size: 9px;
  cursor: pointer;

  &:hover {
    background: color-mix(in srgb, var(--rv-sev-error) 14%, transparent);
    color: var(--rv-sev-error);
  }
}

// ── <720px：折三行（行内对齐，无孤立 chip）。此时处于上下两段档，筛选条宽
// ≈ 中央栏，第一行的约 620px 两行布局放不下，整档折三行 ──────────────
@container rv (max-width: 719px) {
  .rv-filters {
    grid-template-columns: auto auto auto minmax(90px, 1fr) auto;
    grid-template-areas:
      'seg . . . sortbox'
      'volume volume rules rules .'
      'kw kw kw clear chapters';
  }

  .rvf-chapters {
    justify-self: end;
  }
}
</style>

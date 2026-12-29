<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import type { ReviewSeverity } from '@/api/backend'
import { useReviewStore } from '@/stores/review'
import type { ReviewSort } from '@/stores/review'

// 审稿筛选行 — 严重度 / 卷 / 规则类型 / 关键词 / 排序全部落在 review store；
// 这里只做选项与控件的搬运。关键词防抖在组件内做（store.setKeyword 即时生效），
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

/** 卷显示名：0 = 未分卷 */
function volumeLabel(order: number): string {
    return order === 0 ? '未分卷' : volumeOptions.value.find(v => v.order === order)?.name ?? `第${order}卷`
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
    <div
      class="rvf-group"
      role="group"
      aria-label="严重度"
    >
      <button
        v-for="s in SEVERITIES"
        :key="s.sev"
        type="button"
        class="rvf-chip"
        :class="[`is-${s.sev}`, { 'is-active': review.severities.includes(s.sev) }]"
        :data-filter="`sev:${s.sev}`"
        :aria-pressed="review.severities.includes(s.sev)"
        @click="review.toggleSeverity(s.sev)"
      >
        {{ s.label }}
      </button>
    </div>

    <div
      v-if="volumeOptions.length"
      class="rvf-group"
      role="group"
      aria-label="卷"
    >
      <button
        v-for="v in volumeOptions"
        :key="v.order"
        type="button"
        class="rvf-chip"
        :class="{ 'is-active': review.volumes.includes(v.order) }"
        :data-filter="`volume:${v.order}`"
        :aria-pressed="review.volumes.includes(v.order)"
        :title="`只看这一卷的问题（再点一次恢复全部）`"
        @click="review.toggleVolume(v.order)"
      >
        {{ volumeLabel(v.order) }}
      </button>
    </div>

    <!-- 规则类型：展开后逐类切换，徽标显示该类问题数 -->
    <div
      v-if="ruleOptions.length"
      class="rvf-group rvf-rules"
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

    <label class="rvf-kw">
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

    <div
      class="rvf-group"
      role="group"
      aria-label="排序"
    >
      <button
        v-for="s in SORTS"
        :key="s.value"
        type="button"
        class="rvf-sort"
        :class="{ 'is-active': review.sort === s.value }"
        :data-filter="`sort:${s.value}`"
        :aria-pressed="review.sort === s.value"
        :title="s.title"
        @click="review.setSort(s.value)"
      >
        {{ s.label }}
      </button>
    </div>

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

    <span class="rvf-count">共 <span class="num">{{ review.visible.length }}</span> 条</span>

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
.rv-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 8px;
  padding: 8px 0;
  border-bottom: 1px solid var(--divider);
  font-size: 11.5px;
  min-width: 0;
}

.rvf-group {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px;
  min-width: 0;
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

  // 严重度片激活时着本严重度的色（与统计片一致）
  &.is-error.is-active {
    border-color: color-mix(in srgb, var(--rv-sev-error) 55%, var(--divider));
    background: color-mix(in srgb, var(--rv-sev-error) 10%, transparent);
    color: var(--rv-sev-error);
  }

  &.is-warning.is-active {
    border-color: color-mix(in srgb, var(--rv-sev-warning) 55%, var(--divider));
    background: color-mix(in srgb, var(--rv-sev-warning) 10%, transparent);
    color: var(--rv-sev-warning);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

// 规则 chip 行展开时换行铺开
.rvf-rules {
  flex: 1 1 100%;
}

.rvf-rule {
  height: 20px;
  font-size: 10.5px;
}

.rvf-kw {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  color: var(--ink-muted);

  input {
    width: 150px;
    max-width: 100%;
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--divider);
    border-radius: 7px;
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 11.5px;

    &::placeholder {
      color: var(--ink-disabled);
    }

    &:focus {
      border-color: var(--ink-accent);
      outline: none;
    }
  }
}

.rvf-sort {
  display: inline-flex;
  align-items: center;
  height: 22px;
  padding: 0 8px;
  border: none;
  border-radius: 6px;
  background: var(--surface-2);
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

.rvf-clear {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 22px;
  padding: 0 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  &:hover {
    color: var(--ink-main);
    background: var(--surface-2);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

.rvf-count {
  margin-left: auto;
  color: var(--ink-muted);
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }
}

.rvf-chapters {
  flex: 1 1 100%;
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  min-width: 0;
}

.rvf-chapter {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 100%;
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
</style>

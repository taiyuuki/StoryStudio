<script setup lang="ts">
import { computed } from 'vue'
import type { ReviewSeverity } from '@/api/backend'
import { useReviewStore } from '@/stores/review'

// 审稿统计条 — 计数全部来自后端 ReviewOverview.stats（未解决且未被忽略的问题，
// 与右栏诊断面板同口径）。前四片点击即切换对应严重度筛选（与筛选行的严重度
// 多选共用同一个 store 动作），「已忽略」只展示被单条例外吞掉的问题数，不参与筛选。
const review = useReviewStore()

const stats = computed(() => review.overview?.stats ?? null)

/** 四个可点击的严重度片；顺序即展示顺序（错误在前） */
const SEV_CHIPS: readonly { sev: ReviewSeverity; label: string; title: string }[] = [
    { sev: 'error', label: '错误', title: '只看错误级问题（再点一次恢复全部）' },
    { sev: 'warning', label: '警告', title: '只看警告级问题（再点一次恢复全部）' },
    { sev: 'hint', label: '提示', title: '只看提示级问题（再点一次恢复全部）' },
    { sev: 'info', label: '信息', title: '只看信息级问题（再点一次恢复全部）' },
]

function isActive(sev: ReviewSeverity): boolean {
    return review.severities.includes(sev)
}
</script>

<template>
  <div
    v-if="stats"
    class="rv-stats"
    role="group"
    aria-label="问题统计"
  >
    <button
      v-for="chip in SEV_CHIPS"
      :key="chip.sev"
      type="button"
      class="rv-chip"
      :class="[`is-${chip.sev}`, { 'is-active': isActive(chip.sev) }]"
      :data-sev="chip.sev"
      :aria-pressed="isActive(chip.sev)"
      :title="chip.title"
      @click="review.toggleSeverity(chip.sev)"
    >
      {{ chip.label }} <span class="num">{{ stats.counts[chip.sev] }}</span>
    </button>
    <span
      class="rv-chip rv-chip--static"
      data-sev="ignored"
      title="被单条忽略例外吞掉的非错误问题数（详情区可展开查看与恢复）"
    >已忽略 <span class="num">{{ stats.ignored }}</span></span>
    <span class="rv-total">共 <span class="num">{{ stats.counts.total }}</span> 条</span>
  </div>
</template>

<style scoped lang="scss">
// 严重度着色统一走 ReviewView 根上的 CSS 变量（继承穿透组件边界），两级主题换色不用改这里。
// 视觉对齐时间线统计条 .tls-item：无边框文字项、透明底、激活 accent，弱「盒子感」
.rv-stats {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0 2px;
  min-width: 0;
  font-size: 11.5px;
  color: var(--ink-muted);
}

.rv-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.15s;
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }

  &:hover {
    background: var(--surface-2);
    color: var(--ink-main);
  }

  // 激活态用强调色轻底（同 .tls-item 的 is-active），一眼看出在看哪一级
  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--rv-sev-current, var(--ink-accent));

    .num {
      color: var(--rv-sev-current, var(--ink-accent));
    }
  }

  // 各片自己的严重度变量：激活态按片取色（提示 / 信息退回强调色，保持可读）
  &.is-error.is-active {
    --rv-sev-current: var(--rv-sev-error);
  }

  &.is-warning.is-active {
    --rv-sev-current: var(--rv-sev-warning);
  }

  &.is-hint.is-active {
    --rv-sev-current: var(--rv-sev-hint);
  }

  &.is-info.is-active {
    --rv-sev-current: var(--rv-sev-info);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

// 「已忽略」不是筛选，只是计数展示：不可点、不着激活底
.rv-chip--static {
  color: var(--ink-muted);
  cursor: default;

  &:hover {
    background: transparent;
    color: var(--ink-muted);
  }
}

.rv-total {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  color: var(--ink-muted);
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }
}

// 窄中央栏（<900px）下顶栏要尽量保住单行：统计里的「共 N 条」与筛选行右端
// 的计数重复，这里隐藏并收紧统计项，让标题 + 统计 + 动作挤得进一行；
// 仍放不下时整组折行（折行后动作右对齐，顶栏样式承担）
@container rv (max-width: 899px) {
  .rv-total {
    display: none;
  }

  .rv-stats {
    gap: 0 1px;
  }

  .rv-chip {
    padding: 2px 6px;
  }
}
</style>

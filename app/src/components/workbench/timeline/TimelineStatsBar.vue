<script setup lang="ts">
import { computed } from 'vue'
import { useTimelineStore } from '@/stores/timeline'

// 时间线统计条 — 全书级统计（不受筛选影响）；可点击的项直接切换对应筛选，
// 最早 / 最晚时间点击定位到该场景（滚动由 TimelineView 编排）。
const emit = defineEmits<{ locate: [sceneId: string] }>()
const t = useTimelineStore()

const stats = computed(() => t.overview?.stats ?? null)

const datedPct = computed(() => {
    const s = stats.value
    if (!s || s.total === 0) return ''

    return `${Math.round(s.dated / s.total * 100)}%`
})

/** 点击即切换；再次点击同一项恢复「全部」 */
function setTimeState(v: 'dated' | 'unplaced' | 'unset'): void {
    t.timeState = t.timeState === v ? 'any' : v
}
</script>

<template>
  <div
    v-if="stats"
    class="tls"
  >
    <span class="tls-cap">全书</span>
    <button
      class="tls-item"
      :aria-pressed="!t.hasActiveFilters"
      title="点此清空全部筛选"
      @click="t.clearFilters()"
    >
      全部 <span class="num">{{ stats.total }}</span>
    </button>
    <button
      class="tls-item"
      :class="{ 'is-active': t.timeState === 'dated' }"
      :aria-pressed="t.timeState === 'dated'"
      title="只看时间可比的场景"
      @click="setTimeState('dated')"
    >
      已设置时间 <span class="num">{{ stats.dated }}</span><span
        v-if="datedPct"
        class="tls-pct num"
      >（{{ datedPct }}）</span>
    </button>
    <button
      class="tls-item"
      :class="{ 'is-active': t.timeState === 'unset' }"
      :aria-pressed="t.timeState === 'unset'"
      title="只看未设置时间的场景"
      @click="setTimeState('unset')"
    >
      未设置 <span class="num">{{ stats.unset }}</span>
    </button>
    <button
      class="tls-item"
      :class="{ 'is-active': t.timeState === 'unplaced' }"
      :aria-pressed="t.timeState === 'unplaced'"
      title="只看时间无法定位的场景"
      @click="setTimeState('unplaced')"
    >
      时间无法定位 <span class="num">{{ stats.unplaced }}</span>
    </button>
    <button
      class="tls-item"
      :class="{ 'is-active': t.issuesOnly }"
      :aria-pressed="t.issuesOnly"
      title="只看有时间问题的场景"
      @click="t.issuesOnly = !t.issuesOnly"
    >
      有时间问题 <span class="num">{{ t.issueSceneCount }}</span> 个场景
    </button>
    <template v-if="stats.earliest">
      <span class="tls-sep" />
      <button
        class="tls-item tls-locate"
        title="滚到这个场景"
        @click="emit('locate', stats.earliest.scene)"
      >
        最早 <span class="tls-time-label">{{ stats.earliest.label }}</span>
      </button>
    </template>
    <template v-if="stats.latest">
      <button
        class="tls-item tls-locate"
        title="滚到这个场景"
        @click="emit('locate', stats.latest.scene)"
      >
        最晚 <span class="tls-time-label">{{ stats.latest.label }}</span>
      </button>
    </template>
  </div>
</template>

<style scoped lang="scss">
.tls {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 6px;
  padding: 7px 16px;
  border-bottom: 1px solid var(--divider);
  font-size: 11.5px;
  color: var(--ink-muted);
}

.tls-cap {
  margin-right: 4px;
  color: var(--ink-muted);
  letter-spacing: 0.2em;
}

.tls-item {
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

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);

    .num,
    .tls-pct {
      color: var(--ink-accent);
    }
  }
}

.tls-pct {
  opacity: 0.85;
}

.tls-sep {
  width: 1px;
  height: 12px;
  margin: 0 6px;
  background: var(--divider);
}

// 最早 / 最晚：时间标签以强调色呈现
.tls-locate {
  .tls-time-label {
    color: var(--ink-accent);
  }
}
</style>

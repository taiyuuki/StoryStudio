<script setup lang="ts">
import { computed } from 'vue'
import { useTimelineStore } from '@/stores/timeline'
import type { TimelineTimeState } from '@/stores/timeline'

// 时间线筛选行 — 条件全部可组合；语义与后端 TimelineFilter::matches 一致
// （比较逻辑在 timeline store，这里只做选项与控件的搬运）。
const t = useTimelineStore()

// 章选项随所选卷过滤；「第N章」用全书阅读序号（chapters 下标 + 1）
const chapterOptions = computed(() => {
    const all = t.chapters
    const list = t.volume == null ? all : all.filter(c => c.volumeOrder === t.volume)

    return list.map(c => ({ id: c.id, no: all.indexOf(c) + 1, title: c.title }))
})

// 原生 select 的 v-model 只会给字符串：卷号与时间状态经计算属性收口类型
const volumeModel = computed<number | null>({
    get: () => t.volume,
    set: v => {
        t.volume = typeof v === 'number' ? v : null
    },
})

const timeStateModel = computed<TimelineTimeState>({
    get: () => t.timeState,
    set: v => {
        t.timeState = v === 'dated' || v === 'unplaced' || v === 'unset' ? v : 'any'
    },
})
</script>

<template>
  <div
    class="tlf"
    role="search"
    aria-label="时间线筛选"
  >
    <label
      v-if="t.volumes.length > 0"
      class="tlf-item"
    >
      <span class="tlf-label">卷</span>
      <select v-model="volumeModel">
        <option :value="null">
          全部
        </option>
        <option
          v-for="v in t.volumes"
          :key="v.order"
          :value="v.order"
        >
          {{ v.name }}
        </option>
      </select>
    </label>

    <label class="tlf-item">
      <span class="tlf-label">章</span>
      <select v-model="t.chapter">
        <option :value="null">
          全部
        </option>
        <option
          v-for="c in chapterOptions"
          :key="c.id"
          :value="c.id"
        >
          第{{ c.no }}章 {{ c.title }}
        </option>
      </select>
    </label>

    <label class="tlf-item">
      <span class="tlf-label">角色</span>
      <select v-model="t.character">
        <option :value="null">
          全部
        </option>
        <option
          v-for="c in t.characters"
          :key="c.id"
          :value="c.id"
        >
          {{ c.displayName }}
        </option>
      </select>
    </label>

    <!-- 选中角色后出现的小范围开关 -->
    <div
      v-if="t.character"
      class="tlf-scope"
      role="group"
      aria-label="角色出场范围"
    >
      <button
        class="tlf-scope-btn"
        :class="{ 'is-active': !t.characterConfirmedOnly }"
        :aria-pressed="!t.characterConfirmedOnly"
        @click="t.characterConfirmedOnly = false"
      >
        出场或提及
      </button>
      <button
        class="tlf-scope-btn"
        :class="{ 'is-active': t.characterConfirmedOnly }"
        :aria-pressed="t.characterConfirmedOnly"
        @click="t.characterConfirmedOnly = true"
      >
        仅确认出场
      </button>
    </div>

    <label class="tlf-item">
      <span class="tlf-label">POV</span>
      <select v-model="t.pov">
        <option :value="null">
          全部
        </option>
        <option
          v-for="c in t.characters"
          :key="c.id"
          :value="c.id"
        >
          {{ c.displayName }}
        </option>
      </select>
    </label>

    <!-- 时间范围：只用后端给出的时间点，前端完全不解析时间 -->
    <label class="tlf-item">
      <span class="tlf-label">起</span>
      <select v-model.number="t.timeFrom">
        <option :value="null">
          不限
        </option>
        <option
          v-for="p in t.timeOptions"
          :key="p.ordinal"
          :value="p.ordinal"
        >
          {{ p.label }}
        </option>
      </select>
    </label>
    <label class="tlf-item">
      <span class="tlf-label">止</span>
      <select v-model.number="t.timeTo">
        <option :value="null">
          不限
        </option>
        <option
          v-for="p in t.timeOptions"
          :key="p.ordinal"
          :value="p.ordinal"
        >
          {{ p.label }}
        </option>
      </select>
    </label>

    <label class="tlf-item">
      <span class="tlf-label">时间</span>
      <select v-model="timeStateModel">
        <option value="any">
          全部
        </option>
        <option value="dated">
          时间可比
        </option>
        <option value="unplaced">
          时间无法定位
        </option>
        <option value="unset">
          未设置时间
        </option>
      </select>
    </label>

    <label class="tlf-check">
      <input
        v-model="t.issuesOnly"
        type="checkbox"
      >
      仅看有时间问题的场景
    </label>

    <label class="tlf-item tlf-kw">
      <span class="tlf-label">关键词</span>
      <input
        v-model="t.keyword"
        placeholder="标题 / 摘要"
      >
    </label>

    <button
      class="ink-btn ink-btn--sm"
      :disabled="!t.hasActiveFilters"
      @click="t.clearFilters()"
    >
      清空
    </button>

    <span class="tlf-count">当前 <span class="num">{{ t.visibleCount }}</span> / 全书 <span class="num">{{ t.totalCount }}</span> 个场景</span>
  </div>
</template>

<style scoped lang="scss">
.tlf {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
  padding: 10px 16px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 55%, transparent);
  font-size: 12px;
}

.tlf-item {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;

  .tlf-label {
    flex-shrink: 0;
    color: var(--ink-muted);
    letter-spacing: 0.08em;
  }

  select,
  input {
    height: 28px;
    padding: 0 8px;
    border-radius: 7px;
    border: 1px solid var(--ui-border);
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 12px;
    max-width: 200px;
    outline: none;
    transition: border-color 0.2s;

    &:focus {
      border-color: var(--ink-accent);
    }
  }

  input {
    width: 130px;

    &::placeholder {
      color: var(--ink-disabled);
    }
  }
}

.tlf-kw {
  flex-shrink: 0;
}

// 角色出场范围开关（诊断面板同款分段控件）
.tlf-scope {
  display: inline-flex;
  gap: 3px;
  padding: 3px;
  border-radius: 8px;
  background: var(--surface-2);
}

.tlf-scope-btn {
  display: inline-flex;
  align-items: center;
  height: 22px;
  padding: 0 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  cursor: pointer;
  transition: all 0.2s;

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }
}

.tlf-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--ink-sec);
  cursor: pointer;
  white-space: nowrap;

  input {
    accent-color: var(--ink-accent);
  }
}

.tlf-count {
  margin-left: auto;
  color: var(--ink-muted);
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }
}
</style>

<script setup lang="ts">
import { computed } from 'vue'
import { PLAN_STATUS_LABELS } from './progress.fixture'
import type { PlanStatus } from './progress.fixture'
import type { ProgressChapterDto } from '@/api/backend'

// 写作进度看板的章行 — 纯展示：标题 / 状态 / 字数 / 场景片段数，动作只 emit：
// 「继续写作」发 enter（目标是本章第一个 0 字场景，没有则最后一个场景——续写
// 优先补空场景，写满的章落到章尾），计划展开收起发 togglePlan。不建章、不改
// 计划、不调 AI、不自己跳转。
//
// 「有正文」= 关联到阅读结构里的章且有场景；dangling（chapterId 在但不在阅读
// 序）与虚拟计划章都按无正文处理，行主操作只展开计划详情。草稿字数只是行内
// 标注，绝不计入任何已保存字数、不影响百分比。
//
// 可达性：行容器不做 role="button"（嵌套按钮属嵌套可交互元素），行的主操作
// 是标题本身的原生按钮（Tab 可达，Enter / Space 合成 click）；「继续写作」
// 与「计划」是行内另两个独立按钮；行容器的鼠标点击只是便利入口。
const props = defineProps<{

    /** 本行数据（progress_overview 的一章） */
    row: ProgressChapterDto

    /** 本行唯一键（父组件生成；用作计划展开区的 id） */
    rowKey: string

    /** 单章目标字数（outline 的 chapter_words）；null = 未设，不做比较 */
    chapterTargetWords: number | null

    /** 当前编辑的场景落在本章（行内标「正在写」+ aria-current） */
    current: boolean

    /** 当前场景尚未保存的草稿字数；null = 没有草稿（仅 current 为 true 时有意义） */
    draftWords: number | null

    /** 计划详情是否展开 */
    planOpen: boolean
}>()

const emit = defineEmits<{

    /** 继续写作——参数是本章的目标场景 ID */
    enter: [sceneId: string]

    /** 展开 / 收起计划详情 */
    togglePlan: []
}>()

const row = computed(() => props.row)

/** 有正文：绑定到阅读结构的章且有场景；行点击 = 继续写作 */
const hasBody = computed(() =>
    row.value.chapterId !== null && row.value.readingIndex !== null && row.value.scenes.length > 0)

/** 失效引用：计划写了章节 ID 但该章不在阅读结构里；按无正文处理 */
const dangling = computed(() => row.value.chapterId !== null && row.value.readingIndex === null)

/** 行可点：有正文点 = 继续写作；无正文但有计划点 = 展开计划 */
const clickable = computed(() => hasBody.value || row.value.plan !== null)

const statusKind = computed(() => row.value.plan?.status ?? 'none')

const statusLabel = computed(() => {
    const p = row.value.plan
    if (!p) return '无计划'

    return PLAN_STATUS_LABELS[p.status as PlanStatus] ?? p.status
})

/** 「继续写作」的目标场景：优先第一个 0 字场景（补空），没有则最后一个（章尾续写） */
const targetSceneId = computed(() => {
    const scenes = row.value.scenes
    const empty = scenes.find(s => s.wordCount === 0)
    if (empty) return empty.id

    return scenes[scenes.length - 1]?.id ?? null
})

const readingLabel = computed(() =>
    row.value.readingIndex === null ? null : `第 ${row.value.readingIndex + 1} 章`)

/** 字数文本：有正文显示字数（设了单章目标则成对显示）；无正文不显示 0 字，只说未动笔 */
const wordsText = computed(() => {
    if (!hasBody.value) return '未动笔'
    const target = props.chapterTargetWords

    return target === null ? `${row.value.wordCount} 字` : `${row.value.wordCount} / ${target}`
})

/** 与单章目标的差额小标记；恰好相等不出标记 */
const diffText = computed(() => {
    const target = props.chapterTargetWords
    if (!hasBody.value || target === null) return null
    if (row.value.wordCount < target) return `不足 ${target - row.value.wordCount} 字`
    if (row.value.wordCount > target) return `超出 ${row.value.wordCount - target} 字`

    return null
})

const sceneText = computed(() =>
    hasBody.value ? `${row.value.scenes.length} 场景 · ${row.value.fragmentCount} 片段` : null)

// ── 交互 ──────────────────────────────────────────────────
// 键盘全走原生按钮（标题主按钮 / 继续写作 / 计划），Enter / Space 由浏览器合成
// click，行容器不再挂 keydown——否则内层按钮的按键冒泡上来会被当成行激活、还
// 会吞掉按钮自己的点击（返修前正是这个缺陷）。行容器的鼠标点击只是便利入口，
// 行内按钮一律 stopPropagation 防止重复触发。
function activate(): void {
    if (hasBody.value && targetSceneId.value) {
        emit('enter', targetSceneId.value)

        return
    }
    if (row.value.plan !== null) emit('togglePlan')
}

/** 行容器便利点击（鼠标点行空白处；键盘不经过这里） */
function onRowClick(): void {
    if (!clickable.value) return
    activate()
}

/** 标题主按钮：键盘到达的行主操作（有正文 = 继续写作；无正文 = 展开计划） */
function onTitleActivate(e?: { stopPropagation?: () => void }): void {
    e?.stopPropagation?.()
    activate()
}

function onContinueClick(e?: { stopPropagation?: () => void }): void {
    e?.stopPropagation?.()
    if (targetSceneId.value) emit('enter', targetSceneId.value)
}

function onPlanToggleClick(e?: { stopPropagation?: () => void }): void {
    e?.stopPropagation?.()
    emit('togglePlan')
}
</script>

<template>
  <div
    class="pw-row"
    :class="{ 'is-clickable': clickable, 'is-current': current, 'is-dangling': dangling }"
    :data-chapter-key="rowKey"
    :data-status="statusKind"
    :data-has-body="hasBody ? 'true' : 'false'"
    :aria-current="current ? 'true' : undefined"
    @click="onRowClick"
  >
    <div class="pw-row-title-line">
      <span
        v-if="readingLabel"
        class="pw-row-index"
      >{{ readingLabel }}</span>
      <button
        v-if="clickable"
        type="button"
        class="pw-row-title-btn"
        :data-action="hasBody ? 'row-enter' : 'row-plan'"
        :aria-expanded="hasBody ? undefined : planOpen"
        @click="onTitleActivate($event)"
      >
        {{ row.title }}
      </button>
      <span
        v-else
        class="pw-row-title"
      >{{ row.title }}</span>
      <span
        v-if="current"
        class="pw-badge is-current"
      >正在写</span>
      <span
        v-if="current && draftWords !== null"
        class="pw-badge is-draft"
      >草稿 {{ draftWords }} 字 · 未保存</span>
    </div>
    <div class="pw-row-meta">
      <span
        class="pw-badge is-status"
        :data-status="statusKind"
      >{{ statusLabel }}</span>
      <span
        v-if="row.duplicatePlanCount > 0"
        class="pw-badge is-dup"
      >另有 {{ row.duplicatePlanCount }} 条计划绑到此章</span>
      <span
        class="pw-row-words"
        :class="{ num: hasBody }"
      >{{ wordsText }}</span>
      <span
        v-if="diffText"
        class="pw-row-diff"
        :class="{ 'is-over': chapterTargetWords !== null && row.wordCount > chapterTargetWords }"
      >{{ diffText }}</span>
      <span
        v-if="sceneText"
        class="pw-row-scenes"
      >{{ sceneText }}</span>
      <span
        v-if="dangling"
        class="pw-row-dangling"
      >计划指向的章节不在阅读结构里</span>
    </div>
    <div
      v-if="hasBody || row.plan !== null"
      class="pw-row-actions"
    >
      <button
        v-if="hasBody"
        type="button"
        class="pw-mini-btn is-primary"
        data-action="continue"
        :data-scene-id="targetSceneId"
        @click="onContinueClick($event)"
      >
        继续写作
      </button>
      <button
        v-if="row.plan !== null"
        type="button"
        class="pw-mini-btn"
        data-action="toggle-plan"
        :aria-expanded="planOpen"
        :aria-controls="`pw-plan-${rowKey}`"
        @click="onPlanToggleClick($event)"
      >
        {{ planOpen ? '收起计划' : '计划' }}
      </button>
    </div>
    <div
      v-if="planOpen && row.plan !== null"
      :id="`pw-plan-${rowKey}`"
      class="pw-plan"
    >
      <p
        v-if="row.plan.goal"
        class="pw-plan-line"
      >
        <span class="pw-plan-k">目标</span>{{ row.plan.goal }}
      </p>
      <ul
        v-if="row.plan.beats.length > 0"
        class="pw-plan-beats"
      >
        <li
          v-for="(beat, i) in row.plan.beats"
          :key="i"
        >
          {{ beat }}
        </li>
      </ul>
      <p
        v-if="row.plan.summary"
        class="pw-plan-line"
      >
        <span class="pw-plan-k">概要</span>{{ row.plan.summary }}
      </p>
      <p
        v-if="row.plan.hook"
        class="pw-plan-line"
      >
        <span class="pw-plan-k">钩子</span>{{ row.plan.hook }}
      </p>
      <p
        v-if="row.plan.notes"
        class="pw-plan-line"
      >
        <span class="pw-plan-k">备注</span>{{ row.plan.notes }}
      </p>
    </div>
  </div>
</template>

<style scoped lang="scss">
// 行容器在 300px 窄栏下也要不溢出：全部 flex 换行、min-width: 0、不设固定宽
.pw-row {
  min-width: 0;
  padding: 8px 10px;
  border: 1px solid var(--divider);
  border-radius: 9px;
  background: color-mix(in srgb, var(--surface-1) 70%, transparent);

  &.is-clickable {
    cursor: pointer;

    &:hover {
      border-color: var(--ui-border-hover);
      background: color-mix(in srgb, var(--surface-2) 60%, transparent);
    }
  }

  // 当前场景所在行：淡强调底 + aria-current，一眼看到自己写在哪
  &.is-current {
    border-color: color-mix(in srgb, var(--ink-accent) 45%, var(--divider));
    background: color-mix(in srgb, var(--ink-accent-soft) 55%, transparent);
  }

  // 失效引用行：淡危险底，提示计划与正文对不上
  &.is-dangling {
    border-color: color-mix(in srgb, var(--state-danger) 40%, var(--divider));
  }
}

.pw-row-title-line {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 8px;
  min-width: 0;
}

.pw-row-index {
  flex-shrink: 0;
  font-size: 10.5px;
  color: var(--ink-disabled);
  white-space: nowrap;
}

.pw-row-title {
  min-width: 0;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--ink-main);
  overflow-wrap: anywhere;
}

// 标题主按钮 = 行的主操作（有正文 = 继续写作；无正文 = 展开计划），键盘从这里
// 到达；样式与纯文本标题一致，hover / focus 提示可点
.pw-row-title-btn {
  display: inline;
  min-width: 0;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--ink-main);
  font-family: inherit;
  font-size: 12.5px;
  font-weight: 600;
  text-align: left;
  overflow-wrap: anywhere;
  cursor: pointer;

  &:hover {
    color: var(--pw-accent-ink, var(--ink-accent));
    text-decoration: underline;
    text-underline-offset: 3px;
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
    border-radius: 2px;
  }
}

.pw-row-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 8px;
  min-width: 0;
  margin-top: 3px;
  font-size: 11px;
  color: var(--ink-muted);
}

.pw-row-words {
  flex-shrink: 0;
  color: var(--ink-sec);
}

.pw-row-diff {
  flex-shrink: 0;
  font-size: 10.5px;
  color: var(--ink-warning);

  &.is-over {
    color: var(--pw-accent-ink, var(--ink-accent));
  }
}

.pw-row-scenes {
  min-width: 0;
  font-size: 10.5px;
  color: var(--ink-disabled);
}

.pw-row-dangling {
  min-width: 0;
  font-size: 10.5px;
  color: var(--pw-danger-ink, var(--state-danger));
  overflow-wrap: anywhere;
}

.pw-badge {
  display: inline-flex;
  align-items: baseline;
  flex-shrink: 0;
  max-width: 100%;
  padding: 0 7px;
  border-radius: 6px;
  border: 1px solid var(--divider);
  font-size: 10.5px;
  white-space: nowrap;

  &.is-current {
    border-color: color-mix(in srgb, var(--ink-accent) 55%, transparent);
    background: var(--ink-accent-soft);
    color: var(--pw-accent-ink, var(--ink-accent));
    font-weight: 600;
  }

  // 草稿字数是「还没保存的」——用警示色，与已保存字数拉开距离
  &.is-draft {
    border-color: color-mix(in srgb, var(--ink-warning) 55%, transparent);
    background: color-mix(in srgb, var(--ink-warning) 10%, transparent);
    color: var(--ink-warning);
  }

  &.is-dup {
    border-style: dashed;
    color: var(--ink-muted);
  }
}

.pw-row-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 6px;
}

.pw-mini-btn {
  display: inline-flex;
  align-items: center;
  height: 22px;
  padding: 0 9px;
  border: 1px solid var(--divider);
  border-radius: 8px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  white-space: nowrap;
  cursor: pointer;
  transition: all 0.15s;

  &:hover {
    color: var(--pw-accent-ink, var(--ink-accent));
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }

  &.is-primary {
    border-color: color-mix(in srgb, var(--ink-accent) 45%, var(--divider));
    color: var(--pw-accent-ink, var(--ink-accent));
    font-weight: 600;
  }
}

// ── 计划详情（只读展开；空字段不渲染） ──────────────────────
.pw-plan {
  margin-top: 6px;
  padding-top: 6px;
  border-top: 1px dashed var(--divider);
  font-size: 11.5px;
  color: var(--ink-sec);
}

.pw-plan-line {
  display: flex;
  flex-wrap: wrap;
  gap: 2px 8px;
  margin: 3px 0 0;
  min-width: 0;
  overflow-wrap: anywhere;
}

.pw-plan-k {
  flex-shrink: 0;
  font-size: 10.5px;
  color: var(--ink-disabled);
}

.pw-plan-beats {
  margin: 4px 0 0;
  padding-left: 18px;
  color: var(--ink-sec);

  li {
    margin: 2px 0;
    overflow-wrap: anywhere;
  }
}
</style>

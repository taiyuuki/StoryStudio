<script setup lang="ts">
import { ANCHOR_KIND_LABEL, locationText, observerLine } from './threadBoard'
import type { ThreadAnchorDto } from '@/api/backend'

// 看板展开区里的一行触点。定位得到的触点是一个按钮：点它跳回那一场的正文
// （跳转动作由父组件 emit 出去完成）；定位不到的失效引用是纯文本，可见、带原 ID、不可跳。
// 单独拆成小组件还有个用处：SSR 单测可以直接渲染它，钉住「失效引用不可点」。
const props = defineProps<{
    anchor: ThreadAnchorDto

    /** 这一处是不是编辑器正打开的场景（用于标注「当前场景」） */
    isCurrent: boolean
}>()

const emit = defineEmits<{ enter: [sceneId: string] }>()
</script>

<template>
  <!-- 带文字的元素写成单行，避免 Vue 把跨行留白压成空格落进文本 -->
  <li
    class="tb-touch"
    :class="{ 'is-dead': !props.anchor.located, 'is-future': props.anchor.future }"
    :data-touch-scene="props.anchor.scene"
    :data-located="props.anchor.located ? 'true' : 'false'"
  >
    <button
      v-if="props.anchor.located"
      type="button"
      class="tb-touch-btn"
      :data-scene-id="props.anchor.scene"
      title="进入这一场的正文"
      @click="emit('enter', props.anchor.scene)"
    >
      <span class="tb-touch-kind">{{ ANCHOR_KIND_LABEL[props.anchor.kind] ?? props.anchor.kind }}</span>
      <span class="tb-touch-loc">{{ locationText(props.anchor) }}</span>
      <span
        v-if="props.anchor.kind === 'knowledge'"
        class="tb-touch-obs"
      >{{ observerLine(props.anchor) }}</span>
      <span
        v-if="props.anchor.future"
        class="tb-flag"
      >参照章之后</span>
      <span
        v-if="props.isCurrent"
        class="tb-flag is-now"
      >当前场景</span>
    </button>
    <span
      v-else
      class="tb-touch-dead"
    >
      <span class="tb-touch-kind">{{ ANCHOR_KIND_LABEL[props.anchor.kind] ?? props.anchor.kind }}</span>
      <span
        class="tb-touch-loc"
        :title="props.anchor.scene"
      >{{ props.anchor.scene }}</span>
      <span class="tb-flag is-dead-flag">失效引用</span>
    </span>
  </li>
</template>

<style scoped lang="scss">
// 小字号强调色：纯 token 在小字号下对比度不足（与叙事结构视图同一种调法），
// 向正文墨色调两成，两套主题都过 AA；仍全部由主题 token 调出
.tb-touch {
  min-width: 0;
  --tb-accent-ink: color-mix(in srgb, var(--ink-accent) 80%, var(--ink-main));
}

// 可跳的触点：整行是一个原生按钮（Tab 可达，Enter / 空格触发）
.tb-touch-btn {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 10px;
  width: 100%;
  min-width: 0;
  padding: 3px 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
  transition: background-color 0.15s, color 0.15s;

  &:hover {
    background: var(--ink-accent-soft);
    color: var(--ink-main);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}

// 失效引用：可见、带原 ID，但不可点（不是按钮，Tab 也不落在它上面）
.tb-touch-dead {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 10px;
  padding: 3px 8px;
  color: var(--ink-disabled);
  font-size: 12px;
}

.tb-touch-kind {
  flex-shrink: 0;
  color: var(--tb-accent-ink);
}

.tb-touch-loc {
  min-width: 0;
  overflow-wrap: anywhere;
}

.tb-touch-obs {
  min-width: 0;
  color: var(--ink-muted);
  overflow-wrap: anywhere;
}

.tb-flag {
  flex-shrink: 0;
  padding: 0 6px;
  border: 1px dashed var(--ink-muted);
  border-radius: 6px;
  color: var(--ink-muted);
  font-size: 10.5px;
  white-space: nowrap;

  // 参照章之后：只是预告 / 倒填，用中性色说明，不冒充问题
  &.is-now {
    border-color: var(--ink-accent);
    color: var(--tb-accent-ink);
  }

  &.is-dead-flag {
    border-color: var(--state-danger);
    color: var(--state-danger);
  }
}
</style>

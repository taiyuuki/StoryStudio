<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'

// 底部固定操作区 — 影响范围一句话、阻塞原因、过期重试与两步确认。所有判定
// （canExecute / blockReason / impact / stale）都来自 store，这里只做展示与
// 确认流程：第一次点「确认替换」只进入确认态，再点才真正执行，返回可退回。
const replace = useReplaceStore()
const ui = useUiStore()

/** 二次确认态（null = 未确认） */
const confirming = ref(false)

// 条件一变 canExecute 翻 false（重新预览、被阻塞、清空勾选）：确认态退场，
// 不让「确认替换 N 处」的 N 与实际勾选脱节
watch(() => replace.canExecute, ok => {
    if (!ok) confirming.value = false
})

const impactText = computed(() => {
    const { matches, chapters, fragments } = replace.impact
    if (matches === 0) return ''

    return `即将替换 ${matches} 处内容，涉及 ${chapters} 章、${fragments} 个片段。此次操作将自动创建恢复记录。`
})

function onConfirm(): void {
    if (!confirming.value) {
        confirming.value = true

        return
    }
    confirming.value = false
    void replace.execute()
}
</script>

<template>
  <div
    class="rp-bar"
    data-area="action-bar"
  >
    <!-- 阻塞（草稿 / 保存中 / 冲突）：给出原因，执行按钮禁用 -->
    <p
      v-if="replace.blockReason"
      class="rp-bar-note"
      data-state="blocked"
    >
      <i class="fa-solid fa-triangle-exclamation" />{{ replace.blockReason }}
    </p>
    <!-- 过期：重新预览是唯一出路，不允许带着旧计划提交 -->
    <p
      v-else-if="replace.stale"
      class="rp-bar-note"
      data-state="stale"
    >
      <i class="fa-solid fa-rotate" />预览后正文有了变化，请重新预览
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="repreview"
        :disabled="replace.previewing"
        @click="void replace.runPreview()"
      >
        <i class="fa-solid fa-rotate" />重新预览
      </button>
    </p>
    <p
      v-else-if="impactText"
      class="rp-bar-impact"
      data-state="impact"
    >
      {{ impactText }}
    </p>
    <p
      v-else
      class="rp-bar-impact is-idle"
      data-state="idle"
    >
      在清单里勾选要替换的内容（替换后无变化的条目不会写入）
    </p>

    <div class="rp-bar-actions">
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="cancel"
        title="收起工作台，回到正文（Esc 也可关闭）"
        @click="ui.replaceOpen = false"
      >
        取消
      </button>
      <template v-if="confirming">
        <span
          class="rp-confirm"
          data-state="confirming"
        >确认替换 {{ replace.impact.matches }} 处？</span>
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="confirm-cancel"
          @click="confirming = false"
        >
          返回
        </button>
        <button
          type="button"
          class="ink-btn ink-btn--sm ink-btn--primary"
          data-action="confirm"
          :disabled="replace.executing || !replace.canExecute"
          @click="onConfirm"
        >
          <i :class="replace.executing ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-repeat'" />
          {{ replace.executing ? '正在替换…' : '确认替换' }}
        </button>
      </template>
      <button
        v-else
        type="button"
        class="ink-btn ink-btn--sm ink-btn--primary"
        data-action="confirm"
        :disabled="!replace.canExecute || replace.executing"
        @click="onConfirm"
      >
        <i :class="replace.executing ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-repeat'" />
        {{ replace.executing ? '正在替换…' : '确认替换' }}
      </button>
    </div>
  </div>
</template>

<style scoped lang="scss">
.rp-bar {
  flex-shrink: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 14px;
  padding: 9px 12px;
  border-top: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 70%, transparent);
}

.rp-bar-impact {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-size: 11.5px;
  color: var(--ink-sec);

  &.is-idle {
    color: var(--ink-muted);
  }
}

.rp-bar-note {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  margin: 0;
  font-size: 11.5px;
  color: var(--state-danger);

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  &[data-state='stale'] {
    color: var(--state-warning);
  }

  overflow-wrap: anywhere;
}

.rp-bar-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-left: auto;
  flex-shrink: 0;
}

.rp-confirm {
  font-size: 12px;
  color: var(--ink-main);
}
</style>

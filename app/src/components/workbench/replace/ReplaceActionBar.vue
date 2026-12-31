<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'

// 底部固定操作区 — 影响范围一句话、阻塞原因、过期重试与两步确认。所有判定
// （canExecute / blockReason / impact / stale）都来自 store，这里只做展示与
// 确认流程：第一次点「确认替换」只进入确认态，再点才真正执行，返回可退回。
// 确认绑定 selectionKey（计划 ID + 排序后的选中 ID）：重新预览、交换勾选、
// 切换会话都会让它退回第一步，第二次点击前再核对一次（双保险）。
const replace = useReplaceStore()
const ui = useUiStore()

/** 二次确认态（null = 未确认） */
const confirming = ref(false)

/** 进入确认态那一刻记下的指纹与数量：提示不随外部变化漂移 */
const confirmedKey = ref('')
const confirmedMatches = ref(0)

// 条件一变 canExecute 翻 false（重新预览、被阻塞、清空勾选）：确认态退场，
// 不让「确认替换 N 处」的 N 与实际勾选脱节
watch(() => replace.canExecute, ok => {
    if (!ok) confirming.value = false
})

// 预览在途：退回第一步。在途预览可能整份换掉计划，「确认 N 处」对旧计划不再
// 成立（canExecute 也含 !previewing，这里显式退场）；预览落地后 selectionKey
// 必变，同样退回
watch(() => replace.previewing, p => {
    if (p) resetConfirm()
})

// 确认只对「这份计划 + 这组勾选」有效：指纹一变（重新预览换计划、相同数量
// 交换勾选、会话切换清场）就退回第一步——数量相同也不再是同一笔确认
watch(() => replace.selectionKey, () => {
    if (confirming.value) resetConfirm()
})

// 工作台是 v-show 常驻挂载（组件不卸载）：关闭时退回第一步，重开不带旧确认
watch(() => ui.replaceOpen, open => {
    if (!open && confirming.value) resetConfirm()
})

const impactText = computed(() => {
    const { matches, chapters, fragments } = replace.impact
    if (matches === 0) return ''

    return `即将替换 ${matches} 处内容，涉及 ${chapters} 章、${fragments} 个片段。此次操作将自动创建恢复记录。`
})

function resetConfirm(): void {
    confirming.value = false
    confirmedKey.value = ''
    confirmedMatches.value = 0
}

function onConfirm(): void {

    // 预览在途不得提交：回执没回来前连计划都可能被换掉（canExecute 同样拦，
    // 这里兜住第二次点击的路径）
    if (replace.previewing) return
    if (!confirming.value) {
        confirming.value = true
        confirmedKey.value = replace.selectionKey
        confirmedMatches.value = replace.impact.matches

        return
    }

    // 双保险：指纹与记下的不一致就不执行（理论上前面的 watch 已退场）
    if (confirmedKey.value !== replace.selectionKey) {
        resetConfirm()

        return
    }
    resetConfirm()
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
        >确认替换 {{ confirmedMatches }} 处？</span>
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="confirm-cancel"
          @click="resetConfirm"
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

<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import ReplaceActionBar from './ReplaceActionBar.vue'
import ReplaceConditions from './ReplaceConditions.vue'
import ReplaceHistory from './ReplaceHistory.vue'
import ReplaceMatchList from './ReplaceMatchList.vue'
import ReplaceResult from './ReplaceResult.vue'
import ReplaceScopeTree from './ReplaceScopeTree.vue'
import HelpTip from '@/components/common/HelpTip.vue'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'

// 查找替换工作台 — 盖在中央栏的预览 / 勾选 / 执行视图。条件、计划、选择、
// 执行与历史的编排全在 replace store（安全规则见 store 文件头），这里只做
// 视图分派（预览 ↔ 历史）、顶栏与三档布局接线。打开 / 关闭由 ui.replaceOpen
// 控制（WorkbenchView 负责首开挂载与焦点），Esc 在视图内关闭。
const replace = useReplaceStore()
const ui = useUiStore()

/** 视图模式：预览清单 ↔ 修改历史（store 的数据不随模式清空，返回原样保留） */
const historyOpen = ref(false)

/** 「查看修改记录」要展开的批次（进入历史视图时带上） */
const expandBatchId = ref<string | null>(null)

const rootEl = ref<HTMLElement | null>(null)

// 打开 / 切回本视图时把焦点移进根节点（tabindex="-1"）：Esc 关得掉、Tab 进得去；
// WorkbenchView 的打开 watcher 已做一次，这里兜住模式切换
watch(() => ui.replaceOpen, open => {
    if (open) void nextTick(() => rootEl.value?.focus())
})
watch(historyOpen, () => {
    void nextTick(() => rootEl.value?.focus())
})

/** Esc 关闭（焦点在输入控件里时先归控件的原生行为，不关工作台） */
function onKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return
    const tag = (e.target as { tagName?: string } | null)?.tagName
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return
    ui.replaceOpen = false
}

/** 结果面板的「查看修改记录 / 进入历史恢复」：切历史视图并展开该批次 */
function viewBatch(batchId: string): void {
    expandBatchId.value = batchId
    historyOpen.value = true
}

// 查找内容为空 → 引导空态（有查找内容才进预览 / 勾选 / 执行的流程）
const hasQuery = computed(() => replace.query.trim().length > 0)
</script>

<template>
  <section
    ref="rootEl"
    class="rp-view"
    data-view="replace"
    :data-mode="historyOpen ? 'history' : 'workbench'"
    aria-label="查找替换"
    tabindex="-1"
    @keydown="onKeydown"
  >
    <!-- 顶栏：标题 + 说明 ｜ 历史 / 关闭。语言与审稿工作台同源 -->
    <header class="rp-top">
      <div class="rp-title-group">
        <h2 class="rp-title">
          查找替换
        </h2>
        <HelpTip
          label="关于查找替换"
          :width="300"
        >
          <p>普通文本按字面查找；勾选<b>正则</b>默认多行模式，替换里可用 <b>$1</b> 引用捕获分组。</p>
          <p>预览<b>不会改动任何正文</b>；确认执行会自动创建恢复记录，之后可从历史里整批撤销。</p>
          <p>有未保存草稿、保存中或冲突的片段会被阻止提交；预览后正文又变了会要求重新预览。</p>
        </HelpTip>
      </div>
      <div class="rp-actions">
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="history-toggle"
          :title="historyOpen ? '返回预览清单' : '查看修改记录：撤销整批替换或恢复未完成的批次'"
          @click="historyOpen = !historyOpen"
        >
          <i class="fa-solid fa-clock-rotate-left" />
          {{ historyOpen ? '返回预览' : '历史' }}
        </button>
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="close"
          title="收起查找替换工作台，回到正文（Esc 也可关闭）"
          @click="ui.replaceOpen = false"
        >
          关闭
        </button>
      </div>
    </header>

    <!-- 预览模式：条件区 → 分布树 | 清单 → 结果 → 操作区 -->
    <template v-if="!historyOpen">
      <ReplaceConditions />

      <!-- 查找内容为空：引导空态（不发预览） -->
      <div
        v-if="!hasQuery"
        class="rp-body-state"
        data-state="empty-query"
      >
        <i class="fa-solid fa-magnifying-glass" />
        <p>输入要查找的内容，预览全书命中</p>
        <p class="rp-body-state-sub">
          支持区分大小写与正则；预览不会改动任何正文
        </p>
      </div>

      <div
        v-else
        class="rp-body"
      >
        <aside class="rp-tree-col">
          <ReplaceScopeTree />
        </aside>
        <div class="rp-list-col">
          <ReplaceMatchList />
        </div>
      </div>

      <ReplaceResult @view-batch="viewBatch" />
      <ReplaceActionBar />
    </template>

    <!-- 历史模式：批次列表（整块替换主体，条件区与操作区不参与） -->
    <ReplaceHistory
      v-else
      :expand-id="expandBatchId"
      class="rp-his-view"
    />
  </section>
</template>

<style scoped lang="scss">
// 盖在中央栏上（z-index 8 在宿主层给）：高于审稿工作台（7）、低于整章阅读
// （120）。container-type 让断点跟「中央栏实际宽度」走（窗口宽度不算数）。
// 三档布局（按中央栏容器宽）：
// - ≥1000px：双栏——分布树 240px 常驻，清单 1fr；
// - 720–999px：双栏紧凑——树 190px，清单 1fr；
// - <720px：上下两段——树在上（max-height 42%）、清单在下，纵向各自滚动。
.rp-view {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background: var(--surface-solid);
  color: var(--ink-main);
  container-name: rp;
  container-type: inline-size;
  outline: none;
}

.rp-view:focus-visible {
  outline: none;
}

// ── 顶栏 ────────────────────────────────────────────────
.rp-top {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: 14px;
  min-height: 44px;
  padding: 6px 12px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 55%, transparent);
}

.rp-title-group {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.rp-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0.14em;
  color: var(--ink-main);
  white-space: nowrap;
}

.rp-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
  flex-shrink: 0;
}

.ink-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

// ── 主体 ────────────────────────────────────────────────
.rp-body {
  flex: 1;
  min-height: 0;
  display: flex;
}

.rp-tree-col {
  flex-shrink: 0;
  width: 240px;
  min-width: 0;
  min-height: 0;
  display: flex;
  border-right: 1px solid var(--divider);
  padding: 10px 10px 10px 12px;
}

.rp-list-col {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding: 10px 12px;
}

// 引导空态（查找内容为空）
.rp-body-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 32px 16px;
  color: var(--ink-muted);
  font-size: 13px;
  letter-spacing: 0.1em;
  text-align: center;

  > i {
    font-size: 26px;
    color: var(--ink-disabled);
  }

  p {
    margin: 0;
  }
}

.rp-body-state-sub {
  font-size: 11.5px;
  letter-spacing: 0.04em;
  color: var(--ink-muted);
}

// 历史模式铺满主体（顶栏之下）
.rp-his-view {
  border-top: none;
}

// ── ≥1000px：树 240 常驻（同基础档，紧凑度不变） ────────────
@container rp (min-width: 1000px) {
  .rp-tree-col {
    width: 240px;
  }
}

// ── 720–999px：双栏紧凑 ─────────────────────────────────
@container rp (max-width: 999px) {
  .rp-tree-col {
    width: 190px;
    padding: 10px 8px 10px 10px;
  }

  .rp-list-col {
    padding: 10px;
  }
}

// ── <720px：上下两段。树在上（限高）、清单在下 ──────────────
@container rp (max-width: 719px) {
  .rp-body {
    flex-direction: column;
  }

  .rp-tree-col {
    width: auto;
    max-height: 42%;
    border-right: none;
    border-bottom: 1px solid var(--divider);
    padding: 8px 12px;
  }

  .rp-list-col {
    padding: 8px 12px;
  }
}
</style>

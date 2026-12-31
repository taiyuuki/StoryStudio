<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { copyDisplayPath } from './preservedPath'
import type { FragmentConflictDto, PreservedCopyDto } from '@/api/backend'
import { useReplaceStore } from '@/stores/replace'
import { useWorkspaceStore } from '@/stores/workspace'

// 执行结果面板 — 最近一次执行的回执（applied / stale / failed）。「查看修改记录」
// 上抛给根视图切历史并展开该批次；撤销走 store.undo，冲突（片段在撤销前被改动）
// 时盘面未动，就地展开冲突列表说明。撤销是紧挨着「查看修改记录」的一笔批量写入
// 且不可再撤销：与历史恢复同款内联二次确认，第一次点击只进入确认态。失败回执的
// message（含保全路径与「需人工处理」）全文显示，不截断；固定说明只描述批次本身，
// 不替盘面下「正文未改动」的安全承诺——外部稿件的下落以后端说明为准。回执的批次
// 保全了外部稿件副本（preservedCopies）时再给一句「副本位置见修改记录」的指引
// （副本明细持久在历史里）；但副本记录没写进盘上清单时（recordSaved === false：
// 批次目录只读等，记录只留在回执里，历史里找不到）不能再这样指引，改为醒目警示
// 并当场逐份列出副本的完整路径（与历史页同一套路径规则，见 preservedPath.ts）。
// 回执落地时
// 就预先核对撤销的草稿（store.prepareBatchOperations 只查不发）：store.batchBlocks
// 命中本批次的撤销（撤销前有未保存草稿）时按钮从一开始就禁用并显示原因，确认态
// 复位；点击间隙才出现的草稿由 store 在第二次点击时兜底拦下。
const emit = defineEmits<{ viewBatch: [batchId: string] }>()

const replace = useReplaceStore()
const workspace = useWorkspaceStore()

const outcome = computed(() => replace.lastOutcome)

// ── 失败态的批次说明（不替盘面下安全承诺：正文是否被动过，以上方 message 为准） ──
const failedNote = computed(() => {
    const o = outcome.value
    if (!o || o.status !== 'failed') return ''
    if (!o.batch) return '未写入任何内容'
    if (o.batch.state === 'rolledBack') return '本批次已写入的内容已全部回滚；盘面上若有外部修改，以上方说明为准'

    return '批次未完成，需人工处理：按上方说明核对片段与保全文件'
})

/** 后端说明里点了「需人工处理」→ 说明行换醒目样式（与草稿阻止同款警示色）。
 *  说明行的 data-state 固定是 failed-note（验收脚本按它定位），醒目与否另记 data-manual */
const needsManual = computed(() => outcome.value?.status === 'failed' && outcome.value.message.includes('需人工处理'))

// failed 回执的批次保全了外部稿件副本 → 指引去修改记录看每份副本的位置与
// 处理提示（副本明细在历史里，离开结果页也在）；其他回执形态为空
const preservedCopies = computed<PreservedCopyDto[]>(() =>
    outcome.value?.status === 'failed' ? outcome.value.batch?.preservedCopies ?? [] : [])

const preservedCount = computed(() => preservedCopies.value.length)

/** 副本记录没写进盘上清单（recordSaved === false：批次目录只读等，记录只留在回执
 *  里，修改记录里不会有）→ 不能再指引用户去历史找，当场逐份列出位置。缺省
 *  （undefined：旧后端 / 旧回执形态，或后端确认已落盘）当作已落盘 */
const recordUnsaved = computed(() =>
    outcome.value?.status === 'failed' && outcome.value.batch?.recordSaved === false && preservedCount.value > 0)

// ── 撤销回执：冲突片段就地展开（成功与普通失败由 store 走历史刷新与全局提示） ──
const undoConflicts = ref<FragmentConflictDto[] | null>(null)
const undoMessage = ref('')

/** 撤销的内联二次确认态（只针对当前回执这一笔） */
const undoConfirming = ref(false)

// 草稿防线：撤销前有未保存草稿的片段（store.batchBlocks 命中本批次的撤销）→
// 按钮禁用并给出原因；确认态一并复位
const undoBlocked = computed(() => {
    const o = outcome.value
    if (o?.status !== 'applied') return null

    return replace.batchBlockFor(o.batch.id, 'undo')
})

// 回执一换（重新执行 / 撤销落地后的新回执），旧的确认态作废；applied 回执落地
// 就预先核对撤销的草稿，命中让撤销按钮一开始就禁用
watch(outcome, o => {
    undoConfirming.value = false
    if (o?.status === 'applied') void replace.prepareBatchOperations(o.batch.id, ['undo'])
})

// 被草稿阻止时确认态退场，不留「确认撤销？」
watch(undoBlocked, b => {
    if (b !== null) undoConfirming.value = false
})

async function undoThisBatch(): Promise<void> {
    const o = outcome.value
    if (!o || o.status !== 'applied' || replace.busyBatchId || undoBlocked.value !== null) return
    if (!undoConfirming.value) {
        undoConfirming.value = true

        return
    }
    undoConfirming.value = false
    undoConflicts.value = null
    undoMessage.value = ''
    const result = await replace.undo(o.batch.id)
    if (result?.status === 'conflict') {
        undoConflicts.value = result.conflicts
        undoMessage.value = result.message
    }
}
</script>

<template>
  <div
    v-if="outcome"
    class="rp-result"
    data-area="result"
    :data-status="outcome.status"
  >
    <!-- 已替换：统计 + 去历史 + 撤销 -->
    <template v-if="outcome.status === 'applied'">
      <i class="fa-solid fa-circle-check rp-result-icon" />
      <p
        class="rp-result-text"
        data-state="applied"
      >
        已替换 {{ outcome.batch.totalMatches }} 处，涉及 {{ outcome.batch.chapters }} 章、{{ outcome.batch.totalFragments }} 个片段
      </p>
      <div class="rp-result-actions">
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="view-batch"
          @click="emit('viewBatch', outcome.batch.id)"
        >
          <i class="fa-solid fa-clock-rotate-left" />查看修改记录
        </button>
        <template v-if="undoConfirming">
          <span
            class="rp-result-confirm"
            data-state="undo-confirming"
          >确认撤销？</span>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="undo-result-cancel"
            @click="undoConfirming = false"
          >
            返回
          </button>
          <button
            type="button"
            class="ink-btn ink-btn--sm ink-btn--primary"
            data-action="undo-result-confirm"
            :disabled="replace.busyBatchId !== null || undoBlocked !== null"
            @click="undoThisBatch"
          >
            <i :class="replace.busyBatchId !== null ? 'fa-solid fa-circle-notch fa-spin' : ''" />确认撤销
          </button>
        </template>
        <button
          v-else
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="undo-result"
          :disabled="replace.busyBatchId !== null || undoBlocked !== null"
          @click="undoThisBatch"
        >
          <i :class="replace.busyBatchId !== null ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-arrow-rotate-left'" />撤销本次替换
        </button>
      </div>
      <!-- 撤销被草稿阻止：说明原因（批次被 store.batchBlock 命中） -->
      <p
        v-if="undoBlocked"
        class="rp-result-note"
        data-state="blocked"
      >
        {{ undoBlocked.reason }}
      </p>
    </template>

    <!-- 过期：这次执行没有进行 -->
    <template v-else-if="outcome.status === 'stale'">
      <i class="fa-solid fa-rotate rp-result-icon" />
      <p
        class="rp-result-text"
        data-state="stale"
      >
        预览之后正文又有了变化，这次执行没有进行；请重新预览再提交
      </p>
    </template>

    <!-- 失败：给出后端真实状态与去向 -->
    <template v-else>
      <i class="fa-solid fa-triangle-exclamation rp-result-icon" />
      <p
        class="rp-result-text"
        data-state="failed"
      >
        {{ outcome.message }}
      </p>
      <p
        class="rp-result-note"
        data-state="failed-note"
        :data-manual="needsManual ? 'true' : undefined"
      >
        {{ failedNote }}
      </p>
      <!-- 批次保全了外部稿件副本且记录已落盘：副本明细持久在修改记录里，这里只给指引 -->
      <p
        v-if="preservedCount > 0 && !recordUnsaved"
        class="rp-result-note"
        data-state="preserved-note"
      >
        有 {{ preservedCount }} 份外部稿件副本已保全，副本位置见修改记录：展开对应批次可查看完整路径与人工核对提示
      </p>
      <!-- 副本记录没写进盘上清单：修改记录里找不到这些副本，当场逐份列出完整路径
           （与历史页同一套路径规则）与处理提示；路径可换行、可选中复制、不截断 -->
      <div
        v-if="recordUnsaved"
        class="rp-result-unsaved"
        data-state="preserved-unsaved"
      >
        <p>
          <i class="fa-solid fa-triangle-exclamation" />历史记录保存失败：以下 {{ preservedCount }} 份外部稿件副本未记入修改记录，请立即按位置人工核对（不会自动写回）
        </p>
        <ul>
          <li
            v-for="c in preservedCopies"
            :key="`${c.fragmentId}:${c.path}`"
            class="rp-result-copy"
            :data-copy="c.fragmentId"
          >
            <span class="rp-result-copy-frag">{{ c.fragmentId }}</span>
            <span class="rp-result-copy-path">{{ copyDisplayPath(c, workspace.root) }}</span>
            <span class="rp-result-copy-note">{{ c.note }}</span>
          </li>
        </ul>
      </div>
      <div class="rp-result-actions">
        <button
          v-if="outcome.batch && outcome.batch.state === 'failedPartial'"
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="view-batch"
          @click="emit('viewBatch', outcome.batch.id)"
        >
          <i class="fa-solid fa-clock-rotate-left" />进入历史恢复
        </button>
      </div>
    </template>

    <!-- 撤销冲突：列片段与原因，说明「一处未改」 -->
    <div
      v-if="undoConflicts"
      class="rp-result-conflicts"
      data-state="conflict"
    >
      <p>{{ undoMessage || '以下片段在撤销前被改动，本次撤销没有执行' }}</p>
      <ul>
        <li
          v-for="c in undoConflicts"
          :key="c.fragmentId"
          :data-conflict="c.fragmentId"
        >
          {{ c.chapterTitle }} · {{ c.reason }}
        </li>
      </ul>
    </div>
  </div>
</template>

<style scoped lang="scss">
.rp-result {
  flex-shrink: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 12px;
  padding: 9px 12px;
  border-top: 1px solid var(--divider);
  font-size: 12px;

  &[data-status='applied'] {
    background: color-mix(in srgb, var(--state-success) 8%, transparent);
    color: var(--ink-main);
  }

  &[data-status='stale'] {
    background: color-mix(in srgb, var(--state-warning) 10%, transparent);
    color: var(--state-warning);
  }

  &[data-status='failed'] {
    background: color-mix(in srgb, var(--state-danger) 8%, transparent);
    color: var(--state-danger);
  }
}

.rp-result-icon {
  flex-shrink: 0;
  font-size: 13px;
}

.rp-result-text {
  flex: 1;
  min-width: 0;
  margin: 0;
  overflow-wrap: anywhere;
}

.rp-result-note {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-size: 11.5px;
  color: var(--ink-sec);
  overflow-wrap: anywhere;

  // 需人工处理：与草稿阻止（data-state="blocked"）同款警示色，加重字重醒目
  &[data-manual='true'] {
    color: var(--state-danger);
    font-weight: 600;
  }
}

.rp-result-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-left: auto;
  flex-shrink: 0;
}

.rp-result-confirm {
  font-size: 12px;
  color: var(--ink-main);
}

// 撤销冲突单独占整行：列表在说明下面
.rp-result-conflicts {
  flex-basis: 100%;
  margin: 0;
  font-size: 11.5px;
  color: var(--state-warning);

  p {
    margin: 0 0 4px;
    overflow-wrap: anywhere;
  }

  ul {
    margin: 0;
    padding-left: 18px;
    color: var(--ink-sec);

    li {
      overflow-wrap: anywhere;
    }
  }
}

// 副本记录没写进盘上清单（recordSaved === false）：单独占整行，说明行与 data-manual
// 的失败说明同款警示色；逐份列片段 ID + 完整路径（可换行、可选中复制、不截断）
// + 处理提示
.rp-result-unsaved {
  flex-basis: 100%;
  min-width: 0;
  font-size: 11.5px;
  color: var(--state-danger);
  font-weight: 600;
  overflow-wrap: anywhere;

  > p {
    margin: 0 0 4px;
  }

  ul {
    margin: 0;
    padding-left: 18px;
    color: var(--ink-sec);
    font-weight: 400;
  }
}

.rp-result-copy {
  display: flex;
  flex-direction: column;
  gap: 1px;
  padding: 1px 0;
}

.rp-result-copy-frag {
  min-width: 0;
  overflow-wrap: anywhere;
}

.rp-result-copy-path {
  min-width: 0;
  color: var(--ink-main);
  overflow-wrap: anywhere;
  user-select: text;
}

.rp-result-copy-note {
  min-width: 0;
  overflow-wrap: anywhere;
}
</style>

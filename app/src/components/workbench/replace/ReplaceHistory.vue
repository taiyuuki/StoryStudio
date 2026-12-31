<script setup lang="ts">
import { computed, onMounted, reactive, watch } from 'vue'
import type { BatchDetailDto, BatchSummaryDto, FragmentConflictDto, PreservedCopyDto, ReplaceScopeDto } from '@/api/backend'
import type { BatchOperationKind } from '@/stores/replace'
import { useReplaceStore } from '@/stores/replace'
import { useWorkspaceStore } from '@/stores/workspace'

// 修改历史 — 批次列表 + 逐批次详情。打开历史视图（挂载）即 loadHistory；每行
// 展开时按需 loadBatchDetail 拉片段明细。「撤销」只给已替换的批次；未完成 /
// 需人工处理的批次给「继续写入 / 回退已写入部分」（内联二次确认，再点才发）。
// 撤销 / 恢复返回 conflict 时就地展开冲突片段列表，返回 failed 时就地展开失败
// 说明（保全路径全文 +「需人工处理」）并重拉明细——store 只刷新历史，失败回执
// 的界面反馈由这里给；在途批次按钮禁用转圈。
// 列表落地时就预先核对该行可用动作的草稿（store.prepareBatchOperations 只查
// 不发，同批次只拉一次详情）：store.batchBlocks 命中该批次该动作时按钮从一开
// 始就禁用并显示原因，确认态复位。展开态与确认态是视图自己的，重挂重置无妨。
// 提交窗口被外部保存换稿时保全的外部稿件副本随批次持久返回（行数据与详情的
// preservedCopies）：行内给「已保全 N 份」的醒目提示，展开详情按片段列出每份
// 副本的完整路径与人工核对提示（数据优先取详情，详情未返回前用行数据；路径以
// 当前项目位置为准，项目搬迁后按界面路径仍能找到）——数据只来自接口，切页 /
// 重开重拉仍可见；只展示，不提供自动写回入口。
const replace = useReplaceStore()
const workspace = useWorkspaceStore()

const props = defineProps<{ expandId?: string | null }>()

// 打开历史视图即拉取（v-if 挂载；根视图的「查看修改记录」也走这里）
onMounted(() => { void replace.loadHistory() })

// ── 展开与详情 ────────────────────────────────────────────
const expanded = reactive(new Set<string>())
const details = reactive(new Map<string, BatchDetailDto>())

async function ensureDetail(batchId: string): Promise<void> {
    if (details.has(batchId)) return
    const detail = await replace.loadBatchDetail(batchId)
    if (detail) details.set(batchId, detail)
}

// ── 草稿预核对：列表一落地就对各行的可用动作查一遍（不进确认态就能禁用） ──

/** 批次当前可用的动作（与模板的动作入口一致） */
function availableKinds(batch: BatchSummaryDto): BatchOperationKind[] {
    if (batch.state === 'applied' && batch.kind === 'replace') return ['undo']
    if (showRecover(batch)) return ['complete', 'rollback']

    return []
}

/** 已核对过的 batchId:kind（同批次只拉一次详情，刷新不重复核对） */
const prepared = new Set<string>()

async function prepareRow(batch: BatchSummaryDto): Promise<void> {
    const kinds = availableKinds(batch).filter(kind => !prepared.has(`${batch.id}:${kind}`))
    if (kinds.length === 0) return
    for (const kind of kinds) prepared.add(`${batch.id}:${kind}`)
    await replace.prepareBatchOperations(batch.id, kinds)
}

// 历史落地（初次拉取 / 刷新）就核对新出现的行
watch(() => replace.history, rows => {
    for (const b of rows) void prepareRow(b)
}, { immediate: true })

function toggleRow(batch: BatchSummaryDto): void {
    if (expanded.has(batch.id)) {
        expanded.delete(batch.id)

        return
    }
    expanded.add(batch.id)
    void ensureDetail(batch.id)
}

// 「查看修改记录」带进来的批次：展开它（挂载时 expandId 已就位）
watch(() => props.expandId, id => {
    if (!id) return
    expanded.add(id)
    void ensureDetail(id)
}, { immediate: true })

// ── 行内容 ────────────────────────────────────────────────

/** 状态徽标：applied / undone 是完成态，applying 未完成（已写入 N / M），failedPartial 要人管 */
function stateBadge(batch: BatchSummaryDto): { label: string; kind: 'danger' | 'muted' | 'ok' | 'warn' } {
    if (batch.state === 'applied') return batch.kind === 'undo' ? { label: '已撤销', kind: 'ok' } : { label: '已替换', kind: 'ok' }
    if (batch.state === 'undone') return { label: '已撤销', kind: 'ok' }
    if (batch.state === 'rolledBack') return { label: '已回滚', kind: 'muted' }
    if (batch.state === 'applying') return { label: `未完成（已写入 ${batch.writtenFragments} / ${batch.totalFragments}）`, kind: 'warn' }

    return { label: '需人工处理', kind: 'danger' }
}

function scopeText(scope: ReplaceScopeDto): string {
    if (scope.kind === 'all') return '全书'
    if (scope.kind === 'volume') return scope.order === 0 ? '未分卷' : `第${scope.order}卷`

    return scope.kind === 'chapter' ? '当前章节' : '当前场景'
}

/** 时间列：本地时间 YYYY-MM-DD HH:mm（不依赖运行环境的 locale） */
function timeText(ms: number): string {
    const d = new Date(ms)
    const p = (n: number): string => String(n).padStart(2, '0')

    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}

const FRAG_STATUS: Record<string, string> = {
    written:    '已写入',
    pending:    '待写入',
    rolledBack: '已回滚',
    conflict:   '冲突',
}

/** 未完成 / 需人工处理的批次给恢复入口 */
function showRecover(batch: BatchSummaryDto): boolean {
    return batch.state === 'applying' || batch.state === 'failedPartial'
}

/** 有动作入口的批次（撤销 / 恢复）才渲染动作行 */
function hasActions(batch: BatchSummaryDto): boolean {
    return batch.state === 'applied' && batch.kind === 'replace' || showRecover(batch)
}

// ── 保全的外部稿件副本（提交窗口被外部保存换稿） ────────────

/** 该批次要展示的副本：优先取详情（batch_detail.summary），详情未加载前用行数据；
 *  旧批次记录没有该字段 → 空（无副本） */
function preservedOf(batch: BatchSummaryDto): PreservedCopyDto[] {
    return details.get(batch.id)?.summary.preservedCopies ?? batch.preservedCopies ?? []
}

/** 跨平台的绝对路径判定：Unix `/…`、Windows 盘符 `C:\` / `C:/`、UNC `\\server\…`（含正斜杠写法） */
function isAbsolutePath(p: string): boolean {
    return p.startsWith('/') || p.startsWith('\\') || /^[A-Za-z]:[/\\]/.test(p)
}

/** 副本的展示路径：以当前项目位置为准（项目搬迁后按界面路径仍能找到）。path 是
 *  绝对路径（项目外的副本，含 Windows 盘符 / UNC）原样显示；相对路径拼上当前的
 *  workspace.root；absolutePath 是保全时的旧位置，只在拿不到工作区根时兜底 */
function copyDisplayPath(copy: PreservedCopyDto): string {
    if (isAbsolutePath(copy.path)) return copy.path
    if (workspace.root) return `${workspace.root.replace(/[/\\]+$/, '')}/${copy.path}`

    return copy.absolutePath ?? copy.path
}

// ── 撤销 / 恢复 ───────────────────────────────────────────

/** 恢复动作的内联二次确认（batchId:action 记一次，再点同键才执行） */
const recoverConfirming = reactive(new Set<string>())

/** 撤销的内联二次确认（按批次 ID 记，多行展开各记各的）。撤销本身是一笔批量
 *  写入且不可再撤销，误点一下就得重新预览执行才能找回来，与恢复同款确认 */
const undoConfirming = reactive(new Set<string>())

/** 撤销 / 恢复返回 conflict 的批次（就地展开冲突列表，一行一个） */
const conflictOf = reactive(new Map<string, { message: string; conflicts: FragmentConflictDto[] }>())

/** 撤销 / 恢复返回 failed 的批次（就地展开失败说明全文：保全路径 +「需人工处理」） */
const failMessageOf = reactive(new Map<string, string>())

// ── 草稿防线：store.batchBlocks 命中该批次该动作 → 按钮禁用 + 原因，确认态复位 ──
const blockedFor = (batchId: string, kind: BatchOperationKind): string => {
    const b = replace.batchBlockFor(batchId, kind)

    return b === null ? '' : b.reason
}

// 被草稿阻止时该批次该动作的确认态退场（其余动作不受影响；记录覆盖同一键时
// 确认态早已复位，size 不变无需重复处理）
watch(() => replace.batchBlocks.size, () => {
    for (const b of replace.batchBlocks.values()) {
        undoConfirming.delete(b.batchId)
        recoverConfirming.delete(`${b.batchId}:complete`)
        recoverConfirming.delete(`${b.batchId}:rollback`)
    }
})

function onUndo(batch: BatchSummaryDto): void {
    if (replace.busyBatchId || blockedFor(batch.id, 'undo') !== '') return
    if (!undoConfirming.has(batch.id)) {
        undoConfirming.add(batch.id)

        return
    }
    undoConfirming.delete(batch.id)
    void (async() => {
        conflictOf.delete(batch.id)
        failMessageOf.delete(batch.id)
        const result = await replace.undo(batch.id)
        if (result?.status === 'conflict') {
            conflictOf.set(batch.id, { message: result.message, conflicts: result.conflicts })
            expanded.add(batch.id)
            void ensureDetail(batch.id)
        }
        else if (result?.status === 'failed') {

            // 失败回执只走历史刷新，界面反馈在这里给：就地展开说明 + 重拉明细
            // （片段状态可能已变，缓存的不算数）
            failMessageOf.set(batch.id, result.message)
            expanded.add(batch.id)
            details.delete(batch.id)
            void ensureDetail(batch.id)
        }
    })()
}

function onRecover(batch: BatchSummaryDto, action: 'complete' | 'rollback'): void {
    if (replace.busyBatchId || blockedFor(batch.id, action) !== '') return
    const key = `${batch.id}:${action}`
    if (!recoverConfirming.has(key)) {
        recoverConfirming.add(key)

        return
    }
    recoverConfirming.delete(key)
    void (async() => {
        conflictOf.delete(batch.id)
        failMessageOf.delete(batch.id)
        const result = await replace.recover(batch.id, action)
        if (result?.status === 'conflict') {
            conflictOf.set(batch.id, { message: result.message, conflicts: result.conflicts })
            expanded.add(batch.id)
            void ensureDetail(batch.id)
        }
        else if (result?.status === 'failed') {

            // 失败回执只走历史刷新，界面反馈在这里给：就地展开说明 + 重拉明细
            // （片段状态可能已变，缓存的不算数）
            failMessageOf.set(batch.id, result.message)
            expanded.add(batch.id)
            details.delete(batch.id)
            void ensureDetail(batch.id)
        }
    })()
}

const busy = computed(() => replace.busyBatchId)

const readyDetails = (batchId: string): BatchDetailDto | undefined =>
    details.get(batchId)
</script>

<template>
  <div
    class="rp-his"
    data-area="history"
  >
    <div class="rp-his-bar">
      <p class="rp-his-title">
        修改记录
      </p>
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="history-refresh"
        :disabled="replace.historyLoading"
        @click="void replace.loadHistory()"
      >
        <i :class="replace.historyLoading ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-rotate'" />刷新
      </button>
    </div>

    <!-- 拉取失败：错误说明 + 重试 -->
    <div
      v-if="replace.historyError"
      class="rp-his-state"
      data-state="error"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>暂时无法读取修改记录：{{ replace.historyError }}</p>
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="history-retry"
        :disabled="replace.historyLoading"
        @click="void replace.loadHistory()"
      >
        重试
      </button>
    </div>

    <div
      v-else-if="replace.historyLoading && replace.history.length === 0"
      class="rp-his-state"
      data-state="loading"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />
      <p>正在读取修改记录…</p>
    </div>

    <div
      v-else-if="replace.history.length === 0"
      class="rp-his-state"
      data-state="empty"
    >
      <i class="fa-solid fa-clock-rotate-left" />
      <p>还没有批量替换的记录</p>
    </div>

    <ul
      v-else
      class="rp-his-rows"
    >
      <li
        v-for="b in replace.history"
        :key="b.id"
        class="rp-his-item"
        :data-batch="b.id"
      >
        <button
          type="button"
          class="rp-his-row"
          :data-action="`toggle:${b.id}`"
          :aria-expanded="expanded.has(b.id)"
          @click="toggleRow(b)"
        >
          <i
            class="fa-solid fa-angle-right chev"
            :class="{ 'is-open': expanded.has(b.id) }"
          />
          <span class="rp-his-time num">{{ timeText(b.createdMs) }}</span>
          <span class="rp-his-op">
            <template v-if="b.kind === 'undo'">撤销了</template>
            <span class="rp-his-query">{{ b.options.query }}</span>
            <i class="fa-solid fa-arrow-right-long" />
            <span class="rp-his-replacement">{{ b.options.replacement || '（空）' }}</span>
            <span
              v-if="b.options.regex"
              class="rp-his-flag"
            >正则</span>
            <span
              v-if="b.options.caseSensitive"
              class="rp-his-flag"
            >区分大小写</span>
          </span>
          <span class="rp-his-meta">{{ scopeText(b.scope) }} · {{ b.totalMatches }} 处 / {{ b.totalFragments }} 片段 / {{ b.chapters }} 章</span>
          <span
            class="rp-his-state"
            :data-state="b.state"
            :data-badge="stateBadge(b).kind"
          >{{ stateBadge(b).label }}</span>
          <!-- 保全的外部稿件副本：不展开也要知道有副本要人工核对 -->
          <span
            v-if="preservedOf(b).length > 0"
            class="rp-his-preserve"
            data-preserve-hint
          >
            <i class="fa-solid fa-triangle-exclamation" />已保全 {{ preservedOf(b).length }} 份外部稿件副本，需人工核对
          </span>
        </button>

        <!-- 详情：片段列表 + 逐片段状态 -->
        <div
          v-if="expanded.has(b.id)"
          class="rp-his-detail"
          :data-detail="b.id"
        >
          <p
            v-if="!readyDetails(b.id)"
            class="rp-his-detail-loading"
          >
            <i class="fa-solid fa-circle-notch fa-spin" />正在读取片段明细…
          </p>
          <template v-else>
            <ul class="rp-his-frags">
              <li
                v-for="f in readyDetails(b.id)!.fragments"
                :key="f.fragmentId"
                class="rp-his-frag"
                :data-frag="f.fragmentId"
              >
                <span
                  class="rp-his-frag-title"
                  :title="f.fragmentId"
                >{{ f.chapterTitle }}</span>
                <span class="rp-his-frag-count">{{ f.matchCount }} 处</span>
                <span
                  class="rp-his-frag-state"
                  :data-status="f.status"
                >{{ FRAG_STATUS[f.status] ?? f.status }}</span>
              </li>
            </ul>
          </template>
          <!-- 保全的外部稿件副本：按片段列出完整路径与人工核对提示（详情未返回
               前用行数据）。只展示，不自动写回用户的稿件 -->
          <div
            v-if="preservedOf(b).length > 0"
            class="rp-his-copies"
            data-preserved-copies
          >
            <p class="rp-his-copies-title">
              <i class="fa-solid fa-triangle-exclamation" />已保全的外部稿件副本（需人工核对，不会自动写回）：
            </p>
            <ul>
              <li
                v-for="c in preservedOf(b)"
                :key="`${c.fragmentId}:${c.path}`"
                class="rp-his-copy"
                :data-copy="c.fragmentId"
              >
                <span
                  class="rp-his-copy-frag"
                  :title="c.fragmentId"
                >{{ c.fragmentId }}</span>
                <span class="rp-his-copy-path">{{ copyDisplayPath(c) }}</span>
                <span class="rp-his-copy-note">{{ c.note }}</span>
              </li>
            </ul>
          </div>
          <!-- 撤销 / 恢复冲突：就地展开冲突片段（章节 + 原因）；不依赖明细就绪 -->
          <div
            v-if="conflictOf.get(b.id)"
            class="rp-his-conflict"
            data-state="conflict"
          >
            <p>{{ conflictOf.get(b.id)!.message || '以下片段在操作前被改动，一处未改' }}</p>
            <ul>
              <li
                v-for="c in conflictOf.get(b.id)!.conflicts"
                :key="c.fragmentId"
                :data-conflict="c.fragmentId"
              >
                {{ c.chapterTitle }} · {{ c.reason }}
              </li>
            </ul>
          </div>
          <!-- 撤销 / 恢复失败：就地展开说明全文（保全路径可换行复制 +「需人工处理」）；与 conflict 互斥 -->
          <div
            v-else-if="failMessageOf.get(b.id)"
            class="rp-his-conflict"
            data-state="failed"
          >
            <p>{{ failMessageOf.get(b.id) }}</p>
          </div>
        </div>

        <!-- 动作：撤销（只给已替换的批次）；恢复（未完成 / 需人工处理） -->
        <div
          v-if="hasActions(b)"
          class="rp-his-actions"
          :data-actions="b.id"
        >
          <template v-if="b.state === 'applied' && b.kind === 'replace'">
            <!-- 撤销即将改写的片段有未保存草稿：按钮禁用并说明原因 -->
            <p
              v-if="blockedFor(b.id, 'undo') !== ''"
              class="rp-his-block"
              data-state="blocked"
            >
              <i class="fa-solid fa-triangle-exclamation" />{{ blockedFor(b.id, 'undo') }}
            </p>
            <template v-if="undoConfirming.has(b.id)">
              <span class="rp-his-confirm">确认撤销？</span>
              <button
                type="button"
                class="ink-btn ink-btn--sm"
                :data-action="`undo-cancel:${b.id}`"
                @click="undoConfirming.delete(b.id)"
              >
                返回
              </button>
              <button
                type="button"
                class="ink-btn ink-btn--sm ink-btn--primary"
                :data-action="`undo-confirm:${b.id}`"
                :disabled="busy !== null || blockedFor(b.id, 'undo') !== ''"
                @click="onUndo(b)"
              >
                <i :class="busy === b.id ? 'fa-solid fa-circle-notch fa-spin' : ''" />确认撤销
              </button>
            </template>
            <button
              v-else
              type="button"
              class="ink-btn ink-btn--sm"
              :data-action="`undo:${b.id}`"
              :disabled="busy !== null || blockedFor(b.id, 'undo') !== ''"
              @click="onUndo(b)"
            >
              <i :class="busy === b.id ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-arrow-rotate-left'" />撤销
            </button>
          </template>
          <template v-else-if="showRecover(b)">
            <!-- 恢复即将改写的片段有未保存草稿：按动作各自禁用（互不影响） -->
            <p
              v-if="blockedFor(b.id, 'complete') !== '' || blockedFor(b.id, 'rollback') !== ''"
              class="rp-his-block"
              data-state="blocked"
            >
              <i class="fa-solid fa-triangle-exclamation" />{{ blockedFor(b.id, 'complete') || blockedFor(b.id, 'rollback') }}
            </p>
            <template v-if="recoverConfirming.has(`${b.id}:complete`)">
              <span class="rp-his-confirm">继续写入剩余片段？</span>
              <button
                type="button"
                class="ink-btn ink-btn--sm"
                :data-action="`recover-cancel:${b.id}:complete`"
                @click="recoverConfirming.delete(`${b.id}:complete`)"
              >
                返回
              </button>
              <button
                type="button"
                class="ink-btn ink-btn--sm ink-btn--primary"
                :data-action="`recover:${b.id}:complete`"
                :disabled="busy !== null || blockedFor(b.id, 'complete') !== ''"
                @click="onRecover(b, 'complete')"
              >
                <i :class="busy === b.id ? 'fa-solid fa-circle-notch fa-spin' : ''" />确认继续写入
              </button>
            </template>
            <button
              v-else
              type="button"
              class="ink-btn ink-btn--sm"
              :data-action="`recover-ask:${b.id}:complete`"
              :disabled="busy !== null || blockedFor(b.id, 'complete') !== ''"
              @click="onRecover(b, 'complete')"
            >
              <i class="fa-solid fa-forward" />继续写入
            </button>
            <template v-if="recoverConfirming.has(`${b.id}:rollback`)">
              <span class="rp-his-confirm">回退已写入的部分？</span>
              <button
                type="button"
                class="ink-btn ink-btn--sm"
                :data-action="`recover-cancel:${b.id}:rollback`"
                @click="recoverConfirming.delete(`${b.id}:rollback`)"
              >
                返回
              </button>
              <button
                type="button"
                class="ink-btn ink-btn--sm ink-btn--danger"
                :data-action="`recover:${b.id}:rollback`"
                :disabled="busy !== null || blockedFor(b.id, 'rollback') !== ''"
                @click="onRecover(b, 'rollback')"
              >
                <i :class="busy === b.id ? 'fa-solid fa-circle-notch fa-spin' : ''" />确认回退
              </button>
            </template>
            <button
              v-else
              type="button"
              class="ink-btn ink-btn--sm ink-btn--danger"
              :data-action="`recover-ask:${b.id}:rollback`"
              :disabled="busy !== null || blockedFor(b.id, 'rollback') !== ''"
              @click="onRecover(b, 'rollback')"
            >
              <i class="fa-solid fa-arrow-rotate-left" />回退已写入部分
            </button>
          </template>
        </div>
      </li>
    </ul>
  </div>
</template>

<style scoped lang="scss">
.rp-his {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding: 10px 12px;
  font-size: 12px;
}

.rp-his-bar {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 8px;
}

.rp-his-title {
  margin: 0;
  flex: 1;
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.08em;
  color: var(--ink-sec);
}

.rp-his-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 32px 16px;
  color: var(--ink-muted);
  font-size: 12.5px;
  text-align: center;

  &[data-state='error'] {
    color: var(--state-danger);

    i {
      font-size: 20px;
    }
  }

  > i {
    font-size: 22px;
    color: var(--ink-disabled);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
}

.rp-his-rows {
  flex: 1;
  min-height: 0;
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.rp-his-item {
  border: 1px solid var(--divider);
  border-radius: 9px;
  background: var(--surface-1);
  padding: 6px 10px;
}

.rp-his-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 10px;
  width: 100%;
  padding: 3px 2px;
  border: none;
  background: transparent;
  font-family: inherit;
  font-size: 11.5px;
  color: var(--ink-sec);
  text-align: left;
  cursor: pointer;

  &:hover {
    color: var(--ink-main);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rp-his-time {
  flex-shrink: 0;
  font-size: 10.5px;
  color: var(--ink-muted);
}

.rp-his-op {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  color: var(--ink-main);

  .rp-his-query {
    max-width: 200px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .rp-his-replacement {
    max-width: 200px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--ink-sec);
  }

  i {
    flex-shrink: 0;
    font-size: 9px;
    color: var(--ink-muted);
  }
}

.rp-his-flag {
  flex-shrink: 0;
  padding: 0 4px;
  border: 1px solid var(--divider);
  border-radius: 6px;
  font-size: 10px;
  color: var(--ink-muted);
  white-space: nowrap;
}

.rp-his-meta {
  flex-shrink: 0;
  font-size: 10.5px;
  color: var(--ink-muted);
}

.rp-his-state {
  flex-shrink: 0;
  padding: 0 7px;
  border-radius: 8px;
  font-size: 10px;
  line-height: 17px;
  white-space: nowrap;

  &[data-badge='ok'] {
    background: color-mix(in srgb, var(--state-success) 14%, transparent);
    color: var(--state-success);
  }

  &[data-badge='warn'] {
    background: color-mix(in srgb, var(--state-warning) 16%, transparent);
    color: var(--state-warning);
  }

  &[data-badge='danger'] {
    background: color-mix(in srgb, var(--state-danger) 14%, transparent);
    color: var(--state-danger);
  }

  &[data-badge='muted'] {
    background: var(--surface-2);
    color: var(--ink-muted);
  }
}

// 保全的外部稿件副本：行内醒目提示（自己占一行，与失败 / 阻止说明同款警示色）
.rp-his-preserve {
  flex-basis: 100%;
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 2px 2px 0;
  font-size: 11px;
  color: var(--state-danger);
  overflow-wrap: anywhere;

  i {
    flex-shrink: 0;
    font-size: 10px;
  }
}

.rp-his-detail {
  padding: 4px 2px 2px 24px;
}

.rp-his-detail-loading {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  font-size: 11px;
  color: var(--ink-muted);
}

.rp-his-frags {
  margin: 0;
  padding: 0;
  list-style: none;
}

.rp-his-frag {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 2px 0;
  font-size: 11px;
  color: var(--ink-sec);
}

.rp-his-frag-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rp-his-frag-count {
  flex-shrink: 0;
  color: var(--ink-muted);
}

.rp-his-frag-state {
  flex-shrink: 0;
  padding: 0 5px;
  border-radius: 6px;
  font-size: 10px;
  white-space: nowrap;

  &[data-status='written'] {
    color: var(--state-success);
  }

  &[data-status='pending'] {
    color: var(--ink-muted);
  }

  &[data-status='rolledBack'] {
    color: var(--ink-disabled);
  }

  &[data-status='conflict'] {
    color: var(--state-warning);
  }
}

// 保全的外部稿件副本：逐份列出片段 ID + 完整路径（可换行、可选中复制，不截断）
// + 人工处理提示
.rp-his-copies {
  margin-top: 4px;
  font-size: 11px;

  .rp-his-copies-title {
    display: flex;
    align-items: center;
    gap: 4px;
    margin: 0 0 2px;
    font-weight: 600;
    color: var(--state-danger);

    i {
      flex-shrink: 0;
      font-size: 10px;
    }
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
}

.rp-his-copy {
  display: flex;
  flex-direction: column;
  gap: 1px;
  padding: 2px 0;
  color: var(--ink-sec);
}

.rp-his-copy-frag {
  flex-shrink: 0;
  min-width: 0;
  color: var(--ink-muted);
  overflow-wrap: anywhere;
}

.rp-his-copy-path {
  min-width: 0;
  color: var(--ink-main);
  overflow-wrap: anywhere;
  user-select: text;
}

.rp-his-copy-note {
  min-width: 0;
  color: var(--ink-muted);
  overflow-wrap: anywhere;
}

.rp-his-conflict {
  margin-top: 4px;
  font-size: 11px;
  color: var(--state-warning);

  p {
    margin: 0 0 2px;
    overflow-wrap: anywhere;
  }

  ul {
    margin: 0;
    padding-left: 16px;
    color: var(--ink-sec);

    li {
      overflow-wrap: anywhere;
    }
  }
}

.rp-his-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  padding: 4px 2px 2px;
}

.rp-his-confirm {
  font-size: 11.5px;
  color: var(--ink-main);
}

.rp-his-block {
  display: flex;
  align-items: center;
  gap: 4px;
  margin: 0;
  font-size: 11px;
  color: var(--state-danger);
  overflow-wrap: anywhere;

  i {
    flex-shrink: 0;
    font-size: 10px;
  }
}

.chev {
  flex-shrink: 0;
  font-size: 10px;
  color: var(--ink-muted);
  transition: transform 0.15s;

  &.is-open {
    transform: rotate(90deg);
  }
}
</style>

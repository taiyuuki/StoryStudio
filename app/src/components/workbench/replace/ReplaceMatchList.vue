<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { PlanMatchDto } from '@/api/backend'
import { requestFragmentReveal } from '@/composables/useFragmentReveal'
import { useReplaceStore } from '@/stores/replace'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

// 修改预览清单 — 只渲染计划里的 matches（预览成功时已全选，store 契约不外放
// matches，这里直接取 plan.matches，不做第二份派生）。长清单分页：首批 60 条、
// 「显示更多」每次 +60（万级命中不整树渲染）；游标移动先把渲染范围扩到目标所在
// 页再滚动（参考 ReviewIssueList 的 revealKey）；↑ / ↓ 移动当前条、Space 勾选
// 当前条、Enter 定位正文（收起工作台 → selectScene → 引文高亮）。回到工作台时
// 筛选 / 勾选 / 游标都在 store 里，滚动位置由 v-show 保住，重开只需保证当前条在
// 视野内。
const replace = useReplaceStore()
const ui = useUiStore()
const workspace = useWorkspaceStore()

const PAGE_SIZE = 60

const matches = computed<PlanMatchDto[]>(() => replace.plan?.matches ?? [])

/** 已展开的条数（首批 60，「显示更多」累加） */
const shown = ref(PAGE_SIZE)

const page = computed(() => matches.value.slice(0, shown.value))

const canMore = computed(() => shown.value < matches.value.length)

function showMore(): void {
    shown.value = shown.value + PAGE_SIZE
}

const listEl = ref<HTMLElement | null>(null)

// ── 定位某个 id：先把渲染范围扩到它所在页，DOM 更新后再滚动 ──
async function revealKey(id: string | null): Promise<void> {
    if (id) {
        const index = matches.value.findIndex(m => m.id === id)

        // 目标超出已渲染范围：把 shown 扩到所在页，这一轮 DOM 更新就会带上目标行
        if (index >= shown.value) shown.value = (Math.floor(index / PAGE_SIZE) + 1) * PAGE_SIZE
    }

    // 等 DOM 更新后再找行：新计划的首拍列表可能还没渲染出来
    await nextTick()
    const el = listEl.value
    if (!el) return
    const row = id
        ? [...el.querySelectorAll<HTMLElement>('[data-key]')].find(n => n.dataset.key === id)
        : null

    // 找不到目标（被清空）回顶；找得到就滚过去（行没有 scrollIntoView 时安静跳过）
    if (!row) el.scrollTop = 0
    else if (typeof row.scrollIntoView === 'function') row.scrollIntoView({ block: 'nearest' })
}

// 计划一变（新预览 / 失效）：重置分页回到首批并回顶（重新预览是全新的清单）
watch(() => matches.value.map(m => m.id).join('\n'), () => {
    shown.value = PAGE_SIZE
    const el = listEl.value
    if (el) el.scrollTop = 0
})

// 从正文回到工作台（v-show 往返）：保证当前条已渲染且在视野内
watch(() => ui.replaceOpen, open => {
    if (open) void revealKey(replace.currentId)
})

// 游标移动（点击 / 键盘 / 预览落地）：保证当前条已渲染且在视野内
watch(() => replace.currentId, id => {
    if (id != null) void revealKey(id)
})

// ── 键盘：↑ / ↓ 移动游标、Space 勾选当前条、Enter 定位正文 ──
function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'ArrowDown') {
        if (replace.next()) e.preventDefault()
    }
    else if (e.key === 'ArrowUp') {
        if (replace.prev()) e.preventDefault()
    }
    else if (e.key === ' ') {
        e.preventDefault()
        if (replace.currentId) replace.toggleMatch(replace.currentId)
    }
    else if (e.key === 'Enter') {
        e.preventDefault()
        void locateCurrent()
    }
}

/** 定位正文：先收起工作台（让正文露出来），再切场景、按命中区间精确高亮
 *  （start/end 是片段正文的字节偏移；正文已改等核对不过时内部回退引文匹配） */
async function locateCurrent(): Promise<void> {
    const m = replace.matchById.get(replace.currentId ?? '')
    const fragment = m ? replace.fragmentById.get(m.fragmentId) : undefined
    if (!m || !fragment) return
    ui.replaceOpen = false
    await workspace.selectScene(fragment.sceneId)
    requestFragmentReveal(fragment.fragmentId, m.matched, { start: m.start, end: m.end })
}

// ── 统计条：来自计划摘要与 store 的选择集合 ─────────────────
const stats = computed(() => {
    const summary = replace.plan?.summary
    if (!summary) return null
    const excluded = Math.max(0, summary.totalMatches - replace.selectedCount)

    return { summary, excluded }
})

// ── 卡片内容 ──────────────────────────────────────────────

/** 位置行：第N章 标题 · 场景 · 第n处（n 是片段内第几处，1 起） */
function locText(m: PlanMatchDto): string {
    const fragment = replace.fragmentById.get(m.fragmentId)
    if (!fragment) return ''
    const scene = fragment.sceneTitle ? fragment.sceneTitle : `第${fragment.sceneNo}场`

    return `第${fragment.chapterNo}章 ${fragment.chapterTitle} · ${scene} · 第${m.ordinal + 1}处`
}

/** 替换后正文不变：不进入写入，勾选禁用 */
const isQuiet = (m: PlanMatchDto): boolean => m.matched === m.replaced

/** 预览后该片段在盘上变过：卡片标出，底部操作区同时要求重新预览 */
const isStale = (m: PlanMatchDto): boolean => replace.staleFragmentIds.includes(m.fragmentId)

function onCheck(m: PlanMatchDto, e: Event): void {
    replace.toggleMatch(m.id, (e.target as HTMLInputElement).checked)
}
</script>

<template>
  <div
    class="rp-list"
    data-area="match-list"
  >
    <!-- 统计条：共 N 处 · 已选 M · 已排除 K · 涉及 X 章 Y 个片段 · 无变化 U 处 -->
    <p
      v-if="stats"
      class="rp-list-stats"
      data-area="stats"
    >
      共 <span class="num">{{ stats.summary.totalMatches }}</span> 处 ·
      已选 <span class="num">{{ replace.selectedCount }}</span> ·
      已排除 <span class="num">{{ stats.excluded }}</span> ·
      涉及 <span class="num">{{ stats.summary.chapters }}</span> 章
      <span class="num">{{ stats.summary.matchedFragments }}</span> 个片段 ·
      无变化 <span class="num">{{ stats.summary.unchangedFragments }}</span> 处
      <span
        v-if="replace.previewing"
        class="rp-list-previewing"
      ><i class="fa-solid fa-circle-notch fa-spin" />正在预览…</span>
    </p>
    <p
      v-else-if="replace.previewing"
      class="rp-list-stats"
      data-area="stats"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />正在预览…
    </p>

    <!-- 有计划：清单 -->
    <template v-if="replace.plan">
      <div
        v-if="matches.length === 0"
        class="rp-list-empty"
        data-state="no-match"
      >
        <i class="fa-solid fa-feather" />
        <p>全书范围内没有出现这个查找内容</p>
      </div>

      <ul
        v-else
        ref="listEl"
        class="rp-list-rows"
        role="listbox"
        aria-label="修改预览清单"
        @keydown="onKeydown"
      >
        <li
          v-for="m in page"
          :key="m.id"
        >
          <div
            class="rp-card"
            :class="{ 'is-current': m.id === replace.currentId, 'is-quiet': isQuiet(m) }"
            role="option"
            :aria-selected="m.id === replace.currentId"
            :data-key="m.id"
            tabindex="-1"
            @click="replace.setCurrent(m.id)"
          >
            <input
              type="checkbox"
              class="rp-check"
              :aria-label="`勾选 ${locText(m)}`"
              :data-check="m.id"
              :checked="replace.selectedIds.has(m.id)"
              :disabled="isQuiet(m)"
              @change="onCheck(m, $event)"
              @click.stop
            >
            <div class="rp-card-main">
              <div class="rp-loc-row">
                <span class="rp-loc">{{ locText(m) }}</span>
                <span
                  v-if="isStale(m)"
                  class="rp-stale"
                  title="预览之后这个片段在盘上又变了"
                >预览后有变化</span>
                <span
                  v-if="isQuiet(m)"
                  class="rp-quiet"
                >替换后无变化</span>
              </div>
              <div class="rp-diff">
                <p class="rp-line is-before">
                  <span class="rp-line-label">改前</span>
                  <span class="rp-line-text">{{ m.contextBefore }}<mark>{{ m.matched }}</mark>{{ m.contextAfter }}</span>
                </p>
                <p class="rp-line is-after">
                  <span class="rp-line-label">改后</span>
                  <span class="rp-line-text">{{ m.contextBefore }}<mark class="is-new">{{ m.replaced }}</mark>{{ m.contextAfter }}</span>
                </p>
              </div>
            </div>
          </div>
        </li>
      </ul>
      <button
        v-if="canMore"
        type="button"
        class="ink-btn ink-btn--sm rp-more"
        data-action="show-more"
        @click="showMore"
      >
        显示更多（还有 {{ matches.length - shown }} 条）
      </button>
    </template>
  </div>
</template>

<style scoped lang="scss">
.rp-list {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
}

.rp-list-stats {
  flex-shrink: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 6px;
  margin: 0 0 6px;
  padding: 0 2px;
  font-size: 11.5px;
  color: var(--ink-muted);

  .num {
    color: var(--ink-sec);
  }
}

.rp-list-previewing {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--ink-muted);
}

.rp-list-empty {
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

  > i {
    font-size: 22px;
    color: var(--ink-disabled);
  }

  p {
    margin: 0;
  }
}

.rp-list-rows {
  flex: 1;
  min-height: 0;
  margin: 0;
  padding: 4px 0;
  list-style: none;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.rp-card {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 8px 10px;
  border: 1px solid var(--divider);
  border-radius: 9px;
  background: var(--surface-1);
  cursor: pointer;
  transition: border-color 0.15s, background 0.15s;

  &:hover {
    border-color: var(--ink-accent);
  }

  // 当前条：左侧强调条 + 轻底色（语言与审稿清单一致）
  &.is-current {
    box-shadow: inset 2px 0 0 var(--ink-accent);
    background: var(--ink-accent-soft);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }

  &.is-quiet {
    opacity: 0.72;
  }
}

.rp-check {
  flex-shrink: 0;
  margin-top: 2px;
  accent-color: var(--ink-accent);
}

.rp-card-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.rp-loc-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.rp-loc {
  flex: 1;
  min-width: 0;
  font-size: 11px;
  color: var(--ink-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rp-stale,
.rp-quiet {
  flex-shrink: 0;
  padding: 0 5px;
  border-radius: 6px;
  font-size: 10px;
  white-space: nowrap;
}

.rp-stale {
  background: color-mix(in srgb, var(--state-warning) 16%, transparent);
  color: var(--state-warning);
}

.rp-quiet {
  border: 1px dashed var(--divider);
  color: var(--ink-disabled);
}

.rp-loc {
  flex: 1;
  min-width: 0;
  font-size: 11px;
  color: var(--ink-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rp-diff {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.rp-line {
  display: flex;
  gap: 8px;
  margin: 0;
  font-size: 12px;
  line-height: 1.6;
  color: var(--ink-sec);

  .rp-line-label {
    flex-shrink: 0;
    padding-top: 1px;
    font-size: 10px;
    color: var(--ink-disabled);
  }

  .rp-line-text {
    min-width: 0;
    overflow-wrap: anywhere;

    mark {
      background: color-mix(in srgb, var(--state-warning) 22%, transparent);
      color: var(--ink-main);
      padding: 0 1px;
      border-radius: 2px;
    }

    // 改后一行：新文本用强调色，与改前的命中底色区分开
    mark.is-new {
      background: var(--ink-accent-soft);
      color: var(--ink-accent);
    }
  }

  &.is-after {
    color: var(--ink-main);
  }
}

.rp-more {
  flex-shrink: 0;
  align-self: center;
  margin: 4px 0 2px;
}

.ink-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>

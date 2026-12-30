<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ReviewIssueDto, ReviewSeverity } from '@/api/backend'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'

// 审稿问题清单 — 只渲染 store.visible（过滤 + 排序都已在 store 完成）。长清单
// 分页：首批 60 条，「显示更多」每次 +60；清单内容一变（筛选 / 排序 / 重拉）就
// 重置分页并把滚动放回锚点。所有定位入口（重拉恢复 / 回到工作台 / 游标移动）
// 都先把渲染范围扩到目标所在页再滚动，游标走出已渲染区间不再跳回顶部；锚点
// 优先的两个入口（重拉恢复 / 回到工作台）恢复浏览位置后，再把当前条最小滚动
// 补进视野（nearest 对齐锚点行时它可能被挤出可视区底边）。滚动时把首个可见条
// 的 key 写回 store（回到工作台时恢复浏览位置）；↑ / ↓ 在条目间移动游标。
const review = useReviewStore()
const ui = useUiStore()

const PAGE_SIZE = 60

/** 已展开的条数（首批 60，「显示更多」累加） */
const shown = ref(PAGE_SIZE)

const page = computed(() => review.visible.slice(0, shown.value))

const canMore = computed(() => shown.value < review.visible.length)

function showMore(): void {
    shown.value = shown.value + PAGE_SIZE
}

const listEl = ref<HTMLElement | null>(null)

// ── 定位某个 key：先把渲染范围扩到它所在页（页大小不变），DOM 更新后再滚动。
//    游标走进未渲染区间时不再跳回顶部；只有找不到（被筛掉 / 已不存在）才回顶 ──
async function revealKey(key: string | null): Promise<void> {
    if (key) {
        const index = review.visible.findIndex(issue => issue.key === key)

        // 目标超出已渲染范围：把 shown 扩到所在页，这一轮 DOM 更新就会带上目标行
        if (index >= shown.value) shown.value = (Math.floor(index / PAGE_SIZE) + 1) * PAGE_SIZE
    }

    // 等 DOM 更新后再找行：清单一变的首拍列表可能还没渲染出来（如首拉从空态进入）
    await nextTick()
    const el = listEl.value
    if (!el) return
    const row = key
        ? [...el.querySelectorAll<HTMLElement>('[data-key]')].find(n => n.dataset.key === key)
        : null

    // 没有目标或找不到（被筛掉 / 已不存在）：退回顶部；找得到就滚过去
    // （行没有 scrollIntoView 时安静跳过——真实 DOM 的元素都有这个方法）
    if (!row) el.scrollTop = 0
    else if (typeof row.scrollIntoView === 'function') row.scrollIntoView({ block: 'nearest' })
}

// ── 锚点优先恢复：先按锚点恢复浏览位置，再保证当前条在视野内 ──
// nearest 对齐锚点行顶边时与关闭前的滚动位置最多差一行：锚点在当前条上方时，
// 当前行会被挤出可视区底边（集成验收实测 140 条清单只露 4px）——锚点定位完
// 再对当前条做一次最小滚动补进（行已渲染，只是 nearest 滚回视野）
async function revealRestore(): Promise<void> {
    const anchor = review.scrollAnchorKey
    const current = review.currentKey
    await revealKey(anchor ?? current ?? null)
    if (anchor && current && current !== anchor) await revealKey(current)
}

// 清单一变（筛选 / 排序 / 重拉）：先重置分页到首批，再按锚点恢复浏览位置并保证
// 当前条在视野内；目标在首批之外时 revealKey 会再把渲染范围扩到所在页
watch(() => review.visible.map(i => i.key).join('\n'), () => {
    shown.value = PAGE_SIZE
    void revealRestore()
})

// 从正文回到工作台（v-show 往返）：按锚点恢复浏览位置，再保证当前条在视野内
watch(() => ui.reviewOpen, open => {
    if (open) void revealRestore()
})

// 游标移动（点击 / 键盘 / 定位动作）：保证当前条已渲染且在视野内
watch(() => review.currentKey, key => {
    if (key != null) void revealKey(key)
})

// ── 滚动锚点：节流记录首个可见条的 key ──────────────────────
let lastAnchorAt = 0

function onScroll(): void {
    const now = Date.now()
    if (now - lastAnchorAt < 150) return
    lastAnchorAt = now
    const el = listEl.value
    if (!el) return
    const rows = [...el.querySelectorAll<HTMLElement>('[data-key]')]
    if (rows.length === 0) return

    // 无布局环境（自定义渲染器宿主节点）退化为首行；真实环境找越过容器顶缘的第一行
    if (typeof rows[0]!.getBoundingClientRect !== 'function') {
        review.setScrollAnchor(rows[0]!.dataset.key ?? null)

        return
    }
    const boxTop = el.getBoundingClientRect().top
    const first = rows.find(r => r.getBoundingClientRect().bottom > boxTop) ?? rows[0]!
    review.setScrollAnchor(first.dataset.key ?? null)
}

// ── 键盘：↑ / ↓ 移动游标（到端点不动，也不抢容器的原生滚动） ──
function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'ArrowDown') {
        if (review.next()) e.preventDefault()
    }
    else if (e.key === 'ArrowUp') {
        if (review.prev()) e.preventDefault()
    }
}

// ── 行内容 ────────────────────────────────────────────────
const SEV_ICON: Record<ReviewSeverity, string> = {
    error:   'fa-solid fa-circle-xmark',
    warning: 'fa-solid fa-triangle-exclamation',
    hint:    'fa-solid fa-lightbulb',
    info:    'fa-solid fa-circle-info',
}

const chapterTitleOf = (id: string): string =>
    review.overview?.chapters.find(c => c.id === id)?.title ?? id

/** 所在章节：首个章节标题；多章显示「等 N 章」 */
function locText(issue: ReviewIssueDto): string {
    if (issue.chapterIds.length === 0) return ''
    const first = chapterTitleOf(issue.chapterIds[0]!)
    if (issue.chapterIds.length === 1) return first

    return `${first} 等${issue.chapterIds.length}章`
}
</script>

<template>
  <div class="rv-list">
    <!-- 空态：有筛选说清楚是筛选没命中，无筛选才是真没有问题 -->
    <div
      v-if="review.visible.length === 0"
      class="rv-list-empty"
      :data-empty-reason="review.hasFilter ? 'no-match' : 'clean'"
    >
      <i :class="review.hasFilter ? 'fa-solid fa-filter' : 'fa-solid fa-circle-check'" />
      <p>{{ review.hasFilter ? '没有符合条件的问题' : '很好，没有未解决的问题' }}</p>
      <button
        v-if="review.hasFilter"
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="clear-filter"
        @click="review.resetFilters()"
      >
        清除筛选
      </button>
    </div>

    <template v-else>
      <ul
        ref="listEl"
        class="rv-list-rows"
        role="listbox"
        aria-label="问题清单"
        @scroll="onScroll"
        @keydown="onKeydown"
      >
        <li
          v-for="issue in page"
          :key="issue.key"
        >
          <button
            type="button"
            class="rv-row"
            :class="[`is-${issue.severity}`, { 'is-current': issue.key === review.currentKey }]"
            role="option"
            :aria-selected="issue.key === review.currentKey"
            :data-key="issue.key"
            @click="review.select(issue.key)"
          >
            <i :class="SEV_ICON[issue.severity]" />
            <span
              class="rv-row-msg"
              :title="issue.message"
            >{{ issue.message }}</span>
            <span class="rv-row-meta">
              <span class="rv-row-rule">{{ issue.ruleName }}</span>
              <span
                v-if="locText(issue)"
                class="rv-row-loc"
              >{{ locText(issue) }}</span>
              <span
                v-if="issue.chapterIds.length === 0"
                class="rv-row-lost"
              >无法归属</span>
            </span>
          </button>
        </li>
      </ul>
      <button
        v-if="canMore"
        type="button"
        class="ink-btn ink-btn--sm rv-more"
        data-action="show-more"
        @click="showMore"
      >
        显示更多（还有 {{ review.visible.length - shown }} 条）
      </button>
    </template>
  </div>
</template>

<style scoped lang="scss">
.rv-list {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
}

.rv-list-empty {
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

  &[data-empty-reason='clean'] > i {
    color: var(--state-success);
    opacity: 0.8;
  }

  p {
    margin: 0;
  }
}

.rv-list-rows {
  flex: 1;
  min-height: 0;
  margin: 0;
  padding: 8px 0;
  list-style: none;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.rv-row {
  display: flex;
  align-items: baseline;
  gap: 8px;
  width: 100%;
  padding: 7px 9px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
  transition: all 0.15s;

  > i {
    flex-shrink: 0;
    font-size: 12px;
    color: var(--ink-muted);
  }

  &.is-error > i {
    color: var(--rv-sev-error);
  }

  &.is-warning > i {
    color: var(--rv-sev-warning);
  }

  &:hover {
    background: var(--surface-2);
  }

  // 当前条：左侧 2px 强调色竖条 + 轻底色（不画整圈边框，不用大面积色块）
  &.is-current {
    box-shadow: inset 2px 0 0 var(--ink-accent);
    background: var(--ink-accent-soft);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rv-row-msg {
  flex: 1;
  min-width: 0;
  color: var(--ink-main);
  line-height: 1.5;
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  overflow: hidden;
  overflow-wrap: anywhere;
}

.rv-row-meta {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 2px;
  flex-shrink: 0;
  max-width: 40%;
  font-size: 10.5px;
  color: var(--ink-muted);
}

.rv-row-rule {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rv-row-loc {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rv-row-lost {
  padding: 0 5px;
  border: 1px dashed var(--divider);
  border-radius: 6px;
  color: var(--ink-muted);
  white-space: nowrap;
}

.rv-more {
  flex-shrink: 0;
  align-self: center;
  margin: 4px 0 2px;
}
</style>

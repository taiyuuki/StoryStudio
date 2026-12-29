<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ReviewIssueDto, ReviewSeverity } from '@/api/backend'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'

// 审稿问题清单 — 只渲染 store.visible（过滤 + 排序都已在 store 完成）。长清单
// 分页：首批 60 条，「显示更多」每次 +60；清单内容一变（筛选 / 排序 / 重拉）就
// 重置分页并把滚动放回锚点。滚动时把首个可见条的 key 写回 store（回到工作台时
// 恢复浏览位置）；↑ / ↓ 在条目间移动游标。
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

// ── 滚动定位：滚到某个 key 对应的条；找不到（被筛掉 / 未渲染）回到顶部 ──
function scrollToKey(key: string | null): void {
    const el = listEl.value
    if (!el) return
    if (!key) {
        el.scrollTop = 0

        return
    }
    const row = [...el.querySelectorAll<HTMLElement>('[data-key]')]
        .find(n => n.dataset.key === key)
    if (row && typeof row.scrollIntoView === 'function') row.scrollIntoView({ block: 'nearest' })
    else el.scrollTop = 0
}

// 清单一变（筛选 / 排序 / 重拉）：重置分页 + 滚回锚点（锚点优先，其次当前条）
watch(() => review.visible.map(i => i.key).join('\n'), () => {
    shown.value = PAGE_SIZE
    void nextTick(() => scrollToKey(review.scrollAnchorKey ?? review.currentKey))
})

// 从正文回到工作台（v-show 往返）：恢复浏览位置
watch(() => ui.reviewOpen, open => {
    if (open) void nextTick(() => scrollToKey(review.scrollAnchorKey ?? review.currentKey))
})

// 游标移动（点击 / 键盘 / 定位动作）：保证当前条在视野内
watch(() => review.currentKey, key => {
    if (key != null) void nextTick(() => scrollToKey(key))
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
  border: 1px solid transparent;
  border-radius: 9px;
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

  &.is-current {
    border-color: color-mix(in srgb, var(--ink-accent) 50%, var(--divider));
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

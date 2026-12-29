<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import type { ReviewChapterDto } from '@/api/backend'
import { useReviewStore } from '@/stores/review'

// 审稿章节树 — 卷 / 章 / 无法归属三级导航，点击即筛选（chapters / volumes /
// unattributed 全在 store）。章节数据来自 overview.chapters（含没有问题的章）；
// 加载中或失败（overview 为 null）时整树显示「尚未完成检查」。标题过滤与分组
// 折叠是视图自己的状态，不进 store。
const review = useReviewStore()

const overview = computed(() => review.overview)

// ── 章节标题过滤（组件内状态） ──────────────────────────────
const titleQuery = ref('')

function onQueryInput(e: Event): void {
    titleQuery.value = (e.target as HTMLInputElement).value
}

const query = computed(() => titleQuery.value.trim().toLowerCase())

// ── 分组：卷序（含 order 0 的未分卷） → 章节列表 ─────────────
const groups = computed(() => {
    const ov = overview.value
    if (!ov) return []

    return ov.volumes.map(v => {
        const chapters = ov.chapters
            .filter(c => c.volumeOrder === v.order)
            .filter(c => !query.value || c.title.toLowerCase().includes(query.value))

        return { order: v.order, name: v.order === 0 ? '未分卷' : v.name, counts: v.counts, chapters }
    })
})

// ── 分组折叠：默认全部展开（收起的卷号记在这里） ─────────────
const collapsed = reactive(new Set<number>())

function toggleGroup(order: number): void {
    if (collapsed.has(order)) collapsed.delete(order)
    else collapsed.add(order)
}

// ── 计数徽标：错误 / 警告优先，提示 / 信息次要；全零 → 无问题 ──
function badgesOf(c: ReviewChapterDto) {
    return [
        { sev: 'error' as const, count: c.counts.error },
        { sev: 'warning' as const, count: c.counts.warning },
        { sev: 'hint' as const, count: c.counts.hint },
        { sev: 'info' as const, count: c.counts.info },
    ]
}

function hasIssues(c: ReviewChapterDto): boolean {
    return c.counts.total > 0
}

// ── 高亮：当前筛选命中的章 / 卷 ────────────────────────────
function isChapterActive(c: ReviewChapterDto): boolean {
    return review.chapters.includes(c.id)
}

function isVolumeActive(order: number): boolean {
    return review.volumes.includes(order)
}

const unattributedCount = computed(() => overview.value?.stats.unattributed ?? 0)

// ── 点击筛选 ──────────────────────────────────────────────

/** 单击 = 只看这一章（再点取消）；Ctrl/Cmd+点击 = 追加 / 移除多选 */
function onChapterClick(c: ReviewChapterDto, e: MouseEvent): void {
    if (e.ctrlKey || e.metaKey) {
        const next = review.chapters.includes(c.id)
            ? review.chapters.filter(id => id !== c.id)
            : [...review.chapters, c.id]
        review.setChapters(next)

        return
    }
    const only = review.chapters.length === 1 && review.chapters[0] === c.id
    review.setChapters(only ? [] : [c.id])
}
</script>

<template>
  <div
    class="rv-tree"
    :data-state="overview ? 'ready' : 'pending'"
  >
    <div class="rv-tree-head">
      <i class="fa-solid fa-magnifying-glass" />
      <input
        type="search"
        data-action="tree-query"
        aria-label="筛选章节标题"
        placeholder="章节标题…"
        :value="titleQuery"
        @input="onQueryInput"
      >
    </div>

    <!-- 加载中 / 检查失败：编译成功才有全章数据，这里如实说尚未完成 -->
    <div
      v-if="!overview"
      class="rv-tree-pending"
      data-state="pending"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />
      <p>尚未完成检查</p>
    </div>

    <template v-else>
      <div
        v-for="g in groups"
        :key="g.order"
        class="rv-vol"
        :data-volume="g.order"
      >
        <button
          type="button"
          class="rv-vol-head"
          :class="{ 'is-active': isVolumeActive(g.order) }"
          :data-action="`volume:${g.order}`"
          :aria-pressed="isVolumeActive(g.order)"
          :title="`只看这一卷的问题（再点一次恢复全部）`"
          @click="review.toggleVolume(g.order)"
        >
          <span
            class="rv-vol-fold"
            role="button"
            :aria-label="collapsed.has(g.order) ? '展开这一卷' : '折叠这一卷'"
            :data-action="`fold:${g.order}`"
            @click.stop="toggleGroup(g.order)"
          >
            <i
              class="fa-solid fa-angle-right chev"
              :class="{ 'is-open': !collapsed.has(g.order) }"
            />
          </span>
          <span class="rv-vol-name">{{ g.name }}</span>
          <span class="rv-vol-n num">{{ g.chapters.length }}</span>
        </button>
        <ul
          v-show="!collapsed.has(g.order)"
          class="rv-ch-list"
          :data-vol-list="g.order"
        >
          <li
            v-for="c in g.chapters"
            :key="c.id"
          >
            <button
              type="button"
              class="rv-ch-row"
              :class="{ 'is-active': isChapterActive(c) }"
              :data-chapter="c.id"
              :aria-pressed="isChapterActive(c)"
              @click="onChapterClick(c, $event)"
            >
              <span class="rv-ch-no num">{{ c.chapterNo }}</span>
              <span
                class="rv-ch-title"
                :title="c.title"
              >{{ c.title }}</span>
              <span class="rv-ch-badges">
                <template v-if="hasIssues(c)">
                  <template
                    v-for="b in badgesOf(c)"
                    :key="b.sev"
                  >
                    <span
                      v-if="b.count > 0"
                      class="rv-badge"
                      :class="`is-${b.sev}`"
                      :data-badge="b.sev"
                    >{{ b.count }}</span>
                  </template>
                </template>
                <span
                  v-else
                  class="rv-ch-clean"
                >无问题</span>
              </span>
            </button>
          </li>
          <li
            v-if="g.chapters.length === 0"
            class="rv-ch-none"
          >
            没有匹配的章节
          </li>
        </ul>
      </div>

      <!-- 无法归属：挂在全书末尾；没有这类问题时弱化但仍可点 -->
      <button
        type="button"
        class="rv-unattributed"
        :class="{ 'is-active': review.unattributed, 'is-zero': unattributedCount === 0 }"
        data-action="unattributed"
        :aria-pressed="review.unattributed"
        title="只看归属不到具体章节的问题（再点一次恢复全部）"
        @click="review.setUnattributedOnly(!review.unattributed)"
      >
        <i class="fa-solid fa-circle-question" />
        无法归属
        <span class="num">{{ unattributedCount }}</span>
      </button>
    </template>
  </div>
</template>

<style scoped lang="scss">
.rv-tree {
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  font-size: 12px;
}

.rv-tree-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 10px 8px;
  color: var(--ink-muted);

  input {
    flex: 1;
    min-width: 0;
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--divider);
    border-radius: 7px;
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 11.5px;

    &::placeholder {
      color: var(--ink-disabled);
    }

    &:focus {
      border-color: var(--ink-accent);
      outline: none;
    }
  }
}

.rv-tree-pending {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 20px 10px;
  color: var(--ink-disabled);
  font-size: 11.5px;
  text-align: center;

  i {
    font-size: 16px;
  }

  p {
    margin: 0;
  }
}

.rv-vol {
  margin-bottom: 2px;
}

.rv-vol-head {
  display: flex;
  align-items: center;
  gap: 5px;
  width: 100%;
  padding: 4px 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 12px;
  font-weight: 600;
  text-align: left;
  cursor: pointer;
  transition: background 0.15s;

  &:hover {
    background: var(--surface-2);
  }

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rv-vol-fold {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  flex-shrink: 0;
  color: var(--ink-muted);
  cursor: pointer;

  .chev {
    font-size: 10px;
    transition: transform 0.15s;

    &.is-open {
      transform: rotate(90deg);
    }
  }

  &:hover {
    color: var(--ink-main);
  }
}

.rv-vol-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rv-vol-n {
  flex-shrink: 0;
  font-size: 10.5px;
  font-weight: normal;
  color: var(--ink-muted);
}

.rv-ch-list {
  margin: 0;
  padding: 0 0 2px;
  list-style: none;
}

.rv-ch-row {
  display: flex;
  align-items: center;
  gap: 5px;
  width: 100%;
  padding: 3px 6px 3px 24px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;
  transition: background 0.15s;

  &:hover {
    background: var(--surface-2);
  }

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rv-ch-no {
  flex-shrink: 0;
  min-width: 18px;
  font-size: 10px;
  color: var(--ink-muted);
  text-align: right;
}

.rv-ch-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rv-ch-badges {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}

.rv-badge {
  min-width: 16px;
  padding: 0 4px;
  border-radius: 8px;
  font-size: 10px;
  line-height: 15px;
  text-align: center;
  white-space: nowrap;

  &.is-error {
    background: color-mix(in srgb, var(--rv-sev-error) 14%, transparent);
    color: var(--rv-sev-error);
  }

  &.is-warning {
    background: color-mix(in srgb, var(--rv-sev-warning) 16%, transparent);
    color: var(--rv-sev-warning);
  }

  // 提示 / 信息次要：中性弱化，不与错误 / 警告抢眼
  &.is-hint,
  &.is-info {
    background: var(--surface-2);
    color: var(--ink-muted);
  }
}

.rv-ch-clean {
  font-size: 10px;
  color: var(--ink-disabled);
}

.rv-ch-none {
  padding: 3px 24px;
  font-size: 11px;
  color: var(--ink-disabled);
}

.rv-unattributed {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: auto;
  padding: 6px 10px;
  border: 1px dashed var(--divider);
  border-radius: 8px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.15s;

  .num {
    margin-left: auto;
    color: var(--ink-muted);
  }

  &:hover {
    background: var(--surface-2);
  }

  &.is-active {
    border-style: solid;
    border-color: color-mix(in srgb, var(--ink-accent) 55%, var(--divider));
    background: var(--ink-accent-soft);
    color: var(--ink-accent);

    .num {
      color: var(--ink-accent);
    }
  }

  // 没有无法归属的问题：弱化（仍可点，避免「按钮坏了」的错觉）
  &.is-zero {
    opacity: 0.55;
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 1px;
  }
}
</style>

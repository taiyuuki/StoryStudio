<script setup lang="ts">
import { reactive, ref } from 'vue'
import type { ReplaceGroupNode } from '@/stores/replace'
import { useReplaceStore } from '@/stores/replace'

// 范围与命中分布树 — 卷 → 章 → 片段三层，每层一行：勾选框（半选态按
// selected/total）、标签、selected/total 计数。整组勾选只调 store.selectGroup
// （命中集合的计算全在 store），片段 changes = 0 的显示「无变化」淡标；无法
// 处理的片段折叠在树底「无法处理（N）」里。折叠是视图自己的状态，不进 store。
const replace = useReplaceStore()

// ── 折叠：默认全部展开（收起的节点 key 记在这里） ───────────
const collapsed = reactive(new Set<string>())

function toggleFold(key: string): void {
    if (collapsed.has(key)) collapsed.delete(key)
    else collapsed.add(key)
}

// ── 无法处理片段：默认折叠 ────────────────────────────────
const unreadableOpen = ref(false)

const unreadable = () => replace.plan?.unreadable ?? []

/** 勾选框状态：全选 / 半选 / 空（total 为 0 的层级只在空计划出现，按空处理） */
function checkStateOf(node: ReplaceGroupNode): 'all' | 'none' | 'some' {
    if (node.selected === 0) return 'none'
    if (node.selected >= node.total) return 'all'

    return 'some'
}

/** 整组勾选 / 取消：方向取反当前状态（半选 → 全选）；勾选态由 store 的
 *  selected/total 重新渲染回来，不在视图里手工扳 checked */
function onGroupCheck(node: ReplaceGroupNode): void {
    replace.selectGroup(node.level, node.key, checkStateOf(node) !== 'all')
}
</script>

<template>
  <div
    class="rp-tree"
    data-area="scope-tree"
  >
    <div class="rp-tree-head">
      <i class="fa-solid fa-sitemap" />
      <span>命中分布</span>
    </div>

    <div
      v-for="vol in replace.groups"
      :key="vol.key"
      class="rp-vol"
      :data-level="vol.level"
      :data-key="vol.key"
    >
      <div class="rp-row is-volume">
        <button
          type="button"
          class="rp-fold"
          :aria-label="collapsed.has(vol.key) ? `展开${vol.label}` : `折叠${vol.label}`"
          :data-action="`fold:${vol.key}`"
          @click.stop="toggleFold(vol.key)"
        >
          <i
            class="fa-solid fa-angle-right chev"
            :class="{ 'is-open': !collapsed.has(vol.key) }"
          />
        </button>
        <input
          type="checkbox"
          class="rp-check"
          :aria-label="`勾选 ${vol.label} 的全部命中`"
          :data-check="vol.level"
          :checked="checkStateOf(vol) === 'all'"
          :indeterminate="checkStateOf(vol) === 'some'"
          @change="onGroupCheck(vol)"
        >
        <span
          class="rp-row-label"
          :title="vol.label"
        >{{ vol.label }}</span>
        <span class="rp-row-count num">{{ vol.selected }}/{{ vol.total }}</span>
      </div>

      <div
        v-show="!collapsed.has(vol.key)"
        class="rp-children"
      >
        <div
          v-for="ch in vol.children"
          :key="ch.key"
          :data-level="ch.level"
          :data-key="ch.key"
        >
          <div class="rp-row is-chapter">
            <button
              type="button"
              class="rp-fold"
              :aria-label="collapsed.has(ch.key) ? `展开${ch.label}` : `折叠${ch.label}`"
              :data-action="`fold:${ch.key}`"
              @click.stop="toggleFold(ch.key)"
            >
              <i
                class="fa-solid fa-angle-right chev"
                :class="{ 'is-open': !collapsed.has(ch.key) }"
              />
            </button>
            <input
              type="checkbox"
              class="rp-check"
              :aria-label="`勾选 ${ch.label} 的全部命中`"
              :data-check="ch.level"
              :checked="checkStateOf(ch) === 'all'"
              :indeterminate="checkStateOf(ch) === 'some'"
              @change="onGroupCheck(ch)"
            >
            <span
              class="rp-row-label"
              :title="ch.label"
            >{{ ch.label }}</span>
            <span class="rp-row-count num">{{ ch.selected }}/{{ ch.total }}</span>
          </div>

          <div
            v-show="!collapsed.has(ch.key)"
            class="rp-children"
          >
            <div
              v-for="frag in ch.children"
              :key="frag.key"
              class="rp-row is-fragment"
              :data-level="frag.level"
              :data-key="frag.key"
            >
              <span class="rp-fold rp-fold--ph" />
              <input
                type="checkbox"
                class="rp-check"
                :aria-label="`勾选 ${frag.label} 的全部命中`"
                :data-check="frag.level"
                :checked="checkStateOf(frag) === 'all'"
                :indeterminate="checkStateOf(frag) === 'some'"
                @change="onGroupCheck(frag)"
              >
              <span
                class="rp-row-label"
                :title="frag.label"
              >{{ frag.label }}</span>
              <!-- 替换前后正文不变（如删零宽空格）的片段：不进入写入，淡标说明 -->
              <span
                v-if="frag.changes === 0"
                class="rp-row-quiet"
              >无变化</span>
              <span class="rp-row-count num">{{ frag.selected }}/{{ frag.total }}</span>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- 无法处理的片段：命中分布之外单独一组，默认折叠 -->
    <div
      v-if="unreadable().length > 0"
      class="rp-unreadable"
      :data-count="unreadable().length"
    >
      <button
        type="button"
        class="rp-unreadable-toggle"
        data-action="unreadable-toggle"
        :aria-expanded="unreadableOpen"
        @click="unreadableOpen = !unreadableOpen"
      >
        <i class="fa-solid fa-triangle-exclamation" />
        <span>无法处理（{{ unreadable().length }}）</span>
        <i
          class="fa-solid fa-angle-right chev"
          :class="{ 'is-open': unreadableOpen }"
        />
      </button>
      <ul
        v-if="unreadableOpen"
        class="rp-unreadable-list"
      >
        <li
          v-for="u in unreadable()"
          :key="u.fragmentId"
          :data-unreadable="u.fragmentId"
        >
          <span class="rp-unreadable-id">{{ u.fragmentId }}</span>
          <span class="rp-unreadable-reason">{{ u.reason }}</span>
        </li>
      </ul>
    </div>

    <!-- 空计划：不显示「尚无预览」，主区已有引导态，这里只留结构 -->
  </div>
</template>

<style scoped lang="scss">
// 树根与 ReviewChapterTree 同款约束：显式收进列宽，内容再超也裁在列内
.rp-tree {
  flex: 1 1 0;
  min-width: 0;
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  font-size: 12px;
}

.rp-tree-head {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 8px 8px;
  color: var(--ink-muted);
  font-size: 11px;
  letter-spacing: 0.08em;

  i {
    font-size: 11px;
  }
}

.rp-vol {
  margin-bottom: 2px;
}

.rp-children {
  // 章相对卷缩进、片段相对章再缩进
  padding-left: 16px;
}

.rp-row {
  display: flex;
  align-items: center;
  gap: 5px;
  width: 100%;
  padding: 3px 6px;
  border-radius: 7px;

  &:hover {
    background: var(--surface-2);
  }

  &.is-volume {
    font-weight: 600;
    color: var(--ink-sec);
  }

  &.is-chapter {
    color: var(--ink-sec);
  }

  &.is-fragment {
    color: var(--ink-muted);
    font-size: 11.5px;
  }
}

.rp-fold {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  flex-shrink: 0;
  border: none;
  background: transparent;
  color: var(--ink-muted);
  cursor: pointer;
  padding: 0;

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

  // 片段层没有子级：留一个占位与上层对齐
  &--ph {
    cursor: default;
    pointer-events: none;
  }
}

.rp-check {
  flex-shrink: 0;
  accent-color: var(--ink-accent);
  margin: 0;
}

.rp-row-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rp-row-quiet {
  flex-shrink: 0;
  padding: 0 5px;
  border: 1px dashed var(--divider);
  border-radius: 6px;
  color: var(--ink-disabled);
  font-size: 10px;
  white-space: nowrap;
}

.rp-row-count {
  flex-shrink: 0;
  font-size: 10.5px;
  font-weight: normal;
  color: var(--ink-muted);
}

// ── 无法处理片段 ─────────────────────────────────────────
.rp-unreadable {
  margin-top: 4px;
  flex-shrink: 0;
}

.rp-unreadable-toggle {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 4px 8px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  span:first-of-type {
    flex: 1;
  }

  &:hover {
    background: var(--surface-2);
    color: var(--ink-sec);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rp-unreadable-list {
  margin: 0;
  padding: 2px 10px 6px 29px;
  list-style: none;
  font-size: 11px;
  color: var(--ink-muted);

  li {
    display: flex;
    gap: 6px;
    padding: 2px 0;

    // 片段 ID 是内部标识：可断行但不撑破列表
    overflow-wrap: anywhere;
  }
}

.rp-unreadable-id {
  flex-shrink: 0;
  color: var(--ink-sec);
}

.rp-unreadable-reason {
  min-width: 0;
}
</style>

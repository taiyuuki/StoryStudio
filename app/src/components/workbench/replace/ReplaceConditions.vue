<script setup lang="ts">
import { computed } from 'vue'
import type { ReplaceScopeDto } from '@/api/backend'
import { useReplaceStore } from '@/stores/replace'
import { useWorkspaceStore } from '@/stores/workspace'

// 条件区 — 查找 / 替换输入、大小写与正则开关、范围选择。写入只走 store 的
// setConditions / setScope（条件一变即失效旧计划、防抖重预览的编排都在 store），
// 这里不自己算匹配；Enter 让预览跳过防抖立即执行。
const replace = useReplaceStore()
const workspace = useWorkspaceStore()

const onQueryInput = (e: Event): void =>
    replace.setConditions({ query: (e.target as HTMLInputElement).value })

const onReplacementInput = (e: Event): void =>
    replace.setConditions({ replacement: (e.target as HTMLInputElement).value })

/** 查找框回车：立即预览（runPreview 自己清防抖、按请求序号作废旧回执） */
function onQueryEnter(): void {
    void replace.runPreview()
}

// ── 范围选项：全书之外，后三项按当前场景在 workspace 里的归属解析。
//    章节 ID 从 ws.chapters 找；卷序号用 ChapterDto.volumeOrder（0 / 缺失 = 未分卷，
//    不显示）。store 里已选的 scope 指向的场景 / 章节 / 卷若不在上面这些「按当前
//    路由推导」的选项里（例如选了「当前场景」后又切了场景），追加一个标出其标题
//    的显式选项，让 select 的显示与 store 实际请求的范围一致 ──
interface ScopeOption {
    key:   string
    label: string
    scope: ReplaceScopeDto
}

const sameScope = (a: ReplaceScopeDto, b: ReplaceScopeDto): boolean =>
    JSON.stringify(a) === JSON.stringify(b)

const scopeOptions = computed<ScopeOption[]>(() => {
    const options: ScopeOption[] = [{ key: 'all', label: '全书', scope: { kind: 'all' } }]
    const scene = workspace.scene
    if (scene) {
        options.push({ key: 'scene', label: '当前场景', scope: { kind: 'scene', id: scene.id } })
        const chapter = workspace.ws?.chapters.find(c => c.id === scene.chapterId)
        if (chapter) {
            options.push({ key: 'chapter', label: '当前章节', scope: { kind: 'chapter', id: chapter.id } })
            const { volumeOrder } = chapter
            if (typeof volumeOrder === 'number' && volumeOrder > 0) {
                options.push({
                    key:   'volume',
                    label: `所在卷（第${volumeOrder}卷）`,
                    scope: { kind: 'volume', order: volumeOrder },
                })
            }
        }
    }

    const cur = replace.scope
    if (cur.kind === 'scene' && !options.some(o => sameScope(o.scope, cur))) {
        const title = workspace.ws?.chapters
            .flatMap(c => c.scenes)
            .find(s => s.id === cur.id)?.title
        options.push({ key: 'held-scene', label: `场景：${title ?? cur.id}`, scope: cur })
    }
    else if (cur.kind === 'chapter' && !options.some(o => sameScope(o.scope, cur))) {
        const title = workspace.ws?.chapters.find(c => c.id === cur.id)?.title
        options.push({ key: 'held-chapter', label: `章节：${title ?? cur.id}`, scope: cur })
    }
    else if (cur.kind === 'volume' && !options.some(o => sameScope(o.scope, cur))) {
        options.push({ key: 'held-volume', label: `卷：第${cur.order}卷`, scope: cur })
    }

    return options
})

// 当前选中的选项键（按 scope 内容回找，外部 setScope（如搜索框带入）也能对上）
const activeScopeKey = computed(() =>
    scopeOptions.value.find(o => JSON.stringify(o.scope) === JSON.stringify(replace.scope))?.key
    ?? scopeOptions.value[0]?.key
    ?? 'all')

function onScopeChange(e: Event): void {
    const key = (e.target as HTMLSelectElement).value
    const option = scopeOptions.value.find(o => o.key === key)
    if (option) replace.setScope(option.scope)
}
</script>

<template>
  <div
    class="rp-cond"
    data-area="conditions"
  >
    <div class="rp-cond-row">
      <input
        type="text"
        class="rp-input"
        data-action="query"
        aria-label="查找内容"
        placeholder="查找…"
        :value="replace.query"
        @input="onQueryInput"
        @keydown.enter="onQueryEnter"
      >
      <input
        type="text"
        class="rp-input"
        data-action="replacement"
        aria-label="替换为"
        placeholder="替换为…"
        :value="replace.replacement"
        @input="onReplacementInput"
        @keydown.enter="onQueryEnter"
      >
      <button
        type="button"
        class="rp-toggle"
        :class="{ 'is-on': replace.caseSensitive }"
        data-action="toggle-case"
        :aria-pressed="replace.caseSensitive"
        title="区分大小写"
        @click="replace.setConditions({ caseSensitive: !replace.caseSensitive })"
      >
        Aa
      </button>
      <button
        type="button"
        class="rp-toggle"
        :class="{ 'is-on': replace.regex }"
        data-action="toggle-regex"
        :aria-pressed="replace.regex"
        title="正则表达式（多行模式，替换里可用 $1 引用分组）"
        @click="replace.setConditions({ regex: !replace.regex })"
      >
        .*
      </button>
      <select
        class="rp-scope"
        data-action="scope"
        aria-label="查找范围"
        @change="onScopeChange"
      >
        <option
          v-for="o in scopeOptions"
          :key="o.key"
          :value="o.key"
          :selected="o.key === activeScopeKey"
        >
          {{ o.label }}
        </option>
      </select>
    </div>
    <!-- 预览失败（正则语法错误 / 零长度匹配等）：红字说明，不弹窗打断输入 -->
    <p
      v-if="replace.previewError"
      class="rp-cond-error"
      role="alert"
      data-state="error"
    >
      <i class="fa-solid fa-triangle-exclamation" />{{ replace.previewError }}
    </p>
  </div>
</template>

<style scoped lang="scss">
.rp-cond {
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px 12px;
  border-bottom: 1px solid var(--divider);
}

.rp-cond-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}

.rp-input {
  flex: 1 1 120px;
  min-width: 0;
  height: 30px;
  padding: 0 10px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: var(--input-bg);
  color: var(--ink-main);
  font-family: inherit;
  font-size: 12.5px;

  &::placeholder {
    color: var(--ink-disabled);
  }

  &:focus {
    border-color: var(--ink-accent);
    outline: none;
  }
}

// 开关：Aa / .* 两个小方块，激活用强调色轻底
.rp-toggle {
  flex-shrink: 0;
  width: 32px;
  height: 30px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.15s;

  &:hover {
    background: var(--surface-2);
    color: var(--ink-main);
  }

  &.is-on {
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rp-scope {
  flex-shrink: 0;
  height: 30px;
  padding: 0 8px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: var(--input-bg);
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 12px;

  &:focus {
    border-color: var(--ink-accent);
    outline: none;
  }
}

.rp-cond-error {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 0;
  font-size: 11.5px;
  color: var(--state-danger);

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  // 长正则报错不断行溢出
  overflow-wrap: anywhere;
}
</style>

<script setup lang="ts">
import { computed, ref } from 'vue'
import type { DiagDto, IgnoreEntryState, IgnoredDiagnosticDto, ReviewIssueDto } from '@/api/backend'
import { useDiagIgnore } from '@/composables/useDiagIgnore'
import { useDiagReveal } from '@/composables/useDiagReveal'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

// 审稿问题详情 — 当前游标（store.currentKey 在 visible 里的那条）的完整信息与
// 修订动作。定位正文先把工作台收起再走现有 reveal 链路（切场景与草稿保护全在
// store.selectScene / cancelNavigation 里，这里不绕过）；忽略走与诊断面板共用的
// askIgnore（原因必填弹窗、发起时绑定项目）。修订正文后由 compileResult 变化
// 自动重拉，这里不手动 refresh。
const review = useReviewStore()
const ui = useUiStore()
const workspace = useWorkspaceStore()
const reveal = useDiagReveal()
const { askIgnore } = useDiagIgnore()

const current = computed<ReviewIssueDto | null>(() =>
    review.currentIndex >= 0 ? review.visible[review.currentIndex] ?? null : null)

const rule = computed(() =>
    current.value ? review.overview?.rules.find(r => r.id === current.value!.ruleKey) ?? null : null)

// ── 位置：章节标题与所属卷 ────────────────────────────────
const chapterTitleOf = (id: string): string =>
    review.overview?.chapters.find(c => c.id === id)?.title ?? id

const volumeNameOf = (order: number): string =>
    order === 0 ? '未分卷' : review.overview?.volumes.find(v => v.order === order)?.name ?? ''

const locations = computed(() => {
    const issue = current.value
    if (!issue) return []

    return [...new Set(issue.chapterIds.map(id => {
        const chapter = review.overview?.chapters.find(c => c.id === id)
        const volume = chapter ? volumeNameOf(chapter.volumeOrder) : ''

        return volume ? `${volume} · 第${chapter?.chapterNo ?? ''}章 ${chapterTitleOf(id)}` : `第${chapter?.chapterNo ?? ''}章 ${chapterTitleOf(id)}`
    }))]
})

// ── 动作 ──────────────────────────────────────────────────

/** 定位正文：先收起工作台（让正文露出来），再走现有片段定位（高亮整个块） */
function locate(issue: ReviewIssueDto): void {
    if (!issue.fragment) return
    ui.reviewOpen = false
    void reveal.jumpToFragment(issue.fragment)
}

/** 忽略流需要的 DiagDto：审稿条多出的字段（key / 归属）在弹窗与匹配里用不到，
 *  场景引用要换成诊断口径的场景 ID 列表 */
function toDiag(issue: ReviewIssueDto): DiagDto {
    return { ...issue, scenes: issue.scenes.map(s => s.id) }
}

/** 场景行展示：「第N章 · 标题（第M场）」；issue 带片段时可点击定位 */
function sceneLabel(s: { title: string | null; chapterNo: number; sceneNo: number }): string {
    return `第${s.chapterNo}章 · ${s.title ?? '未命名场景'}（第${s.sceneNo}场）`
}

// ── 游标翻动 ──────────────────────────────────────────────
const atFirst = computed(() => review.currentIndex <= 0)
const atLast = computed(() => review.currentIndex < 0 || review.currentIndex + 1 >= review.visible.length)

// ── 已忽略例外（与诊断面板同口径） ──────────────────────────
const ignoredOpen = ref(false)

/** 后端未给出细分状态时按 active 回退（生效中 / 问题已消失） */
function stateOf(e: IgnoredDiagnosticDto): IgnoreEntryState {
    return e.state ?? (e.active ? 'active' : 'missing')
}

function stateLabel(state: IgnoreEntryState): string {
    switch (state) {
        case 'escalated': return '已升为 Error，暂停生效'
        case 'invalid': return '无效：缺具体目标或原因'
        case 'missing': return '问题已消失'
        default: return '生效中'
    }
}

function stateHint(state: IgnoreEntryState): string {
    switch (state) {
        case 'escalated': return '问题仍在，但级别已升为 Error：记录保留供审计，诊断照常报出；降回原级别后自动恢复生效'
        case 'invalid': return '手写配置缺少具体目标或原因，这条例外从不生效；可点「恢复」移除'
        case 'missing': return '对应的问题已不存在，记录保留供审计'
        default: return ''
    }
}

function fmtTime(ms: number): string {
    const d = new Date(ms)

    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}
</script>

<template>
  <aside
    class="rv-detail"
    data-view="review-detail"
  >
    <!-- 尚未选中：引导，不自动改游标 -->
    <div
      v-if="!current && review.visible.length > 0"
      class="rv-detail-empty"
      data-state="no-selection"
    >
      <i class="fa-solid fa-hand-pointer" />
      <p>点选左侧问题，这里给出原因、建议与定位</p>
    </div>

    <template v-else-if="current">
      <div
        class="rv-detail-head"
        :class="`is-${current.severity}`"
      >
        <i :class="current.severity === 'error' ? 'fa-solid fa-circle-xmark' : current.severity === 'warning' ? 'fa-solid fa-triangle-exclamation' : current.severity === 'hint' ? 'fa-solid fa-lightbulb' : 'fa-solid fa-circle-info'" />
        <span
          class="rv-detail-sev"
          :data-sev="current.severity"
        >{{ current.severity === 'error' ? '错误' : current.severity === 'warning' ? '警告' : current.severity === 'hint' ? '提示' : '信息' }}</span>
        <span
          v-if="current.code"
          class="rv-detail-code"
        >{{ current.code }}</span>
        <span class="rv-detail-rule">{{ current.ruleName }}</span>
      </div>

      <p class="rv-detail-msg">
        {{ current.message }}
      </p>

      <div
        v-if="rule?.advice"
        class="rv-detail-advice"
      >
        <span class="rv-detail-cap"><i class="fa-solid fa-wrench" /> 修复建议</span>
        <p>{{ rule.advice }}</p>
      </div>

      <div
        v-if="locations.length"
        class="rv-detail-block"
      >
        <span class="rv-detail-cap"><i class="fa-solid fa-book-open" /> 位置</span>
        <p
          v-for="(loc, i) in locations"
          :key="i"
          class="rv-detail-line"
        >
          {{ loc }}
        </p>
      </div>

      <div
        v-if="current.scenes.length"
        class="rv-detail-block"
      >
        <span class="rv-detail-cap"><i class="fa-solid fa-film" /> 相关场景</span>
        <template
          v-for="(s, i) in current.scenes"
          :key="i"
        >
          <button
            v-if="current.fragment"
            type="button"
            class="rv-scene"
            :data-scene="s.id"
            :title="'定位到正文（突出整个段落块）'"
            @click="locate(current)"
          >
            {{ sceneLabel(s) }}
          </button>
          <span
            v-else
            class="rv-scene rv-scene--static"
            :data-scene="s.id"
          >{{ sceneLabel(s) }}</span>
        </template>
      </div>

      <div
        v-if="current.entity"
        class="rv-detail-block"
      >
        <span class="rv-detail-cap"><i class="fa-solid fa-user" /> 涉及实体</span>
        <div class="rv-entity">
          <span class="rv-entity-name">{{ current.entityName ?? current.entity }}</span>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="open-entity"
            title="打开该设定的档案（右栏设定面板；审稿工作台保持打开）"
            @click="reveal.openEntity(current.entity!)"
          >
            查看档案
          </button>
        </div>
      </div>

      <!-- 动作区：翻动 + 定位 + 忽略 -->
      <div class="rv-detail-actions">
        <div
          class="rv-pager"
          role="group"
          aria-label="问题翻动"
        >
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="prev"
            :disabled="atFirst"
            title="上一条"
            @click="review.prev()"
          >
            <i class="fa-solid fa-chevron-up" /> 上一条
          </button>
          <span
            v-if="review.currentIndex >= 0"
            class="rv-pager-pos num"
          >第 {{ review.currentIndex + 1 }} / {{ review.visible.length }} 条</span>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="next"
            :disabled="atLast"
            title="下一条"
            @click="review.next()"
          >
            下一条 <i class="fa-solid fa-chevron-down" />
          </button>
        </div>
        <div class="rv-acts">
          <button
            v-if="current.fragment"
            type="button"
            class="ink-btn ink-btn--sm ink-btn--primary"
            data-action="locate"
            title="收起审稿工作台，跳到正文并突出这个段落"
            @click="locate(current)"
          >
            <i class="fa-solid fa-location-arrow" /> 定位正文
          </button>
          <button
            v-if="current.ignorable"
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="ignore"
            :disabled="workspace.ignoringBusy"
            title="仅忽略这一条（须填原因；规则与其余问题不受影响）"
            @click="askIgnore(toDiag(current))"
          >
            <i class="fa-solid fa-eye-slash" /> 忽略
          </button>
          <span
            v-else-if="current.ignoreBlocker"
            class="rv-ignore-blocker"
            :title="current.ignoreBlocker"
          >{{ current.ignoreBlocker }}</span>
        </div>
      </div>
    </template>

    <!-- 已忽略例外：可展开；恢复后 workspace 自行重编译，审稿数据随之自动更新 -->
    <div
      v-if="workspace.ignoredDiagnostics.length"
      class="rv-ignored"
    >
      <button
        type="button"
        class="rv-ignored-toggle"
        :aria-expanded="ignoredOpen"
        data-action="ignored-toggle"
        @click="ignoredOpen = !ignoredOpen"
      >
        <i class="fa-solid fa-eye-slash" />
        <span>已忽略的问题</span>
        <span class="num">{{ workspace.ignoredDiagnostics.length }}</span>
        <span class="rv-ignored-act">· {{ ignoredOpen ? '收起' : '展开' }}</span>
      </button>
      <div
        v-if="ignoredOpen"
        class="rv-ignored-list"
      >
        <div
          v-for="e in workspace.ignoredDiagnostics"
          :key="e.id"
          class="rv-ig-item"
          :class="{ 'is-gone': !e.active }"
        >
          <div class="rv-ig-main">
            <div class="rv-ig-msg">
              {{ e.evidence }}
            </div>
            <div class="rv-ig-meta">
              <span
                class="rv-ig-badge"
                :class="{ 'is-gone': !e.active, 'is-paused': stateOf(e) === 'escalated' }"
                :title="stateHint(stateOf(e))"
              >{{ stateLabel(stateOf(e)) }}</span>
              <span class="rv-ig-reason">原因：{{ e.reason }}</span>
              <span class="rv-ig-time">{{ fmtTime(e.ignoredAt) }}</span>
            </div>
          </div>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="restore"
            title="撤销这条例外，问题重新参与检查"
            :disabled="workspace.ignoringBusy"
            @click="workspace.restoreIgnoredDiagnostic(e.id)"
          >
            <i class="fa-solid fa-rotate-left" /> 恢复
          </button>
        </div>
      </div>
    </div>
  </aside>
</template>

<style scoped lang="scss">
.rv-detail {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
  min-height: 0;
  padding: 4px 0;
  overflow-y: auto;
}

.rv-detail-empty {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 24px 12px;
  color: var(--ink-disabled);
  font-size: 12px;
  text-align: center;

  i {
    font-size: 18px;
  }

  p {
    margin: 0;
    max-width: 220px; // 窄详情列里引导文案不折成碎行
    overflow-wrap: anywhere;
  }
}

.rv-detail-head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 8px;
  min-width: 0;

  > i {
    flex-shrink: 0;
    font-size: 13px;
  }

  &.is-error > i {
    color: var(--rv-sev-error);
  }

  &.is-warning > i {
    color: var(--rv-sev-warning);
  }

  &.is-hint > i,
  &.is-info > i {
    color: var(--ink-muted);
  }
}

.rv-detail-sev {
  font-weight: 600;
  font-size: 12.5px;
}

.is-error .rv-detail-sev {
  color: var(--rv-sev-error);
}

.is-warning .rv-detail-sev {
  color: var(--rv-sev-warning);
}

.rv-detail-code {
  padding: 0 6px;
  border-radius: 5px;
  background: var(--surface-2);
  color: var(--ink-muted);
  font-size: 10.5px;
  font-family: var(--font-mono, monospace);
}

.rv-detail-rule {
  font-size: 11.5px;
  color: var(--ink-muted);
}

.rv-detail-msg {
  margin: 0;
  font-size: 12.5px;
  line-height: 1.7;
  color: var(--ink-main);
  overflow-wrap: anywhere;
}

.rv-detail-block {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.rv-detail-cap {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11px;
  letter-spacing: 0.08em;
  color: var(--ink-muted);

  i {
    font-size: 10px;
  }
}

.rv-detail-advice {
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px solid color-mix(in srgb, var(--ink-accent) 30%, var(--divider));
  background: var(--ink-accent-soft);
  font-size: 12px;
  line-height: 1.7;
  color: var(--ink-main);

  p {
    margin: 4px 0 0;
    overflow-wrap: anywhere;
  }
}

.rv-detail-line {
  margin: 0;
  font-size: 11.5px;
  color: var(--ink-sec);
  overflow-wrap: anywhere;
}

.rv-scene {
  align-self: flex-start;
  max-width: 100%;
  padding: 2px 8px;
  border: 1px solid var(--divider);
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11px;
  text-align: left;
  cursor: pointer;
  transition: all 0.15s;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;

  &:hover,
  &:focus-visible {
    color: var(--ink-accent);
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
    outline: none;
  }

  // 没有片段可定位：纯展示
  &--static {
    cursor: default;
    border-style: dashed;
    color: var(--ink-muted);

    &:hover {
      color: var(--ink-muted);
      border-color: var(--divider);
      background: transparent;
    }
  }
}

.rv-entity {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.rv-entity-name {
  font-size: 11.5px;
  color: var(--ink-sec);
  overflow-wrap: anywhere;
}

.rv-detail-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  padding-top: 8px;
  border-top: 1px solid var(--divider);
}

.rv-pager {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}

.rv-pager-pos {
  font-size: 10.5px;
  color: var(--ink-muted);
  white-space: nowrap;
}

.rv-acts {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-left: auto;
}

.rv-ignore-blocker {
  max-width: 100%;
  padding: 2px 8px;
  border: 1px dashed var(--divider);
  border-radius: 7px;
  font-size: 10.5px;
  color: var(--ink-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

// ── 已忽略例外 ────────────────────────────────────────────
.rv-ignored {
  margin-top: auto;
  border-top: 1px dashed var(--divider);
  padding-top: 6px;
}

.rv-ignored-toggle {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  padding: 3px 2px;
  border: none;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;

  i {
    font-size: 11px;
  }

  .num {
    padding: 0 6px;
    border-radius: 8px;
    background: var(--surface-2);
    font-size: 10.5px;
  }

  &:hover {
    color: var(--ink-sec);
  }
}

.rv-ignored-act {
  color: var(--ink-disabled);
}

.rv-ignored-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 4px;
}

.rv-ig-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px;
  border: 1px dashed var(--divider);
  border-radius: 8px;
  background: var(--surface-1);

  &.is-gone {
    opacity: 0.62;
  }
}

.rv-ig-main {
  flex: 1;
  min-width: 0;
}

.rv-ig-msg {
  font-size: 11px;
  line-height: 1.6;
  color: var(--ink-sec);
  word-break: break-all;
}

.rv-ig-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 2px;
  font-size: 10px;
  color: var(--ink-muted);

  .rv-ig-reason {
    color: var(--ink-main);
  }
}

.rv-ig-badge {
  padding: 0 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--ink-accent) 12%, transparent);
  color: var(--ink-accent);

  &.is-gone {
    background: var(--surface-2);
    color: var(--ink-disabled);
  }

  &.is-paused {
    background: color-mix(in srgb, var(--rv-sev-error) 10%, transparent);
    color: var(--rv-sev-error);
  }
}
</style>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { ElMessageBox } from 'element-plus'
import { useDiagReveal } from '@/composables/useDiagReveal'
import { useWorkspaceStore } from '@/stores/workspace'
import type { DiagDto, IgnoreEntryState, IgnoredDiagnosticDto } from '@/api/backend'
import CompilerRulesPanel from './CompilerRulesPanel.vue'

const store = useWorkspaceStore()

// 条目定位：诊断只有 fragmentId/entityId（无引文），跳转编排见 useDiagReveal
const reveal = useDiagReveal()

type Sev = 'all' | 'error' | 'warning'
const filter = ref<Sev>('all')

// 项目级规则管理入口（按需展开；展开即拉取当前生效状态）
const rulesOpen = ref(false)

const result = computed(() => store.compileResult)
const visible = computed(() => {
    if (!result.value?.ok) return []
    if (filter.value === 'all') return result.value.diagnostics

    return result.value.diagnostics.filter(d => d.severity === filter.value)
})

const sevMeta: Record<string, { label: string; cls: string; icon: string }> = {
    error:   { label: '错误', cls: 'sev-error', icon: 'fa-solid fa-circle-xmark' },
    warning: { label: '警告', cls: 'sev-warning', icon: 'fa-solid fa-triangle-exclamation' },
    hint:    { label: '提示', cls: 'sev-hint', icon: 'fa-solid fa-lightbulb' },
    info:    { label: '信息', cls: 'sev-info', icon: 'fa-solid fa-circle-info' },
}

const stats = computed(() => result.value?.stats)

/** 后端未给出细分状态时按 active 回退（生效中 / 问题已消失） */
function stateOf(e: IgnoredDiagnosticDto): IgnoreEntryState {
    return e.state ?? (e.active ? 'active' : 'missing')
}

/** 例外状态徽标：与后端列表状态同口径（生效 = 当前真的吞着一条诊断） */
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

/** 条目是否带有可定位目标（正文段落 / 实体档案） */
function hasTarget(entity: string | null, fragment: string | null): boolean {
    return Boolean(entity || fragment)
}

/** 忽略这一条（RFC-0005 §6）：要求填写非空原因；取消不做事。
 *  忽略是独立按钮，不触发定位/跳转；匹配与否全部由后端按稳定键裁定。
 *  原因弹窗跨 await：发起时绑定项目，确认时项目已切换则不提交（不写向别的书）。 */
async function askIgnore(d: DiagDto): Promise<void> {
    if (!d.ignorable || store.ignoringBusy) return
    const boundRoot = store.root
    let reason: string
    try {
        const { value } = await ElMessageBox.prompt(
            `忽略后不再报告这一条（规则与其余问题不受影响）：${d.message}`,
            '忽略这条诊断',
            {
                confirmButtonText: '忽略',
                cancelButtonText:  '取消',
                inputPlaceholder:  '必填：为什么可以忽略（例：长线伏笔，末卷统一回收）',
                inputValue:        '',
                inputValidator: (v: string) => (v?.trim() ? true : '请填写忽略原因'),
            },
        )
        reason = value
    }
    catch {

        // 用户取消：什么都不做
        return
    }
    await store.ignoreDiagnostic(d, reason, boundRoot)
}

function fmtTime(ms: number): string {
    const d = new Date(ms)

    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}
</script>

<template>
  <div class="diag-panel">
    <div class="dp-head">
      <div class="dp-filters">
        <button
          class="dp-filter"
          :class="{ 'is-active': filter === 'all' }"
          @click="filter = 'all'"
        >
          全部 <span class="num">{{ result?.diagnostics.length ?? 0 }}</span>
        </button>
        <button
          class="dp-filter"
          :class="{ 'is-active': filter === 'error' }"
          @click="filter = 'error'"
        >
          错误 <span class="num">{{ store.errorCount }}</span>
        </button>
        <button
          class="dp-filter"
          :class="{ 'is-active': filter === 'warning' }"
          @click="filter = 'warning'"
        >
          警告 <span class="num">{{ store.warningCount }}</span>
        </button>
      </div>
      <div class="dp-tools">
        <button
          class="ink-btn ink-btn--sm"
          :class="{ 'is-on': rulesOpen }"
          @click="rulesOpen = !rulesOpen"
        >
          <i class="fa-solid fa-sliders" />
          规则
        </button>
        <button
          class="ink-btn ink-btn--sm"
          :disabled="store.loading"
          @click="store.runCompile()"
        >
          <i class="fa-solid fa-rotate" />
          重查
        </button>
      </div>
    </div>

    <!-- 项目级规则管理（独立组件，按需挂载） -->
    <CompilerRulesPanel v-if="rulesOpen" />

    <!-- 解析失败 -->
    <div
      v-if="result && !result.ok"
      class="dp-fatal"
    >
      <i class="fa-solid fa-circle-xmark" />
      <p>暂时无法完成检查，请检查最近修改的内容</p>
      <pre>{{ result.error }}</pre>
    </div>

    <!-- 通过 -->
    <div
      v-else-if="visible.length === 0"
      class="dp-clean"
    >
      <i class="fa-solid fa-circle-check" />
      <p>很好，没有发现{{ filter === 'error' ? '错误' : filter === 'warning' ? '警告' : '问题' }}</p>
    </div>

    <!-- 列表 -->
    <div
      v-for="(d, i) in visible"
      :key="i"
      class="diag-item"
      :class="sevMeta[d.severity]?.cls"
    >
      <i :class="sevMeta[d.severity]?.icon ?? 'fa-solid fa-circle-info'" />
      <div class="di-main">
        <div class="di-msg">
          {{ d.message }}
        </div>
        <div
          v-if="hasTarget(d.entity, d.fragment) || d.ignorable"
          class="di-meta"
        >
          <!-- 独立小按钮而非整行包裹：给后续行内操作（忽略单条等）留空间 -->
          <button
            v-if="d.fragment"
            class="di-locate"
            title="定位到该正文段落（必要时切换场景，短暂突出整个块）"
            @click="reveal.jumpToFragment(d.fragment)"
          >
            <i class="fa-solid fa-location-arrow" />
            正文段落
          </button>
          <button
            v-if="d.entity"
            class="di-locate"
            title="打开该设定的档案（右栏设定面板）"
            @click="reveal.openEntity(d.entity)"
          >
            <i class="fa-solid fa-user" />
            涉及：{{ store.entityName(d.entity) }}
          </button>

          <!-- 单条忽略：独立按钮，不触发定位；可忽略性由后端判定（Error 永不可忽略） -->
          <button
            v-if="d.ignorable"
            class="di-locate di-ignore"
            title="仅忽略这一条（须填原因，规则与其余问题不受影响），不定位"
            :disabled="store.ignoringBusy"
            @click="askIgnore(d)"
          >
            <i class="fa-solid fa-eye-slash" />
            忽略
          </button>
        </div>
      </div>
    </div>

    <!-- 已按项目要求忽略的非错误问题（RFC-0005 §6）：与规则开关分开，逐条可恢复 -->
    <p
      v-if="store.ignoredCount > 0"
      class="dp-ignored-note"
    >
      另有 {{ store.ignoredCount }} 条非错误问题已按你的要求忽略，未计入上方列表
    </p>

    <!-- 例外表读取失败可见（列表保持旧值，修好后可重查） -->
    <div
      v-if="store.ignoredListError"
      class="dp-ignore-error"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>{{ store.ignoredListError }}</p>
      <button
        class="ink-btn ink-btn--sm"
        @click="store.refreshIgnored()"
      >
        重查
      </button>
    </div>

    <!-- 例外列表：原因审计可见，问题消失的条目标记但不自动清除 -->
    <div
      v-else-if="store.ignoredDiagnostics.length"
      class="dp-ignored"
    >
      <div class="dp-ignored-head">
        <i class="fa-solid fa-eye-slash" />
        <span>已忽略的问题</span>
        <span class="num">{{ store.ignoredDiagnostics.length }}</span>
      </div>
      <div
        v-for="e in store.ignoredDiagnostics"
        :key="e.id"
        class="ig-item"
        :class="{ 'is-gone': !e.active }"
      >
        <div class="ig-main">
          <div class="ig-msg">
            {{ e.evidence }}
          </div>
          <div class="ig-meta">
            <span
              class="ig-badge"
              :class="{ 'is-gone': !e.active, 'is-paused': stateOf(e) === 'escalated' }"
              :title="stateHint(stateOf(e))"
            >{{ stateLabel(stateOf(e)) }}</span>
            <span class="ig-reason">原因：{{ e.reason }}</span>
            <span class="ig-time">{{ fmtTime(e.ignoredAt) }}</span>
          </div>
        </div>
        <!-- e.id 是后端给的记录标识（内容哈希#序号）：同键不同原因的多条记录各不相同，原样回传 -->
        <button
          class="ink-btn ink-btn--sm"
          title="撤销这条例外，问题重新参与检查"
          :disabled="store.ignoringBusy"
          @click="store.restoreIgnoredDiagnostic(e.id)"
        >
          <i class="fa-solid fa-rotate-left" />
          恢复
        </button>
      </div>
    </div>

    <!-- 统计 -->
    <div
      v-if="stats"
      class="dp-stats"
    >
      <div class="stat">
        <span class="num">{{ stats.fragmentCount }}</span>
        <label>段落</label>
      </div>
      <div class="stat">
        <span class="num">{{ stats.entityCount }}</span>
        <label>设定</label>
      </div>
      <div class="stat">
        <span class="num">{{ stats.edgeCount }}</span>
        <label>关系</label>
      </div>
      <div class="stat">
        <span class="num">{{ stats.assertionCount }}</span>
        <label>事实</label>
      </div>
    </div>
  </div>
</template>

<style scoped lang="scss">
.diag-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.dp-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.dp-filters {
  display: flex;
  gap: 4px;
  padding: 3px;
  border-radius: 8px;
  background: var(--surface-2);
}

.dp-tools {
  display: flex;
  gap: 6px;

  .ink-btn.is-on {
    color: var(--ink-accent);
    border-color: color-mix(in srgb, var(--ink-accent) 40%, transparent);
  }
}

.dp-filter {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 24px;
  padding: 0 9px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.2s;

  .num {
    font-size: 10.5px;
    opacity: 0.8;
  }

  &.is-active {
    background: var(--surface-solid);
    color: var(--ink-accent);
    box-shadow: var(--ui-shadow);
  }
}

.dp-fatal {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 16px;
  border-radius: 10px;
  background: color-mix(in srgb, var(--state-danger) 8%, transparent);
  color: var(--state-danger);
  font-size: 12.5px;

  i {
    font-size: 20px;
  }

  pre {
    padding: 8px;
    border-radius: 6px;
    background: var(--surface-2);
    color: var(--ink-sec);
    font-size: 11px;
    line-height: 1.6;
    white-space: pre-wrap;
    word-break: break-all;
    max-height: 160px;
    overflow-y: auto;
  }
}

.dp-clean {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 36px 0;
  color: var(--ink-disabled);
  font-size: 12.5px;

  i {
    font-size: 26px;
    color: var(--state-success);
    opacity: 0.8;
  }
}

.diag-item {
  display: flex;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 10px;
  border: 1px solid var(--divider);
  background: var(--surface-1);

  > i {
    font-size: 13px;
    margin-top: 2px;
  }

  &.sev-error > i {
    color: var(--state-danger);
  }

  &.sev-warning > i {
    color: var(--state-warning);
  }

  &.sev-hint > i,
  &.sev-info > i {
    color: var(--ink-muted);
  }
}

.di-main {
  flex: 1;
  min-width: 0;
}

.di-msg {
  font-size: 12.5px;
  line-height: 1.7;
  color: var(--ink-main);
}

.di-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 4px;
  font-size: 10.5px;
  color: var(--ink-muted);

  .di-code {
    background: var(--surface-2);
    padding: 0 5px;
    border-radius: 4px;
  }
}

// 定位目标：普通行内按钮（原生可 Tab 聚焦 / Enter 触发），悬停轻浮起
.di-locate {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border: 1px solid var(--divider);
  border-radius: 8px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 10.5px;
  cursor: pointer;
  transition: all 0.15s;

  i {
    font-size: 9px;
  }

  &:hover,
  &:focus-visible {
    color: var(--ink-accent);
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
    outline: none;
  }
}

.dp-stats {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  gap: 8px;
  margin-top: 4px;
  padding-top: 12px;
  border-top: 1px solid var(--divider);
}

// 已忽略计数提示（与过滤器计数分开：被吞的问题不进上方列表）
.dp-ignored-note {
  font-size: 11px;
  line-height: 1.6;
  color: var(--ink-muted);
}

.dp-ignore-error {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--state-warning) 10%, transparent);
  color: var(--state-warning);
  font-size: 12px;
  line-height: 1.6;

  i {
    margin-top: 3px;
    font-size: 13px;
  }

  p {
    flex: 1;
    min-width: 0;
    word-break: break-all;
  }
}

.dp-ignored {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.dp-ignored-head {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--ink-muted);

  i {
    font-size: 11px;
  }

  .num {
    padding: 0 6px;
    border-radius: 8px;
    background: var(--surface-2);
    font-size: 10.5px;
  }
}

.ig-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px dashed var(--divider);
  background: var(--surface-1);

  &.is-gone {
    opacity: 0.62;
  }
}

.ig-main {
  flex: 1;
  min-width: 0;
}

.ig-msg {
  font-size: 11.5px;
  line-height: 1.6;
  color: var(--ink-sec);
  word-break: break-all;
}

.ig-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 3px;
  font-size: 10.5px;
  color: var(--ink-muted);

  .ig-reason {
    color: var(--ink-main);
  }
}

.ig-badge {
  padding: 0 6px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--ink-accent) 12%, transparent);
  color: var(--ink-accent);

  &.is-gone {
    background: var(--surface-2);
    color: var(--ink-disabled);
  }

  &.is-paused {
    background: color-mix(in srgb, var(--state-error) 10%, transparent);
    color: var(--state-error);
  }
}

// 忽略按钮：与定位按钮同款样式，但语义是“收起这一条”
.di-ignore:hover,
.di-ignore:focus-visible {
  color: var(--state-warning);
  border-color: var(--state-warning);
  background: color-mix(in srgb, var(--state-warning) 8%, transparent);
}


.stat {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 3px;

  span {
    font-size: 17px;
    color: var(--ink-main);
  }

  label {
    font-size: 10.5px;
    color: var(--ink-muted);
    letter-spacing: 0.1em;
  }
}
</style>

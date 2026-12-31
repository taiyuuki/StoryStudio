<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import FragmentHistoryDialog from './FragmentHistoryDialog.vue'
import type { FragmentDto } from '@/api/backend'
import { api } from '@/api/backend'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import { EditorView, useCodeMirror } from '@/composables/useCodeMirror'
import { useAiCheck } from '@/composables/useAiCheck'
import { revealQuote, useFragmentReveal } from '@/composables/useFragmentReveal'

const props = defineProps<{
    fragment: FragmentDto
    index:    number
    total:    number
}>()

const store = useWorkspaceStore()
const ui = useUiStore()

// 正文独立于场景镜像，草稿随输入交给 store 管理，切回时取回最新版本
const doc = ref(store.draftFor(props.fragment.id)?.local ?? props.fragment.text)

// 全书替换 / 撤销批量落盘后的外部重置代数：代数一变，外部文本重置撤销栈，
// Ctrl/Cmd+Z 不会把替换前的正文写回去（妙笔改写等代数不变的外部写入不受影响）
const externalReset = computed(() => store.externalEpochOf(props.fragment.id))

const { container, view, create } = useCodeMirror({
    doc,
    externalReset,
    onChange: text => {
        doc.value = text
        store.editFragment(props.fragment.id, text)
    },
    onCompositionStart: () => {
        const finish = store.beginComposition(props.fragment.id, doc.value)

        return text => {
            if (text !== undefined) doc.value = text
            finish(text)
        }
    },
    placeholder: '落笔…',
    aiComplete:  {

        // 幽灵补全：输入停顿后预测下文，Tab 采纳 / Esc 关闭
        enabled: () => ui.aiGhost,
        fetch:   (before, after, onDelta) =>
            api
                .aiCompleteFragment(store.root, props.fragment.id, before, after, onDelta)
                .then(r => r.text),
        onCancel: () => void api.aiCompleteCancel(),
    },
})

// 审校报告/锚定待审的精确定位：命中本段时滚动到引文处并高亮
const { pending: revealPending } = useFragmentReveal()
watch(revealPending, req => {
    if (!req || req.fragmentId !== props.fragment.id) return

    // 一致性诊断（无引文）：不进编辑器做匹配，滚动到本块并短暂突出整个块
    if (req.quote === null) {
        flashBlock()

        return
    }
    const v = view.value
    if (!v) return
    if (!revealQuote(v, req.quote, req.occurrence, req.range)) {

        // 引文已改写匹配不上：退回段首定位
        v.dispatch({ selection: { anchor: 0 }, effects: EditorView.scrollIntoView(0, { y: 'center' }) })
    }
})

// ── 整块聚焦（诊断定位）：滚动居中 + 边框呼吸约 2.4s ──────────
const blockEl = ref<HTMLElement | null>(null)
const blockFlash = ref(false)
let blockFlashTimer: ReturnType<typeof setTimeout> | null = null

function flashBlock() {
    if (blockFlashTimer) clearTimeout(blockFlashTimer)
    blockFlash.value = true
    blockEl.value?.scrollIntoView({ block: 'center', behavior: 'smooth' })
    blockFlashTimer = setTimeout(() => {
        blockFlash.value = false
        blockFlashTimer = null
    }, 2400)
}

onBeforeUnmount(() => {
    if (blockFlashTimer) clearTimeout(blockFlashTimer)
})

onMounted(() => {
    if (container.value) create(container.value)
})

// 时间线 / 伏笔看板 / 全书审稿等覆盖视图关闭后主动重测一次：覆盖期间 CodeMirror
// 未被销毁，但重新可见后让编辑器核对一次布局（高度 / 滚动），避免绘制错位。
// 盯合并值而不是各开开关：时间线关了看板还开着，说明仍被覆盖，不必重测
watch(() => ui.timelineOpen || ui.boardOpen || ui.reviewOpen, async open => {
    if (open) return
    await nextTick()
    view.value?.requestMeasure()
})

// 外部数据变化（切场景回来 / AI 生成后 / 版本恢复后）→ 同步进编辑器
watch(
    () => props.fragment.text,
    next => {
        if (!store.draftFor(props.fragment.id) && next !== doc.value) doc.value = next
    },
)

// 冲突解决后草稿消失而正文恰好没变（如磁盘又改回原样）：仍以片段正文为准
watch(
    () => store.draftFor(props.fragment.id),
    d => {
        if (!d && props.fragment.text !== doc.value) doc.value = props.fragment.text
    },
    { flush: 'post' },
)

const saveState = computed(() => store.fragmentSave[props.fragment.id] ?? 'saved')
const saveLabel = computed(() => {
    switch (saveState.value) {
        case 'conflict':
            return '冲突，已暂停保存 · 点击处理'
        case 'dirty':
            return '未保存'
        case 'saving':
            return '保存中'
        case 'error':
            return '保存失败，点击重试'
        default:
            return '已保存'
    }
})

const anchors = computed(() =>
    (props.fragment.anchors ?? []).map(a => ({
        entity: a.entity,
        name:   store.entityName(a.entity),
        role:   a.role,
    })))

// ── 锚点手动编辑（对齐 AI 的 set/remove_fragment_anchor 工具）──

const ROLE_OPTIONS = [
    { value: 'appears', label: '出场' },
    { value: 'mentioned', label: '提及' },
    { value: 'referenced', label: '指代' },
] as const

const KIND_LABELS: Record<string, string> = {
    character:    '角色',
    location:     '地点',
    item:         '道具',
    organization: '组织',
}

function roleLabel(role: string): string {
    return ROLE_OPTIONS.find(o => o.value === role)?.label ?? role
}

/** 展开中的编辑/添加表单：编辑时为实体 ID，添加时 adding 为真 */
const editingEntity = ref<string | null>(null)
const adding = ref(false)
const addEntityId = ref('')
const addRole = ref<string>('appears')
const anchorBusy = ref(false)

const editingAnchor = computed(() =>
    (props.fragment.anchors ?? []).find(a => a.entity === editingEntity.value))

/** 可锚实体 = 全部实体 − 已锚定的（避免重复添加，role 更新走编辑行） */
const addableEntities = computed(() => {
    const anchored = new Set((props.fragment.anchors ?? []).map(a => a.entity))

    return (store.ws?.entities ?? []).filter(e => !anchored.has(e.id))
})

function openEdit(entity: string) {
    editingEntity.value = entity
    adding.value = false
}

function startAdd() {
    adding.value = true
    editingEntity.value = null
    addEntityId.value = ''
    addRole.value = 'appears'
}

function closeAnchorForm() {
    editingEntity.value = null
    adding.value = false
}

async function setAnchorRole(entity: string, role: string) {
    if (anchorBusy.value) return
    anchorBusy.value = true
    try {
        await store.setFragmentAnchor(props.fragment.id, entity, role)
    }
    finally {
        anchorBusy.value = false
    }
}

async function addAnchor() {
    if (!addEntityId.value || anchorBusy.value) return
    anchorBusy.value = true
    try {
        await store.setFragmentAnchor(props.fragment.id, addEntityId.value, addRole.value)

        // 表单保持展开，便于连续锚定多个实体
        addEntityId.value = ''
    }
    finally {
        anchorBusy.value = false
    }
}

async function removeAnchor(entity: string) {
    if (anchorBusy.value) return
    anchorBusy.value = true
    try {
        await store.removeFragmentAnchor(props.fragment.id, entity)
        closeAnchorForm()
    }
    finally {
        anchorBusy.value = false
    }
}

// AI 锚定本段：先冲刷未落盘编辑（理解锚定读磁盘内容），再按新正文补锚
const aiAnchoring = ref(false)

async function anchorFragment() {
    if (aiAnchoring.value) return
    aiAnchoring.value = true
    try {
        if (!await store.saveFragment(props.fragment.id, doc.value)) return
        await store.aiAnchorFragment(props.fragment.id)
    }
    finally {
        aiAnchoring.value = false
    }
}

const historyOpen = ref(false)

// AI 审校本段：先冲刷未落盘编辑（检测读磁盘），结果填入妙笔改进
const { run: runAiCheck } = useAiCheck()

async function checkFragment() {
    if (!await store.saveFragment(props.fragment.id, doc.value)) return
    const head = doc.value.trim().slice(0, 10)
    void runAiCheck('fragment', props.fragment.id, `片段 ${head ? `「${head}…」` : props.fragment.id}`)
}

async function insertAfter() {
    await store.insertFragment(props.fragment.id)
}

async function moveUp() {
    await store.moveFragment(props.fragment.id, -1)
}

async function moveDown() {
    await store.moveFragment(props.fragment.id, 1)
}
</script>

<template>
  <!-- id 供审校报告「跳到该片段」定位滚动 -->
  <article
    :id="`frag-${fragment.id}`"
    ref="blockEl"
    class="frag-block"
    :class="{ 'is-dirty': saveState === 'dirty', 'is-block-focus': blockFlash }"
  >
    <div
      class="frag-gutter"
      :class="{ 'is-visible': false }"
    >
      <span class="frag-no num">{{ String(index + 1).padStart(2, '0') }}</span>
      <div class="gutter-actions">
        <button
          :disabled="index === 0"
          title="上移"
          @click="moveUp"
        >
          <i class="fa-solid fa-arrow-up" />
        </button>
        <button
          :disabled="index === total - 1"
          title="下移"
          @click="moveDown"
        >
          <i class="fa-solid fa-arrow-down" />
        </button>
        <button
          title="在此后插入段落"
          @click="insertAfter"
        >
          <i class="fa-solid fa-plus" />
        </button>
        <button
          title="历史版本"
          @click="historyOpen = true"
        >
          <i class="fa-solid fa-clock-rotate-left" />
        </button>
        <button
          title="AI 锚定本段（按当前正文自动补锚，保留手动锚点）"
          :disabled="aiAnchoring"
          @click="anchorFragment"
        >
          <i
            class="fa-solid fa-anchor"
            :class="{ 'fa-spin': aiAnchoring }"
          />
        </button>
        <button
          title="AI 审校本段（结果送妙笔改进）"
          @click="checkFragment"
        >
          <i class="fa-solid fa-magnifying-glass" />
        </button>
        <button
          class="danger"
          title="删除段落"
          @click="store.removeFragment(fragment.id)"
        >
          <i class="fa-regular fa-trash-can" />
        </button>
      </div>
    </div>

    <div
      ref="container"
      class="frag-editor"
    />

    <div
      v-if="anchors.length"
      class="frag-anchors"
    >
      <button
        v-for="a in anchors"
        :key="a.entity"
        class="anchor-chip"
        :class="{ 'is-editing': editingEntity === a.entity }"
        :title="`${a.name} · ${roleLabel(a.role)}（点击编辑锚点）`"
        @click="openEdit(a.entity)"
      >
        <i class="fa-solid fa-link" />
        {{ a.name }}
        <span class="anchor-role">{{ roleLabel(a.role) }}</span>
      </button>
    </div>

    <!-- 锚点编辑 / 添加（改稿后手动对齐出场记录） -->
    <div
      v-if="editingAnchor || adding"
      class="anchor-form"
    >
      <template v-if="editingAnchor">
        <span class="anchor-form-title">
          <i class="fa-solid fa-link" />
          {{ store.entityName(editingAnchor.entity) }}
        </span>
        <div class="anchor-roles">
          <button
            v-for="r in ROLE_OPTIONS"
            :key="r.value"
            :class="{ 'is-active': editingAnchor.role === r.value }"
            :disabled="anchorBusy"
            @click="setAnchorRole(editingAnchor.entity, r.value)"
          >
            {{ r.label }}
          </button>
        </div>
        <button
          class="ink-btn ink-btn--sm anchor-remove"
          :disabled="anchorBusy"
          @click="removeAnchor(editingAnchor.entity)"
        >
          <i class="fa-regular fa-trash-can" /> 移除锚点
        </button>
        <button
          class="ink-btn ink-btn--sm"
          @click="closeAnchorForm"
        >
          收起
        </button>
      </template>
      <template v-else>
        <ElSelect
          v-model="addEntityId"
          filterable
          placeholder="选择实体（角色 / 地点 / 道具 / 组织）"
          size="small"
          class="anchor-select"
        >
          <ElOption
            v-for="e in addableEntities"
            :key="e.id"
            :label="`${e.displayName}（${KIND_LABELS[e.kind] ?? e.kind}）`"
            :value="e.id"
          />
        </ElSelect>
        <div class="anchor-roles">
          <button
            v-for="r in ROLE_OPTIONS"
            :key="r.value"
            :class="{ 'is-active': addRole === r.value }"
            @click="addRole = r.value"
          >
            {{ r.label }}
          </button>
        </div>
        <button
          class="ink-btn ink-btn--sm ink-btn--primary"
          :disabled="!addEntityId || anchorBusy"
          @click="addAnchor"
        >
          锚定
        </button>
        <button
          class="ink-btn ink-btn--sm"
          @click="closeAnchorForm"
        >
          收起
        </button>
      </template>
    </div>

    <div class="frag-foot">
      <button
        class="frag-anchor-add"
        title="手动锚定实体出场"
        @click="startAdd"
      >
        <i class="fa-solid fa-plus" /> 锚点
      </button>
      <span
        class="frag-save"
        :class="`state-${saveState}`"
        :title="saveState === 'error' ? '点击重试保存' : saveState === 'conflict' ? '打开冲突对话框' : undefined"
        :role="saveState === 'error' || saveState === 'conflict' ? 'button' : undefined"
        :tabindex="saveState === 'error' || saveState === 'conflict' ? 0 : undefined"
        @click="saveState === 'error' ? store.retrySave(fragment.id, doc) : saveState === 'conflict' && store.openConflict(fragment.id)"
      >
        <i
          class="fa-solid"
          :class="{
            'fa-circle-check': saveState === 'saved',
            'fa-circle-notch fa-spin': saveState === 'saving',
            'fa-circle-exclamation': saveState === 'error' || saveState === 'conflict',
            'fa-circle': saveState === 'dirty',
          }"
        />
        {{ saveLabel }}
      </span>
      <span class="num frag-words">{{ fragment.wordCount.toLocaleString() }} 字</span>
    </div>

    <FragmentHistoryDialog
      v-model="historyOpen"
      :fragment-id="fragment.id"
    />
  </article>
</template>

<style scoped lang="scss">
.frag-block {
  position: relative;
  padding: 10px 8px 6px 40px;
  border-radius: 10px;
  transition: background 0.2s;

  &:hover {
    background: color-mix(in srgb, var(--surface-2) 55%, transparent);

    .frag-gutter .gutter-actions {
      opacity: 1;
    }
  }
}

// 整块聚焦（一致性诊断定位）：柔和底色 + 侧标线，短暂呼吸后消退
.frag-block.is-block-focus {
  background: var(--ink-accent-soft);
  box-shadow: inset 2px 0 0 var(--ink-accent);
}

// ── 左侧装订线 ──────────────────────────────────────────
.frag-gutter {
  position: absolute;
  left: 0;
  top: 14px;
  width: 34px;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
}

.frag-no {
  font-size: 11px;
  color: var(--ink-disabled);
}

.gutter-actions {
  opacity: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
  transition: opacity 0.2s;

  button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    border: none;
    border-radius: 6px;
    background: transparent;
    color: var(--ink-muted);
    font-size: 11px;
    cursor: pointer;
    transition: all 0.15s;

    &:hover:not(:disabled) {
      background: var(--divider);
      color: var(--ink-main);
    }

    &:disabled {
      opacity: 0.3;
      cursor: default;
    }

    &.danger:hover {
      background: var(--state-danger);
      color: #fff;
    }
  }
}

.frag-editor {
  min-height: 60px;
  cursor: text;
}

.frag-editor :deep(.cm-editor) {
  background: transparent;
}

.frag-editor :deep(.cm-editor.cm-focused) {
  outline: none;
}

.frag-editor :deep(.cm-scroller) {
  overflow: hidden;
}

// 审校报告/锚定待审定位的命中高亮：亮起 → 保持 → 渐隐（周期与清除定时同步）
.frag-editor :deep(.cm-hit-flash) {
  border-radius: 3px;
  animation: hit-flash-cycle 2.4s ease-out;
}

// 同引文的其余匹配：淡色底纹，随 flash 一并被 clearHit 清除
.frag-editor :deep(.cm-hit-dim) {
  border-radius: 3px;
  background: color-mix(in srgb, var(--state-warning) 12%, transparent);
}

@keyframes hit-flash-cycle {
  0% {
    background: color-mix(in srgb, var(--state-danger) 45%, transparent);
  }
  12%,
  70% {
    background: color-mix(in srgb, var(--state-warning) 30%, transparent);
  }
  100% {
    background: transparent;
  }
}

.frag-anchors {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding: 2px 4px 4px;
}

.anchor-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border: 1px solid transparent;
  border-radius: 4px;
  background: var(--ink-accent-soft);
  color: var(--ink-accent);
  font-size: 11px;
  font-family: inherit;
  cursor: pointer;
  transition: border-color 0.15s;

  i {
    font-size: 9px;
  }

  &:hover,
  &.is-editing {
    border-color: var(--ink-accent);
  }
}

.anchor-role {
  font-size: 10px;
  opacity: 0.72;
}

// ── 锚点编辑 / 添加表单 ─────────────────────────────────
.anchor-form {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin: 2px 4px 6px;
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px dashed var(--ui-border);
  background: var(--ink-accent-soft);
  font-size: 12px;
}

.anchor-form-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--ink-accent);
  font-weight: 600;

  i {
    font-size: 10px;
  }
}

.anchor-roles {
  display: inline-flex;
  border: 1px solid var(--ui-border);
  border-radius: 7px;
  overflow: hidden;

  button {
    padding: 4px 10px;
    border: none;
    background: var(--input-bg);
    color: var(--ink-muted);
    font-size: 12px;
    font-family: inherit;
    cursor: pointer;
    transition: all 0.15s;

    & + button {
      border-left: 1px solid var(--ui-border);
    }

    &:hover:not(:disabled) {
      color: var(--ink-main);
    }

    &.is-active {
      background: var(--ink-accent);
      color: #fff;
    }

    &:disabled {
      opacity: 0.5;
      cursor: not-allowed;
    }
  }
}

.anchor-select {
  width: 230px;
}

.anchor-remove {
  color: var(--state-danger);

  &:hover:not(:disabled) {
    border-color: var(--state-danger);
  }
}

.frag-anchor-add {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-right: auto;
  padding: 2px 6px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--ink-disabled);
  font-size: 11px;
  font-family: inherit;
  cursor: pointer;
  opacity: 0;
  transition: all 0.2s;

  .frag-block:hover & {
    opacity: 1;
  }

  &:hover {
    background: var(--divider);
    color: var(--ink-main);
  }
}

.frag-foot {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 12px;
  padding: 2px 6px 4px;
  font-size: 11px;
  color: var(--ink-disabled);
}

.frag-save {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  transition: color 0.2s;

  &.state-conflict {
    color: var(--state-danger);
    cursor: pointer;
  }
  &.state-error {
    color: var(--state-danger);
    cursor: pointer;
  }
  &.state-saved {
    color: var(--state-success);
    opacity: 0.7;
  }
}
</style>

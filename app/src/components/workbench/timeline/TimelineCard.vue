<script setup lang="ts">
import { computed } from 'vue'
import SceneMetaForm from '../SceneMetaForm.vue'
import { gapLabel, sharedTimeLabel } from '@/stores/timeline'
import type { DiagDto, TimeStepDto, TimelineSceneDto } from '@/api/backend'

// 时间线事件卡片 — 纯展示组件：数据与解析结果全部来自 props，
// 默认简洁（选中即展开），「进入正文」与忽略等动作交给上层编排。
const props = defineProps<{
    scene: TimelineSceneDto

    /** 阅读顺序下的时间步（故事顺序为 null） */
    step:         TimeStepDto | null
    chapterTitle: string
    chapterNo:    number
    issues:       DiagDto[]
    expanded:     boolean
    editing:      boolean
    selected:     boolean

    /** 漫游 tabindex：选中卡或首卡为 0，其余 -1 */
    tabindexValue: number

    /** 时间线实体表解析（名称 / 类型） */
    entityName: (id: string) => string
    entityKind: (id: string) => string

    /** 本书纪元表（时间快捷编辑的历法提示；由上层传入） */
    eras: string[]
}>()

const emit = defineEmits<{
    'toggle':    []
    'enter':     []
    'ignore':    [d: DiagDto]
    'open-diag': []
}>()

// 级别词与图标沿用诊断面板（sevMeta），时间线与右栏结论同一种语言
const sevMeta: Record<string, { label: string; cls: string; icon: string }> = {
    error:   { label: '错误', cls: 'sev-error', icon: 'fa-solid fa-circle-xmark' },
    warning: { label: '警告', cls: 'sev-warning', icon: 'fa-solid fa-triangle-exclamation' },
    hint:    { label: '提示', cls: 'sev-hint', icon: 'fa-solid fa-lightbulb' },
    info:    { label: '信息', cls: 'sev-info', icon: 'fa-solid fa-circle-info' },
}

/** 诊断码 → 短标签；未知的时间相关码显示 code 本身 */
const CODE_LABELS: Record<string, string> = {
    scene_time_regression:   '时间回退，请核对',
    time_anchor_mismatch:    '时间锚不一致',
    time_gap_mismatch:       '间隔与时间线脱节',
    dead_character_revived:  '角色死后出场',
    age_inconsistency:       '年龄矛盾',
    validity_window_illegal: '有效期倒置',
}

function codeLabel(code: string): string {
    return CODE_LABELS[code] ?? code
}

const povName = computed(() => props.scene.pov ? props.entityName(props.scene.pov) : '')

/** 确认出场的角色与地点分开列（appears 含各类实体） */
const appearChars = computed(() =>
    props.scene.appears.filter(id => props.entityKind(id) === 'character').map(id => props.entityName(id)))
const appearLocs = computed(() =>
    props.scene.appears.filter(id => props.entityKind(id) === 'location').map(id => props.entityName(id)))
const appearOthers = computed(() =>
    props.scene.appears
        .filter(id => props.entityKind(id) !== 'character' && props.entityKind(id) !== 'location')
        .map(id => props.entityName(id)))
const mentionedNames = computed(() => props.scene.mentioned.map(id => props.entityName(id)))

const title = computed(() => props.scene.title?.trim() || '未命名场景')

/** 时间标注状态：unset / gapOnly 都视为「未设置时间」（后者只剩间隔可看） */
const timeUnset = computed(() => props.scene.time.kind === 'unset' || props.scene.time.kind === 'gapOnly')
const timeLabel = computed(() => props.scene.time.label)

/** 无法定位的文案（整句算好再渲染，避免插值拆成多个文本节点） */
const fuzzyText = computed(() =>
    props.scene.time.kind === 'fuzzy'
        ? `时间无法定位${timeLabel.value ? ` · ${timeLabel.value}` : ''}`
        : '')

/** 阅读顺序的时间步文案：图标 + 文字（不靠颜色传达）；大跨度追加字样。
 *  间隔只能确定下限（有一端只到月 / 年）时说「至少」；同一级上的两个时间按精度说
 *  同一时间 / 同月 / 同年；范围重叠、先后未定的照实说 */
const stepInfo = computed(() => {
    const s = props.step
    if (!s) return null
    const large = s.large ? ' · 大跨度' : ''
    const span = gapLabel(s.days ?? 0, s.exact)
    switch (s.kind) {
        case 'first':
            return { icon: 'fa-solid fa-flag', text: '时间起点' }
        case 'forward':
            return { icon: 'fa-solid fa-arrow-trend-up', text: `时间推进 · ${span}${large}` }
        case 'backward':
            return s.narrative
                ? { icon: 'fa-solid fa-rotate-left', text: `时间回退 · 倒叙 / 插叙${large}` }
                : { icon: 'fa-solid fa-rotate-left', text: `时间回退 · ${span}${large}` }
        case 'same':
            return { icon: 'fa-solid fa-equals', text: sharedTimeLabel(s.precision) }
        case 'undetermined':
            return { icon: 'fa-solid fa-code-branch', text: `${sharedTimeLabel(s.precision)} · 先后未定` }
        default:
            return { icon: 'fa-solid fa-circle-question', text: '时间未知' }
    }
})

const KIND_LABELS: Record<string, string> = {
    numeric: '数值年月日',
    label:   '历法标签',
    fuzzy:   '有标注，历法解析不了',
    gapOnly: '只标了间隔',
    unset:   '未设置',
}

/** 作者原值是否全部为空（空则不构建时间编辑目标） */
const hasRawTime = computed(() =>
    props.scene.time.year != null
    || props.scene.time.month != null
    || props.scene.time.day != null
    || !!props.scene.time.anchor
    || !!props.scene.time.gap)

/** 作者填的年月日（渐进显示：1023 年 / 1023 年 9 月 / 1023 年 9 月 15 日） */
const rawYmd = computed(() => {
    const t = props.scene.time
    if (t.year == null) return ''
    let s = `${t.year} 年`
    if (t.month != null) {
        s += ` ${t.month} 月`
        if (t.day != null) s += ` ${t.day} 日`
    }

    return s
})

const formTarget = computed(() => ({
    id:        props.scene.id,
    title:     props.scene.title,
    pov:       props.scene.pov,
    mood:      props.scene.mood,
    function:  props.scene.function,
    summary:   props.scene.summary,
    storyTime: hasRawTime.value
        ? {
            year:   props.scene.time.year,
            month:  props.scene.time.month,
            day:    props.scene.time.day,
            anchor: props.scene.time.anchor,
            gap:    props.scene.time.gap,
        }
        : null,
}))

/** 事件是否发生在展开后的详情区或卡片内的交互控件上（名单、问题、设定表单）。
 *  这些点击 / 按键各归其主：若冒泡到根节点被当成「收起」或「进入正文」，
 *  作者刚点进输入框卡片就关上了，在表单里按回车 / 双击选词也会被劫持 */
function insideDetail(e: Event): boolean {
    const target = e.target as HTMLElement | null

    return !!target?.closest('.tl-card-body, button, a, input, textarea, select')
}

function onCardClick(e: MouseEvent): void {
    if (insideDetail(e)) return
    emit('toggle')
}

function onCardDblclick(e: MouseEvent): void {
    if (insideDetail(e)) return
    emit('enter')
}

function onToggleKey(e: KeyboardEvent): void {
    if (insideDetail(e)) return
    e.preventDefault()
    emit('toggle')
}
</script>

<template>
  <article
    class="tl-card"
    :class="{ 'is-selected': selected, 'is-editing': editing }"
    role="button"
    :tabindex="tabindexValue"
    :aria-expanded="expanded"
    :aria-current="editing ? 'true' : undefined"
    :data-scene-id="scene.id"
    @click="onCardClick"
    @dblclick.stop="onCardDblclick"
    @keydown.enter="onToggleKey"
    @keydown.space="onToggleKey"
  >
    <div class="tl-card-head">
      <span class="tl-card-chapter">第{{ chapterNo }}章 · </span>
      <span class="tl-card-title">{{ title }}</span>

      <!-- 正在编辑：朱印式小标记（图标 + 文字 + aria-current） -->
      <span
        v-if="editing"
        class="tl-editing seal-font"
      ><i class="fa-solid fa-pen-nib" />正在编辑</span>
    </div>

    <!-- 阅读顺序：时间标签与时间步 -->
    <div
      v-if="step"
      class="tl-card-time"
    >
      <span
        v-if="timeLabel"
        class="tl-time-label"
      ><i class="fa-solid fa-hourglass-half" />{{ timeLabel }}</span>
      <span
        v-if="timeUnset"
        class="tl-time-unset"
      >时间未设置</span>
      <span
        v-else-if="fuzzyText"
        class="tl-time-fuzzy"
      >{{ fuzzyText }}</span>
      <span
        v-if="stepInfo"
        class="tl-step"
        :class="{ 'is-narrative': step.narrative, 'is-large': step.large }"
      ><i :class="stepInfo.icon" />{{ stepInfo.text }}</span>
    </div>

    <!-- 故事顺序：未设置 / 无法定位的轻提示与「设置时间」入口 -->
    <div
      v-if="!step && timeUnset"
      class="tl-card-time"
    >
      <span class="tl-time-unset">时间未设置</span>
      <button
        class="tl-mini-btn"
        title="展开卡片，在时间详情里设置故事时间"
        @click.stop="emit('toggle')"
      >
        设置时间
      </button>
    </div>
    <div
      v-else-if="!step && fuzzyText"
      class="tl-card-time"
    >
      <span class="tl-time-fuzzy">{{ fuzzyText }}</span>
    </div>

    <!-- 折叠态第二行：只显示有数据的项 -->
    <div
      v-if="!expanded"
      class="tl-card-meta"
    >
      <span
        v-if="povName"
        class="tm-item"
      ><i class="fa-solid fa-eye" />POV {{ povName }}</span>
      <span
        v-if="appearChars.length"
        class="tm-item"
      ><i class="fa-solid fa-user" />出场 {{ appearChars.join('、') }}</span>
      <span
        v-if="appearLocs.length"
        class="tm-item"
      ><i class="fa-solid fa-location-dot" />地点 {{ appearLocs.join('、') }}</span>
      <span
        v-if="mentionedNames.length"
        class="tm-item tm-weak"
      ><i class="fa-solid fa-comment-dots" />提及 {{ mentionedNames.join('、') }}</span>
      <span
        v-if="scene.mood"
        class="tm-item"
      ><i class="fa-solid fa-mug-hot" />{{ scene.mood }}</span>
      <span
        v-if="scene.function"
        class="tm-item"
      ><i class="fa-solid fa-pen-nib" />{{ scene.function }}</span>
    </div>

    <!-- 折叠态摘要：最多两行 -->
    <p
      v-if="!expanded && scene.summary"
      class="tl-card-summary"
    >
      {{ scene.summary }}
    </p>

    <!-- 时间问题 chips：级别词 + 短标签 -->
    <div
      v-if="issues.length"
      class="tl-card-issues"
    >
      <span
        v-for="(d, i) in issues"
        :key="i"
        class="tl-issue-chip"
        :class="sevMeta[d.severity]?.cls"
      >
        <i :class="sevMeta[d.severity]?.icon ?? 'fa-solid fa-circle-info'" />{{ sevMeta[d.severity]?.label ?? d.severity }} · {{ codeLabel(d.code) }}
      </span>
    </div>

    <!-- 展开态 -->
    <div
      v-if="expanded"
      class="tl-card-body"
    >
      <p
        v-if="scene.summary"
        class="tl-full-summary"
      >
        {{ scene.summary }}
      </p>

      <dl
        v-if="appearChars.length || mentionedNames.length || appearLocs.length || appearOthers.length"
        class="tl-names"
      >
        <div
          v-if="appearChars.length"
          class="tl-names-row"
        >
          <dt><i class="fa-solid fa-user" />出场角色</dt>
          <dd>{{ appearChars.join('、') }}</dd>
        </div>
        <div
          v-if="mentionedNames.length"
          class="tl-names-row"
        >
          <dt><i class="fa-solid fa-comment-dots" />提及</dt>
          <dd>{{ mentionedNames.join('、') }}</dd>
        </div>
        <div
          v-if="appearLocs.length"
          class="tl-names-row"
        >
          <dt><i class="fa-solid fa-location-dot" />地点</dt>
          <dd>{{ appearLocs.join('、') }}</dd>
        </div>
        <div
          v-if="appearOthers.length"
          class="tl-names-row"
        >
          <dt><i class="fa-solid fa-gem" />其他设定</dt>
          <dd>{{ appearOthers.join('、') }}</dd>
        </div>
      </dl>

      <!-- 时间详情：标签、来源种类、作者原始字段 -->
      <dl
        v-if="!timeUnset || scene.time.gap"
        class="tl-time-detail"
      >
        <div
          v-if="timeLabel"
          class="tl-names-row"
        >
          <dt><i class="fa-solid fa-hourglass-half" />时间</dt>
          <dd>{{ timeLabel }}</dd>
        </div>
        <div
          v-if="scene.time.kind !== 'unset'"
          class="tl-names-row"
        >
          <dt>来源</dt>
          <dd>{{ KIND_LABELS[scene.time.kind] ?? scene.time.kind }}</dd>
        </div>
        <div
          v-if="rawYmd"
          class="tl-names-row"
        >
          <dt>年月日</dt>
          <dd>{{ rawYmd }}</dd>
        </div>
        <div
          v-if="scene.time.anchor"
          class="tl-names-row"
        >
          <dt>标签</dt>
          <dd>{{ scene.time.anchor }}</dd>
        </div>
        <div
          v-if="scene.time.gap"
          class="tl-names-row"
        >
          <dt>间隔</dt>
          <dd>{{ scene.time.gap }}</dd>
        </div>
      </dl>

      <!-- 问题列表：完整消息 + 忽略 / 诊断面板 -->
      <div
        v-if="issues.length"
        class="tl-issue-list"
      >
        <div
          v-for="(d, i) in issues"
          :key="i"
          class="tl-issue-item"
          :class="sevMeta[d.severity]?.cls"
        >
          <i :class="sevMeta[d.severity]?.icon ?? 'fa-solid fa-circle-info'" />
          <div class="tl-issue-main">
            <p class="tl-issue-msg">
              {{ d.message }}
            </p>
            <p
              v-if="d.structure && d.structure !== scene.id"
              class="tl-issue-link-note"
            >
              关联问题：证据所在场景
            </p>
            <div class="tl-issue-actions">
              <button
                v-if="d.ignorable"
                class="tl-mini-btn"
                title="仅忽略这一条（须填原因），规则与其余问题不受影响"
                @click.stop="emit('ignore', d)"
              >
                <i class="fa-solid fa-eye-slash" />忽略
              </button>
              <button
                class="tl-mini-btn"
                title="在右侧诊断面板查看与处理"
                @click.stop="emit('open-diag')"
              >
                <i class="fa-solid fa-clipboard-list" />诊断面板
              </button>
            </div>
          </div>
        </div>
      </div>

      <!-- 时间快捷编辑：与编辑器「场景设定」同一份表单 -->
      <SceneMetaForm
        class="tl-card-form"
        :target="formTarget"
        :eras="eras"
      />

      <div class="tl-card-actions">
        <button
          class="ink-btn ink-btn--sm ink-btn--primary"
          title="回到编辑器继续写这一场（双击卡片同效）"
          @click.stop="emit('enter')"
        >
          <i class="fa-solid fa-feather-pointed" />进入正文
        </button>
      </div>
    </div>
  </article>
</template>

<style scoped lang="scss">
.tl-card {
  position: relative;
  padding: 12px 16px;
  border: 1px solid var(--divider);
  border-left: 3px solid var(--divider);
  border-radius: 12px;
  background: var(--editor-paper-bg);
  cursor: pointer;
  transition: border-color 0.2s, box-shadow 0.2s;
  word-break: break-word;
  overflow-wrap: anywhere;

  &:hover {
    border-color: var(--ui-border-hover);
  }

  // 选中态：强调色边框 + 左侧色条
  &.is-selected {
    border-color: var(--ink-accent);
    border-left-color: var(--ink-accent);
    box-shadow: var(--ui-shadow);
  }

  &:focus {
    outline: none;
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: 2px;
  }
}

.tl-card-head {
  display: flex;
  align-items: baseline;
  gap: 4px;
  min-width: 0;
}

.tl-card-chapter {
  flex-shrink: 0;
  font-size: 12px;
  color: var(--ink-muted);
}

.tl-card-title {
  min-width: 0;
  font-size: 14.5px;
  font-weight: 600;
  color: var(--ink-main);
}

// 正在编辑：朱印式小标签
.tl-editing {
  flex-shrink: 0;
  margin-left: auto;
  padding: 1px 8px;
  border-radius: 6px;
  background: var(--btn-primary-bg);
  color: var(--btn-primary-color);
  font-size: 10.5px;
  letter-spacing: 0.15em;
  white-space: nowrap;

  i {
    font-size: 9px;
    margin-right: 4px;
  }
}

.tl-card-time {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 12px;
  margin-top: 6px;
  font-size: 11.5px;
  color: var(--ink-muted);
}

.tl-time-label {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--ink-accent);

  i {
    font-size: 9px;
  }
}

.tl-time-unset {
  padding: 1px 7px;
  border-radius: 5px;
  background: var(--surface-2);
  color: var(--ink-disabled);
}

.tl-time-fuzzy {
  padding: 1px 7px;
  border-radius: 5px;
  background: var(--surface-2);
  color: var(--ink-muted);
}

.tl-step {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--ink-sec);

  i {
    font-size: 10px;
  }

  &.is-narrative {
    color: var(--ink-accent);
  }
}

// 折叠态第二行
.tl-card-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 14px;
  margin-top: 7px;
  font-size: 12px;
  color: var(--ink-sec);
}

.tm-item {
  display: inline-flex;
  align-items: baseline;
  gap: 5px;
  min-width: 0;

  i {
    font-size: 10px;
    color: var(--ink-muted);
    transform: translateY(0.5px);
  }
}

// 提及是弱化信息
.tm-weak {
  color: var(--ink-muted);
}

.tl-card-summary {
  margin-top: 7px;
  font-size: 12px;
  line-height: 1.7;
  color: var(--ink-muted);
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  overflow: hidden;
}

// 问题 chips
.tl-card-issues {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
}

.tl-issue-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 1px 8px;
  border-radius: 6px;
  background: var(--surface-2);
  font-size: 11px;
  color: var(--ink-sec);

  i {
    font-size: 10px;
  }

  &.sev-error {
    color: var(--state-danger);
  }

  &.sev-warning {
    color: var(--state-warning);
  }
}

// ── 展开态 ──────────────────────────────────────────────
.tl-card-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px dashed var(--divider);
  cursor: default;
}

.tl-full-summary {
  font-size: 13px;
  line-height: 1.9;
  color: var(--ink-sec);
  margin: 0;
}

.tl-names,
.tl-time-detail {
  display: flex;
  flex-direction: column;
  gap: 7px;
  margin: 0;
}

.tl-names-row {
  display: flex;
  gap: 12px;
  font-size: 12.5px;
  line-height: 1.7;

  dt {
    flex-shrink: 0;
    width: 76px;
    color: var(--ink-muted);
    font-weight: normal;

    i {
      font-size: 10px;
      margin-right: 5px;
    }
  }

  dd {
    flex: 1;
    min-width: 0;
    margin: 0;
    color: var(--ink-main);
  }
}

.tl-issue-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.tl-issue-item {
  display: flex;
  gap: 9px;
  padding: 9px 11px;
  border: 1px solid var(--divider);
  border-radius: 10px;
  background: var(--surface-1);

  > i {
    margin-top: 3px;
    font-size: 12px;
    color: var(--ink-muted);
  }

  &.sev-error > i {
    color: var(--state-danger);
  }

  &.sev-warning > i {
    color: var(--state-warning);
  }
}

.tl-issue-main {
  flex: 1;
  min-width: 0;
}

.tl-issue-msg {
  margin: 0;
  font-size: 12px;
  line-height: 1.7;
  color: var(--ink-main);
}

.tl-issue-link-note {
  margin: 3px 0 0;
  font-size: 11px;
  color: var(--ink-muted);
}

.tl-issue-actions {
  display: flex;
  gap: 8px;
  margin-top: 6px;
}

// 卡片内小按钮（原生 button，可 Tab / Enter）
.tl-mini-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 9px;
  border: 1px solid var(--divider);
  border-radius: 8px;
  background: transparent;
  color: var(--ink-muted);
  font-family: inherit;
  font-size: 11px;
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

.tl-card-form {
  padding: 12px;
  border: 1px solid var(--divider);
  border-radius: 10px;
  background: var(--surface-1);
}

.tl-card-actions {
  display: flex;
  justify-content: flex-end;
}
</style>

<script setup lang="ts">
import { reactive, watch } from 'vue'
import { useWorkspaceStore } from '@/stores/workspace'
import type { StoryTimeDto } from '@/api/backend'

// 场景设定表单 — 编辑器「场景设定」弹层与时间线卡片展开态共用
//
// 非时间字段走 updateScene（空串转 null = 清空）；故事时间走
// setSceneStoryTime（后端同一条解析校验，前端不解析历法文本）。
// 后端校验失败时 store 已提示，这里不关表单，作者可就地改。
const props = defineProps<{

    /** 编辑目标（编辑器当前场景或时间线卡片里的场景） */
    target: {
        id:        string
        title:     string | null
        pov:       string | null
        mood:      string | null
        function?: string | null
        summary?:  string | null
        storyTime: StoryTimeDto | null
    }

    /** 项目纪元表（非空时提示本书历法；由调用方传入） */
    eras?: string[]
}>()

const emit = defineEmits<{ close: [] }>()
const store = useWorkspaceStore()

const form = reactive({
    title:   '',
    pov:     '',
    mood:    '',
    fn:      '',
    summary: '',
    year:    null as number | null,
    month:   null as number | null,
    day:     null as number | null,
    anchor:  '',
    gap:     '',
})

function init() {
    const t = props.target
    form.title = t.title ?? ''
    form.pov = t.pov ?? ''
    form.mood = t.mood ?? ''
    form.fn = t.function ?? ''
    form.summary = t.summary ?? ''
    form.year = t.storyTime?.year ?? null
    form.month = t.storyTime?.month ?? null
    form.day = t.storyTime?.day ?? null
    form.anchor = t.storyTime?.anchor ?? ''
    form.gap = t.storyTime?.gap ?? ''
}

// 换目标（编辑器切场景 / 时间线选中另一张卡）即重置为该目标的当前值
watch(() => props.target.id, init, { immediate: true })

/** 数值锚文本：年[-月[-日]]（与后端数字解析格式一致，仅拼装不解析） */
function numericAnchor(): string {
    if (form.year == null) return ''
    let s = `${form.year}`
    if (form.month != null) {
        s += `-${form.month}`
        if (form.day != null) s += `-${form.day}`
    }

    return s
}

async function save() {
    const id = props.target.id
    await store.updateScene(id, {
        title:    form.title,
        pov:      form.pov || null,
        mood:     form.mood || null,
        function: form.fn || null,
        summary:  form.summary || null,
    })

    // 时间：历法标签优先，其次数值；两者皆空 = 清除。目标本无时间且表单
    // 也全空时不打扰后端；有草稿时间时即使全空也要发（'' = 清除）
    const anchorText = form.anchor.trim() || numericAnchor()
    const gapText = form.gap.trim()
    const hasInput = anchorText !== '' || gapText !== ''
    const hadTime = !!props.target.storyTime
    if (!hasInput && !hadTime) {
        emit('close')

        return
    }
    const ok = await store.setSceneStoryTime(id, anchorText, gapText)
    if (ok) emit('close')
}
</script>

<template>
  <div class="meta-form">
    <p
      v-if="eras && eras.length > 0"
      class="mf-eras"
    >
      本书历法：{{ eras.join(' → ') }}
    </p>

    <div class="mf-row">
      <label>场景标题</label>
      <input
        v-model="form.title"
        placeholder="场景标题"
      >
    </div>

    <div class="mf-row">
      <label>视角角色</label>
      <select v-model="form.pov">
        <option value="">
          （未指定）
        </option>
        <option
          v-for="c in store.characters"
          :key="c.id"
          :value="c.id"
        >
          {{ c.displayName }}
        </option>
      </select>
    </div>

    <div class="mf-row">
      <label>情绪基调</label>
      <input
        v-model="form.mood"
        placeholder="例：压抑、惊惧"
      >
    </div>

    <div class="mf-row">
      <label>叙事功能</label>
      <input
        v-model="form.fn"
        placeholder="例：铺垫、转折（可留空）"
      >
    </div>

    <div class="mf-row">
      <label>场景摘要</label>
      <textarea
        v-model="form.summary"
        rows="2"
        placeholder="一句话概括这个场景发生了什么"
      />
    </div>

    <div class="mf-row">
      <label>故事时间</label>
      <div class="time-row">
        <input
          v-model.number="form.year"
          type="number"
          placeholder="年"
          class="num"
        >
        <input
          v-model.number="form.month"
          type="number"
          placeholder="月"
          min="1"
          max="12"
          class="num"
        >
        <input
          v-model.number="form.day"
          type="number"
          placeholder="日"
          min="1"
          max="31"
          class="num"
        >
      </div>
      <input
        v-model="form.anchor"
        placeholder="例：灵历3217年；也可填「同上」沿用上一场景"
      >
    </div>

    <div class="mf-row">
      <label>与上一场景的间隔</label>
      <input
        v-model="form.gap"
        placeholder="例：3天、十年"
      >
    </div>

    <div class="mf-actions">
      <button
        class="ink-btn ink-btn--sm ink-btn--primary"
        @click="save"
      >
        保存
      </button>
    </div>
  </div>
</template>

<style scoped lang="scss">
.meta-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 4px 2px;
}

.mf-eras {
  padding: 6px 10px;
  border-radius: 7px;
  background: var(--ink-accent-soft);
  color: var(--ink-accent);
  font-size: 11.5px;
  letter-spacing: 0.04em;
}

.mf-row {
  display: flex;
  flex-direction: column;
  gap: 6px;

  label {
    font-size: 12px;
    color: var(--ink-sec);
    letter-spacing: 0.06em;
  }

  input,
  select,
  textarea {
    padding: 8px 11px;
    border-radius: 7px;
    border: 1px solid var(--ui-border);
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 14px;
    outline: none;
    transition: border-color 0.2s;

    &:focus {
      border-color: var(--ink-accent);
    }

    &::placeholder {
      color: var(--ink-disabled);
    }
  }

  textarea {
    resize: vertical;
    line-height: 1.7;
  }
}

.time-row {
  display: flex;
  gap: 8px;

  input {
    width: 0;
    flex: 1;
  }
}

.mf-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>

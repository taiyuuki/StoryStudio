<script setup lang="ts">
import { ElMessage } from 'element-plus'
import { useWorkspaceStore } from '@/stores/workspace'
import type { StoryTimeDto } from '@/api/backend'
import { useSceneMetaForm } from '@/composables/useSceneMetaForm'
import { storyTimeSubmit } from '@/utils/sceneMetaForm'

// 场景设定表单 — 编辑器「场景设定」弹层与时间线卡片展开态共用
//
// 保存走 store.saveSceneMeta：属性（空串转 null = 清空）与故事时间（后端同一条
// 解析校验，前端不解析历法文本）两步绑定同一个会话，两步之间项目切换就绝不用
// 新项目的路径发第二步。任何一步失败都不关表单：store 已提示，作者就地改，改动
// 不会悄悄丢；stale = 项目已切换，表单随旧会话作废，不能再有任何动作。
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

// 表单显示什么、何时跟随落盘值：useSceneMetaForm
const { form, markSaved } = useSceneMetaForm(() => props.target)

async function save() {
    const id = props.target.id

    // 时间先定稿：提交什么、要不要提交由纯函数决定（标签优先于年月日，全空 = 清除）。
    // 在任何落盘之前读表单，中途无论发生什么都不会拿别的值去写
    const submit = storyTimeSubmit(form, !!props.target.storyTime)
    if ('error' in submit) {
        ElMessage.error(submit.error)

        return
    }

    // 两步放进同一次会话绑定（store 内部：属性回执到达后会话已变就绝不再发时间请求）
    const outcome = await store.saveSceneMeta(id, {
        title:    form.title,
        pov:      form.pov || null,
        mood:     form.mood || null,
        function: form.fn || null,
        summary:  form.summary || null,
    }, submit.send ? { anchor: submit.anchor, gap: submit.gap } : null)
    if (outcome !== 'saved') return // 失败已提示、表单留在原地；stale = 项目已切换，表单随旧会话作废

    // 已落盘：表单重新视作「没动过」，索引刷新带来归一化后的值（清了年，月日随之清空）时跟着回填
    markSaved()
    emit('close')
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

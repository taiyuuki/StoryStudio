<script setup lang="ts">
import { ElMessage } from 'element-plus'
import { useWorkspaceStore } from '@/stores/workspace'

const store = useWorkspaceStore()

async function copy(text: string) {
    try {
        await navigator.clipboard.writeText(text)
        ElMessage.success('已复制本地草稿')
    }
    catch {
        ElMessage.warning('请在下方文本框中全选并复制草稿')
    }
}
</script>

<template>
  <details
    v-if="store.pausedDrafts.length"
    class="draft-notice"
  >
    <summary>
      <strong>{{ store.pausedDrafts.length }} 段暂停保存</strong>
      {{ store.unprotected ? '草稿仅在内存中，请先复制' : '草稿已暂存于本机' }} · 查看草稿
    </summary>
    <section
      v-for="draft in store.pausedDrafts"
      :key="draft.fragmentId"
    >
      <header>
        <span>{{ draft.sceneId }} · {{ draft.fragmentId }}</span>
        <span v-if="draft.state === 'conflict'">
          {{ draft.disk === null ? '磁盘片段已删除' : '磁盘正文有变动' }}
        </span>
        <span v-else>未完成保存</span>
        <button
          v-if="draft.state === 'conflict'"
          class="ink-btn ink-btn--sm ink-btn--primary"
          @click="store.openConflict(draft.fragmentId)"
        >
          解决冲突
        </button>
        <button
          class="ink-btn ink-btn--sm"
          @click="copy(draft.local)"
        >
          复制草稿
        </button>
      </header>
      <textarea
        :aria-label="`${draft.fragmentId} 本地草稿`"
        readonly
        rows="4"
        :value="draft.local"
        @focus="($event.target as HTMLTextAreaElement).select()"
      />
    </section>
  </details>
</template>

<style scoped lang="scss">
.draft-notice {
  flex: none;
  max-height: 40vh;
  overflow: auto;
  padding: 7px 18px;
  font-size: 13px;
  color: var(--ink-main);
  background: color-mix(in srgb, var(--state-warning) 12%, var(--bg-main));

  summary { cursor: pointer; }
  strong { margin-right: 12px; }

  header {
    display: flex;
    align-items: center;
    gap: 12px;
    margin: 10px 0 4px;
  }

  textarea {
    width: 100%;
    resize: vertical;
    color: inherit;
    background: var(--bg-main);
    user-select: text;
  }
}
</style>

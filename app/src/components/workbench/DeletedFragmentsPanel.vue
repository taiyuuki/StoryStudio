<script setup lang="ts">
import type { DeletedFragmentDto } from '@/api/backend'

// 已删段落找回列表（纯展示，SSR 可测）：数据由 DeletedFragmentsDialog
// 按当前场景从 store 提供，选中后进入该片段的版本历史。
const props = defineProps<{ entries: DeletedFragmentDto[] }>()
const emit = defineEmits<{ browse: [fragmentId: string] }>()

function formatTime(ts: number): string {
    return new Date(ts).toLocaleString('zh-CN', { hour12: false })
}
</script>

<template>
  <div class="deleted-body">
    <div
      v-if="entries.length === 0"
      class="deleted-empty"
    >
      <i class="fa-regular fa-clock-rotate-left" />
      <p>没有可找回的段落</p>
      <p class="hint">
        接受删除或删除段落时，正文会先留底到版本历史；这里只列本场景删过的段落
      </p>
    </div>
    <ul
      v-else
      class="deleted-list"
    >
      <li
        v-for="d in entries"
        :key="d.fragmentId"
      >
        <i class="fa-regular fa-clock" />
        <div class="d-meta">
          <span class="d-time">{{ formatTime(d.latest.timestamp) }}</span>
          <span class="d-words num">{{ d.latest.words.toLocaleString() }} 字 · 放回后是第 {{ d.position + 1 }} 段</span>
        </div>
        <button
          class="ink-btn ink-btn--sm ink-btn--primary"
          @click="emit('browse', d.fragmentId)"
        >
          <i class="fa-solid fa-rotate-left" />
          查看历史并恢复
        </button>
      </li>
    </ul>
  </div>
</template>

<style scoped lang="scss">
.deleted-body {
  min-height: 160px;
  max-height: 46vh;
}

.deleted-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 36px 0;
  color: var(--ink-disabled);

  i {
    font-size: 24px;
  }

  p {
    font-size: 13px;
  }

  .hint {
    font-size: 11.5px;
    max-width: 340px;
    text-align: center;
    line-height: 1.7;
  }
}

.deleted-list {
  margin: 0;
  padding: 0;
  list-style: none;

  li {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 8px;
    border-radius: 8px;
    color: var(--ink-muted);
    font-size: 12.5px;

    &:hover {
      background: var(--surface-2);
    }

    i {
      color: var(--ink-accent);
    }
  }

  .d-meta {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1;
    min-width: 0;
  }

  .d-words {
    font-size: 11px;
    opacity: 0.7;
  }
}
</style>

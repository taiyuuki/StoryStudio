<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'
import type { ConflictChoice } from '@/api/backend'
import type { FragmentDraft } from '@/stores/fragmentSaves'
import { diffLines } from '@/utils/lineDiff'

// 冲突对话框正文：纯展示 + 事件，便于 SSR 测试；外壳见 FragmentConflictDialog.vue
const props = defineProps<{
    draft: FragmentDraft

    /** 提交后端返回的状态说明（再次外改 / 失败），空则无 */
    notice?: string
    busy?:   boolean
}>()

const emit = defineEmits<{
    decide: [choice: ConflictChoice, text: string, seen: string | null]
    cancel: []
}>()

const mode = ref<'diff' | 'merge'>('diff')
const merged = ref('')
const mergeBase = ref<string | null>(null)
const stale = computed(() => mode.value === 'merge' && mergeBase.value !== props.draft.disk)

watch(() => props.draft, d => {
    mode.value = 'diff'
    merged.value = d.local
}, { immediate: true })

function toggleMerge() {
    if (mode.value === 'merge') {
        mode.value = 'diff'

        return
    }

    // 只在离开差异视图时记住盘面。编辑期间监听到的新版尚未展示给作者。
    mergeBase.value = props.draft.disk ?? null
    mode.value = 'merge'
}

watch(() => props.busy, busy => {
    if (!busy && stale.value) mode.value = 'diff'
})

/** disk 为 null（或缺失）：片段文件在磁盘上已被删除 */
const deleted = computed(() => props.draft.disk == null)
const rows = computed(() => diffLines(props.draft.disk ?? null, props.draft.local))
const addedCount = computed(() => rows.value.filter(r => r.kind === 'added').length)
const removedCount = computed(() => rows.value.filter(r => r.kind === 'removed').length)
const words = (text: string) => text.trim() ? text.trim().split(/\s+/).length : 0

async function saveDraft() {
    const text = mode.value === 'merge' ? merged.value : props.draft.local
    try {
        await navigator.clipboard.writeText(text)
        ElMessage.success('草稿已复制到剪贴板；本机暂存也保留着')
    }
    catch {
        ElMessage.warning('请切到「编辑合并」在文本框里全选复制；本机暂存也保留着')
    }
}

function confirm(choice: ConflictChoice) {
    const seen = mode.value === 'merge' ? mergeBase.value : props.draft.disk ?? null
    emit('decide', choice, choice === 'merge' ? merged.value : props.draft.local, seen)
}
</script>

<template>
  <div class="conflict-panel">
    <p class="cp-lead">
      <template v-if="deleted">
        <i class="fa-solid fa-trash-can" />
        这个片段在磁盘上已被删除，不在任何场景里。你的本地草稿受保护、没有丢；
        可以保留本地重建片段，或先「另存草稿」再接受删除。接受前草稿会先存进版本历史。
      </template>
      <template v-else>
        <i class="fa-solid fa-triangle-exclamation" />
        磁盘上的正文被其他程序改过，自动保存已暂停。你的编辑还在，下面标出了两边的差异。
        决定之前两稿都会先存进版本历史。
      </template>
    </p>
    <p
      v-if="stale || notice"
      class="cp-notice"
      role="status"
    >
      {{ stale ? '磁盘正文又变了。请先核对新差异，之前的合并决定不会写入磁盘。' : notice }}
    </p>

    <details v-if="draft.originalLocal !== undefined">
      <summary>查看合并前的本地原稿</summary>
      <pre>{{ draft.originalLocal }}</pre>
    </details>

    <div class="cp-head">
      <span class="cp-side cp-disk">
        <i class="fa-solid fa-hard-drive" />
        磁盘版本{{ deleted ? '（已删除）' : '' }}
      </span>
      <span class="cp-arrow">→</span>
      <span class="cp-side cp-local">
        <i class="fa-solid fa-pen-nib" />
        本地草稿（你的编辑，{{ words(draft.local) }} 字）
      </span>
      <span
        v-if="!deleted"
        class="cp-stats num"
      >
        <span class="add">+{{ addedCount }}</span>
        <span class="del">−{{ removedCount }}</span>
      </span>
    </div>

    <div
      v-if="mode === 'diff' || stale"
      class="cp-diff"
    >
      <template v-if="deleted">
        <div class="cp-gone">
          磁盘上没有这段正文了（文件已不存在）。
        </div>
        <p class="cp-label">
          本地草稿
        </p>
        <pre>{{ draft.local }}</pre>
      </template>
      <template v-else-if="rows.length === 0">
        <p class="cp-same">
          两边内容一致
        </p>
      </template>
      <template v-else>
        <template
          v-for="(row, i) in rows"
          :key="i"
        >
          <div
            v-if="row.kind === 'skipped'"
            class="cp-line cp-skip"
          >
            ⋯ 未改动 {{ row.count }} 行 ⋯
          </div>
          <div
            v-else
            :class="['cp-line', `cp-${row.kind}`]"
          >
            <span class="cp-sign">{{ row.kind === 'added' ? '+' : row.kind === 'removed' ? '−' : '' }}</span>
            <span class="cp-text">{{ row.text || ' ' }}</span>
          </div>
        </template>
      </template>
    </div>

    <div
      v-if="mode === 'merge'"
      class="cp-merge"
    >
      <p class="cp-label">
        编辑合并结果（以上方本地草稿为底稿，确认后用它覆盖磁盘版本）
      </p>
      <textarea
        v-model="merged"
        :readonly="busy"
        aria-label="合并结果"
        rows="12"
        spellcheck="false"
      />
    </div>

    <div class="cp-actions">
      <button
        class="ink-btn ink-btn--sm"
        type="button"
        :disabled="busy"
        @click="emit('cancel')"
      >
        取消
      </button>
      <button
        class="ink-btn ink-btn--sm"
        type="button"
        :disabled="busy"
        @click="saveDraft"
      >
        <i class="fa-regular fa-floppy-disk" />
        另存草稿
      </button>
      <button
        v-if="!deleted"
        class="ink-btn ink-btn--sm"
        type="button"
        :disabled="busy"
        @click="toggleMerge"
      >
        <i class="fa-solid fa-code-merge" />
        {{ mode === 'merge' ? '返回差异' : '编辑合并' }}
      </button>
      <button
        class="ink-btn ink-btn--sm"
        :class="deleted ? 'ink-btn--danger' : ''"
        type="button"
        :disabled="busy"
        @click="confirm('take_disk')"
      >
        {{ deleted ? '接受删除' : '采用磁盘版本' }}
      </button>
      <button
        v-if="mode === 'merge' && !deleted"
        class="ink-btn ink-btn--sm ink-btn--primary"
        type="button"
        :disabled="busy"
        @click="confirm('merge')"
      >
        <i :class="busy ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-check'" />
        确认合并
      </button>
      <button
        v-else
        class="ink-btn ink-btn--sm ink-btn--primary"
        type="button"
        :disabled="busy"
        @click="confirm('keep_local')"
      >
        <i :class="busy ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-check'" />
        {{ deleted ? '保留本地（重建片段）' : '保留本地版本' }}
      </button>
    </div>
  </div>
</template>

<style scoped lang="scss">
.conflict-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.cp-lead {
  margin: 0;
  padding: 10px 12px;
  border-radius: 8px;
  font-size: 13px;
  line-height: 1.8;
  color: var(--ink-main);
  background: color-mix(in srgb, var(--state-warning) 12%, var(--bg-main));

  i { color: var(--state-warning); margin-right: 6px; }
}

.cp-notice {
  margin: 0;
  font-size: 12.5px;
  color: var(--state-danger);
}

.cp-head {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 12.5px;

  .cp-side {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 8px;
    border-radius: 6px;
  }

  .cp-disk {
    color: var(--ink-muted);
    background: var(--surface-2);
  }

  .cp-local {
    color: var(--ink-accent);
    background: var(--ink-accent-soft);
  }

  .cp-arrow { color: var(--ink-disabled); }

  .cp-stats {
    margin-left: auto;
    display: flex;
    gap: 8px;
    font-size: 11.5px;

    .add { color: var(--success, #4a9d6b); }
    .del { color: var(--danger, #c4554d); }
  }
}

.cp-diff {
  max-height: 40vh;
  overflow: auto;
  padding: 8px 0;
  border: 1px solid var(--divider);
  border-radius: 8px;
  background: var(--surface-2);
  font-family: 'Noto Serif SC', 'Songti SC', serif;
  font-size: 13.5px;
  line-height: 1.9;
}

.cp-line {
  display: flex;
  gap: 6px;
  padding: 0 12px;
  white-space: pre-wrap;
  word-break: break-word;

  .cp-sign {
    flex-shrink: 0;
    width: 12px;
    font-family: var(--font-mono, monospace);
    user-select: none;
  }
}

.cp-same { color: var(--ink-main); }
.cp-added {
  background: rgba(74, 157, 107, 0.14);
  color: var(--success, #4a9d6b);
}
.cp-removed {
  background: rgba(196, 85, 77, 0.14);
  color: var(--danger, #c4554d);
  text-decoration: line-through;
  text-decoration-color: rgba(196, 85, 77, 0.4);
}
.cp-skip {
  color: var(--ink-disabled);
  font-size: 11.5px;
  justify-content: center;
  user-select: none;
}

.cp-gone {
  padding: 26px 12px;
  text-align: center;
  color: var(--state-danger);
  background: rgba(196, 85, 77, 0.08);
}

.cp-same {
  margin: 0;
  padding: 40px 0;
  text-align: center;
  color: var(--ink-disabled);
}

.cp-label {
  margin: 0;
  font-size: 12px;
  color: var(--ink-muted);
}

pre {
  margin: 0;
  padding: 0 12px 8px;
  white-space: pre-wrap;
  word-break: break-word;
  color: var(--ink-main);
}

.cp-merge textarea {
  width: 100%;
  resize: vertical;
  font-family: 'Noto Serif SC', 'Songti SC', serif;
  font-size: 14px;
  line-height: 1.9;
  color: var(--ink-main);
  background: var(--surface-2);
  border: 1px solid var(--divider);
  border-radius: 8px;
  padding: 8px 12px;
}

.cp-actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 4px;
}
</style>

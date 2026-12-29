<script setup lang="ts">

// 审稿报告导出（契约版最小实现：全书报告；「全书 / 当前筛选结果」的入口、
// 忙碌态与测试由 feat/review-report 补齐）。渲染 Markdown 的逻辑全在 Rust
// （studio-lib review_report），这里只负责拿内容、选路径、写盘。
import { computed, ref } from 'vue'
import { save } from '@tauri-apps/plugin-dialog'
import { ElMessage } from 'element-plus'
import { api } from '@/api/backend'
import { useWorkspaceStore } from '@/stores/workspace'

defineProps<{

    /** 工作台当前可见问题的稳定键（当前筛选结果） */
    visibleKeys: string[]

    /** 是否处于筛选状态（false 时只有全书报告可选） */
    hasFilter: boolean
}>()

const store = useWorkspaceStore()
const busy = ref(false)
const disabled = computed(() => busy.value || !store.root)

async function exportFull() {
    if (disabled.value) return
    const root = store.root
    busy.value = true
    try {
        const output = await api.reviewReport(root, null)
        const path = await save({
            title:       '导出审稿报告',
            defaultPath: output.filename,
            filters:     [{ name: 'Markdown', extensions: ['md'] }],
        })
        if (!path) return
        await api.writeTextFile(path, output.content)
        ElMessage.success('审稿报告已导出')
    }
    catch(err) {
        ElMessage.error((err as Error).message)
    }
    finally {
        busy.value = false
    }
}
</script>

<template>
  <button
    class="ink-btn ink-btn--sm"
    :disabled="disabled"
    title="导出 Markdown 审稿报告（全书统计、问题分布与详细清单）"
    @click="exportFull"
  >
    <i :class="busy ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-file-export'" />
    导出报告
  </button>
</template>

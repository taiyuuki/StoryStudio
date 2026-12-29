<script setup lang="ts">

// 审稿报告导出：下拉给「全书 / 当前筛选结果」两个范围。渲染 Markdown 的逻辑
// 全在 Rust（studio-lib review_report），这里只负责拿内容、选路径、写盘；
// 点击时快照 root，之后全程使用（导出中切书不影响进行中的这次导出）。
import { computed, ref } from 'vue'
import { save } from '@tauri-apps/plugin-dialog'
import { ElMessage } from 'element-plus'
import { api } from '@/api/backend'
import { useWorkspaceStore } from '@/stores/workspace'

const props = defineProps<{

    /** 工作台当前可见问题的稳定键（当前筛选结果） */
    visibleKeys: string[]

    /** 是否处于筛选状态（false 时只有全书报告可选） */
    hasFilter: boolean
}>()

const store = useWorkspaceStore()
const busy = ref(false)
const disabled = computed(() => busy.value || !store.root)

/** 筛选项可用 = 确实在筛选，且可见问题非空（空结果导不出内容） */
const filteredDisabled = computed(() => !props.hasFilter || props.visibleKeys.length === 0)
const filteredTitle = computed(() =>
    props.hasFilter ? '没有可见问题' : '没有筛选条件')

async function exportReport(issueKeys: string[] | null) {
    if (busy.value) return // 函数入口兜底：绕过禁用状态重复触发时不再发起
    if (!store.root) return
    const root = store.root // 点击瞬间的快照：菜单命令全程只用这一个项目
    busy.value = true
    try {
        const output = await api.reviewReport(root, issueKeys)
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

function onCommand(cmd: number | object | string) {
    if (cmd === 'full') {
        void exportReport(null)
    }
    else if (cmd === 'filtered' && !filteredDisabled.value) {

        // 菜单项禁用时下拉不会发 command，这里再兜一层；传可见键的快照：
        // 导出进行中工作台筛选变了也不影响这次报告的范围
        void exportReport([...props.visibleKeys])
    }
}
</script>

<template>
  <ElDropdown
    trigger="click"
    :disabled="disabled"
    @command="onCommand"
  >
    <button
      class="ink-btn ink-btn--sm"
      :disabled="disabled"
      title="导出 Markdown 审稿报告（全书统计、问题分布与详细清单）"
      @click.stop
    >
      <i :class="busy ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-file-export'" />
      导出报告
    </button>
    <template #dropdown>
      <ElDropdownMenu>
        <ElDropdownItem command="full">
          <i class="fa-solid fa-book" /> 全书报告
        </ElDropdownItem>
        <ElDropdownItem
          command="filtered"
          divided
          :disabled="filteredDisabled"
          :title="filteredDisabled ? filteredTitle : undefined"
        >
          <i class="fa-solid fa-filter" /> 当前筛选结果（{{ visibleKeys.length }} 条）
        </ElDropdownItem>
      </ElDropdownMenu>
    </template>
  </ElDropdown>
</template>

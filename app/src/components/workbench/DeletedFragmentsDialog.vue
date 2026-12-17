<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'
import DeletedFragmentsPanel from './DeletedFragmentsPanel.vue'
import FragmentHistoryDialog from './FragmentHistoryDialog.vue'
import { useWorkspaceStore } from '@/stores/workspace'

// 已删段落找回入口（#8/F9）：接受删除后 FragmentBlock 卸载，工作台唯一
// 的版本历史对话框随之消失——这里不依赖片段块存活，场景页随时可进。
// 选中条目后进入该片段的版本历史（deleted 模式），恢复由既有
// store.restoreVersion 收尾（重读场景、孤儿如实告知）。
const model = defineModel<boolean>({ default: false })

const store = useWorkspaceStore()
const selected = ref<string | null>(null)
const historyOpen = ref(false)

watch(model, open => {
    if (!open) return
    void store.refreshDeletedFragments()
    selected.value = null
    historyOpen.value = false
}, { immediate: true })

async function browse(fragmentId: string): Promise<void> {
    selected.value = fragmentId
    await nextTick() // 先挂载再开窗：版本列表由 model 变化触发加载
    historyOpen.value = true
}
</script>

<template>
  <ElDialog
    v-model="model"
    title="找回已删段落"
    width="560px"
    align-center
    append-to-body
    :close-on-click-modal="false"
    class="deleted-dialog"
  >
    <DeletedFragmentsPanel
      :entries="store.deletedInScene"
      @browse="browse"
    />
    <FragmentHistoryDialog
      v-if="selected"
      v-model="historyOpen"
      :fragment-id="selected"
      deleted
    />
  </ElDialog>
</template>

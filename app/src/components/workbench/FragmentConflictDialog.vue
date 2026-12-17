<script setup lang="ts">
import { ref, watch } from 'vue'
import { ElMessageBox } from 'element-plus'
import FragmentConflictPanel from './FragmentConflictPanel.vue'
import type { ConflictChoice } from '@/api/backend'
import { useWorkspaceStore } from '@/stores/workspace'

// 冲突对话框外壳：单例，跟随 store.conflictTarget；可从片段块的冲突标签或
// 暂停草稿通知随时重开。提交走 store.resolveConflict，后端在写闸内按用户
// 看到的磁盘版本再次核对——变了就带着合并稿重回这里。
const store = useWorkspaceStore()

const open = ref(false)
const busy = ref(false)
const notice = ref('')

watch(() => store.conflictTarget, d => {
    open.value = !!d
    if (d) notice.value = ''
})

function close() {

    // 取消只是关窗：草稿、暂停状态、本机暂存原样保留
    store.closeConflict()
}

async function decide(choice: ConflictChoice, text: string) {
    const d = store.conflictTarget
    if (!d || busy.value) return
    const seen = d.disk ?? null
    const accepted = choice === 'take_disk'
        && d.disk === null
        && await ElMessageBox.confirm(
            '接受后这个片段会从场景里移除。本地草稿先存进版本历史，之后可在版本历史里找回。接受删除吗？',
            '接受删除',
            { type: 'warning', confirmButtonText: '接受删除', cancelButtonText: '再想想' },
        ).then(() => true, () => false)
    if (choice === 'take_disk' && d.disk === null && !accepted) return

    busy.value = true
    try {
        const result = await store.resolveConflict(d.fragmentId, choice, text, seen)
        if (result === 'resolved') open.value = false
        else if (result === 'conflict') {
            notice.value = '磁盘正文在你决定期间又变了，下面已换成最新版本。你的合并稿保留为本地草稿，请重新决定。'
        }
        else {
            notice.value = '处理失败，本地草稿与磁盘版本都原样保留，可以重试或先「另存草稿」。'
        }
    }
    finally {
        busy.value = false
    }
}
</script>

<template>
  <ElDialog
    v-model="open"
    title="解决保存冲突"
    width="760px"
    align-center
    append-to-body
    :close-on-click-modal="false"
    :close-on-press-escape="!busy"
    :show-close="!busy"
    class="conflict-dialog"
    @closed="close"
  >
    <FragmentConflictPanel
      v-if="store.conflictTarget"
      :draft="store.conflictTarget"
      :notice="notice"
      :busy="busy"
      @decide="decide"
      @cancel="open = false"
    />
  </ElDialog>
</template>

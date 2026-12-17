<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted } from 'vue'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { useRoute, useRouter } from 'vue-router'
import { useWorkspaceStore } from '@/stores/workspace'
import { useUpdateCheck } from '@/composables/useUpdateCheck'
import DraftNotice from '@/components/workbench/DraftNotice.vue'
import FragmentConflictDialog from '@/components/workbench/FragmentConflictDialog.vue'
import AppTitleBar from '@/components/AppTitleBar.vue'
import UpdateDialog from '@/components/common/UpdateDialog.vue'

const store = useWorkspaceStore()
const route = useRoute()
const router = useRouter()

const projectTitle = computed(() => {
    if (!store.ws) return ''

    return route.name === 'workbench' ? store.ws.bookTitle : ''
})

// 本机暂存失败才拦截退出。卸载时不能依赖异步强存，尤其不能重试冲突稿。
function guardRefresh(event: BeforeUnloadEvent) {
    if (store.canLeave()) return
    event.preventDefault()
    event.returnValue = true
}

let stopClose: (() => void) | undefined
onMounted(async() => {
    window.addEventListener('beforeunload', guardRefresh)
    if (window.__TAURI_INTERNALS__) {
        stopClose = await getCurrentWindow().onCloseRequested(event => {
            if (!store.canLeave()) event.preventDefault()
        })
    }
})
onBeforeUnmount(() => {
    window.removeEventListener('beforeunload', guardRefresh)
    stopClose?.()
})

// 启动静默检查更新：仅生产构建（tauri dev 下 endpoint 拿到的版本号
// 与开发版本一致，弹窗只会干扰开发）；失败静默，不打扰
onMounted(() => {
    if (import.meta.env.PROD) void useUpdateCheck().checkForUpdate(false)
})

function backToStart() {
    if (route.name !== 'workbench') return
    if (store.closeProject()) router.push('/')
}
</script>

<template>
  <div class="app-shell">
    <div class="paper-texture" />
    <AppTitleBar
      :title="projectTitle"
      @back-home="backToStart"
    />
    <DraftNotice :key="store.root" />
    <FragmentConflictDialog :key="`${store.root}`" />
    <div class="app-body">
      <RouterView />
    </div>
    <UpdateDialog />
  </div>
</template>

<style scoped lang="scss">
.app-shell {
  display: flex;
  flex-direction: column;
  height: 100vh;
  position: relative;
  background: var(--bg-main);
}

.app-body {
  flex: 1;
  min-height: 0;
}
</style>

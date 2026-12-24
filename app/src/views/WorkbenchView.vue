<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import StructureTree from '@/components/workbench/StructureTree.vue'
import SceneEditor from '@/components/workbench/SceneEditor.vue'
import RightDock from '@/components/workbench/RightDock.vue'
import SearchDialog from '@/components/workbench/SearchDialog.vue'
import ChapterReadView from '@/components/workbench/ChapterReadView.vue'
import TimelineView from '@/components/workbench/timeline/TimelineView.vue'
import UndoToast from '@/components/common/UndoToast.vue'

const store = useWorkspaceStore()
const ui = useUiStore()
const router = useRouter()

onMounted(() => {

    // 直接访问 /workbench（无项目）→ 回起始页
    if (!store.root) {
        router.replace('/')

        return
    }

    // 刷新恢复：用持久化的 root 重新拉取
    if (!store.ws) void store.openRoot(store.root)
})

// ── 故事时间线（覆盖中央栏的独立视图） ──────────────────────
// timelineMounted 首开即恒真：之后用 v-show 保留筛选、展开与滚动位置。
// 编辑器绝不能卸载，也不能 display:none 切换——覆盖期间保持挂载才能
// 原样保住 CodeMirror 状态、光标、滚动、未保存草稿与 IME；inert 把它
// 移出焦点序列与可访问性树。
const timelineMounted = ref(false)

watch(() => ui.timelineOpen, open => {
    if (open) timelineMounted.value = true
})

function toggleTimeline() {
    ui.timelineOpen = !ui.timelineOpen
}

// 快捷键 Ctrl/Cmd+Shift+T：时间线未挂载时也要能打开，监听挂在窗口上；
// 输入法组合期间（isComposing）的按键不属于用户指令
function onKeydown(e: KeyboardEvent): void {
    if (e.isComposing) return
    if (ui.chapterRead) return   // 整章阅读盖在最上层，此时不开关时间线
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && (e.key === 'T' || e.key === 't')) {
        e.preventDefault()
        toggleTimeline()
    }
}

window.addEventListener('keydown', onKeydown)
onUnmounted(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <div
    v-if="store.ws"
    class="ink-bg-container workbench"
  >
    <div class="paper-texture" />
    <div class="wb-columns">
      <StructureTree class="wb-tree" />
      <div class="wb-center">
        <SceneEditor
          class="wb-editor"
          :inert="ui.timelineOpen"
        />
        <TimelineView
          v-if="timelineMounted"
          v-show="ui.timelineOpen"
          class="wb-timeline"
        />
      </div>
      <RightDock class="wb-dock" />
    </div>
    <!-- 全文检索（左栏入口 + Cmd/Ctrl+F），全局挂载保证无场景打开时也可检索 -->
    <SearchDialog />
    <!-- 整章阅读（编辑器工具栏入口），全屏覆盖层 -->
    <ChapterReadView />
    <!-- 删除撤销条（各面板删除入口共用，见 composables/useUndo.ts） -->
    <UndoToast />
  </div>
  <div
    v-else
    class="ink-bg-container wb-loading"
  >
    <i class="fa-solid fa-circle-notch fa-spin" />
    <span>正在研墨…</span>
  </div>
</template>

<style scoped lang="scss">
.workbench {
  display: flex;
  flex-direction: column;
  min-height: 0;
}

.wb-columns {
  position: relative;
  z-index: 1;
  flex: 1;
  display: flex;
  min-height: 0;
}

.wb-tree {
  flex-shrink: 0;
}

.wb-center {
  position: relative;
  flex: 1;
  min-width: 0;
  display: flex;
}

.wb-editor {
  flex: 1;
  min-width: 0;
}

// 时间线覆盖编辑器（背景不透明）；编辑器保持挂载以保住编辑状态
.wb-timeline {
  position: absolute;
  inset: 0;
  z-index: 5;
  display: flex;
  flex-direction: column;
}

.wb-dock {
  flex-shrink: 0;
}

.wb-loading {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 12px;
  color: var(--ink-muted);
  font-size: 14px;
  letter-spacing: 0.2em;
}
</style>

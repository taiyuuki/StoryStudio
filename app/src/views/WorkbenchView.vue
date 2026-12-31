<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useUiStore } from '@/stores/ui'
import { useThreadBoardStore } from '@/stores/threadBoard'
import { useWorkspaceStore } from '@/stores/workspace'
import StructureTree from '@/components/workbench/StructureTree.vue'
import SceneEditor from '@/components/workbench/SceneEditor.vue'
import RightDock from '@/components/workbench/RightDock.vue'
import SearchDialog from '@/components/workbench/SearchDialog.vue'
import ChapterReadView from '@/components/workbench/ChapterReadView.vue'
import TimelineView from '@/components/workbench/timeline/TimelineView.vue'
import ThreadBoard from '@/components/workbench/threadboard/ThreadBoard.vue'
import ReviewView from '@/components/workbench/review/ReviewView.vue'
import ReplaceView from '@/components/workbench/replace/ReplaceView.vue'
import UndoToast from '@/components/common/UndoToast.vue'

const store = useWorkspaceStore()
const ui = useUiStore()
const board = useThreadBoardStore()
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

// ── 伏笔追踪看板（盖在中央栏上的只读视图） ──────────────────
// boardMounted 首开即恒真：之后用 v-show 保留筛选与展开态；换书 / 同路径重开
// 由 :key（root + sessionVersion）重新挂载来清掉筛选与展开态。z-index 高于
// 时间线（5），低于整章阅读（120）。加载编排全部在 threadBoard store 里，
// 这里只接线
const boardMounted = ref(ui.boardOpen)

const boardView = ref<{ $el: HTMLElement | null } | null>(null)

watch(() => ui.boardOpen, open => {
    if (open) {
        boardMounted.value = true

        // 打开即把焦点移进看板（根节点 tabindex="-1"）：Esc 关得掉、Tab 进得去，
        // 焦点也不留在被 inert 的编辑器上。关闭后的焦点还原不强求
        void nextTick(() => boardView.value?.$el?.focus())
    }
})

// 看板与时间线互斥：StructureTree / SceneEditor 里的按钮直接翻转 ui.timelineOpen
// （不经过任何统一入口），互斥只能靠这里的 watcher 兜底——打开任一个就关掉另一个。
// 整章阅读（ui.chapterRead）盖在最上层，不参与互斥
watch(() => ui.boardOpen, open => {
    if (open && ui.timelineOpen) ui.timelineOpen = false
})
watch(() => ui.timelineOpen, open => {
    if (open && ui.boardOpen) ui.boardOpen = false
})

// ── 全书审稿工作台（盖在中央栏，与时间线 / 看板互斥） ────────
// reviewMounted 首开即恒真：之后用 v-show 保留清单滚动 / 展开 / 选中；筛选与
// 游标本来就在 review store 里，关掉再开原样保留。z-index 高于看板（6）、
// 低于整章阅读（120）。打开即拉取与过期重拉的编排见 review store 桥接层；
// 视图内只有首开兜底加载
const reviewMounted = ref(false)

const reviewView = ref<{ $el: HTMLElement | null } | null>(null)

watch(() => ui.reviewOpen, open => {
    if (!open) return
    reviewMounted.value = true

    // 打开即把焦点移进工作台（根节点 tabindex="-1"）：Esc 关得掉、Tab 进得去，
    // 焦点也不留在被 inert 的编辑器上
    void nextTick(() => reviewView.value?.$el?.focus())
    if (ui.timelineOpen) ui.timelineOpen = false
    if (ui.boardOpen) ui.boardOpen = false
})

// 打开时间线 / 看板关掉审稿（反向互斥，与看板 / 时间线的兜底同构）
watch(() => ui.timelineOpen, open => {
    if (open && ui.reviewOpen) ui.reviewOpen = false
})
watch(() => ui.boardOpen, open => {
    if (open && ui.reviewOpen) ui.reviewOpen = false
})

// ── 查找替换工作台（盖在中央栏，与时间线 / 看板 / 审稿互斥） ──
// replaceMounted 首开即恒真：之后用 v-show 保留条件 / 勾选 / 游标 / 滚动位置
// （都在 replace store 与视图自身）。z-index 高于审稿（7）、低于整章阅读（120）。
// 预览 / 执行 / 历史的编排全在 replace store，这里只接线挂载、焦点与互斥
const replaceMounted = ref(false)

const replaceView = ref<{ $el: HTMLElement | null } | null>(null)

watch(() => ui.replaceOpen, open => {
    if (!open) return
    replaceMounted.value = true

    // 打开即把焦点移进工作台（根节点 tabindex="-1"）：Esc 关得掉、Tab 进得去
    void nextTick(() => replaceView.value?.$el?.focus())
    if (ui.timelineOpen) ui.timelineOpen = false
    if (ui.boardOpen) ui.boardOpen = false
    if (ui.reviewOpen) ui.reviewOpen = false
})

// 反向互斥：时间线 / 看板 / 审稿任一打开都关掉查找替换
watch(() => ui.timelineOpen, open => {
    if (open && ui.replaceOpen) ui.replaceOpen = false
})
watch(() => ui.boardOpen, open => {
    if (open && ui.replaceOpen) ui.replaceOpen = false
})
watch(() => ui.reviewOpen, open => {
    if (open && ui.replaceOpen) ui.replaceOpen = false
})

function toggleTimeline() {
    ui.timelineOpen = !ui.timelineOpen
}

function toggleReplace() {
    ui.replaceOpen = !ui.replaceOpen
}

// macOS 的 Cmd+H 是系统隐藏窗口，不能占用：查找替换在 Mac 上用 Alt+Cmd+F
// （Option+F 的 e.key 是 'ƒ'，按物理键位 code 判断）。检测与 AppTitleBar 同法
const isMac = /mac/i.test(navigator.userAgent)

// 快捷键 Ctrl/Cmd+Shift+T 与 Ctrl+H（Mac: Alt+Cmd+F）：视图未挂载时也要能打开，
// 监听挂在窗口上；输入法组合期间（isComposing）的按键不属于用户指令
function onKeydown(e: KeyboardEvent): void {
    if (e.isComposing) return
    if (ui.chapterRead) return // 整章阅读盖在最上层，此时不响应覆盖层快捷键
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && (e.key === 'T' || e.key === 't')) {
        e.preventDefault()
        toggleTimeline()

        return
    }
    if (isMac) {

        // Cmd+H 不拦截（交给系统隐藏窗口）
        if (e.metaKey && e.altKey && !e.ctrlKey && !e.shiftKey
            && (e.code === 'KeyF' || e.key === 'f' || e.key === 'F')) {
            e.preventDefault()
            toggleReplace()
        }

        return
    }
    if (e.ctrlKey && !e.metaKey && !e.shiftKey && !e.altKey && (e.key === 'h' || e.key === 'H')) {
        e.preventDefault()
        toggleReplace()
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
          :inert="ui.timelineOpen || ui.boardOpen || ui.reviewOpen || ui.replaceOpen"
        />
        <TimelineView
          v-if="timelineMounted"
          v-show="ui.timelineOpen"
          class="wb-timeline"
        />
        <ThreadBoard
          v-if="boardMounted"
          v-show="ui.boardOpen"
          :key="`${store.root}|${store.sessionVersion}`"
          ref="boardView"
          class="wb-board"
          tabindex="-1"
          :overview="board.overview"
          :loading="board.loading"
          :error="board.error"
          :stale="board.stale"
          :current-scene-id="store.scene?.id ?? null"
          @enter="id => board.enter(id)"
          @retry="board.retry"
          @refresh="board.refresh"
          @pick-chapter="id => board.pickChapter(id)"
          @close="ui.boardOpen = false"
        />
        <ReviewView
          v-if="reviewMounted"
          v-show="ui.reviewOpen"
          ref="reviewView"
          class="wb-review"
          tabindex="-1"
        />
        <ReplaceView
          v-if="replaceMounted"
          v-show="ui.replaceOpen"
          ref="replaceView"
          class="wb-replace"
          tabindex="-1"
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

// 伏笔看板同样覆盖编辑器；z-index 高于时间线、低于整章阅读（120）
.wb-board {
  position: absolute;
  inset: 0;
  z-index: 6;
}

// 全书审稿工作台：高于看板（6）、低于整章阅读（120）
.wb-review {
  position: absolute;
  inset: 0;
  z-index: 7;
}

// 查找替换工作台：高于审稿（7）、低于整章阅读（120）
.wb-replace {
  position: absolute;
  inset: 0;
  z-index: 8;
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

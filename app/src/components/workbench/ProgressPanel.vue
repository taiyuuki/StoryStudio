<script setup lang="ts">
import ProgressBoard from './progress/ProgressBoard.vue'
import { useProgressStore } from '@/stores/progress'

// 写作进度看板 — 右栏容器：把进度 store 的加载编排接到只读看板组件上。
// 不新增覆盖层、不与伏笔看板 / 时间线竞争（它们各有各的开关）；「继续写作」
// 复用 workspace.selectScene 的导航契约，成功后面板保持打开（作者看着看板
// 继续写，行上有「正在写」标记），失败 / 作废也留在看板，错误提示由
// selectScene 自己弹。加载 / 过期 / 失败的语义全部在 store 里，这里不重复。
const progress = useProgressStore()
</script>

<template>
  <ProgressBoard
    :overview="progress.overview"
    :loading="progress.loading"
    :error="progress.error"
    :stale="progress.stale"
    :current-scene-id="progress.currentSceneId"
    :draft-words="progress.draftWords"
    @enter="progress.enter"
    @retry="progress.refresh"
    @refresh="progress.refresh"
  />
</template>

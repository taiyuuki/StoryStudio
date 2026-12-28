<script setup lang="ts">

// 「场景设定」弹层 — 表单本体在 SceneMetaForm（时间线卡片共用）
//
// 纪元表只在展示「本书历法」提示时用到，读取失败不打扰编辑。
import { computed, ref, watch } from 'vue'
import SceneMetaForm from './SceneMetaForm.vue'
import { useWorkspaceStore } from '@/stores/workspace'
import { api } from '@/api/backend'

defineEmits<{ close: [] }>()
const store = useWorkspaceStore()

const eras = ref<string[]>([])

// 换书就重取：弹层随编辑器常驻，按「非空即不重取」缓存会把上一本书的
// 历法提示挂到下一本书上
watch(() => store.root, async root => {
    eras.value = []
    if (!root) return
    const project = root
    try {
        const wv = await api.getWorldview(project)
        if (store.root === project) eras.value = wv.eras
    }
    catch {
        eras.value = []
    }
}, { immediate: true })

const target = computed(() => {
    const s = store.scene

    return {
        id:        s?.id ?? '',
        title:     s?.title ?? null,
        pov:       s?.pov ?? null,
        mood:      s?.mood ?? null,
        function:  s?.function ?? null,
        summary:   s?.summary ?? null,
        storyTime: s?.storyTime ?? null,
    }
})
</script>

<template>
  <SceneMetaForm
    v-if="store.scene"
    :target="target"
    :eras="eras"
    @close="$emit('close')"
  />
</template>

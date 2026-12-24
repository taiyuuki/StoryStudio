<script setup lang="ts">
// 「场景设定」弹层 — 表单本体在 SceneMetaForm（时间线卡片共用）
//
// 纪元表只在展示「本书历法」提示时用到：每个项目读一次，读取失败不打扰编辑。
import { computed, ref, watch } from 'vue'
import SceneMetaForm from './SceneMetaForm.vue'
import { useWorkspaceStore } from '@/stores/workspace'
import { api } from '@/api/backend'

defineEmits<{ close: [] }>()
const store = useWorkspaceStore()

const eras = ref<string[]>([])

watch(() => store.root, async root => {
    if (!root || eras.value.length > 0) return
    try {
        const wv = await api.getWorldview(root)
        eras.value = wv.eras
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

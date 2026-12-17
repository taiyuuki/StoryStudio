// 一致性诊断定位 — DiagnosticsPanel 条目 → 正文片段 / 实体档案的跳转编排
//
// 诊断条目只有 fragmentId / entityId（无引文）：定位到片段后突出整个块，
// 不伪造行号也不拿空引文去匹配（引文定位见 useFragmentReveal）。
// 跳转全程带取消守卫：快速连点换目标、中途切书、场景切换失败时
// 静默放弃旧请求，绝不把高亮落到错误的目标上。
import { nextTick, ref } from 'vue'
import { ElMessage } from 'element-plus'
import { requestFragmentFocus } from './useFragmentReveal'
import { api } from '@/api/backend'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

// ── 实体档案打开总线（诊断 → 设定面板） ────────────────────

interface EntityProfileRequest {
    seq:      number
    entityId: string
}

const entityPending = ref<EntityProfileRequest | null>(null)
let entitySeq = 0

/** EntityPanel 消费：命中时切到对应类型页并选中该档案 */
export function useEntityProfile() {
    return { pending: entityPending }
}

// ── 诊断跳转 ──────────────────────────────────────────────

/** 连点取消令牌：新请求（片段或实体）使所有更早的在途跳转作废 */
let jumpSeq = 0

export function useDiagReveal() {
    const store = useWorkspaceStore()
    const ui = useUiStore()

    /** 过时判定：连点已换目标，或中途切了书 */
    function stale(mine: number, rootAtStart: string): boolean {
        return mine !== jumpSeq || store.root !== rootAtStart
    }

    /**
     * 定位到诊断涉及的正文片段：必要时经 store.selectScene 切场景，
     * 确认切换成功后才发整块聚焦（切换失败由 store 自行提示，这里不误跳）。
     */
    async function jumpToFragment(fragmentId: string): Promise<void> {
        if (!fragmentId || !store.root) return
        const mine = ++jumpSeq
        const rootAtStart = store.root

        let sceneId: string
        try {
            sceneId = await api.sceneOfFragment(rootAtStart, fragmentId)
        }
        catch(err) {
            ElMessage.error(`定位失败：${(err as Error).message}`)

            return
        }
        if (stale(mine, rootAtStart)) return

        // 就在当前场景：更早的在途切换（含连点前一次定位发起的）不得随后落地，
        // 否则高亮留在本场景、编辑器却被旧读带走
        if (store.scene?.id === sceneId) store.cancelNavigation()

        // 片段不在当前场景：走工作台现有切换入口，等编辑器挂载完再定位
        else {
            await store.selectScene(sceneId)
            await nextTick()
        }
        if (stale(mine, rootAtStart)) return
        if (store.scene?.id !== sceneId) return

        requestFragmentFocus(fragmentId)
    }

    /** 打开诊断涉及的实体档案（经右栏设定面板现有流程，切页并选中） */
    async function openEntity(entityId: string): Promise<void> {
        if (!entityId || !store.root) return
        const target = store.ws?.entities.find(e => e.id === entityId)
        if (!target) {
            ElMessage.warning('该设定已不存在，可能已被删除')

            return
        }
        const mine = ++jumpSeq
        const rootAtStart = store.root

        // 面板先挂载（未激活时 EntityPanel 不在树上），watch 才接得到请求
        ui.activePanel = 'entities'
        await nextTick()
        if (stale(mine, rootAtStart)) return

        entityPending.value = { seq: ++entitySeq, entityId }
    }

    return { jumpToFragment, openEntity }
}

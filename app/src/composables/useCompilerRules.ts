// 诊断规则管理 — 面板状态编排
//
// 后端（compiler_rules / set_compiler_rule 命令）按 config/compiler.toml 的
// 真实合并语义给出每条规则的生效级别。这里只做三件事：
//   1. 按需加载列表（面板展开时才拉）；
//   2. 关闭/恢复一条规则，成功后立即重编译（诊断面板要同步新结果）；
//   3. 旧项目响应不污染新项目：root 在响应回来前变了就整组丢弃。
// 读写失败（损坏文件 / 权限）进 configError 给面板展示，不假装成功。
import { ref, watch } from 'vue'
import { type CompilerRuleDto, api } from '@/api/backend'
import { useWorkspaceStore } from '@/stores/workspace'

export function useCompilerRules() {
    const store = useWorkspaceStore()

    /** 全部可配规则（含当前无命中、已禁用的） */
    const rules = ref<CompilerRuleDto[]>([])
    const loading = ref(false)
    /** 正在切换的规则 ID（null = 空闲） */
    const toggling = ref<string | null>(null)
    /** 读/写失败信息（空 = 正常）；损坏文件时列表不可用 */
    const configError = ref('')

    async function load(): Promise<void> {
        const rootAtCall = store.root
        if (!rootAtCall) {
            rules.value = []
            return
        }
        loading.value = true
        configError.value = ''
        try {
            const list = await api.compilerRules(rootAtCall)
            if (store.root !== rootAtCall) return          // 旧项目响应：丢弃
            rules.value = list
        }
        catch(err) {
            if (store.root !== rootAtCall) return
            rules.value = []
            configError.value = (err as Error).message
        }
        finally {
            loading.value = false
        }
    }

    /** 关闭 / 恢复一条规则；成功 → 更新列表并立即重编译 */
    async function setEnabled(id: string, enabled: boolean): Promise<void> {
        const rootAtCall = store.root
        if (!rootAtCall || toggling.value) return
        toggling.value = id
        configError.value = ''
        try {
            const list = await api.setCompilerRule(rootAtCall, id, enabled)
            if (store.root !== rootAtCall) return          // 旧项目响应：丢弃
            rules.value = list
            await store.runCompile()                       // 切换后立即重编译
        }
        catch(err) {
            if (store.root !== rootAtCall) return
            configError.value = (err as Error).message
            // 静默回读：让列表回到真实状态，但保留上面的写失败信息可见
            const list = await api.compilerRules(rootAtCall).catch(() => null)
            if (list !== null && store.root === rootAtCall) rules.value = list
        }
        finally {
            toggling.value = null
        }
    }

    // 换项目自动重查（按需：面板不展开不拉，展开期间切项目也不会留旧数据）
    watch(() => store.root, () => void load())

    return { rules, loading, toggling, configError, load, setEnabled }
}

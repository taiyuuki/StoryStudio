// 单条诊断忽略的交互流 — 诊断面板与时间线卡片共用
//
// 只封装「原因必填的弹窗 + 发起时绑定项目 root」这一段；匹配 / 吞掉与
// 可忽略性全部由后端按稳定键裁定（store.ignoreDiagnostic），前端不自行判断。
import { ElMessageBox } from 'element-plus'
import type { DiagDto } from '@/api/backend'
import { useWorkspaceStore } from '@/stores/workspace'

export function useDiagIgnore() {
    const store = useWorkspaceStore()

    /** 忽略这一条（RFC-0005 §6）：要求填写非空原因；取消不做事。
     *  忽略是独立按钮，不触发定位/跳转。原因弹窗跨 await：发起时绑定项目，
     *  确认时项目已切换则不提交（不写向别的书）。 */
    async function askIgnore(d: DiagDto): Promise<void> {
        if (!d.ignorable || store.ignoringBusy) return
        const boundRoot = store.root
        let reason: string
        try {
            const { value } = await ElMessageBox.prompt(
                `忽略后不再报告这一条（规则与其余问题不受影响）：${d.message}`,
                '忽略这条诊断',
                {
                    confirmButtonText: '忽略',
                    cancelButtonText:  '取消',
                    inputPlaceholder:  '必填：为什么可以忽略（例：长线伏笔，末卷统一回收）',
                    inputValue:        '',
                    inputValidator:    (v: string) => v?.trim() ? true : '请填写忽略原因',
                },
            )
            reason = value
        }
        catch {

            // 用户取消：什么都不做
            return
        }
        await store.ignoreDiagnostic(d, reason, boundRoot)
    }

    return { askIgnore }
}

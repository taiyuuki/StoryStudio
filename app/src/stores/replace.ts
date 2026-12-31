// 全书查找替换 — 状态与编排
//
// 分工：匹配、替换计算、计划校验、事务写入、撤销全部在 Rust（replace_engine /
// replace_batch）；这里只管「看哪些、选哪些、什么时候预览 / 执行、怎么把结果
// 接回编辑器」。计划留在后端（planId），前端从不传路径、偏移或正文。
//
// 安全规则（与后端的事务语义配套，缺一不可）：
// - 条件一变（查找 / 替换 / 大小写 / 正则 / 范围）预览立即失效（同步清场），
//   旧计划不可能被执行；执行只认当前 planId；
// - 受影响片段在本地有未保存草稿 / 保存中 / 冲突 / 保存失败时阻止提交并说明
//   （draftStateOf），后端写闸内的指纹复核是第二道防线；
// - 回执落地前三重守卫：请求序号（同会话逆序回执）、会话纪元（换书 / 同路径
//   重开）、发起时的 root。切书后在途的执行照常在该项目盘面完成，但回执不落地；
// - 批量写入前先给受影响片段记外部重置代数（armExternalReset）：编辑器看到正文
//   变化就重置撤销栈，Ctrl/Cmd+Z 不会把替换前的正文写回去；
// - 预览返回 stale（预览后被选中的片段在盘上变了）→ 标记过期并列出片段，
//   界面要求重新预览，不允许带着旧计划再提交。
import { defineStore } from 'pinia'
import { computed, reactive, ref, shallowRef, watch } from 'vue'
import { ElMessage } from 'element-plus'
import { useWorkspaceStore } from './workspace'
import type { SaveState } from '@/stores/fragmentSaves'
import type {
    BatchDetailDto,
    BatchSummaryDto,
    ExecuteOutcomeDto,
    MatchOptionsDto,
    PlanMatchDto,
    RecoverActionDto,
    RecoverOutcomeDto,
    ReplacePlanDto,
    ReplaceScopeDto,
    UndoOutcomeDto,
} from '@/api/backend'
import { api } from '@/api/backend'

/** 条件变化后自动重新预览的防抖（毫秒） */
const PREVIEW_DEBOUNCE_MS = 400

/** 左侧分布树的节点：卷 → 章 → 片段，带命中数与勾选数 */
export interface ReplaceGroupNode {
    key:   string
    level: 'chapter' | 'fragment' | 'volume'
    label: string

    /** 卷序号（0 = 未分卷）/ 章节阅读序号 / 0；片段层为片段内命中数 */
    order:    number
    total:    number
    selected: number

    /** 应用后正文真的会变的命中数（changes = false 的片段不算） */
    changes:  number
    children: ReplaceGroupNode[]
}

/** 被本地草稿阻止执行的片段及原因 */
export interface ReplaceBlock {
    ids:    string[]
    states: Record<string, SaveState>
    reason: string
}

type GroupLevel = 'chapter' | 'fragment' | 'volume'

export const useReplaceStore = defineStore('replace', () => {
    const workspace = useWorkspaceStore()

    // ── 条件 ────────────────────────────────────────────────
    const query = ref('')
    const replacement = ref('')
    const caseSensitive = ref(false)
    const regex = ref(false)
    const scope = ref<ReplaceScopeDto>({ kind: 'all' })

    // ── 预览 ────────────────────────────────────────────────
    /** 当前有效的计划（条件一变即清空；stale 时保留供界面标出过期片段） */
    const plan = shallowRef<ReplacePlanDto | null>(null)
    const previewing = ref(false)

    /** 预览失败信息（空 = 正常）：空查找 / 正则语法错误 / 零长度匹配等 */
    const previewError = ref('')

    // ── 选择（预览成功即全选；勾选只针对当前计划） ──────────────
    const selectedIds = reactive(new Set<string>())

    // ── 游标（上一个 / 下一个） ───────────────────────────────
    const currentId = ref<string | null>(null)

    // ── 执行 ────────────────────────────────────────────────
    /** 预览后被选中的片段在盘上变了：必须重新预览 */
    const stale = ref(false)
    const staleFragmentIds = ref<string[]>([])
    const executing = ref(false)

    /** 最近一次执行的结果（applied → 结果面板；failed → 失败说明） */
    const lastOutcome = shallowRef<ExecuteOutcomeDto | null>(null)

    /** 正在撤销 / 恢复的批次 ID（null = 空闲） */
    const busyBatchId = ref<string | null>(null)

    // ── 历史 ────────────────────────────────────────────────
    const history = shallowRef<BatchSummaryDto[]>([])
    const historyLoading = ref(false)
    const historyError = ref('')

    // ── 派生 ────────────────────────────────────────────────
    const matches = computed<PlanMatchDto[]>(() => plan.value?.matches ?? [])
    const matchById = computed(() => new Map(matches.value.map(m => [m.id, m])))
    const fragmentById = computed(() => new Map((plan.value?.fragments ?? []).map(f => [f.fragmentId, f])))
    const selectedCount = computed(() => selectedIds.size)
    const currentIndex = computed(() => matches.value.findIndex(m => m.id === currentId.value))
    const allSelected = computed(() => matches.value.length > 0 && selectedCount.value === matches.value.length)

    /** 被选中命中所在的片段 ID（去重，阅读序） */
    const selectedFragmentIds = computed<string[]>(() => {
        const ids: string[] = []
        for (const f of plan.value?.fragments ?? []) {
            for (let i = 0; i < f.matchCount; i++) {
                if (selectedIds.has(`${f.fragmentId}#${i}`)) {
                    ids.push(f.fragmentId)
                    break
                }
            }
        }

        return ids
    })

    /** 会被真正改写的片段：被选中、且替换后正文会变 */
    const selectedChangedFragmentIds = computed<string[]>(() =>
        selectedFragmentIds.value.filter(id => fragmentById.value.get(id)?.changes))

    /** 确认提示的影响范围 */
    const impact = computed(() => {
        const frags = selectedChangedFragmentIds.value.map(id => fragmentById.value.get(id)).filter(f => f !== undefined)

        return {
            matches:   [...selectedIds].filter(id => fragmentById.value.get(matchById.value.get(id)?.fragmentId ?? '')?.changes).length,
            fragments: frags.length,
            chapters:  new Set(frags.map(f => f.chapterId)).size,
        }
    })

    /** 本地草稿阻止执行的片段 */
    const block = computed<ReplaceBlock | null>(() => {
        const ids = selectedFragmentIds.value
        if (ids.length === 0 || !workspace.root) return null
        const states: Record<string, SaveState> = {}
        for (const id of ids) {
            const state = workspace.draftStateOf(id)
            if (state) states[id] = state
        }
        const entries = Object.entries(states)
        if (entries.length === 0) return null
        const conflicts = entries.filter(([, s]) => s === 'conflict').length
        const saving = entries.filter(([, s]) => s === 'saving').length
        const reason = conflicts
            ? `有 ${conflicts} 个片段存在未解决的修改冲突，请先处理`
            : saving
                ? `有 ${saving} 个片段正在保存，请稍候再试`
                : `有 ${entries.length} 个片段存在未保存的修改，请先保存或处理后再替换`

        return { ids: entries.map(([id]) => id), states, reason }
    })

    const canExecute = computed(() =>
        plan.value !== null
        && !stale.value
        && !executing.value
        && selectedCount.value > 0
        && block.value === null
        && impact.value.matches > 0)

    /** 卷 → 章 → 片段的分布树（卷序号升序、未分卷殿后；章 / 片段按阅读序） */
    const groups = computed<ReplaceGroupNode[]>(() => {
        const frags = plan.value?.fragments ?? []
        const selByFrag = new Map<string, number>()
        for (const id of selectedIds) {
            const fid = id.slice(0, id.lastIndexOf('#'))
            selByFrag.set(fid, (selByFrag.get(fid) ?? 0) + 1)
        }
        const volumeMap = new Map<number, ReplaceGroupNode>()
        for (const f of frags) {
            const selected = selByFrag.get(f.fragmentId) ?? 0
            const changes = f.changes ? f.matchCount : 0
            let vol = volumeMap.get(f.volumeOrder)
            if (!vol) {
                vol = {
                    key:      String(f.volumeOrder),
                    level:    'volume',
                    label:    f.volumeName ?? '未分卷',
                    order:    f.volumeOrder,
                    total:    0,
                    selected: 0,
                    changes:  0,
                    children: [],
                }
                volumeMap.set(f.volumeOrder, vol)
            }
            let ch = vol.children.find(c => c.key === f.chapterId)
            if (!ch) {
                ch = {
                    key:      f.chapterId,
                    level:    'chapter',
                    label:    `第${f.chapterNo}章 ${f.chapterTitle}`,
                    order:    f.chapterNo,
                    total:    0,
                    selected: 0,
                    changes:  0,
                    children: [],
                }
                vol.children.push(ch)
            }
            const node: ReplaceGroupNode = {
                key:      f.fragmentId,
                level:    'fragment',
                label:    f.sceneTitle ? `${f.sceneTitle} · 第${f.sceneNo}场` : `第${f.sceneNo}场`,
                order:    f.matchCount,
                total:    f.matchCount,
                selected,
                changes,
                children: [],
            }
            ch.children.push(node)
            ch.total += f.matchCount
            ch.selected += selected
            ch.changes += changes
            vol.total += f.matchCount
            vol.selected += selected
            vol.changes += changes
        }

        return [...volumeMap.values()].sort((a, b) => {
            if (a.order === 0) return 1
            if (b.order === 0) return -1

            return a.order - b.order
        })
    })

    // ── 加载编排（请求序号 + 会话纪元 + 发起时 root） ─────────
    let seq = 0
    let epoch = 0
    watch(
        [() => workspace.root, () => workspace.sessionVersion],
        () => { epoch++ },
        { flush: 'sync' },
    )

    const optionsNow = (): MatchOptionsDto => ({
        query:         query.value,
        replacement:   replacement.value,
        caseSensitive: caseSensitive.value,
        regex:         regex.value,
    })
    const scopeKey = (s: ReplaceScopeDto): string => JSON.stringify(s)

    /** 预览立即失效：清空计划、勾选、游标、过期标记与上次结果；在途回执作废。
     *  等待态一并复位——被作废的回执走不到 finally 的复位分支（current() 已假），
     *  不在这里清，界面直接调 invalidate（如取消 / 关面板）就会永远转圈 */
    function invalidate(): void {
        seq++
        plan.value = null
        selectedIds.clear()
        currentId.value = null
        stale.value = false
        staleFragmentIds.value = []
        lastOutcome.value = null
        previewError.value = ''
        previewing.value = false
    }

    let previewTimer: ReturnType<typeof setTimeout> | null = null

    /** 条件变化：立即失效，防抖后自动重新预览（查找内容为空就不预览） */
    function conditionsChanged(): void {
        invalidate()
        if (previewTimer) clearTimeout(previewTimer)
        if (!query.value.trim()) return
        previewTimer = setTimeout(() => {
            previewTimer = null
            void runPreview()
        }, PREVIEW_DEBOUNCE_MS)
    }

    async function runPreview(): Promise<void> {
        const project = workspace.root
        if (!project || !query.value.trim()) return
        if (previewTimer) {
            clearTimeout(previewTimer)
            previewTimer = null
        }
        const request = ++seq
        const sessionAtCall = epoch
        const options = optionsNow()
        const scopeAtCall = scope.value
        const current = () =>
            workspace.root === project && sessionAtCall === epoch && request === seq
        previewing.value = true
        try {
            const data = await api.replacePreview(project, options, scopeAtCall)
            if (!current()) return

            // 等待期间条件又变了：invalidate 已清场并顶掉序号，这里只是双保险
            if (scopeKey(scope.value) !== scopeKey(scopeAtCall) || JSON.stringify(optionsNow()) !== JSON.stringify(options)) return
            plan.value = data
            previewError.value = ''
            stale.value = false
            staleFragmentIds.value = []
            lastOutcome.value = null
            selectedIds.clear()
            for (const m of data.matches) selectedIds.add(m.id)
            currentId.value = data.matches[0]?.id ?? null
        }
        catch(err) {
            if (!current()) return
            previewError.value = (err as Error).message
            plan.value = null
            selectedIds.clear()
            currentId.value = null
        }
        finally {
            if (current()) previewing.value = false
        }
    }

    // ── 会话切换：换了项目或同路径重开 → 全部重置（范围里的章节 / 场景 ID 属于旧书） ──
    watch([() => workspace.root, () => workspace.sessionVersion], () => {
        if (previewTimer) {
            clearTimeout(previewTimer)
            previewTimer = null
        }
        invalidate()
        query.value = ''
        replacement.value = ''
        caseSensitive.value = false
        regex.value = false
        scope.value = { kind: 'all' }
        history.value = []
        historyError.value = ''
        historyLoading.value = false
        busyBatchId.value = null
        executing.value = false
        previewing.value = false
    })

    // ── 条件动作 ────────────────────────────────────────────
    function setConditions(next: Partial<MatchOptionsDto>): void {
        if (next.query !== undefined) query.value = next.query
        if (next.replacement !== undefined) replacement.value = next.replacement
        if (next.caseSensitive !== undefined) caseSensitive.value = next.caseSensitive
        if (next.regex !== undefined) regex.value = next.regex
        conditionsChanged()
    }

    function setScope(next: ReplaceScopeDto): void {
        if (scopeKey(next) === scopeKey(scope.value)) return
        scope.value = next
        conditionsChanged()
    }

    // ── 选择动作 ────────────────────────────────────────────
    function toggleMatch(id: string, on?: boolean): void {
        const target = on ?? !selectedIds.has(id)
        if (target) selectedIds.add(id)
        else selectedIds.delete(id)
    }

    function selectAll(): void {
        selectedIds.clear()
        for (const m of matches.value) selectedIds.add(m.id)
    }

    function selectNone(): void {
        selectedIds.clear()
    }

    /** 按卷序号 / 章节 ID / 片段 ID 整组勾选或取消 */
    function selectGroup(level: GroupLevel, key: string, on: boolean): void {
        for (const f of plan.value?.fragments ?? []) {
            const hit = level === 'volume' ? String(f.volumeOrder) === key
                : level === 'chapter' ? f.chapterId === key
                    : f.fragmentId === key
            if (!hit) continue
            for (let i = 0; i < f.matchCount; i++) {
                const id = `${f.fragmentId}#${i}`
                if (on) selectedIds.add(id)
                else selectedIds.delete(id)
            }
            if (level === 'fragment') break
        }
    }

    // ── 游标动作 ────────────────────────────────────────────
    function setCurrent(id: string | null): void {
        currentId.value = id
    }

    /** 下一条（已到末尾返回 false 且不动） */
    function next(): boolean {
        const i = currentIndex.value
        if (i < 0 || i + 1 >= matches.value.length) return false
        currentId.value = matches.value[i + 1]!.id

        return true
    }

    /** 上一条（已在第一条返回 false 且不动） */
    function prev(): boolean {
        const i = currentIndex.value
        if (i <= 0) return false
        currentId.value = matches.value[i - 1]!.id

        return true
    }

    // ── 执行 ────────────────────────────────────────────────
    /** 被本地草稿阻止时抛给界面的原因（按钮禁用态的说明） */
    const blockReason = computed(() => block.value?.reason ?? '')

    /** 执行批量替换。只传 planId 与勾选项（全选时传 null）；成功后同步编辑器并
     *  清空计划（计划已消耗），stale 时标记过期片段，失败时保留后端给的真实状态 */
    async function execute(): Promise<ExecuteOutcomeDto | null> {
        if (!canExecute.value || !workspace.root || !plan.value) return null
        const project = workspace.root
        const sessionAtCall = epoch
        const planId = plan.value.planId
        const matchIds = allSelected.value ? null : [...selectedIds]
        const affected = selectedChangedFragmentIds.value
        executing.value = true
        workspace.armExternalReset(affected)
        try {
            const outcome = await api.replaceExecute(project, planId, matchIds)

            // 切书 / 同路径重开：批次已在原项目盘面落定（历史里可见），回执不落地
            if (workspace.root !== project || sessionAtCall !== epoch) return null
            if (outcome.status === 'applied') {
                workspace.afterExternalBatchWrite(outcome.changedFragmentIds)
                invalidate()
                lastOutcome.value = outcome
                void loadHistory()
            }
            else if (outcome.status === 'stale') {
                workspace.disarmExternalReset(affected)
                stale.value = true
                staleFragmentIds.value = outcome.changedFragmentIds
            }
            else {

                // 失败：可能全部回滚（盘面未变）也可能停在需恢复的状态——
                // 没写成的片段撤掉标记，写过的留给监听到的正文变化去消耗
                const written = outcome.batch?.state === 'failedPartial'
                if (!written) workspace.disarmExternalReset(affected)
                lastOutcome.value = outcome
                void loadHistory()
            }

            return outcome
        }
        catch(err) {
            if (workspace.root === project && sessionAtCall === epoch) {
                workspace.disarmExternalReset(affected)
                ElMessage.error((err as Error).message)
            }

            return null
        }
        finally {
            if (workspace.root === project && sessionAtCall === epoch) executing.value = false
        }
    }

    // ── 历史 / 撤销 / 恢复 ──────────────────────────────────
    async function loadHistory(): Promise<void> {
        const project = workspace.root
        if (!project) return
        const sessionAtCall = epoch
        historyLoading.value = true
        try {
            const data = await api.replaceBatches(project)
            if (workspace.root !== project || sessionAtCall !== epoch) return
            history.value = data
            historyError.value = ''
        }
        catch(err) {
            if (workspace.root !== project || sessionAtCall !== epoch) return
            historyError.value = (err as Error).message
        }
        finally {
            if (workspace.root === project && sessionAtCall === epoch) historyLoading.value = false
        }
    }

    async function loadBatchDetail(batchId: string): Promise<BatchDetailDto | null> {
        const project = workspace.root
        if (!project) return null
        const sessionAtCall = epoch
        try {
            const data = await api.replaceBatchDetail(project, batchId)
            if (workspace.root !== project || sessionAtCall !== epoch) return null

            return data
        }
        catch(err) {
            if (workspace.root === project && sessionAtCall === epoch) ElMessage.error((err as Error).message)

            return null
        }
    }

    /** 撤销 / 恢复的共同流程：先占住互斥 → 取详情拿到受影响片段 → 记外部重置
     *  代数 → 发请求 → 成功后主动刷新。冲突与失败时盘面未变，撤掉标记 */
    async function applyBatchOperation<T extends RecoverOutcomeDto | UndoOutcomeDto>(
        batchId: string,
        request: (project: string) => Promise<T>,
    ): Promise<T | null> {
        const project = workspace.root
        if (!project || busyBatchId.value) return null

        // busyBatchId 是在途互斥：取详情有 await 窗口，若等详情回来才占锁，
        // 第二次调用能从窗口里溜进去，两笔撤销 / 恢复同时发出（回执互相覆盖）
        busyBatchId.value = batchId
        const sessionAtCall = epoch
        let affected: string[] = []
        try {
            const detail = await loadBatchDetail(batchId)
            if (!detail || workspace.root !== project || sessionAtCall !== epoch) return null
            affected = detail.fragments.map(f => f.fragmentId)
            workspace.armExternalReset(affected)
            const outcome = await request(project)
            if (workspace.root !== project || sessionAtCall !== epoch) return null
            if (outcome.status === 'undone' || outcome.status === 'recovered') {
                workspace.afterExternalBatchWrite(outcome.changedFragmentIds)
                workspace.disarmExternalReset(affected.filter(id => !outcome.changedFragmentIds.includes(id)))
                lastOutcome.value = null
            }
            else {
                workspace.disarmExternalReset(affected)
            }
            void loadHistory()

            return outcome
        }
        catch(err) {
            if (workspace.root === project && sessionAtCall === epoch) {
                workspace.disarmExternalReset(affected)
                ElMessage.error((err as Error).message)
            }

            return null
        }
        finally {
            if (workspace.root === project && sessionAtCall === epoch) busyBatchId.value = null
        }
    }

    async function undo(batchId: string): Promise<UndoOutcomeDto | null> {
        return applyBatchOperation(batchId, project => api.replaceUndo(project, batchId))
    }

    async function recover(batchId: string, action: RecoverActionDto): Promise<RecoverOutcomeDto | null> {
        return applyBatchOperation(batchId, project => api.replaceRecover(project, batchId, action))
    }

    return {
        query,
        replacement,
        caseSensitive,
        regex,
        scope,
        plan,
        previewing,
        previewError,
        selectedIds,
        selectedCount,
        selectedFragmentIds,
        selectedChangedFragmentIds,
        allSelected,
        currentId,
        currentIndex,
        stale,
        staleFragmentIds,
        executing,
        lastOutcome,
        busyBatchId,
        history,
        historyLoading,
        historyError,
        matchById,
        fragmentById,
        impact,
        block,
        blockReason,
        canExecute,
        groups,
        invalidate,
        runPreview,
        setConditions,
        setScope,
        toggleMatch,
        selectAll,
        selectNone,
        selectGroup,
        setCurrent,
        next,
        prev,
        execute,
        loadHistory,
        loadBatchDetail,
        undo,
        recover,
    }
})

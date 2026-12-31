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
//   （draftStateOf），后端写闸内的指纹复核是第二道防线；撤销 / 恢复对「即将改写
//   的片段」过同一道防线（batchBlocks，按批次 + 动作记录），不会改写的片段有
//   草稿不拦；prepareBatchOperations 只查不发，让按钮在点击前就禁用；
// - 统计与阻断只认「真的会变」的命中：matched 与 replaced 不同才算（忽略大小写
//   把 alpha 换成 Alpha 时，原文已是 Alpha 的命中不写入）；
// - 两步确认绑定 selectionKey（计划 ID + 排序后的选中 ID），计划或勾选一变确认
//   即作废（组件侧 watch 退场，store 提供指纹）；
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

/** 批次操作的种类：撤销、续做（恢复 complete）、回退（恢复 rollback） */
export type BatchOperationKind = 'complete' | 'rollback' | 'undo'

/** 撤销 / 恢复被本地草稿阻止的记录：批次 + 动作 + 即将被改写的片段与原因。
 *  同一批次的不同动作互不影响——回退会被拦不代表续做也会被拦 */
export interface BatchBlock {
    batchId: string
    kind:    BatchOperationKind
    ids:     string[]
    states:  Record<string, SaveState>
    reason:  string
}

type GroupLevel = 'chapter' | 'fragment' | 'volume'

/** 与执行阻断同款的文案：冲突 > 保存中 > 未保存 */
function blockReasonOf(states: Record<string, SaveState>): string {
    const entries = Object.entries(states)
    const conflicts = entries.filter(([, s]) => s === 'conflict').length
    const saving = entries.filter(([, s]) => s === 'saving').length

    return conflicts
        ? `有 ${conflicts} 个片段存在未解决的修改冲突，请先处理`
        : saving
            ? `有 ${saving} 个片段正在保存，请稍候再试`
            : `有 ${entries.length} 个片段存在未保存的修改，请先保存或处理后再替换`
}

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

    /** 撤销 / 恢复被本地草稿阻止的记录（键 `${batchId}:${kind}`）。同批次同动作
     *  重试时重新核对；会话切换时清空；被阻止的片段草稿处理完（不再有草稿）后
     *  也自动解除，按钮不至于永远禁用 */
    const batchBlocks = reactive(new Map<string, BatchBlock>())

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

    /** 被选中、且这条命中真的会改写正文的命中 ID 集合（matched 与 replaced 不同才算；
     *  忽略大小写把 alpha 换成 Alpha 时，原文已是 Alpha 的命中并不改动） */
    const selectedChangedMatchIds = computed<Set<string>>(() => {
        const ids = new Set<string>()
        for (const m of matches.value) {
            if (m.matched !== m.replaced && selectedIds.has(m.id)) ids.add(m.id)
        }

        return ids
    })

    /** 会被真正改写的片段：至少有一条「被选中且会变」的命中 */
    const selectedChangedFragmentIds = computed<string[]>(() => {
        const ids: string[] = []
        for (const f of plan.value?.fragments ?? []) {
            for (let i = 0; i < f.matchCount; i++) {
                if (selectedChangedMatchIds.value.has(`${f.fragmentId}#${i}`)) {
                    ids.push(f.fragmentId)
                    break
                }
            }
        }

        return ids
    })

    /** 确认提示的影响范围 */
    const impact = computed(() => {
        const frags = selectedChangedFragmentIds.value.map(id => fragmentById.value.get(id)).filter(f => f !== undefined)

        return {
            matches:   selectedChangedMatchIds.value.size,
            fragments: frags.length,
            chapters:  new Set(frags.map(f => f.chapterId)).size,
        }
    })

    /** 本地草稿阻止执行的片段：只看会被真正改写的片段 */
    const block = computed<ReplaceBlock | null>(() => {
        const ids = selectedChangedFragmentIds.value
        if (ids.length === 0 || !workspace.root) return null
        const states: Record<string, SaveState> = {}
        for (const id of ids) {
            const state = workspace.draftStateOf(id)
            if (state) states[id] = state
        }
        const entries = Object.entries(states)
        if (entries.length === 0) return null

        return { ids: entries.map(([id]) => id), states, reason: blockReasonOf(states) }
    })

    /** 本次确认绑定的指纹：计划 ID + 排序后的选中 ID。计划或勾选一变，确认即作废 */
    const selectionKey = computed(() =>
        plan.value === null ? '' : `${plan.value.planId}\n${[...selectedIds].sort().join(',')}`)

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
        const changedByFrag = new Map<string, number>()
        for (const m of matches.value) {
            if (!selectedIds.has(m.id)) continue
            const fid = m.fragmentId
            selByFrag.set(fid, (selByFrag.get(fid) ?? 0) + 1)
            if (m.matched !== m.replaced) changedByFrag.set(fid, (changedByFrag.get(fid) ?? 0) + 1)
        }
        const volumeMap = new Map<number, ReplaceGroupNode>()
        for (const f of frags) {
            const selected = selByFrag.get(f.fragmentId) ?? 0
            const changes = changedByFrag.get(f.fragmentId) ?? 0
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
        batchBlocks.clear()
        executing.value = false
        previewing.value = false
    })

    // 草稿一变就核对阻止记录：被阻止的片段都不再有草稿（已保存 / 已处理）→ 解除
    watch(() => workspace.fragmentSave, () => {
        if (batchBlocks.size === 0) return
        for (const [key, blocked] of batchBlocks) {
            if (blocked.ids.every(id => workspace.draftStateOf(id) === null)) batchBlocks.delete(key)
        }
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

    async function loadBatchDetail(batchId: string, silent = false): Promise<BatchDetailDto | null> {
        const project = workspace.root
        if (!project) return null
        const sessionAtCall = epoch
        try {
            const data = await api.replaceBatchDetail(project, batchId)
            if (workspace.root !== project || sessionAtCall !== epoch) return null

            return data
        }
        catch(err) {
            if (!silent && workspace.root === project && sessionAtCall === epoch) ElMessage.error((err as Error).message)

            return null
        }
    }

    /** 撤销 / 恢复即将改写的片段：撤销把批次里每个片段都写回 before；恢复
     *  complete 只继续写 pending 的，rollback 只回退 written 的 */
    function willWriteOf(detail: BatchDetailDto, kind: BatchOperationKind): string[] {
        if (kind === 'undo') return detail.fragments.map(f => f.fragmentId)
        const target = kind === 'complete' ? 'pending' : 'written'

        return detail.fragments.filter(f => f.status === target).map(f => f.fragmentId)
    }

    /** willWrite 片段里处于未落盘状态的草稿（null = 全部干净，可以写） */
    function draftStatesOf(willWriteIds: string[]): Record<string, SaveState> | null {
        const states: Record<string, SaveState> = {}
        for (const id of willWriteIds) {
            const state = workspace.draftStateOf(id)
            if (state) states[id] = state
        }

        return Object.keys(states).length > 0 ? states : null
    }

    /** 只查不发：取一次批次详情，对每个动作算「即将改写的片段」并核对草稿，命中
     *  就把阻止记录写进 batchBlocks（不记代、不发请求）。界面用它把按钮提前置为
     *  禁用；真正发起时 applyBatchOperation 还会再核对一次（点击间隙可能出现草稿） */
    async function prepareBatchOperations(batchId: string, kinds: BatchOperationKind[]): Promise<void> {
        const project = workspace.root
        if (!project || busyBatchId.value || kinds.length === 0) return
        const sessionAtCall = epoch
        const detail = await loadBatchDetail(batchId, true)
        if (!detail || workspace.root !== project || sessionAtCall !== epoch) return
        for (const kind of kinds) {
            const states = draftStatesOf(willWriteOf(detail, kind))
            if (states === null) continue
            batchBlocks.set(`${batchId}:${kind}`, {
                batchId,
                kind,
                ids:    Object.keys(states),
                states,
                reason: blockReasonOf(states),
            })
        }
    }

    /** 撤销 / 恢复的共同流程：先占住互斥 → 取详情算出「即将改写的片段」→ 草稿
     *  防线（有未保存 / 保存中 / 冲突 / 失败的草稿就不记代、不发请求）→ 只给会改写
     *  的片段记外部重置代数 → 发请求 → 成功后主动刷新。冲突与失败时按 failureDetail
     *  指定的批次重拉详情：written / rolledBack 是本次真的改过盘面的片段，保留代数
     *  并同步；其余撤掉。返回 null 表示这次失败没有批次可查（盘面未动） */
    async function applyBatchOperation<T extends RecoverOutcomeDto | UndoOutcomeDto>(
        batchId: string,
        kind: BatchOperationKind,
        request: (project: string) => Promise<T>,
        willWrite: (detail: BatchDetailDto) => string[],
        failureDetail: (outcome: T) => string | null,
    ): Promise<T | null> {
        const project = workspace.root
        if (!project || busyBatchId.value) return null

        // 新一轮操作：同批次同动作的旧阻止记录作废。不同动作互不影响——
        // 回退被拦不代表续做也会被拦，反过来也一样
        batchBlocks.delete(`${batchId}:${kind}`)

        // busyBatchId 是在途互斥：取详情有 await 窗口，若等详情回来才占锁，
        // 第二次调用能从窗口里溜进去，两笔撤销 / 恢复同时发出（回执互相覆盖）
        busyBatchId.value = batchId
        const sessionAtCall = epoch
        let willWriteIds: string[] = []
        try {
            const detail = await loadBatchDetail(batchId)
            if (!detail || workspace.root !== project || sessionAtCall !== epoch) return null
            willWriteIds = willWrite(detail)

            // 草稿防线：即将被这次操作改写的片段还有未落盘的稿子就先不执行——
            // 批量写入会把草稿直接顶掉。无关片段（不会被改写）有草稿不拦
            const states = draftStatesOf(willWriteIds)
            if (states !== null) {
                batchBlocks.set(`${batchId}:${kind}`, {
                    batchId,
                    kind,
                    ids:    Object.keys(states),
                    states,
                    reason: blockReasonOf(states),
                })

                return null
            }

            // 只给这次真的会写的片段记代（不会改写的片段没有正文变化要重置撤销栈）
            workspace.armExternalReset(willWriteIds)
            const outcome = await request(project)
            if (workspace.root !== project || sessionAtCall !== epoch) return null
            if (outcome.status === 'undone' || outcome.status === 'recovered') {
                workspace.afterExternalBatchWrite(outcome.changedFragmentIds)
                workspace.disarmExternalReset(willWriteIds.filter(id => !outcome.changedFragmentIds.includes(id)))
                lastOutcome.value = null
            }
            else {

                // conflict / failed：批次可能已经写了几个片段（恢复中途被外部改动
                // 撞上时批次仍未完成）。重拉 failureDetail 指定的批次详情：written /
                // rolledBack 是这次真的改过盘面的片段，走同步保留代数（编辑器看到
                // 新正文时重置撤销栈）；其余（含拉不到详情时全部）撤掉代数
                const detailBatchId = failureDetail(outcome)
                let touched: string[] = []
                if (detailBatchId !== null) {
                    const latest = await loadBatchDetail(detailBatchId)
                    if (latest) {
                        touched = latest.fragments
                            .filter(f => f.status === 'written' || f.status === 'rolledBack')
                            .map(f => f.fragmentId)
                    }
                }
                workspace.afterExternalBatchWrite(touched)
                workspace.disarmExternalReset(willWriteIds.filter(id => !touched.includes(id)))
            }
            void loadHistory()

            return outcome
        }
        catch(err) {
            if (workspace.root === project && sessionAtCall === epoch) {
                workspace.disarmExternalReset(willWriteIds)
                ElMessage.error((err as Error).message)
            }

            return null
        }
        finally {
            if (workspace.root === project && sessionAtCall === epoch) busyBatchId.value = null
        }
    }

    async function undo(batchId: string): Promise<UndoOutcomeDto | null> {
        return applyBatchOperation(
            batchId,
            'undo',
            project => api.replaceUndo(project, batchId),
            detail => willWriteOf(detail, 'undo'),

            // 撤销冲突 = 整笔未执行（盘面未动，原批次详情也不会反映撤销进度）；
            // 撤销失败带批次（撤销批次写到一半）才拉撤销批次自己的详情
            outcome => outcome.status === 'failed' && outcome.batch !== null ? outcome.batch.id : null,
        )
    }

    async function recover(batchId: string, action: RecoverActionDto): Promise<RecoverOutcomeDto | null> {
        return applyBatchOperation(
            batchId,
            action,
            project => api.replaceRecover(project, batchId, action),
            detail => willWriteOf(detail, action),

            // 恢复在原批次内继续写：中途冲突（批次仍未完成）与失败带批次都拉原批次
            // 详情，片段状态就是恢复操作的写入进度
            outcome => outcome.status === 'failed' && outcome.batch !== null
                ? outcome.batch.id
                : outcome.status === 'conflict' ? batchId : null,
        )
    }

    /** 某批次某动作当前是否被草稿阻止（null = 未阻止） */
    function batchBlockFor(batchId: string, kind: BatchOperationKind): BatchBlock | null {
        return batchBlocks.get(`${batchId}:${kind}`) ?? null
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
        batchBlocks,
        batchBlockFor,
        history,
        historyLoading,
        historyError,
        matchById,
        fragmentById,
        impact,
        selectionKey,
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
        prepareBatchOperations,
        undo,
        recover,
    }
})

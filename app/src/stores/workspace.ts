// 工作区 — 项目数据编排（单一数据源，所有面板从这里读写）
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import { type FragmentDraft, type SaveState, countWords, useFragmentSaves } from './fragmentSaves'
import { useUiStore } from './ui'
import { useBookStore } from './book'
import type {
    ChapterDto,
    CompileDto,
    ConflictChoice,
    DeletedFragmentDto,
    DiagDto,
    EntityDto,
    EntityKind,
    FragmentDiffLineDto,
    FragmentDto,
    FragmentVersionDto,
    IgnoredDiagnosticDto,
    RelationDto,
    SceneDetailDto,
    SceneDto,
    ScenePatch,
    SceneWordsReportDto,
    ThreadDto,
    WatchStatusDto,
    WordStatsSummaryDto,
    WorkspaceDto,
} from '@/api/backend'
import { api, onFsChanged, onWatchState } from '@/api/backend'
import { useUndo } from '@/composables/useUndo'

// 循环依赖安全：useBookStore 只在本 store 的事件回调里延迟调用，
// book store 初始化也只在函数体内解引用本 store——两个 setup 都不会
// 在初始化路径上触发对方（见 busyWriting / watch(busyWriting)）

export type { SaveState } from './fragmentSaves'

/** 场景写动作的三态：saved=已落盘并在发起时的会话里生效；failed=后端拒绝（已提示，
 *  本地不动）；stale=回执到达时项目 / 会话已变（本地不动、不提示） */
type SceneWriteOutcome = 'failed' | 'saved' | 'stale'

/** 一次场景写入的事实。会话中途作废时，这次写入可能已经落进了原项目的文件，
 *  也可能根本没存下——onDisk 把这两种情况分开，「存了一半」的提醒据此决定给不给 */
interface SceneWrite {
    outcome: SceneWriteOutcome
    onDisk:  boolean
}

/** 场景设定表单两步保存的结果：saved=属性与时间都落盘；fields-failed / time-failed
 *  = 对应步骤被拒（已提示，表单留在原地）；stale=会话已变（第二步未发或未落地，
 *  表单随旧会话作废，不再有任何动作） */
export type SceneMetaSaveOutcome = 'fields-failed' | 'saved' | 'stale' | 'time-failed'

/** 场景切换的结果：成功 / 读取失败 / 被作废（更新的导航、取消导航、项目关闭或重开） */
export type SceneSelectResult = 'failed' | 'success' | 'superseded'

/** 实体保存的结果：saved=后端成功回执并已按回执更新发起会话的列表；failed=后端
 *  拒绝（已提示，本地不动）；superseded=回执跨越了项目 / 会话切换（本地不动、
 *  不提示、不计代；同路径重开时已触发一次文件事件重同步） */
export type EntitySaveResult = 'failed' | 'saved' | 'superseded'

/** 实体删除的结果：deleted=已删除并在发起会话生效；cancelled=用户取消确认；
 *  failed=后端拒绝（已提示，本地不动）；superseded=确认或回执跨越了项目 /
 *  会话切换（不发请求或本地不动、不提示、不计代） */
export type EntityDeleteResult = 'cancelled' | 'deleted' | 'failed' | 'superseded'

/** 实体合并的结果：merged=合并完成并已刷新发起会话；cancelled=用户取消确认；
 *  failed=后端拒绝（已提示）；superseded=确认或回执跨越了项目 / 会话切换
 *  （不发请求或本地不动、不提示） */
export type EntityMergeResult = 'cancelled' | 'failed' | 'merged' | 'superseded'

/** 内置观察者的展示名（实体观察者走 entityName 回落实体名） */
const BUILTIN_OBSERVERS: Record<string, string> = {
    reader:     '读者',
    author:     '作者',
    omniscient: '全知视角',
}

export const useWorkspaceStore = defineStore('workspace', () => {
    const ui = useUiStore()
    const { offerUndo } = useUndo()

    // ── 状态 ────────────────────────────────────────────────
    const root = ref('')
    const ws = ref<WorkspaceDto | null>(null)
    const scene = ref<SceneDetailDto | null>(null)
    const compileResult = shallowRef<CompileDto | null>(null)
    const loading = ref(false)
    const aiWriting = ref(false)

    const saves = useFragmentSaves(root, scene, () => {
        scheduleCompile()
        void refreshStats()

        // 手写落盘后章节树与全书字数立即跟上（不等文件监听）：只读当前场景
        // 的片段做一次定向字数同步，不扫全书
        void syncSceneWords(scene.value?.fragments.map(f => f.id) ?? [])
    })
    const { fragmentSave, conflicts, saveFragment, editFragment, draftFor } = saves

    // ── 冲突对话框 ────────────────────────────────────────
    /** 对话框针对的草稿；片段块的冲突标签与暂停草稿通知都能把它重开 */
    const conflictTarget = ref<FragmentDraft | null>(null)
    let conflictVersion = 0
    function openConflict(id: string): void {
        const d = draftFor(id)
        if (!d || d === conflictTarget.value) return
        conflictVersion++
        conflictTarget.value = d
    }
    function closeConflict(): void {
        if (!conflictTarget.value) return
        conflictVersion++
        conflictTarget.value = null
    }
    async function resolveConflict(
        id: string,
        choice: ConflictChoice,
        text: string,
        seen: string | null,
    ): Promise<'conflict' | 'failed' | 'resolved'> {
        const project = opening
        const view = navigation
        const dialog = conflictVersion
        const draft = draftFor(id)
        if (!draft || conflictTarget.value && conflictTarget.value !== draft) return 'failed'
        const sameView = () => project === opening && view === navigation
        const valid = () => sameView() && dialog === conflictVersion
        const result = await saves.resolveConflict(id, choice, text, seen, valid)
        if (result === 'resolved') {
            void refreshDeletedFragments()

            if (valid() && !draftFor(id)) {
                closeConflict()

                // 锚点、顺序等以盘面为准（正文基线已在 saves 内同步）
                const closed = conflictVersion
                void refreshSceneFromDisk(draft.sceneId, () => sameView() && closed === conflictVersion && !draftFor(id))
            }
        }

        return result
    }

    // ── 派生 ────────────────────────────────────────────────
    const characters = computed(() => ws.value?.entities.filter(e => e.kind === 'character') ?? [])
    const entityName = computed(() => {
        const map = new Map<string, string>()
        for (const e of ws.value?.entities ?? []) map.set(e.id, e.displayName)

        return (id: string) => map.get(id) ?? id
    })

    // 与片段 foot 的字数同口径（Rust count_words），不混用前端全字符统计
    const sceneWordCount = computed(() =>
        scene.value?.fragments.reduce((sum, f) => sum + (f.wordCount ?? 0), 0) ?? 0)

    /** 当前场景的草稿标注（写作进度看板的行内标记用）：有任何未保存片段时给
     *  实时字数——有草稿的片段按草稿正文的 countWords（f.wordCount 只在保存
     *  回执时更新，草稿期间仍是已保存口径，直接用会虚低），其余片段用已保存
     *  字数；null = 没有草稿。树 / 全书是磁盘口径（见 applySceneWords），这
     *  里故意把「正在写、还没存」的部分单独标出。纯 computed：只在草稿变化
     *  时重算，每次按键只算一个片段的字数，不触发任何请求，也不在进度看板
     *  的指纹里 */
    const draftWords = computed<number | null>(() => {
        const cur = scene.value
        if (!cur) return null
        let total = 0
        let hasDraft = false
        for (const f of cur.fragments) {
            const d = draftFor(f.id)
            if (d) {
                hasDraft = true
                total += countWords(d.local)
            }
            else {
                total += f.wordCount ?? 0
            }
        }

        return hasDraft ? total : null
    })
    const errorCount = computed(() => {
        const d = compileResult.value
        if (!d?.ok) return 0

        return d.diagnostics.filter(x => x.severity === 'error').length
    })
    const warningCount = computed(() => {
        const d = compileResult.value
        if (!d?.ok) return 0

        return d.diagnostics.filter(x => x.severity === 'warning').length
    })

    /** 当前编译被项目级单条忽略吞掉的非 Error 诊断数（后端应用后回传） */
    const ignoredCount = computed(() => compileResult.value?.ok ? compileResult.value.ignoredCount : 0)

    // ── 项目 ────────────────────────────────────────────────
    let opening = 0
    let navigation = 0
    let watching = 0

    // 会话纪元：openRoot 提交 / closeProject 各 +1。同一路径重开也换纪元，
    // 迟到响应（编译/例外表）与跨 await 的旧交互不得落进新会话。
    let session = 0

    /** 会话纪元的响应式镜像：别的 store / 组件据此判断「还是不是同一个会话」。
     *  只按 root 比较，同路径重开（GitPanel 恢复存档、首页再次打开同一本书）时拦不住 */
    const sessionVersion = ref(0)

    function nextSession(): void {
        session++
        sessionVersion.value++

        // 实体写入的票号与落地记录只服务本会话（回执排序、快照补丁，见
        // 「实体保存与整树刷新的顺序竞态」一段）：换会话一概清空。旧会话的
        // 记录不得补丁新会话的快照、不得压制新会话的保存落地
        entitySubmitSeq = 0
        entityAppliedTicket.clear()
        entityLandedSeq = 0
        entityWrites.clear()

        // 字数同步的按场景落地序号、刷新基准与补拉集合同理：旧会话的序号不得
        // 压制新会话的回执落地，旧刷新的在途标记不得拦截新会话的同步记账
        sceneWordsLanded.clear()
        refreshWordsFloor = 0
        refreshPendingWords.clear()
        refreshWordsActive = false

        // 外部重置代数同理：切书后旧会话在途批次的标记永远等不到回执来消耗
        // （回执不落地），而片段 ID 只在项目内唯一（f_0001 每本书都有）——
        // 残留的代数会让新书同 ID 片段的首次外部写入无谓重置撤销栈，一并清掉
        externalEpochs.clear()
    }

    async function openRoot(dir: string): Promise<boolean> {
        if (!saves.canLeave()) return false
        const request = ++opening
        loading.value = true
        try {
            const data = await api.openProject(dir)
            if (request !== opening || !saves.canLeave()) return false
            navigation++
            watching++
            nextSession()
            closeConflict()
            root.value = data.root
            saves.recover(data.root)
            ws.value = data
            scene.value = null
            compileResult.value = null
            ignoredDiagnostics.value = []
            ignoredListError.value = ''
            deletedFragments.value = []
            ui.rememberProject(data.root, data.name)

            // 同步本地时区（码字统计按本地日切日）；失败不影响打开
            api.statsSyncClock(data.root, new Date().getTimezoneOffset()).catch(() => {})

            // 优先回到上次编辑位置（首页「继续写作」直达）；场景已被删则回退首个场景
            const last = ui.lastScene[data.root]
            const target
                = last && data.chapters.some(ch => ch.scenes.some(sc => sc.id === last.sceneId))
                    ? last.sceneId
                    : data.chapters[0]?.scenes[0]?.id ?? null
            if (target) await selectScene(target)
            if (request !== opening) return false
            refreshDraftScenes(false)
            void runCompile()
            void refreshIgnored()
            void refreshStats()
            void refreshDeletedFragments()

            // MCP 服务跟随项目（工具注册表绑定项目目录）：已运行则重启指向新书，
            // 未运行但偏好开启则随项目自动启动；失败静默，不阻塞项目打开
            void mcpFollowProject(data.root)

            // 文件监听同样跟随项目（RFC-0019 §6.3），失败静默
            void watchFollowProject(data.root)

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
        finally {
            if (request === opening) loading.value = false
        }
    }

    // MCP 偏好键（设置页写入，与 SettingsView 保持一致）
    const MCP_PREF = { enabled: 'mcp.autoStart', port: 'mcp.port', readOnly: 'mcp.readOnly' } as const

    async function mcpFollowProject(newRoot: string): Promise<void> {
        try {
            const st = await api.mcpServerStatus()
            if (st.running) {
                await api.mcpServerStart(newRoot, st.port, st.readOnly)
            }
            else if (localStorage.getItem(MCP_PREF.enabled) === 'on') {
                const port = Number(localStorage.getItem(MCP_PREF.port) ?? 27520)
                const readOnly = localStorage.getItem(MCP_PREF.readOnly) === '1'
                await api.mcpServerStart(newRoot, port, readOnly)
            }
        }
        catch {

            // MCP 服务不阻塞项目打开
        }
    }

    // 同书并发刷新只认最新一次请求：迟到快照（逆序返回、同路径重开跨会话）
    // 不得覆盖较新的数据；失败的提示同样只对仍有效的最新请求弹
    let refreshSeq = 0

    /** 整树刷新（ws 是各面板共享的单一数据源）。快照只认「发起时的项目 +
     *  发起时的会话 + 最新一次请求」：同一路径重开换会话、逆序返回的旧快照
     *  一律作废不落地；失败回执在请求已作废时静默（旧项目 / 旧会话的错误与
     *  当前作者无关），仍然有效的失败照旧提示。落地时按发起时的实体写入
     *  落地序号补丁快照（见 patchEntityWrites）：发起之后才落地的实体保存
     *  可能没进快照，照单全收会把已保存的实体改回旧值。与定向字数同步的
     *  互相覆盖防护见「字数同步」一段：发起时记字数请求序号并标记在途，
     *  成功落地时抬基准、补拉在途期间改过的片段 */
    async function refresh(): Promise<void> {
        if (!root.value) return
        const rootAtCall = root.value
        const sessionAtCall = session
        const request = ++refreshSeq
        const landedAtCall = entityLandedSeq

        // 字数同步与整树刷新的互相覆盖防护（状态与说明在「字数同步」一段）
        const wordsAtCall = sceneWordsSeq
        refreshWordsActive = true
        try {
            const fresh = await api.refreshWorkspace(rootAtCall)

            // 旧项目 / 旧会话 / 已有更新请求的响应丢弃（runCompile 同款守卫）。
            // 被作废时若有更新的刷新接棒，字数防护的补拉集合与在途标记归它
            // 所有、不动；否则结束标记并清集合（旧树仍在，在途字数回执照常落地）
            if (root.value !== rootAtCall || session !== sessionAtCall || request !== refreshSeq) {
                if (request === refreshSeq) {
                    refreshWordsActive = false
                    refreshPendingWords.clear()
                }

                return
            }
            ws.value = patchEntityWrites(fresh, landedAtCall)

            // 快照成功落地：字数落地基准抬到发起时的序号——发起更早的字数回执
            // 读的是刷新之前的盘，不得写进刚落地的新树（方向 1）；刷新在途期间
            // 发起过字数同步的片段补一次定向同步，用刷新之后的磁盘值覆盖快照
            // 里可能的旧字数（方向 2）。先结束在途标记再补拉：补拉本身不必再
            // 被记入集合
            refreshWordsFloor = Math.max(refreshWordsFloor, wordsAtCall)
            const pendingWords = [...refreshPendingWords]
            refreshPendingWords.clear()
            refreshWordsActive = false
            if (pendingWords.length > 0) void syncSceneWords(pendingWords)
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall || request !== refreshSeq) {
                if (request === refreshSeq) {
                    refreshWordsActive = false
                    refreshPendingWords.clear()
                }

                return
            }
            ElMessage.error((err as Error).message)

            // 刷新失败：旧树仍在，基准不抬、在途字数回执照常落地；只清补拉集合
            refreshWordsActive = false
            refreshPendingWords.clear()
        }
    }

    function closeProject() {
        if (!saves.canLeave()) return false
        opening++
        navigation++
        watching++
        nextSession()
        closeConflict()
        loading.value = false
        root.value = ''
        ws.value = null
        scene.value = null
        compileResult.value = null
        ignoredDiagnostics.value = []
        ignoredListError.value = ''
        deletedFragments.value = []

        // 时间线是盖在这本书编辑器上的视图，关项目就收掉。带着「开着」的状态回首页
        // 再打开另一本书，新工作台里编辑器是 inert、时间线却没挂上（它只在开关由关变开
        // 时挂载）。同路径重开走的是 openRoot，不在这里，视图开着照旧重新加载
        ui.timelineOpen = false

        // 伏笔追踪看板同理：覆盖式只读视图，关项目一并收起
        ui.boardOpen = false

        // MCP 服务跟随「当前打开的项目」：关闭项目即停服务，
        // 避免外部 Agent 仍能读写已关闭的书；偏好保留，重开项目自动恢复
        void api.mcpServerStop().catch(() => {})

        // 文件监听同停（RFC-0019：监听生命周期 = 当前打开的项目）
        void api.watchStop().catch(() => {})
        watchState.value = null

        return true
    }

    // ── 场景 / 片段 ────────────────────────────────────────
    // 读取跨过保存回执时内容可能是上一代，不能据此回写编辑器或报告冲突。
    async function readScene(sceneId: string, valid: () => boolean) {
        while (valid()) {
            const revision = saves.revision()
            const fresh = await api.getScene(root.value, sceneId)
            if (!valid()) return
            if (revision === saves.revision()) return fresh
        }
    }

    /** 作废在途的场景切换（读取返回后不再落地）：最新的意图是留在当前场景时调用 */
    function cancelNavigation(): void {
        navigation++
    }

    /** 切换 / 重读场景。返回结果供「跳回正文后关视图」这类调用方判断，别再拿
     *  「当前场景 ID 是否等于目标」推断成败——跨书同 ID、同场景重读失败都会误判：
     *  success=读取落地并已应用（切了场景或同场景合并），且落地时仍是当前导航；
     *  failed=仍然有效的最新请求读取失败（错误提示照旧在这里弹出）；
     *  superseded=没有打开的项目，或请求在落地前被作废（更新的导航、取消导航、
     *  项目关闭或重开）——作废之后的失败同样静默返回 superseded */
    async function selectScene(sceneId: string): Promise<SceneSelectResult> {
        if (!root.value) return 'superseded'
        const request = ++navigation
        try {
            const fresh = await readScene(sceneId, () => request === navigation)
            if (!fresh || request !== navigation) return 'superseded'
            watching++
            const valid = () => request === navigation
            if (scene.value?.id === sceneId) mergeSceneFromDisk(fresh, valid)
            else {
                observeDrafts(fresh, valid)
                scene.value = fresh
            }

            // 记住上次位置（首页「继续写作」直达）
            ui.rememberScene(root.value, {
                sceneId:      scene.value.id,
                chapterTitle: scene.value.chapterTitle,
                sceneTitle:   scene.value.title || '未命名场景',
                ts:           Date.now(),
            })

            return 'success'
        }
        catch(err) {

            // 请求已作废（更新的导航、取消导航、项目关闭或重开）：这次失败
            // 与当前会话无关，静默返回，不得在新会话里弹旧请求的错误
            if (request !== navigation) return 'superseded'
            ElMessage.error((err as Error).message)

            return 'failed'
        }
    }

    function patchSceneLocal(sceneId: string, patch: ScenePatch) {

        // 本地 tree 同步（标题/POV 立即反映）
        for (const ch of ws.value?.chapters ?? []) {
            for (const sc of ch.scenes) {
                if (sc.id !== sceneId) continue
                if (patch.title !== undefined) sc.title = patch.title
                if (patch.pov !== undefined) sc.pov = patch.pov
                if (patch.mood !== undefined) sc.mood = patch.mood
                if (patch.summary !== undefined) sc.summary = patch.summary
            }
        }
        if (scene.value?.id === sceneId) {
            if (patch.title !== undefined) scene.value.title = patch.title
            if (patch.pov !== undefined) scene.value.pov = patch.pov
            if (patch.mood !== undefined) scene.value.mood = patch.mood
            if (patch.function !== undefined) scene.value.function = patch.function
            if (patch.summary !== undefined) scene.value.summary = patch.summary
            if (patch.storyTime !== undefined) scene.value.storyTime = patch.storyTime
        }
    }

    // ── 场景写动作（跨 await 必须绑定发起时的项目与会话）────
    // 与 runCompile / refreshIgnored 同一惯例：请求用 rootAtCall 发出，回执按
    // 会话纪元裁决。两本书的场景 ID 常常相同（sc_01），只按路径比较拦不住
    // 「切书」与「同路径关闭重开」，迟到回执不得写进新会话的本地状态。

    /** 场景写动作统一的会话绑定：成功回执到达时会话已变，本地状态不动——切到别的
     *  项目时什么都不做；同路径重开时这次写入发生在新会话的文件监听起来之前、收不到
     *  事件，补 routeFsBatch 让本地收敛到磁盘。失败回执在会话已变时静默（旧项目的
     *  错误与当前项目无关），否则照旧提示。
     *  返回值另说明这次写入有没有真的落进发起时的项目（onDisk）——会话中途作废时，
     *  落没落盘决定要不要提醒作者「存了一半」 */
    async function writeScene<T>(
        sceneId: string,
        call: (root: string) => Promise<T>,
        toPatch: (result: T) => ScenePatch,
    ): Promise<SceneWrite> {
        if (!root.value) return { outcome: 'failed', onDisk: false }
        const rootAtCall = root.value
        const sessionAtCall = session
        try {
            const result = await call(rootAtCall)
            if (root.value !== rootAtCall) return { outcome: 'stale', onDisk: true }
            if (session !== sessionAtCall) {
                routeFsBatch(new Set(['structure.toml']))

                return { outcome: 'stale', onDisk: true }
            }
            patchSceneLocal(sceneId, toPatch(result))
            indexVersion.value++ // 自身落盘不经文件监听，时间线索据此感知
            scheduleCompile()

            return { outcome: 'saved', onDisk: true }
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) {
                return { outcome: 'stale', onDisk: false }
            }
            ElMessage.error((err as Error).message)

            return { outcome: 'failed', onDisk: false }
        }
    }

    /** 更新场景属性。写入在发起时的会话里生效才返回 true；失败已提示、本地不动，
     *  返回 false（场景设定表单据此留在原地，不让先填好的改动随表单关闭而丢掉） */
    async function updateScene(sceneId: string, patch: ScenePatch): Promise<boolean> {
        const write = await writeScene(sceneId, r => api.updateScene(r, sceneId, patch), () => patch)

        return write.outcome === 'saved'
    }

    /** 设置场景故事时间（走后端同一条解析校验）。成功后本地同步返回值
     *  （null = 清除）并重编译；失败已提示且不改本地，返回 false 供表单留在原地 */
    async function setSceneStoryTime(sceneId: string, anchor?: string | null, gap?: string | null): Promise<boolean> {
        const write = await writeScene(
            sceneId,
            r => api.setSceneStoryTime(r, sceneId, anchor, gap),
            storyTime => ({ storyTime }),
        )

        return write.outcome === 'saved'
    }

    /** 场景设定表单的两步保存：属性与故事时间放在同一个会话绑定下，属性回执到达
     *  后会话已变（切书 / 关闭 / 同路径重开）就绝不再发时间请求——第二步若照旧读
     *  root.value，会把旧项目的故事时间真的写进新项目的文件。失败提示由 writeScene 给 */
    async function saveSceneMeta(
        sceneId: string,
        fields: ScenePatch,
        time: { anchor: string; gap: string } | null,
    ): Promise<SceneMetaSaveOutcome> {
        const rootAtCall = root.value
        const sessionAtCall = session
        const live = () => root.value === rootAtCall && session === sessionAtCall

        // 中途作废时只提醒「存了一半」：属性已经在原项目落盘、时间没来得及提交。
        // 属性被拒（什么都没存）或时间其实已经落盘，都不必惊动新会话的作者
        const abandoned = (fieldsOnDisk: boolean, timeOnDisk: boolean): SceneMetaSaveOutcome => {
            if (fieldsOnDisk && time && !timeOnDisk) {
                ElMessage.warning('项目已关闭或切换：场景属性已保存到原项目，故事时间未保存')
            }

            return 'stale'
        }

        // 第一步：场景属性
        const fieldsWrite = await writeScene(sceneId, r => api.updateScene(r, sceneId, fields), () => fields)
        if (!live()) return abandoned(fieldsWrite.onDisk, false)
        if (fieldsWrite.outcome !== 'saved') return 'fields-failed'

        // 第二步：故事时间（time 为 null = 没有可提交的时间，不发请求）
        if (time) {
            const timeWrite = await writeScene(
                sceneId,
                r => api.setSceneStoryTime(r, sceneId, time.anchor, time.gap),
                storyTime => ({ storyTime }),
            )
            if (!live()) return abandoned(true, timeWrite.onDisk)
            if (timeWrite.outcome !== 'saved') return 'time-failed'
        }

        return 'saved'
    }

    /** 保存失败后的手动重试（FragmentBlock 的错误指示可点击）；必须传编辑器当前文本，fragment.text 可能已过时 */
    function retrySave(fragmentId: string, text: string): void {
        void saveFragment(fragmentId, text)
    }

    async function insertFragment(afterId: string | null): Promise<void> {
        if (!root.value || !scene.value) return
        try {
            const frag = await api.insertFragment(root.value, scene.value.id, afterId, '')
            scene.value.fragments.push(frag)
            void refresh()
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function removeFragment(fragmentId: string): Promise<void> {
        if (!root.value || !scene.value) return
        const rootAtCall = root.value
        const sessionAtCall = session
        const sceneAtCall = scene.value.id
        try {
            await ElMessageBox.confirm('删除后无法恢复，确定删除这个段落？', '删除段落', {
                type:              'warning',
                confirmButtonText: '删除',
                cancelButtonText:  '取消',
            })
        }
        catch {
            return
        }

        // 确认框挂起期间会话可能已变：确认只对发起时的项目与场景生效
        if (root.value !== rootAtCall || session !== sessionAtCall) return
        try {
            await api.deleteFragment(rootAtCall, sceneAtCall, fragmentId)
            if (root.value !== rootAtCall || session !== sessionAtCall) return

            // 本地过滤只作用于发起时所在的场景：确认 / 请求期间当前场景可能已经
            // 变了（同会话切换、被外部删掉置空），不能把别的场景里同 ID 的片段
            // 从界面上抹掉，也不能在 null 上炸出错误提示；切回原场景时经正常
            // 链路（读场景 / 文件事件）重读到盘面
            const current = scene.value
            if (current?.id === sceneAtCall) {
                current.fragments = current.fragments.filter(f => f.id !== fragmentId)
            }
            void refresh()
            void refreshDeletedFragments()
            scheduleCompile()
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            ElMessage.error((err as Error).message)
        }
    }

    async function moveFragment(fragmentId: string, direction: -1 | 1): Promise<void> {
        if (!root.value || !scene.value) return
        const frags = scene.value.fragments
        const pos = frags.findIndex(f => f.id === fragmentId)
        if (pos < 0) return
        const target = pos + direction
        if (target < 0 || target >= frags.length) return
        const ids = frags.map(f => f.id)
        ids.splice(target, 0, ids.splice(pos, 1)[0])
        try {
            await api.moveFragment(root.value, scene.value.id, fragmentId, target)
            const reordered = ids.map(id => frags.find(f => f.id === id)!)
            scene.value.fragments = reordered
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    // ── 片段锚点（手动编辑，对齐 AI 的 set/remove_fragment_anchor 工具）──
    // 只回写 f.anchors（不替换整个 fragment），避免 f.text 变化把编辑器里
    // 未保存的正文整体替换回去（文字闪回，见 saveFragment 的同款注释）

    async function setFragmentAnchor(
        fragmentId: string,
        entityId: string,
        role: string,
    ): Promise<void> {
        if (!root.value) return
        try {
            const anchors = await api.setFragmentAnchor(root.value, fragmentId, entityId, role)
            const f = scene.value?.fragments.find(x => x.id === fragmentId)
            if (f) f.anchors = anchors
            indexVersion.value++ // 自身落盘不经文件监听，时间线索据此感知
            scheduleCompile()
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function removeFragmentAnchor(fragmentId: string, entityId: string): Promise<void> {
        if (!root.value) return
        const rootPath = root.value

        // 撤销快照：锚点角色（撤销按 entity+role 原样补回）
        const role
            = scene.value?.fragments.find(x => x.id === fragmentId)?.anchors.find(a => a.entity === entityId)?.role ?? ''
        try {
            const anchors = await api.removeFragmentAnchor(rootPath, fragmentId, entityId)
            const f = scene.value?.fragments.find(x => x.id === fragmentId)
            if (f) f.anchors = anchors
            indexVersion.value++ // 自身落盘不经文件监听，时间线索据此感知
            scheduleCompile()
            if (role) {
                offerUndo(`出场锚点（${entityName.value(entityId)}）`, async() => {
                    const restored = await api.setFragmentAnchor(rootPath, fragmentId, entityId, role)
                    const fr = scene.value?.fragments.find(x => x.id === fragmentId)
                    if (fr) fr.anchors = restored
                    scheduleCompile()
                })
            }
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    /** AI 理解锚定本段（按当前落盘正文做指代消解补锚，保留手动锚点） */
    async function aiAnchorFragment(fragmentId: string): Promise<boolean> {
        if (!root.value) return false
        try {
            const r = await api.aiAnchorFragment(root.value, fragmentId)
            const f = scene.value?.fragments.find(x => x.id === fragmentId)
            if (f) f.anchors = r.anchors

            // 台账（anchoring.toml）可能新增待处置指代，右栏待审面板的角标跟新
            void refresh()
            indexVersion.value++ // 锚点落盘改变出场 / 提及名单，时间线随之过期
            scheduleCompile()
            const pending = r.unresolved.length
                ? `；${r.unresolved.length} 条待处置指代已列入「锚定待审」面板`
                : ''
            ElMessage.success(r.applied > 0 ? `AI 已锚定 ${r.applied} 处出场${pending}` : `本段无需补锚${pending}`)

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    // ── 章节 ────────────────────────────────────────────────
    async function createChapter(title: string): Promise<ChapterDto | null> {
        if (!root.value) return null
        try {
            const ch = await api.createChapter(root.value, title)
            ws.value?.chapters.push(ch)

            return ch
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return null
        }
    }

    async function renameChapter(chapterId: string, title: string): Promise<void> {
        if (!root.value) return
        try {
            await api.renameChapter(root.value, chapterId, title)
            const ch = ws.value?.chapters.find(c => c.id === chapterId)
            if (ch) ch.title = title
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function deleteChapter(chapterId: string): Promise<void> {
        if (!root.value) return
        const rootAtCall = root.value
        const sessionAtCall = session
        try {
            await ElMessageBox.confirm(
                '删除章节会连同里面的所有场景和正文一起删除，无法恢复。确定吗？',
                '删除章节',
                { type: 'warning', confirmButtonText: '删除', cancelButtonText: '取消' },
            )
        }
        catch {
            return
        }

        // 确认框挂起期间会话可能已变：确认只对发起时的项目生效
        if (root.value !== rootAtCall || session !== sessionAtCall) return
        try {
            await api.deleteChapter(rootAtCall, chapterId)
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            if (ws.value) ws.value.chapters = ws.value.chapters.filter(c => c.id !== chapterId)
            if (scene.value?.chapterId === chapterId) scene.value = null
            void refresh()
            scheduleCompile()
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            ElMessage.error((err as Error).message)
        }
    }

    async function createScene(chapterId: string, title: string): Promise<void> {
        if (!root.value) return
        try {
            const detail = await api.createScene(root.value, chapterId, title)
            const ch = ws.value?.chapters.find(c => c.id === chapterId)
            if (ch && ws.value) {
                ch.scenes.push({
                    id:            detail.id,
                    chapterId,
                    title,
                    pov:           null,
                    mood:          null,
                    summary:       null,
                    fragmentCount: 0,
                    wordCount:     0,
                })
            }
            scene.value = detail
            void refresh()
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function deleteScene(sceneId: string): Promise<void> {
        if (!root.value) return
        const rootAtCall = root.value
        const sessionAtCall = session
        try {
            await ElMessageBox.confirm('删除场景会连同里面的所有正文一起删除，确定吗？', '删除场景', {
                type:              'warning',
                confirmButtonText: '删除',
                cancelButtonText:  '取消',
            })
        }
        catch {
            return
        }

        // 确认框挂起期间会话可能已变：确认只对发起时的项目生效
        if (root.value !== rootAtCall || session !== sessionAtCall) return
        try {
            await api.deleteScene(rootAtCall, sceneId)
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            if (ws.value) {
                for (const ch of ws.value.chapters) {
                    ch.scenes = ch.scenes.filter(s => s.id !== sceneId)
                }
            }
            if (scene.value?.id === sceneId) scene.value = null
            void refresh()
            scheduleCompile()
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            ElMessage.error((err as Error).message)
        }
    }

    // ── 实体 / 关系 ────────────────────────────────────────
    // 与场景写动作同一惯例（writeScene）：请求用发起时的 root 发出，回执按会话
    // 纪元裁决。两本书的实体 ID 常常相同（跨书同 ID 的 lin），只按路径比较拦不住
    // 「切书」与「同路径关闭重开」；确认框挂起期间也可能切会话，确认后、请求前
    // 再复核一次。
    //
    // 实体保存与整树刷新的顺序竞态：后端 save_entity / create_entity /
    // delete_entity 是同步命令、进入即拿写闸（进程内 RwLock + 跨进程锁文件），
    // 同一本书的实体写入按请求到达顺序串行落盘、落盘完成后才回执。前端因此
    // 要处理两件事，都以「磁盘最终状态」为准：
    // 1) 回执乱序：IPC 回执的到达顺序不保证等于落盘顺序——同一实体连续提交时，
    //    列表必须收敛到成功提交中最后落盘的那份回执；失败的回执不落盘也不占
    //    结果（乙失败时甲的结果仍然生效），不能按「最后一次点击」或「到达
    //    顺序」猜。做法：发起时按全局递增票号取票（=落盘顺序），回执只在
    //    票号大于该实体已应用票号时才落列表。
    // 2) 旧快照：refresh 发起之后才落地的写入，快照里可能没有——快照照单
    //    全收会把已保存的实体改回旧值、把已删除的加回来、把新建的丢掉。
    //    做法：refresh 发起时记下当时的写入落地序号，快照落地时对落地更晚
    //    的写入用本地已保存对象补丁（patchEntityWrites）；发起前就已落地的
    //    写入快照必然包含，记录随之清掉。快照其余内容（章节 / 线索 / 其它
    //    实体）照常采用——既不覆盖已保存实体，也不漏掉其它文件变化。

    /** 实体写入落地记录：本会话已成功落地的写动作（保存 / 新建 / 删除），
     *  快照落地时按它补丁。每个实体只留最新一条；saved=null 表示已删除 */
    const entityWrites = new Map<string, { landedSeq: number, saved: EntityDto | null }>()

    /** 实体写入落地序号：每次实体写动作的回执在本会话落地并生效时 +1。
     *  refresh 发起时记下当时值，作为「这次快照可能缺哪些写入」的判定基准 */
    let entityLandedSeq = 0

    /** 保存提交票号：saveEntity 发起时按全局递增取票。后端写闸按请求到达
     *  顺序串行落盘，票号顺序即落盘顺序；回执乱序返回时按票号裁决 */
    let entitySubmitSeq = 0

    /** 每实体已应用的保存票号：只有票号更大的成功回执才落列表并更新记录 */
    const entityAppliedTicket = new Map<string, number>()

    /** 用本地已落地的实体写入补丁快照（refresh 专调）。发起之后才落地的写入
     *  （写闸串行落盘、回执晚于快照读盘返回）可能没被快照包含，不补丁旧快照
     *  会覆盖已保存实体；发起之前就已落地的写入快照必然包含，记录就地清掉——
     *  每条记录因此最多存活到「在其之后发起的一次刷新」落地，不会无限累积，
     *  会话切换时由 nextSession 一并清空 */
    function patchEntityWrites(fresh: WorkspaceDto, landedAtCall: number): WorkspaceDto {
        for (const [id, w] of entityWrites) {
            if (w.landedSeq <= landedAtCall) {
                entityWrites.delete(id) // 这次刷新发起时写入已在盘上，快照必然已包含
                continue
            }
            if (w.saved === null) {
                fresh.entities = fresh.entities.filter(e => e.id !== id)
                fresh.relations = fresh.relations.filter(r => r.from !== id && r.to !== id)
            }
            else {
                const idx = fresh.entities.findIndex(e => e.id === id)
                if (idx >= 0) fresh.entities[idx] = w.saved
                else fresh.entities.push(w.saved)
            }
        }

        return fresh
    }

    async function createEntity(kind: EntityKind, name: string): Promise<EntityDto | null> {
        if (!root.value) return null
        const rootAtCall = root.value
        const sessionAtCall = session
        try {
            const e = await api.createEntity(rootAtCall, kind, name)
            if (root.value !== rootAtCall) return null // 新建已落在原项目，新项目不受影响
            if (session !== sessionAtCall) {

                // 同路径重开：建档已落在同一本书的磁盘上，补一次文件事件重同步，
                // 让新会话按正常链路感知；不直接改列表、不提示
                routeFsBatch(new Set([`entities/${kind}s/${e.id}.toml`]))

                return null
            }
            ws.value?.entities.push(e)
            indexVersion.value++ // 自身落盘不经文件监听，时间线索据此感知
            entityWrites.set(e.id, { landedSeq: ++entityLandedSeq, saved: e }) // 发起更早的快照可能没有它，落地后按补丁机制补进快照

            return e
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return null
            ElMessage.error((err as Error).message)

            return null
        }
    }

    /** 保存实体档案。返回 saved=以后端成功回执更新本地列表；failed=后端拒绝
     *  （已提示，本地不动）；superseded=回执跨越了项目 / 会话切换（静默，见上）。
     *  回执乱序防护：同一实体连续提交时按票号裁决，列表收敛到成功提交中最后
     *  落盘的那份回执（失败的回执不占票号，乙失败时甲的结果仍然生效） */
    async function saveEntity(entity: EntityDto): Promise<EntitySaveResult> {
        if (!root.value) return 'superseded'
        const rootAtCall = root.value
        const sessionAtCall = session
        const ticket = ++entitySubmitSeq // 提交票号：发起顺序=后端写闸落盘顺序
        try {
            const saved = await api.saveEntity(rootAtCall, entity) // 后端回执是落盘后的权威数据
            if (root.value !== rootAtCall) return 'superseded'
            if (session !== sessionAtCall) {
                routeFsBatch(new Set([`entities/${entity.kind}s/${entity.id}.toml`]))

                return 'superseded'
            }
            const applied = entityAppliedTicket.get(entity.id) ?? 0
            if (ticket > applied) {
                entityAppliedTicket.set(entity.id, ticket)
                const list = ws.value?.entities ?? []
                const idx = list.findIndex(x => x.id === saved.id)
                if (idx >= 0) {
                    list[idx] = saved
                    entityWrites.set(entity.id, { landedSeq: ++entityLandedSeq, saved }) // 发起更早的快照可能没有它，落地后按补丁机制覆盖快照
                }
            }
            indexVersion.value++ // 自身落盘不经文件监听，时间线索据此感知
            ElMessage.success('已保存')

            return 'saved'
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return 'superseded'
            ElMessage.error((err as Error).message)

            return 'failed'
        }
    }

    /** 删除实体档案。deleted=已删除并发起会话已同步；cancelled=用户取消确认；
     *  failed=后端拒绝（已提示）；superseded=确认或回执跨越了项目 / 会话切换
     *  （确认后不再发请求；回执迟到则本地不动、不提示，同路径重开补一次重同步） */
    async function deleteEntity(entityId: string): Promise<EntityDeleteResult> {
        if (!root.value) return 'superseded'
        const rootAtCall = root.value
        const sessionAtCall = session
        const targetKind = ws.value?.entities.find(x => x.id === entityId)?.kind ?? 'character'
        try {
            await ElMessageBox.confirm(
                `删除「${ws.value?.entities.find(x => x.id === entityId)?.displayName ?? '该设定'}」后，正文里提到它的地方不会被自动清理（一致性检查会提示残留）。确定删除？`,
                '删除设定',
                { type: 'warning', confirmButtonText: '删除', cancelButtonText: '取消' },
            )
        }
        catch {
            return 'cancelled'
        }

        // 确认框挂起期间会话可能已变：确认只对发起时的项目生效
        if (root.value !== rootAtCall || session !== sessionAtCall) return 'superseded'
        try {
            await api.deleteEntity(rootAtCall, entityId)
            if (root.value !== rootAtCall) return 'superseded'
            if (session !== sessionAtCall) {
                routeFsBatch(new Set([`entities/${targetKind}s/${entityId}.toml`]))

                return 'superseded'
            }
            if (ws.value) {
                ws.value.entities = ws.value.entities.filter(e => e.id !== entityId)
                ws.value.relations = ws.value.relations.filter(r => r.from !== entityId && r.to !== entityId)
            }
            indexVersion.value++ // 自身落盘不经文件监听，时间线索据此感知
            entityWrites.set(entityId, { landedSeq: ++entityLandedSeq, saved: null }) // 发起更早的快照可能还带着它，落地后按补丁机制从快照剔除

            return 'deleted'
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return 'superseded'
            ElMessage.error((err as Error).message)

            return 'failed'
        }
    }

    /** 合并实体（from 并入 into：锚点/关系/POV 等引用自动重定向），成功后全量刷新。
     *  merged=合并完成；cancelled=用户取消确认；failed=后端拒绝（已提示）；
     *  superseded=确认或回执跨越了项目 / 会话切换（静默，同路径重开补一次重同步） */
    async function mergeEntities(fromId: string, intoId: string): Promise<EntityMergeResult> {
        if (!root.value) return 'superseded'
        const rootAtCall = root.value
        const sessionAtCall = session
        const fromName = ws.value?.entities.find(x => x.id === fromId)?.displayName ?? fromId
        const intoName = ws.value?.entities.find(x => x.id === intoId)?.displayName ?? intoId
        const fromKind = ws.value?.entities.find(x => x.id === fromId)?.kind ?? 'character'
        try {
            await ElMessageBox.confirm(
                `将「${fromName}」并入「${intoName}」：前者的档案名与别名转入后者的别名，锚点/关系/POV/出场表等引用自动重定向，随后删除「${fromName}」。确定合并？`,
                '合并设定',
                { type: 'warning', confirmButtonText: '合并', cancelButtonText: '取消' },
            )
        }
        catch {
            return 'cancelled'
        }
        if (root.value !== rootAtCall || session !== sessionAtCall) return 'superseded'
        try {
            const summary = await api.mergeEntities(rootAtCall, fromId, intoId)
            if (root.value !== rootAtCall) return 'superseded'
            if (session !== sessionAtCall) {
                routeFsBatch(new Set([`entities/${fromKind}s/${fromId}.toml`]))

                return 'superseded'
            }
            ElMessage.success(summary)
            await refresh()
            scheduleCompile()

            return 'merged'
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall) return 'superseded'
            ElMessage.error((err as Error).message)

            return 'failed'
        }
    }

    /** 处置一条未锚定指代（建档 / 归拢 / 忽略），成功后刷新台账 */
    async function resolveUnresolved(
        fragmentId: string,
        quote: string,
        action: 'create' | 'ignore' | 'merge',
        opts?: { targetEntityId?: string; name?: string; kind?: EntityKind },
    ): Promise<boolean> {
        if (!root.value) return false
        try {
            const summary = await api.resolveUnresolved(root.value, fragmentId, quote, action, opts)
            ElMessage.success(summary)

            // 台账与实体列表都可能变化（create 建档），全量刷新最稳
            await refresh()
            scheduleCompile()

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    /** 批量忽略未锚定指代（背景人物等一次性代称） */
    async function ignoreUnresolvedRefs(refs: [string, string][]): Promise<boolean> {
        if (!root.value || refs.length === 0) return false
        try {
            const summary = await api.ignoreUnresolvedRefs(root.value, refs)
            ElMessage.success(summary)
            await refresh()
            scheduleCompile()

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    /** 批量删除未锚定指代记录（仅清台账；正文仍含该 quote 时下次锚定会重新出现） */
    async function deleteUnresolvedRefs(refs: [string, string][]): Promise<boolean> {
        if (!root.value || refs.length === 0) return false
        try {
            const summary = await api.deleteUnresolvedRefs(root.value, refs)
            ElMessage.success(summary)
            await refresh()
            scheduleCompile()

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    async function addRelation(from: string, to: string, relation: string): Promise<void> {
        if (!root.value) return
        try {
            const r = await api.addRelation(root.value, from, to, relation)
            ws.value?.relations.push(r)
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function removeRelation(relationId: string): Promise<void> {
        if (!root.value) return
        const r = ws.value?.relations.find(x => x.id === relationId)
        if (!r) return
        const rootPath = root.value

        // 撤销快照：addRelation 重建（新 ID；时变窗口不随撤销还原）
        const { from, to, relation } = r
        try {
            await api.removeRelation(rootPath, relationId)
            if (ws.value) {
                ws.value.relations = ws.value.relations.filter(x => x.id !== relationId)
            }
            offerUndo(`关系「${relation}」`, async() => {
                const restored = await api.addRelation(rootPath, from, to, relation)
                if (ws.value) ws.value.relations.push(restored)
            })
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    /** 更新关系生效区间（时变窗口）；null = 清除该边界 */
    async function updateRelation(
        relationId: string,
        validFromScene: string | null,
        validUntilScene: string | null,
    ): Promise<void> {
        if (!root.value) return
        try {
            const r = await api.updateRelation(root.value, relationId, validFromScene, validUntilScene)
            if (ws.value) {
                const i = ws.value.relations.findIndex(x => x.id === relationId)
                if (i >= 0) ws.value.relations[i] = r
            }
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    // ── 叙事线索 ──────────────────────────────────────────
    async function createThread(
        title: string,
        description: string,
        priority: string,
        dueVolume?: number | null,
    ): Promise<void> {
        if (!root.value) return
        try {
            const t = await api.createThread(root.value, title, description, priority, dueVolume ?? null)
            ws.value?.threads.push(t)
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function updateThread(
        threadId: string,
        patch: {
            title?:       string
            description?: string
            goal?:        string
            priority?:    string

            /** reader（明线）/ pov（暗线） */
            scope?: string

            /** 0 = 清除（恢复全书长线） */
            dueVolume?: number
        },
    ): Promise<void> {
        if (!root.value) return
        try {
            await api.updateThread(root.value, threadId, patch)
            const t = ws.value?.threads.find(x => x.id === threadId)
            if (t) {
                Object.assign(t, patch)
                if (patch.dueVolume !== undefined) t.dueVolume = patch.dueVolume || null
            }
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    async function deleteThread(threadId: string): Promise<void> {
        if (!root.value) return
        const t = ws.value?.threads.find(x => x.id === threadId)
        if (!t) return
        const rootPath = root.value
        const sessionAtCall = session
        try {
            await ElMessageBox.confirm(
                `删除「${t.title}」后，其推进历史（埋下/揭示/回收）将一并丢失；8 秒内可撤销，撤销会恢复基本信息与认知记录，但不还原推进状态。确定删除？`,
                '删除线索',
                { type: 'warning', confirmButtonText: '删除', cancelButtonText: '取消' },
            )
        }
        catch {
            return
        }

        // 确认框挂起期间会话可能已变：确认只对发起时的项目生效
        if (root.value !== rootPath || session !== sessionAtCall) return

        // 撤销快照：闭包只持纯数据副本（createThread 重建后是新 ID，推进状态不可还原）
        const snap = {
            title:       t.title,
            description: t.description,
            goal:        t.goal,
            priority:    t.priority,
            scope:       t.scope,
            dueVolume:   t.dueVolume,
            knowledge:   t.knowledge.map(k => ({
                observer: k.observerEntity ?? k.observerKind,
                timeline: k.stateTimeline.map(e => ({ scene: e.scene, state: e.state })),
            })),
        }
        try {
            await api.deleteThread(rootPath, threadId)
            if (root.value !== rootPath || session !== sessionAtCall) return
            if (ws.value) ws.value.threads = ws.value.threads.filter(x => x.id !== threadId)
            offerUndo(`线索「${snap.title}」`, async() => {
                const created = await api.createThread(
                    rootPath,
                    snap.title,
                    snap.description ?? '',
                    snap.priority,
                    snap.dueVolume,
                )
                if (snap.goal || snap.scope) {
                    await api.updateThread(rootPath, created.id, {
                        ...snap.goal ? { goal: snap.goal } : {},
                        ...snap.scope ? { scope: snap.scope } : {},
                    })
                }
                for (const k of snap.knowledge) {
                    for (const e of k.timeline) {
                        await api.setThreadKnowledge(rootPath, created.id, k.observer, e.state, e.scene)
                    }
                }
                await refresh()
            })
        }
        catch(err) {
            if (root.value !== rootPath || session !== sessionAtCall) return
            ElMessage.error((err as Error).message)
        }
    }

    /** 推进线索叙事状态（埋下/揭示/回收/放弃）；揭示/回收的读者知情后端自动补记 */
    async function advanceThread(
        threadId: string,
        status: string,
        sceneId?: string | null,
    ): Promise<boolean> {
        if (!root.value) return false
        try {
            const t = await api.advanceThread(root.value, threadId, status, sceneId ?? null)
            const list = ws.value?.threads
            if (list) {
                const i = list.findIndex(x => x.id === threadId)
                if (i >= 0) list[i] = t
            }
            scheduleCompile()

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    /** 记录线索可见性（同观察者同场景覆盖）；成功后刷新线索数据 */
    async function setThreadKnowledge(
        threadId: string,
        observer: string,
        state: string,
        sceneId: string,
    ): Promise<boolean> {
        if (!root.value) return false
        try {
            await api.setThreadKnowledge(root.value, threadId, observer, state, sceneId)
            await refresh()

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    /** 删除线索可见性记录（sceneId 省略 = 删整条观察者记录） */
    async function removeThreadKnowledge(
        threadId: string,
        observer: string,
        sceneId?: string,
    ): Promise<void> {
        if (!root.value) return
        const rootPath = root.value

        // 撤销快照：该观察者将被删掉的时间线点（删整条记录 = 全部）
        const k = ws.value?.threads
            .find(t => t.id === threadId)
            ?.knowledge.find(x => (x.observerEntity ?? x.observerKind) === observer)
        const timeline = (k?.stateTimeline ?? [])
            .filter(e => !sceneId || e.scene === sceneId)
            .map(e => ({ scene: e.scene, state: e.state }))
        try {
            await api.removeThreadKnowledge(rootPath, threadId, observer, sceneId)
            await refresh()
            if (timeline.length) {
                const label = k?.observerEntity
                    ? entityName.value(k.observerEntity)
                    : BUILTIN_OBSERVERS[observer] ?? observer
                offerUndo(`「${label}」的认知记录`, async() => {
                    for (const e of timeline) {
                        await api.setThreadKnowledge(rootPath, threadId, observer, e.state, e.scene)
                    }
                    await refresh()
                })
            }
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    // ── 片段版本历史 ────────────────────────────────────────

    // 已删片段找回列表（#8/F9）：接受删除后片段块卸载，版本历史入口
    // 随之消失；这里按项目凭 tombstone 另立可达入口。
    const deletedFragments = ref<DeletedFragmentDto[]>([])

    async function refreshDeletedFragments(): Promise<void> {
        if (!root.value) return
        try {
            const project = root.value
            const fresh = await api.deletedFragments(project)
            if (root.value === project) deletedFragments.value = fresh
        }
        catch {

            // 找回列表不可得不打扰写作；入口打开时会再查一次
        }
    }

    /** 当前场景里可找回的已删段落（SceneEditor 入口的可见性） */
    const deletedInScene = computed(() =>
        deletedFragments.value.filter(d => d.sceneId === scene.value?.id))

    async function loadVersions(fragmentId: string): Promise<FragmentVersionDto[]> {
        if (!root.value) return []
        try {
            return await api.fragmentVersions(root.value, fragmentId)
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return []
        }
    }

    async function readVersion(fragmentId: string, timestamp: number): Promise<string> {
        try {
            const content = await api.fragmentVersionRead(root.value!, fragmentId, timestamp)

            // 剥掉 frontmatter 只展示正文
            const m = content.match(/^---\n[\S\s]*?\n---\n\n?/)

            return m ? content.slice(m[0].length) : content
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return ''
        }
    }

    async function restoreVersion(fragmentId: string, timestamp: number): Promise<boolean> {
        if (!root.value) return false
        try {
            if (draftFor(fragmentId)) {
                ElMessage.warning('此段有未保存的草稿，暂不能恢复历史版本')

                return false
            }
            const project = root.value
            const frag = await api.fragmentRestoreVersion(project, fragmentId, timestamp)
            if (root.value !== project) return false
            if (draftFor(fragmentId)) saves.observe(fragmentId, frag.text)
            else {
                const idx = scene.value?.fragments.findIndex(x => x.id === fragmentId) ?? -1
                if (idx >= 0) {
                    scene.value!.fragments[idx] = frag
                    scheduleCompile()
                    ElMessage.success('已恢复到所选版本；之前的内容还在历史里，随时可以换回来')

                    return true
                }

                // 已删片段找回：不在当前场景里，按挂回结果收尾
                await settleRestoredFragment(project, fragmentId)

                return true
            }
            scheduleCompile()
            ElMessage.success('已恢复到所选版本；之前的内容还在历史里，随时可以换回来')

            return true
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return false
        }
    }

    /** 找回的片段按挂回位置收尾：当前场景重读、别的场景刷树、
     * 挂不回（原场景没了）则如实告知，正文文件已恢复。 */
    async function settleRestoredFragment(project: string, fragmentId: string): Promise<void> {
        void refreshDeletedFragments()
        try {
            const owner = await api.sceneOfFragment(project, fragmentId)
            if (root.value !== project) return
            if (owner === scene.value?.id) await refreshSceneFromDisk(owner, () => root.value === project)
            else void refresh()
            scheduleCompile()
            ElMessage.success('已找回该段落并放回原场景；各版本仍在历史里，可再换回其他版本')
        }
        catch(err) {
            if (root.value !== project) return
            scheduleCompile()
            ElMessage.warning(`正文已恢复，但未能挂回阅读序（${(err as Error).message}）；该段落暂不在任何场景里`)
        }
    }

    /** 版本差异；oldTs/newTs 传 null 表示当前磁盘内容 */
    async function diffVersion(
        fragmentId: string,
        oldTs: number | null,
        newTs: number | null,
    ): Promise<FragmentDiffLineDto[]> {
        try {
            return await api.fragmentVersionDiff(root.value!, fragmentId, oldTs, newTs)
        }
        catch(err) {
            ElMessage.error((err as Error).message)

            return []
        }
    }

    // ── 码字统计 ────────────────────────────────────────────
    const stats = ref<WordStatsSummaryDto | null>(null)

    async function refreshStats(): Promise<void> {
        if (!root.value) return
        try {
            stats.value = await api.statsSummary(root.value)
        }
        catch {

            // 统计不可得不打扰写作
        }
    }

    async function setDailyGoal(goal: number): Promise<void> {
        if (!root.value) return
        try {
            await api.statsSetGoal(root.value, goal)
            await refreshStats()
        }
        catch(err) {
            ElMessage.error((err as Error).message)
        }
    }

    // ── 字数同步（纯片段事件 / 自动保存的章节树与全书字数跟随）──
    // 场景重读（refreshSceneFromDisk）只更新编辑器里的 scene.value；
    // ws.chapters 与 ws.totalWords 平时只靠整树刷新（refresh_workspace 快照，
    // total_words = 所有场景 word_count 之和）更新。纯片段事件刻意不整树
    // 刷新（轻量优化，既有测试钉着），章节树与全书字数因此停在旧值。
    // scene_words_for_fragments 恰好补上这块：对受影响的一批片段完整重读
    // 所属场景，回执 { sceneId, chapterId, fragmentCount, wordCount } 与
    // 章节树同一口径，前端只做内存落地、不读盘。

    // 回执裁决：批次可能连发（连续保存、事件批次叠加），回执到达顺序不保证
    // 等于发起顺序。与 refresh 的「只认最新一次」不同——快照是整树、整体丢
    // 一份旧的无所谓；这里的回执只带受影响场景，有更新的批次在途时把整份回
    // 执丢掉，会漏掉别的场景的更新（s1 的回执被 s2 的批次作废，s1 停在旧值）。
    // 因此：落地只按「发起时的项目 + 会话」守卫，回执内部再按场景裁决——
    // 每场景记最后一次已落地的请求序号，序号更小的同场景条目不再写入（同场
    // 景旧不盖新），不同场景互不影响。Map 按场景 ID 有界，会话切换时由
    // nextSession 清空
    //
    // 与整树刷新的互相覆盖：两份回执都是绝对值，但发起 / 落地先后不受控——
    // 方向 1：字数请求先发（读盘较早、回执慢），刷新后发先落地，字数回执再
    // 到会把新树里那一幕改回旧值 → refresh 落地时把基准抬到发起时的字数序号，
    // 基准之前的回执整体不落地；方向 2：刷新先发（快照较早、回执慢），字数
    // 同步先落地，快照落地时整树替换会把新字数盖回旧值 → 刷新在途期间发起
    // 的字数同步把片段 ID 记入集合，刷新成功落地后对这些 ID 补一次定向同步
    // （用刷新之后的盘面覆盖快照）。刷新失败 / 被作废两份都作废：基准不抬、
    // 集合只清，在途字数回执照常落地。三样状态都随会话切换清空
    let sceneWordsSeq = 0

    /** 每场景最后一次已落地的字数请求序号：序号更小的同场景回执不再写入 */
    const sceneWordsLanded = new Map<string, number>()

    /** 整树刷新的落地基准：发起序号不大于它的字数回执读的是刷新之前的盘，
     *  整体不落地（refresh 成功落地时抬到发起时的 sceneWordsSeq） */
    let refreshWordsFloor = 0

    /** 整树刷新在途期间发起过字数同步的片段 ID：刷新成功落地后补一次定向
     *  同步（失败 / 被作废只清空，旧树仍在） */
    const refreshPendingWords = new Set<string>()

    /** 是否有整树刷新在途（发起后、结算前）：字数同步据此把 ID 记入补拉集合 */
    let refreshWordsActive = false

    /** 定向字数同步：对一批片段问后端受影响场景的最新字数并落进章节树。
     *  请求用发起时的 root 发出，回执按「发起时的项目 + 会话」裁决 */
    async function syncSceneWords(fragmentIds: string[]): Promise<void> {
        if (!root.value || fragmentIds.length === 0) return
        const ids = [...new Set(fragmentIds)] // AI 暂存合成的批次可能带重复路径
        const rootAtCall = root.value
        const sessionAtCall = session

        // 整树刷新在途：这次同步读的盘与即将落地的新树先后不定，等刷新成功
        // 落地后对这些片段补一次（方向 2，见上方「互相覆盖」说明）
        if (refreshWordsActive) {
            for (const id of ids) refreshPendingWords.add(id)
        }

        const request = ++sceneWordsSeq
        try {
            const report = await api.sceneWordsForFragments(rootAtCall, ids)

            // 旧项目 / 旧会话的回执丢弃；仍有效的回执逐场景落地（见上）
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            applySceneWords(report, request)
        }
        catch {

            // 仍然有效（项目 / 会话未变）的请求失败：整树刷新兜底（快照自带
            // 全部字数；刷新本身失败会照旧提示），不让字数悄悄停在旧值。
            // 项目 / 会话已变则静默——旧项目的错误与当前作者无关
            if (root.value !== rootAtCall || session !== sessionAtCall) return
            void refresh()
        }
    }

    /** 把字数回执落进章节树（syncSceneWords 专调）。先按整树刷新基准裁决：
     *  发起序号不大于基准的回执读的是刷新之前的盘，写进刚落地的新树会把那
     *  一幕改回旧值，整体不落地（方向 1；后续批次序号必然更大，不受影响）。
     *  再按场景裁决：序号小于该场景已落地序号的条目是旧回执，跳过（同场景
     *  旧不盖新，不同场景互不影响）。回执场景在树里找不到说明结构已变、整
     *  树还没刷新（增量落地会把字数写进旧形状），整树刷新兜底。落地后用与
     *  后端 build_workspace 相同的公式重算全书字数（全部场景 wordCount 之
     *  和，只做内存求和）。回执来自磁盘：树与全书永远只反映磁盘，草稿不计入 */
    function applySceneWords(report: SceneWordsReportDto, request: number): void {
        const tree = ws.value
        if (!tree) return
        if (request <= refreshWordsFloor) return
        const entries = (report?.scenes ?? []) // 回执缺失按「无变化」处理，不动树
            .filter(e => request >= (sceneWordsLanded.get(e.sceneId) ?? 0))
        if (entries.length === 0) return
        const byId = new Map<string, SceneDto>()
        for (const ch of tree.chapters) {
            for (const sc of ch.scenes) byId.set(sc.id, sc)
        }
        for (const e of entries) {
            const sc = byId.get(e.sceneId)
            if (!sc) {
                void refresh()

                return
            }
            sc.wordCount = e.wordCount
            sc.fragmentCount = e.fragmentCount
            sceneWordsLanded.set(e.sceneId, request) // 只记真正写入的条目
        }
        tree.totalWords = tree.chapters.reduce((sum, ch) => sum + ch.scenes.reduce((s, sc) => s + sc.wordCount, 0), 0)
    }

    // ── 文件监听（RFC-0019）：磁盘 → 前端实时同步 ────────────
    //
    // 磁盘是真相源，界面是镜像：MCP 写入与外部编辑器改 TOML 经 watcher
    // 事件秒级同步到 store。去重不问来源，只问"前端是否已知这份内容"——
    // 内容相等即 no-op，正确性建立在内容合并（L2）上，UI 自己保存的回推
    // 因此对用户不可见。

    /** 监听状态（watch_start 返回值 / project-watch-state 事件） */
    const watchState = ref<WatchStatusDto | null>(null)

    /** 章节脉络数据的变更代数（fs 事件驱动，只增不减）。
   *
   * chapters.toml / structure.toml 可能被不同执行体落盘（妙笔
   * update_chapter_outline、外部 MCP 客户端、脉络面板），watcher 事件经
   * routeFsBatch 分流时在此计代。逐章成书（book store）等跨面板消费方
   * watch 它感知脉络状态过期并自行重拉——workspace 只发布事实，何时
   * 重载、要不要跳过（如流水线运行中）由消费方自己的策略决定。 */
    const chaptersVersion = ref(0)

    /** 时间线数据的变更代数（只增不减）。时间线索引由结构文件 + 片段
     *  frontmatter 派生，watcher 报告的相关文件事件与前端自身的落盘改动
     *  （不经过文件监听）都在此计代；timeline store 自行决定何时重拉。 */
    const indexVersion = ref(0)

    /** 线索文件的变更代数（fs 事件驱动，只增不减）。threads.toml 可能被
     *  外部编辑器 / MCP 客户端落盘，watcher 事件经 routeFsBatch 分流时在此
     *  计代——随后的 refresh() 失败（如文件被改坏暂时无法解析）也要计：
     *  那时报错并保留旧 ws，代数是看板等消费方感知「线索文件变过了」的
     *  唯一线索。应用内的线索改动不经文件监听，仍由 ws.threads 的内容
     *  变化表达；这里不进 indexVersion，时间线不跟着线索文件无谓重拉。 */
    const threadsVersion = ref(0)

    /** 时间线索引关心的文件：片段正文头、结构 / 大纲 / 纪元表与实体档案
     *  （场景索引用实体档案取显示名与角色列表，改名必须重算） */
    function affectsIndex(f: string): boolean {
        return f.startsWith('fragments/')
            || f === 'structure.toml'
            || f === 'chapters.toml'
            || f === 'outline.toml'
            || f === 'worldview/timeline.toml'
            || f.startsWith('entities/')
    }

    /** 批处理间隔：固定间隔而非 trailing 防抖——持续写入流下最坏延迟有界（§3 Goal 1） */
    const FS_BATCH_MS = 300
    let fsPending = new Set<string>()
    let fsBatchTimer: ReturnType<typeof setTimeout> | null = null

    /** AI 续写 / 逐章流水线运行中（§10.1 暂存触发） */
    function busyWriting(): boolean {
        return aiWriting.value || useBookStore().running
    }

    function onFsFiles(files: string[]): void {
        if (!root.value || files.length === 0) return
        if (busyWriting()) {
            stashFsFiles(files)

            return
        }
        for (const f of files) fsPending.add(f)
        if (!fsBatchTimer) {
            fsBatchTimer = setTimeout(() => {
                fsBatchTimer = null
                const batch = fsPending
                fsPending = new Set()
                routeFsBatch(batch)
            }, FS_BATCH_MS)
        }
    }

    /** §8.2 分流：场景级变更重拉当前场景与草稿；凡有非片段文件（结构 /
     *  线索 / 实体档案等）整树刷新恰好一次。两类按变更类型各自独立判断，
     *  混合批次两边都做、互不排斥；编译与统计总跟随 */
    function routeFsBatch(files: Set<string>): void {

        // 线索文件一变就计代（在 refresh 之前、不管它成败——改坏时 refresh
        // 报错并保留旧 ws，只有这个代数能表达「文件变过了」）
        if (files.has('threads.toml')) threadsVersion.value++
        if ([...files].some(f => affectsIndex(f))) indexVersion.value++

        // 片段正文 / 结构表：重拉当前场景与留在其他场景的草稿（看板从磁盘
        // 读，不走 ws）。混合批次里它们与整树刷新并不互斥——实体面板、线索
        // 面板读 ws，两边都要跟上
        const sceneScope = [...files].some(f => f.startsWith('fragments/') || f === 'structure.toml' || f === 'chapters.toml')
        if (sceneScope) refreshDraftScenes(true)

        // 纯片段批次（批次非空且全部是片段）：定向同步受影响场景的字数，
        // 让章节树 ws.chapters 与全书 totalWords 跟上磁盘（场景重读不覆盖
        // 它们）。仍不整树刷新——轻量优化保住；含非片段文件的批次走下面
        // 的整树刷新（快照自带全部字数），不再发字数请求避免重复。
        // 只认 <id>.md：临时文件等非 .md 的 fragments/ 路径解析不出 ID，
        // 不发起请求（'fragments/.md' 空 ID 一并排除）
        if (files.size > 0 && [...files].every(f => f.startsWith('fragments/'))) {
            const paths = [...files]
                .filter(f => f.endsWith('.md') && f.length > 'fragments/.md'.length)
                .map(f => f.slice('fragments/'.length, -'.md'.length))
            const ids = [...new Set(paths)]
            if (ids.length > 0) void syncSceneWords(ids)
        }

        // 结构文件决定章节树形态：计代；阅读序变化可能意味着外部删了片段，
        // 找回列表跟随
        if (files.has('structure.toml') || files.has('chapters.toml')) {
            chaptersVersion.value++
            void refreshDeletedFragments()
        }

        // 整树刷新：ws 整树替换是本 store 既有惯例。凡有非片段文件就刷新
        // 恰好一次（结构 / 线索 / 档案 / 配置都改 ws 里的内容），纯片段批次
        // 保持轻量不发请求。旧逻辑整批二选一，混合批次（如片段 + 实体档案）
        // 会漏掉整树刷新，实体 / 线索面板读到旧值
        if ([...files].some(f => !f.startsWith('fragments/'))) void refresh()

        scheduleCompile()
        void refreshStats()
    }

    /** 监听也要照顾留在其他场景的草稿；重开项目时补读刚才没加载的场景。 */
    function refreshDraftScenes(includeEditor: boolean) {
        const request = ++watching
        const ids = new Set(saves.current.value.map(d => d.sceneId))
        if (scene.value) {
            if (includeEditor) ids.add(scene.value.id)
            else ids.delete(scene.value.id)
        }
        for (const id of ids) void refreshSceneFromDisk(id, () => request === watching)
    }

    async function refreshSceneFromDisk(sceneId: string, valid: () => boolean) {
        try {
            const fresh = await readScene(sceneId, valid)
            if (!fresh || !valid()) return
            if (scene.value?.id === sceneId) mergeSceneFromDisk(fresh, valid)
            else observeDrafts(fresh, valid)
        }
        catch(err) {

            // 结构文件可能临时不可读，不能把任意读取失败当删除。
            if (!valid()) return
            if ((err as Error).message === `场景 '${sceneId}' 不存在`) {
                for (const d of saves.current.value) {
                    if (d.sceneId === sceneId) void observeMovedOrDeleted(d, valid)
                }
                if (scene.value?.id !== sceneId) return
                scene.value = null
                void refresh()
                ElMessage.warning('当前场景已被外部删除')
            }
            else ElMessage.warning(`场景刷新失败：${(err as Error).message}`)
        }
    }

    /** 已确认从原场景移走的草稿（归属查询结果），重读到新场景时按现归属挂接 */
    const movedAway = new WeakSet<FragmentDraft>()

    /** 片段已从草稿所属场景消失、现归属待定。归属查询可能已被随后的导航作废
     * （watching++），迟到回执不再落地；之后在哪个场景重读到它，哪里就是现归属。 */
    const absentFromOwner = new WeakSet<FragmentDraft>()

    // RFC-0019 §8：脏稿不回写 text。监听可提前暂停，但保存必在写闸内再次校验。
    function observeDrafts(fresh: SceneDetailDto, valid: () => boolean) {
        for (const d of saves.current.value) {
            const f = fresh.fragments.find(x => x.id === d.fragmentId)
            if (f) {
                if (d.disk === null || movedAway.has(d) || absentFromOwner.has(d)) saves.relocate(d.fragmentId, fresh.id, f.text)
                else if (d.sceneId === fresh.id) saves.observe(d.fragmentId, f.text)
                continue
            }
            if (d.sceneId !== fresh.id || fresh.unreadableFragments?.includes(d.fragmentId)) continue

            // 从本场景消失不等于删除：先问现归属
            void observeMovedOrDeleted(d, valid)
        }
    }

    /** 片段从原场景消失：现归属在别的场景就去读那边正文（文件在就不按删除）；
     * 确认无场景持有才按删除暂停。归属查不到或读不到都不动草稿——读取失败
     * 不是删除，真删了写闸也会拦。 */
    async function observeMovedOrDeleted(d: FragmentDraft, valid: () => boolean) {
        const project = root.value
        const live = () => root.value === project && valid() && saves.current.value.includes(d)
        absentFromOwner.add(d)
        try {
            const owner = await api.sceneOfFragment(project, d.fragmentId)
            if (!live() || typeof owner !== 'string' || !owner) return
            if (owner === d.sceneId) saves.observe(d.fragmentId, null)
            else {
                movedAway.add(d)
                await refreshSceneFromDisk(owner, valid)
            }
        }
        catch(err) {
            if (live() && (err as Error).message.startsWith('未找到')) saves.observe(d.fragmentId, null)
        }
    }

    function mergeSceneFromDisk(fresh: SceneDetailDto, valid: () => boolean): void {
        const cur = scene.value
        if (!cur || cur.id !== fresh.id) return

        observeDrafts(fresh, valid)

        // 场景元数据不在编辑器保护范围，照单跟随
        cur.title = fresh.title
        cur.pov = fresh.pov
        cur.mood = fresh.mood
        cur.function = fresh.function
        cur.summary = fresh.summary
        cur.storyTime = fresh.storyTime

        const stateOf = (id: string) => fragmentSave.value[id] ?? 'saved'
        const freshById = new Map(fresh.fragments.map(f => [f.id, f]))
        const unreadable = new Set(fresh.unreadableFragments)
        const anyUnsaved = unreadable.size > 0 || cur.fragments.some(f => stateOf(f.id) !== 'saved')

        for (const f of cur.fragments) {
            const nf = freshById.get(f.id)
            if (!nf) continue
            f.anchors = nf.anchors
            if (stateOf(f.id) === 'saved') saves.syncSaved(f, nf)
        }

        const removedSaved = new Set(cur.fragments
            .filter(f => !freshById.has(f.id) && !unreadable.has(f.id) && stateOf(f.id) === 'saved')
            .map(f => f.id))
        const added = fresh.fragments.filter(nf => !cur.fragments.some(f => f.id === nf.id))

        if (anyUnsaved) {

            // 有未保存编辑：保持现有顺序、尾部追加新增，重排等保存后自然对齐
            cur.fragments = cur.fragments.filter(f => !removedSaved.has(f.id)).concat(added)
        }
        else {

            // 全部已保存：完全跟随盘面（顺序 / 增 / 删）
            cur.fragments = fresh.fragments.map(nf => cur.fragments.find(f => f.id === nf.id) ?? nf)
        }
    }

    /** §10.1 暂存：AI 流式 / 流水线批量写期间不实时分流，结束瞬间合成大批次补推 */
    const STASH_TIMEOUT_MS = 5 * 60_000
    let stashActive = false
    let stashFiles = new Set<string>()
    let stashTimer: ReturnType<typeof setTimeout> | null = null

    function stashFsFiles(files: string[]): void {
        if (!stashActive) {
            stashActive = true
            stashTimer = setTimeout(() => {

                // 超时降级：流水线异常挂住——全量兜底并恢复实时处理
                exitStash(false)
                void refresh()
                scheduleCompile()
            }, STASH_TIMEOUT_MS)
        }
        for (const f of files) stashFiles.add(f)
    }

    /** 退出暂存；flush=true 把累积路径作为合成大批次走 §8.2 分流 */
    function exitStash(flush: boolean): void {
        if (stashTimer) {
            clearTimeout(stashTimer)
            stashTimer = null
        }
        const batch = stashFiles
        stashFiles = new Set()
        stashActive = false
        if (flush && batch.size > 0 && root.value) routeFsBatch(batch)
    }

    // 流结束（busyWriting 回落）即补推暂存批次
    watch(busyWriting, (busy, was) => {
        if (was && !busy && stashActive) exitStash(true)
    })

    /** 事件订阅（store 单例，只注册一次；非 Tauri 环境静默失败） */
    async function setupFsWatch(): Promise<void> {
        try {
            await onFsChanged(onFsFiles)
            await onWatchState(st => {
                watchState.value = st
                if (st.state === 'stopped' && st.reason) {
                    ElMessage.warning(`文件监听已停止：${st.reason}`)
                }
            })
        }
        catch {

            // 纯浏览器环境无 Tauri 事件可订阅
        }
    }
    void setupFsWatch()

    /** 文件监听跟随项目（对偶 mcpFollowProject）：随打开启动，切书自动重启 */
    async function watchFollowProject(newRoot: string): Promise<void> {
        try {
            watchState.value = await api.watchStart(newRoot)
        }
        catch {

            // 监听不可用不阻塞项目打开
        }
    }

    // ── 编译 ────────────────────────────────────────────────
    let compileTimer: ReturnType<typeof setTimeout> | null = null
    function scheduleCompile() {
        if (compileTimer) clearTimeout(compileTimer)
        compileTimer = setTimeout(() => void runCompile(), 1200)
    }

    // 同书并发编译只认最新一次请求：旧回执（含逆序返回、同路径重开跨会话）
    // 不得覆盖较新的结果（如刚出现的 Error 被旧空结果抹成通过）。
    let compileSeq = 0

    async function runCompile(): Promise<void> {
        if (!root.value) return
        const rootAtCall = root.value
        const sessionAtCall = session
        const request = ++compileSeq
        try {
            const result = await api.compileProject(rootAtCall)

            // 旧项目响应不能污染新项目（编译在途切了项目就整组丢弃）；
            // 同书逆序返回 / 同路径重开的旧回执同样作废（只采纳最新有效结果）
            if (root.value !== rootAtCall || session !== sessionAtCall || request !== compileSeq) return
            compileResult.value = result

            // 正文/配置变化后例外可能增删、问题可能消失或复发：例外表总是
            // 跟随重查（含空表起步时外部新增的首条例外、损坏配置 → 错误横幅）
            void refreshIgnored()
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall || request !== compileSeq) return
            ElMessage.error((err as Error).message)
        }
    }

    // ── 单条诊断忽略（RFC-0005 §6）────────────────────────
    // 匹配/吞诊断完全由后端按稳定键执行，前端只提交键与原因、
    // 展示例外表并跟随后端给出的可忽略状态，绝不自行隐藏 Error。

    /** 项目级忽略例外（含原因与 active 状态）；随项目切换重载 */
    const ignoredDiagnostics = ref<IgnoredDiagnosticDto[]>([])

    /** 例外表读取失败信息（空 = 正常）；失败时列表保持旧值可见 */
    const ignoredListError = ref('')

    /** 正在提交忽略/恢复的条目键（null = 空闲；防止重复提交） */
    const ignoringBusy = ref(false)

    // 例外表最新请求序号：读（refreshIgnored）与写（忽略/恢复）各占一席，
    // 旧回执（逆序返回、跨会话）不落地，也不得覆盖较新的恢复结果。
    let ignoredListSeq = 0

    /** 重读例外表（问题消失/复发后 active 状态以盘面为准） */
    async function refreshIgnored(): Promise<void> {
        if (!root.value) return
        const rootAtCall = root.value
        const sessionAtCall = session
        const request = ++ignoredListSeq
        try {
            const list = await api.listIgnoredDiagnostics(rootAtCall)

            // 旧项目/旧会话响应丢弃；期间又有更新的请求（重读或忽略/恢复写）→ 本回执作废
            if (root.value !== rootAtCall || session !== sessionAtCall || request !== ignoredListSeq) return
            ignoredDiagnostics.value = list.entries
            ignoredListError.value = ''
        }
        catch(err) {
            if (root.value !== rootAtCall || session !== sessionAtCall || request !== ignoredListSeq) return
            ignoredListError.value = (err as Error).message // 面板据此显示错误；旧列表仅留作兜底数据
        }
    }

    /** 忽略一条非 Error 诊断（须填非空原因）；成功 → 同步例外表并立即重编译。
     *  fromRoot：跨 await 交互（原因弹窗）发起时绑定的项目；确认时项目已变 → 拒绝提交。 */
    async function ignoreDiagnostic(d: DiagDto, reason: string, fromRoot?: string): Promise<boolean> {
        if (!root.value || ignoringBusy.value) return false
        if (fromRoot !== undefined && fromRoot !== root.value) {
            ElMessage.warning('项目已切换，本次忽略未提交；请在当前项目重新操作')

            return false
        }
        const trimmed = reason.trim()
        if (!trimmed) {
            ElMessage.warning('请填写忽略原因')

            return false
        }
        if (!d.ignorable) {
            ElMessage.error(d.ignoreBlocker ?? '该诊断不可忽略')

            return false
        }

        const rootAtCall = root.value
        const sessionAtCall = session
        ignoringBusy.value = true
        try {
            const list = await api.ignoreDiagnostic(rootAtCall, {
                source:    d.source,
                code:      d.code,
                entity:    d.entity,
                fragment:  d.fragment,
                structure: d.structure,
                assertion: d.assertion,
                evidence:  d.message,
                severity:  d.severity,
                reason:    trimmed,
            })
            if (root.value !== rootAtCall || session !== sessionAtCall) return false // 切了项目：不改也不提示
            ignoredListSeq++ // 写入即最新：作废在途的旧重读回执
            ignoredDiagnostics.value = list.entries
            ignoredListError.value = ''
            ElMessage.success('已忽略该问题；原因可在下方例外表查看')
            await runCompile()

            return true
        }
        catch(err) {
            if (root.value !== rootAtCall) return false
            ElMessage.error((err as Error).message)

            return false
        }
        finally {
            ignoringBusy.value = false
        }
    }

    /** 恢复一条被忽略的诊断（重新参与检查）；成功 → 同步例外表并立即重编译 */
    async function restoreIgnoredDiagnostic(id: string): Promise<boolean> {
        if (!root.value || ignoringBusy.value) return false
        const rootAtCall = root.value
        const sessionAtCall = session
        ignoringBusy.value = true
        try {
            const list = await api.restoreIgnoredDiagnostic(rootAtCall, id)
            if (root.value !== rootAtCall || session !== sessionAtCall) return false
            ignoredListSeq++ // 写入即最新：作废在途的旧重读回执
            ignoredDiagnostics.value = list.entries
            ignoredListError.value = ''
            ElMessage.success('已恢复该问题的报告')
            await runCompile()

            return true
        }
        catch(err) {
            if (root.value !== rootAtCall) return false
            ElMessage.error((err as Error).message)

            return false
        }
        finally {
            ignoringBusy.value = false
        }
    }

    // ── AI 续写（流式）────────────────────────────────────
    const aiStreamText = ref('')

    async function aiWriteScene(instruction: string | null): Promise<void> {
        if (!root.value || !scene.value) return
        aiWriting.value = true
        aiStreamText.value = ''
        const sceneId = scene.value.id

        // 完成处理幂等：done 消息与命令返回值两条通路谁先到谁触发
        let finished = false
        const finish = async(ids: string[]) => {
            if (finished) return
            finished = true
            try {
                if (ids.length > 0) {
                    await selectScene(sceneId)
                    await refresh()
                    ElMessage.success('续写完成，已加入本场景')
                    void refreshStats()
                }
                else {
                    ElMessage.warning('没有生成任何内容')
                }
            }
            finally {
                aiWriting.value = false
                aiStreamText.value = ''
            }
        }

        try {
            const result = await api.aiWriteScene(root.value, sceneId, instruction, msg => {
                if (msg.kind === 'delta') {
                    aiStreamText.value += msg.text
                }
                else if (msg.kind === 'done') {
                    void finish(msg.text ? msg.text.split(',') : [])
                }
            })
            await finish(result.fragmentIds)
        }
        catch(err) {
            if (!finished) {
                ElMessage.error(`续写失败：${(err as Error).message}`)
                aiWriting.value = false
                aiStreamText.value = ''
            }
        }
    }

    // ── 全书查找替换（RFC-0020）：批量写入与编辑器的衔接 ──────────────
    //
    // 批量替换 / 撤销由 Rust 事务层直接落盘，当前场景里的片段随后经文件监听
    // （或下方的主动刷新）换上新正文。外部文本进 CodeMirror 时默认会进撤销栈：
    // 替换后按 Ctrl/Cmd+Z 会把替换前的正文重新写回去。所以批量写入之前先给受
    // 影响的片段「记一代」，编辑器看到正文变化且代数变了就重置撤销栈（只对批量
    // 写入生效；妙笔改写等其它外部写入维持原行为）。
    const externalEpochs = reactive(new Map<string, number>())

    /** 片段的外部重置代数（批量替换 / 撤销每记一次 +1；编辑器据此重置撤销栈） */
    function externalEpochOf(fragmentId: string): number {
        return externalEpochs.get(fragmentId) ?? 0
    }

    /** 批量写入发起前调用：这些片段接下来的正文变化要重置编辑器撤销栈 */
    function armExternalReset(fragmentIds: string[]): void {
        for (const id of fragmentIds) externalEpochs.set(id, (externalEpochs.get(id) ?? 0) + 1)
    }

    /** 批量写入未发生（过期 / 被阻止 / 全部回滚）时撤销标记 */
    function disarmExternalReset(fragmentIds: string[]): void {
        for (const id of fragmentIds) {
            const left = (externalEpochs.get(id) ?? 0) - 1
            if (left <= 0) externalEpochs.delete(id)
            else externalEpochs.set(id, left)
        }
    }

    /** 批量替换 / 撤销落盘后立即同步（不等文件监听）：按片段批次走既有分流——
     *  重读当前场景、同步章节树与全书字数、重排编译与统计、计代时间线索引。
     *  监听随后送来的同一批文件是内容相等的重复事件，按既有去重规则成为 no-op */
    function afterExternalBatchWrite(changedIds: string[]): void {
        if (!root.value || changedIds.length === 0) return
        routeFsBatch(new Set(changedIds.map(id => `fragments/${id}.md`)))
    }

    /** 片段的草稿状态：null = 没有草稿（已保存）。批量替换执行前用它核对受影响
     *  片段：有未保存 / 保存中 / 冲突 / 保存失败的一律阻止，不丢任何草稿 */
    function draftStateOf(fragmentId: string): SaveState | null {
        return draftFor(fragmentId)?.state ?? null
    }

    /** 用户主动放弃等待：结束 UI 等待态；后台若仍在生成，结果会经 done 消息自动出现 */
    function aiAbandonWait() {
        if (!aiWriting.value) return
        aiWriting.value = false
        aiStreamText.value = ''
        ElMessage.info('已停止等待；若后台仍在生成，完成后会自动出现')
    }

    return {
        root,
        ws,
        scene,
        compileResult,
        loading,
        aiWriting,
        chaptersVersion,
        indexVersion,
        threadsVersion,
        sessionVersion,
        fragmentSave,
        conflicts,
        pausedDrafts:     saves.pausedDrafts,
        unprotected:      saves.unprotected,
        canLeave:         saves.canLeave,
        editFragment,
        beginComposition: saves.beginComposition,
        draftFor,
        characters,
        entityName,
        sceneWordCount,
        draftWords,
        errorCount,
        warningCount,
        ignoredCount,
        openRoot,
        refresh,
        closeProject,
        selectScene,
        cancelNavigation,
        updateScene,
        setSceneStoryTime,
        saveSceneMeta,
        saveFragment,
        resolveConflict,
        openConflict,
        closeConflict,
        conflictTarget,
        insertFragment,
        removeFragment,
        moveFragment,
        setFragmentAnchor,
        removeFragmentAnchor,
        aiAnchorFragment,
        createChapter,
        renameChapter,
        deleteChapter,
        createScene,
        deleteScene,
        createEntity,
        saveEntity,
        deleteEntity,
        mergeEntities,
        resolveUnresolved,
        ignoreUnresolvedRefs,
        deleteUnresolvedRefs,
        addRelation,
        removeRelation,
        updateRelation,
        createThread,
        updateThread,
        advanceThread,
        deleteThread,
        setThreadKnowledge,
        removeThreadKnowledge,
        scheduleCompile,
        retrySave,
        loadVersions,
        readVersion,
        restoreVersion,
        diffVersion,
        deletedFragments,
        deletedInScene,
        refreshDeletedFragments,
        stats,
        refreshStats,
        setDailyGoal,
        watchState,
        runCompile,
        ignoredDiagnostics,
        ignoredListError,
        ignoringBusy,
        refreshIgnored,
        ignoreDiagnostic,
        restoreIgnoredDiagnostic,
        aiStreamText,
        aiWriteScene,
        aiAbandonWait,
        externalEpochOf,
        armExternalReset,
        disarmExternalReset,
        afterExternalBatchWrite,
        draftStateOf,
    }
})

export type { FragmentDto, RelationDto, ThreadDto }

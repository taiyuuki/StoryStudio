// 伏笔追踪看板 — 只读派生视图的加载编排
//
// 状态 / 沉寂 / 排序全部来自后端（thread_board_overview 一次带回，与 Agent 的伏笔
// 沉寂预警共用同一份分析），这里不推导任何业务判断，只决定什么时候拉、参照给谁、
// 失败怎么办。加载结构与不变量沿用 stores/timeline.ts 的同一套写法（同一批修过
// 「刷新失败静默显示旧数据、重开不重试、重开撞在途请求不补拉」的成熟实现）：
// 请求序号 seq + 会话纪元 epoch + 数据指纹三重守卫，迟到的回执不覆盖新状态、
// 不清掉过期标记。stale 的语义：数据（章节 / 结构 / 线索文件与内容 / 观察者档案）
// 或参照变了还没重拉，或最近一次重拉失败。
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import type { ThreadBoardOverviewDto } from '@/api/backend'
import { api } from '@/api/backend'

export const useThreadBoardStore = defineStore('threadBoard', () => {
    const workspace = useWorkspaceStore()
    const ui = useUiStore()

    // ── 数据与视图状态 ──────────────────────────────────────
    const overview = shallowRef<ThreadBoardOverviewDto | null>(null)
    const loading = ref(false)
    const error = ref('')

    /** 数据过期（章节 / 结构 / 线索内容或参照变了还没重拉，或最近一次重拉失败）：
     *  开着就防抖重拉，关着等重开或下次变化；界面据此显示「正在更新…」与过期横幅 */
    const stale = ref(false)

    // ── 参照位置 ──────────────────────────────────────────
    /** 用户在看板上手动选的参照章。未选 = 跟随当前场景（场景 ID 优先，章 ID 回退）；
     *  选了 = 以章为准直到看板关闭——手选期间切场景不动参照，关闭后清掉重新跟随 */
    const pickedChapter = ref<string | null>(null)

    /** 本次请求的参照：手选章优先；否则当前场景（场景 ID，章 ID 作回退） */
    const reference = computed(() => {
        if (pickedChapter.value) return { scene: null, chapter: pickedChapter.value }
        const scene = workspace.scene

        return { scene: scene?.id ?? null, chapter: scene?.chapterId ?? null }
    })

    // ── 数据指纹：参照 + 章节 / 结构（indexVersion）+ 线索文件（threadsVersion）
    //    + 线索内容 + 观察者显示名，任一变化都算数据变了 ──
    // 线索内容盯 workspace.ws?.threads 的序列化串：应用内的创建 / 推进 / 认知修改 /
    // 删除 / 撤销都直接改这棵树，外部改 threads.toml 走 refresh() 整树替换——
    // 内容不变仅引用替换（refresh()）不触发，与线索无关的改动也不触发。
    // 外部改坏 threads.toml 时 refresh() 失败并保留旧 ws.threads，内容串不变，
    // 只有 workspace.threadsVersion 的计代能表达「线索文件变过了」（修好后内容
    // 与原来完全相同同理）。回执里的观察者显示名由后端按实体档案解析，档案
    // 改名 / 删档不在线索内容里，故把实体的 [id, displayName] 对一并纳入
    const threadsKey = computed(() => JSON.stringify(workspace.ws?.threads ?? []))
    const observersKey = computed(() =>
        JSON.stringify((workspace.ws?.entities ?? []).map(e => [e.id, e.displayName])))
    const dataKey = computed(() =>
        `${workspace.indexVersion}|${workspace.threadsVersion}|${threadsKey.value}|${observersKey.value}`)
    const referenceKey = computed(() => `${reference.value.scene ?? ''}|${reference.value.chapter ?? ''}`)
    const fingerprint = (): string => `${dataKey.value}|${referenceKey.value}`

    // ── 加载（序号 + 会话纪元 + 数据指纹三重守卫，迟到的回执不覆盖新状态） ────
    let seq = 0

    // 会话纪元：项目一变或 workspace 的会话一变（openRoot 提交 / closeProject）都
    // 同步 +1，上一会话的在途回执一律作废。起作用的是会话号：同路径重开时 root
    // 不变（GitPanel 恢复存档、首页再次打开同一本书），只有会话号知道这已是新会话。
    // root 一并盯上是防御性的冗余——store 里 root 每次变化都先走 nextSession，
    // 但直接改 root 的调用方（测试、将来的新入口）不该因此漏掉作废
    let epoch = 0
    watch(
        [() => workspace.root, () => workspace.sessionVersion],
        () => { epoch++ },
        { flush: 'sync' },
    )

    // 打开周期：看板每次由关变开 +1。enter 发起时记下周期，回执到达时周期已变 =
    // 用户关掉看板又重新打开过——迟到的跳转成功不得关掉这个新打开的看板（会话
    // 纪元拦不住这种：项目没变，只是开关了一圈）。同步 flush：enter 可能在开关
    // 赋值之后立刻发起（同一拍内），计数必须赶在它取值之前落地；不带 immediate——
    // store 创建时开关已开着也不用先计数（enter 记下 0，之后关→开变 1 照样能检出）
    let openCycle = 0
    watch(() => ui.boardOpen, open => {
        if (open) openCycle++
    }, { flush: 'sync' })

    async function load(): Promise<void> {
        const project = workspace.root
        if (!project) return
        const request = ++seq
        const sessionAtCall = epoch

        // 回执仍然属于发起时的项目、会话，且没有被更新的请求取代，才作数
        const current = () =>
            workspace.root === project && sessionAtCall === epoch && request === seq

        // 这次请求读的是哪一代数据、按哪个参照算的：回执到达时指纹已变，说明
        // 数据是修改之前（或参照不同）算的，不能拿它清掉过期标记——哪怕视图关着
        const atCall = fingerprint()

        // 真正发起加载，挂着的防抖重拉就没有存在意义了：这次读的就是当前一代
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }

        loading.value = true
        error.value = ''
        try {
            const data = await api.threadBoardOverview(
                project,
                reference.value.scene,
                reference.value.chapter,
            )
            if (!current()) return
            overview.value = data
            stale.value = fingerprint() !== atCall
        }
        catch(err) {

            // 失败保留旧数据，但绝不能静默：标过期 + 记原因，界面给出横幅与重试。
            // 不自动再发——重试只在用户点重试、数据再变、重开看板时发生
            if (!current()) return
            error.value = (err as Error).message
            stale.value = true
        }
        finally {
            if (current()) loading.value = false
        }
    }

    let reloadTimer: ReturnType<typeof setTimeout> | null = null

    function scheduleReload(): void {
        if (reloadTimer) clearTimeout(reloadTimer)
        reloadTimer = setTimeout(() => {
            reloadTimer = null
            if (!ui.boardOpen) return // 关着不自动重拉：重开时 open watcher 见过期立即拉
            if (!stale.value) return // 已有请求把当前一代拉回来了：这次意图已达成

            // 在途请求不重复发：等它落地（成功清过期 / 失败保留过期），
            // 落地后仍过期就再等一个防抖窗口补拉
            if (loading.value) {
                scheduleReload()

                return
            }
            void load()
        }, 150)
    }

    // 数据或参照一变，旧数据立即失效（同步 flush，不给「开着时从不标过期」留窗口）：
    // 开着再防抖重拉（重拉中旧内容保留不闪空），关着等重开。触发面见 dataKey：
    // 章节 / 结构（indexVersion，含前端自身落盘）、线索文件代数、线索内容与
    // 观察者显示名。参照变化包括手选章与（未手选时）当前场景变化
    watch([dataKey, referenceKey], () => {
        if (!workspace.root) return
        stale.value = true
        if (ui.boardOpen) scheduleReload()
    }, { flush: 'sync' })

    // 视图打开：没有数据或已过期 → 立即拉取（过期含刷新失败：重开必须重试）。
    // 关闭时清掉手选章：下次打开重新跟随当前场景（参照随之变化走上面的 watcher，
    // 关着只标过期，重开立即拉）
    watch(() => ui.boardOpen, open => {
        if (!open) {
            pickedChapter.value = null

            return
        }
        if (!workspace.root) return

        // 在途请求不重复发；但「开着 + 在途 + 过期」的回执可能早于更新的修改，
        // 落地后仍然过期——裸 return 会把这个状态永久留在界面上（无提示也无横幅）。
        // 排一次防抖补拉把不变量接住：到点时不再过期就什么都不做，仍过期就补拉，
        // 仍在途就继续等
        if (loading.value) {
            scheduleReload()

            return
        }
        if (!overview.value || stale.value) void load()
    }, { immediate: true })

    // 切换会话：换了项目，或同一项目重开（恢复存档后磁盘内容可能已不同）——数据、
    // 错误、过期标记与手选章清空（筛选 / 展开态由视图的 :key 重挂载重置），
    // 看板开着就重新加载；在途回执由纪元守卫作废——旧会话 / 旧书的结果不能覆盖新书。
    // 先清手选章：参照随之变化会走上面的 watcher（stale + 排防抖），下面的复位与
    // load() 会把它接住——这次请求读的就是清完之后的那一代
    watch([() => workspace.root, () => workspace.sessionVersion], ([root]) => {
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }
        overview.value = null
        loading.value = false
        error.value = ''
        pickedChapter.value = null
        stale.value = false
        if (root && ui.boardOpen) void load()
    })

    // ── 动作 ────────────────────────────────────────────────
    /** 手动选参照章：之后以章为准（场景变化不再改变参照），直到看板关闭。
     *  参照变化走上面的 watcher：开着防抖重拉，重拉在途则落地后补拉 */
    function pickChapter(chapterId: string): void {
        if (pickedChapter.value === chapterId) return
        pickedChapter.value = chapterId
    }

    /** 手动刷新 / 重试：在途时忽略（不重复发），否则立即重拉 */
    function refresh(): void {
        if (loading.value || !workspace.root) return
        void load()
    }

    /** 从看板跳回正文：只有「本次导航成功、仍是发起时的项目会话（纪元未变）、
     *  且还是同一次看板打开（打开周期未变）」才关板——selectScene 返回明确结果，
     *  不再拿「当前场景 ID 是否等于目标」推断成败（跨书同 ID、同场景重读失败、
     *  关板重开的迟到成功都会误判）。失败 / 被作废留在看板，失败提示由
     *  workspace.selectScene 自己给出 */
    async function enter(sceneId: string): Promise<void> {
        const sessionAtCall = epoch
        const openAtCall = openCycle
        const result = await workspace.selectScene(sceneId)
        if (result !== 'success') return
        if (epoch !== sessionAtCall || openCycle !== openAtCall) return
        if (!ui.boardOpen) return
        ui.boardOpen = false
    }

    return {
        overview,
        loading,
        error,
        stale,
        pickedChapter,
        reference,
        load,
        pickChapter,
        refresh,
        retry: refresh,
        enter,
    }
})

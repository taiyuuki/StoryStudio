// 写作进度看板 — 只读概览的加载编排（右栏面板）
//
// 数据全部来自 progress_overview 的整份只读快照，这里不推导任何业务判断，
// 只决定什么时候拉、失败怎么办。加载结构沿用 stores/threadBoard.ts 的同一套
// 写法（请求序号 seq + 会话纪元 epoch + 数据指纹三重守卫）：迟到的回执不覆盖
// 新状态、不清掉过期标记。stale 的语义：数据（片段 / 结构 / 章节 / 大纲 /
// 实体文件事件与前端自身落盘）变了还没重拉，或最近一次重拉失败。
// 与伏笔看板的两点差异：开关是右栏面板（ui.activePanel === 'progress'，随
// localStorage 持久化恢复）；「继续写作」成功后面板保持打开——作者看着看板
// 继续写、行上有「正在写」标记，失败 / 作废也留在看板（错误提示由
// workspace.selectScene 自己给）。
import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import type { ProgressOverviewDto } from '@/api/backend'
import { api } from '@/api/backend'

export const useProgressStore = defineStore('progress', () => {
    const workspace = useWorkspaceStore()
    const ui = useUiStore()

    // ── 数据与视图状态 ──────────────────────────────────────
    const overview = shallowRef<ProgressOverviewDto | null>(null)
    const loading = ref(false)
    const error = ref('')

    /** 数据过期（文件变了还没重拉，或最近一次重拉失败）：开着就防抖重拉，
     *  关着等重开或下次变化；界面据此显示「正在更新…」与过期横幅 */
    const stale = ref(false)

    /** 右栏面板开关：看板挂在右栏轨道（不是覆盖层），activePanel 持久化 */
    const panelOpen = computed(() => ui.activePanel === 'progress')

    // ── 当前行标注（行内「正在写」与草稿字数） ────────────────
    /** 当前编辑的场景 ID；null = 没有打开的场景 */
    const currentSceneId = computed(() => workspace.scene?.id ?? null)

    /** 当前场景未保存草稿的实时字数；null = 没有草稿。口径在 workspace store
     *  （fragmentSave 判定 + sceneWordCount），这里只透传给看板 */
    const draftWords = computed(() => workspace.draftWords)

    // ── 数据指纹：索引代数 + 章节脉络代数 + 全书字数 + 书名 ──
    // indexVersion 在片段 / 结构 / 章节 / 大纲 / 实体文件事件与前端自身落盘时
    // 推进（含目标字数修改走 outline.toml 事件）；chaptersVersion 在章节脉络
    // 文件事件时推进。字数与书名盯 ws 的值而非代数：整树替换内容不变时不重拉
    // （与 threadBoard 盯内容串同思路）。指纹只在批次分流 / 落盘时推进——
    // 草稿字数不在指纹里，输入过程不推进，不会每次按键重拉
    const fingerprint = computed(() =>
        `${workspace.indexVersion}|${workspace.chaptersVersion}|${workspace.ws?.totalWords ?? ''}|${workspace.ws?.bookTitle ?? ''}`)

    // ── 加载（序号 + 会话纪元 + 数据指纹三重守卫，迟到的回执不覆盖新状态） ────
    let seq = 0

    // 会话纪元：项目一变或 workspace 的会话一变（openRoot 提交 / closeProject）
    // 同步 +1，上一会话的在途回执一律作废。同路径重开时 root 不变（恢复存档、
    // 首页再次打开同一本书），只有会话号知道这已是新会话；root 一并盯上是
    // 防御性的冗余（直接改 root 的调用方不该漏掉作废）
    let epoch = 0
    watch(
        [() => workspace.root, () => workspace.sessionVersion],
        () => { epoch++ },
        { flush: 'sync' },
    )

    async function load(): Promise<void> {
        const project = workspace.root
        if (!project) return
        const request = ++seq
        const sessionAtCall = epoch

        // 回执仍然属于发起时的项目、会话，且没有被更新的请求取代，才作数
        const current = () =>
            workspace.root === project && sessionAtCall === epoch && request === seq

        // 这次请求读的是哪一代数据：回执到达时指纹已变，说明数据是修改之前
        // 算的，不能拿它清掉过期标记——哪怕面板关着
        const atCall = fingerprint.value

        // 真正发起加载，挂着的防抖重拉就没有存在意义了：这次读的就是当前一代
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }

        loading.value = true
        error.value = ''
        try {
            const data = await api.progressOverview(project)
            if (!current()) return
            overview.value = data
            stale.value = fingerprint.value !== atCall
        }
        catch(err) {

            // 失败保留旧数据，但绝不能静默：标过期 + 记原因，界面给出横幅与
            // 重试。不自动再发——重试只在用户点重试、数据再变、重开面板时发生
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
            if (!panelOpen.value) return // 关着不自动重拉：重开时 panel watcher 见过期立即拉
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

    // 数据一变，旧数据立即失效（同步 flush，不给「开着时从不标过期」留窗口）：
    // 开着再防抖重拉（重拉中旧内容保留不闪空），关着等重开。触发面见 fingerprint
    watch(fingerprint, () => {
        if (!workspace.root) return
        stale.value = true
        if (panelOpen.value) scheduleReload()
    }, { flush: 'sync' })

    // 面板打开：没有数据或已过期 → 立即拉取（过期含刷新失败：重开必须重试）。
    // immediate：作者上次停在「进度」时重开应用（activePanel 持久化恢复）也加载
    watch(panelOpen, open => {
        if (!open) return
        if (!workspace.root) return

        // 在途请求不重复发；但「开着 + 在途 + 过期」的回执可能早于更新的修改，
        // 落地后仍然过期——裸 return 会把这个状态永久留在界面上（无提示也无
        // 横幅）。排一次防抖补拉把不变量接住：到点时不再过期就什么都不做，
        // 仍过期就补拉，仍在途就继续等
        if (loading.value) {
            scheduleReload()

            return
        }
        if (!overview.value || stale.value) void load()
    }, { immediate: true })

    // 切换会话：换了项目，或同一项目重开（恢复存档后磁盘内容可能已不同）——
    // 数据、错误与过期标记清空，在途回执由纪元守卫作废；面板开着就重新加载
    watch([() => workspace.root, () => workspace.sessionVersion], ([root]) => {
        if (reloadTimer) {
            clearTimeout(reloadTimer)
            reloadTimer = null
        }
        overview.value = null
        loading.value = false
        error.value = ''
        stale.value = false
        if (root && panelOpen.value) void load()
    })

    // ── 动作 ────────────────────────────────────────────────
    /** 手动刷新 / 重试：在途时忽略（不重复发），否则立即重拉 */
    function refresh(): void {
        if (loading.value || !workspace.root) return
        void load()
    }

    /** 「继续写作」：复用 workspace.selectScene 的导航契约（'success' | 'failed'
     *  | 'superseded'，调用方需要时可以看返回值）。成功后面板保持打开（作者
     *  看着看板继续写，行上有「正在写」标记）；失败 / 作废也留在看板——错误
     *  提示由 selectScene 自己弹。不自行跳转、不关面板、不建覆盖层 */
    async function enter(sceneId: string): Promise<'failed' | 'success' | 'superseded'> {
        return workspace.selectScene(sceneId)
    }

    return {
        overview,
        loading,
        error,
        stale,
        currentSceneId,
        draftWords,
        load,
        refresh,
        retry: refresh,
        enter,
    }
})

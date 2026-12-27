// workspace 快照与失败回执 — refresh 的会话 / 请求先后守卫（B2），以及文件
// 事件批次的混合分流（B1，routeFsBatch）。
//
// 真实 Pinia（workspace + ui），走真实的 openRoot；refresh_workspace 用
// 「回执策略队列」控制时序（立即成功 / 挂起 / 立即失败），文件事件经
// bridge.listen 注册的 project-fs-changed 回调进入 routeFsBatch 分流
// （写法同 stores/workspace.board-files.spec.ts、stores/timeline.stale.spec.ts）。
//
// 钉住的行为：
// - refresh 的快照只有「发起时的项目 + 发起时的会话 + 最新一次请求」才落地；
//   失败的提示同样只对仍有效的最新请求弹（旧请求失败、切书后失败、关闭项目
//   后失败一律静默）；
// - 混合文件批次按变更类型各自独立判断：该重拉草稿场景就重拉（get_scene），
//   该整树刷新就整树刷新（refresh_workspace 恰好一次）；纯片段批次保持轻量。
import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))

// ui store 在模块加载期就读 localStorage（persist 配置）：必须先于 import 打桩
const stubs = vi.hoisted(() => {
    const storage = new Map<string, string>()
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => storage.get(key) ?? null,
        setItem:    (key: string, value: string) => storage.set(key, value),
        removeItem: (key: string) => storage.delete(key),
        clear:      () => storage.clear(),
    })

    return storage
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: { prompt: vi.fn(), confirm: vi.fn() },
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { ElMessage } from 'element-plus'
import { useWorkspaceStore } from './workspace'

let pinia: ReturnType<typeof createPinia>

// ── 磁盘与回执时序 ──────────────────────────────────────

/** 磁盘上的工作区内容（用例可改，open_project / refresh_workspace 照实返回） */
const disk = {
    entityName:  '林秀',
    threadTitle: '旧信的来客',
}

/** refresh_workspace 的回执策略队列：ok=立即返回磁盘数据、pending=挂起（push
 *  进 refreshWaiters，测试手动放行）、fail=立即拒绝；耗尽后按最后一项 */
type RefreshStep = 'fail' | 'ok' | 'pending'
let refreshPlan: RefreshStep[] = []

/** 在途的 refresh_workspace（策略 pending），按发起顺序排列 */
let refreshWaiters: {
    root:    string
    resolve: (v: unknown) => void
    reject:  (e: unknown) => void
}[] = []

/** 放行第 i 个在途刷新（成功，返回指定书名的快照） */
function releaseRefresh(i: number, bookTitle: string): void {
    const w = refreshWaiters[i]!
    w.resolve(workspaceDto(w.root, bookTitle))
}

/** 放行第 i 个在途刷新（失败） */
function failRefreshAt(i: number): void {
    refreshWaiters[i]!.reject(new Error('刷新工作区失败'))
}

function workspaceDto(root: string, bookTitle = '书') {
    return {
        root,
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle,
        chapters:       [{ id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 1, wordCount: 1 }] }],
        entities:       [{ id: 'lin', kind: 'character', displayName: disk.entityName }],
        relations:      [],
        threads:        [{ id: 't_letter', title: disk.threadTitle, priority: 'main', plantedAt: 'sc_01', revealedAt: null, resolvedAt: null, abandoned: false, dueVolume: null, description: null, goal: null, scope: null, tags: [], knowledge: [] }],
        unresolvedRefs: [],
        totalWords:     1,
    }
}

function baseInvoke(cmd: string, args: { root?: string } = {}) {
    if (cmd === 'open_project') return Promise.resolve(workspaceDto(args.root ?? '/book'))
    if (cmd === 'refresh_workspace') {
        const root = args.root ?? '/book'
        const step = refreshPlan.length > 1 ? refreshPlan.shift()! : refreshPlan[0]!
        if (step === 'pending') {
            return new Promise((resolve, reject) => { refreshWaiters.push({ root, resolve, reject }) })
        }
        if (step === 'fail') return Promise.reject(new Error('刷新工作区失败'))

        return Promise.resolve(workspaceDto(root))
    }
    if (cmd === 'get_scene') {
        return Promise.resolve({
            id:                  'sc_01',
            chapterId:           'ch_01',
            chapterTitle:        '一章',
            title:               '甲',
            pov:                 null,
            mood:                null,
            function:            null,
            summary:             null,
            storyTime:           null,
            unreadableFragments: [],
            fragments:           [],
        })
    }
    if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })

    // 纯片段批次的定向字数同步（D 轮新增的只读查询）：回执与快照同口径（sc_01 / 1 字），
    // 让「纯片段批次不发 refresh_workspace」的断言继续只钉分流行为本身
    if (cmd === 'scene_words_for_fragments') {
        return Promise.resolve({ scenes: [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 1 }], unknownFragmentIds: [], unreadableFragmentIds: [] })
    }
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

const invokeCount = (cmd: string) => bridge.invoke.mock.calls.filter(([c]) => c === cmd).length

/** 事件回调（onFsChanged 注册的 project-fs-changed 处理器） */
function fsCallback(files: string[]) {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files } })
}

/** 300ms 批处理 + 余量 */
async function notify(files: string[]) {
    fsCallback(files)
    await vi.advanceTimersByTimeAsync(500)
}

async function open(root = '/book') {
    pinia = createPinia()
    setActivePinia(pinia)
    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    const ws = useWorkspaceStore()
    await ws.openRoot(root)

    return ws
}

beforeEach(() => {
    vi.useFakeTimers()
    stubs.clear()

    // afterEach 会 unstubAllGlobals：localStorage 每轮都要重新挂回共享 map
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
        clear:      () => stubs.clear(),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；测试里静默即可
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    disk.entityName = '林秀'
    disk.threadTitle = '旧信的来客'
    refreshPlan = ['ok']
    refreshWaiters = []
    bridge.invoke.mockReset()
    vi.mocked(ElMessage.error).mockClear()
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── B1 混合文件事件批次 ─────────────────────────────────

it('混合批次（片段 + 线索 + 实体档案）：重拉草稿场景，整树恰好刷新一次', async() => {
    const ws = await open()
    const scenes0 = invokeCount('get_scene')
    const refresh0 = invokeCount('refresh_workspace')

    disk.entityName = '林秀儿'
    disk.threadTitle = '新的线索名'
    await notify(['fragments/f_0001.md', 'threads.toml', 'entities/characters/lin.toml'])

    expect(invokeCount('refresh_workspace') - refresh0).toBe(1) // 整树恰好一次
    expect(invokeCount('get_scene') - scenes0).toBe(1) // 当前场景照旧重拉
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿') // 实体面板（读 ws）拿到新名字
    expect(ws.ws?.threads[0]?.title).toBe('新的线索名') // 线索面板（读 ws）拿到新标题
    expect(ws.threadsVersion).toBe(1) // 线索代数照旧计
    expect(ws.indexVersion).toBe(1) // 索引代数照旧计
})

it('纯片段批次保持轻量：重拉场景，不发 refresh_workspace', async() => {
    const ws = await open()
    const scenes0 = invokeCount('get_scene')
    const refresh0 = invokeCount('refresh_workspace')

    await notify(['fragments/f_0001.md'])

    expect(invokeCount('get_scene') - scenes0).toBe(1)
    expect(invokeCount('refresh_workspace') - refresh0).toBe(0) // 现状不变：不发整树刷新
    expect(ws.indexVersion).toBe(1)
})

it('仅线索文件：整树刷新一次，不重拉草稿场景', async() => {
    const ws = await open()
    const scenes0 = invokeCount('get_scene')
    const refresh0 = invokeCount('refresh_workspace')

    disk.threadTitle = '新的线索名'
    await notify(['threads.toml'])

    expect(invokeCount('refresh_workspace') - refresh0).toBe(1)
    expect(invokeCount('get_scene') - scenes0).toBe(0) // 不重拉草稿场景
    expect(ws.ws?.threads[0]?.title).toBe('新的线索名')
    expect(ws.threadsVersion).toBe(1)
})

it('仅实体档案：整树刷新一次，不重拉草稿场景', async() => {
    const ws = await open()
    const scenes0 = invokeCount('get_scene')
    const refresh0 = invokeCount('refresh_workspace')

    disk.entityName = '林秀儿'
    await notify(['entities/characters/lin.toml'])

    expect(invokeCount('refresh_workspace') - refresh0).toBe(1)
    expect(invokeCount('get_scene') - scenes0).toBe(0) // 不重拉草稿场景
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿')
    expect(ws.indexVersion).toBe(1)
})

it('片段 + structure.toml：整树仍只一次，章节树计代与找回列表照旧', async() => {
    const ws = await open()
    const scenes0 = invokeCount('get_scene')
    const refresh0 = invokeCount('refresh_workspace')
    const deleted0 = invokeCount('deleted_fragments')

    await notify(['fragments/f_0001.md', 'structure.toml'])

    expect(invokeCount('refresh_workspace') - refresh0).toBe(1) // 整树仍只一次
    expect(invokeCount('get_scene') - scenes0).toBe(1) // 场景重拉
    expect(invokeCount('deleted_fragments') - deleted0).toBe(1) // 找回列表跟随（既有行为）
    expect(ws.chaptersVersion).toBe(1) // 既有行为
})

it('混合批次之后再来的纯片段批次：仍轻量，不再整树刷新', async() => {
    await open()
    await notify(['fragments/f_0001.md', 'threads.toml']) // 混合批次
    const refreshAfterMixed = invokeCount('refresh_workspace')

    await notify(['fragments/f_0002.md']) // 纯片段
    expect(invokeCount('refresh_workspace')).toBe(refreshAfterMixed)
})

// ── B2 refresh 的会话与请求先后守卫 ─────────────────────

it('正常单次刷新照旧落地', async() => {
    const ws = await open()

    disk.entityName = '林秀儿'
    await ws.refresh()
    expect(invokeCount('refresh_workspace')).toBe(1)
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿')
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('顺序完成的两次刷新都落地：不误杀不重叠的请求', async() => {
    const ws = await open()

    disk.entityName = '改名一'
    await ws.refresh()
    expect(ws.ws?.entities[0]?.displayName).toBe('改名一')

    disk.entityName = '改名二'
    await ws.refresh()
    expect(ws.ws?.entities[0]?.displayName).toBe('改名二')
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('连续刷新逆序完成：只留最新请求的数据', async() => {
    const ws = await open()
    refreshPlan = ['pending']
    const r1 = ws.refresh()
    const r2 = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)
    expect(refreshWaiters).toHaveLength(2)

    releaseRefresh(1, '新数据') // r2 先回
    await r2
    expect(ws.ws?.bookTitle).toBe('新数据')

    releaseRefresh(0, '旧数据') // r1 后回：不得覆盖
    await r1
    expect(ws.ws?.bookTitle).toBe('新数据')
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('同路径重开：旧会话的迟到快照不覆盖新会话的 ws', async() => {
    const ws = await open('/book')
    refreshPlan = ['pending']
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    await ws.openRoot('/book') // GitPanel 恢复存档 / 首页再次打开同一本书
    expect(ws.ws?.bookTitle).toBe('书') // 新会话自己的快照

    releaseRefresh(0, '上一会话的快照') // 这时才回：root 相同、也没有更新的请求拦它
    await stale
    expect(ws.ws?.bookTitle).toBe('书') // 不能落进新会话
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('当前刷新失败：提示并保留旧 ws', async() => {
    const ws = await open()
    refreshPlan = ['fail']

    await ws.refresh()
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 刷新工作区失败')
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀') // 旧快照保留
})

it('旧请求失败：静默，不覆盖新请求的数据', async() => {
    const ws = await open()
    refreshPlan = ['fail', 'ok']
    disk.entityName = '林秀儿'

    const r1 = ws.refresh() // 失败的那次
    const r2 = ws.refresh() // 更新的请求，成功
    await r1
    await r2
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀儿')
    expect(ElMessage.error).not.toHaveBeenCalled() // 旧请求的失败不提示
})

it('跨书：切书后在途的旧快照不落进新书、失败不提示', async() => {
    const ws = await open('/book-a')
    refreshPlan = ['pending']
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)

    await ws.openRoot('/book-b')
    expect(ws.root).toBe('/book-b')

    failRefreshAt(0) // 书 A 的刷新这时才失败
    await stale
    expect(ws.root).toBe('/book-b')
    expect(ws.ws?.entities[0]?.displayName).toBe('林秀') // 新书自己的快照原样
    expect(ElMessage.error).not.toHaveBeenCalled() // 切书后的失败静默
})

it('关闭项目后迟到的快照：不恢复已清空的 ws，失败静默', async() => {
    const ws = await open()
    refreshPlan = ['pending']
    const stale = ws.refresh()
    await vi.advanceTimersByTimeAsync(0)
    ws.closeProject()
    expect(ws.ws).toBeNull()

    failRefreshAt(0) // 关闭之后才失败
    await stale
    expect(ws.ws).toBeNull()
    expect(ElMessage.error).not.toHaveBeenCalled() // 关闭后的失败不提示
})

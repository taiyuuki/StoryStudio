// 时间线接线 — workspace 侧单测：indexVersion 计代、setSceneStoryTime、
// 以及「时间线开关不碰编辑状态」的编辑保护回归。
//
// 真实 Pinia（workspace + ui + timeline），只在 Tauri 边界控制 invoke 与事件时序。
import { createPinia, setActivePinia } from 'pinia'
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
import { useThreadBoardStore } from './threadBoard'
import { useTimelineStore } from './timeline'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'

const setSceneTime = vi.fn()
const updateScene = vi.fn()
const compile = vi.fn()

/** 事件回调（onFsChanged 注册的 project-fs-changed 处理器） */
function fsCallback(files: string[]) {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files } })
}

async function notify(files: string[]) {
    fsCallback(files)
    await vi.advanceTimersByTimeAsync(300)
}

function sceneDetail(id: string) {
    return {
        id,
        chapterId:    'ch_01',
        chapterTitle: '第一章',
        title:        id === 's' ? '渡口' : null,
        pov:          null,
        mood:         null,
        function:     null,
        summary:      null,
        storyTime:    null,
        fragments:    [
            { id: 'f', text: 'A\n', anchors: [], wordCount: 1 },
            { id: 'g', text: 'G\n', anchors: [], wordCount: 1 },
        ],
    }
}

/** 通用 invoke 分发；单测内可用 mockImplementationOnce 覆盖特定命令 */
function baseInvoke(cmd: string, args: { root?: string; sceneId?: string; fragmentId?: string } = {}) {
    if (cmd === 'open_project') {
        return Promise.resolve({
            root:           args.root,
            name:           '书',
            bookTitle:      '书',
            chapters:       [{ id: 'ch_01', title: '第一章', scenes: [{ id: 's' }] }],
            entities:       [],
            relations:      [],
            threads:        [],
            unresolvedRefs: [],
            totalWords:     0,
        })
    }
    if (cmd === 'get_scene') return Promise.resolve(sceneDetail(args.sceneId ?? ''))
    if (cmd === 'compile_project') return compile(args)
    if (cmd === 'set_scene_story_time') return setSceneTime(args)
    if (cmd === 'update_scene') return updateScene(args)
    if (cmd === 'timeline_overview') {
        return Promise.resolve({
            bookTitle:     '书',
            eras:          [],
            volumes:       [],
            chapters:      [],
            entities:      [],
            scenes:        [],
            story:         [],
            reading:       [],
            stats:         { total: 0, dated: 0, unplaced: 0, unset: 0, earliest: null, latest: null },
            largeJumpDays: 360,
            warnings:      [],
        })
    }
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'thread_board_overview') {
        return Promise.resolve({
            reference:  { source: 'none', sceneId: null, chapterId: null, chapterNo: null, totalChapters: 1 },
            chapters:   [],
            threads:    [],
            thresholds: { main: 10, minor: 20 },
            warnings:   [],
        })
    }
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
    if (cmd === 'set_fragment_anchor' || cmd === 'remove_fragment_anchor') return Promise.resolve([])
    if (cmd === 'write_fragment') return Promise.resolve({ status: 'saved', text: 'B\n' })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

async function open(root = '/book') {
    setActivePinia(createPinia())
    const store = useWorkspaceStore()
    await store.openRoot(root)

    return store
}

beforeEach(() => {
    vi.useFakeTimers()
    stubs.clear()

    // afterEach 会 unstubAllGlobals：localStorage 每轮都要重新挂回共享 map
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
    })

    // 真实 ui store 需要 document（applyTheme 改 classList）；测试里静默即可
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })

    bridge.listen.mockReset()
    setSceneTime.mockReset()
    updateScene.mockReset().mockResolvedValue(['title'])
    compile.mockReset().mockResolvedValue({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    bridge.invoke.mockImplementation(baseInvoke)
    vi.mocked(ElMessage.error).mockClear()
    vi.mocked(ElMessage.warning).mockClear()
})

afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

it('indexVersion：相关文件事件自增，无关事件不动', async() => {
    const store = await open()
    const timeline = useTimelineStore()
    expect(store.indexVersion).toBe(0)
    expect(timeline.overview).toBeNull() // 时间线未打开：只标过期，不拉数据

    await notify(['fragments/f_0001.md'])
    expect(store.indexVersion).toBe(1)

    await notify(['structure.toml'])
    expect(store.indexVersion).toBe(2)

    await notify(['chapters.toml', 'outline.toml'])
    expect(store.indexVersion).toBe(3) // 一个批次计一代（不按文件数重复计）

    await notify(['worldview/timeline.toml'])
    expect(store.indexVersion).toBe(4)

    await notify(['entities/c_lin.md'])
    expect(store.indexVersion).toBe(5) // 实体档案也是场景索引的输入（显示名）

    await notify(['relations.toml', 'notes.txt'])
    expect(store.indexVersion).toBe(5) // 无关事件不自增
})

it('本地改动成功后 indexVersion 也自增（updateScene / 锚点）', async() => {
    const store = await open()
    const before = store.indexVersion

    await store.updateScene('s', { title: '新名' })
    expect(store.indexVersion).toBe(before + 1)

    const afterTitle = store.indexVersion
    await store.setFragmentAnchor('f', 'c_lin', 'appears')
    expect(store.indexVersion).toBe(afterTitle + 1)
})

it('updateScene 返回成败：失败已提示、本地不动、不计代（表单据此留在原地）', async() => {
    const store = await open()
    const before = store.indexVersion

    expect(await store.updateScene('s', { title: '新名' })).toBe(true)
    expect(store.scene?.title).toBe('新名')
    expect(store.indexVersion).toBe(before + 1)

    updateScene.mockRejectedValueOnce(new Error('磁盘只读'))
    expect(await store.updateScene('s', { title: '再改名' })).toBe(false)
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 磁盘只读')
    expect(store.scene?.title).toBe('新名')
    expect(store.indexVersion).toBe(before + 1)
})

it('setSceneStoryTime 成功：storyTime 落到当前场景、调度重编译、计代自增', async() => {
    const store = await open()
    const beforeVersion = store.indexVersion
    const compilesBefore = compile.mock.calls.length

    setSceneTime.mockResolvedValueOnce({ year: 1023, month: 9 })
    expect(await store.setSceneStoryTime('s', '1023-9', '3天')).toBe(true)

    expect(setSceneTime).toHaveBeenCalledWith({ root: '/book', sceneId: 's', anchor: '1023-9', gap: '3天' })
    expect(store.scene?.storyTime).toEqual({ year: 1023, month: 9 })
    expect(store.indexVersion).toBe(beforeVersion + 1)

    await vi.advanceTimersByTimeAsync(1300)
    expect(compile.mock.calls.length).toBeGreaterThan(compilesBefore)

    // 后端返回 null = 清除
    setSceneTime.mockResolvedValueOnce(null)
    expect(await store.setSceneStoryTime('s', '', '')).toBe(true)
    expect(store.scene?.storyTime).toBeNull()
})

it('setSceneStoryTime 失败：提示错误、不改本地状态、不调度重编译', async() => {
    const store = await open()
    const beforeVersion = store.indexVersion
    const compilesBefore = compile.mock.calls.length

    setSceneTime.mockRejectedValueOnce(new Error('时间锚无法解析'))
    expect(await store.setSceneStoryTime('s', '不合法的时间')).toBe(false)

    // api 层把非字符串错误统一包成 Error（String(err) 带前缀）
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 时间锚无法解析')
    expect(store.scene?.storyTime).toBeNull()
    expect(store.indexVersion).toBe(beforeVersion)

    await vi.advanceTimersByTimeAsync(1300)
    expect(compile.mock.calls.length).toBe(compilesBefore)
})

it('反复开关时间线：未保存草稿与冲突稿原样，不产生多余写盘', async() => {
    const store = await open()
    useTimelineStore() // 挂上时间线 store：开关会真实走它的 watcher
    const ui = useUiStore()

    let releaseF!: (v: unknown) => void

    // f 的保存挂起（草稿一直存在）；g 的保存撞上外部改动 → 冲突暂停
    bridge.invoke.mockImplementation(async(cmd: string, args: { fragmentId?: string } = {}) => {
        if (cmd === 'write_fragment' && args.fragmentId === 'f') {
            return new Promise(resolve => { releaseF = resolve })
        }
        if (cmd === 'write_fragment') return { status: 'conflict', disk: null }

        return baseInvoke(cmd, args)
    })

    store.editFragment('f', '我的未保存稿')
    store.editFragment('g', '冲突稿')
    await vi.advanceTimersByTimeAsync(800) // 两份草稿各自防抖到期
    expect(bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'write_fragment')).toHaveLength(2)
    expect(store.conflicts.g).toBeTruthy()

    for (let i = 0; i < 4; i++) {
        ui.timelineOpen = !ui.timelineOpen
        await vi.advanceTimersByTimeAsync(400) // 覆盖防抖窗口的一半以上
    }

    expect(bridge.invoke.mock.calls.filter(([cmd]) => cmd === 'write_fragment')).toHaveLength(2) // 没有多余写盘
    expect(store.draftFor('f')).toMatchObject({ local: '我的未保存稿' })
    expect(store.pausedDrafts).toHaveLength(1)
    expect(store.draftFor('g')).toMatchObject({ state: 'conflict' })

    releaseF({ status: 'saved', text: '我的未保存稿\n' })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.draftFor('f')).toBeUndefined() // 放行后正常收尾，不因开关受影响
})

it('关闭项目时收掉时间线开关：回首页再打开另一本书，不带过去；同路径重开不算关项目', async() => {
    const store = await open()
    useTimelineStore()
    const ui = useUiStore()

    ui.timelineOpen = true
    expect(store.closeProject()).toBe(true)

    // 带过去的话：新工作台以「时间线开着」挂载，编辑器 inert、时间线却没挂上
    expect(ui.timelineOpen).toBe(false)

    // 同路径重开（恢复存档、首页再次打开同一本书）走的是 openRoot：视图开着就重新加载，开关不动
    ui.timelineOpen = true
    await store.openRoot('/book')
    expect(ui.timelineOpen).toBe(true)
})

it('关闭项目时收掉看板开关：回首页再打开另一本书，不带过去；同路径重开不算关项目', async() => {
    const store = await open()
    useThreadBoardStore() // 挂上看板 store：开关会真实走它的 watcher
    const ui = useUiStore()

    ui.boardOpen = true
    expect(store.closeProject()).toBe(true)

    // 带过去的话：新工作台以「看板开着」挂载，编辑器 inert、看板却没挂上
    expect(ui.boardOpen).toBe(false)

    // 同路径重开走的是 openRoot：看板开着照旧重新加载，开关不动
    ui.boardOpen = true
    await store.openRoot('/book')
    expect(ui.boardOpen).toBe(true)
})

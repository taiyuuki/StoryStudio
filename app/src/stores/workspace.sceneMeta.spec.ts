// 场景设定保存的会话绑定 — workspace 侧单测：updateScene / setSceneStoryTime /
// saveSceneMeta 的回执跨过「切书 / 关闭项目 / 同路径重开」时，不得写进新会话的
// 本地状态（两本书场景 ID 相同，sc_01 全程贯穿），第二步也不得发到切换后的项目上。
//
// 真实 Pinia（workspace + ui），只在 Tauri 边界控制 invoke 与事件时序：
// 模拟磁盘是一份可变对象（update_scene / set_scene_story_time 改它，
// open_project / get_scene / refresh_workspace 读它），写请求用手动
// resolve / reject 的 deferred 挂住，测试自己决定回执何时到达。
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
import { useWorkspaceStore } from './workspace'
import type { StoryTimeDto } from '@/api/backend'

// ── 模拟磁盘 ──────────────────────────────────────────────

interface SceneState {
    title:     string | null
    pov:       string | null
    mood:      string | null
    function:  string | null
    summary:   string | null
    storyTime: StoryTimeDto | null
}

interface BookState {
    name:   string
    scenes: Map<string, SceneState>
}

const disk = { books: new Map<string, BookState>() }

/** 种一本书：单章单场景。两本书永远用同一个场景 ID——跨会话污染正是要拦的缺陷 */
function seedBook(root: string, title: string, storyTime: StoryTimeDto | null = null) {
    disk.books.set(root, {
        name:   root === '/book' ? '甲书' : '乙书',
        scenes: new Map([['sc_01', { title, pov: null, mood: null, function: null, summary: null, storyTime }]]),
    })
}

function sceneOf(root: string, sceneId: string): SceneState {
    const s = disk.books.get(root)?.scenes.get(sceneId)
    if (!s) throw new Error(`模拟磁盘上没有 ${root} 的场景 ${sceneId}`)

    return s
}

// ── 在途写请求（手动 resolve / reject 的 deferred）────────────

interface WriteArgs {
    root:    string
    sceneId: string

    /** update_scene 的三态补丁 */
    patch?: Partial<Pick<SceneState, 'function' | 'mood' | 'pov' | 'summary' | 'title'>>

    /** set_scene_story_time 的锚文本（'' = 清除） */
    anchor?: string | null
    gap?:    string | null
}

interface PendingWrite {
    cmd:    string
    args:   WriteArgs
    settle: (result: unknown) => void
    fail:   (err: Error) => void
}

const pending: PendingWrite[] = []

/** 后端写盘并回执：先改模拟磁盘（后端总是写完才回）再 resolve */
function settleWrite(cmd: string): void {
    const i = pending.findIndex(p => p.cmd === cmd)
    if (i < 0) throw new Error(`没有在途的 ${cmd} 请求`)
    const item = pending.splice(i, 1)[0]
    item.settle(applyWrite(item))
}

/** 后端拒绝：盘面不动，回错误 */
function failWrite(cmd: string, message: string): void {
    const i = pending.findIndex(p => p.cmd === cmd)
    if (i < 0) throw new Error(`没有在途的 ${cmd} 请求`)
    pending.splice(i, 1)[0].fail(new Error(message))
}

/** 模拟后端的写盘逻辑；返回值即回执（update_scene 回改动字段名，时间回落盘值） */
function applyWrite(item: PendingWrite): unknown {
    const s = sceneOf(item.args.root, item.args.sceneId)
    if (item.cmd === 'update_scene') {
        const patch = item.args.patch ?? {}
        const touched: string[] = []
        for (const key of ['title', 'pov', 'mood', 'function', 'summary'] as const) {
            if (patch[key] !== undefined) touched.push(key)
        }
        Object.assign(s, patch)

        return touched
    }

    // set_scene_story_time：'' = 清除；标签锚原样收下（后端怎么解析历法与前端无关）
    const anchor = item.args.anchor ?? ''
    const gap = item.args.gap ?? ''
    const time: StoryTimeDto | null = anchor === '' && gap === '' ? null : { anchor, gap: gap || null }
    s.storyTime = time

    return time
}

// ── invoke 分发 ───────────────────────────────────────────

const compile = vi.fn()

function workspaceDto(root: string) {
    const book = disk.books.get(root)
    if (!book) throw new Error(`模拟磁盘上没有 ${root}`)

    return {
        root,
        name:           book.name,
        author:         null,
        language:       null,
        bookId:         root,
        bookTitle:      book.name,
        chapters:       [{
            id:     'ch_01',
            title:  '第一章',
            scenes: [...book.scenes].map(([id, s]) => ({
                id,
                chapterId:     'ch_01',
                title:         s.title,
                pov:           s.pov,
                mood:          s.mood,
                summary:       s.summary,
                fragmentCount: 0,
                wordCount:     0,
            })),
        }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     0,
    }
}

function sceneDto(root: string, sceneId: string) {
    const s = sceneOf(root, sceneId)

    return {
        id:           sceneId,
        chapterId:    'ch_01',
        chapterTitle: '第一章',
        title:        s.title,
        pov:          s.pov,
        mood:         s.mood,
        function:     s.function,
        summary:      s.summary,
        storyTime:    s.storyTime,
        fragments:    [{ id: 'f', text: 'A\n', anchors: [], wordCount: 1 }],
    }
}

function baseInvoke(cmd: string, args: Partial<WriteArgs> = {}) {
    if (cmd === 'open_project' || cmd === 'refresh_workspace') return Promise.resolve(workspaceDto(args.root!))
    if (cmd === 'get_scene') return Promise.resolve(sceneDto(args.root!, args.sceneId!))

    // 写请求挂起：测试用 settleWrite / failWrite 决定何时回执
    if (cmd === 'update_scene' || cmd === 'set_scene_story_time') {
        return new Promise((resolve, reject) => {
            pending.push({
                cmd,
                args:   { root: args.root!, sceneId: args.sceneId!, patch: args.patch, anchor: args.anchor, gap: args.gap },
                settle: resolve,
                fail:   reject,
            })
        })
    }

    if (cmd === 'compile_project') return compile(args)
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
    if (cmd === 'mcp_server_status') return Promise.resolve({ running: false })
    if (cmd === 'watch_start') return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
    if (cmd === 'watch_stop' || cmd === 'stats_sync_clock' || cmd === 'mcp_server_stop') return Promise.resolve(undefined)
    if (cmd === 'deleted_fragments') return Promise.resolve([])
    if (cmd === 'stats_summary') return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })

    return Promise.reject(new Error(`unexpected command: ${cmd}`))
}

// ── 测试脚手架 ────────────────────────────────────────────

async function open(root = '/book') {
    setActivePinia(createPinia())
    const store = useWorkspaceStore()
    await store.openRoot(root)

    return store
}

/** 排空微任务链：deferred 放行后 store 的 .then 链、routeFsBatch 触发的重读都要落定 */
function pump() {
    return vi.advanceTimersByTimeAsync(0)
}

/** 发出的某条写命令次数 */
function writes(cmd: string) {
    return bridge.invoke.mock.calls.filter(([c]) => c === cmd)
}

/** 章节树里某场景的标题（ws 整树，patchSceneLocal 的另一个污染目标） */
function treeTitle(store: ReturnType<typeof useWorkspaceStore>, sceneId = 'sc_01') {
    return store.ws?.chapters.flatMap(ch => ch.scenes).find(sc => sc.id === sceneId)?.title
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
    compile.mockReset().mockResolvedValue({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    disk.books.clear()
    pending.length = 0
    bridge.invoke.mockImplementation(baseInvoke as typeof bridge.invoke)
    vi.mocked(ElMessage.error).mockClear()
    vi.mocked(ElMessage.warning).mockClear()
    vi.mocked(ElMessage.success).mockClear()
})

afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── 用例 ──────────────────────────────────────────────────

/** 「存了一半」的提醒：属性已落进原项目，时间没来得及提交 */
const HALF_SAVED = '项目已关闭或切换：场景属性已保存到原项目，故事时间未保存'

it('切书：属性回执迟到不写新书本地状态，第二步（时间）绝不再发', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')
    expect(store.scene?.title).toBe('渡口')

    const save = store.saveSceneMeta('sc_01', { title: '改名了' }, { anchor: '1023', gap: '3天' })
    expect(writes('update_scene')).toHaveLength(1)

    await store.openRoot('/other') // 新书同 ID 场景、不同标题
    expect(store.scene?.title).toBe('别册渡口')
    const versionAfterSwitch = store.indexVersion

    settleWrite('update_scene') // 旧回执到达（写的是 /book 的盘）
    expect(await save).toBe('stale')

    expect(writes('set_scene_story_time')).toHaveLength(0)
    expect(store.scene?.title).toBe('别册渡口') // 新书的场景详情未被改写
    expect(treeTitle(store)).toBe('别册渡口') // 新书的章节树标题未被改写
    expect(sceneOf('/other', 'sc_01').title).toBe('别册渡口') // 新书的磁盘也没被碰
    expect(store.indexVersion).toBe(versionAfterSwitch) // 过期写入不计代、不调度编译
})

it('关闭项目：过期回执不碰已清空的本地状态、不弹错误、不发时间请求', async() => {
    seedBook('/book', '渡口')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '改名了' }, { anchor: '1023', gap: '3天' })
    expect(writes('update_scene')).toHaveLength(1)

    expect(store.closeProject()).toBe(true)
    settleWrite('update_scene')
    expect(await save).toBe('stale')

    expect(store.root).toBe('')
    expect(store.ws).toBeNull()
    expect(store.scene).toBeNull()
    expect(writes('set_scene_story_time')).toHaveLength(0)
    expect(ElMessage.error).not.toHaveBeenCalled()

    // 属性已经存进原项目、时间没来得及提交：存了一半要提醒
    expect(ElMessage.warning).toHaveBeenCalledTimes(1)
    expect(ElMessage.warning).toHaveBeenCalledWith(HALF_SAVED)
})

it('同路径重开：旧回执不发时间请求，新会话经补同步收敛到磁盘上的新标题', async() => {
    seedBook('/book', '旧标题')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '1023', gap: '3天' })
    expect(writes('update_scene')).toHaveLength(1)

    store.closeProject()
    await store.openRoot('/book') // 重开时磁盘还是旧标题
    expect(store.scene?.title).toBe('旧标题')

    settleWrite('update_scene') // 磁盘先落上新标题，旧回执才到
    expect(sceneOf('/book', 'sc_01').title).toBe('新标题')
    expect(await save).toBe('stale') // 会话已变：第二步绝不再发

    expect(writes('set_scene_story_time')).toHaveLength(0)

    // routeFsBatch 补的重读：新会话本地从磁盘收敛
    await pump()
    expect(store.scene?.title).toBe('新标题')
    expect(treeTitle(store)).toBe('新标题')
})

it('属性成功、时间被拒：结果 time-failed，错误已提示、标题已更新、时间不动', async() => {
    seedBook('/book', '渡口')
    const store = await open('/book')
    const before = store.indexVersion

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '不合法', gap: '' })
    settleWrite('update_scene')
    await pump() // 第二步（时间）发出
    expect(writes('set_scene_story_time')).toHaveLength(1)

    failWrite('set_scene_story_time', '时间锚无法解析')
    expect(await save).toBe('time-failed')

    // api 层把非字符串错误统一包成 Error（String(err) 带前缀）
    expect(ElMessage.error).toHaveBeenCalledWith('Error: 时间锚无法解析')
    expect(store.scene?.title).toBe('新标题')
    expect(store.scene?.storyTime).toBeNull()
    expect(store.indexVersion).toBe(before + 1) // 只有属性一步计代
})

it('两步之间切书：结果 stale、不发时间请求、给出项目切换警告', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '1023', gap: '' })
    expect(writes('update_scene')).toHaveLength(1)

    await store.openRoot('/other')
    settleWrite('update_scene') // 属性回执到达时会话已变
    expect(await save).toBe('stale')

    expect(writes('set_scene_story_time')).toHaveLength(0)
    expect(ElMessage.warning).toHaveBeenCalledWith(HALF_SAVED)
})

it('时间请求在途切书：回执不写新书的 storyTime、无报错', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '1023', gap: '' })
    settleWrite('update_scene') // 属性一步还在原会话里正常完成
    await pump()
    expect(writes('set_scene_story_time')).toHaveLength(1)

    await store.openRoot('/other')
    expect(store.scene?.storyTime).toBeNull()

    settleWrite('set_scene_story_time') // 时间回执迟到
    expect(await save).toBe('stale')

    expect(store.scene?.title).toBe('别册渡口')
    expect(store.scene?.storyTime).toBeNull() // 新书的时间未被改写
    expect(sceneOf('/other', 'sc_01').storyTime).toBeNull()
    expect(ElMessage.error).not.toHaveBeenCalled()

    // 两步其实都存进了原项目：不算存了一半，不提醒
    expect(ElMessage.warning).not.toHaveBeenCalled()
})

it('时间请求在切书之后被拒：提醒属性已存、时间未存，不弹错误', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '不合法', gap: '' })
    settleWrite('update_scene')
    await pump()
    expect(writes('set_scene_story_time')).toHaveLength(1)

    await store.openRoot('/other')
    failWrite('set_scene_story_time', '时间锚无法解析')
    expect(await save).toBe('stale')

    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ElMessage.warning).toHaveBeenCalledWith(HALF_SAVED)
    expect(sceneOf('/book', 'sc_01').title).toBe('新标题')
    expect(sceneOf('/book', 'sc_01').storyTime).toBeNull()
    expect(store.scene?.title).toBe('别册渡口')
})

it('旧请求在切书之后失败：属性没存下，不能说「已保存到原项目」', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '1023', gap: '' })
    await store.openRoot('/other')
    failWrite('update_scene', '磁盘只读')
    expect(await save).toBe('stale')

    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ElMessage.warning).not.toHaveBeenCalled()
    expect(store.scene?.title).toBe('别册渡口')
    expect(sceneOf('/book', 'sc_01').title).toBe('渡口')
})

it('没有时间要提交、第一步落盘后会话变了：两步都存下了，不提醒', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, null)
    await store.openRoot('/other')
    settleWrite('update_scene')
    expect(await save).toBe('stale')

    expect(sceneOf('/book', 'sc_01').title).toBe('新标题')
    expect(ElMessage.error).not.toHaveBeenCalled()
    expect(ElMessage.warning).not.toHaveBeenCalled()
})

it('两步都成功：saved、标题与时间都落本地、indexVersion +2', async() => {
    seedBook('/book', '渡口')
    const store = await open('/book')
    const before = store.indexVersion

    const save = store.saveSceneMeta('sc_01', { title: '新标题' }, { anchor: '1023', gap: '3天' })
    settleWrite('update_scene')
    await pump() // 第二步（时间）发出
    settleWrite('set_scene_story_time')
    expect(await save).toBe('saved')

    expect(store.scene?.title).toBe('新标题')
    expect(store.scene?.storyTime).toEqual({ anchor: '1023', gap: '3天' })
    expect(treeTitle(store)).toBe('新标题')
    expect(sceneOf('/book', 'sc_01').title).toBe('新标题')
    expect(sceneOf('/book', 'sc_01').storyTime).toEqual({ anchor: '1023', gap: '3天' })
    expect(store.indexVersion).toBe(before + 2)
})

it('直接调用旧动作 updateScene：回执在切书后到达，不改新书的树与场景', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const rename = store.updateScene('sc_01', { title: '改名了' })
    await store.openRoot('/other')
    const versionAfterSwitch = store.indexVersion

    settleWrite('update_scene')
    expect(await rename).toBe(false)

    expect(store.scene?.title).toBe('别册渡口')
    expect(treeTitle(store)).toBe('别册渡口')
    expect(sceneOf('/other', 'sc_01').title).toBe('别册渡口')
    expect(store.indexVersion).toBe(versionAfterSwitch)
})

it('直接调用旧动作 setSceneStoryTime：回执在切书后到达，不改新书的场景', async() => {
    seedBook('/book', '渡口')
    seedBook('/other', '别册渡口')
    const store = await open('/book')

    const timing = store.setSceneStoryTime('sc_01', '1023', '')
    await store.openRoot('/other') // 切书：新书同 ID 场景还没有时间
    expect(store.scene?.storyTime).toBeNull()

    settleWrite('set_scene_story_time') // 写的是 /book 的盘
    expect(await timing).toBe(false)

    expect(store.scene?.storyTime).toBeNull() // 新书的时间未被改写
    expect(sceneOf('/other', 'sc_01').storyTime).toBeNull()
    expect(sceneOf('/book', 'sc_01').storyTime).toEqual({ anchor: '1023', gap: null }) // 旧书的盘已落上
    expect(ElMessage.error).not.toHaveBeenCalled()
})

it('旧动作同路径重开：不算在发起时的会话里生效，本地由补同步从磁盘收敛', async() => {
    seedBook('/book', '渡口')
    const store = await open('/book')

    const timing = store.setSceneStoryTime('sc_01', '1023', '')
    store.closeProject()
    await store.openRoot('/book') // 新会话读到落盘前的时间
    expect(store.scene?.storyTime).toBeNull()

    settleWrite('set_scene_story_time') // 磁盘先落上时间，回执才到
    // 写落了盘，但发起它的会话已经不在：对调用方不算成功（链式调用不会接着往下写）
    expect(await timing).toBe(false)
    expect(sceneOf('/book', 'sc_01').storyTime).toEqual({ anchor: '1023', gap: null })

    await pump()
    expect(store.scene?.storyTime).toEqual({ anchor: '1023', gap: null }) // routeFsBatch 补的重读
})

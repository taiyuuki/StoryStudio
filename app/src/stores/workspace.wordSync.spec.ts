// 字数同步 — 纯片段事件 / 自动保存落盘后，章节树与全书字数跟随磁盘回执
//
// 主管在基线上复现的缺陷：一章一场磁盘正文 10 字，外部把片段改成 20 字并发纯
// 片段事件 → 当前场景经 refreshSceneFromDisk 更新到 20，但 ws.chapters 与
// ws.totalWords 只靠整树刷新（refresh_workspace 快照）更新，纯片段事件又刻意
// 不整树刷新（轻量优化，workspace.refresh.spec 钉着），于是停在 10。
//
// 修复方式：routeFsBatch 对纯片段批次补一次 scene_words_for_fragments 定向
// 同步（后端完整重读受影响场景的全部片段，回执与章节树同一口径），自动保存
// 落盘的 onSaved 回调同样跟进。本文件钉住：批次判定（纯片段才定向同步、混合
// 批次交给整树刷新）、请求守卫（切书 / 同路径重开 / 更新批次的迟到回执不作数）、
// 失败兜底（退回一次整树刷新）、草稿不计入（树与全书只认磁盘）、AI 暂存合成
// 的去重大批次只发一次请求。
//
// 真实 Pinia（workspace + ui），走真实的 openRoot；文件事件经 bridge.listen
// 注册的 project-fs-changed 回调进入 routeFsBatch 分流（写法同
// stores/workspace.refresh.spec.ts）。
import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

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
    ElMessageBox: { confirm: vi.fn() },
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { useWorkspaceStore } from './workspace'

let pinia: ReturnType<typeof createPinia>

// ── 磁盘与回执时序 ──────────────────────────────────────

/** 章节树快照里的一幕：wordCount 是 open_project / refresh_workspace 快照口径 */
interface SceneSeed {
    id:        string
    wordCount: number

    /** 磁盘片段 ID（默认 f_0001）；文件事件与 get_scene 回执都用它 */
    fragmentId?: string

    /** get_scene / 字数回执的磁盘口径（默认与快照一致：外部改完磁盘再发事件） */
    diskWordCount?: number

    /** 多片段场景用：磁盘片段表（覆盖默认的单片段构造，全部按已保存处理） */
    fragments?: { id: string, wordCount: number }[]
}

/** 种子场景的磁盘片段表：显式 fragments 优先，否则按单片段构造 */
function fragmentsOf(s: SceneSeed) {
    return s.fragments ?? [{ id: s.fragmentId ?? 'f_0001', wordCount: s.diskWordCount ?? s.wordCount }]
}

/** 当前「磁盘上」的内容：get_scene / scene_words_for_fragments / 快照照实返回 */
const disk = {

    /** 场景 ID → 片段回执（get_scene 用） */
    sceneFragments: new Map<string, { id: string, text: string, anchors: never[], wordCount: number }[]>(),

    /** 字数回执（scene_words_for_fragments 成功时原样返回） */
    words: [] as { sceneId: string, chapterId: string, fragmentCount: number, wordCount: number }[],

    /** 字数请求失败（下一次起生效） */
    wordsFails: false,

    /** 字数请求挂起（进 wordsWaiters，测试手动放行） */
    wordsHang: false,

    /** 整树快照书名（用例可改，验证混合批次走 refresh_workspace） */
    bookTitle: '书',
}

/** 本轮打开的章节树种子：open_project / refresh_workspace 的快照据此构建 */
let seeds: SceneSeed[] = []

/** scene_words_for_fragments 的调用记录（每次的 fragmentIds 参数，按发起顺序） */
let wordsCalls: string[][] = []

/** 在途的字数请求（disk.wordsHang = true 时），按发起顺序排列 */
let wordsWaiters: { resolve: (v: unknown) => void, reject: (e: unknown) => void }[] = []

/** 整树刷新挂起（refreshHang = true 时）与在途的 refresh_workspace */
let refreshHang = false
let refreshWaiters: { resolve: (v: unknown) => void, reject: (e: unknown) => void }[] = []

function frag(id: string, wordCount: number) {
    return { id, text: '字'.repeat(wordCount), anchors: [] as never[], wordCount }
}

/** 快照：一章 ch_01 装下全部种子场景，全书字数 = 各场景之和（后端同一公式） */
function workspaceSnapshot(root: string) {
    return {
        root,
        name:           '书',
        author:         null,
        language:       null,
        bookId:         'b_root',
        bookTitle:      disk.bookTitle,
        chapters:       [{
            id:     'ch_01',
            title:  '一章',
            scenes: seeds.map(s => ({
                id:            s.id,
                chapterId:     'ch_01',
                title:         null,
                pov:           null,
                mood:          null,
                summary:       null,
                fragmentCount: fragmentsOf(s).length,
                wordCount:     s.wordCount,
            })),
        }],
        entities:       [],
        relations:      [],
        threads:        [],
        unresolvedRefs: [],
        totalWords:     seeds.reduce((sum, s) => sum + s.wordCount, 0),
    }
}

function baseInvoke(cmd: string, args: { root?: string, sceneId?: string, fragmentIds?: string[], text?: string } = {}) {
    if (cmd === 'open_project' || cmd === 'refresh_workspace') {
        if (cmd === 'refresh_workspace' && refreshHang) {
            return new Promise((resolve, reject) => { refreshWaiters.push({ resolve, reject }) })
        }

        return Promise.resolve(workspaceSnapshot(args.root ?? '/book'))
    }
    if (cmd === 'get_scene') {
        return Promise.resolve({
            id:                  args.sceneId ?? '',
            chapterId:           'ch_01',
            chapterTitle:        '一章',
            title:               null,
            pov:                 null,
            mood:                null,
            function:            null,
            summary:             null,
            storyTime:           null,
            unreadableFragments: [],
            fragments:           disk.sceneFragments.get(args.sceneId ?? '') ?? [],
        })
    }
    if (cmd === 'scene_words_for_fragments') {
        wordsCalls.push(args.fragmentIds ?? [])
        if (disk.wordsFails) return Promise.reject(new Error('字数统计失败'))
        if (disk.wordsHang) {
            return new Promise((resolve, reject) => { wordsWaiters.push({ resolve, reject }) })
        }

        return Promise.resolve({ scenes: disk.words.map(w => ({ ...w })), unknownFragmentIds: [], unreadableFragmentIds: [] })
    }
    if (cmd === 'write_fragment') return Promise.resolve({ status: 'saved', text: args.text ?? '' })
    if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })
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

/** 打开一本书：seeds 定章节树快照，磁盘片段默认 f_0001、字数同快照
 *  （外部改盘的用例自己改 disk.sceneFragments / disk.words） */
async function open(scenes: SceneSeed[], root = '/book') {
    seeds = scenes
    disk.sceneFragments = new Map(scenes.map(s => [s.id, fragmentsOf(s).map(f => frag(f.id, f.wordCount))]))
    disk.words = scenes.map(s => ({
        sceneId:       s.id,
        chapterId:     'ch_01',
        fragmentCount: fragmentsOf(s).length,
        wordCount:     s.diskWordCount ?? fragmentsOf(s).reduce((sum, f) => sum + f.wordCount, 0),
    }))
    disk.wordsFails = false
    disk.wordsHang = false
    disk.bookTitle = '书'
    wordsCalls = []
    wordsWaiters = []
    refreshHang = false
    refreshWaiters = []

    pinia = createPinia()
    setActivePinia(pinia)
    bridge.listen.mockReset()
    bridge.invoke.mockImplementation(baseInvoke)
    const ws = useWorkspaceStore()
    await ws.openRoot(root)

    return ws
}

/** 放行第 i 个在途字数请求（成功，返回指定回执） */
function settleWords(i: number, words: { sceneId: string, chapterId: string, fragmentCount: number, wordCount: number }[]) {
    wordsWaiters[i]!.resolve({ scenes: words, unknownFragmentIds: [], unreadableFragmentIds: [] })
}

/** 放行第 i 个在途整树刷新（成功，返回当前种子构建的快照） */
function releaseRefresh(i: number) {
    refreshWaiters[i]!.resolve(workspaceSnapshot('/book'))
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
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── 纯片段事件 → 章节树 / 全书字数跟随 ────────────────────

describe('纯片段事件的字数同步', () => {
    it('主管复现场景：一章一场 10 字、磁盘已是 20 字，纯片段事件后场景 / 章 / 全书都是 20，且不整树刷新', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10, diskWordCount: 20 }])
        const refresh0 = invokeCount('refresh_workspace')

        await notify(['fragments/f_0001.md'])

        expect(ws.sceneWordCount).toBe(20) // 当前场景（refreshSceneFromDisk 既有链路）
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(20) // 章节树（缺陷点）
        expect(ws.ws?.totalWords).toBe(20) // 全书（缺陷点）
        expect(invokeCount('refresh_workspace') - refresh0).toBe(0) // 轻量优化保住：不整树刷新
        expect(wordsCalls).toEqual([['f_0001']]) // 定向同步恰好一次、参数是片段 ID
    })

    it('多场景章：只改其中一幕 → 该幕与章、全书更新，其它幕不动', async() => {
        const ws = await open([
            { id: 'sc_01', wordCount: 10, diskWordCount: 30 },
            { id: 'sc_02', wordCount: 10, fragmentId: 'f_0002' },
        ])

        await notify(['fragments/f_0001.md'])

        const scenes = ws.ws?.chapters[0]?.scenes ?? []
        expect(scenes[0]?.wordCount).toBe(30) // 受影响场景跟随回执
        expect(scenes[1]?.wordCount).toBe(10) // 未受影响场景不动
        expect(ws.ws?.totalWords).toBe(40) // 全书 = 30 + 10
        expect(invokeCount('refresh_workspace')).toBe(0)
        expect(wordsCalls).toEqual([['f_0001']])
    })

    it('一个批次覆盖多个场景：一次请求，两个场景都落地、全书正确', async() => {
        const ws = await open([
            { id: 'sc_01', wordCount: 10 },
            { id: 'sc_02', wordCount: 10, fragmentId: 'f_0002' },
        ])

        disk.words = [
            { sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 2, wordCount: 21 },
            { sceneId: 'sc_02', chapterId: 'ch_01', fragmentCount: 1, wordCount: 34 },
        ]
        await notify(['fragments/f_0001.md', 'fragments/f_0002.md'])

        expect(wordsCalls).toEqual([['f_0001', 'f_0002']]) // 一次请求、ID 按出现序
        const scenes = ws.ws?.chapters[0]?.scenes ?? []
        expect(scenes[0]?.wordCount).toBe(21)
        expect(scenes[1]?.wordCount).toBe(34)
        expect(ws.ws?.totalWords).toBe(55) // 全书 = 21 + 34
        expect(invokeCount('refresh_workspace')).toBe(0)
    })

    it('AI 暂存合成的纯片段大批次（含重复路径）：只发一次字数请求且 ID 去重', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        // §10.1 暂存：AI 写入期间事件不实时分流，结束后合成大批次补推。
        // 真实的 AI 运行横跨多个事件循环（busy = true 先被看见、再回落），
        // 同一拍内的 true→false 会被 Vue 调度合并成「无变化」，先放一拍
        ws.aiWriting = true
        await vi.advanceTimersByTimeAsync(0)
        fsCallback(['fragments/f_0001.md', 'fragments/f_0002.md', 'fragments/f_0001.md'])
        ws.aiWriting = false
        await vi.advanceTimersByTimeAsync(500)

        expect(wordsCalls).toEqual([['f_0001', 'f_0002']]) // 去重、保持出现顺序
        expect(invokeCount('refresh_workspace')).toBe(0)
    })
})

// ── 混合批次与兜底 ────────────────────────────────────────

describe('混合批次与失败兜底', () => {
    it('混合批次（片段 + 实体档案）：整树刷新恰好一次，不再发字数请求，树来自快照', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.bookTitle = '改盘后的书名'
        await notify(['fragments/f_0001.md', 'entities/characters/lin.toml'])

        expect(invokeCount('refresh_workspace')).toBe(1) // 整树恰好一次（既有行为）
        expect(wordsCalls).toEqual([]) // 快照自带全部字数：不重复请求
        expect(ws.ws?.bookTitle).toBe('改盘后的书名') // 树来自整树快照
    })

    it('字数请求失败：退回一次整树刷新兜底，字数不停在旧值', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10, diskWordCount: 20 }])

        disk.wordsFails = true
        await notify(['fragments/f_0001.md'])

        expect(wordsCalls).toHaveLength(1)
        expect(invokeCount('refresh_workspace')).toBe(1) // 兜底刷新（快照带回全部字数）
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(10) // 兜底快照里的磁盘口径
    })

    it('回执场景在章节树里找不到（结构已变、整树还没刷新）：整树刷新兜底', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.words = [{ sceneId: 'sc_ghost', chapterId: 'ch_01', fragmentCount: 1, wordCount: 5 }]
        await notify(['fragments/f_0001.md'])

        expect(wordsCalls).toHaveLength(1)
        expect(invokeCount('refresh_workspace')).toBe(1)
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(10) // 不按回执乱写
    })
})

// ── 迟到回执守卫 ──────────────────────────────────────────

describe('迟到回执守卫', () => {
    it('字数请求在途时切书：旧回执不落进新书', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.wordsHang = true
        await notify(['fragments/f_0001.md'])
        expect(wordsCalls).toHaveLength(1)

        await ws.openRoot('/book2') // 换书：会话纪元 +1
        settleWords(0, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 99 }])
        await vi.advanceTimersByTimeAsync(0)

        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(10) // 新书的快照原样
        expect(ws.ws?.totalWords).toBe(10)
    })

    it('字数请求在途时同路径重开：旧回执不落进新会话', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.wordsHang = true
        await notify(['fragments/f_0001.md'])

        await ws.openRoot('/book') // 同路径重开（恢复存档等）：换会话不换路径
        settleWords(0, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 99 }])
        await vi.advanceTimersByTimeAsync(0)

        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(10)
    })

    it('在途时又来了不同场景的批次：两个回执各自落地，s1 不被 s2 的批次作废', async() => {
        const ws = await open([
            { id: 'sc_01', wordCount: 10 },
            { id: 'sc_02', wordCount: 10, fragmentId: 'f_0002' },
        ])

        disk.wordsHang = true
        await notify(['fragments/f_0001.md']) // 批次 A（场景 sc_01）挂起
        await notify(['fragments/f_0002.md']) // 批次 B（场景 sc_02，更新批次）也挂起
        expect(wordsCalls).toEqual([['f_0001'], ['f_0002']])

        settleWords(0, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 30 }]) // A 这时才回（慢盘）
        await vi.advanceTimersByTimeAsync(0)
        settleWords(1, [{ sceneId: 'sc_02', chapterId: 'ch_01', fragmentCount: 1, wordCount: 55 }]) // B 后回
        await vi.advanceTimersByTimeAsync(0)

        const scenes = ws.ws?.chapters[0]?.scenes ?? []
        expect(scenes[0]?.wordCount).toBe(30) // A 不因「有更新的请求」被整体丢弃
        expect(scenes[1]?.wordCount).toBe(55)
        expect(ws.ws?.totalWords).toBe(85) // 全书 = 30 + 55
    })

    it('同一场景的旧回执不覆盖新回执：先放新批次再放旧批次，树与全书保持新值', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.wordsHang = true
        await notify(['fragments/f_0001.md']) // 请求 A（旧）挂起
        await notify(['fragments/f_0001.md']) // 请求 B（新）挂起
        expect(wordsCalls).toHaveLength(2)

        settleWords(1, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 77 }]) // B 先回（新值）
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(77)
        expect(ws.ws?.totalWords).toBe(77)

        settleWords(0, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 99 }]) // A 后回（更旧）
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(77) // 同场景旧不盖新
        expect(ws.ws?.totalWords).toBe(77)
    })
})

// ── 与整树刷新的互相覆盖 ──────────────────────────────────

describe('与整树刷新的互相覆盖', () => {
    it('方向 1：整树刷新后落地的新树，不被更早发起的字数回执改回旧值', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.wordsHang = true
        await notify(['fragments/f_0001.md']) // R1（旧值 20）先发，挂起
        expect(wordsCalls).toHaveLength(1)

        seeds[0]!.wordCount = 33 // 磁盘快照已变（外部先写片段再动结构的间隙）
        const refreshing = ws.refresh() // Rf 后发，先落地（快照 33）
        await vi.advanceTimersByTimeAsync(0)
        await refreshing
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(33) // 新树已落地

        settleWords(0, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 20 }]) // R1 这时才回
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(33) // 读的是刷新之前的盘：不落地
        expect(ws.ws?.totalWords).toBe(33)
        expect(invokeCount('refresh_workspace')).toBe(1)
    })

    it('方向 2：快照落地不盖掉更晚读盘的字数——落地后对受影响片段补一次同步', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        refreshHang = true
        const refreshing = ws.refresh() // Rf 先发（快照 10），挂起
        await vi.advanceTimersByTimeAsync(0)

        disk.words = [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 44 }]
        await notify(['fragments/f_0001.md']) // R1（读盘较新）在刷新在途期间发起，当场落地
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(44)
        expect(wordsCalls).toEqual([['f_0001']])

        releaseRefresh(0) // Rf 这时才落地：快照把该幕盖回 10
        await refreshing
        await vi.advanceTimersByTimeAsync(0) // 结算：对 f_0001 补一次定向同步

        expect(wordsCalls).toEqual([['f_0001'], ['f_0001']]) // 补拉恰好一次（用刷新后的盘面）
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(44) // 最终是新值
        expect(ws.ws?.totalWords).toBe(44)
    })

    it('刷新失败：基准不抬，在途的字数回执照常落地', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.wordsHang = true
        await notify(['fragments/f_0001.md']) // R1 挂起

        bridge.invoke.mockImplementationOnce(() => Promise.reject(new Error('刷新工作区失败')))
        const refreshing = ws.refresh()
        await vi.advanceTimersByTimeAsync(0) // 刷新失败：只清补拉集合
        await refreshing

        settleWords(0, [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 20 }]) // R1 这时才回
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(20) // 旧树仍在，回执照常落地
        expect(ws.ws?.totalWords).toBe(20)
    })
})

// ── 自动保存与草稿口径 ────────────────────────────────────

describe('自动保存与草稿口径', () => {
    it('自动保存落盘（write_fragment 回执后）：章节树与全书立即跟上', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        disk.words = [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 20 }]
        ws.editFragment('f_0001', '一二三四五六七八九十一二三四五六七八九十')
        await vi.advanceTimersByTimeAsync(800) // 防抖到期 → write_fragment → onSaved
        await vi.advanceTimersByTimeAsync(0)

        expect(invokeCount('write_fragment')).toBe(1)
        expect(wordsCalls).toEqual([['f_0001']]) // 保存回调发起的定向同步
        expect(ws.sceneWordCount).toBe(20)
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(20)
        expect(ws.ws?.totalWords).toBe(20)
    })

    it('草稿不计入树与全书：draftWords 反映草稿本身的字数；保存成功后归 null', async() => {
        const ws = await open([{ id: 'sc_01', wordCount: 10 }])

        expect(ws.draftWords).toBeNull() // 没有草稿

        ws.editFragment('f_0001', '雨夜渡口灯影摇晃人间灯火阑珊') // 14 字草稿（未保存）
        expect(ws.fragmentSave.f_0001).toBe('dirty')
        expect(ws.draftWords).toBe(14) // 草稿本身的实时字数（f.wordCount 还是已保存的 10）
        expect(ws.sceneWordCount).toBe(10) // 场景实时和仍是已保存口径
        expect(ws.ws?.totalWords).toBe(10) // 树与全书仍只反映磁盘

        // 草稿落盘后回执把树推到磁盘口径：草稿标注随之消失
        disk.words = [{ sceneId: 'sc_01', chapterId: 'ch_01', fragmentCount: 1, wordCount: 14 }]
        await vi.advanceTimersByTimeAsync(800)
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.ws?.totalWords).toBe(14)
        expect(ws.draftWords).toBeNull()
    })

    it('多片段场景只有一部分是草稿：draftWords = 草稿字数 + 其余片段已保存字数', async() => {
        const ws = await open([{
            id:        'sc_01',
            wordCount: 15, // 快照口径（10 + 5）
            fragments: [{ id: 'f_0001', wordCount: 10 }, { id: 'f_0002', wordCount: 5 }],
        }])

        expect(ws.draftWords).toBeNull() // 都已保存

        ws.editFragment('f_0001', '雨夜渡口灯影摇晃人间灯火阑珊') // 14 字草稿（防抖在途）
        expect(ws.draftWords).toBe(19) // 14（草稿）+ 5（已保存的 f_0002）
        expect(ws.ws?.chapters[0]?.scenes[0]?.wordCount).toBe(15) // 树仍是磁盘口径
        expect(ws.ws?.totalWords).toBe(15)
    })
})

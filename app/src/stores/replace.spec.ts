// 全书查找替换状态仓库 — 条件 / 预览 / 选择 / 执行 / 撤销恢复的编排回归
//
// 真实 Pinia（workspace + replace + ui，走真实 openRoot），在 Tauri 边界
// mock invoke，预览 / 执行 / 撤销 / 详情用可手动放行的 promise 控制回执时序
// （写法同 stores/review.spec.ts）。每个用例结束销毁 Pinia：store 的
// watcher 不随用例结束停止，留着会串场。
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
    ElMessageBox: {},
}))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { useReplaceStore } from './replace'
import { useWorkspaceStore } from './workspace'
import type {
    BatchDetailDto,
    BatchFragmentDto,
    BatchSummaryDto,
    PlanFragmentDto,
    PlanMatchDto,
    PlanSummaryDto,
    ReplacePlanDto,
    WorkspaceDto,
} from '@/api/backend'

let pinia: ReturnType<typeof createPinia>

// ── 数据构造 ────────────────────────────────────────────

const OPTS = { query: '旧', replacement: '新', caseSensitive: false, regex: false }

function frag(o: Partial<PlanFragmentDto> = {}): PlanFragmentDto {
    return {
        fragmentId:   'f_01',
        sceneId:      'sc_01',
        sceneTitle:   '甲',
        sceneNo:      1,
        chapterId:    'ch_01',
        chapterTitle: '一章',
        chapterNo:    1,
        volumeOrder:  1,
        volumeName:   '一卷',
        fingerprint:  `fp_${o.fragmentId ?? 'f_01'}`,
        matchCount:   1,
        changes:      true,
        ...o,
    }
}

function hit(fragmentId: string, ordinal: number, o: Partial<PlanMatchDto> = {}): PlanMatchDto {
    return {
        id:            `${fragmentId}#${ordinal}`,
        fragmentId,
        ordinal,
        start:         ordinal,
        end:           ordinal + 1,
        matched:       '旧',
        replaced:      '新',
        contextBefore: '前',
        contextAfter:  '后',
        ...o,
    }
}

function plan(fragments: PlanFragmentDto[], matches: PlanMatchDto[], o: Partial<ReplacePlanDto> = {}): ReplacePlanDto {
    const summary: PlanSummaryDto = {
        totalMatches:        matches.length,
        matchedFragments:    fragments.length,
        changedFragments:    fragments.filter(f => f.changes).length,
        scenes:              new Set(fragments.map(f => f.sceneId)).size,
        chapters:            new Set(fragments.map(f => f.chapterId)).size,
        volumes:             new Set(fragments.map(f => f.volumeOrder).filter(v => v > 0)).size,
        unchangedFragments:  fragments.filter(f => !f.changes).length,
        unreadableFragments: 0,
    }

    return {
        planId:      'p_1',
        projectRoot: '/book',
        bookId:      'b',
        createdMs:   1,
        options:     { ...OPTS },
        scope:       { kind: 'all' },
        summary,
        fragments,
        matches,
        unreadable:  [],
        planHash:    'hash',
        ...o,
    }
}

function batch(o: Partial<BatchSummaryDto> = {}): BatchSummaryDto {
    return {
        id:               'b_1',
        kind:             'replace',
        createdMs:        1,
        finishedMs:       2,
        state:            'applied',
        options:          { ...OPTS },
        scope:            { kind: 'all' },
        totalMatches:     1,
        totalFragments:   1,
        writtenFragments: 1,
        chapters:         1,
        message:          null,
        undoneBy:         null,
        undoes:           null,
        ...o,
    }
}

const batchFragment = (fragmentId: string, o: Partial<BatchFragmentDto> = {}): BatchFragmentDto => ({
    fragmentId,
    sceneId:      'sc_01',
    chapterId:    'ch_01',
    chapterTitle: '一章',
    matchCount:   1,
    status:       'written',
    ...o,
})

// ── 桥接：预览 / 执行 / 撤销恢复 / 详情手动放行，其余按 openRoot 真实路径 ──

interface Gate { resolve: (v: unknown) => void, reject: (e: unknown) => void }

let previews: Gate[] = []
let executes: Gate[] = []
let ops: Gate[] = []
let details: Gate[] = []
let writes: Gate[] = []

const pend = (queue: Gate[]): Promise<unknown> =>
    new Promise((resolve, reject) => { queue.push({ resolve, reject }) })

const workspaceDto = (root: string): WorkspaceDto => ({
    root,
    name:           '书',
    author:         null,
    language:       null,
    bookId:         'b',
    bookTitle:      '书',
    chapters:       [{ id: 'ch_01', title: '一章', scenes: [{ id: 'sc_01', chapterId: 'ch_01', title: '甲', pov: null, mood: null, summary: null, fragmentCount: 3, wordCount: 3 }] }],
    entities:       [],
    relations:      [],
    threads:        [],
    unresolvedRefs: [],
    totalWords:     2,
})

const sceneDto = (sceneId: string) => ({
    id:                  sceneId,
    chapterId:           'ch_01',
    chapterTitle:        '一章',
    title:               '甲',
    pov:                 null,
    mood:                null,
    function:            null,
    summary:             null,
    storyTime:           null,
    unreadableFragments: [],
    fragments:           [
        { id: 'f_01', text: 'A\n', anchors: [], wordCount: 1 },
        { id: 'f_02', text: 'B\n', anchors: [], wordCount: 1 },
        { id: 'f_03', text: 'C\n', anchors: [], wordCount: 1 },
    ],
})

const invokeCalls = (cmd: string) => bridge.invoke.mock.calls.filter(([c]) => c === cmd)

/** 新会话：走真实 openRoot（正文片段 f_01 / f_02，章节树 sc_01 一幕） */
async function boot(root = '/book') {
    pinia = createPinia()
    setActivePinia(pinia)
    previews = []
    executes = []
    ops = []
    details = []
    writes = []
    bridge.invoke.mockReset()
    bridge.invoke.mockImplementation((cmd: string, args: Record<string, any> = {}) => {
        switch (cmd) {
            case 'open_project':
            case 'refresh_workspace':
                return Promise.resolve(workspaceDto(args.root ?? root))
            case 'get_scene':
                return Promise.resolve(sceneDto(args.sceneId))
            case 'compile_project':
                return new Promise(() => {}) // 挂起：编译回执与本仓库无关
            case 'list_ignored_diagnostics':
                return Promise.resolve({ entries: [], suppressedCount: 0 })
            case 'mcp_server_status':
                return Promise.resolve({ running: false })
            case 'watch_start':
                return Promise.resolve({ state: 'running', root: args.root, attempt: 0, reason: null })
            case 'watch_stop':
            case 'stats_sync_clock':
                return Promise.resolve(undefined)
            case 'deleted_fragments':
                return Promise.resolve([])
            case 'stats_summary':
                return Promise.resolve({ dailyGoal: 0, today: { manual: 0, ai: 0 }, streakDays: 0, recentDays: [], total: { manual: 0, ai: 0 } })
            case 'scene_words_for_fragments':
                return Promise.resolve({ scenes: [], unknownFragmentIds: [], unreadableFragmentIds: [] })
            case 'write_fragment':
                return pend(writes)
            case 'replace_preview':
                return pend(previews)
            case 'replace_execute':
                return pend(executes)
            case 'replace_undo':
            case 'replace_recover':
                return pend(ops)
            case 'replace_batch_detail':
                return pend(details)
            case 'replace_batches':
                return Promise.resolve([])
            default:
                return Promise.reject(new Error(`unexpected command: ${cmd}`))
        }
    })
    await useWorkspaceStore().openRoot(root)
    await vi.advanceTimersByTimeAsync(0)

    return { ws: useWorkspaceStore(), r: useReplaceStore() }
}

/** 预览一发落地：条件设好后走防抖自动预览，回执用给定计划放行 */
async function previewLand(
    r: ReturnType<typeof useReplaceStore>,
    p: ReplacePlanDto,
    conditions?: Parameters<typeof useReplaceStore.prototype.setConditions>[0],
) {
    r.setConditions(conditions ?? { query: '旧', replacement: '新' })
    await vi.advanceTimersByTimeAsync(400)
    previews[previews.length - 1]!.resolve(p)
    await vi.advanceTimersByTimeAsync(0)
}

beforeEach(() => {
    vi.useFakeTimers()
    stubs.clear()
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => stubs.get(key) ?? null,
        setItem:    (key: string, value: string) => stubs.set(key, value),
        removeItem: (key: string) => stubs.delete(key),
        clear:      () => stubs.clear(),
    })
    vi.stubGlobal('document', { documentElement: { classList: { remove: vi.fn(), add: vi.fn() } } })
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

// ── 条件与预览 ──────────────────────────────────────────

describe('条件变化与预览', () => {
    it('条件一变立即失效（计划 / 勾选清空、过期复位），防抖后自动重预览恰一次', async() => {
        const { r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))
        expect(r.plan?.planId).toBe('p_1')
        expect(r.selectedIds.has('f_01#0')).toBe(true)
        expect(r.currentId).toBe('f_01#0')

        r.setConditions({ query: '旧二' })
        expect(r.plan).toBeNull()
        expect(r.selectedIds.size).toBe(0)
        expect(r.stale).toBe(false)
        expect(r.currentId).toBeNull()

        await vi.advanceTimersByTimeAsync(400)
        expect(previews.length).toBe(2) // 恰一次
        expect(r.previewing).toBe(true)
        previews[1]!.resolve(plan([frag()], [hit('f_01', 0)], { planId: 'p_2' }))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.plan?.planId).toBe('p_2')
        expect(r.previewError).toBe('')
        await vi.advanceTimersByTimeAsync(1000)
        expect(previews.length).toBe(2) // 不再多发
    })

    it('不改条件直接失效：在途预览回执作废，计划、勾选与等待态不残留', async() => {
        const { r } = await boot()
        r.setConditions({ query: '旧' })
        await vi.advanceTimersByTimeAsync(400)
        expect(previews.length).toBe(1)
        expect(r.previewing).toBe(true)

        // 界面直接失效（如取消 / 关闭面板），条件没变——没有条件双保险可依，
        // 只能靠请求序号把在途回执顶掉
        r.invalidate()
        expect(r.plan).toBeNull()
        expect(r.selectedIds.size).toBe(0)

        previews[0]!.resolve(plan([frag()], [hit('f_01', 0)]))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.plan).toBeNull() // 失效之后回执不得再把计划落回来
        expect(r.selectedIds.size).toBe(0)
        expect(r.currentId).toBeNull()
        expect(r.previewing).toBe(false) // 回执已作废，等待态必须复位（否则永远转圈）
    })

    it('预览参数与条件、范围逐字段对应', async() => {
        const { r } = await boot()
        r.setConditions({ query: '龙', replacement: '凤', caseSensitive: true, regex: true })
        r.setScope({ kind: 'chapter', id: 'ch_01' })
        await vi.advanceTimersByTimeAsync(400)
        expect(bridge.invoke).toHaveBeenCalledWith('replace_preview', {
            root:    '/book',
            options: { query: '龙', replacement: '凤', caseSensitive: true, regex: true },
            scope:   { kind: 'chapter', id: 'ch_01' },
        })
    })

    it('查找内容为空不预览（防抖后也不发）', async() => {
        const { r } = await boot()
        r.setConditions({ query: '   ' })
        await vi.advanceTimersByTimeAsync(1000)
        expect(previews.length).toBe(0)
        expect(r.previewing).toBe(false)
        await r.runPreview() // 手动触发同样不查空内容
        expect(previews.length).toBe(0)
    })

    it('预览失败：错误落地、计划为空；等待期间条件又变则旧回执丢弃', async() => {
        const { r } = await boot()
        r.setConditions({ query: '(' })
        await vi.advanceTimersByTimeAsync(400)
        previews[0]!.reject(new Error('正则表达式无效：缺少右括号'))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.previewError).toContain('缺少右括号')
        expect(r.plan).toBeNull()
        expect(r.previewing).toBe(false)

        // 逆序回执：先发 A 后改条件发 B，A 的回执不落地
        r.setConditions({ query: 'A' })
        await vi.advanceTimersByTimeAsync(400)
        r.setConditions({ query: 'B' })
        await vi.advanceTimersByTimeAsync(400)
        previews[2]!.resolve(plan([frag()], [hit('f_01', 0)], { planId: 'p_b' })) // B 先回
        await vi.advanceTimersByTimeAsync(0)
        previews[1]!.resolve(plan([frag()], [hit('f_01', 0)], { planId: 'p_a' })) // A 后回
        await vi.advanceTimersByTimeAsync(0)
        expect(r.plan?.planId).toBe('p_b')
        expect(r.previewError).toBe('')
    })
})

// ── 会话切换（真实 openRoot：换项目 / 同路径重开） ─────────

describe('会话切换', () => {
    it('同路径重开：条件、范围、计划、勾选、历史全部重置', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)], { planId: 'p_1' }))
        r.setScope({ kind: 'chapter', id: 'ch_01' })
        await r.loadHistory()
        void invokeCalls('replace_batches') // 只发不记，重置断言看 history 本身

        await ws.openRoot('/book') // 同一路径重开
        await vi.advanceTimersByTimeAsync(0)
        expect(r.query).toBe('')
        expect(r.replacement).toBe('')
        expect(r.scope).toEqual({ kind: 'all' })
        expect(r.plan).toBeNull()
        expect(r.selectedIds.size).toBe(0)
        expect(r.history).toEqual([])
        expect(r.canExecute).toBe(false)
    })

    it('换项目：条件重置；在途预览 / 执行的回执不落地', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)], { planId: 'p_1' }))
        const ex = r.execute() // 执行在途
        expect(executes.length).toBe(1)
        r.setConditions({ query: 'B' })
        await vi.advanceTimersByTimeAsync(400) // 预览 2 在途（换书前发起）

        const opening = ws.openRoot('/book2')
        await opening
        await vi.advanceTimersByTimeAsync(0)
        expect(r.query).toBe('')

        executes[0]!.resolve({ status: 'applied', batch: batch(), changedFragmentIds: ['f_01'] })
        previews[previews.length - 1]!.resolve(plan([frag()], [hit('f_01', 0)], { planId: 'p_old' }))
        await vi.advanceTimersByTimeAsync(0)
        expect(await ex).toBeNull() // 执行回执丢弃
        expect(r.lastOutcome).toBeNull()
        expect(r.plan).toBeNull() // 预览回执同样不落地
        expect(ws.externalEpochOf('f_01')).toBe(0) // 批量写入标记随会话清掉
    })

    it('在途撤销（详情还没回来）：换会话后详情回执不再发撤销请求', async() => {
        const { ws, r } = await boot()
        const undoing = r.undo('b_1')
        expect(r.busyBatchId).toBe('b_1')

        await ws.openRoot('/book2')
        details[0]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
        await vi.advanceTimersByTimeAsync(0)
        expect(await undoing).toBeNull()
        expect(ops.length).toBe(0) // 没有发出撤销请求
        expect(r.busyBatchId).toBeNull()
    })
})

// ── 草稿阻止 ────────────────────────────────────────────

describe('本地草稿阻止执行', () => {
    it('未保存草稿阻止：block 有值、canExecute false、文案正确', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))
        expect(r.canExecute).toBe(true)

        ws.editFragment('f_01', '改过的草稿')
        expect(r.block?.ids).toEqual(['f_01'])
        expect(r.block?.states.f_01).toBe('dirty')
        expect(r.blockReason).toContain('未保存的修改')
        expect(r.canExecute).toBe(false)
    })

    it('保存中 / 冲突分别给出对应文案', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))

        ws.editFragment('f_01', '保存中')
        await vi.advanceTimersByTimeAsync(800) // 防抖到点提交，写回执挂起
        expect(r.block?.states.f_01).toBe('saving')
        expect(r.blockReason).toContain('正在保存')

        writes[0]!.resolve({ status: 'conflict', disk: '盘面被改过' })
        await vi.advanceTimersByTimeAsync(0)
        expect(r.block?.states.f_01).toBe('conflict')
        expect(r.blockReason).toContain('冲突')
    })

    it('保存失败（error）同样阻止并给出未保存文案', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))

        ws.editFragment('f_01', '保存失败的稿')
        await vi.advanceTimersByTimeAsync(800)
        writes[0]!.reject(new Error('磁盘写失败'))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.block?.states.f_01).toBe('error')
        expect(r.blockReason).toContain('未保存的修改')
    })

    it('不受影响的片段有草稿不阻止；取消勾选该片段后不再阻止', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))

        ws.editFragment('f_02', '计划外片段的草稿') // f_02 不在计划里
        expect(r.block).toBeNull()
        expect(r.canExecute).toBe(true)

        await previewLand(r, plan([frag(), frag({ fragmentId: 'f_02' })], [hit('f_01', 0), hit('f_02', 0)], { planId: 'p_2' }))
        expect(r.block?.ids).toEqual(['f_02']) // 只有计划内且有草稿的片段阻止
        r.toggleMatch('f_02#0', false)
        expect(r.block).toBeNull()
        expect(r.canExecute).toBe(true)
    })

    it('组词期间受影响片段被阻止；结束（未改动）后草稿消失不再阻止', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))

        const finish = ws.beginComposition('f_01', 'A\n')
        expect(r.block?.ids).toEqual(['f_01'])
        expect(r.canExecute).toBe(false)

        finish('A\n') // 组词结束，文本与基线相同 → 草稿撤销
        expect(r.block).toBeNull()
        expect(r.canExecute).toBe(true)
    })
})

// ── 执行 ────────────────────────────────────────────────

describe('执行批量替换', () => {
    it('不可执行时直接返回 null 且不发请求', async() => {
        const { r } = await boot()
        expect(await r.execute()).toBeNull()
        expect(executes.length).toBe(0)

        await previewLand(r, plan([frag()], [hit('f_01', 0)]))
        r.selectNone()
        expect(await r.execute()).toBeNull()
        expect(executes.length).toBe(0)
    })

    it('全选传 matchIds null；发起前记代；成功后清计划、发字数同步、重拉历史', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))
        const batchesCalls = () => invokeCalls('replace_batches').length
        const before = batchesCalls()

        const executing = r.execute()
        expect(ws.externalEpochOf('f_01')).toBe(1) // 发起前已记代
        expect(executes.length).toBe(1)
        expect(bridge.invoke).toHaveBeenCalledWith('replace_execute', { root: '/book', planId: 'p_1', matchIds: null })

        executes[0]!.resolve({ status: 'applied', batch: batch(), changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await executing).toMatchObject({ status: 'applied' })
        expect(r.lastOutcome?.status).toBe('applied')
        expect(r.plan).toBeNull() // 计划已消耗
        expect(r.selectedIds.size).toBe(0)
        expect(ws.externalEpochOf('f_01')).toBe(1) // 已写片段的代数保留，等编辑器消耗

        // afterExternalBatchWrite → routeFsBatch：受影响场景重读 + 定向字数同步
        expect(bridge.invoke).toHaveBeenCalledWith('scene_words_for_fragments', { root: '/book', fragmentIds: ['f_01'] })
        expect(bridge.invoke).toHaveBeenCalledWith('get_scene', expect.objectContaining({ sceneId: 'sc_01' }))
        expect(batchesCalls()).toBe(before + 1) // 历史重拉
        expect(r.executing).toBe(false)
    })

    it('部分勾选传 ID 列表（全选标记失效）', async() => {
        const { r } = await boot()
        await previewLand(r, plan([frag(), frag({ fragmentId: 'f_02' })], [hit('f_01', 0), hit('f_02', 0)]))
        r.toggleMatch('f_02#0', false)

        const executing = r.execute()
        expect(bridge.invoke).toHaveBeenCalledWith('replace_execute', { root: '/book', planId: 'p_1', matchIds: ['f_01#0'] })
        executes[0]!.resolve({ status: 'applied', batch: batch(), changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await executing).not.toBeNull()
        expect(r.lastOutcome?.status).toBe('applied')
    })

    it('stale：标记过期与片段、撤掉代数、不可执行；条件一变即复位', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))

        const executing = r.execute()
        executes[0]!.resolve({ status: 'stale', changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await executing).toMatchObject({ status: 'stale' })
        expect(r.stale).toBe(true)
        expect(r.staleFragmentIds).toEqual(['f_01'])
        expect(r.canExecute).toBe(false)
        expect(ws.externalEpochOf('f_01')).toBe(0) // 一处未写，代数撤回

        r.setConditions({ query: '再次' }) // 重新预览即复位
        expect(r.stale).toBe(false)
        expect(r.staleFragmentIds).toEqual([])
    })

    it('failed（已全部回滚）：回执净改动为空，撤掉全部代数并重拉历史', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))
        const batchesCalls = () => invokeCalls('replace_batches').length
        const before = batchesCalls()

        const executing = r.execute()
        executes[0]!.resolve({ status: 'failed', batch: batch({ state: 'rolledBack' }), message: '写入失败', changedFragmentIds: [] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await executing).toMatchObject({ status: 'failed' })
        expect(r.lastOutcome?.status).toBe('failed')
        expect(r.stale).toBe(false)
        expect(ws.externalEpochOf('f_01')).toBe(0)
        expect(batchesCalls()).toBe(before + 1)
    })

    it('failed（需人工恢复）：回执净改动里的片段保留代数，给监听到的正文变化去消耗', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))

        const executing = r.execute()
        executes[0]!.resolve({ status: 'failed', batch: batch({ state: 'failedPartial' }), message: '第 2 个片段失败', changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await executing).toMatchObject({ status: 'failed' })
        expect(r.lastOutcome?.status).toBe('failed')
        expect(ws.externalEpochOf('f_01')).toBe(1) // f_01 已写入（回执给出），标记保留
    })

    it('预览在途不可执行：canExecute 含 !previewing，预览回来恢复', async() => {
        const { r } = await boot()
        await previewLand(r, plan([frag()], [hit('f_01', 0)]))
        expect(r.canExecute).toBe(true)

        // 手动再预览：请求在途、旧计划尚未被顶掉——此时不得提交
        void r.runPreview()
        expect(r.previewing).toBe(true)
        expect(r.plan).not.toBeNull()
        expect(r.canExecute).toBe(false)

        previews[previews.length - 1]!.resolve(plan([frag()], [hit('f_01', 0)], { planId: 'p_2' }))
        await vi.advanceTimersByTimeAsync(0)
        expect(r.previewing).toBe(false)
        expect(r.canExecute).toBe(true)
    })
})

// ── 撤销 / 恢复 ─────────────────────────────────────────

describe('撤销与恢复', () => {
    const detail = { summary: batch(), fragments: [batchFragment('f_01'), batchFragment('f_02')], actionTargets: { undo: ['f_01', 'f_02'], complete: [], rollback: ['f_01', 'f_02'] } }

    it('撤销成功：先取详情 → 记代 → 请求；回执后同步已写片段、撤未写片段、清结果、重拉历史', async() => {
        const { ws, r } = await boot()
        const batchesCalls = () => invokeCalls('replace_batches').length
        const before = batchesCalls()

        const undoing = r.undo('b_1')
        expect(r.busyBatchId).toBe('b_1')
        details[0]!.resolve(detail)
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.externalEpochOf('f_01')).toBe(1) // 详情回来后才记代
        expect(bridge.invoke).toHaveBeenCalledWith('replace_undo', { root: '/book', batchId: 'b_1' })

        ops[0]!.resolve({ status: 'undone', batch: batch({ kind: 'undo' }), undoBatchId: 'b_2', changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await undoing).toMatchObject({ status: 'undone' })
        expect(ws.externalEpochOf('f_01')).toBe(1) // 已回写片段保留
        expect(ws.externalEpochOf('f_02')).toBe(0) // 未动片段撤回
        expect(r.lastOutcome).toBeNull()
        expect(r.busyBatchId).toBeNull()
        expect(bridge.invoke).toHaveBeenCalledWith('scene_words_for_fragments', { root: '/book', fragmentIds: ['f_01'] })
        expect(batchesCalls()).toBe(before + 1)
    })

    it('撤销冲突 / 失败：代数全部撤掉、历史重拉、结果不落地', async() => {
        const { ws, r } = await boot()
        const undoing = r.undo('b_1')
        details[0]!.resolve(detail)
        await vi.advanceTimersByTimeAsync(0)
        ops[0]!.resolve({ status: 'conflict', conflicts: [{ fragmentId: 'f_01', sceneId: 'sc_01', chapterTitle: '一章', reason: '内容已被修改' }], message: '盘面不一致', changedFragmentIds: [] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await undoing).toMatchObject({ status: 'conflict' })
        expect(ws.externalEpochOf('f_01')).toBe(0)
        expect(ws.externalEpochOf('f_02')).toBe(0)
        expect(r.lastOutcome).toBeNull()
        expect(r.busyBatchId).toBeNull()

        // 撤销冲突 = 整笔未执行（盘面未动，回执净改动为空）：不再重拉批次详情
        // （原批次详情里全是上一次执行写盘的 written 状态，重推只会误判）
        expect(invokeCalls('replace_batch_detail').length).toBe(1)
    })

    it('恢复：action 透传，成功回执走与撤销相同的同步路径', async() => {
        const { ws, r } = await boot()
        const recovering = r.recover('b_1', 'rollback')
        expect(bridge.invoke).toHaveBeenCalledWith('replace_batch_detail', { root: '/book', batchId: 'b_1' })
        details[0]!.resolve(detail)
        await vi.advanceTimersByTimeAsync(0)
        expect(bridge.invoke).toHaveBeenCalledWith('replace_recover', { root: '/book', batchId: 'b_1', action: 'rollback' })
        ops[0]!.resolve({ status: 'recovered', batch: batch({ state: 'rolledBack' }), changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await recovering).toMatchObject({ status: 'recovered' })
        expect(ws.externalEpochOf('f_01')).toBe(1)
        expect(ws.externalEpochOf('f_02')).toBe(0)
    })

    it('在途互斥：详情在途或请求在途时第二次调用返回 null', async() => {
        const { r } = await boot()
        const first = r.undo('b_1') // 详情在途
        expect(await r.undo('b_1')).toBeNull()

        details[0]!.resolve(detail)
        await vi.advanceTimersByTimeAsync(0)
        expect(await r.undo('b_1')).toBeNull() // 请求在途
        expect(ops.length).toBe(1)

        ops[0]!.resolve({ status: 'undone', batch: batch(), undoBatchId: 'b_2', changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        await first
        expect(r.busyBatchId).toBeNull()
    })
})

// ── 统计口径：只计真的会变的命中 ──────────────────────────

describe('统计口径', () => {

    // 忽略大小写 alpha → Alpha：原文 Alpha alpha——第一处 Alpha→Alpha 不变，
    // 第二处 alpha→Alpha 会变；片段级 changes（全选时）仍为 true
    const changedFrag = frag({ fragmentId: 'f_01', matchCount: 2 })
    const alphaMs = [
        hit('f_01', 0, { matched: 'Alpha', replaced: 'Alpha' }),
        hit('f_01', 1, { matched: 'alpha', replaced: 'Alpha' }),
    ]

    it('只选不变的命中：统计 0、不可执行、不发请求；加选会变命中后统计 1', async() => {
        const { r } = await boot()
        await previewLand(r, plan([changedFrag], alphaMs))

        r.toggleMatch('f_01#1', false) // 只选第一处（Alpha → Alpha 不变）
        expect(r.impact.matches).toBe(0)
        expect(r.impact.fragments).toBe(0)
        expect(r.canExecute).toBe(false)

        const executing = r.execute()
        expect(executes.length).toBe(0) // 没有可写入的命中就不发请求
        expect(await executing).toBeNull()

        r.toggleMatch('f_01#1') // 两处都选：只有第二处会变
        expect(r.impact.matches).toBe(1)
        expect(r.impact.fragments).toBe(1)
        expect(r.canExecute).toBe(true)
    })

    it('执行阻断只查会改写的片段：选不变命中时草稿不拦，选会变命中时拦', async() => {
        const { ws, r } = await boot()
        await previewLand(r, plan([changedFrag], alphaMs))
        ws.editFragment('f_01', '改过的草稿') // 片段有草稿

        r.toggleMatch('f_01#1', false) // 只选不变的命中：该片段不会被改写，不拦
        expect(r.block).toBeNull()
        expect(r.canExecute).toBe(false) // 只是无可执行命中

        r.toggleMatch('f_01#1', true) // 会变的命中也选中：草稿拦住
        expect(r.block?.ids).toEqual(['f_01'])
        expect(r.block?.states.f_01).toBe('dirty')
        expect(r.canExecute).toBe(false)
    })
})

// ── 确认绑定：计划 + 选中集合的指纹 ──────────────────────

describe('确认绑定 selectionKey', () => {
    it('selectionKey = 计划 ID + 排序后的选中 ID：勾选、重新预览、会话切换一变即变', async() => {
        const { ws, r } = await boot()
        const frags = [frag({ fragmentId: 'f_b' }), frag({ fragmentId: 'f_a' })]
        const ms = [hit('f_b', 0), hit('f_a', 0)]
        await previewLand(r, plan(frags, ms, { planId: 'p_1' }))

        // 排序后的选中 ID（f_a 在 f_b 前）
        expect(r.selectionKey).toBe('p_1\nf_a#0,f_b#0')

        r.toggleMatch('f_b#0', false)
        expect(r.selectionKey).toBe('p_1\nf_a#0')

        // 重新预览换计划（选中重置全选）→ 指纹随 planId 变
        await previewLand(r, plan(frags, ms, { planId: 'p_2' }))
        expect(r.selectionKey).toBe('p_2\nf_a#0,f_b#0')

        // 会话切换：计划清场 → 指纹清空
        await ws.openRoot('/book2')
        await vi.advanceTimersByTimeAsync(0)
        expect(r.selectionKey).toBe('')
    })
})

// ── 撤销 / 恢复前的草稿防线 ──────────────────────────────

describe('撤销恢复的草稿防线', () => {

    /** 把某片段的草稿弄成指定状态（f_01 / f_02 都在 boot 的场景里） */
    async function draftIn(
        ws: ReturnType<typeof useWorkspaceStore>,
        id: string,
        state: 'conflict' | 'dirty' | 'error' | 'saving',
    ): Promise<void> {
        ws.editFragment(id, '批量操作前改的稿')
        if (state === 'dirty') return
        await vi.advanceTimersByTimeAsync(800) // 防抖到点提交，写回执在途 → saving
        if (state === 'saving') return
        const gate = writes[writes.length - 1]! // 本次编辑触发的写回执
        if (state === 'error') gate.reject(new Error('磁盘写失败'))
        else gate.resolve({ status: 'conflict', disk: '盘面被改过' })
        await vi.advanceTimersByTimeAsync(0)
    }

    const STATES = [
        { reason: '未保存的修改', state: 'dirty' },
        { reason: '正在保存', state: 'saving' },
        { reason: '未保存的修改', state: 'error' },
        { reason: '冲突', state: 'conflict' },
    ] as const

    for (const { state, reason } of STATES) {
        it(`撤销：f_01 草稿 ${state} → 不发请求、不记代、batchBlocks 给出文案`, async() => {
            const { ws, r } = await boot()
            await draftIn(ws, 'f_01', state)

            const undoing = r.undo('b_1')
            details[0]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
            await vi.advanceTimersByTimeAsync(0)
            expect(await undoing).toBeNull()
            expect(ops.length).toBe(0) // 草稿未落盘前不发撤销请求
            expect(ws.externalEpochOf('f_01')).toBe(0) // 也没有记外部重置代数
            expect(r.batchBlockFor('b_1', 'undo')?.batchId).toBe('b_1')
            expect(r.batchBlockFor('b_1', 'undo')?.kind).toBe('undo')
            expect(r.batchBlockFor('b_1', 'undo')?.ids).toEqual(['f_01'])
            expect(r.batchBlockFor('b_1', 'undo')?.states.f_01).toBe(state)
            expect(r.batchBlockFor('b_1', 'undo')?.reason).toContain(reason)
            expect(r.busyBatchId).toBeNull() // 互斥已释放，处理完草稿可重试
        })

        it(`续做（complete）：${state} 草稿在 pending 片段上拦、在 written 片段上不拦`, async() => {
            const { ws, r } = await boot()

            // f_01 = pending（续做会写）、f_02 = written（续做不写）
            const d = {
                summary:       batch({ state: 'failedPartial' }),
                fragments:     [batchFragment('f_01', { status: 'pending' }), batchFragment('f_02', { status: 'written' })],
                actionTargets: { undo: [] as string[], complete: ['f_01'], rollback: ['f_02'] },
            }

            // 草稿在 f_02：不在写入范围（无关片段）→ 照常发请求
            await draftIn(ws, 'f_02', state)
            const recovering = r.recover('b_1', 'complete')
            details[0]!.resolve(d)
            await vi.advanceTimersByTimeAsync(0)
            expect(ops.length).toBe(1)
            expect(r.batchBlockFor('b_1', 'complete')).toBeNull()
            expect(ws.externalEpochOf('f_01')).toBe(1) // 只给 pending 片段记代
            expect(ws.externalEpochOf('f_02')).toBe(0)
            ops[0]!.resolve({ status: 'recovered', batch: batch(), changedFragmentIds: ['f_01'] })
            await vi.advanceTimersByTimeAsync(0)
            expect(await recovering).toMatchObject({ status: 'recovered' })

            // 草稿在 f_01：会被改写 → 拦
            await draftIn(ws, 'f_01', state)
            const blocked = r.recover('b_1', 'complete')
            details[1]!.resolve(d)
            await vi.advanceTimersByTimeAsync(0)
            expect(await blocked).toBeNull()
            expect(ops.length).toBe(1) // 没有第二笔请求
            expect(r.batchBlockFor('b_1', 'complete')?.ids).toEqual(['f_01'])
            expect(r.batchBlockFor('b_1', 'complete')?.states.f_01).toBe(state)
            expect(r.batchBlockFor('b_1', 'complete')?.reason).toContain(reason)
        })

        it(`回退（rollback）：${state} 草稿在 written 片段上拦、在 pending 片段上不拦`, async() => {
            const { ws, r } = await boot()

            // f_01 = pending（回退不写）、f_02 = written（回退会写）
            const d = {
                summary:       batch({ state: 'failedPartial' }),
                fragments:     [batchFragment('f_01', { status: 'pending' }), batchFragment('f_02', { status: 'written' })],
                actionTargets: { undo: [] as string[], complete: ['f_01'], rollback: ['f_02'] },
            }

            await draftIn(ws, 'f_01', state)
            const recovering = r.recover('b_1', 'rollback')
            details[0]!.resolve(d)
            await vi.advanceTimersByTimeAsync(0)
            expect(ops.length).toBe(1) // pending 片段不会被回退改写：照常发请求
            expect(r.batchBlockFor('b_1', 'rollback')).toBeNull()
            expect(ws.externalEpochOf('f_02')).toBe(1) // 只给 written 片段记代
            expect(ws.externalEpochOf('f_01')).toBe(0)
            ops[0]!.resolve({ status: 'recovered', batch: batch({ state: 'rolledBack' }), changedFragmentIds: ['f_02'] })
            await vi.advanceTimersByTimeAsync(0)
            expect(await recovering).toMatchObject({ status: 'recovered' })

            // 草稿在 f_02：会被回退改写 → 拦
            await draftIn(ws, 'f_02', state)
            const blocked = r.recover('b_1', 'rollback')
            details[1]!.resolve(d)
            await vi.advanceTimersByTimeAsync(0)
            expect(await blocked).toBeNull()
            expect(ops.length).toBe(1)
            expect(r.batchBlockFor('b_1', 'rollback')?.ids).toEqual(['f_02'])
            expect(r.batchBlockFor('b_1', 'rollback')?.states.f_02).toBe(state)
            expect(r.batchBlockFor('b_1', 'rollback')?.reason).toContain(reason)
        })
    }

    it('无关片段（不在批次里）有草稿不拦撤销', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_02', 'dirty') // f_02 不在批次详情里
        const undoing = r.undo('b_1')
        details[0]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        expect(r.batchBlockFor('b_1', 'undo')).toBeNull()
        ops[0]!.resolve({ status: 'undone', batch: batch({ kind: 'undo' }), undoBatchId: 'b_2', changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await undoing).toMatchObject({ status: 'undone' })
    })

    // ── 部分回滚批次：操作目标用后端权威集合（actionTargets） ──────────

    /** 部分回滚批次：f_01 已回滚 / f_02 已写入 / f_03 待写入。后端按当前盘面
     *  给出权威目标——续做会改写所有「仍等于替换前内容」的片段（含已回滚的
     *  f_01，不只 pending），回退只碰已写入的 f_02 */
    const partial = {
        summary:       batch({ id: 'b_9', state: 'failedPartial', totalFragments: 3, totalMatches: 4 }),
        fragments:     [batchFragment('f_01', { status: 'rolledBack' }), batchFragment('f_02'), batchFragment('f_03', { status: 'pending' })],
        actionTargets: { undo: [] as string[], complete: ['f_01', 'f_03'], rollback: ['f_02'] },
    }

    it('部分回滚续做：written 的草稿不拦（不在目标里），rolledBack 与 pending 记代', async() => {
        const { ws, r } = await boot()

        // 草稿在 f_02（written，续做不会改写）→ 不拦
        await draftIn(ws, 'f_02', 'dirty')
        const recovering = r.recover('b_9', 'complete')
        details[0]!.resolve(partial)
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        expect(r.batchBlockFor('b_9', 'complete')).toBeNull()
        expect(ws.externalEpochOf('f_01')).toBe(1) // rolledBack 仍在续做目标里 → 记代
        expect(ws.externalEpochOf('f_02')).toBe(0) // written 不在目标里 → 不记代
        expect(ws.externalEpochOf('f_03')).toBe(1)
        ops[0]!.resolve({ status: 'recovered', batch: partial.summary, changedFragmentIds: ['f_01', 'f_03'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await recovering).toMatchObject({ status: 'recovered' })
    })

    for (const { state, reason } of STATES) {
        it(`f_01（rolledBack）草稿 ${state} → 续做被拦不发请求（旧推断只看 pending 会放行）`, async() => {
            const { ws, r } = await boot()
            await draftIn(ws, 'f_01', state)

            const recovering = r.recover('b_9', 'complete')
            details[0]!.resolve(partial)
            await vi.advanceTimersByTimeAsync(0)
            expect(await recovering).toBeNull()
            expect(ops.length).toBe(0)
            expect(r.batchBlockFor('b_9', 'complete')?.ids).toEqual(['f_01'])
            expect(r.batchBlockFor('b_9', 'complete')?.states.f_01).toBe(state)
            expect(r.batchBlockFor('b_9', 'complete')?.reason).toContain(reason)
            expect(ws.externalEpochOf('f_01')).toBe(0) // 被拦不记代
            expect(ws.externalEpochOf('f_03')).toBe(0)
        })
    }

    it('回执缺 actionTargets（旧回执 / 夹具）→ 按状态推导目标，rolledBack 片段的草稿照样拦续做', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_01', 'dirty')
        const legacy = { ...partial, actionTargets: undefined } as unknown as BatchDetailDto

        const recovering = r.recover('b_9', 'complete')
        details[0]!.resolve(legacy)
        await vi.advanceTimersByTimeAsync(0)
        expect(await recovering).toBeNull()
        expect(ops.length).toBe(0)
        expect(r.batchBlockFor('b_9', 'complete')?.ids).toEqual(['f_01'])
    })

    it('自相矛盾的回执（未完成批次该动作目标为空却存在 written 片段）→ 退回按状态推导，不放过草稿', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_02', 'conflict')
        const inconsistent: BatchDetailDto = {
            ...partial,
            actionTargets: { undo: [], complete: partial.actionTargets.complete, rollback: [] },
        }

        const blocked = r.recover('b_9', 'rollback')
        details[0]!.resolve(inconsistent)
        await vi.advanceTimersByTimeAsync(0)
        expect(await blocked).toBeNull()
        expect(ops.length).toBe(0)
        expect(r.batchBlockFor('b_9', 'rollback')?.ids).toEqual(['f_02'])
    })

    it('部分回滚回退：只碰 written 的 f_02——它的草稿拦回退，其余草稿不拦', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_02', 'dirty')

        const blocked = r.recover('b_9', 'rollback')
        details[0]!.resolve(partial)
        await vi.advanceTimersByTimeAsync(0)
        expect(await blocked).toBeNull()
        expect(ops.length).toBe(0)
        expect(r.batchBlockFor('b_9', 'rollback')?.ids).toEqual(['f_02'])

        // 处理掉 f_02 的草稿：阻止自动解除
        ws.editFragment('f_02', '处理后的稿')
        await vi.advanceTimersByTimeAsync(800)
        writes[0]!.resolve({ status: 'saved', text: '处理后的正文\n' })
        await vi.advanceTimersByTimeAsync(0)
        expect(r.batchBlockFor('b_9', 'rollback')).toBeNull()

        // 草稿在 f_03（pending，不在回退目标里）→ 不拦
        await draftIn(ws, 'f_03', 'dirty')
        const rollingBack = r.recover('b_9', 'rollback')
        details[1]!.resolve(partial)
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        expect(r.batchBlockFor('b_9', 'rollback')).toBeNull()
        expect(ws.externalEpochOf('f_02')).toBe(1) // 只有目标里的 f_02 记代
        expect(ws.externalEpochOf('f_01')).toBe(0)
        expect(ws.externalEpochOf('f_03')).toBe(0)
        ops[0]!.resolve({ status: 'recovered', batch: batch({ state: 'rolledBack' }), changedFragmentIds: ['f_02'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await rollingBack).toMatchObject({ status: 'recovered' })
    })

    it('被拦后处理掉草稿：阻止记录自动解除，重试放行', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_01', 'dirty')
        const blocked = r.recover('b_9', 'complete')
        details[0]!.resolve(partial)
        await vi.advanceTimersByTimeAsync(0)
        expect(await blocked).toBeNull()
        expect(r.batchBlockFor('b_9', 'complete')).not.toBeNull()

        // 草稿保存成功（不再有草稿）→ 阻止记录自动解除
        ws.editFragment('f_01', '处理后的稿')
        await vi.advanceTimersByTimeAsync(800)
        writes[0]!.resolve({ status: 'saved', text: '处理后的正文\n' })
        await vi.advanceTimersByTimeAsync(0)
        expect(r.batchBlockFor('b_9', 'complete')).toBeNull()

        // 重试放行
        const retry = r.recover('b_9', 'complete')
        details[1]!.resolve(partial)
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        ops[0]!.resolve({ status: 'recovered', batch: partial.summary, changedFragmentIds: ['f_01', 'f_03'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await retry).toMatchObject({ status: 'recovered' })
    })

    it('无关片段（不在批次里）有草稿不拦续做', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_02', 'dirty') // f_02 不在这份批次详情里

        const recovering = r.recover('b_9', 'complete')
        details[0]!.resolve({
            summary:       batch({ id: 'b_9', state: 'failedPartial' }),
            fragments:     [batchFragment('f_01')],
            actionTargets: { undo: [] as string[], complete: [], rollback: ['f_01'] },
        })
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        expect(r.batchBlockFor('b_9', 'complete')).toBeNull()
        ops[0]!.resolve({ status: 'recovered', batch: partial.summary, changedFragmentIds: [] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await recovering).toMatchObject({ status: 'recovered' })
    })

    it('回退中途冲突（前盘面全 written）：只按回执的 changedFragmentIds 刷新，不再重拉详情', async() => {
        const { ws, r } = await boot()
        const batchesCalls = () => invokeCalls('replace_batches').length
        const before = batchesCalls()

        // 回退目标 = 三个已写入片段；回退中途被外部换稿撞上 → conflict。
        // 本次净改动只有 f_0001（后盘面 [pending,conflict,written]），前端只认回执
        const rollingBack = r.recover('b_9', 'rollback')
        details[0]!.resolve({
            summary:       batch({ id: 'b_9', state: 'applying' }),
            fragments:     [batchFragment('f_0001'), batchFragment('f_0002'), batchFragment('f_0003')],
            actionTargets: { undo: [] as string[], complete: [], rollback: ['f_0001', 'f_0002', 'f_0003'] },
        })
        await vi.advanceTimersByTimeAsync(0)
        expect(ws.externalEpochOf('f_0001')).toBe(1) // 三个目标都记了代
        expect(ws.externalEpochOf('f_0002')).toBe(1)
        expect(ws.externalEpochOf('f_0003')).toBe(1)

        ops[0]!.resolve({
            status:             'conflict',
            conflicts:          [{ fragmentId: 'f_0002', sceneId: 'sc_02', chapterTitle: '二章', reason: '正文与回退前不符' }],
            message:            '回退期间正文被改动，已回退 1 个片段',
            changedFragmentIds: ['f_0001'],
        })
        await vi.advanceTimersByTimeAsync(0)

        expect(await rollingBack).toMatchObject({ status: 'conflict' })
        expect(ws.externalEpochOf('f_0001')).toBe(1) // 本次真回退了：代数保留给编辑器消耗
        expect(ws.externalEpochOf('f_0002')).toBe(0) // 没动过的片段撤回代数
        expect(ws.externalEpochOf('f_0003')).toBe(0)
        expect(bridge.invoke).toHaveBeenCalledWith('scene_words_for_fragments', { root: '/book', fragmentIds: ['f_0001'] })
        expect(invokeCalls('replace_batch_detail').length).toBe(1) // 冲突不再重拉详情
        expect(batchesCalls()).toBe(before + 1) // 历史重拉
        expect(r.batchBlocks.size).toBe(0)
        expect(r.busyBatchId).toBeNull()
    })

    it('续做中途冲突（前盘面 [written,pending,pending]）：同样只刷回执给出的净改动片段', async() => {
        const { ws, r } = await boot()

        // 续做目标 = 两个待写入片段；中途冲突，本次净改动只有 f_0002
        const completing = r.recover('b_9', 'complete')
        details[0]!.resolve({
            summary:       batch({ id: 'b_9', state: 'applying' }),
            fragments:     [batchFragment('f_0001'), batchFragment('f_0002', { status: 'pending' }), batchFragment('f_0003', { status: 'pending' })],
            actionTargets: { undo: [] as string[], complete: ['f_0002', 'f_0003'], rollback: ['f_0001'] },
        })
        await vi.advanceTimersByTimeAsync(0)

        ops[0]!.resolve({
            status:             'conflict',
            conflicts:          [{ fragmentId: 'f_0003', sceneId: 'sc_03', chapterTitle: '三章', reason: '正文与续做前不符' }],
            message:            '恢复期间正文被改动，已写入 1 个片段',
            changedFragmentIds: ['f_0002'],
        })
        await vi.advanceTimersByTimeAsync(0)

        expect(await completing).toMatchObject({ status: 'conflict' })
        expect(ws.externalEpochOf('f_0002')).toBe(1) // 本次真写了：保留
        expect(ws.externalEpochOf('f_0003')).toBe(0) // 没写成：撤回
        expect(ws.externalEpochOf('f_0001')).toBe(0) // 不在续做目标里，从未记代
        expect(bridge.invoke).toHaveBeenCalledWith('scene_words_for_fragments', { root: '/book', fragmentIds: ['f_0002'] })
        expect(invokeCalls('replace_batch_detail').length).toBe(1) // 冲突不再重拉详情
        expect(r.busyBatchId).toBeNull()
    })

    it('冲突回执没有净改动（changedFragmentIds 空）：代数全部撤掉、不重拉详情', async() => {
        const { ws, r } = await boot()

        const completing = r.recover('b_9', 'complete')
        details[0]!.resolve({
            summary:       batch({ id: 'b_9', state: 'failedPartial' }),
            fragments:     [batchFragment('f_01', { status: 'pending' })],
            actionTargets: { undo: [] as string[], complete: ['f_01'], rollback: [] },
        })
        await vi.advanceTimersByTimeAsync(0)
        ops[0]!.resolve({ status: 'conflict', conflicts: [], message: '恢复期间正文被改动，一处未改', changedFragmentIds: [] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await completing).toMatchObject({ status: 'conflict' })
        expect(ws.externalEpochOf('f_01')).toBe(0) // 一处未改：代数全部撤掉
        expect(invokeCalls('replace_batch_detail').length).toBe(1)
        expect(r.busyBatchId).toBeNull()
    })

    it('batchBlocks：同批次同动作重试清掉旧记录、跨动作互不影响、草稿保存成功后自动解除、会话切换清空', async() => {
        const { ws, r } = await boot()
        await draftIn(ws, 'f_01', 'dirty')
        const blocked = r.undo('b_1')
        details[0]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
        await vi.advanceTimersByTimeAsync(0)
        expect(await blocked).toBeNull()
        expect(r.batchBlockFor('b_1', 'undo')).not.toBeNull()

        // 草稿保存成功（不再有草稿）→ 阻止记录自动解除
        ws.editFragment('f_01', '再次修改')
        await vi.advanceTimersByTimeAsync(800)
        writes[0]!.resolve({ status: 'saved', text: '保存后的正文\n' })
        await vi.advanceTimersByTimeAsync(0)
        expect(r.batchBlockFor('b_1', 'undo')).toBeNull()

        // 再造一次阻止，然后同批次同动作重试：旧记录清掉重新核对
        ws.editFragment('f_01', '又改了')
        const again = r.undo('b_1')
        details[1]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
        await vi.advanceTimersByTimeAsync(0)
        expect(await again).toBeNull()
        expect(ops.length).toBe(0)
        expect(r.batchBlockFor('b_1', 'undo')).not.toBeNull()

        // 换批次不清别的记录：b_1 的阻止保留，b_2 各自核对
        const other = r.undo('b_2')
        details[2]!.resolve({ summary: batch({ id: 'b_2' }), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
        await vi.advanceTimersByTimeAsync(0)
        expect(await other).toBeNull()
        expect(ops.length).toBe(0) // f_01 草稿仍在，同样拦下
        expect(r.batchBlockFor('b_2', 'undo')).not.toBeNull()
        expect(r.batchBlockFor('b_1', 'undo')).not.toBeNull() // b_1 的记录不受影响

        // 会话切换：全部清空
        await ws.openRoot('/book2')
        await vi.advanceTimersByTimeAsync(0)
        expect(r.batchBlocks.size).toBe(0)
    })

    it('同一批次回退被拦后续做照常可发：恢复动作互不影响', async() => {
        const { ws, r } = await boot()

        // 未完成批次：f_01 已写入（回退会碰）、f_02 待写入（续做会碰）
        const d = {
            summary:       batch({ id: 'b_9', state: 'applying' }),
            fragments:     [batchFragment('f_01', { status: 'written' }), batchFragment('f_02', { status: 'pending' })],
            actionTargets: { undo: [] as string[], complete: ['f_02'], rollback: ['f_01'] },
        }

        // f_01 有草稿：回退被拦
        await draftIn(ws, 'f_01', 'dirty')
        const rollback = r.recover('b_9', 'rollback')
        details[0]!.resolve(d)
        await vi.advanceTimersByTimeAsync(0)
        expect(await rollback).toBeNull()
        expect(ops.length).toBe(0)
        expect(r.batchBlockFor('b_9', 'rollback')?.ids).toEqual(['f_01'])

        // 续做只写 pending 的 f_02（没草稿）：不受回退的阻止影响，照常发请求
        const completing = r.recover('b_9', 'complete')
        details[1]!.resolve(d)
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        expect(bridge.invoke).toHaveBeenCalledWith('replace_recover', { root: '/book', batchId: 'b_9', action: 'complete' })
        expect(r.batchBlockFor('b_9', 'rollback')).not.toBeNull() // 回退的阻止仍在
        expect(r.batchBlockFor('b_9', 'complete')).toBeNull()
        ops[0]!.resolve({ status: 'recovered', batch: batch({ state: 'applied' }), changedFragmentIds: ['f_02'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await completing).toMatchObject({ status: 'recovered' })
    })

    it('同一批次续做被拦后回退照常可发：互不影响（与上面反向）', async() => {
        const { ws, r } = await boot()
        const d = {
            summary:       batch({ id: 'b_9', state: 'applying' }),
            fragments:     [batchFragment('f_01', { status: 'written' }), batchFragment('f_02', { status: 'pending' })],
            actionTargets: { undo: [] as string[], complete: ['f_02'], rollback: ['f_01'] },
        }

        // f_02 有草稿：续做被拦
        await draftIn(ws, 'f_02', 'dirty')
        const completing = r.recover('b_9', 'complete')
        details[0]!.resolve(d)
        await vi.advanceTimersByTimeAsync(0)
        expect(await completing).toBeNull()
        expect(ops.length).toBe(0)
        expect(r.batchBlockFor('b_9', 'complete')?.ids).toEqual(['f_02'])

        // 回退只写 written 的 f_01（没草稿）：照常发请求
        const rollback = r.recover('b_9', 'rollback')
        details[1]!.resolve(d)
        await vi.advanceTimersByTimeAsync(0)
        expect(ops.length).toBe(1)
        expect(bridge.invoke).toHaveBeenCalledWith('replace_recover', { root: '/book', batchId: 'b_9', action: 'rollback' })
        expect(r.batchBlockFor('b_9', 'complete')).not.toBeNull()
        expect(r.batchBlockFor('b_9', 'rollback')).toBeNull()
        ops[0]!.resolve({ status: 'recovered', batch: batch({ state: 'rolledBack' }), changedFragmentIds: ['f_01'] })
        await vi.advanceTimersByTimeAsync(0)
        expect(await rollback).toMatchObject({ status: 'recovered' })
    })

    describe('prepareBatchOperations（只查不发）', () => {
        it('命中：记入 batchBlocks、不发请求、不记代；随后真正撤销仍被拦', async() => {
            const { ws, r } = await boot()
            await draftIn(ws, 'f_01', 'dirty')

            const preparing = r.prepareBatchOperations('b_1', ['undo'])
            details[0]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
            await vi.advanceTimersByTimeAsync(0)
            await preparing
            expect(ops.length).toBe(0) // 只查不发
            expect(ws.externalEpochOf('f_01')).toBe(0) // 不记代
            expect(r.batchBlockFor('b_1', 'undo')?.ids).toEqual(['f_01'])
            expect(r.batchBlockFor('b_1', 'undo')?.states.f_01).toBe('dirty')

            // 界面据此禁用后，用户绕过禁用再发起（第二次点击的最终闸门）仍被拦
            const undoing = r.undo('b_1')
            details[1]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
            await vi.advanceTimersByTimeAsync(0)
            expect(await undoing).toBeNull()
            expect(ops.length).toBe(0)
        })

        it('多动作一次取详情、各自核对（命中与放行并存）', async() => {
            const { ws, r } = await boot()

            // f_01 = pending（续做会写）、f_02 = written（回退会碰、撤销会碰）
            const d = {
                summary:       batch({ id: 'b_9', state: 'failedPartial' }),
                fragments:     [batchFragment('f_01', { status: 'pending' }), batchFragment('f_02', { status: 'written' })],
                actionTargets: { undo: ['f_01', 'f_02'] as string[], complete: ['f_01'], rollback: ['f_02'] },
            }
            await draftIn(ws, 'f_01', 'dirty')

            const detailCalls = () => invokeCalls('replace_batch_detail').length
            const preparing = r.prepareBatchOperations('b_9', ['complete', 'rollback'])
            details[0]!.resolve(d)
            await vi.advanceTimersByTimeAsync(0)
            await preparing
            expect(detailCalls()).toBe(1) // 两个动作共用一次详情
            expect(r.batchBlockFor('b_9', 'complete')?.ids).toEqual(['f_01']) // 续做会碰 f_01 → 拦
            expect(r.batchBlockFor('b_9', 'rollback')).toBeNull() // 回退只碰 f_02（无草稿）→ 放行、无记录

            // 真正撤销（全部片段都会被写回）也命中 f_01
            const undoPrepare = r.prepareBatchOperations('b_9', ['undo'])
            details[1]!.resolve(d)
            await vi.advanceTimersByTimeAsync(0)
            await undoPrepare
            expect(r.batchBlockFor('b_9', 'undo')?.ids).toEqual(['f_01'])
            expect(ops.length).toBe(0)
        })

        it('详情拉不到时静默失败：不弹全局错误、无记录', async() => {
            const { ElMessage } = await import('element-plus')
            const { r } = await boot()

            const preparing = r.prepareBatchOperations('b_1', ['undo'])
            details[0]!.reject(new Error('读取失败'))
            await vi.advanceTimersByTimeAsync(0)
            await preparing
            expect(ElMessage.error).not.toHaveBeenCalled() // 预核对失败不吵用户
            expect(r.batchBlockFor('b_1', 'undo')).toBeNull()
        })

        it('busyBatchId 在途或无可用动作时跳过', async() => {
            const { r } = await boot()
            const detailCalls = () => invokeCalls('replace_batch_detail').length

            await r.prepareBatchOperations('b_1', [])
            expect(detailCalls()).toBe(0)

            const undoing = r.undo('b_1') // 占住互斥（详情在途）
            await r.prepareBatchOperations('b_1', ['undo'])
            expect(detailCalls()).toBe(1) // 只有 applyBatchOperation 自己那次
            details[0]!.resolve({ summary: batch(), fragments: [batchFragment('f_01')], actionTargets: { undo: ['f_01'], complete: [], rollback: [] } })
            await vi.advanceTimersByTimeAsync(0)
            ops[0]!.resolve({ status: 'undone', batch: batch({ kind: 'undo' }), undoBatchId: 'b_2', changedFragmentIds: ['f_01'] })
            await vi.advanceTimersByTimeAsync(0)
            await undoing
        })
    })
})

// ── 选择 / 游标 / 分布树 / 影响范围 ────────────────────────

describe('选择、游标与分布树', () => {
    const frags = [
        frag({ fragmentId: 'f_1', sceneId: 'sc_a', sceneNo: 1, chapterId: 'c_1', chapterTitle: '一章', chapterNo: 2, volumeOrder: 1, volumeName: '一卷', matchCount: 2 }),
        frag({ fragmentId: 'f_2', sceneId: 'sc_b', sceneNo: 1, chapterId: 'c_2', chapterTitle: '二章', chapterNo: 1, volumeOrder: 2, volumeName: '二卷', matchCount: 1, changes: false }),
        frag({ fragmentId: 'f_3', sceneId: 'sc_c', sceneNo: 1, chapterId: 'c_3', chapterTitle: '三章', chapterNo: 3, volumeOrder: 0, volumeName: null, matchCount: 1 }),
    ]

    // f_2 的命中替换后无变化（matched 与 replaced 相同）：不算进写入范围
    const ms = [hit('f_1', 0), hit('f_1', 1), hit('f_2', 0, { replaced: '旧' }), hit('f_3', 0)]

    it('groups：卷序号升序、未分卷殿后，卷 → 章 → 片段的计数正确', async() => {
        const { r } = await boot()
        await previewLand(r, plan(frags, ms))

        const g = r.groups
        expect(g.map(v => v.label)).toEqual(['一卷', '二卷', '未分卷'])
        expect(g.map(v => v.order)).toEqual([1, 2, 0])
        expect(g[0]!.total).toBe(2)
        expect(g[0]!.selected).toBe(2)
        expect(g[0]!.changes).toBe(2)
        expect(g[0]!.children[0]!.label).toBe('第2章 一章')
        expect(g[0]!.children[0]!.children[0]!.label).toBe('甲 · 第1场')
        expect(g[0]!.children[0]!.children[0]!.selected).toBe(2)
        expect(g[1]!.children[0]!.children[0]!.changes).toBe(0) // changes=false 片段不进写入范围
        expect(g[2]!.label).toBe('未分卷')
    })

    it('impact：只计被选中且真的会变的命中 / 片段 / 章', async() => {
        const { r } = await boot()
        await previewLand(r, plan(frags, ms))
        expect(r.impact).toEqual({ matches: 3, fragments: 2, chapters: 2 })

        r.toggleMatch('f_1#0', false)
        expect(r.impact).toEqual({ matches: 2, fragments: 2, chapters: 2 })
        r.selectNone()
        r.toggleMatch('f_2#0') // 只勾 changes=false 的片段 → 无法执行
        expect(r.impact.matches).toBe(0)
        expect(r.canExecute).toBe(false)
    })

    it('toggleMatch / selectAll / selectNone / selectGroup 三级勾选', async() => {
        const { r } = await boot()
        await previewLand(r, plan(frags, ms))
        expect(r.allSelected).toBe(true)
        expect(r.selectedFragmentIds).toEqual(['f_1', 'f_2', 'f_3'])

        r.toggleMatch('f_1#1')
        expect(r.selectedIds.has('f_1#1')).toBe(false) // 已选 → 取消
        r.toggleMatch('f_1#1', true)
        expect(r.selectedIds.has('f_1#1')).toBe(true)

        r.selectGroup('chapter', 'c_1', false)
        expect(r.selectedFragmentIds).toEqual(['f_2', 'f_3'])
        r.selectGroup('volume', '2', false)
        r.selectGroup('volume', '2', true)
        r.selectGroup('fragment', 'f_3', false)
        expect(r.selectedFragmentIds).toEqual(['f_2'])
        expect(r.selectedIds.has('f_2#0')).toBe(true)

        r.selectAll()
        expect(r.allSelected).toBe(true)
        r.selectNone()
        expect(r.selectedCount).toBe(0)
    })

    it('next / prev 端点语义：到头返回 false 且游标不动', async() => {
        const { r } = await boot()
        await previewLand(r, plan(frags, ms))
        expect(r.currentId).toBe('f_1#0')
        expect(r.currentIndex).toBe(0)

        expect(r.prev()).toBe(false) // 已在第一条
        expect(r.currentId).toBe('f_1#0')
        expect(r.next()).toBe(true)
        expect(r.currentId).toBe('f_1#1')
        r.setCurrent(null)
        expect(r.currentIndex).toBe(-1)
        expect(r.next()).toBe(false) // 没有游标不动
        r.setCurrent('f_3#0')
        expect(r.next()).toBe(false) // 已在末条
        expect(r.currentId).toBe('f_3#0')
        expect(r.prev()).toBe(true)
        expect(r.currentId).toBe('f_2#0')
    })
})

// ── 性能护栏 ────────────────────────────────────────────

describe('性能护栏', () => {
    it('一万条匹配：groups / impact 计算与一次 toggleMatch 在 100ms 内完成', async() => {
        const { r } = await boot()
        const frags: PlanFragmentDto[] = []
        const ms: PlanMatchDto[] = []
        for (let fi = 0; fi < 100; fi++) {
            frags.push(frag({
                fragmentId:  `f_${fi}`,
                sceneId:     `sc_${fi}`,
                chapterId:   `c_${fi}`,
                chapterNo:   fi + 1,
                sceneNo:     1,
                fingerprint: `fp_${fi}`,
                matchCount:  100,
            }))
            for (let i = 0; i < 100; i++) ms.push(hit(`f_${fi}`, i))
        }
        await previewLand(r, plan(frags, ms))
        expect(r.selectedCount).toBe(10000)

        const t0 = performance.now()
        void r.groups // 卷 → 章 → 片段整棵树
        void r.impact
        r.toggleMatch('f_50#7')
        void r.groups
        void r.impact
        const elapsed = performance.now() - t0
        expect(elapsed).toBeLessThan(100)
    })
})

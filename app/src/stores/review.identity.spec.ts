// 审稿问题稳定键的互异性 — 两条只有消息不同的同码问题在前端的表现
//
// key 字面量与 Rust 用例 crates/studio-lib/tests/review.rs 的
// `unused_thread_keys_are_distinct_and_pinned_by_literals` 同源（两条未埋设
// main 线索的 unused_thread：同码同定位，key 靠消息的证据摘要互异，清单按
// 消息文本排序「古盒」在前）。后端一旦回传重复 key（修复前的缺陷），工作台
// 表现为点第二条显示第一条详情、两行同时高亮、下一条导航失效、按 key 回传
// 的筛选报告多带一条 —— 这里用真实字面量钉住互异 key 下的正确表现。
// 写法同 stores/review.spec.ts：真实 Pinia、打桩 localStorage、mock invoke，
// 每例 disposePinia（store 的 watcher 不随用例结束停止）。
import { nextTick } from 'vue'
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

import { useReviewStore } from './review'
import { useUiStore } from './ui'
import { useWorkspaceStore } from './workspace'
import type { ReviewCountsDto, ReviewIssueDto, ReviewOverviewDto } from '@/api/backend'

let pinia: ReturnType<typeof createPinia>

// ── 数据构造（与 Rust 用例同一组已知向量） ────────────────

const MSG_BOX = '线索 \'古盒\' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）'
const MSG_LETTER = '线索 \'神秘信\' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）'
const KEY_BOX = 'compiler:thread_checks|unused_thread|||||b346995d0687e347d263689a754eb7f7'
const KEY_LETTER = 'compiler:thread_checks|unused_thread|||||84892346625f7b414b6693b6cd2f74f1'

/** 未埋设 main 线索的 unused_thread Hint：定位全空、无法归属（与真实编译一致） */
function unusedThreadIssue(key: string, message: string): ReviewIssueDto {
    return {
        key,
        severity:      'hint',
        code:          'unused_thread',
        rule:          'thread_checks',
        ruleKey:       'thread_checks',
        ruleName:      '线索检查',
        source:        'compiler:thread_checks',
        message,
        entity:        null,
        entityName:    null,
        fragment:      null,
        structure:     null,
        assertion:     null,
        ignorable:     false,
        ignoreBlocker: '该诊断没有具体目标，无法唯一辨别，不能忽略',
        timeRelated:   false,
        scenes:        [],
        chapterIds:    [],
    }
}

const counts = (n = 0): ReviewCountsDto => ({ error: 0, warning: 0, hint: n, info: 0, total: n })

function ov(issues: ReviewIssueDto[]): ReviewOverviewDto {
    return {
        bookTitle: '书',
        stats:     { counts: counts(issues.length), ignored: 0, unattributed: issues.length, chapterCount: 1, sceneCount: 1, fragmentCount: 1 },
        volumes:   [],
        chapters:  [{ id: 'ch_01', title: '一章', volumeOrder: 1, chapterNo: 1, counts: counts(0), state: 'issues' }],
        issues,
        rules:     [{ id: 'thread_checks', name: '线索检查', advice: '给线索安排埋设点。', counts: counts(issues.length) }],
        warnings:  [],
    }
}

/** 清单序 = 后端按消息文本排序（古(U+53E4) < 神(U+795E)）：古盒在前，神秘信是第二条 */
const OVERVIEW = () => ov([unusedThreadIssue(KEY_BOX, MSG_BOX), unusedThreadIssue(KEY_LETTER, MSG_LETTER)])

/** 在途的 review_overview 请求，按发起顺序排列；测试里手动放行 */
let pending: { resolve: (value: unknown) => void, reject: (err: unknown) => void }[] = []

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

    bridge.invoke.mockImplementation((cmd: string) => {
        if (cmd === 'review_overview') return new Promise((resolve, reject) => { pending.push({ resolve, reject }) })
        if (cmd === 'compile_project') return Promise.resolve({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: { fragmentCount: 0, entityCount: 0, edgeCount: 0, assertionCount: 0, evidenceCount: 0 } })
        if (cmd === 'list_ignored_diagnostics') return Promise.resolve({ entries: [], suppressedCount: 0 })

        return Promise.reject(new Error(`unexpected: ${cmd}`))
    })
})

afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

async function boot() {
    pinia = createPinia()
    setActivePinia(pinia)
    pending = []
    const ws = useWorkspaceStore()
    ws.root = '/book'
    await nextTick()

    return { r: useReviewStore(), ui: useUiStore() }
}

/** 载入两条 unused_thread（互异 key）并让回执落地 */
async function bootWithTwoIssues() {
    const { r, ui } = await boot()
    ui.reviewOpen = true
    await vi.advanceTimersByTimeAsync(0)
    pending[0]!.resolve(OVERVIEW())
    await vi.advanceTimersByTimeAsync(0)

    return { r }
}

// ── 选中 ────────────────────────────────────────────────

describe('互异键下的选中', () => {
    it('两条只有消息不同的同码问题 key 互异；select 第二条后 currentIndex = 1，详情是第二条的消息', async() => {
        const { r } = await bootWithTwoIssues()

        const keys = r.visible.map(i => i.key)
        expect(keys).toEqual([KEY_BOX, KEY_LETTER])
        expect(new Set(keys).size).toBe(keys.length) // 清单里无重复 key

        r.select(KEY_LETTER) // 第二条（神秘信）
        expect(r.currentIndex).toBe(1)
        expect(r.currentKey).toBe(KEY_LETTER)

        // 详情取的是 currentIndex 那条：消息 / 键都是第二条自己的，不串到第一条
        expect(r.visible[r.currentIndex]!.message).toBe(MSG_LETTER)
        expect(r.visible[r.currentIndex]!.key).toBe(KEY_LETTER)

        // 选回第一条同样精确
        r.select(KEY_BOX)
        expect(r.currentIndex).toBe(0)
        expect(r.visible[r.currentIndex]!.message).toBe(MSG_BOX)
    })
})

// ── 翻动 ────────────────────────────────────────────────

describe('互异键下的翻动', () => {
    it('next / prev 在两条之间正确移动；到端点返回 false 且不动', async() => {
        const { r } = await bootWithTwoIssues()

        r.select(KEY_BOX) // 第 1 条
        expect(r.currentIndex).toBe(0)
        expect(r.next()).toBe(true)
        expect(r.currentKey).toBe(KEY_LETTER)
        expect(r.currentIndex).toBe(1)
        expect(r.next()).toBe(false) // 末条：不动
        expect(r.currentKey).toBe(KEY_LETTER)

        expect(r.prev()).toBe(true)
        expect(r.currentKey).toBe(KEY_BOX)
        expect(r.currentIndex).toBe(0)
        expect(r.prev()).toBe(false) // 首条：不动
        expect(r.currentKey).toBe(KEY_BOX)
    })
})

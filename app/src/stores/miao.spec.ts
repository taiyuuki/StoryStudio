// 妙笔时间线 — 工具调用与结果的配对单测
//
// 同一轮里可能有多个同名工具并发执行：调用与结果 / 失败按调用 ID 精确配对，
// 单个工具失败不牵连同批其它调用；回滚版本后刷新工作台。
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

const mocks = vi.hoisted(() => ({
    agentChat:    vi.fn(),
    chatSave:     vi.fn(),
    chatList:     vi.fn(),
    gitCommit:    vi.fn(),
    refresh:      vi.fn(),
    selectScene:  vi.fn(),
}))

vi.mock('element-plus', () => ({ ElMessage: {}, ElMessageBox: {} }))
vi.mock('@/api/backend', () => ({
    api: {
        agentChat:        mocks.agentChat,
        chatSave:         mocks.chatSave,
        chatList:         mocks.chatList,
        gitCommit:        mocks.gitCommit,
        agentCancel:      vi.fn(),
        agentRespond:     vi.fn(),
        agentDropSession: vi.fn(),
    },
}))
vi.mock('./workspace', () => ({
    useWorkspaceStore: () => ({
        root:          '/tmp/novel',
        scene:         { id: 'sc_01_01' },
        fragmentSave:  {},
        refresh:       mocks.refresh,
        selectScene:   mocks.selectScene,
    }),
}))
vi.mock('@/composables/useUndo', () => ({ useUndo: () => ({ offerUndo: vi.fn() }) }))

import { useMiaoStore } from './miao'
import type { AgentEventDto } from '@/api/backend'

type Emit = (ev: AgentEventDto) => void
type Store = ReturnType<typeof useMiaoStore>

interface Chat {
    store: Store
    emit:  Emit

    /** 结束本轮对话（让 send() 走完收尾） */
    done: () => Promise<void>
}

function ev(partial: Partial<AgentEventDto>): AgentEventDto {
    return {
        kind:       '',
        text:       '',
        tool:       null,
        toolCallId: null,
        detail:     null,
        options:    [],
        promptId:   null,
        extra:      null,
        ...partial,
    }
}

/** 发起一轮对话并拿到事件入口；对话保持进行中，直到 done() 被调用 */
async function startChat(): Promise<Chat> {
    let emit!: Emit
    let finish!: () => void
    mocks.agentChat.mockImplementation((_root, _sid, _msg, onEvent) => {
        emit = onEvent

        return new Promise<void>(resolve => { finish = resolve })
    })
    const store = useMiaoStore()
    store.input = '检查一下'
    const sending = store.send()
    await Promise.resolve()
    expect(mocks.agentChat).toHaveBeenCalled()

    return { store, emit, done: async() => { finish(); await sending } }
}

const toolItems = (store: Store) => store.items.filter(it => it.type === 'tool')

beforeEach(() => {
    setActivePinia(createPinia())
    vi.useFakeTimers()
    mocks.refresh.mockResolvedValue(undefined)
    mocks.gitCommit.mockResolvedValue(undefined)
})

afterEach(() => {
    vi.useRealTimers()
})

describe('工具调用与结果按调用 ID 配对', () => {
    it('同名工具并发时结果不倒序错位', async() => {
        const { store, emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_a' }))
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_b' }))

        // 结果按调用顺序到达：按名字倒序回填会把 A 的结果贴到 B 上
        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_a', detail: 'A 的结果' }))
        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_b', detail: 'B 的结果' }))

        expect(toolItems(store).map(it => it.toolResult)).toEqual(['A 的结果', 'B 的结果'])
        await done()
    })

    it('同名工具 A/B 并发、重复返回 A、再返回 B：重复的结果不覆盖也不错位', async() => {
        const { store, emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_a' }))
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_b' }))

        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_a', detail: 'A' }))

        // 同一个调用 ID 的结果重复到达：call_a 已经回填过，这条必须被丢弃——
        // 不能覆盖 A，也不能按名字退而回填到尚未完成的 B 上
        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_a', detail: 'A（重复）' }))
        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_b', detail: 'B' }))

        expect(toolItems(store).map(it => it.toolResult)).toEqual(['A', 'B'])

        // 再来一条未知调用 ID 的结果：不影响任何已有条目
        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_unknown', detail: '野结果' }))
        expect(toolItems(store).map(it => it.toolResult)).toEqual(['A', 'B'])
        await done()
    })

    it('带调用 ID 的失败事件只认 ID，不会按名字安到同名的其它调用上', async() => {
        const { store, emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_a' }))
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_b' }))
        emit(ev({ kind: 'toolResult', tool: 'search_text', toolCallId: 'call_a', detail: 'A' }))

        // call_a 已完成：这条迟到的失败事件不该落到仍在等待的 call_b 上
        emit(ev({ kind: 'error', tool: 'search_text', toolCallId: 'call_a', text: '工具 search_text 执行失败: 迟到的失败' }))
        const [a, b] = toolItems(store)
        expect(a.toolResult).toBe('A')
        expect(a.toolFailed).toBeUndefined()
        expect(b.toolFailed).toBeUndefined()
        expect(b.toolResult).toBeUndefined()
        await done()
    })

    it('单个工具失败只标记该调用，同批其它调用照常拿到结果', async() => {
        const { store, emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'update_scene', toolCallId: 'call_1' }))
        emit(ev({ kind: 'toolCall', tool: 'search_entities', toolCallId: 'call_2' }))
        emit(ev({ kind: 'error', tool: 'update_scene', toolCallId: 'call_1', text: '工具 update_scene 执行失败: 场景不存在' }))
        emit(ev({ kind: 'toolResult', tool: 'search_entities', toolCallId: 'call_2', detail: 'ok' }))

        const [failed, ok] = toolItems(store)
        expect(failed.toolFailed).toBe(true)
        expect(failed.toolResult).toContain('执行失败')
        expect(ok.toolFailed).toBeUndefined()
        expect(ok.toolResult).toBe('ok')

        // 失败信息仍作为错误条目展示
        expect(store.items.some(it => it.type === 'error' && it.text.includes('update_scene 执行失败'))).toBe(true)
        await done()
    })

    it('不带调用 ID 的会话级错误把所有未完成的工具按中断收尾', async() => {
        const { store, emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'search_text', toolCallId: 'call_1' }))
        emit(ev({ kind: 'toolCall', tool: 'get_structure', toolCallId: 'call_2' }))
        emit(ev({ kind: 'error', text: '用户取消了执行' }))

        for (const it of toolItems(store)) {
            expect(it.toolFailed).toBe(true)
            expect(it.toolResult).toContain('已中断')
        }
        await done()
    })

    it('没有调用 ID 的旧事件退回按工具名回填', async() => {
        const { store, emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'search_text' }))
        emit(ev({ kind: 'toolResult', tool: 'search_text', detail: '按名字回填' }))
        expect(toolItems(store)[0].toolResult).toBe('按名字回填')
        await done()
    })
})

describe('改动类工具完成后刷新工作台', () => {
    it('回滚片段版本会刷新并重新加载当前场景', async() => {
        const { emit, done } = await startChat()
        emit(ev({ kind: 'toolCall', tool: 'restore_fragment_version', toolCallId: 'call_r' }))
        emit(ev({ kind: 'toolResult', tool: 'restore_fragment_version', toolCallId: 'call_r', detail: '已回滚' }))

        vi.advanceTimersByTime(600)
        await Promise.resolve()
        await Promise.resolve()
        expect(mocks.refresh).toHaveBeenCalled()
        expect(mocks.selectScene).toHaveBeenCalledWith('sc_01_01')
        await done()
    })
})

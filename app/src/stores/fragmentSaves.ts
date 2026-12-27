import { type Ref, computed, reactive } from 'vue'
import { ElMessage } from 'element-plus'
import { type ConflictChoice, type FragmentDto, type SceneDetailDto, api } from '@/api/backend'

export type SaveState = 'conflict' | 'dirty' | 'error' | 'saved' | 'saving'

export interface FragmentDraft {
    root:       string
    sceneId:    string
    fragmentId: string
    base:       string
    local:      string
    state:      Exclude<SaveState, 'saved'>

    /** undefined 未冲突，null 已删除，空串是合法正文 */
    disk?: string | null

    /** 第一次提交合并前的原稿，重试、再次冲突或刷新均保留。 */
    originalLocal?: string
}

interface Flight {
    text:      string
    queued:    boolean
    observed?: string
}

const key = (root: string, id: string) => JSON.stringify([root, id])

// 每个片段只有一份最新草稿。定时器、在途和补跑都持有该草稿，不能在
// 切书后从当前项目重新取 root，也不能从过期的定时器闭包取正文。
export function useFragmentSaves(
    root: Ref<string>,
    scene: Ref<SceneDetailDto | null>,
    onSaved: () => void,
) {
    let revision = 0
    const drafts = reactive(new Map<string, FragmentDraft>())
    const composing = new Set<FragmentDraft>()
    const timers = new Map<FragmentDraft, ReturnType<typeof setTimeout>>()
    const flights = new Map<FragmentDraft, Flight>()

    // 编辑器可以保留未补行尾的输入，比较必须使用后端实际落盘的正文。
    const savedBodies = new WeakMap<FragmentDto, string>()
    const baseline = (f: FragmentDto) => savedBodies.get(f) ?? f.text
    const current = computed(() => [...drafts.values()].filter(d => d.root === root.value))
    const conflicts = computed<Record<string, FragmentDraft>>(() =>
        Object.fromEntries(current.value.filter(d => d.state === 'conflict').map(d => [d.fragmentId, d])))
    const fragmentSave = computed(() => {
        const states: Record<string, SaveState> = {}
        for (const f of scene.value?.fragments ?? []) states[f.id] = 'saved'
        for (const d of current.value) states[d.fragmentId] = d.state

        return states
    })

    const pausedDrafts = computed(() => current.value.filter(d => d.state === 'conflict' || d.state === 'error'))

    // 只在本机保留未保存片段，输入时同步更新。正常退出与刷新不依赖异步 IPC。
    const storageKey = (project: string) => `ss-fragment-drafts-v1:${project}`
    const volatile = reactive(new Set<string>())
    const unprotected = computed(() => volatile.size > 0)

    function persist(project: string) {
        const records = [...drafts.values()].filter(d => d.root === project)
        try {
            if (records.length) localStorage.setItem(storageKey(project), JSON.stringify(records))
            else localStorage.removeItem(storageKey(project))
            volatile.delete(project)
        }
        catch {
            if (!volatile.has(project)) ElMessage.error('草稿无法暂存到本机，请先复制草稿，勿刷新或退出')
            volatile.add(project)
        }
    }

    function canLeave() {
        for (const project of [...volatile]) persist(project)
        if (!volatile.size) return true
        ElMessage.error('草稿尚未备份，请先复制草稿或释放本机空间')

        return false
    }

    function recover(project: string) {
        try {
            const records: FragmentDraft[] = JSON.parse(localStorage.getItem(storageKey(project)) ?? '[]')
            for (const d of records) {
                if (d.root !== project || drafts.has(key(project, d.fragmentId))) continue

                // 退出时仍在途或尚在防抖的稿件也要可取回，绝不在启动时自动覆盖。
                d.state = d.disk === undefined ? 'error' : 'conflict'
                drafts.set(key(project, d.fragmentId), d)
            }
        }
        catch {
            ElMessage.error('无法读取本机暂存草稿')
        }
    }

    function draftFor(id: string) {
        return drafts.get(key(root.value, id))
    }

    function cancelTimer(d: FragmentDraft) {
        clearTimeout(timers.get(d))
        timers.delete(d)
    }

    function pause(d: FragmentDraft, disk: string | null) {
        if (d.disk === disk) return
        cancelTimer(d)
        d.disk = disk
        d.state = 'conflict'
        persist(d.root)
    }

    function observe(id: string, disk: string | null) {
        const d = draftFor(id)
        if (!d) return
        const flight = flights.get(d)
        if (flight && d.state !== 'conflict' && disk !== null) {

            // 在途写入也会触发监听。可能是自己的换行或 YAML 规范化时，
            // 等真实回执核对后才允许补跑；明确不同或删除则立即暂停。
            const body = flight.text.replace(/^[\t\n\r ]+/, '')
            if (disk === d.base || disk === body || disk === `${body}\n` || body.startsWith('---')) {
                flight.observed = disk

                return
            }
        }
        if (d.state === 'conflict' || disk !== d.base) pause(d, disk)
    }

    /** 在 sceneId 重读到片段（外部移动后按现归属挂接）。文件仍在、正文仍是
     * 基线：此前按删除暂停是误判，恢复保存；正文变了照常按外改保护。 */
    function relocate(id: string, sceneId: string, disk: string) {
        const d = draftFor(id)
        if (!d) return
        const moved = d.sceneId !== sceneId
        d.sceneId = sceneId
        if (d.disk === null && disk === d.base) {
            cancelTimer(d)
            d.disk = undefined
            d.state = 'dirty'
            persist(d.root)
            schedule(d)

            return
        }
        observe(id, disk)
        if (moved) persist(d.root)
    }

    function update(id: string, text: string) {
        const f = scene.value?.fragments.find(x => x.id === id)
        if (!root.value || !scene.value || !f) return
        let d = draftFor(id)
        if (!d) {
            d = reactive<FragmentDraft>({
                root:       root.value,
                sceneId:    scene.value.id,
                fragmentId: id,
                base:       baseline(f),
                local:      text,
                state:      'dirty',
            })
            drafts.set(key(root.value, id), d)
        }
        cancelTimer(d)
        d.local = text
        if (d.state !== 'conflict') d.state = 'dirty'
        persist(d.root)

        return d
    }

    function schedule(d: FragmentDraft) {
        if (d.disk === undefined && !composing.has(d)) timers.set(d, setTimeout(() => void submit(d), 800))
    }

    function editFragment(id: string, text: string) {
        const d = update(id, text)
        if (d) schedule(d)
    }

    // 组合期间只锁定基线；取消、卸载时恢复先前的防抖，绝不提交拼音中间态。
    function beginComposition(id: string, before: string) {
        const previous = draftFor(id)?.state
        const d = update(id, before)
        if (!d) return () => {}
        composing.add(d)

        return (text = before) => {
            if (!composing.delete(d)) return
            if (text === before && !previous && d.disk === undefined) {
                drafts.delete(key(d.root, id))
            }
            else {
                d.local = text
                if (previous === 'error' && text === before && d.disk === undefined) d.state = 'error'
                else schedule(d)
            }
            persist(d.root)
        }
    }

    // 同一片段保存后可立即产生新草稿，旧定时器和回执只属于原草稿。
    async function submit(d: FragmentDraft): Promise<boolean> {
        cancelTimer(d)
        const draftKey = key(d.root, d.fragmentId)
        if (drafts.get(draftKey) !== d || d.disk !== undefined || composing.has(d)) return false
        const running = flights.get(d)
        if (running) {
            running.queued = true

            return false
        }
        const flight: Flight = { text: d.local, queued: false }
        flights.set(d, flight)
        d.state = 'saving'
        try {
            const result = await api.writeFragment(d.root, d.fragmentId, flight.text, d.base)
            revision++
            if (drafts.get(draftKey) !== d || d.disk !== undefined) return false
            if (result.status === 'conflict') {
                pause(d, flight.observed !== undefined && flight.observed !== d.base ? flight.observed : result.disk)

                return false
            }
            if (flight.observed !== undefined && flight.observed !== d.base && flight.observed !== result.text) {
                pause(d, flight.observed)

                return false
            }
            d.base = result.text
            if (root.value === d.root) onSaved()
            if (d.local !== flight.text || composing.has(d)) {
                d.state = 'dirty'
                persist(d.root)

                return false
            }
            cancelTimer(d)
            drafts.delete(draftKey)
            persist(d.root)
            if (root.value !== d.root) return false
            const f = scene.value?.fragments.find(x => x.id === d.fragmentId)
            if (!f) return false
            savedBodies.set(f, result.text)
            f.text = d.local
            f.wordCount = countWords(d.local)

            return true
        }
        catch(err) {
            if (d.disk === undefined) d.state = 'error'
            ElMessage.error((err as Error).message)

            return false
        }
        finally {
            flights.delete(d)
            if (flight.queued && d.state === 'dirty' && d.local !== flight.text) void submit(d)
        }
    }

    async function saveFragment(id: string, text: string) {
        if (draftFor(id)?.state === 'conflict') return false
        const d = update(id, text)

        return d ? submit(d) : false
    }

    type ResolveResult = 'conflict' | 'failed' | 'resolved'

    /** 冲突决策。`seen` 是用户在对话框里据以决策的磁盘正文，与当前已知磁盘
     * 不一致就不发请求、直接重回冲突。合并稿作为当前草稿，原稿单独留存。 */
    async function resolveConflict(
        id: string,
        choice: ConflictChoice,
        text: string,
        seen: string | null,
        valid: () => boolean,
    ): Promise<ResolveResult> {
        const d = draftFor(id)
        if (!d || d.state !== 'conflict' || !valid()) return 'failed'
        if (choice === 'merge') {
            d.originalLocal ??= d.local
            d.local = text
            persist(d.root)
        }
        const local = d.local
        const currentDraft = () => valid() && draftFor(id) === d && d.local === local
        if (seen !== d.disk) return 'conflict'
        try {
            const result = await api.resolveFragmentConflict(d.root, id, d.sceneId, choice, text, seen, d.originalLocal)

            // IPC 已作出的决定仍如实返回，过期回执不能清理或暂停新会话的草稿。
            if (!currentDraft()) return result.status
            revision++
            if (result.status === 'conflict') {
                pause(d, result.disk)

                return 'conflict'
            }

            // 决策已成立：两稿都在版本历史里，草稿就此了结
            cancelTimer(d)
            drafts.delete(key(d.root, id))
            persist(d.root)
            if (result.body === null) {
                if (scene.value?.id === d.sceneId) {
                    scene.value.fragments = scene.value.fragments.filter(f => f.id !== id)
                }

                // 接受删除也是盘面变化：监听不可用时诊断与统计仍要主动重查
                onSaved()

                return 'resolved'
            }
            const f = scene.value?.id === d.sceneId ? scene.value.fragments.find(x => x.id === id) : undefined
            if (f) {
                savedBodies.set(f, result.body)
                f.text = result.body
                f.wordCount = countWords(result.body)
            }
            onSaved()

            return 'resolved'
        }
        catch(err) {
            if (currentDraft()) ElMessage.error((err as Error).message)

            return 'failed'
        }
    }

    function syncSaved(f: FragmentDto, fresh: FragmentDto) {
        if (baseline(f) === fresh.text) return
        savedBodies.delete(f)
        f.text = fresh.text
        f.wordCount = fresh.wordCount
    }

    return {
        revision: () => revision,
        current,
        pausedDrafts,
        unprotected,
        canLeave,
        recover,
        conflicts,
        fragmentSave,
        draftFor,
        beginComposition,
        editFragment,
        saveFragment,
        resolveConflict,
        observe,
        relocate,
        syncSaved,
    }
}

/**
 * 字数统计 — 与 Rust 端 story_ir::count_words 同口径：
 * CJK 每字计 1，连续 ASCII 字母数字串计 1，标点与空白不计。
 * 保持两端口径一致，避免保存后界面字数跳变。
 * 导出供 workspace 的草稿标注复用（草稿正文没有保存回执的 wordCount）。
 */
export function countWords(text: string): number {
    let n = 0
    let inAsciiWord = false
    for (const ch of text) {
        if (isCjk(ch)) {
            n++
            inAsciiWord = false
        }
        else if (/[\dA-Za-z]/.test(ch)) {
            if (!inAsciiWord) {
                n++
                inAsciiWord = true
            }
        }
        else {
            inAsciiWord = false
        }
    }

    return n
}

function isCjk(ch: string): boolean {
    const c = ch.codePointAt(0)!

    return (
        c >= 0x3400 && c <= 0x4dbf
        || c >= 0x4e00 && c <= 0x9fff
        || c >= 0xf900 && c <= 0xfaff
        || c >= 0x20000 && c <= 0x2a6df
    )
}

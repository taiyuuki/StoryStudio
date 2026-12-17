// 保存/冲突共用夹具：经过真实 Pinia、API 参数及事件封装，只在 Tauri 边界控制时序。
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, vi } from 'vitest'

const bridge = vi.hoisted(() => ({
    invoke: vi.fn(),
    listen: vi.fn(),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({ ElMessage: { error: vi.fn(), warning: vi.fn(), success: vi.fn() }, ElMessageBox: {} }))
vi.mock('./ui', () => ({ useUiStore: () => ({ lastScene: {}, rememberProject: vi.fn(), rememberScene: vi.fn() }) }))
vi.mock('./book', () => ({ useBookStore: () => ({ running: false }) }))

import { useWorkspaceStore } from './workspace'

export const write = vi.fn()
export const read = vi.fn()
export const resolve = vi.fn()
export const compile = vi.fn()
export const listIgnores = vi.fn()
export const ignoreDiag = vi.fn()
export const restoreDiag = vi.fn()
export const sceneOfFragment = vi.fn()
export const restoreVer = vi.fn()
export const deletedList = vi.fn()
export const listVersions = vi.fn()
export const readVersion = vi.fn()
export function scene(text: string | null = 'A\n', id = 's') {
    return {
        id,
        fragments: [
            ...text === null ? [] : [{ id: 'f', text, anchors: [], wordCount: 1 }],
            { id: 'g', text: 'G\n', anchors: [], wordCount: 1 },
        ],
    }
}

export async function open(root = '/book') {
    setActivePinia(createPinia())
    const store = useWorkspaceStore()
    await store.openRoot(root)

    return store
}

export async function notify() {
    const cb = [...bridge.listen.mock.calls].reverse().find(([name]) => name === 'project-fs-changed')![1]
    cb({ payload: { files: ['fragments/f.md'] } })
    await vi.advanceTimersByTimeAsync(300)
}

beforeEach(() => {
    vi.useFakeTimers()
    const storage = new Map<string, string>()
    vi.stubGlobal('localStorage', {
        getItem:    (key: string) => storage.get(key) ?? null,
        setItem:    (key: string, value: string) => storage.set(key, value),
        removeItem: (key: string) => storage.delete(key),
    })
    bridge.listen.mockReset()
    read.mockReset().mockImplementation(({ sceneId }) => scene('A\n', sceneId))
    write.mockReset().mockResolvedValue({ status: 'saved', text: 'B\n' })
    resolve.mockReset()
    sceneOfFragment.mockReset().mockResolvedValue('s')
    restoreVer.mockReset().mockResolvedValue({ id: 'f', text: '历史稿\n', anchors: [], wordCount: 3 })
    deletedList.mockReset().mockResolvedValue([])
    listVersions.mockReset().mockResolvedValue([{ timestamp: 42, words: 3, bytes: 20 }])
    readVersion.mockReset().mockResolvedValue('---\nanchors: []\n---\n\n历史稿\n')
    compile.mockReset().mockResolvedValue({ ok: true, error: null, diagnostics: [], ignoredCount: 0, stats: {} })
    listIgnores.mockReset().mockResolvedValue({ entries: [], suppressedCount: 0 })
    ignoreDiag.mockReset()
    restoreDiag.mockReset()
    bridge.invoke.mockImplementation(async(cmd, args) => {
        if (cmd === 'open_project') return { root: args.root, chapters: [{ scenes: [{ id: 's' }] }] }
        if (cmd === 'get_scene') return read(args)
        if (cmd === 'write_fragment') return write(args)
        if (cmd === 'resolve_fragment_conflict') return resolve(args)
        if (cmd === 'scene_of_fragment') return sceneOfFragment(args)
        if (cmd === 'deleted_fragments') return deletedList(args)
        if (cmd === 'fragment_versions') return listVersions(args)
        if (cmd === 'fragment_version_read') return readVersion(args)
        if (cmd === 'fragment_restore_version') return restoreVer(args)
        if (cmd === 'compile_project') return compile(args)
        if (cmd === 'list_ignored_diagnostics') return listIgnores(args)
        if (cmd === 'ignore_diagnostic') return ignoreDiag(args)
        if (cmd === 'restore_ignored_diagnostic') return restoreDiag(args)
        if (cmd === 'mcp_server_status') return { running: false }
    })
})

afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
})

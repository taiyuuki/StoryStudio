// 伏笔追踪看板 — node 环境 SSR 渲染单测（沿用 NarrativeStructure.ssr.spec 的做法）
//
// 证明组件在 node 里能被 SSR 渲染：setup 阶段不碰 document / window。默认收起的
// 触点行不进 SSR 输出，展开区里「失效引用不可点」由触点行子组件直接渲染钉住；
// 挂载后的交互见 ThreadBoard.mount.spec.ts。
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { describe, expect, it } from 'vitest'
import ThreadBoard from './ThreadBoard.vue'
import ThreadTouchRow from './ThreadTouchRow.vue'
import {
    SAMPLE_AT_CHAPTER_30,
    SAMPLE_AT_SCENE_12,
    SAMPLE_EMPTY_BOOK,
    SAMPLE_NO_REFERENCE,
    SAMPLE_NO_THREADS,
    sampleThread,
} from './threadBoard.fixture'
import type { ThreadBoardOverviewDto } from '@/api/backend'

async function html(
    overview: ThreadBoardOverviewDto | null,
    extra: { loading?: boolean, error?: string, stale?: boolean, currentSceneId?: string | null } = {},
): Promise<string> {
    return renderToString(createSSRApp(ThreadBoard, {
        overview,
        loading:        extra.loading ?? false,
        error:          extra.error ?? '',
        stale:          extra.stale ?? false,
        currentSceneId: extra.currentSceneId ?? null,
    }))
}

/** 去掉标签与片段锚点后的纯文本 */
function text(out: string): string {
    return out.replace(/<!--.*?-->/g, '').replace(/<[^>]+>/g, '')
}

/** 某段子串在纯文本里出现的次数 */
function count(out: string, needle: string): number {
    return text(out).split(needle).length - 1
}

describe('ThreadBoard SSR：第 12 章参照（当前场景 sc_12_1）', () => {
    it('概览行、参照说明与「当前场景所在章」注记', async() => {
        const out = await html(SAMPLE_AT_SCENE_12, { currentSceneId: 'sc_12_1' })
        expect(out).toContain('data-view="thread-board"')
        expect(out).toContain('data-state="ready"')

        const plain = text(out)
        expect(plain).toContain('12 条线索 · 沉寂 1 条 · 主线 5 / 支线 7 · 阈值 主线 10 章 / 支线 20 章')
        expect(plain).toContain('参照：第 12 章 标题12')
        expect(plain).toContain('当前场景所在章')

        // 有参照时不出现「没有参照」的提示
        expect(plain).not.toContain('还没有参照章')
    })

    it('沉寂徽标只出现在沉寂线索上，章数与阈值来自后端', async() => {
        const out = await html(SAMPLE_AT_SCENE_12)

        // 第 12 章参照下只有 t_yupei 沉寂（相隔 10，阈值 10）
        expect(count(out, '已沉寂')).toBe(1)
        expect(text(out)).toContain('已沉寂 10 章')
        expect(text(out)).toContain('阈值 10 章')
    })

    it('最近动静文案：t_letter 第 9 章 · 相隔 3 章；t_yupei 相隔 10 章；同名线索显示 ID', async() => {
        const out = await html(SAMPLE_AT_SCENE_12)
        const plain = text(out)
        expect(plain).toContain('最近动静在第 9 章 · 因林秀·已知 · 相隔 3 章')
        expect(plain).toContain('最近动静在第 2 章 · 因埋设锚点 · 相隔 10 章')

        // 同名线索（旧信 ×2）在标题旁显示 ID 区分
        expect(plain).toContain('t_dup_a')
        expect(plain).toContain('t_dup_b')
    })

    it('线索卡默认收起：SSR 输出里没有触点行', async() => {
        const out = await html(SAMPLE_AT_SCENE_12)
        expect(out).not.toContain('data-touch-scene')
        expect(out).not.toContain('进入这一场的正文')

        // 展开 / 收起按钮在，且 aria-expanded 为 false
        expect(out).toContain('data-action="toggle"')
        expect(out).toContain('aria-expanded="false"')
    })
})

describe('ThreadBoard SSR：第 30 章参照（支线阈值边界）', () => {
    it('相隔 19 不沉寂、相隔 20 沉寂；source = chapter 不注记当前场景', async() => {
        const out = await html(SAMPLE_AT_CHAPTER_30)
        const plain = text(out)
        expect(plain).toContain('参照：第 30 章 标题30')
        expect(plain).not.toContain('当前场景所在章')

        // 支线阈值 20：船工失踪正好 20 章沉寂，码头暗号 19 章不沉寂
        expect(plain).toContain('最近动静在第 11 章 · 因埋设锚点 · 相隔 19 章')
        expect(plain).toContain('已沉寂 20 章')
        const minor20 = sampleThread(SAMPLE_AT_CHAPTER_30, 't_minor_20')
        expect(out).toContain(`data-thread-id="${minor20.id}"`)
        expect(out).toContain('data-dormant="true"')

        // 第 30 章参照下沉寂的一共 6 条
        expect(count(out, '已沉寂')).toBe(6)
    })
})

describe('ThreadBoard SSR：没有参照章', () => {
    it('提示选章、下拉有占位项（value="" 的 option）、相隔文案如实说', async() => {
        const out = await html(SAMPLE_NO_REFERENCE)
        const plain = text(out)
        expect(out).toContain('data-state="ready"')
        expect(plain).toContain('还没有参照章——选一章开始看')

        // 占位项以 option 标签本身断言（提示句里的「选一章」不能满足这条）
        expect(out).toContain('<option value=""')
        expect(plain).toContain('选一章')
        expect(plain).toContain('没有参照章，相隔无从谈起')

        // 没有「当前场景所在章」注记，也没有沉寂徽标（沉寂无从谈起）
        expect(plain).not.toContain('当前场景所在章')
        expect(plain).not.toContain('已沉寂')

        // 章节下拉按阅读序给出全部章，第一项第 1 章
        expect(plain).toContain('第 1 章 标题01')
        expect(plain).toContain('第 40 章 标题40')
    })

    it('有参照时下拉里没有空值占位项，当前参照章为选中项', async() => {
        const out = await html(SAMPLE_AT_SCENE_12)
        expect(out).not.toContain('<option value=""')

        // 当前参照章（第 12 章）的 option 带 selected
        const refOption = /<option[^>]*value="ch_12"[^>]*>/.exec(out)?.[0] ?? ''
        expect(refOption).toContain('selected')
    })
})

describe('ThreadBoard SSR：整屏状态', () => {
    it('loading：还没有数据且在途', async() => {
        const out = await html(null, { loading: true })
        expect(out).toContain('data-state="loading"')
        expect(text(out)).toContain('正在铺开线索看板')
    })

    it('error：加载失败给原因与重试按钮', async() => {
        const out = await html(null, { error: '后端没应答' })
        expect(out).toContain('data-state="error"')
        expect(text(out)).toContain('看板加载失败：后端没应答')
        expect(out).toContain('data-action="retry"')
    })

    it('no-data / empty-book：没线索与空书分开说', async() => {
        const noThreads = await html(SAMPLE_NO_THREADS)
        expect(noThreads).toContain('data-state="no-data"')
        expect(text(noThreads)).toContain('这本书还没有线索')

        const emptyBook = await html(SAMPLE_EMPTY_BOOK)
        expect(emptyBook).toContain('data-state="empty-book"')
        expect(text(emptyBook)).toContain('这本书还没有章节')
        expect(text(emptyBook)).not.toContain('这本书还没有线索')
    })

    it('refresh-error：横幅带 role="status"，内容仍常驻', async() => {
        const out = await html(SAMPLE_AT_SCENE_12, { error: '重拉失败' })
        expect(out).toContain('data-state="refresh-error"')
        expect(out).toContain('role="status"')
        expect(text(out)).toContain('线索数据刷新失败，下面还是修改前的内容：重拉失败')
        expect(out).toContain('data-action="retry"')

        // 旧数据还在：玉佩线索卡仍然渲染
        expect(out).toContain('data-thread-id="t_yupei"')
    })

    it('stale 且 loading：「正在更新…」提示，不打断列表', async() => {
        const out = await html(SAMPLE_AT_SCENE_12, { stale: true, loading: true })
        expect(text(out)).toContain('正在更新…')
        expect(out).toContain('data-thread-id="t_yupei"')
    })
})

describe('ThreadTouchRow SSR：失效引用与可跳触点', () => {
    const dead = sampleThread(SAMPLE_AT_SCENE_12, 't_dangling').anchors[0]!
    const live = sampleThread(SAMPLE_AT_SCENE_12, 't_letter').anchors[1]!

    it('失效引用：不可点（不是按钮）、带原 ID、标注失效', async() => {
        const out = await renderToString(createSSRApp(ThreadTouchRow, { anchor: dead, isCurrent: false }))
        expect(out).not.toContain('<button')
        expect(out).toContain('data-located="false"')
        expect(text(out)).toContain('失效引用')
        expect(text(out)).toContain('sc_ghost')
        expect(out).toContain('埋设')
    })

    it('定位到的触点：是按钮，title 指向正文，认知行带观察者与状态', async() => {
        const out = await renderToString(createSSRApp(ThreadTouchRow, { anchor: live, isCurrent: false }))
        expect(out).toContain('<button')
        expect(out).toContain('title="进入这一场的正文"')
        expect(out).toContain('data-scene-id="sc_09_2"')
        expect(text(out)).toContain('第 9 章 · 场景 2 场景09-2')
        expect(text(out)).toContain('林秀 · 知晓')
    })

    it('参照章之后的触点带标注；当前场景带标注', async() => {
        const future = sampleThread(SAMPLE_AT_SCENE_12, 't_future').anchors[0]!
        const out = await renderToString(createSSRApp(ThreadTouchRow, { anchor: future, isCurrent: false }))
        expect(text(out)).toContain('参照章之后')

        const now = await renderToString(createSSRApp(ThreadTouchRow, { anchor: live, isCurrent: true }))
        expect(text(now)).toContain('当前场景')
    })
})

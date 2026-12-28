// 说明气泡 — 渲染契约单测（SSR，沿用 DiagnosticsPanel 模式）
//
// 钉住的边界：收起时文档流里只有一个带无障碍名称的图标按钮，说明正文不出现
// （说明文字不再常驻占位，全靠点开气泡才看得到）；名称可由调用方指定。
import { ID_INJECTION_KEY } from 'element-plus/es'
import { createSSRApp, h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { expect, it, vi } from 'vitest'

// ElPopover 按需引入的样式表在 Node 里解析不了（也不影响渲染契约）
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
import HelpTip from './HelpTip.vue'

const NOTE = '这段说明只在气泡里'

function render(props: Record<string, unknown> = {}) {
    const app = createSSRApp({ render: () => h(HelpTip, props, { default: () => h('p', NOTE) }) })

    // 应用是纯客户端渲染；这里只为让 ElPopover 在 SSR 下生成弹层 id 时不告警
    app.provide(ID_INJECTION_KEY, { prefix: 0, current: 0 })

    return renderToString(app)
}

it('默认收起：只有图标按钮，说明正文不进入文档流', async() => {
    const out = await render()

    // 触发器会给按钮挂上自己的 class，这里只认 HelpTip 的
    expect(out).toContain('helptip-btn')
    expect(out).toContain('type="button"')
    expect(out).toContain('aria-label="查看说明"')
    expect(out).not.toContain('is-open')
    expect(out).toContain('fa-circle-exclamation')
    expect(out).not.toContain(NOTE)
})

it('图标的无障碍名称可由调用方指定', async() => {
    const out = await render({ label: '关于章节脉络的说明' })

    expect(out).toContain('aria-label="关于章节脉络的说明"')
    expect(out).not.toContain('aria-label="查看说明"')
})

// 查找替换工作台的组件测试共用宿主 — Vitest 跑在 Node、没有 DOM：用 merge-test
// 环境生成客户端 render 函数，把组件挂到这份极简宿主节点上，直接调用编译产物放在
// 节点上的事件处理器来模拟交互、读取节点 props 断言状态。写法与 ReviewView.spec.ts
// / WorkbenchView.review.spec.ts 的既有先例一致（那些文件不归本目录所有，各自独立
// 实现；这里把本目录多份 spec 的重复收敛到一处）。
import { createRenderer, nextTick } from 'vue'
import { expect } from 'vitest'

// ── 宿主节点 ──────────────────────────────────────────────
export class HostNode extends EventTarget {
    children: HostNode[] = []
    parent:   HostNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    text = ''
    style:    Record<string, string | undefined> = {}

    /** 定位间谍：用例按需给行挂 vi.fn()，revealKey 走真实分支调用它 */
    scrollIntoView?: () => void

    /** 布局矩形（用例按需赋值）：undefined = 无布局环境，与真实宿主一致 */
    getBoundingClientRect?: () => { top: number; bottom: number }

    scrollTop = 0

    constructor(public tag: string, public _text = '') {
        super()
        this.text = _text
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    /** data-* 属性视图（清单定位读 row.dataset.key） */
    get dataset(): Record<string, string | undefined> {
        return new Proxy({}, {
            get: (_t, key: string) => {
                const v = this.props[`data-${key}`]

                return v === undefined ? undefined : String(v)
            },
        })
    }

    /** 与真实 DOM 同名的子树查找（组件依赖 [attr] / [attr="value"] 两种形式） */
    querySelectorAll(selector: string): HostNode[] {
        const attr = /^\[([\w-]+)(?:="([^"]*)")?]$/.exec(selector)
        if (!attr) return []

        return descendants(this).filter(n => {
            const v = n.props[attr[1]!]
            if (v === undefined) return false
            if (attr[2] === undefined) return true

            return String(v) === attr[2]
        })
    }

    querySelector(selector: string): HostNode | undefined {
        return this.querySelectorAll(selector)[0]
    }

    focus() {}
}

export function descendants(node: HostNode): HostNode[] {
    const out: HostNode[] = []
    for (const child of node.children) {
        out.push(child)
        out.push(...descendants(child))
    }

    return out
}

function insertNode(node: HostNode, parent: HostNode, anchor: HostNode | null): void {
    node.parent = parent
    const nodes = parent.children
    nodes.splice(anchor ? nodes.indexOf(anchor) : nodes.length, 0, node)
}

export const renderer = createRenderer<HostNode, HostNode>({
    createElement: tag => new HostNode(tag),
    createText:    text => new HostNode('#text', text),
    createComment: () => new HostNode('#comment'),
    setText(node, text) { node.text = text },
    setElementText(node, text) { node.text = text },
    patchProp(node, key, _, value) { node.props[key] = value },
    parentNode:    node => node.parent,
    nextSibling(node) {
        const nodes = node.parent?.children ?? []

        return nodes[nodes.indexOf(node) + 1] ?? null
    },
    insert: insertNode,
    remove(node) {
        const nodes = node.parent!.children
        nodes.splice(nodes.indexOf(node), 1)
    },
    insertStaticContent(content, parent, anchor) {
        const node = new HostNode('#static', content.replace(/<[^>]+>/g, ''))
        insertNode(node, parent, anchor)

        return [node, node]
    },
})

export async function settle(): Promise<void> {
    await nextTick()
    await nextTick()
}

/**
 * 等 store 动作链完全落地：store 动作的 await 链有十几个微任务跳（Pinia 包装 +
 * call 包装 + 分层编排），数 nextTick 不可靠；setTimeout(0) 是宏任务，排在其前
 * 的微任务（整条 await 链）必然全部完成。之后配合 settle 再等渲染。
 */
export async function flushAsync(): Promise<void> {
    await new Promise<void>(resolve => setTimeout(resolve, 0))
    await settle()
}

/** 读取节点上的事件处理器（不存在即失败，给出定位信息） */
export function handler(node: HostNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${String(node.props['data-action'] ?? node.props['data-key'] ?? node.tag)} 上应有 ${name}`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

/** 永不落地的 Promise：钉住「在途」状态用 */
export const pending = (): Promise<never> => new Promise(() => {})

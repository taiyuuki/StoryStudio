// 查找替换工作台 — 主题变量扫描（纯静态扫描，无渲染）
//
// 钉住的契约：工作台的全部 <style> 只用主题变量与透明度混色（var(--ink-*) /
// var(--surface-*) / var(--state-*) / var(--divider) / var(--input-bg) /
// color-mix(in srgb, …, transparent)），不写死任何颜色值——浅色 / 暗色两套主题
// 换肤不改组件。经 Vite 的 ?raw 导入读源文件，扫描 <style> 段：十六进制色、
// rgb/rgba/hsl/hsla、以及常见 CSS 命名色（white-space 是排版属性，摘掉再扫）。
import { expect, it } from 'vitest'

const sources: Record<string, string> = import.meta.glob('./*.vue', {
    query:  '?raw',
    import: 'default',
    eager:  true,
})

/** 常见 CSS 命名色；其余命名色一律视为硬编码 */
const COLOR_KEYWORDS = /\b(aqua|black|blue|fuchsia|gray|green|lime|maroon|navy|olive|orange|purple|red|silver|teal|white|yellow|grey|dark\w+|light\w+)\b/g

function styleOf(source: string): string {
    const match = /<style[^>]*>([\S\s]*?)<\/style>/.exec(source)

    return match?.[1] ?? ''
}

function violationsOf(css: string): string[] {
    const out: string[] = []
    const hex = /#[\dA-Fa-f]{3,8}\b/g
    const fnColor = /\b(?:rgba?|hsla?)\(/g

    // white-space 是排版属性不是色值，扫描前摘掉
    const cleaned = css.replace(/white-space/g, '')
    for (const m of cleaned.matchAll(hex)) out.push(m[0])
    for (const m of cleaned.matchAll(fnColor)) out.push(m[0])
    for (const m of cleaned.matchAll(COLOR_KEYWORDS)) out.push(m[0])

    return out
}

it('工作台组件全部在扫描范围内（含 <style>）', () => {
    for (const name of [
        'ReplaceView.vue',
        'ReplaceConditions.vue',
        'ReplaceScopeTree.vue',
        'ReplaceMatchList.vue',
        'ReplaceActionBar.vue',
        'ReplaceResult.vue',
        'ReplaceHistory.vue',
    ]) {
        expect(sources[`./${name}`], `${name} 应存在`).toBeDefined()
        expect(styleOf(sources[`./${name}`]!), `${name} 应有 <style>`).not.toBe('')
    }
})

it('全部 <style> 只用主题变量，无硬编码色值（浅色 / 暗色双主题）', () => {
    const offenders: string[] = []
    for (const [file, source] of Object.entries(sources)) {
        const bad = violationsOf(styleOf(source))
        if (bad.length > 0) offenders.push(`${file}: ${bad.join(', ')}`)
    }

    expect(offenders, `发现硬编码色值：${offenders.join('；')}`).toEqual([])
})

it('双主题变量确实在用（防扫描空转）', () => {
    const all = Object.values(sources).map(source => styleOf(source))
        .join('\n')

    expect(all).toContain('var(--ink-')
    expect(all).toContain('var(--surface-')
    expect(all).toContain('var(--divider)')
})

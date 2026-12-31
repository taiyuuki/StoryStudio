// 保全的外部稿件副本的展示路径（preservedPath）— 结果面板与历史页共用的纯函数。
//
// 钉住的契约：绝对路径（Unix / Windows 盘符 / UNC）原样显示、不拼项目根；相对路径
// 先把 `\` 换成 `/` 再拼工作区根（根末尾一个或多个 `/` 或 `\` 去掉后只拼一个 `/`；
// 旧记录里的 Windows 反斜杠形态也走这条）；工作区根为空时兜底 absolutePath，再
// 没有就返回规范化后的 path。
import { expect, it } from 'vitest'
import { copyDisplayPath, isAbsolutePath } from './preservedPath'

/** 只带 path / absolutePath 的副本（展示路径只看这两项） */
const copy = (path: string, absolutePath?: string) => ({ path, absolutePath })

it('绝对路径判定：Unix / Windows 盘符 / UNC（含正斜杠写法）都算绝对路径', () => {
    for (const p of ['/tmp/storystudio-raced/f.md', 'C:\\Users\\x\\.tmp\\f.md', 'C:/Users/x/.tmp/f.md', '\\\\server\\share\\f.md', '//server/share/f.md']) {
        expect(isAbsolutePath(p), p).toBe(true)
    }

    for (const p of ['.novelstudio/replace/raced/f.md', '.novelstudio\\replace\\raced\\f.md', 'f.md']) {
        expect(isAbsolutePath(p), p).toBe(false)
    }
})

it('绝对路径原样显示，不拼项目根（有根也不拼）', () => {
    expect(copyDisplayPath(copy('/tmp/storystudio-raced/f.md'), '/books/书')).toBe('/tmp/storystudio-raced/f.md')
    expect(copyDisplayPath(copy('C:\\Users\\x\\.tmp\\f.md'), '/books/书')).toBe('C:\\Users\\x\\.tmp\\f.md')
    expect(copyDisplayPath(copy('\\\\server\\share\\f.md'), 'C:\\Books\\书')).toBe('\\\\server\\share\\f.md')
})

it('相对路径拼上项目根：反斜杠形态先换成 /，正斜杠形态原样', () => {
    expect(copyDisplayPath(copy('.novelstudio\\replace\\raced\\x.md'), '/books/书')).toBe('/books/书/.novelstudio/replace/raced/x.md')
    expect(copyDisplayPath(copy('.novelstudio/replace/raced/x.md'), '/books/书')).toBe('/books/书/.novelstudio/replace/raced/x.md')
})

it('项目根末尾带分隔符（一个或多个 / 或 \\）：去掉后只拼一个 /', () => {
    const rel = copy('.novelstudio\\replace\\raced\\x.md')
    expect(copyDisplayPath(rel, '/books/书/')).toBe('/books/书/.novelstudio/replace/raced/x.md')
    expect(copyDisplayPath(rel, '/books/书//')).toBe('/books/书/.novelstudio/replace/raced/x.md')
    expect(copyDisplayPath(rel, '/books/书/\\')).toBe('/books/书/.novelstudio/replace/raced/x.md')
    expect(copyDisplayPath(rel, 'C:\\Books\\书\\')).toBe('C:\\Books\\书/.novelstudio/replace/raced/x.md')
})

it('项目根为空：兜底保全时的 absolutePath', () => {
    expect(copyDisplayPath(copy('.novelstudio\\replace\\raced\\x.md', '/vault/book-2024/.novelstudio/replace/raced/x.md'), ''))
        .toBe('/vault/book-2024/.novelstudio/replace/raced/x.md')
})

it('项目根为空且没有 absolutePath：返回规范化后的 path（反斜杠换成 /）', () => {
    expect(copyDisplayPath(copy('.novelstudio\\replace\\raced\\x.md'), '')).toBe('.novelstudio/replace/raced/x.md')
    expect(copyDisplayPath(copy('.novelstudio/replace/raced/x.md'), '')).toBe('.novelstudio/replace/raced/x.md')
})

it('项目根为空时绝对路径仍原样显示（不走兜底）', () => {
    expect(copyDisplayPath(copy('/tmp/storystudio-raced/f.md', '/old/f.md'), '')).toBe('/tmp/storystudio-raced/f.md')
})

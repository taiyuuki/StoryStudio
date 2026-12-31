// 保全的外部稿件副本的展示路径 — 执行结果面板（ReplaceResult）与修改历史
// （ReplaceHistory）共用同一套规则，避免两处各拼一份而漂移：历史页一直逐份列路径，
// 结果面板在副本记录没写进盘上清单（recordSaved === false）时才列，两边拼出来的
// 必须是同一个字符串。
//
// 口径：
// - 绝对路径判定跨平台：Unix `/…`、Windows 盘符 `C:\` / `C:/`、UNC `\\server\…`
//   （`//server/…` 由 `/` 前缀覆盖）。绝对路径原样显示，不拼项目根。
// - 相对路径：先把 `\` 全部换成 `/`，再拼到工作区根（去掉末尾一个或多个 `/` 或
//   `\`）后面，中间恰好一个 `/`。旧记录里的相对路径可能是 Windows 反斜杠形态
//   （`.novelstudio\replace\raced\x.md`），直接 root + '/' + path 拼出来的路径在
//   macOS 上不存在；后端写新记录已统一用 `/`、读清单时也会规范化，这里仍自己兼容
//   ——旧前端缓存 / 中间态 / 用户手工改过的清单都可能带反斜杠。
// - 工作区根为空 → 兜底 absolutePath（保全时的旧位置），再没有则显示规范化后的 path。
//
// 已知取舍：文件名本身含反斜杠的情况在 macOS 上合法但极少见，本轮以验收口径为准
// ——相对路径里的 `\` 一律视为分隔符，不尝试还原文件名里的字面反斜杠。
import type { PreservedCopyDto } from '@/api/backend'

/** 跨平台的绝对路径判定：Unix `/…`、Windows 盘符 `C:\` / `C:/`、UNC `\\server\…`（含正斜杠写法） */
export function isAbsolutePath(p: string): boolean {
    return p.startsWith('/') || p.startsWith('\\') || /^[A-Za-z]:[/\\]/.test(p)
}

/** 副本的展示路径：以当前项目位置为准（项目搬迁后按界面路径仍能找到）。path 是
 *  绝对路径（项目外的副本，含 Windows 盘符 / UNC）原样显示；相对路径（含旧记录的
 *  Windows 反斜杠形态）规范化后拼上当前的工作区根 root；absolutePath 是保全时的旧
 *  位置，只在拿不到工作区根时兜底，再没有就给规范化后的相对路径 */
export function copyDisplayPath(copy: Pick<PreservedCopyDto, 'absolutePath' | 'path'>, root: string): string {
    if (isAbsolutePath(copy.path)) return copy.path

    const rel = copy.path.replace(/\\/g, '/')
    if (root) return `${root.replace(/[/\\]+$/, '')}/${rel}`

    return copy.absolutePath ?? rel
}

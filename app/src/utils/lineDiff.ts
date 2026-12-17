// 行级差异（磁盘 → 本地），LCS 回溯；超长退化为「前缀相同 + 尾部增删」
export type DiffRow
    = { kind: 'added' | 'removed' | 'same'; text: string }
        | { kind: 'skipped'; count: number }

/** 折叠阈值：连续未改动超过此数才折叠，前后各保留的上下文行数 */
const CONTEXT = 2

/** LCS 为 O(n·m)，超过即退化处理（3000 行 × 3000 行约 9M 步，再大就会卡） */
const MAX_LCS_LINES = 3000

export function diffLines(disk: string | null, local: string): DiffRow[] {
    if (disk === null) return local === '' ? [] : [{ kind: 'added', text: local.replace(/\n$/, '') }]
    const a = split(disk)
    const b = split(local)
    const ops = a.length * b.length <= MAX_LCS_LINES * MAX_LCS_LINES ? lcs(a, b) : prefixFallback(a, b)

    return collapse(ops)
}

function split(text: string): string[] {
    return text === '' ? [] : text.replace(/\n$/, '').split('\n')
}

type Op = { kind: 'added' | 'removed' | 'same'; text: string }

function lcs(a: string[], b: string[]): Op[] {
    const n = a.length
    const m = b.length

    // 单行滚动 DP 求 LCS 长度，再从头回溯：用 UInt32 存整表，3000×3000 约 36MB，可接受
    const width = m + 1
    const table = new Uint32Array((n + 1) * width)
    for (let i = n - 1; i >= 0; i--) {
        for (let j = m - 1; j >= 0; j--) {
            table[i * width + j] = a[i] === b[j]
                ? table[(i + 1) * width + j + 1] + 1
                : Math.max(table[(i + 1) * width + j], table[i * width + j + 1])
        }
    }
    const ops: Op[] = []
    let i = 0
    let j = 0
    while (i < n && j < m) {
        if (a[i] === b[j]) {
            ops.push({ kind: 'same', text: a[i] })
            i++
            j++
        }
        else if (table[(i + 1) * width + j] >= table[i * width + j + 1]) {
            ops.push({ kind: 'removed', text: a[i] })
            i++
        }
        else {
            ops.push({ kind: 'added', text: b[j] })
            j++
        }
    }
    for (; i < n; i++) ops.push({ kind: 'removed', text: a[i] })
    for (; j < m; j++) ops.push({ kind: 'added', text: b[j] })

    return ops
}

function prefixFallback(a: string[], b: string[]): Op[] {
    let start = 0
    while (start < a.length && start < b.length && a[start] === b[start]) start++
    const ops: Op[] = []
    for (let k = 0; k < start; k++) ops.push({ kind: 'same', text: a[k] })
    for (let k = start; k < a.length; k++) ops.push({ kind: 'removed', text: a[k] })
    for (let k = start; k < b.length; k++) ops.push({ kind: 'added', text: b[k] })

    return ops
}

function collapse(ops: Op[]): DiffRow[] {
    const rows: DiffRow[] = []
    let run: string[] = []
    const flush = () => {
        if (run.length <= CONTEXT * 2 + 1) {
            for (const text of run) rows.push({ kind: 'same', text })
        }
        else {
            for (let k = 0; k < CONTEXT; k++) rows.push({ kind: 'same', text: run[k] })
            rows.push({ kind: 'skipped', count: run.length - CONTEXT * 2 })
            for (let k = run.length - CONTEXT; k < run.length; k++) rows.push({ kind: 'same', text: run[k] })
        }
        run = []
    }
    for (const op of ops) {
        if (op.kind === 'same') run.push(op.text)
        else {
            flush()
            rows.push(op)
        }
    }
    flush()

    return rows
}

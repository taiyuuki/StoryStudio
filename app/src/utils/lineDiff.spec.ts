import { expect, it } from 'vitest'
import { diffLines } from './lineDiff'

it('按行标出磁盘→本地的增删，折叠长段未改动', () => {
    const rows = diffLines('同\n旧一\n旧二\n同\n同\n同\n同\n同\n同\n同\n同\n尾\n', '同\n新\n同\n同\n同\n同\n同\n同\n同\n同\n尾\n')
    expect(rows).toEqual([
        { kind: 'same', text: '同' },
        { kind: 'removed', text: '旧一' },
        { kind: 'removed', text: '旧二' },
        { kind: 'added', text: '新' },
        { kind: 'same', text: '同' },
        { kind: 'same', text: '同' },
        { kind: 'skipped', count: 5 },
        { kind: 'same', text: '同' },
        { kind: 'same', text: '尾' },
    ])
})

it('空正文与磁盘删除不同：磁盘为 null 时整篇都是新增', () => {
    expect(diffLines(null, '我的稿\n')).toEqual([{ kind: 'added', text: '我的稿' }])
    expect(diffLines('A\n', '')).toEqual([{ kind: 'removed', text: 'A' }])
    expect(diffLines('A\n', 'A\n')).toEqual([{ kind: 'same', text: 'A' }])
})

it('超长正文退化为逐行并列，不卡界面', () => {
    const big = Array.from({ length: 3000 }, (_, i) => `行${i}\n`).join('')
    const rows = diffLines(big, `${big}补\n`)
    expect(rows.length).toBeLessThan(20)
    expect(rows.at(-1)).toEqual({ kind: 'added', text: '补' })
})

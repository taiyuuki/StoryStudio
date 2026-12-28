// @vitest-environment merge-test
// 角色出场热度图 — 统计、渲染与交互单测
//
// 统计与文案用纯断言；渲染分两层：
// - SSR（renderToString）：证明组件能在 node 下服务端渲染，并断言静态结构、
//   定位属性与空态文案
// - Vue 自定义渲染器（merge-test 环境，宿主节点由用例提供）：挂真实组件，可以
//   点格子、触发按键、模拟滚动，验证「格子 → 命中场景列表 → 选定才 emit」的链路、
//   键盘漫游、窗口随滚动换行换列
import { createRenderer, createSSRApp, h, nextTick, ref } from 'vue'
import type { Ref } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { ID_INJECTION_KEY } from 'element-plus/es'
import { expect, it, onTestFinished, vi } from 'vitest'

// 图例旁的说明气泡（HelpTip）按需引入 ElPopover 样式，Node 里解析不了
vi.mock('element-plus/es/components/popover/style/css', () => ({}))
vi.mock('element-plus/es/components/tooltip/style/css', () => ({}))
vi.mock('element-plus/es/components/base/style/css', () => ({}))
import {
    NO_DATA_MARK,
    buildAppearanceHeatmap,
    cellTitle,
    columnTitle,
    filterHeatmapRows,
    heatLevel,
    heatmapCell,
    sceneTitle,
} from './appearanceHeatmap'
import {
    HEATMAP_COL_W,
    HEATMAP_FALLBACK_HEIGHT,
    HEATMAP_FALLBACK_WIDTH,
    HEATMAP_HEADER_H,
    HEATMAP_LABEL_W,
    HEATMAP_OVERSCAN,
    HEATMAP_ROW_H,
} from './heatmapWindow'
import AppearanceHeatmap from './AppearanceHeatmap.vue'
import type { TimelineChapterDto, TimelineEntityDto, TimelineOverviewDto, TimelineSceneDto } from '@/api/backend'

// ── 夹具 ────────────────────────────────────────────────────
function entity(id: string, displayName: string, kind = 'character', symbol: string | null = null): TimelineEntityDto {
    return { id, kind, displayName, symbol }
}

function chapter(id: string, title = ''): TimelineChapterDto {
    return { id, title, volumeOrder: 0 }
}

function scene(over: Partial<TimelineSceneDto> & Pick<TimelineSceneDto, 'chapterId' | 'id'>): TimelineSceneDto {
    return {
        chapterNo:     1,
        sceneNo:       1,
        readingIndex:  0,
        title:         null,
        summary:       null,
        pov:           null,
        mood:          null,
        function:      null,
        fragmentCount: 1,
        firstFragment: null,
        flashback:     false,
        time:          {
            kind:      'unset',
            precision: 'none',
            ordinal:   null,
            range:     null,
            label:     '',
            year:      null,
            month:     null,
            day:       null,
            anchor:    null,
            gap:       null,
        },
        appears:    [],
        mentioned:  [],
        referenced: [],
        ...over,
    }
}

function overview(over: Partial<TimelineOverviewDto> & Pick<TimelineOverviewDto, 'chapters' | 'entities' | 'scenes'>): TimelineOverviewDto {
    return {
        bookTitle:     '测试书',
        eras:          [],
        volumes:       [],
        story:         [],
        reading:       [],
        stats:         { total: over.scenes.length, dated: 0, unplaced: 0, unset: over.scenes.length, earliest: null, latest: null },
        largeJumpDays: 360,
        warnings:      [],
        ...over,
    }
}

type Heat = ReturnType<typeof buildAppearanceHeatmap>

/** 主管验收样例：第一章 S1（甲重复出场、乙仅被提及）、S2（甲再出场、乙仅为 POV）；
 *  第二章 S3 只有乙确认出场；第三章是空章 */
const JIA = entity('c_jia', '甲')
const YI = entity('c_yi', '乙')
const HOUSE = entity('l_house', '旧宅', 'location')
const S1 = scene({
    id:        'S1',
    chapterId: 'ch1',
    chapterNo: 1,
    sceneNo:   1,
    title:     '敲门',
    appears:   ['c_jia', 'c_jia', 'l_house'],
    mentioned: ['c_yi'],
})
const S2 = scene({
    id:        'S2',
    chapterId: 'ch1',
    chapterNo: 1,
    sceneNo:   2,
    title:     null,
    appears:   ['c_jia'],
    pov:       'c_yi',
})
const S3 = scene({
    id:        'S3',
    chapterId: 'ch2',
    chapterNo: 2,
    sceneNo:   1,
    title:     '重逢',
    appears:   ['c_yi'],
})
const BOOK = overview({
    chapters: [chapter('ch1', '雨夜'), chapter('ch2'), chapter('ch3', '归途')],
    entities: [YI, JIA, HOUSE],
    scenes:   [S1, S2, S3],
})
const ALL_SCENES = [0, 1, 2]
const ALL_CHAPTERS = ['ch1', 'ch2', 'ch3']

function rowOf(heat: Heat, entityId: string): number {
    const i = heat.rows.findIndex(r => r.entity.id === entityId)
    expect(i, `应有 ${entityId} 这一行`).toBeGreaterThanOrEqual(0)

    return i
}

function colOf(heat: Heat, chapterId: string): number {
    return heat.columns.findIndex(c => c.chapter.id === chapterId)
}

function countOf(heat: Heat, entityId: string, chapterId: string): number | null {
    const cell = heatmapCell(heat, rowOf(heat, entityId), colOf(heat, chapterId))

    return cell ? cell.count : null
}

function sceneIdsOf(heat: Heat, entityId: string, chapterId: string): string[] {
    return heatmapCell(heat, rowOf(heat, entityId), colOf(heat, chapterId))?.scenes.map(s => s.id) ?? []
}

// ══════════════════════════════════════════════════════════════
// 统计（纯函数）
// ══════════════════════════════════════════════════════════════

it('主管验收样例：甲 2 / 0 / 空章，乙 0 / 1 / 空章', () => {
    const heat = buildAppearanceHeatmap(BOOK, ALL_SCENES, ALL_CHAPTERS)

    // 行：全部角色，按显示名排序；地点不产生行
    expect(heat.rows.map(r => r.entity.id)).toEqual(['c_jia', 'c_yi'])
    expect(heat.columns.map(c => [c.chapter.id, c.state])).toEqual([
        ['ch1', 'visible'],
        ['ch2', 'visible'],
        ['ch3', 'empty'],
    ])

    expect(countOf(heat, 'c_jia', 'ch1')).toBe(2)
    expect(countOf(heat, 'c_jia', 'ch2')).toBe(0)
    expect(countOf(heat, 'c_jia', 'ch3')).toBeNull()
    expect(countOf(heat, 'c_yi', 'ch1')).toBe(0)
    expect(countOf(heat, 'c_yi', 'ch2')).toBe(1)
    expect(countOf(heat, 'c_yi', 'ch3')).toBeNull()
    expect(sceneIdsOf(heat, 'c_jia', 'ch1')).toEqual(['S1', 'S2'])
    expect(heat.bookHasAppearance).toBe(true)
    expect(heat.hasAppearance).toBe(true)
})

it('只命中 S2 时：甲第一章变成 1，第二章场景全被筛掉、第三章仍是空章', () => {
    const heat = buildAppearanceHeatmap(BOOK, [1], ALL_CHAPTERS)

    expect(countOf(heat, 'c_jia', 'ch1')).toBe(1)
    expect(sceneIdsOf(heat, 'c_jia', 'ch1')).toEqual(['S2'])
    expect(heat.columns.map(c => c.state)).toEqual(['visible', 'filtered', 'empty'])

    // 被筛掉的章与空章都没有可统计的格子
    expect(heatmapCell(heat, 0, 1)).toBeNull()
    expect(heatmapCell(heat, 0, 2)).toBeNull()
    expect(countOf(heat, 'c_yi', 'ch1')).toBe(0)
    expect(heat.visibleSceneCount).toBe(1)
})

it('重复出场：同一角色同一章两个场景计 2；同一场景 appears 里重复 ID 只计 1', () => {
    const two = buildAppearanceHeatmap(BOOK, ALL_SCENES, ALL_CHAPTERS)
    expect(countOf(two, 'c_jia', 'ch1')).toBe(2)

    // 只有 S1：appears 里甲出现两次，仍然只是 1 个场景
    const one = buildAppearanceHeatmap(BOOK, [0], ALL_CHAPTERS)
    expect(countOf(one, 'c_jia', 'ch1')).toBe(1)
    expect(sceneIdsOf(one, 'c_jia', 'ch1')).toEqual(['S1'])
})

it('仅被提及 / 仅为 POV / 仅被间接指代的角色不计入', () => {
    const book = overview({
        chapters: [chapter('ch1')],
        entities: [JIA, YI],
        scenes:   [
            scene({ id: 'M', chapterId: 'ch1', appears: [], mentioned: ['c_yi'] }),
            scene({ id: 'P', chapterId: 'ch1', appears: [], pov: 'c_yi' }),
            scene({ id: 'R', chapterId: 'ch1', appears: [], referenced: ['c_yi'] }),
        ],
    })
    const heat = buildAppearanceHeatmap(book, [0, 1, 2], ['ch1'])

    expect(heat.columns[0]?.state).toBe('visible')
    expect(countOf(heat, 'c_yi', 'ch1')).toBe(0)
    expect(countOf(heat, 'c_jia', 'ch1')).toBe(0)
    expect(heat.hasAppearance).toBe(false)

    // 全书也没有任何角色锚点
    expect(heat.bookHasAppearance).toBe(false)
})

it('非角色实体（地点 / 道具 / 组织）不产生行，也不计入任何格子', () => {
    const sword = entity('i_sword', '青锋', 'item')
    const sect = entity('o_sect', '船会', 'organization')
    const book = overview({
        chapters: [chapter('ch1')],
        entities: [JIA, HOUSE, sword, sect],
        scenes:   [scene({ id: 'A', chapterId: 'ch1', appears: ['l_house', 'i_sword', 'o_sect'] })],
    })
    const heat = buildAppearanceHeatmap(book, [0], ['ch1'])

    expect(heat.rows.map(r => r.entity.id)).toEqual(['c_jia'])
    expect(countOf(heat, 'c_jia', 'ch1')).toBe(0)

    // 这一格有命中场景，所以是 0 而不是无数据
    expect(heat.columns[0]?.state).toBe('visible')
    expect(heat.bookHasAppearance).toBe(false)
})

it('零记录的角色仍保留一行：格子是 0，与空章 / 全被筛掉区分', () => {
    const loner = entity('c_loner', '独行客')
    const book = overview({
        chapters: [chapter('ch1'), chapter('ch2'), chapter('ch3')],
        entities: [JIA, loner],
        scenes:   [
            scene({ id: 'A', chapterId: 'ch1', appears: ['c_jia'] }),
            scene({ id: 'B', chapterId: 'ch2', appears: ['c_jia'] }),
        ],
    })

    // 只命中 A：ch1 可见（0）、ch2 的场景全被筛掉（null）、ch3 空章（null）
    const heat = buildAppearanceHeatmap(book, [0], ['ch1', 'ch2', 'ch3'])
    const row = rowOf(heat, 'c_loner')

    expect(heat.columns.map(c => c.state)).toEqual(['visible', 'filtered', 'empty'])
    expect(heatmapCell(heat, row, 0)).toMatchObject({ count: 0, scenes: [] })
    expect(heatmapCell(heat, row, 1)).toBeNull()
    expect(heatmapCell(heat, row, 2)).toBeNull()
})

it('chapterIds 只给部分章时只显示这些章，顺序跟随阅读序；不存在的 ID 忽略', () => {
    const heat = buildAppearanceHeatmap(BOOK, ALL_SCENES, ['ch3', 'nope', 'ch1'])

    expect(heat.columns.map(c => c.chapter.id)).toEqual(['ch1', 'ch3'])
    expect(heat.columns.map(c => c.no)).toEqual([1, 3])
    expect(countOf(heat, 'c_jia', 'ch1')).toBe(2)
    expect(countOf(heat, 'c_jia', 'ch3')).toBeNull()
})

it('越界 / 非整数的可见下标忽略；重复下标只算一次', () => {
    const heat = buildAppearanceHeatmap(BOOK, [1, 1, 99, -1, 1.5, Number.NaN], ALL_CHAPTERS)

    expect(heat.visibleSceneCount).toBe(1)
    expect(countOf(heat, 'c_jia', 'ch1')).toBe(1)
})

it('同名角色各自成行、互不串数，标签可区分，按 ID / symbol 也查得到', () => {
    const linA = entity('c_lin_a', '林川', 'character', '川A')
    const linB = entity('c_lin_b', '林川', 'character', '川B')
    const book = overview({
        chapters: [chapter('ch1')],
        entities: [linB, linA],
        scenes:   [
            scene({ id: 'A1', chapterId: 'ch1', appears: ['c_lin_a', 'c_lin_a'] }),
            scene({ id: 'B1', chapterId: 'ch1', appears: ['c_lin_b'] }),
            scene({ id: 'B2', chapterId: 'ch1', appears: ['c_lin_b'] }),
        ],
    })
    const heat = buildAppearanceHeatmap(book, [0, 1, 2], ['ch1'])

    // 同名行按 ID 排序，稳定
    expect(heat.rows.map(r => r.entity.id)).toEqual(['c_lin_a', 'c_lin_b'])
    expect(heat.rows.map(r => r.label)).toEqual(['林川（川A）', '林川（川B）'])
    expect(countOf(heat, 'c_lin_a', 'ch1')).toBe(1)
    expect(countOf(heat, 'c_lin_b', 'ch1')).toBe(2)
    expect(sceneIdsOf(heat, 'c_lin_a', 'ch1')).toEqual(['A1'])
    expect(sceneIdsOf(heat, 'c_lin_b', 'ch1')).toEqual(['B1', 'B2'])

    // symbol 相同时退回实体 ID，标签一定可区分
    const twinA = entity('c_twin_a', '阿大', 'character', '大')
    const twinB = entity('c_twin_b', '阿大', 'character', '大')
    const twins = buildAppearanceHeatmap(
        overview({ chapters: [chapter('ch1')], entities: [twinA, twinB], scenes: [] }),
        [],
        ['ch1'],
    )
    expect(twins.rows.map(r => r.label)).toEqual(['阿大（c_twin_a）', '阿大（c_twin_b）'])

    // 查找：名称 / ID / symbol，不区分大小写
    expect(filterHeatmapRows(heat.rows, '').map(i => heat.rows[i]!.label)).toEqual(['林川（川A）', '林川（川B）'])
    expect(filterHeatmapRows(heat.rows, ' 林川 ')).toHaveLength(2)
    expect(filterHeatmapRows(heat.rows, 'C_LIN_B').map(i => heat.rows[i]!.entity.id)).toEqual(['c_lin_b'])
    expect(filterHeatmapRows(heat.rows, '川a').map(i => heat.rows[i]!.entity.id)).toEqual(['c_lin_a'])
    expect(filterHeatmapRows(heat.rows, '不存在')).toEqual([])
})

it('文案：数字格、0 格与两种无数据列用不同的人话说清', () => {
    const heat = buildAppearanceHeatmap(BOOK, [1], ALL_CHAPTERS)
    const jia = heat.rows[rowOf(heat, 'c_jia')]!
    const [ch1, ch2, ch3] = heat.columns

    expect(cellTitle(jia, ch1!, heatmapCell(heat, rowOf(heat, 'c_jia'), 0))).toBe('甲 · 第1章 雨夜 · 确认出场 1 个场景')
    expect(cellTitle(jia, ch2!, null)).toBe('第2章 · 本章场景都被筛掉了')
    expect(cellTitle(jia, ch3!, null)).toBe('第3章 归途 · 空章')
    expect(columnTitle(ch1!)).toBe('第1章 雨夜 · 命中 1 个场景')
    expect(columnTitle(ch2!)).toBe('第2章 · 无匹配：本章场景都被筛掉了')
    expect(columnTitle(ch3!)).toBe('第3章 归途 · 空章：本章还没有场景')

    const all = buildAppearanceHeatmap(BOOK, ALL_SCENES, ALL_CHAPTERS)
    const yiRow = all.rows[rowOf(all, 'c_yi')]!
    const zeroTitle = cellTitle(yiRow, all.columns[0]!, heatmapCell(all, rowOf(all, 'c_yi'), 0))
    expect(zeroTitle).toBe('乙 · 第1章 雨夜 · 没有出场记录')

    // 无数据记号与数字不同；0 格说「没有出场记录」，绝不说成「没出场」
    expect(NO_DATA_MARK).not.toBe('0')
    expect(zeroTitle).not.toContain('没出场')
})

it('没有出场记录的角色在行里显示 0；热度分档只做辅助', () => {
    const book = overview({ chapters: [chapter('ch1')], entities: [JIA], scenes: [] })
    const heat = buildAppearanceHeatmap(book, [], ['ch1'])
    expect(heat.rows).toHaveLength(1)
    expect(heat.columns[0]?.state).toBe('empty')

    expect([0, 1, 2, 3, 4, 6, 7, 99].map(heatLevel)).toEqual([0, 1, 2, 2, 3, 3, 4, 4])
    expect(sceneTitle(S2)).toBe('未命名场景')
    expect(sceneTitle(S1)).toBe('敲门')
})

// ── 大规模冒烟：2000 场景 / 300 章 / 150 角色 ─────────────────
const BIG = { scenes: 2000, chapters: 300, chars: 150, anchors: 4 }

function bigBook() {
    const chapters = Array.from({ length: BIG.chapters }, (_, i) => chapter(`ch_${i}`, `第${i + 1}回`))

    // 名字补零：按显示名排序后行下标 = i，抽查时可以直接按行号找
    const chars = Array.from({ length: BIG.chars }, (_, i) => entity(`c_${i}`, `角色${String(i).padStart(3, '0')}`))

    // 数一数 appears 被读过几次：一趟扫描应与「场景数 × 锚点数」成正比
    let appearsGets = 0
    const scenes = Array.from({ length: BIG.scenes }, (_, i) =>
        scene({
            id:           `s_${i}`,
            chapterId:    `ch_${i % BIG.chapters}`,
            chapterNo:    i % BIG.chapters + 1,
            sceneNo:      Math.floor(i / BIG.chapters) + 1,
            readingIndex: i,
            title:        `场景${i}`,
            appears:      new Proxy(
                [`c_${i % BIG.chars}`, `c_${(i + 1) % BIG.chars}`, `c_${(i + 2) % BIG.chars}`, `c_${i % BIG.chars}`],
                {
                    get(target, key, receiver) {
                        appearsGets++

                        return Reflect.get(target, key, receiver)
                    },
                },
            ),
        }))

    return { ov: overview({ chapters, entities: chars, scenes }), appearsGets: () => appearsGets }
}

it('大规模冒烟：一趟扫描成表，格子 O(1) 取数；窗口化后待渲染格子数有上界', async() => {
    const { ov, appearsGets } = bigBook()
    const all = Array.from({ length: BIG.scenes }, (_, i) => i)
    const chapterIds = Array.from({ length: BIG.chapters }, (_, i) => `ch_${i}`)

    const heat = buildAppearanceHeatmap(ov, all, chapterIds)

    expect(heat.rows).toHaveLength(BIG.chars)
    expect(heat.columns).toHaveLength(BIG.chapters)
    expect(heat.cells).toHaveLength(BIG.chars * BIG.chapters)
    expect(heat.visibleSceneCount).toBe(BIG.scenes)

    // 每个场景的 appears 只被顺序读过一遍（迭代器 + 每个下标的长度与取值），
    // 没有任何格子触发重扫：读次数随「场景数 × 锚点数」增长，而不是 × 格子数
    expect(appearsGets()).toBeLessThanOrEqual(BIG.scenes * (2 * BIG.anchors + 2))

    // 抽查 300 个格子：与逐格暴力统计一致
    let seed = 20261226
    const rand = (n: number) => {
        seed = (seed * 1103515245 + 12345) % 2147483648

        return seed % n
    }
    for (let k = 0; k < 300; k++) {
        const row = rand(BIG.chars)
        const col = rand(BIG.chapters)
        const expected = ov.scenes.filter(s => s.chapterId === `ch_${col}` && s.appears.includes(`c_${row}`)).length
        expect(heatmapCell(heat, row, col)?.count, `角色${row} × 第${col + 1}章`).toBe(expected)
    }

    // 窗口上界：默认视口下渲染的行数、列数都有上界，乘积远小于 45000 个格子
    const maxRows = Math.ceil((HEATMAP_FALLBACK_HEIGHT - HEATMAP_HEADER_H) / HEATMAP_ROW_H) + 1 + 2 * HEATMAP_OVERSCAN
    const maxCols = Math.ceil((HEATMAP_FALLBACK_WIDTH - HEATMAP_LABEL_W) / HEATMAP_COL_W) + 1 + 2 * HEATMAP_OVERSCAN

    const html = await renderHtml({ overview: ov, visibleIndices: all, chapterIds })
    const cellCount = (html.match(/<button[^>]*data-entity-id=/g) ?? []).length
    const rowCount = (html.match(/data-heat-row=/g) ?? []).length
    const headCount = (html.match(/role="columnheader"[^>]*data-chapter-id=|data-chapter-id=[^>]*role="columnheader"/g) ?? []).length

    expect(rowCount).toBeGreaterThan(0)
    expect(rowCount).toBeLessThanOrEqual(maxRows)
    expect(headCount).toBeGreaterThan(0)
    expect(headCount).toBeLessThanOrEqual(maxCols)
    expect(cellCount).toBe(rowCount * headCount)
    expect(cellCount).toBeLessThanOrEqual(maxRows * maxCols)
    expect(cellCount * 20).toBeLessThan(BIG.chars * BIG.chapters)
})

// ══════════════════════════════════════════════════════════════
// SSR：静态结构、定位属性、空态
// ══════════════════════════════════════════════════════════════
async function renderHtml(over: {
    overview?:       TimelineOverviewDto
    visibleIndices?: readonly number[]
    chapterIds?:     readonly string[]
} = {}): Promise<string> {
    const app = createSSRApp(AppearanceHeatmap, {
        overview:       over.overview ?? BOOK,
        visibleIndices: over.visibleIndices ?? ALL_SCENES,
        chapterIds:     over.chapterIds ?? ALL_CHAPTERS,
    })

    // 应用是纯客户端渲染；这里只为让说明气泡（ElPopover）在 SSR 下生成弹层 id 时不告警
    app.provide(ID_INJECTION_KEY, { prefix: 0, current: 0 })

    return renderToString(app)
}

/** 从 SSR 输出里取某个数据格的 button：属性串与去掉标签后的文本 */
function htmlCell(html: string, entityId: string, chapterId: string): { attrs: string; text: string } {
    const m = new RegExp(`<button([^>]*data-entity-id="${entityId}"[^>]*data-chapter-id="${chapterId}"[^>]*)>([\\s\\S]*?)</button>`).exec(html)
    expect(m, `应有 ${entityId} × ${chapterId} 的格子`).not.toBeNull()

    return { attrs: m![1]!, text: m![2]!.replace(/<[^>]+>/g, '').trim() }
}

function attr(attrs: string, name: string): string | undefined {
    return new RegExp(` ${name}="([^"]*)"`).exec(attrs)?.[1]
}

it('SSR 可渲染：根节点、grid、查找框、图例与稳定定位属性齐全', async() => {
    const html = await renderHtml()

    expect(html).toContain('data-view="appearance-heatmap"')
    expect(html).toContain('role="grid"')
    expect(html).toContain('type="search"')
    expect(html).toContain('aria-label="查找角色"')

    // 图例常驻：色阶含义与 0 / — 的边界说清；统计口径（出场锚点、不计入项）收在图例旁的
    // 说明气泡里，收起时不进文档流——只钉气泡入口在
    for (const phrase of [
        '确认出场',
        '0 表示没有出场记录，不代表角色没有出场',
        '空章',
        '无匹配',
        'aria-label="关于出场热度的统计口径"',
    ]) {
        expect(html).toContain(phrase)
    }
    expect(html).not.toContain('出场锚点')

    // 列头带 data-chapter-id；行首带 data-entity-id，文本是显示名
    expect(html).toMatch(/role="columnheader"[^>]*data-chapter-id="ch2"|data-chapter-id="ch2"[^>]*role="columnheader"/)
    expect(html).toMatch(/role="rowheader"[^>]*data-entity-id="c_jia"[^>]*>[\S\s]*?甲[\S\s]*?<\/div>/)
    expect(html).toMatch(/role="rowheader"[^>]*data-entity-id="c_yi"/)

    // 首屏（默认视口）就有数据：甲、乙两行都在
    htmlCell(html, 'c_jia', 'ch1')
    htmlCell(html, 'c_yi', 'ch1')
    htmlCell(html, 'c_jia', 'ch3')
})

it('SSR 格子：文本是数字或无数据记号，title / aria-label 用人话', async() => {
    const html = await renderHtml()

    // 甲 × 第1章：2 个场景
    const jia1 = htmlCell(html, 'c_jia', 'ch1')
    expect(jia1.text).toBe('2')
    expect(attr(jia1.attrs, 'aria-label')).toBe('甲 · 第1章 雨夜 · 确认出场 2 个场景')
    expect(attr(jia1.attrs, 'title')).toBe('甲 · 第1章 雨夜 · 确认出场 2 个场景')
    expect(jia1.attrs).not.toContain('disabled')

    // 乙 × 第1章：0 也必须是文本里的数字；没有记录，不可点
    const yi1 = htmlCell(html, 'c_yi', 'ch1')
    expect(yi1.text).toBe('0')
    expect(attr(yi1.attrs, 'aria-label')).toBe('乙 · 第1章 雨夜 · 没有出场记录')
    expect(yi1.attrs).toContain('disabled')
    expect(attr(yi1.attrs, 'title')).toBe('乙 · 第1章 雨夜 · 没有出场记录')

    // 空章：无数据记号，不可点
    const empty = htmlCell(html, 'c_jia', 'ch3')
    expect(empty.text).toBe(NO_DATA_MARK)
    expect(empty.text).not.toBe('0')
    expect(attr(empty.attrs, 'aria-label')).toBe('第3章 归途 · 空章')
    expect(attr(empty.attrs, 'title')).toBe('第3章 归途 · 空章')
    expect(empty.attrs).toContain('disabled')

    // 0 格与无数据格都不可点（disabled）；有记录的格子可点
    expect((html.match(/<button[^>]*data-entity-id=[^>]*>/g) ?? []).filter(t => t.includes('disabled'))).toHaveLength(4)
    expect((html.match(/<button[^>]*data-entity-id=[^>]*>/g) ?? []).filter(t => !t.includes('disabled'))).toHaveLength(2)

    // 恰好一个 Tab 落点（漫游 tabindex）：窗口里第一个可聚焦的格子
    const tabStops = (html.match(/<button[^>]*data-entity-id=[^>]*>/g) ?? []).filter(t => t.includes('tabindex="0"'))
    expect(tabStops).toHaveLength(1)
    expect(tabStops[0]).toContain('data-chapter-id="ch1"')
})

it('SSR 列状态：被筛掉的章表头写「无匹配」，空章写「空章」，格子都是记号', async() => {
    const html = await renderHtml({ visibleIndices: [1] })

    // 甲 × 第一章变成 1；乙 × 第一章变成 0
    expect(htmlCell(html, 'c_jia', 'ch1').text).toBe('1')
    expect(htmlCell(html, 'c_yi', 'ch1').text).toBe('0')

    // 第二章：场景全被筛掉
    const ch2 = htmlCell(html, 'c_jia', 'ch2')
    expect(ch2.text).toBe(NO_DATA_MARK)
    expect(ch2.attrs).toContain('disabled')
    expect(attr(ch2.attrs, 'aria-label')).toBe('第2章 · 本章场景都被筛掉了')

    // 第三章：空章
    expect(attr(htmlCell(html, 'c_yi', 'ch3').attrs, 'aria-label')).toBe('第3章 归途 · 空章')

    // 列头的短字与完整说明
    expect(html).toMatch(/data-chapter-id="ch2"[^>]*aria-label="第2章 · 无匹配：本章场景都被筛掉了"[^>]*>[\S\s]*?无匹配/)
    expect(html).toMatch(/data-chapter-id="ch3"[^>]*aria-label="第3章 归途 · 空章：本章还没有场景"[^>]*>[\S\s]*?空章/)
    expect(html).toContain('有 1 章的场景都被筛掉了（无匹配）；有 1 章是空章')
})

it('SSR 空态：没有场景 / 没有角色 / 筛选无结果 / 全书无出场锚点 / 筛选所致，逐条区分', async() => {
    const noScenes = await renderHtml({ overview: overview({ chapters: [chapter('ch1')], entities: [JIA], scenes: [] }) })
    expect(noScenes).toContain('这本书还没有场景')
    expect(noScenes).not.toContain('role="grid"')

    const noChars = await renderHtml({ overview: overview({ chapters: [chapter('ch1')], entities: [HOUSE], scenes: [S1] }) })
    expect(noChars).toContain('设定里还没有角色')
    expect(noChars).not.toContain('role="grid"')

    const noMatch = await renderHtml({ visibleIndices: [] })
    expect(noMatch).toContain('没有符合条件的场景')
    expect(noMatch).not.toContain('这本书还没有场景')
    expect(noMatch).not.toContain('role="grid"')

    // 全书没有任何角色出场锚点：说清统计依据，不说角色没出场
    const noAnchors = await renderHtml({
        overview: overview({
            chapters: [chapter('ch1')],
            entities: [JIA, YI],
            scenes:   [
                scene({ id: 'A', chapterId: 'ch1', pov: 'c_jia', mentioned: ['c_yi'] }),
                scene({ id: 'B', chapterId: 'ch1', referenced: ['c_jia'] }),
            ],
        }),
    })
    expect(noAnchors).toContain('这本书还没有任何角色出场锚点')
    expect(noAnchors).toContain('数字来自片段开头的出场锚点（appears）')
    expect(noAnchors).toContain('没标注锚点的场景不计入')
    expect(noAnchors).toContain('不代表角色没出场')
    expect(noAnchors).not.toContain('role="grid"')

    // 全书有锚点、但当前筛选结果里没有（只命中一个没有锚点的场景）：提示是筛选范围所致
    const byFilter = await renderHtml({
        overview: overview({
            chapters: [chapter('ch1'), chapter('ch2')],
            entities: [JIA, YI],
            scenes:   [
                scene({ id: 'A', chapterId: 'ch1', appears: ['c_jia'] }),
                scene({ id: 'B', chapterId: 'ch2', appears: [], pov: 'c_yi' }),
            ],
        }),
        visibleIndices: [1],
    })
    expect(byFilter).toContain('当前筛选结果里没有任何出场记录')
    expect(byFilter).toContain('这是筛选范围所致')
    expect(byFilter).not.toContain('这本书还没有任何角色出场锚点')
})

// ══════════════════════════════════════════════════════════════
// 自定义渲染器：交互
// ══════════════════════════════════════════════════════════════

// Vitest 运行在 Node。用 Vue 渲染器挂真实组件，宿主节点由用例提供：
// 带焦点记录、可改的滚动位置、可模拟的视口尺寸与极简选择器
let focused: ElementNode | null = null

function setFocused(node: ElementNode): void {
    focused = node
}

let fakeClientWidth = 0
let fakeClientHeight = 0

function matches(node: ElementNode, selector: string): boolean {
    const attr = /^\[([\w-]+)="([^"]*)"]$/.exec(selector)
    if (attr) return String(node.props[attr[1]!]) === attr[2]

    return selector.startsWith('.') && String(node.props.class ?? '').split(/\s+/)
        .includes(selector.slice(1))
}

function descendants(node: ElementNode): ElementNode[] {
    const out: ElementNode[] = []
    for (const child of node.children) {
        out.push(child)
        out.push(...descendants(child))
    }

    return out
}

class ElementNode extends EventTarget {
    children: ElementNode[] = []
    parent:   ElementNode | null = null
    props:    Record<string, unknown> = {}
    value = ''
    scrollTop = 0
    scrollLeft = 0

    constructor(public tag: string, public text = '') {
        super()
    }

    get clientWidth(): number {
        return fakeClientWidth
    }

    get clientHeight(): number {
        return fakeClientHeight
    }

    get content(): string {
        return this.text + this.children.map(n => n.content).join('')
    }

    querySelectorAll(selector: string): ElementNode[] {
        return descendants(this).filter(n => matches(n, selector))
    }

    contains(node: ElementNode | null): boolean {
        for (let n = node; n; n = n.parent) {
            if (n === this) return true
        }

        return false
    }

    focus(): void {
        setFocused(this)
    }

    getBoundingClientRect() {
        return { left: 100, top: 100, right: 164, bottom: 130, width: 64, height: 30, x: 100, y: 100 }
    }
}

function insertNode(node: ElementNode, parent: ElementNode, anchor: ElementNode | null): void {
    node.parent = parent
    const nodes = parent.children
    nodes.splice(anchor ? nodes.indexOf(anchor) : nodes.length, 0, node)
}

const renderer = createRenderer<ElementNode, ElementNode>({
    createElement: tag => new ElementNode(tag),
    createText:    text => new ElementNode('#text', text),
    createComment: () => new ElementNode('#comment'),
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

    // 说明气泡（ElPopover）teleport 到 body：给个空的宿主节点当落点，免得 Vue 告警找不到
    querySelector: () => new ElementNode('body'),

    // 模板里成片的静态节点会被编译器整体提升成一段 HTML 串：这里不解析标签，
    // 只留下文字，断言文本时看到的仍是渲染出来的字
    insertStaticContent(content, parent, anchor) {
        const node = new ElementNode('#static', content.replace(/<[^>]+>/g, ''))
        insertNode(node, parent, anchor)

        return [node, node]
    },
})

const hasClass = (node: ElementNode, cls: string) => String(node.props.class ?? '').split(/\s+/)
    .includes(cls)

function dataCells(root: ElementNode): ElementNode[] {
    return descendants(root).filter(n => n.tag === 'button' && 'data-entity-id' in n.props && 'data-chapter-id' in n.props)
}

function dataCell(root: ElementNode, entityId: string, chapterId: string): ElementNode {
    const node = dataCells(root).find(n => n.props['data-entity-id'] === entityId && n.props['data-chapter-id'] === chapterId)
    expect(node, `应有格子 ${entityId} × ${chapterId}`).toBeDefined()

    return node!
}

const rowLabels = (root: ElementNode) => descendants(root).filter(n => n.props.role === 'rowheader')
const headCells = (root: ElementNode) => descendants(root).filter(n => n.props.role === 'columnheader' && 'data-chapter-id' in n.props)
const dataRows = (root: ElementNode) => descendants(root).filter(n => 'data-heat-row' in n.props)
const dialogOf = (root: ElementNode) => descendants(root).find(n => n.props.role === 'dialog')
const optionsOf = (dialog: ElementNode) => descendants(dialog).filter(n => n.tag === 'button' && 'data-scene-id' in n.props)
const searchInput = (root: ElementNode) => descendants(root).find(n => n.tag === 'input')!
const scrollerOf = (root: ElementNode) => descendants(root).find(n => n.props.role === 'grid')!

function fakeEvent(extra: Record<string, unknown> = {}) {
    return { preventDefault: vi.fn(), stopPropagation: vi.fn(), currentTarget: null, target: null, ...extra }
}

/** 取节点上的事件处理器：自定义渲染器把 @click / @keydown 等处理器存在 props 里 */
function handler(node: ElementNode, name: string): (e?: unknown) => void {
    const fn = node.props[name]
    expect(fn, `${node.tag} 上应有 ${name} 处理器`).toBeTypeOf('function')

    return fn as (e?: unknown) => void
}

interface State {
    overview:       TimelineOverviewDto
    visibleIndices: number[]
    chapterIds:     string[]
}

async function mount(init: {
    overview?:       TimelineOverviewDto
    visibleIndices?: number[]
    chapterIds?:     string[]
    viewport?:       { width: number; height: number }
} = {}): Promise<{ root: ElementNode; state: Ref<State>; entered: string[] }> {
    fakeClientWidth = init.viewport?.width ?? 1000
    fakeClientHeight = init.viewport?.height ?? 600
    focused = null
    const state = ref<State>({
        overview:       init.overview ?? BOOK,
        visibleIndices: init.visibleIndices ?? ALL_SCENES,
        chapterIds:     init.chapterIds ?? ALL_CHAPTERS,
    })
    const entered: string[] = []
    const root = new ElementNode('root')
    const app = renderer.createApp({
        setup: () => () => h(AppearanceHeatmap, {
            overview:       state.value.overview,
            visibleIndices: state.value.visibleIndices,
            chapterIds:     state.value.chapterIds,
            onEnter:        (id: string) => {
                entered.push(id)
            },
        }),
    })
    app.provide(ID_INJECTION_KEY, { prefix: 0, current: 0 })
    app.mount(root)
    onTestFinished(() => app.unmount())
    await settle()

    return { root, state, entered }
}

async function settle(): Promise<void> {
    await nextTick()
    await nextTick()
}

/** 触发按键；返回组件有没有 preventDefault（漫游键应拦截，Enter / 空格不拦截） */
async function keydown(node: ElementNode, key: string): Promise<boolean> {
    const e = fakeEvent({ key })
    handler(node, 'onKeydown')(e)
    await settle()

    return e.preventDefault.mock.calls.length > 0
}

async function clickCell(root: ElementNode, entityId: string, chapterId: string): Promise<ElementNode> {
    const cell = dataCell(root, entityId, chapterId)
    handler(cell, 'onClick')(fakeEvent({ currentTarget: cell }))
    await settle()

    return cell
}

async function typeQuery(root: ElementNode, text: string): Promise<void> {
    const input = searchInput(root)
    input.value = text
    handler(input, 'onInput')({ target: input })
    await settle()
}

it('主管验收样例（交互）：点击甲 × 第一章列出 S1、S2，选定哪个就只发哪个 ID', async() => {
    const { root, entered } = await mount()

    // 没选定时不发事件
    expect(entered).toEqual([])
    const cell = await clickCell(root, 'c_jia', 'ch1')
    expect(entered).toEqual([])

    // 弹层带着格子坐标；两项按阅读序，文本含场景标题
    const dialog = dialogOf(root)!
    expect(dialog.props['data-cell-entity']).toBe('c_jia')
    expect(dialog.props['data-cell-chapter']).toBe('ch1')
    const options = optionsOf(dialog)
    expect(options.map(o => o.props['data-scene-id'])).toEqual(['S1', 'S2'])
    expect(options[0]!.content).toContain('敲门')
    expect(options[0]!.content).toContain('第1章 · 第1场')
    expect(options[1]!.content).toContain('未命名场景')
    expect(options[1]!.content).toContain('第1章 · 第2场')
    expect(options[0]!.props.tabindex).toBe(0)
    expect(options[1]!.props.tabindex).toBe(-1)

    // 打开后焦点进入列表第一项
    expect(focused).toBe(options[0])

    // 选 S2：只发一次 enter('S2')，弹层收起
    handler(options[1]!, 'onClick')(fakeEvent())
    await settle()
    expect(entered).toEqual(['S2'])
    expect(dialogOf(root)).toBeUndefined()

    // 旧按钮上残留的处理器再触发也不会重发
    handler(options[1]!, 'onClick')(fakeEvent())
    await settle()
    expect(entered).toEqual(['S2'])

    // 再开一次选 S1
    await clickCell(root, 'c_jia', 'ch1')
    const again = optionsOf(dialogOf(root)!)
    handler(again[0]!, 'onClick')(fakeEvent())
    await settle()
    expect(entered).toEqual(['S2', 'S1'])
    expect(cell.props.tabindex).toBe(0)
})

it('只有一个命中场景时也走列表：选定唯一的一项才发事件', async() => {
    const { root, entered } = await mount({ visibleIndices: [2] })

    // 乙 × 第二章只有一个命中（S3），第一 / 第三章都是无数据
    expect(dataCell(root, 'c_yi', 'ch2').props.disabled).toBe(false)
    expect(dataCell(root, 'c_yi', 'ch1').props.disabled).toBe(true)
    await clickCell(root, 'c_yi', 'ch2')
    const options = optionsOf(dialogOf(root)!)
    expect(options).toHaveLength(1)
    expect(options[0]!.props['data-scene-id']).toBe('S3')
    expect(options[0]!.content).toContain('重逢')
    expect(entered).toEqual([])
    handler(options[0]!, 'onClick')(fakeEvent())
    await settle()
    expect(entered).toEqual(['S3'])
})

it('0 与无数据格是 disabled：点不开弹层、不发事件', async() => {
    const { root, entered } = await mount()
    const zero = dataCell(root, 'c_yi', 'ch1')
    const dash = dataCell(root, 'c_jia', 'ch3')

    expect(zero.props.disabled).toBe(true)
    expect(zero.content).toBe('0')
    expect(zero.props.tabindex).toBe(-1)
    expect(dash.props.disabled).toBe(true)
    expect(dash.content).toBe(NO_DATA_MARK)
    expect(dash.props.tabindex).toBe(-1)

    // 即使事件硬触发，也不开弹层、不发事件
    handler(zero, 'onClick')(fakeEvent({ currentTarget: zero }))
    handler(dash, 'onClick')(fakeEvent({ currentTarget: dash }))
    await settle()
    expect(dialogOf(root)).toBeUndefined()
    expect(entered).toEqual([])
})

it('Esc 关闭弹层并把焦点还给原格子；列表内 ↑↓ / Home / End 移动高亮', async() => {
    const { root, entered } = await mount()
    const cell = await clickCell(root, 'c_jia', 'ch1')
    const dialog = dialogOf(root)!

    // ↓ 移到第二项（S2），高亮与 tabindex 跟着走
    await keydown(dialog, 'ArrowDown')
    expect(optionsOf(dialog)[0]!.props.tabindex).toBe(-1)
    expect(optionsOf(dialog)[1]!.props.tabindex).toBe(0)
    expect(optionsOf(dialog)[1]!.props['aria-selected']).toBe(true)
    expect(focused).toBe(optionsOf(dialog)[1])

    // ↓ 到底后回到第一项
    await keydown(dialog, 'ArrowDown')
    expect(optionsOf(dialog)[0]!.props.tabindex).toBe(0)
    expect(focused).toBe(optionsOf(dialog)[0])

    // Home 回第一项、End 到最后一项
    await keydown(dialog, 'End')
    expect(optionsOf(dialog)[1]!.props.tabindex).toBe(0)
    await keydown(dialog, 'Home')
    expect(optionsOf(dialog)[0]!.props.tabindex).toBe(0)

    // Esc：关闭，焦点回到原格子，不发事件
    await keydown(dialog, 'ArrowDown')
    await keydown(dialog, 'Escape')
    expect(dialogOf(root)).toBeUndefined()
    expect(focused).toBe(cell)
    expect(entered).toEqual([])

    // 关闭按钮同样只关闭、不发事件
    await clickCell(root, 'c_jia', 'ch1')
    const close = descendants(dialogOf(root)!).find(n => n.props['aria-label'] === '关闭')!
    handler(close, 'onClick')(fakeEvent())
    await settle()
    expect(dialogOf(root)).toBeUndefined()
    expect(focused).toBe(cell)
    expect(entered).toEqual([])
})

it('弹层点外部收起，点弹层内部不收起；收起后不再监听', async() => {
    const listeners = new Map<string, Set<(e: Event) => void>>()
    vi.stubGlobal('document', {
        addEventListener:    (type: string, fn: (e: Event) => void) => {
            if (!listeners.has(type)) listeners.set(type, new Set())
            listeners.get(type)!.add(fn)
        },
        removeEventListener: (type: string, fn: (e: Event) => void) => {
            listeners.get(type)?.delete(fn)
        },
    })
    onTestFinished(() => {
        vi.unstubAllGlobals()
    })

    const { root, entered } = await mount()
    expect(listeners.get('pointerdown')).toBeUndefined()
    await clickCell(root, 'c_jia', 'ch1')
    expect(listeners.get('pointerdown')?.size).toBe(1)

    const outside = [...listeners.get('pointerdown')!]
    const dialog = dialogOf(root)!

    // 点弹层内部：不收起
    for (const fn of outside) fn({ target: optionsOf(dialog)[0] } as unknown as Event)
    await settle()
    expect(dialogOf(root)).toBeDefined()

    // 点弹层外部：收起，不发事件，监听撤掉
    for (const fn of outside) fn({ target: dataCell(root, 'c_yi', 'ch2') } as unknown as Event)
    await settle()
    expect(dialogOf(root)).toBeUndefined()
    expect(entered).toEqual([])
    expect(listeners.get('pointerdown')?.size).toBe(0)
})

it('overview 引用变化：弹层关闭、键盘焦点清掉（不残留旧场景目标），查找词保留', async() => {
    const { root, state, entered } = await mount()
    await typeQuery(root, '甲')
    await clickCell(root, 'c_jia', 'ch1')
    expect(dialogOf(root)).toBeDefined()

    // 索引更新：新的 overview 对象
    state.value = { ...state.value, overview: { ...BOOK, scenes: [{ ...S1, appears: [] }, S2, S3] } }
    await settle()

    expect(dialogOf(root)).toBeUndefined()
    expect(searchInput(root).props.value).toBe('甲')
    expect(rowLabels(root).map(n => n.content)).toEqual(['甲'])
    expect(entered).toEqual([])

    // 新数据里 S1 没有甲了：甲 × 第一章只剩 S2
    await clickCell(root, 'c_jia', 'ch1')
    expect(optionsOf(dialogOf(root)!).map(o => o.props['data-scene-id'])).toEqual(['S2'])
})

it('筛选变化把弹层所在的格子筛成 0：弹层收起', async() => {
    const { root, state, entered } = await mount()
    await clickCell(root, 'c_jia', 'ch1')
    expect(dialogOf(root)).toBeDefined()

    state.value = { ...state.value, visibleIndices: [2] }
    await settle()
    expect(dialogOf(root)).toBeUndefined()
    expect(dataCell(root, 'c_jia', 'ch1').content).toBe(NO_DATA_MARK)
    expect(entered).toEqual([])
})

it('角色查找：按名称 / ID / symbol 过滤行；无匹配时说明', async() => {
    const { root } = await mount()
    expect(rowLabels(root).map(n => n.content)).toEqual(['甲', '乙'])

    await typeQuery(root, '乙')
    expect(rowLabels(root).map(n => n.content)).toEqual(['乙'])
    expect(root.content).toContain('角色 1 / 2')
    expect(dataCells(root).map(n => n.props['data-entity-id'])).toEqual(['c_yi', 'c_yi', 'c_yi'])

    // ID 不区分大小写
    await typeQuery(root, ' C_JIA ')
    expect(rowLabels(root).map(n => n.content)).toEqual(['甲'])

    await typeQuery(root, '不存在的人')
    expect(rowLabels(root)).toHaveLength(0)
    expect(root.content).toContain('没有找到名称、ID 或符号包含「不存在的人」的角色')
    expect(dialogOf(root)).toBeUndefined()

    // 「清空」按钮回到全部行
    const clear = descendants(root).find(n => n.tag === 'button' && n.content.includes('清空'))!
    handler(clear, 'onClick')(fakeEvent())
    await settle()
    expect(rowLabels(root).map(n => n.content)).toEqual(['甲', '乙'])
    expect(root.content).not.toContain('清空')
})

// 键盘漫游夹具（行按显示名的中文排序：甲 jiǎ < 戊 wù < 乙 yǐ）：
//        n1  n2  n3  n4  n5
//   甲    1   0   1   0   0
//   乙    0   1   1   0   0
//   戊    1   0   0   0   1
const WU = entity('c_wu', '戊')
const NAV_BOOK = overview({
    chapters: [chapter('n1'), chapter('n2'), chapter('n3'), chapter('n4'), chapter('n5')],
    entities: [YI, WU, JIA],
    scenes:   [
        scene({ id: 'A1', chapterId: 'n1', appears: ['c_jia'] }),
        scene({ id: 'A3', chapterId: 'n3', appears: ['c_jia'] }),
        scene({ id: 'B2', chapterId: 'n2', appears: ['c_yi'] }),
        scene({ id: 'B3', chapterId: 'n3', appears: ['c_yi'] }),
        scene({ id: 'C1', chapterId: 'n1', appears: ['c_wu'] }),
        scene({ id: 'C5', chapterId: 'n5', appears: ['c_wu'] }),
    ],
})
const NAV = {
    overview:       NAV_BOOK,
    visibleIndices: [0, 1, 2, 3, 4, 5],
    chapterIds:     ['n1', 'n2', 'n3', 'n4', 'n5'],
}

it('键盘漫游：方向键跳过不可聚焦的格子，Home / End 到本行首尾；全表只有一个 Tab 落点', async() => {
    const { root } = await mount(NAV)

    // 初始落点：窗口里第一个可聚焦的格子
    const first = dataCell(root, 'c_jia', 'n1')
    expect(first.props.tabindex).toBe(0)
    expect(dataCells(root).filter(n => n.props.tabindex === 0)).toHaveLength(1)

    // → 跳过 0 格（n2）到甲 × n3
    await keydown(first, 'ArrowRight')
    const a3 = dataCell(root, 'c_jia', 'n3')
    expect(focused).toBe(a3)
    expect(a3.props.tabindex).toBe(0)
    expect(first.props.tabindex).toBe(-1)

    // 再 → ：后面没有可聚焦的格，焦点不动
    await keydown(a3, 'ArrowRight')
    expect(focused).toBe(a3)

    // ↓ 到乙 × n3，← 到乙 × n2；↑ 上方是 0 格，焦点不动
    await keydown(a3, 'ArrowDown')
    expect(focused).toBe(dataCell(root, 'c_yi', 'n3'))
    await keydown(dataCell(root, 'c_yi', 'n3'), 'ArrowLeft')
    const b2 = dataCell(root, 'c_yi', 'n2')
    expect(focused).toBe(b2)
    await keydown(b2, 'ArrowUp')
    expect(focused).toBe(b2)

    // End / Home：本行最后一个 / 第一个可聚焦列
    await keydown(b2, 'End')
    expect(focused).toBe(dataCell(root, 'c_yi', 'n3'))
    await keydown(dataCell(root, 'c_yi', 'n3'), 'Home')
    expect(focused).toBe(b2)

    // Enter / 空格不是漫游键：不被拦截（交给 button 原生的 click）
    const e = fakeEvent({ key: 'Enter' })
    handler(b2, 'onKeydown')(e)
    expect(e.preventDefault).not.toHaveBeenCalled()
    expect(focused).toBe(b2)

    // 始终只有一个 Tab 落点
    expect(dataCells(root).filter(n => n.props.tabindex === 0)).toHaveLength(1)
})

it('键盘漫游到窗口外：先把目标滚进窗口，渲染后再聚焦，不落空', async() => {

    // 60 个角色：c_i 只在 w_(i mod 40) 出场；另外 c_40 在每一章都出场（本行首尾可测）。
    // 行按显示名排序（补零），行下标 = i。视口 640×300：一屏 8 行多，窗口里 13 行
    const chars = Array.from({ length: 60 }, (_, i) => entity(`c_${i}`, `角色${String(i).padStart(2, '0')}`))
    const nav = overview({
        chapters: Array.from({ length: 40 }, (_, i) => chapter(`w${i}`)),
        entities: chars,
        scenes:   [
            ...chars.map((c, i) => scene({ id: `n_${i}`, chapterId: `w${i % 40}`, appears: [c.id] })),
            ...Array.from({ length: 40 }, (_, j) => scene({ id: `m_${j}`, chapterId: `w${j}`, appears: ['c_40'] })),
        ],
    })
    const { root } = await mount({
        overview:       nav,
        visibleIndices: Array.from({ length: 100 }, (_, i) => i),
        chapterIds:     Array.from({ length: 40 }, (_, i) => `w${i}`),
        viewport:       { width: 640, height: 300 },
    })
    const scroller = scrollerOf(root)

    // 总尺寸 = 全书篇幅：40 章全算进宽度，60 行全算进高度
    const canvas = scroller.children[0]!
    expect(canvas.props.style).toMatchObject({
        minWidth: `${HEATMAP_LABEL_W + 40 * HEATMAP_COL_W}px`,
        height:   `${HEATMAP_HEADER_H + 60 * HEATMAP_ROW_H}px`,
    })

    // 初始窗口：前若干行、前若干列
    const maxRows = Math.ceil((300 - HEATMAP_HEADER_H) / HEATMAP_ROW_H) + 1 + 2 * HEATMAP_OVERSCAN
    const maxCols = Math.ceil((640 - HEATMAP_LABEL_W) / HEATMAP_COL_W) + 1 + 2 * HEATMAP_OVERSCAN
    expect(dataRows(root).length).toBeGreaterThan(8)
    expect(dataRows(root).length).toBeLessThanOrEqual(maxRows)
    expect(headCells(root).length).toBeLessThanOrEqual(maxCols)
    expect(headCells(root)[0]!.props['data-chapter-id']).toBe('w0')

    // 表头格与数据格共用同一个起点
    const headOffset = descendants(root).find(n => hasClass(n, 'hm-head-cells'))!.props.style
    for (const row of dataRows(root)) {
        expect(descendants(row).find(n => hasClass(n, 'hm-cells'))!.props.style).toEqual(headOffset)
    }

    // ↓：c_0 × w0 → 同一列往下第一个有记录的格子是 c_40 × w0（第 40 行，在窗口外）
    const start = dataCell(root, 'c_0', 'w0')
    expect(start.props.tabindex).toBe(0)
    await keydown(start, 'ArrowDown')

    // 先滚动：第 40 行的底边贴到视口底
    expect(scroller.scrollTop).toBe(40 * HEATMAP_ROW_H + HEATMAP_ROW_H - 300)

    // 渲染后再聚焦：目标格已经在窗口里，焦点落在它上面，且它是唯一的 Tab 落点
    // （起点那一行已经滚出窗口、不再渲染）
    const far = dataCell(root, 'c_40', 'w0')
    expect(focused).toBe(far)
    expect(dataCells(root).filter(n => n.props.tabindex === 0)).toEqual([far])
    expect(dataCells(root).some(n => n.props['data-entity-id'] === 'c_0')).toBe(false)
    expect(Number(dataRows(root)[0]!.props['data-heat-row'])).toBeGreaterThan(0)
    expect(dataRows(root).length).toBeLessThanOrEqual(maxRows)

    // End：本行最后一列（w39）在窗口外 → 横向滚过去，渲染后再聚焦
    await keydown(far, 'End')
    const last = dataCell(root, 'c_40', 'w39')
    expect(focused).toBe(last)
    expect(scroller.scrollLeft).toBe(HEATMAP_LABEL_W + 40 * HEATMAP_COL_W - 640)
    expect(headCells(root).at(-1)!.props['data-chapter-id']).toBe('w39')
    expect(headCells(root)[0]!.props['data-chapter-id']).toBe('w26')
    expect(headCells(root).length).toBeLessThanOrEqual(maxCols)
    expect(dataCells(root).length).toBe(dataRows(root).length * headCells(root).length)

    // Home：回到第一列，横向滚回最左；焦点在同一行的第一列上
    await keydown(last, 'Home')
    expect(focused).toBe(dataCell(root, 'c_40', 'w0'))
    expect(scroller.scrollLeft).toBe(0)
    expect(headCells(root)[0]!.props['data-chapter-id']).toBe('w0')
})

it('表格边缘与越界目标（分步断言）：焦点原地不动、不丢 Tab 落点、落点被滚出窗口也不落空', async() => {

    // ── 右下角：往右、往下都没有可聚焦的格子 ──
    const nav = await mount(NAV)
    const navStops = () => dataCells(nav.root).filter(n => n.props.tabindex === 0)

    // 先用组件自己的漫游走到右下角：甲 × n1 → ↓（乙 × n1 是 0，跳到戊 × n1）→ End（戊 × n5）
    expect(navStops()).toEqual([dataCell(nav.root, 'c_jia', 'n1')])
    await keydown(navStops()[0]!, 'ArrowDown')
    expect(focused).toBe(dataCell(nav.root, 'c_wu', 'n1'))
    await keydown(focused!, 'End')
    const corner = dataCell(nav.root, 'c_wu', 'n5')
    expect(focused).toBe(corner)
    expect(navStops()).toEqual([corner])

    // 边缘按键：焦点原地不动，Tab 落点不丢
    for (const key of ['ArrowRight', 'ArrowDown', 'End'] as const) {
        await keydown(corner, key)
        expect(focused, key).toBe(corner)
        expect(navStops(), key).toEqual([corner])
    }

    // Home：本行第一个可聚焦列
    await keydown(corner, 'Home')
    const home = dataCell(nav.root, 'c_wu', 'n1')
    expect(focused).toBe(home)
    expect(navStops()).toEqual([home])

    // ── 长表：40 行 × 6 章，c_i 只在 t_(i mod 6) 出场；视口 640×300，窗口里 13 行 ──
    const chars = Array.from({ length: 40 }, (_, i) => entity(`c_${i}`, `角色${String(i).padStart(2, '0')}`))
    const tall = overview({
        chapters: Array.from({ length: 6 }, (_, i) => chapter(`t${i}`)),
        entities: chars,
        scenes:   chars.map((c, i) => scene({ id: `t_${i}`, chapterId: `t${i % 6}`, appears: [c.id] })),
    })
    const { root } = await mount({
        overview:       tall,
        visibleIndices: Array.from({ length: 40 }, (_, i) => i),
        chapterIds:     Array.from({ length: 6 }, (_, i) => `t${i}`),
        viewport:       { width: 640, height: 300 },
    })
    const scroller = scrollerOf(root)
    const stops = () => dataCells(root).filter(n => n.props.tabindex === 0)

    // 初始落点：窗口里第一个可聚焦的格子
    expect(stops()).toEqual([dataCell(root, 'c_0', 't0')])

    // ↓：同一列往下到第 6 行
    await keydown(stops()[0]!, 'ArrowDown')
    expect(focused).toBe(dataCell(root, 'c_6', 't0'))
    expect(stops()).toHaveLength(1)

    // 用户把表滚远：记住的落点（第 6 行）不在窗口里 → 落到窗口里第一个可聚焦的格子
    scroller.scrollTop = 900
    handler(scroller, 'onScrollPassive')()
    await settle()
    expect(stops()).toEqual([dataCell(root, 'c_27', 't3')])

    // 从新的落点继续 ↓：第 33 行、第 39 行；到底后焦点原地不动、不滚动
    await keydown(stops()[0]!, 'ArrowDown')
    expect(focused).toBe(dataCell(root, 'c_33', 't3'))
    await keydown(dataCell(root, 'c_33', 't3'), 'ArrowDown')
    const last = dataCell(root, 'c_39', 't3')
    expect(focused).toBe(last)
    for (const key of ['ArrowDown', 'End', 'Home'] as const) {
        await keydown(last, key)
        expect(focused, key).toBe(last)
        expect(scroller.scrollTop, key).toBe(900)
    }
    expect(stops()).toEqual([last])

    // 落点所在行被查找藏起来：落点改到查找结果里第一个可聚焦的格子，滚动位置夹回顶部
    await typeQuery(root, '角色12')
    expect(stops()).toEqual([dataCell(root, 'c_12', 't0')])
    expect(scroller.scrollTop).toBe(0)

    // 查找无结果：没有格子、没有落点，给出说明
    await typeQuery(root, '查无此人')
    expect(rowLabels(root)).toHaveLength(0)
    expect(stops()).toHaveLength(0)
    expect(root.content).toContain('没有找到名称、ID 或符号包含「查无此人」的角色')

    // 清空查找：回到窗口里第一个可聚焦的格子
    await typeQuery(root, '')
    expect(stops()).toEqual([dataCell(root, 'c_0', 't0')])
})

it('窗口随纵向与横向滚动更新；表格滚动时弹层收起', async() => {

    // 40 个角色：c_i 在 x_(i mod 30) 与 x0 各有一个场景；补零让行下标 = i
    const chars = Array.from({ length: 40 }, (_, i) => entity(`c_${i}`, `角色${String(i).padStart(2, '0')}`))
    const book = overview({
        chapters: Array.from({ length: 30 }, (_, i) => chapter(`x${i}`)),
        entities: chars,
        scenes:   chars.flatMap((c, i) => [
            scene({ id: `a_${i}`, chapterId: `x${i % 30}`, appears: [c.id] }),
            scene({ id: `b_${i}`, chapterId: 'x0', appears: [c.id] }),
        ]),
    })
    const { root } = await mount({
        overview:       book,
        visibleIndices: Array.from({ length: 80 }, (_, i) => i),
        chapterIds:     Array.from({ length: 30 }, (_, i) => `x${i}`),
        viewport:       { width: 640, height: 300 },
    })
    const scroller = scrollerOf(root)
    const maxRows = Math.ceil((300 - HEATMAP_HEADER_H) / HEATMAP_ROW_H) + 1 + 2 * HEATMAP_OVERSCAN
    const maxCols = Math.ceil((640 - HEATMAP_LABEL_W) / HEATMAP_COL_W) + 1 + 2 * HEATMAP_OVERSCAN

    expect(dataRows(root).length).toBeLessThanOrEqual(maxRows)
    expect(dataCells(root).length).toBe(dataRows(root).length * headCells(root).length)

    // 纵向滚到第 30 行附近
    const top = 30 * HEATMAP_ROW_H - HEATMAP_HEADER_H
    scroller.scrollTop = top
    handler(scroller, 'onScrollPassive')()
    await settle()
    const rows = dataRows(root).map(n => Number(n.props['data-heat-row']))
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.length).toBeLessThanOrEqual(maxRows)
    expect(Math.min(...rows)).toBeLessThanOrEqual(30)
    expect(Math.max(...rows)).toBeGreaterThanOrEqual(30)
    expect(dataCells(root).length).toBeLessThanOrEqual(maxRows * maxCols)

    // 横向滚到最右
    const left = HEATMAP_LABEL_W + 30 * HEATMAP_COL_W - 640
    scroller.scrollLeft = left
    handler(scroller, 'onScrollPassive')()
    await settle()
    expect(headCells(root).at(-1)!.props['data-chapter-id']).toBe('x29')
    expect(headCells(root).length).toBeLessThanOrEqual(maxCols)

    // 每行渲染的格子数 = 表头列数（窗口外的不渲染），且总宽不变
    expect(dataCells(root).length).toBe(dataRows(root).length * headCells(root).length)
    expect(scroller.children[0]!.props.style).toMatchObject({ minWidth: `${HEATMAP_LABEL_W + 30 * HEATMAP_COL_W}px` })

    // 表格滚动时，已打开的弹层收起（x29 列里有记录的是 c_29）
    await clickCell(root, 'c_29', 'x29')
    expect(dialogOf(root)).toBeDefined()
    scroller.scrollTop = 0
    handler(scroller, 'onScrollPassive')()
    await settle()
    expect(dialogOf(root)).toBeUndefined()
    expect(Math.min(...dataRows(root).map(n => Number(n.props['data-heat-row'])))).toBe(0)
})

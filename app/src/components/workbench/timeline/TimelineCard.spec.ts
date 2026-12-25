// 时间线卡片 — SSR 渲染单测（沿用 DiagnosticsPanel.spec 的做法）
//
// 验证渲染边界：无数据字段不渲染、出场 / 提及 / 地点标签区分、
// 未设置 / 无法定位时间的文案、正在编辑标记、各时间步的图标 + 文字、
// 问题 chip 级别词、不可忽略的问题没有忽略入口。交互全在 store / 视图层。
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: bridge.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: bridge.listen }))
vi.mock('element-plus', () => ({
    ElMessage:    { error: vi.fn(), warning: vi.fn(), success: vi.fn(), info: vi.fn() },
    ElMessageBox: { prompt: vi.fn(), confirm: vi.fn() },
}))
vi.mock('@/stores/ui', () => ({ useUiStore: () => ({ timelineOpen: false, lastScene: {}, rememberProject: vi.fn(), rememberScene: vi.fn() }) }))

import TimelineCard from './TimelineCard.vue'
import type { DiagDto, SceneTimeInfoDto, TimeStepDto, TimelineSceneDto } from '@/api/backend'

const NAMES: Record<string, string> = {
    c_lin:   '林川',
    c_shen:  '沈青',
    c_ghost: '鬼影',
    l_jiang: '江南',
    o_hall:  '船会',
}
const KINDS: Record<string, string> = {
    c_lin:   'character',
    c_shen:  'character',
    c_ghost: 'character',
    l_jiang: 'location',
    o_hall:  'organization',
}

function time(over: Partial<SceneTimeInfoDto> = {}): SceneTimeInfoDto {
    return {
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
        ...over,
    }
}

function scene(over: Partial<TimelineSceneDto> = {}): TimelineSceneDto {
    return {
        id:            'sc_01',
        chapterId:     'ch_01',
        chapterNo:     1,
        sceneNo:       1,
        readingIndex:  0,
        title:         null,
        summary:       null,
        pov:           null,
        mood:          null,
        function:      null,
        fragmentCount: 0,
        firstFragment: null,
        flashback:     false,
        time:          time(),
        appears:       [],
        mentioned:     [],
        referenced:    [],
        ...over,
    }
}

function step(over: Partial<TimeStepDto> = {}): TimeStepDto {
    return {
        kind:      'forward',
        prev:      'sc_00',
        days:      10,
        exact:     true,
        large:     false,
        narrative: false,
        precision: null,
        ...over,
    }
}

function diag(over: Partial<DiagDto> = {}): DiagDto {
    return {
        severity:      'warning',
        code:          'time_anchor_mismatch',
        message:       '场景时间锚不一致',
        rule:          null,
        entity:        null,
        fragment:      null,
        source:        'compiler:time_checks',
        structure:     null,
        assertion:     null,
        ignorable:     true,
        ignoreBlocker: null,
        scenes:        ['sc_01'],
        timeRelated:   true,
        ...over,
    }
}

async function html(over: {
    scene?:    Partial<TimelineSceneDto>
    step?:     TimeStepDto | null
    issues?:   DiagDto[]
    expanded?: boolean
    editing?:  boolean
    selected?: boolean
} = {}) {
    setActivePinia(createPinia())

    return renderToString(createSSRApp(TimelineCard, {
        scene:         scene(over.scene),
        step:          over.step ?? null,
        chapterTitle:  '第一章',
        chapterNo:     1,
        issues:        over.issues ?? [],
        expanded:      over.expanded ?? false,
        editing:       over.editing ?? false,
        selected:      over.selected ?? false,
        tabindexValue: 0,
        entityName:    (id: string) => NAMES[id] ?? id,
        entityKind:    (id: string) => KINDS[id] ?? '',
        eras:          [],
    }))
}

beforeEach(() => {
    bridge.invoke.mockReset()
    bridge.listen.mockReset()
})

it('无数据字段一律隐藏，无标题显示「未命名场景」', async() => {
    const out = await html({ scene: { time: time({ kind: 'numeric', precision: 'day', ordinal: 100, range: { start: 10, end: 10 }, label: '1023 年 1 月 1 日', year: 1023 }) } })
    expect(out).toContain('未命名场景')
    expect(out).not.toContain('POV')
    expect(out).not.toContain('出场')
    expect(out).not.toContain('提及')
    expect(out).not.toContain('地点')
    expect(out).not.toContain('时间未设置')
    expect(out).not.toContain('时间无法定位')
})

it('出场 / 提及 / 地点 / POV 各自带标签与实体名', async() => {
    const out = await html({
        scene: {
            title:     '渡口',
            pov:       'c_lin',
            mood:      '压抑',
            appears:   ['c_lin', 'l_jiang', 'o_hall'],
            mentioned:  ['c_ghost'],
            function:   '铺垫',
        },
    })

    expect(out).toContain('第1章 · ')
    expect(out).toContain('渡口')
    expect(out).toContain('POV 林川')
    expect(out).toContain('出场 林川')
    expect(out).toContain('地点 江南')
    expect(out).toContain('提及 鬼影')
    expect(out).toContain('压抑')
    expect(out).toContain('铺垫')
})

it('未设置时间显示提示与「设置时间」；无法定位带原始标注', async() => {
    const unset = await html()
    expect(unset).toContain('时间未设置')
    expect(unset).toContain('设置时间')

    const fuzzy = await html({ scene: { time: time({ kind: 'fuzzy', label: '某个雨夜', anchor: '某个雨夜' }) } })
    expect(fuzzy).toContain('时间无法定位 · 某个雨夜')
    expect(fuzzy).not.toContain('时间未设置')
})

it('正在编辑的场景有朱印标记与 aria-current', async() => {
    const out = await html({ editing: true })
    expect(out).toContain('正在编辑')
    expect(out).toContain('aria-current="true"')
})

it('每种时间步都有图标 + 文字线索，大跨度追加字样', async() => {
    const first = await html({ step: step({ kind: 'first', prev: null, days: null }) })
    expect(first).toContain('时间起点')

    const forward = await html({ step: step({ days: 90 }) })
    expect(forward).toContain('时间推进 · 约 3 个月')
    expect(forward).not.toContain('大跨度')

    const narrative = await html({
        step:  step({ kind: 'backward', days: -3700, large: true, narrative: true }),
        scene: { flashback: true },
    })
    expect(narrative).toContain('时间回退 · 倒叙 / 插叙 · 大跨度')

    const backward = await html({ step: step({ kind: 'backward', days: -3700, large: true }) })
    expect(backward).toContain('时间回退 · 约 10 年 · 大跨度')

    const same = await html({ step: step({ kind: 'same', days: 0, precision: 'day' }) })
    expect(same).toContain('同一时间')

    const unknown = await html({ step: step({ kind: 'unknown', prev: 'sc_00', days: null }) })
    expect(unknown).toContain('时间未知')
})

it('只到月 / 年的时间不说同一时间，间隔只能确定下限的说「至少」，范围重叠说先后未定', async() => {

    // 2025 年 → 2025 年：同一年，不是同一时刻
    const sameYear = await html({ step: step({ kind: 'same', days: 0, exact: false, precision: 'year' }) })
    expect(sameYear).toContain('同年')
    expect(sameYear).not.toContain('同一时间')

    const sameMonth = await html({ step: step({ kind: 'same', days: 0, exact: false, precision: 'month' }) })
    expect(sameMonth).toContain('同月')

    // 2025-12-31 → 2025 年：范围重叠，先后未定
    const undetermined = await html({ step: step({ kind: 'undetermined', days: null, exact: false, precision: 'year' }) })
    expect(undetermined).toContain('同年 · 先后未定')
    expect(undetermined).not.toContain('时间回退')

    // 1023 年 3 月 → 1013 年：确定回退，但只能说至少 9 年
    const lower = await html({ step: step({ kind: 'backward', days: -3347, exact: false, large: true }) })
    expect(lower).toContain('时间回退 · 至少 9 年 · 大跨度')
    expect(lower).not.toContain('约 9 年')

    // 两端都到日才是精确值
    const exact = await html({ step: step({ days: 3347, exact: true }) })
    expect(exact).toContain('时间推进 · 约 9 年')
})

it('问题 chip 带级别词与短标签；未知时间码显示 code 本身', async() => {
    const out = await html({
        issues: [
            diag({ severity: 'error', code: 'dead_character_revived' }),
            diag({ code: 'time_anchor_mismatch' }),
            diag({ severity: 'hint', code: 'scene_time_regression' }),
            diag({ severity: 'hint', code: 'brand_new_check' }),
        ],
    })

    expect(out).toContain('错误 · 角色死后出场')
    expect(out).toContain('警告 · 时间锚不一致')
    expect(out).toContain('提示 · 时间回退，请核对')
    expect(out).toContain('提示 · brand_new_check')
})

it('展开态有问题列表：不可忽略的没有「忽略」按钮，可忽略的有', async() => {
    const blocked = await html({
        expanded: true,
        issues:   [diag({ ignorable: false, ignoreBlocker: 'Error 级诊断不可忽略', severity: 'error' })],
    })
    expect(blocked).toContain('场景时间锚不一致')
    expect(blocked).not.toContain('fa-eye-slash') // 忽略按钮（图标）不出现

    const ignorable = await html({
        expanded: true,
        issues:   [diag()],
    })
    expect(ignorable).toContain('fa-eye-slash')
    expect(ignorable).toContain('诊断面板')
    expect(ignorable).toContain('进入正文')
})

it('展开态显示完整摘要、名单分组、时间详情与关联问题标注', async() => {
    const out = await html({
        expanded: true,
        scene:    {
            title:     '渡口',
            summary:   '林川在渡口遇见沈青，交接密信',
            pov:       'c_lin',
            appears:   ['c_lin', 'l_jiang'],
            mentioned: ['c_ghost'],
            time:      time({
                kind:      'numeric',
                precision: 'month',
                ordinal:   10230300,
                range:     { start: -345826, end: -345796 },
                label:     '1023 年 3 月',
                year:      1023,
                month:     3,
            }),
        },
        issues: [diag({ structure: 'sc_02', message: '证据在另一场景' })],
    })

    expect(out).toContain('林川在渡口遇见沈青，交接密信')
    expect(out).toContain('出场角色')
    expect(out).toContain('地点')
    expect(out).not.toContain('其他设定') // 没有道具 / 组织出场时不编造
    expect(out).toContain('1023 年 3 月')
    expect(out).toContain('数值年月日')
    expect(out).toContain('关联问题：证据所在场景')

    // 场景设定表单（时间快捷编辑）与主操作
    expect(out).toContain('场景标题')
    expect(out).toContain('与上一场景的间隔')
})

it('出场含组织 / 道具时归入「其他设定」', async() => {
    const out = await html({
        expanded: true,
        scene:    { appears: ['c_lin', 'l_jiang'] },
    })
    expect(out).not.toContain('其他设定')

    const withOrg = await html({
        expanded: true,
        scene:    { appears: ['o_hall', 'c_lin'] },
    })
    expect(withOrg).toContain('其他设定')
    expect(withOrg).toContain('船会')
})

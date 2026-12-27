// 写作进度看板 — 展示与接线测试共用的样例。
//
// acceptanceOverview 与主管验收第 2 条是同一组数字：全书目标 1000 字；计划三章
// （完成章 400 字、写作中 200 字、虚拟计划章 0 字）；另有未关联计划的正文 100 字
// → 已写 700 / 目标 1000、70%、剩余 300 字、计划完成 1 / 3。
// 其余样例覆盖：未设目标、超过目标、空书、各种提示、长书、同名章。
import type {
    ProgressChapterDto,
    ProgressOverviewDto,
    ProgressPlanDto,
    ProgressSceneDto,
    ProgressVolumeDto,
    ProgressWarningDto,
    SceneWordsEntryDto,
    SceneWordsReportDto,
} from '@/api/backend'

export type PlanStatus = 'completed' | 'planned' | 'writing'

function scene(id: string, chapterId: string, wordCount: number, title: string | null = null): ProgressSceneDto {
    return { id, chapterId, title, fragmentCount: wordCount > 0 ? Math.max(1, Math.ceil(wordCount / 200)) : 0, wordCount }
}

function plan(index: number, title: string, status: PlanStatus, over: Partial<ProgressPlanDto> = {}): ProgressPlanDto {
    return {
        index,
        title,
        status,
        summary: null,
        goal:    null,
        beats:   [],
        hook:    null,
        notes:   null,
        ...over,
    }
}

function row(title: string, volumeOrder: number, over: Partial<ProgressChapterDto> = {}): ProgressChapterDto {
    return {
        chapterId:          null,
        title,
        readingIndex:       null,
        volumeOrder,
        wordCount:          0,
        fragmentCount:      0,
        scenes:             [],
        plan:               null,
        duplicatePlanCount: 0,
        ...over,
    }
}

function overview(over: Partial<ProgressOverviewDto>): ProgressOverviewDto {
    return {
        bookTitle:          '示例长篇',
        targetWords:        null,
        chapterTargetWords: null,
        totalWords:         0,
        chapterCount:       0,
        sceneCount:         0,
        plan:               { total: 0, planned: 0, writing: 0, completed: 0 },
        volumes:            [],
        chapters:           [],
        warnings:           [],
        complete:           true,
        ...over,
    }
}

const sum = (rows: ProgressChapterDto[]) => rows.reduce((s, r) => s + r.wordCount, 0)

/** 验收样例：700 / 1000、70%、剩余 300、计划完成 1 / 3（行序按契约：卷一两章 → 未分卷先虚拟计划章再无计划的正文章） */
export function acceptanceOverview(): ProgressOverviewDto {
    const withBody: ProgressChapterDto[] = [
        row('第一章 雨夜来客', 1, {
            chapterId:     'ch_01',
            readingIndex:  0,
            wordCount:     400,
            fragmentCount: 3,
            scenes:        [scene('sc_01', 'ch_01', 250, '渡口'), scene('sc_02', 'ch_01', 150, '旧宅')],
            plan:          plan(1, '第一章 雨夜来客', 'completed', { goal: '引出旧信与神秘来客', beats: ['雨夜叩门', '来客留信', '信中提到渡口'], hook: '信纸上的落款是三年前死去的人' }),
        }),
        row('第二章 旧信', 1, {
            chapterId:     'ch_02',
            readingIndex:  1,
            wordCount:     200,
            fragmentCount: 1,
            scenes:        [scene('sc_03', 'ch_02', 200)],
            plan:          plan(2, '第二章 旧信', 'writing', { summary: '林秀追查旧信来历', goal: '把线索引向青竹会' }),
        }),
    ]
    const virtual: ProgressChapterDto = row('第四章 未落实的虚拟章', 0, { plan: plan(3, '第四章 未落实的虚拟章', 'planned', { summary: '设计阶段的章节，尚未建章', beats: ['初入青竹会', '遇到故人'] }) })
    const unplanned: ProgressChapterDto = row('第三章 渡口', 0, {
        chapterId:     'ch_03',
        readingIndex:  2,
        wordCount:     100,
        fragmentCount: 1,
        scenes:        [scene('sc_04', 'ch_03', 100)],
    })
    const volumes: ProgressVolumeDto[] = [{
        order:        1,
        name:         '卷一 · 风起',
        theme:        '旧信与来客',
        summary:      '故事在雨夜开始',
        chapterCount: withBody.length,
        wordCount:    sum(withBody),
    }]

    return overview({
        targetWords:        1000,
        chapterTargetWords: 300,
        totalWords:         sum([...withBody, unplanned]),
        chapterCount:       3,
        sceneCount:         4,
        plan:               { total: 3, planned: 1, writing: 1, completed: 1 },
        volumes,
        chapters:           [...withBody, virtual, unplanned],
    })
}

/** 未设目标：只显示实际值，不出百分比与差额 */
export function noTargetOverview(): ProgressOverviewDto {
    const o = acceptanceOverview()

    return { ...o, targetWords: null, chapterTargetWords: null }
}

/** 超过目标：700 / 500，140%，超出 200 字 */
export function overTargetOverview(): ProgressOverviewDto {
    const o = acceptanceOverview()

    return { ...o, targetWords: 500 }
}

/** 空书：没有章节、没有计划 */
export function emptyOverview(): ProgressOverviewDto {
    return overview({ bookTitle: '空书' })
}

/** 只有计划、没有任何正文：全部是虚拟计划章 */
export function planOnlyOverview(): ProgressOverviewDto {
    const chapters = [
        row('第一章', 1, { plan: plan(1, '第一章', 'planned') }),
        row('第二章', 1, { plan: plan(2, '第二章', 'writing') }),
    ]

    return overview({
        plan:    { total: 2, planned: 1, writing: 1, completed: 0 },
        volumes: [{ order: 1, name: '卷一', theme: null, summary: null, chapterCount: 2, wordCount: 0 }],
        chapters,
    })
}

/** 未声明的非零卷号：ch_03 的 volumeOrder = 7，volumes 里没有第 7 卷 → 连同虚拟章一起归「未分卷」 */
export function unknownVolumeOverview(): ProgressOverviewDto {
    const o = acceptanceOverview()
    const chapters = o.chapters.map(c => c.chapterId === 'ch_03' ? { ...c, volumeOrder: 7 } : c)

    return { ...o, chapters }
}

/** 各种提示：片段读不出（字数不完整）、片段文件缺失、重复绑定、失效引用、非法状态、未知卷 */
export function warningsOverview(): ProgressOverviewDto {
    const warnings: ProgressWarningDto[] = [
        { kind: 'unreadable_fragment', subject: 'f_0007', message: '片段 f_0007 读不出（解析失败），其字数未计入' },
        { kind: 'missing_fragment', subject: 'f_0012', message: '片段 f_0012 在结构里但文件不存在' },
        { kind: 'duplicate_plan_binding', subject: 'ch_02', message: '章节 ch_02 被 2 条计划章绑定（第 2、5 条），只按第 2 条展示' },
        { kind: 'dangling_plan_ref', subject: '第九章 夜航', message: '计划「第九章 夜航」指向的章节 ch_99 在阅读结构里不存在' },
        { kind: 'invalid_plan_status', subject: '第五章', message: '计划「第五章」的状态「done」不合法，按「待写」计' },
        { kind: 'unknown_volume', subject: '第五章', message: '计划「第五章」引用的卷 7 未声明，按「未分卷」计' },
    ]
    const chapters: ProgressChapterDto[] = [
        row('第一章', 1, {
            chapterId:     'ch_01',
            readingIndex:  0,
            wordCount:     380,
            fragmentCount: 3,
            scenes:        [scene('sc_01', 'ch_01', 380)],
            plan:          plan(1, '第一章', 'writing'),
        }),
        row('第二章', 1, {
            chapterId:          'ch_02',
            readingIndex:       1,
            wordCount:          260,
            fragmentCount:      2,
            scenes:             [scene('sc_02', 'ch_02', 260)],
            plan:               plan(2, '第二章', 'writing'),
            duplicatePlanCount: 1,
        }),
        row('第五章', 0, { plan: plan(5, '第五章', 'planned') }),
        row('第九章 夜航', 0, {
            chapterId: 'ch_99',
            plan:      plan(9, '第九章 夜航', 'planned'),
        }),
    ]

    return overview({
        targetWords:  1000,
        totalWords:   640,
        chapterCount: 2,
        sceneCount:   2,
        plan:         { total: 5, planned: 3, writing: 2, completed: 0 },
        volumes:      [{ order: 1, name: '卷一', theme: null, summary: null, chapterCount: 2, wordCount: 640 }],
        chapters,
        warnings,
        complete:     false,
    })
}

/** 计划文件读不出：计划指标为 null，正文照常统计 */
export function planUnreadableOverview(): ProgressOverviewDto {
    const o = acceptanceOverview()

    return {
        ...o,
        plan:     null,
        volumes:  [],
        warnings: [{ kind: 'plan_unreadable', subject: null, message: 'chapters.toml 解析失败，计划进度不可用' }],
        chapters: o.chapters.map(c => ({ ...c, plan: null, volumeOrder: 0 })),
    }
}

/** 书籍信息读不出：目标为 null */
export function metaUnreadableOverview(): ProgressOverviewDto {
    const o = acceptanceOverview()

    return {
        ...o,
        targetWords:        null,
        chapterTargetWords: null,
        warnings:           [{ kind: 'meta_unreadable', subject: null, message: 'outline.toml 解析失败，目标字数不可用' }],
    }
}

/** 同名章：一行有正文、一行是虚拟计划章，靠章节 ID 与计划序号区分 */
export function sameNameOverview(): ProgressOverviewDto {
    const chapters: ProgressChapterDto[] = [
        row('渡口', 0, {
            chapterId:     'ch_07',
            readingIndex:  6,
            wordCount:     320,
            fragmentCount: 2,
            scenes:        [scene('sc_11', 'ch_07', 320)],
            plan:          plan(7, '渡口', 'writing'),
        }),
        row('渡口', 0, { plan: plan(12, '渡口', 'planned') }),
    ]

    return overview({
        targetWords:  2000,
        totalWords:   320,
        chapterCount: 1,
        sceneCount:   1,
        plan:         { total: 2, planned: 1, writing: 1, completed: 0 },
        chapters,
    })
}

/** 长书：默认 24 卷 × 50 章 = 1200 行，用于渲染量与滚动验证 */
export function longBookOverview(volumes = 24, perVolume = 50): ProgressOverviewDto {
    const rows: ProgressChapterDto[] = []
    const vols: ProgressVolumeDto[] = []
    for (let v = 1; v <= volumes; v++) {
        let words = 0
        for (let i = 1; i <= perVolume; i++) {
            const index = (v - 1) * perVolume + i
            const w = index * 37 % 2400
            words += w
            rows.push(row(`第${index}章`, v, {
                chapterId:     w > 0 ? `ch_${index}` : null,
                readingIndex:  w > 0 ? index - 1 : null,
                wordCount:     w,
                fragmentCount: w > 0 ? Math.ceil(w / 300) : 0,
                scenes:        w > 0 ? [scene(`sc_${index}`, `ch_${index}`, w)] : [],
                plan:          plan(index, `第${index}章`, w >= 2000 ? 'completed' : w > 0 ? 'writing' : 'planned'),
            }))
        }
        vols.push({ order: v, name: `卷${v}`, theme: null, summary: null, chapterCount: perVolume, wordCount: words })
    }
    const completed = rows.filter(r => r.plan?.status === 'completed').length
    const writing = rows.filter(r => r.plan?.status === 'writing').length

    return overview({
        bookTitle:          '长书样例',
        targetWords:        1_200_000,
        chapterTargetWords: 2000,
        totalWords:         sum(rows),
        chapterCount:       rows.filter(r => r.chapterId !== null).length,
        sceneCount:         rows.filter(r => r.chapterId !== null).length,
        plan:               { total: rows.length, planned: rows.length - completed - writing, writing, completed },
        volumes:            vols,
        chapters:           rows,
    })
}

/** 片段变更后的字数回执样例 */
export function sceneWordsReportSample(): SceneWordsReportDto {
    const scenes: SceneWordsEntryDto[] = [
        { sceneId: 'sc_03', chapterId: 'ch_02', fragmentCount: 1, wordCount: 20 },
        { sceneId: 'sc_04', chapterId: 'ch_03', fragmentCount: 1, wordCount: 35 },
    ]

    return { scenes, unknownFragmentIds: ['f_orphan'], unreadableFragmentIds: ['f_0009'] }
}

export const PLAN_STATUS_LABELS: Record<PlanStatus, string> = {
    planned:   '待写',
    writing:   '写作中',
    completed: '已完成',
}

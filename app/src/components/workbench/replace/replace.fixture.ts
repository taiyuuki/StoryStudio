// 查找替换工作台组件测试夹具 — 一份稳定的 ReplacePlanDto（2 卷 / 3 章 / 3 片段 /
// 5 处命中 + 1 个无法处理片段）、按需造长清单的构造器与一批不同状态的批次摘要 /
// 详情（含保全了外部稿件副本的批次）。字段完整对齐 backend.ts 的 DTO：组件与
// spec 都从这里取数据，避免每份测试各写一份漂移的计划。match 的 id 是
// `<fragmentId>#<ordinal>`（ordinal 0 起）。
import type {
    BatchDetailDto,
    BatchSummaryDto,
    PlanFragmentDto,
    PlanMatchDto,
    PreservedCopyDto,
    ReplacePlanDto,
} from '@/api/backend'

const CONTEXT_BEFORE = '他推开雾里的门，看见'
const CONTEXT_AFTER = '还亮着灯。'

const match = (fragmentId: string, ordinal: number, matched: string, replaced: string): PlanMatchDto =>
    ({
        id:             `${fragmentId}#${ordinal}`,
        fragmentId,
        ordinal,
        start:          10 + ordinal * 8,
        end:            14 + ordinal * 8,
        matched,
        replaced,
        contextBefore:  CONTEXT_BEFORE,
        contextAfter:   CONTEXT_AFTER,
    })

const fragment = (over: Partial<PlanFragmentDto> & Pick<PlanFragmentDto, 'chapterId' | 'chapterNo' | 'fragmentId' | 'sceneId'>): PlanFragmentDto =>
    ({
        sceneTitle:   null,
        sceneNo:      1,
        chapterTitle: '',
        volumeOrder:  0,
        volumeName:   null,
        fingerprint:  `fp_${over.fragmentId}`,
        matchCount:   1,
        changes:      true,
        ...over,
    })

/** 旧城 → 新城：2 卷 3 章 3 片段 5 处命中（fr_2 替换后无变化），1 个无法处理片段 */
export const REPLACE_PLAN: ReplacePlanDto = {
    planId:      'plan_1',
    projectRoot: '/book',
    bookId:      'b_root',
    createdMs:   1_760_000_000_000,
    options:     { query: '旧城', replacement: '新城', caseSensitive: false, regex: false },
    scope:       { kind: 'all' },
    summary:     {
        totalMatches:        5,
        matchedFragments:    3,
        changedFragments:    2,
        scenes:              3,
        chapters:            3,
        volumes:             2,
        unchangedFragments:  1,
        unreadableFragments: 1,
    },
    fragments: [
        fragment({ fragmentId: 'fr_1', sceneId: 'sc_1_1', sceneTitle: '雾夜来客', sceneNo: 1, chapterId: 'ch_1', chapterTitle: '雾起', chapterNo: 1, volumeOrder: 1, volumeName: '第一卷·风起', matchCount: 3 }),
        fragment({ fragmentId: 'fr_2', sceneId: 'sc_2_1', sceneTitle: '渡口夜话', sceneNo: 1, chapterId: 'ch_2', chapterTitle: '渡口', chapterNo: 2, volumeOrder: 1, volumeName: '第一卷·风起', matchCount: 1, changes: false }),
        fragment({ fragmentId: 'fr_3', sceneId: 'sc_3_1', sceneTitle: null, sceneNo: 2, chapterId: 'ch_3', chapterTitle: '灯下旧约', chapterNo: 3, volumeOrder: 0, volumeName: null, matchCount: 1 }),
    ],
    matches: [
        match('fr_1', 0, '旧城', '新城'),
        match('fr_1', 1, '旧城', '新城'),
        match('fr_1', 2, '旧城', '新城'),
        match('fr_2', 0, '旧城', '旧城'),
        match('fr_3', 0, '旧城', '新城'),
    ],
    unreadable: [
        { fragmentId: 'fr_bad', sceneId: 'sc_1_2', chapterId: 'ch_1', reason: '文件解析失败：损坏的场景头' },
    ],
    planHash: 'ph_1',
}

/** 造一份命中数换成长清单的计划（其余结构同 REPLACE_PLAN）：分页测试用 */
export function planWithMatches(count: number): ReplacePlanDto {
    const matches = Array.from({ length: count }, (_, i) =>
        match('fr_1', i, '旧城', '新城'))
    const frags = REPLACE_PLAN.fragments.map(f =>
        f.fragmentId === 'fr_1' ? { ...f, matchCount: count, changes: true } : f)

    return {
        ...REPLACE_PLAN,
        summary:    { ...REPLACE_PLAN.summary, totalMatches: count },
        fragments:  frags,
        matches,
        unreadable: [],
    }
}

/** 批次摘要时间（夹具统一，断言不依赖时区） */
export const BATCH_MS = 1_760_000_012_345

const batchOptions = { query: '旧城', replacement: '新城', caseSensitive: false, regex: false }

/** 七种形态的批次：applied / undone / 撤销批次 / applying / failedPartial /
 *  rolledBack / 保全了外部稿件副本的 rolledBack（其余各行缺省 preservedCopies，
 *  代表旧批次记录的形态） */
export const REPLACE_BATCHES: BatchSummaryDto[] = [
    {
        id:               'b_1',
        kind:             'replace',
        createdMs:        BATCH_MS,
        finishedMs:       BATCH_MS + 100,
        state:            'applied',
        options:          batchOptions,
        scope:            { kind: 'all' },
        totalMatches:     327,
        totalFragments:   241,
        writtenFragments: 241,
        chapters:         86,
        message:          null,
        undoneBy:         null,
        undoes:           null,
    },
    {
        id:               'b_2',
        kind:             'replace',
        createdMs:        BATCH_MS + 1000,
        finishedMs:       BATCH_MS + 1100,
        state:            'undone',
        options:          batchOptions,
        scope:            { kind: 'all' },
        totalMatches:     12,
        totalFragments:   8,
        writtenFragments: 8,
        chapters:         4,
        message:          null,
        undoneBy:         'b_3',
        undoes:           'b_1',
    },
    {
        id:               'b_3',
        kind:             'undo',
        createdMs:        BATCH_MS + 2000,
        finishedMs:       BATCH_MS + 2100,
        state:            'applied',
        options:          batchOptions,
        scope:            { kind: 'all' },
        totalMatches:     12,
        totalFragments:   8,
        writtenFragments: 8,
        chapters:         4,
        message:          null,
        undoneBy:         null,
        undoes:           'b_2',
    },
    {
        id:               'b_4',
        kind:             'replace',
        createdMs:        BATCH_MS + 3000,
        finishedMs:       null,
        state:            'applying',
        options:          batchOptions,
        scope:            { kind: 'volume', order: 1 },
        totalMatches:     40,
        totalFragments:   24,
        writtenFragments: 10,
        chapters:         3,
        message:          null,
        undoneBy:         null,
        undoes:           null,
    },
    {
        id:               'b_5',
        kind:             'replace',
        createdMs:        BATCH_MS + 4000,
        finishedMs:       BATCH_MS + 4100,
        state:            'failedPartial',
        options:          { ...batchOptions, regex: true, caseSensitive: true },
        scope:            { kind: 'chapter', id: 'ch_1' },
        totalMatches:     9,
        totalFragments:   5,
        writtenFragments: 2,
        chapters:         1,
        message:          '保存第 3 个片段时磁盘写入失败',
        undoneBy:         null,
        undoes:           null,
    },
    {
        id:               'b_6',
        kind:             'replace',
        createdMs:        BATCH_MS + 5000,
        finishedMs:       BATCH_MS + 5100,
        state:            'rolledBack',
        options:          batchOptions,
        scope:            { kind: 'scene', id: 'sc_1_1' },
        totalMatches:     3,
        totalFragments:   1,
        writtenFragments: 0,
        chapters:         1,
        message:          '正文指纹与预览不符，已全部回滚',
        undoneBy:         null,
        undoes:           null,
    },

    // 提交窗口被外部保存换稿（竞态）：全部回滚，保全 2 份外部稿件副本。行数据
    // （replaceBatches）不带 absolutePath——更早的记录形态；详情里才带（见下）
    {
        id:               'b_8',
        kind:             'replace',
        createdMs:        BATCH_MS + 7000,
        finishedMs:       BATCH_MS + 7100,
        state:            'rolledBack',
        options:          batchOptions,
        scope:            { kind: 'all' },
        totalMatches:     3,
        totalFragments:   2,
        writtenFragments: 0,
        chapters:         2,
        message:          '2 个片段在提交前被外部修改，已全部回滚；外部稿件已保全',
        undoneBy:         null,
        undoes:           null,
        preservedCopies:  [
            {
                fragmentId: 'f_2001',
                path:       '.novelstudio/replace/raced/f_2001.1.md',
                note:       '提交窗口内被外部保存覆盖，外部稿件保全到这里；请核对后自行合并',
            },
            {
                fragmentId: 'f_2002',
                path:       '/tmp/storystudio-raced/f_2002.1.md',
                note:       '保全目录不可用，副本落在项目外的临时目录；请尽快取回核对',
            },
        ],
    },
]

/** 保全了外部稿件副本的批次（REPLACE_BATCHES 最后一行），副本详情见 RACED_SAVE_DETAIL */
export const RACED_SAVE_BATCH: BatchSummaryDto = REPLACE_BATCHES[6]!

/** b_1 的批次详情：3 个片段，逐片段状态（冲突 / 已写入 / 已回滚）。已完成批次
 *  的操作目标只有撤销（全部写回 before） */
export const REPLACE_BATCH_DETAIL: BatchDetailDto = {
    summary:   REPLACE_BATCHES[0]!,
    fragments: [
        { fragmentId: 'fr_1', sceneId: 'sc_1_1', chapterId: 'ch_1', chapterTitle: '雾起', matchCount: 2, status: 'conflict' },
        { fragmentId: 'fr_2', sceneId: 'sc_2_1', chapterId: 'ch_2', chapterTitle: '渡口', matchCount: 1, status: 'written' },
        { fragmentId: 'fr_3', sceneId: 'sc_3_1', chapterId: 'ch_3', chapterTitle: '灯下旧约', matchCount: 2, status: 'rolledBack' },
    ],
    actionTargets: { undo: ['fr_1', 'fr_2', 'fr_3'], complete: [], rollback: [] },
}

/** 部分回滚批次（需人工处理）：f_0001 已回滚 / f_0002 已写入 / f_0003 待写入 */
export const PARTIAL_ROLLBACK_BATCH: BatchSummaryDto = {
    id:               'b_7',
    kind:             'replace',
    createdMs:        BATCH_MS + 6000,
    finishedMs:       BATCH_MS + 6100,
    state:            'failedPartial',
    options:          batchOptions,
    scope:            { kind: 'all' },
    totalMatches:     5,
    totalFragments:   3,
    writtenFragments: 1,
    chapters:         2,
    message:          '保存第 2 个片段时磁盘写入失败，已回滚 1 个片段',
    undoneBy:         null,
    undoes:           null,
}

/** 部分回滚批次详情 + 权威操作目标：续做会改写所有「仍等于替换前内容」的片段
 *  （含已回滚的 f_0001，不只 pending），回退只碰已写入的 f_0002 */
export const PARTIAL_ROLLBACK_DETAIL: BatchDetailDto = {
    summary:   PARTIAL_ROLLBACK_BATCH,
    fragments: [
        { fragmentId: 'f_0001', sceneId: 'sc_1_1', chapterId: 'ch_1', chapterTitle: '雾起', matchCount: 2, status: 'rolledBack' },
        { fragmentId: 'f_0002', sceneId: 'sc_2_1', chapterId: 'ch_2', chapterTitle: '渡口', matchCount: 1, status: 'written' },
        { fragmentId: 'f_0003', sceneId: 'sc_3_1', chapterId: 'ch_3', chapterTitle: '灯下旧约', matchCount: 2, status: 'pending' },
    ],
    actionTargets: { undo: [], complete: ['f_0001', 'f_0003'], rollback: ['f_0002'] },
}

/** 保全副本批次（b_8）的详情：summary.preservedCopies 里 f_2001 带保全时的
 *  绝对路径 absolutePath（= 项目还在 /vault/book-2024 时的旧位置；展示路径以
 *  当前项目位置为准，它只在拿不到工作区根时兜底），f_2002 在项目外，path 本身
 *  就是绝对路径 */
export const RACED_SAVE_DETAIL: BatchDetailDto = {
    summary:   {
        ...RACED_SAVE_BATCH,
        preservedCopies: [
            {
                fragmentId:   'f_2001',
                path:         '.novelstudio/replace/raced/f_2001.1.md',
                absolutePath: '/vault/book-2024/.novelstudio/replace/raced/f_2001.1.md',
                note:         '提交窗口内被外部保存覆盖，外部稿件保全到这里；请核对后自行合并',
            },
            {
                fragmentId:   'f_2002',
                path:         '/tmp/storystudio-raced/f_2002.1.md',
                absolutePath: '/tmp/storystudio-raced/f_2002.1.md',
                note:         '保全目录不可用，副本落在项目外的临时目录；请尽快取回核对',
            },
        ],
    },
    fragments: [
        { fragmentId: 'f_2001', sceneId: 'sc_1_1', chapterId: 'ch_1', chapterTitle: '雾起', matchCount: 2, status: 'rolledBack' },
        { fragmentId: 'f_2002', sceneId: 'sc_2_1', chapterId: 'ch_2', chapterTitle: '渡口', matchCount: 1, status: 'rolledBack' },
    ],
    actionTargets: { undo: [], complete: [], rollback: [] },
}

/** 回执形态：副本记录没写进盘上清单（批次目录只读，recordSaved === false）——副本
 *  只随回执返回，修改记录里不会有；后端此时已在 message 末尾追加「历史记录保存
 *  失败（…）…请立即按下面的位置人工核对」。f_4001 的相对路径是旧记录 / Windows
 *  项目写出的反斜杠形态 */
export const UNSAVED_RECORD_BATCH: BatchSummaryDto = {
    id:               'b_9',
    kind:             'replace',
    createdMs:        BATCH_MS + 8000,
    finishedMs:       BATCH_MS + 8100,
    state:            'rolledBack',
    options:          batchOptions,
    scope:            { kind: 'all' },
    totalMatches:     1,
    totalFragments:   1,
    writtenFragments: 0,
    chapters:         1,
    message:          '1 个片段在提交前被外部修改，已全部回滚；外部稿件已保全。历史记录保存失败（批次目录只读），修改记录里看不到这些副本，请立即按下面的位置人工核对：'
        + '片段 f_4001：/book/.novelstudio/replace/raced/f_4001.1.md',
    undoneBy:         null,
    undoes:           null,
    preservedCopies:  [
        {
            fragmentId: 'f_4001',
            path:       '.novelstudio\\replace\\raced\\f_4001.1.md',
            note:       '提交窗口内被外部保存覆盖，外部稿件保全到这里；请核对后自行合并',
        },
    ],
    recordSaved: false,
}

/** 项目外的副本：与 UNSAVED_RECORD_BATCH 的项目内副本并列时作第二份（path 本身是绝对路径） */
export const UNSAVED_OUTSIDE_COPY: PreservedCopyDto = {
    fragmentId: 'f_4002',
    path:       '/tmp/storystudio-raced/f_4002.1.md',
    note:       '保全目录不可用，副本落在项目外的临时目录；请尽快取回核对',
}

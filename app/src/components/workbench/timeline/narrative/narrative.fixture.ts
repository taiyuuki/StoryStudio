// 叙事结构视图的测试数据 — 与后端 timeline_overview 同一口径的最小 fixture
//
// 只被 spec 引用。场景按传入顺序即阅读顺序，章号 / 章内序号 / readingIndex
// 像 scene_index.rs 那样自动顺延，用例里不用手算编号。
import type {
    SceneTimeInfoDto,
    StoryGroupDto,
    TimelineChapterDto,
    TimelineOverviewDto,
    TimelineSceneDto,
} from '@/api/backend'

/** 一段多行节拍：5 行、行首带缩进、中间有空格——展开前后必须逐字一致 */
export const BEATS = [
    '开场：雨夜渡口，林川独自等船',
    '  · 视角压低，先写水声再写人',
    '  · 沈青的伞先于人到',
    '转折：密信比约定的少了一页',
    '收束：船开了，林川没有上',
].join('\n')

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

/** 可比较的数值时间（到日），序数即绝对日序号 */
export function dated(ordinal: number): SceneTimeInfoDto {
    return time({
        kind:      'numeric',
        precision: 'day',
        ordinal,
        range:     { start: ordinal, end: ordinal },
        label:     `第 ${ordinal} 日`,
        year:      ordinal,
    })
}

function scene(over: Partial<TimelineSceneDto>): TimelineSceneDto {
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

/** 一个场景：默认没有标题、叙事功能取第三参（null = 未填） */
export function sc(
    id: string,
    chapterId: string,
    fn: string | null = null,
    over: Partial<TimelineSceneDto> = {},
): TimelineSceneDto {
    return scene({ id, chapterId, function: fn, ...over })
}

export function chapter(id: string, title: string, volumeOrder = 0): TimelineChapterDto {
    return { id, title, volumeOrder }
}

function overview(over: Partial<TimelineOverviewDto> = {}): TimelineOverviewDto {
    return {
        bookTitle:     '测试书',
        eras:          [],
        volumes:       [],
        chapters:      [],
        entities:      [],
        scenes:        [],
        story:         [],
        reading:       [],
        stats:         { total: 0, dated: 0, unplaced: 0, unset: 0, earliest: null, latest: null },
        largeJumpDays: 360,
        warnings:      [],
        ...over,
    }
}

/** 搭一本书：场景在数组里的顺序即阅读顺序，编号自动顺延 */
export function book(def: {
    volumes?: [order: number, name: string][]
    chapters: TimelineChapterDto[]
    scenes:   TimelineSceneDto[]
}): TimelineOverviewDto {
    const chapterNo = new Map(def.chapters.map((c, i) => [c.id, i + 1]))
    const noInChapter = new Map<string, number>()
    const scenes = def.scenes.map((s, readingIndex) => {
        const sceneNo = (noInChapter.get(s.chapterId) ?? 0) + 1
        noInChapter.set(s.chapterId, sceneNo)

        return { ...s, chapterNo: chapterNo.get(s.chapterId) ?? 0, sceneNo, readingIndex }
    })

    return overview({
        volumes:  (def.volumes ?? []).map(([order, name]) => ({ order, name })),
        chapters: def.chapters,
        scenes,
    })
}

/** 故事顺序分组：每组一个时间点，按给定顺序排（时间可乱给，用来对照阅读顺序） */
export function storyGroups(points: [ordinal: number, sceneIndexes: number[]][]): StoryGroupDto[] {
    return points.map(([ordinal, sceneIndexes]) => ({
        kind:     'dated',
        time:     { ordinal, range: { start: ordinal, end: ordinal }, label: `第 ${ordinal} 日`, precision: 'day' },
        scenes:   sceneIndexes,
        gapDays:  null,
        gapExact: false,
    }))
}

/** 全部场景的 readingIndex */
export function all(ov: Pick<TimelineOverviewDto, 'scenes'>): number[] {
    return ov.scenes.map((_, i) => i)
}

/** 全部章节的 ID（未选卷章时父组件会给的那个集合） */
export function chapterIdsOf(ov: Pick<TimelineOverviewDto, 'chapters'>): string[] {
    return ov.chapters.map(c => c.id)
}

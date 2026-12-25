//! 全书故事时间线 — 库层集成回归（场景索引 + 排布 + 诊断联动 + 时间编辑）
//!
//! 覆盖桌面端时间线视图依赖的全部核心语义：空项目、缺失时间、同一时间成组、
//! 模糊时间、自定义纪元、倒叙 / 插叙、跨卷跨章、改时间后的重排、删场景刷新、
//! 诊断忽略与规则关闭的一致性，以及 1000 场景规模下的构建耗时。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use story_project_format::init::init_project;
use story_project_format::ProjectPaths;
use story_studio_lib::compiler_config::set_rule_enabled;
use story_studio_lib::diagnostic_ignore::{ignore_diagnostic, IgnoreRequest};
use story_studio_lib::mutations;
use story_studio_lib::{
    build_scene_index, compile_project, story_groups, timeline_overview, GroupKind, StepKind,
    TimeKind, TimePrecisionInfo, TimelineOverview,
};

/// 测试项目：临时目录 + 便捷写入
struct Book {
    _dir: tempfile::TempDir,
    root: String,
    paths: ProjectPaths,
}

impl Book {
    fn new(name: &str, structure: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        init_project(dir.path(), name).unwrap();
        let paths = ProjectPaths::new(dir.path());
        std::fs::write(paths.structure_toml(), structure).unwrap();
        std::fs::create_dir_all(paths.fragments_dir()).unwrap();
        std::fs::create_dir_all(paths.characters_dir()).unwrap();
        std::fs::create_dir_all(paths.locations_dir()).unwrap();
        let root = dir.path().display().to_string();
        Self {
            _dir: dir,
            root,
            paths,
        }
    }

    fn character(&self, id: &str, name: &str) {
        std::fs::write(
            self.paths.characters_dir().join(format!("{id}.toml")),
            format!("id = \"{id}\"\ndisplay_name = \"{name}\"\n"),
        )
        .unwrap();
    }

    fn fragment(&self, id: &str, anchors: &[(&str, &str)], body: &str) {
        let mut frontmatter = String::new();
        for (entity, role) in anchors {
            frontmatter.push_str(&format!("  - entity: {entity}\n    role: {role}\n"));
        }
        let anchors_block = if anchors.is_empty() {
            String::new()
        } else {
            format!("anchors:\n{frontmatter}")
        };
        std::fs::write(
            self.paths.file_for_id(id).unwrap(),
            format!("---\nid: {id}\n{anchors_block}---\n\n{body}\n"),
        )
        .unwrap();
    }

    fn overview(&self) -> TimelineOverview {
        timeline_overview(&build_scene_index(&self.paths).unwrap())
    }

    /// 故事顺序的骨架：(组类型, [场景 ID…])
    fn story_shape(&self) -> Vec<(GroupKind, Vec<String>)> {
        let overview = self.overview();
        story_shape(&overview)
    }

    /// 编译结果里，时间相关诊断落到的时间线场景
    fn time_issue_scenes(&self) -> BTreeSet<String> {
        time_issue_scenes(&self.compile())
    }

    fn compile(&self) -> story_studio_lib::CompileResult {
        compile_project(Path::new(&self.root)).unwrap()
    }
}

fn story_shape(overview: &TimelineOverview) -> Vec<(GroupKind, Vec<String>)> {
    overview
        .story
        .iter()
        .map(|g| {
            (
                g.kind,
                g.scenes
                    .iter()
                    .map(|&i| overview.scenes[i].id.clone())
                    .collect(),
            )
        })
        .collect()
}

fn time_issue_scenes(result: &story_studio_lib::CompileResult) -> BTreeSet<String> {
    assert_eq!(
        result.diag_scenes.len(),
        result.diagnostics.0.len(),
        "诊断 → 场景映射必须与诊断列表逐条对齐"
    );
    result
        .diagnostics
        .0
        .iter()
        .zip(&result.diag_scenes)
        .filter(|(d, _)| story_studio_lib::timeline::is_time_diagnostic(d.code.as_str()))
        .flat_map(|(_, scenes)| scenes.iter().cloned())
        .collect()
}

fn time_diag<'a>(
    result: &'a story_studio_lib::CompileResult,
    code: &str,
) -> Option<&'a story_compiler::Diagnostic> {
    result
        .diagnostics
        .0
        .iter()
        .find(|d| d.code.as_str() == code)
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn ignore(result: &story_studio_lib::CompileResult, code: &str, reason: &str) -> IgnoreRequest {
    IgnoreRequest::for_diagnostic(time_diag(result, code).unwrap(), reason)
}

// ---------------------------------------------------------------------------
// 结构夹具
// ---------------------------------------------------------------------------

/// 三章八场：时间推进、同时间、回退（倒叙 / 未标注）、未设时间
const STRUCTURE: &str = r#"[book]
id = "b_root"
title = "雨夜行"
chapters = ["ch_01", "ch_02", "ch_03"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01", "sc_02", "sc_03"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_04", "sc_05"]

[chapter.ch_03]
title = "第三章"
scenes = ["sc_06", "sc_07", "sc_08"]

[scene.sc_01]
title = "渡口"
pov = "c_lin"
summary = "林川在渡口遇见沈青"
story_time = { year = 1023, month = 3 }
fragments = ["f_01"]

[scene.sc_02]
title = "同一夜"
pov = "c_shen"
story_time = { year = 1023, month = 3 }
fragments = ["f_02"]

[scene.sc_03]
title = "回忆：十年前"
function = "倒叙"
story_time = { year = 1013 }
fragments = []

[scene.sc_04]
title = "密信"
story_time = { year = 1023, month = 4 }
fragments = []

[scene.sc_05]
title = "旧宅"
story_time = { year = 1022 }
fragments = []

[scene.sc_06]
title = "赴京"
fragments = []

[scene.sc_07]
title = "抵京"
story_time = { year = 1023, month = 5, day = 1 }
fragments = []

[scene.sc_08]
title = "入夜"
story_time = { anchor = "某个雨夜" }
fragments = []
"#;

fn sample_book() -> Book {
    let book = Book::new("雨夜行", STRUCTURE);
    book.character("c_lin", "林川");
    book.character("c_shen", "沈青");
    book.character("c_ghost", "鬼影");
    std::fs::write(
        book.paths.locations_dir().join("l_jiang.toml"),
        "id = \"l_jiang\"\ndisplay_name = \"江南\"\n",
    )
    .unwrap();
    // f_01：林川出场、江南出场、鬼影只被提及；f_02：沈青出场
    book.fragment(
        "f_01",
        &[
            ("c_lin", "appears"),
            ("l_jiang", "appears"),
            ("c_ghost", "mentioned"),
        ],
        "林川立在渡口。",
    );
    book.fragment("f_02", &[("c_shen", "appears")], "沈青拆开信。");
    book
}

// ---------------------------------------------------------------------------
// 索引与排布
// ---------------------------------------------------------------------------

/// 空项目：零场景、空分组、零统计，编译结果没有诊断
#[test]
fn empty_project_yields_empty_timeline() {
    let book = Book::new(
        "空书",
        "[book]\nid = \"b_root\"\ntitle = \"空书\"\nchapters = []\n",
    );
    let overview = book.overview();
    assert_eq!(overview.stats.total, 0);
    assert!(overview.story.is_empty());
    assert!(overview.reading.is_empty());
    assert!(overview.scenes.is_empty());
    let result = book.compile();
    assert!(result.diag_scenes.is_empty());
    assert!(time_issue_scenes(&result).is_empty());
}

/// 所有场景都未设置时间：故事顺序只有一个「未设置」组，保持阅读序
#[test]
fn all_scenes_without_time_fall_into_one_unset_group() {
    let book = Book::new(
        "无时间",
        r#"[book]
id = "b_root"
title = "无时间"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_b", "sc_a"]

[scene.sc_b]
title = "乙"
fragments = []

[scene.sc_a]
title = "甲"
fragments = []
"#,
    );
    let overview = book.overview();
    assert_eq!(
        story_shape(&overview),
        vec![(
            GroupKind::Unset,
            vec!["sc_b".to_string(), "sc_a".to_string()]
        )]
    );
    assert_eq!(overview.stats.total, 2);
    assert_eq!(overview.stats.unset, 2);
    assert_eq!(overview.stats.dated, 0);
    assert!(overview.stats.earliest.is_none());
    assert!(overview.reading.iter().all(|s| s.kind == StepKind::Unknown));
}

/// 故事顺序按时间升序、同一时间成组、模糊与未设置殿后；阅读序给出时间步
#[test]
fn story_order_and_reading_steps_on_sample_book() {
    let book = sample_book();
    let overview = book.overview();

    let s = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        story_shape(&overview),
        vec![
            (GroupKind::Dated, s(&["sc_03"])),          // 1013
            (GroupKind::Dated, s(&["sc_05"])),          // 1022
            (GroupKind::Dated, s(&["sc_01", "sc_02"])), // 同一时间
            (GroupKind::Dated, s(&["sc_04"])),          // 1023-04
            (GroupKind::Dated, s(&["sc_07"])),          // 1023-05-01
            (GroupKind::Unplaced, s(&["sc_08"])),       // 某个雨夜
            (GroupKind::Unset, s(&["sc_06"])),
        ]
    );
    // 1022 年 → 1023 年 3 月：能确定的是 1022 年最后一天到 1023 年 3 月 1 日（60 天）；
    // 前一组只到年，只能说下限
    assert_eq!(
        (overview.story[2].gap_days, overview.story[2].gap_exact),
        (Some(60), false)
    );

    // 统计与首尾
    assert_eq!(overview.stats.total, 8);
    assert_eq!(overview.stats.dated, 6);
    assert_eq!(overview.stats.unplaced, 1);
    assert_eq!(overview.stats.unset, 1);
    assert_eq!(overview.stats.earliest.as_ref().unwrap().scene, "sc_03");
    assert_eq!(overview.stats.earliest.as_ref().unwrap().label, "1013 年");
    assert_eq!(overview.stats.latest.as_ref().unwrap().scene, "sc_07");

    // 阅读序时间步：同一时间 → 倒叙回退（叙事提示）→ 回到主线 → 未标注回退
    use story_studio_lib::StepKind::{Backward, First, Forward, Same, Unknown};
    let kinds: Vec<StepKind> = overview.reading.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        vec![First, Same, Backward, Forward, Backward, Unknown, Forward, Unknown]
    );
    assert!(!overview.reading[1].narrative && overview.reading[1].days == Some(0));
    // 同一个「1023 年 3 月」：只能说同月，不是同一时刻
    use story_studio_lib::TimePrecisionInfo;
    assert_eq!(
        (overview.reading[1].precision, overview.reading[1].exact),
        (Some(TimePrecisionInfo::Month), false)
    );
    assert!(
        overview.reading[2].narrative,
        "倒叙场景的时间回退是叙事结构提示"
    );
    assert!(!overview.reading[4].narrative, "未标注的回退不是叙事提示");
    assert_eq!(overview.reading[2].prev.as_deref(), Some("sc_02"));
    // 回到 1013 年（整年）：至少 3347 天（1023-03-01 − 1013-12-31）
    assert_eq!(overview.reading[2].days, Some(-3347));
    assert_eq!(overview.reading[3].prev.as_deref(), Some("sc_03"));
    // 跨了十年的回退与折返标大跨度；退回 1022 年（至少 91 天）不算
    assert!(overview.reading[2].large && overview.reading[3].large);
    assert!(!overview.reading[4].large);
    // 未设时间与模糊时间的场景不改变参照
    assert_eq!(overview.reading[6].prev.as_deref(), Some("sc_05"));
    assert_eq!(
        overview.reading[6].days,
        Some(121),
        "1022 年 → 1023 年 5 月 1 日：至少 121 天"
    );
}

/// 时间精度原样保留：只有年 / 年月的写法不补日期，标签用作者原文
#[test]
fn precision_and_labels_are_not_fabricated() {
    let book = Book::new(
        "精度",
        r#"[book]
id = "b_root"
title = "精度"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_year", "sc_month", "sc_day", "sc_spring"]

[scene.sc_year]
title = "年"
story_time = { year = 1023 }
fragments = []

[scene.sc_month]
title = "年月"
story_time = { year = 1023, month = 9 }
fragments = []

[scene.sc_day]
title = "年月日"
story_time = { year = 1023, month = 9, day = 15 }
fragments = []

[scene.sc_spring]
title = "春"
story_time = { anchor = "1023年春" }
fragments = []
"#,
    );
    let overview = book.overview();
    let time_of = |id: &str| {
        overview
            .scenes
            .iter()
            .find(|s| s.id == id)
            .unwrap()
            .time
            .clone()
    };
    use story_studio_lib::TimePrecisionInfo;
    let year = time_of("sc_year");
    assert_eq!(year.label, "1023 年");
    assert_eq!(year.month, None);
    assert_eq!(year.precision, TimePrecisionInfo::Year);
    assert_eq!(time_of("sc_month").label, "1023 年 9 月");
    assert_eq!(time_of("sc_month").precision, TimePrecisionInfo::Month);
    assert_eq!(time_of("sc_day").label, "1023 年 9 月 15 日");
    assert_eq!(time_of("sc_spring").label, "1023年春", "标签锚用作者原文");
    // 年与「年春」同一时间点；年月、年月日各自靠后（不同精度不并成同一时间）
    let s = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        story_shape(&overview),
        vec![
            (GroupKind::Dated, s(&["sc_year", "sc_spring"])),
            (GroupKind::Dated, s(&["sc_month"])),
            (GroupKind::Dated, s(&["sc_day"])),
        ]
    );
}

/// 只到年 / 月的时间是一个范围，不是一个时刻——验收用例四组：
/// 不能把「2025 年」当成 2025-01-01 去和别的日期比先后
#[test]
fn partial_dates_compare_as_ranges_not_points() {
    let book = Book::new(
        "范围",
        r#"[book]
id = "b_root"
title = "范围"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = [
    "sc_dec31", "sc_year", "sc_jan31", "sc_feb01",
    "sc_eve", "sc_ny", "sc_y1", "sc_y2",
]

[scene.sc_dec31]
title = "腊月廿九"
story_time = { year = 2025, month = 12, day = 31 }
fragments = []

[scene.sc_year]
title = "那年"
story_time = { year = 2025 }
fragments = []

[scene.sc_jan31]
title = "正月末"
story_time = { year = 2025, month = 1, day = 31 }
fragments = []

[scene.sc_feb01]
title = "二月初一"
story_time = { year = 2025, month = 2, day = 1 }
fragments = []

[scene.sc_eve]
title = "除夕"
story_time = { year = 2025, month = 12, day = 31 }
fragments = []

[scene.sc_ny]
title = "元日"
story_time = { year = 2026, month = 1, day = 1 }
fragments = []

[scene.sc_y1]
title = "前一年"
story_time = { year = 2025 }
fragments = []

[scene.sc_y2]
title = "又一年"
story_time = { year = 2025 }
fragments = []
"#,
    );
    let overview = book.overview();
    let step = |id: &str| {
        let idx = overview.scenes.iter().position(|s| s.id == id).unwrap();
        &overview.reading[idx]
    };

    use story_studio_lib::TimePrecisionInfo;
    // 2025-12-31 → 2025 年：只到年的时间和年内某一天先后未定，不是「回退 391 天」
    let s = step("sc_year");
    assert_eq!(
        (s.kind, s.precision, s.days),
        (StepKind::Undetermined, Some(TimePrecisionInfo::Year), None),
        "{s:?}"
    );
    // 2025-01-31 → 2025-02-01、2025-12-31 → 2026-01-01：各推进 1 天，不是 0 天
    let s = step("sc_feb01");
    assert_eq!(
        (s.kind, s.days, s.exact),
        (StepKind::Forward, Some(1), true)
    );
    let s = step("sc_ny");
    assert_eq!(
        (s.kind, s.days, s.exact),
        (StepKind::Forward, Some(1), true)
    );
    // 2025 年 → 2025 年：同一年，但不是同一时刻
    let s = step("sc_y2");
    assert_eq!(
        (s.kind, s.precision, s.exact, s.days),
        (
            StepKind::Same,
            Some(TimePrecisionInfo::Year),
            false,
            Some(0)
        ),
        "{s:?}"
    );
    // 2026-01-01 → 2025 年：整年都在元日之前，这是确定的回退（至少 1 天）
    let s = step("sc_y1");
    assert_eq!(
        (s.kind, s.days, s.exact),
        (StepKind::Backward, Some(-1), false),
        "{s:?}"
    );

    use story_studio_lib::tools::{format_timeline_text, timeline_display_order, TimelineOrder};
    let all: BTreeSet<usize> = (0..overview.scenes.len()).collect();
    let display = timeline_display_order(&overview, TimelineOrder::Reading, &all);
    let text = format_timeline_text(
        &overview,
        TimelineOrder::Reading,
        &display,
        0..display.len(),
        false,
        &[],
        None,
    );
    assert!(
        text.contains("与 sc_y1 同年"),
        "只到年的两个时间是同年：{text}"
    );
    assert!(
        !text.contains("同一时间"),
        "只到年的两个时间不是同一时刻：{text}"
    );
    assert!(
        text.contains("与 sc_dec31 同年，先后未定"),
        "范围重叠要说先后未定：{text}"
    );
    assert!(
        text.contains("较 sc_ny 回退 至少 1 天"),
        "只能确定下限的间隔说「至少」：{text}"
    );

    // 编译的时间回退检查是同一条判定：先后未定的（sc_year）不报，
    // 确定回退的（sc_y1）照报——且只报这一条
    let result = book.compile();
    assert_eq!(time_issue_scenes(&result), set(&["sc_y1"]));

    // 故事顺序：2025 年 → 2025 年 1 月 31 日 → 2025 年 2 月 1 日 → 2025 年 12 月 31 日
    // → 2026 年 1 月 1 日。与上一组范围重叠的组（「2025 年」之后是它年内的一天）
    // 没有确定的间隔；其余组之间是精确天数
    let s = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        story_shape(&overview),
        vec![
            (GroupKind::Dated, s(&["sc_year", "sc_y1", "sc_y2"])),
            (GroupKind::Dated, s(&["sc_jan31"])),
            (GroupKind::Dated, s(&["sc_feb01"])),
            (GroupKind::Dated, s(&["sc_dec31", "sc_eve"])),
            (GroupKind::Dated, s(&["sc_ny"])),
        ]
    );
    assert_eq!(
        (overview.story[1].gap_days, overview.story[1].gap_exact),
        (None, false),
        "「2025 年」与「2025 年 1 月 31 日」范围重叠，间隔未定"
    );
    assert_eq!(
        (
            overview.story[2].gap_days,
            overview.story[2].gap_exact,
            overview.story[3].gap_days,
            overview.story[4].gap_days,
        ),
        (Some(1), true, Some(333), Some(1)),
        "都到日的组之间是精确天数"
    );
}

/// 自定义纪元：标签锚按纪元表跨纪元排序；未声明纪元的标签无法定位
#[test]
fn custom_eras_order_across_eras() {
    let book = Book::new(
        "纪元",
        r#"[book]
id = "b_root"
title = "纪元"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_ky", "sc_new", "sc_old", "sc_num", "sc_unknown"]

[scene.sc_ky]
title = "开元"
story_time = { anchor = "开元3年" }
fragments = []

[scene.sc_new]
title = "灵历"
story_time = { anchor = "灵历3217年" }
fragments = []

[scene.sc_old]
title = "创世"
story_time = { anchor = "创世9999年" }
fragments = []

[scene.sc_num]
title = "纯数字"
story_time = { year = 5000 }
fragments = []

[scene.sc_unknown]
title = "未声明纪元"
story_time = { anchor = "星历12年" }
fragments = []
"#,
    );
    std::fs::create_dir_all(book.paths.worldview_dir()).unwrap();
    std::fs::write(
        book.paths.worldview_timeline_toml(),
        "eras = [\"创世\", \"灵历\", \"开元\"]\n",
    )
    .unwrap();
    // 纯数字视为首纪元（创世），排在灵历、开元之前
    let s = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        book.story_shape(),
        vec![
            (GroupKind::Dated, s(&["sc_num"])),
            (GroupKind::Dated, s(&["sc_old"])),
            (GroupKind::Dated, s(&["sc_new"])),
            (GroupKind::Dated, s(&["sc_ky"])),
            (GroupKind::Unplaced, s(&["sc_unknown"])),
        ]
    );
    let overview = book.overview();
    let unknown = overview
        .scenes
        .iter()
        .find(|s| s.id == "sc_unknown")
        .unwrap();
    assert_eq!(unknown.time.kind, TimeKind::Fuzzy);
    assert_eq!(unknown.time.label, "星历12年");
    assert_eq!(
        overview.eras,
        vec!["创世".to_string(), "灵历".to_string(), "开元".to_string()]
    );
}

/// 卡片要的事实都在：卷 / 章号、POV、出场与地点、提及、摘要、首片段、倒叙标记
#[test]
fn scene_entry_carries_card_facts_across_volumes() {
    let book = sample_book();
    std::fs::write(
        book.paths.outline_toml(),
        "[[volumes]]\nname = \"第一卷 风起\"\n\n[[volumes]]\nname = \"第二卷 云涌\"\n",
    )
    .unwrap();
    std::fs::write(
        book.paths.chapters_toml(),
        "[[chapters]]\nchapter_id = \"ch_01\"\ntitle = \"第一章\"\nvolume_order = 1\n\n\
         [[chapters]]\nchapter_id = \"ch_02\"\ntitle = \"第二章\"\nvolume_order = 2\n",
    )
    .unwrap();
    let overview = book.overview();

    let names: Vec<&str> = overview.volumes.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["第一卷 风起", "第二卷 云涌"]);
    assert_eq!(overview.chapters[0].volume_order, 1);
    assert_eq!(overview.chapters[1].volume_order, 2);
    assert_eq!(overview.chapters[2].volume_order, 0, "第三章未分卷");

    let first = &overview.scenes[0];
    assert_eq!(
        (first.chapter_id.as_str(), first.chapter_no, first.scene_no),
        ("ch_01", 1, 1)
    );
    assert_eq!(first.title.as_deref(), Some("渡口"));
    assert_eq!(first.summary.as_deref(), Some("林川在渡口遇见沈青"));
    assert_eq!(first.pov.as_deref(), Some("c_lin"));
    assert_eq!(first.appears, vec!["c_lin", "l_jiang"]);
    assert_eq!(first.mentioned, vec!["c_ghost"], "只被提及的不混进出场");
    assert_eq!(first.first_fragment.as_deref(), Some("f_01"));
    assert!(!first.flashback);
    assert!(overview.scenes[2].flashback);
    assert_eq!(overview.scenes[2].function.as_deref(), Some("倒叙"));

    // 实体名录带类型：前端据此分「出场角色 / 地点」
    let kinds: Vec<(&str, &str)> = overview
        .entities
        .iter()
        .map(|e| (e.id.as_str(), e.kind.as_str()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("c_ghost", "character"),
            ("c_lin", "character"),
            ("c_shen", "character"),
            ("l_jiang", "location")
        ]
    );
}

// ---------------------------------------------------------------------------
// 诊断联动
// ---------------------------------------------------------------------------

/// 时间诊断落到场景上：未标注的回退挂在回退的场景；已标注的倒叙不产出诊断
#[test]
fn timeline_diagnostics_are_located_on_their_scenes() {
    let book = sample_book();
    let result = book.compile();

    let regression = time_diag(&result, "scene_time_regression").expect("未标注回退应报 Hint");
    assert_eq!(
        regression.loc.structure.as_ref().map(|s| s.as_str()),
        Some("sc_05"),
        "回退提示挂在时间回退的场景上"
    );
    assert_eq!(
        time_issue_scenes(&result),
        set(&["sc_05"]),
        "倒叙场景 sc_03 豁免，不进问题集合"
    );
    assert!(story_studio_lib::diagnostic_ignore::ignorable_reason(regression).is_none());
}

/// 插叙与 flashback 功能标记同样豁免（叙事结构，不是错误）
#[test]
fn interlude_markers_are_exempt_like_flashback() {
    for (title, function, exempt) in [
        ("插叙：那年冬天", "", true),
        ("", "Flashback", true),
        ("旧事", "", false),
    ] {
        let book = Book::new(
            "插叙",
            &format!(
                r#"[book]
id = "b_root"
title = "插叙"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "现在"
story_time = {{ year = 1024 }}
fragments = []

[scene.sc_b]
title = "{title}"
function = "{function}"
story_time = {{ year = 1014 }}
fragments = []
"#
            ),
        );
        let result = book.compile();
        assert_eq!(
            time_diag(&result, "scene_time_regression").is_some(),
            !exempt,
            "{title}/{function}"
        );
        let overview = book.overview();
        assert_eq!(overview.reading[1].narrative, exempt, "{title}/{function}");
    }
}

/// 间隔标注与时间线脱节：诊断挂在标注间隔的场景
#[test]
fn gap_mismatch_attaches_to_gap_scene() {
    let book = Book::new(
        "间隔",
        r#"[book]
id = "b_root"
title = "间隔"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "启程"
story_time = { year = 1023, month = 1, day = 1 }
fragments = []

[scene.sc_b]
title = "重聚"
story_time = { year = 1025, month = 1, day = 1, gap = "3天" }
fragments = []
"#,
    );
    let result = book.compile();
    let gap = time_diag(&result, "time_gap_mismatch").unwrap();
    assert_eq!(gap.loc.structure.as_ref().map(|s| s.as_str()), Some("sc_b"));
    // 时间前进，不报回退
    assert!(time_diag(&result, "scene_time_regression").is_none());
    assert_eq!(time_issue_scenes(&result), set(&["sc_b"]));
    assert!(book.overview().reading[1].large, "相隔两年标大跨度");
}

/// 手改 structure.toml 写出「年 + 0 月 + 日」：没有月就不看日，按整年算。
/// 精度、范围、标签由场景索引与编译检查共用的那一处折算给出
#[test]
fn zero_month_with_a_day_is_treated_as_a_whole_year_everywhere() {
    let book = Book::new(
        "零月",
        r#"[book]
id = "b_root"
title = "零月"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "甲"
story_time = { year = 2025, month = 0, day = 15 }
fragments = []

[scene.sc_b]
title = "乙"
story_time = { year = 2025, month = 0, day = 20 }
fragments = []
"#,
    );
    let overview = book.overview();
    for scene in &overview.scenes {
        assert_eq!(
            scene.time.precision,
            TimePrecisionInfo::Year,
            "{}",
            scene.id
        );
        assert_eq!(scene.time.label, "2025 年", "{}", scene.id);
        assert_eq!(
            scene
                .time
                .range
                .map(|r| (r.end - r.start + 1, r.is_point())),
            Some((365, false)),
            "{} 覆盖整年",
            scene.id
        );
    }
    // 同一个整年：同年，而不是「同一时间」
    assert_eq!(overview.reading[1].kind, StepKind::Same);
    assert_eq!(overview.reading[1].precision, Some(TimePrecisionInfo::Year));
    let result = book.compile();
    assert!(
        result.diagnostics.0.is_empty(),
        "{:?}",
        result.diagnostics.0
    );
}

/// 手改 structure.toml 写出的越界数值时间（负年份、月或日出界）：场景索引按字段算范围，
/// 编译检查若先把序数反推成年月日，负年份会折到别的纪元、出界的月日会进位到下一年 / 月——
/// 同一份数据两个面板一个说「推进 1 天」，一个说「至少 7576 天」或报回退。
/// 两处必须是同一套折算：时间线说相隔 1 天，编译检查就按 1 天核对
#[test]
fn out_of_range_numeric_times_agree_between_index_and_compile_checks() {
    let cases = [
        (
            "负年份",
            "year = -1, month = 12, day = 31",
            "year = 0, month = 1, day = 1",
        ),
        (
            "月出界",
            "year = 2025, month = 100, day = 5",
            "year = 2025, month = 12, day = 6",
        ),
        (
            "日出界",
            "year = 2025, month = 3, day = 100",
            "year = 2025, month = 4, day = 1",
        ),
        (
            "年进纪元位",
            "year = 10000, month = 6, day = 1",
            "year = 10000, month = 6, day = 2",
        ),
    ];
    for (name, a, b) in cases {
        for (gap, mismatch) in [("1天", false), ("10年", true)] {
            let structure = format!(
                r#"[book]
id = "b_root"
title = "越界时间"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "甲"
story_time = {{ {a} }}
fragments = []

[scene.sc_b]
title = "乙"
story_time = {{ {b}, gap = "{gap}" }}
fragments = []
"#
            );
            let book = Book::new("越界时间", &structure);
            let step = &book.overview().reading[1];
            assert_eq!(
                (step.kind, step.days, step.exact),
                (StepKind::Forward, Some(1), true),
                "{name}：时间线上甲 → 乙推进 1 天"
            );
            let result = book.compile();
            assert!(
                time_diag(&result, "scene_time_regression").is_none(),
                "{name}：时间线说推进，编译检查不该报回退：{:?}",
                result.diagnostics.0
            );
            let found = time_diag(&result, "time_gap_mismatch");
            assert_eq!(
                found.is_some(),
                mismatch,
                "{name}，标注「{gap}」：{:?}",
                found.map(|d| d.message.as_str())
            );
            if let Some(d) = found {
                assert!(
                    d.message.contains("时间锚差值约 1 天"),
                    "{name}：编译检查说的差值要与时间线一致：{}",
                    d.message
                );
            }
        }
    }
}

/// 间隔核对拿标注值与「可能相隔的范围」比。前一场只到年时能确定的下限很小
/// （「2025 年」→「2026 年 3 月 1 日」至少 60 天），但真实间隔可能长达十四个月：
/// 标「1 年」说得通，不能只按下限判脱节；标「3 天」或「10 年」才是脱节
#[test]
fn gap_check_compares_against_the_possible_range_not_only_the_lower_bound() {
    for (gap, mismatch) in [("1年", false), ("3天", true), ("10年", true)] {
        let structure = format!(
            r#"[book]
id = "b_root"
title = "范围间隔"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "那年"
story_time = {{ year = 2025 }}
fragments = []

[scene.sc_b]
title = "次年三月"
story_time = {{ year = 2026, month = 3, day = 1, gap = "{gap}" }}
fragments = []
"#
        );
        let book = Book::new("范围间隔", &structure);
        let result = book.compile();
        let found = time_diag(&result, "time_gap_mismatch");
        assert_eq!(
            found.is_some(),
            mismatch,
            "标注「{gap}」：{:?}",
            found.map(|d| d.message.as_str())
        );
    }
}

/// 断言级问题回溯到证据场景（年龄矛盾），片段级问题落到片段所属场景（死人复活）
#[test]
fn assertion_and_fragment_diagnostics_map_to_scenes() {
    let book = sample_book();
    std::fs::create_dir_all(book.paths.knowledge_dir()).unwrap();
    std::fs::write(
        book.paths.knowledge_dir().join("evidence.toml"),
        "[[evidence]]\nid = \"ev_01\"\nloc = \"f_01\"\nquote = \"十七岁\"\n\n\
         [[evidence]]\nid = \"ev_02\"\nloc = \"f_02\"\nquote = \"还是十七岁\"\n\n\
         [[evidence]]\nid = \"ev_03\"\nloc = \"f_02\"\nquote = \"沈青已死\"\n",
    )
    .unwrap();
    // 林川 1023 年 17 岁（证据 f_01）→ 1025 年仍 17 岁（证据 f_02）：年龄矛盾
    std::fs::write(
        book.paths.knowledge_dir().join("assertions.toml"),
        r#"[[assertion]]
id = "a_01"
subject = "c_lin"
predicate = "age"
object = 17
evidence = ["ev_01"]

[assertion.valid]
from = { year = 1023 }

[[assertion]]
id = "a_02"
subject = "c_lin"
predicate = "age"
object = 17
evidence = ["ev_02"]

[assertion.valid]
from = { year = 1025 }
"#,
    )
    .unwrap();
    let result = book.compile();
    let age = time_diag(&result, "age_inconsistency").expect("年龄差与时间差不符应报 Error");
    assert_eq!(age.severity, story_compiler::Severity::Error);
    let idx = result
        .diagnostics
        .0
        .iter()
        .position(|d| d.code.as_str() == "age_inconsistency")
        .unwrap();
    // 证据 f_02 在 sc_02；只有后一条断言是定位目标
    assert_eq!(result.diag_scenes[idx], vec!["sc_02".to_string()]);
    assert!(time_issue_scenes(&result).contains("sc_02"));
    // Error 永不可忽略
    assert!(story_studio_lib::diagnostic_ignore::ignorable_reason(age).is_some());

    // 沈青 1024 年已死（证据 f_02），但 1024 年之后的场景 sc_07 仍有她的出场片段
    std::fs::write(
        book.paths.file_for_id("f_07").unwrap(),
        "---\nid: f_07\nanchors:\n  - entity: c_shen\n    role: appears\n---\n\n沈青立在城门前。\n",
    )
    .unwrap();
    std::fs::write(
        book.paths.structure_toml(),
        STRUCTURE.replace(
            "[scene.sc_07]\ntitle = \"抵京\"\nstory_time = { year = 1023, month = 5, day = 1 }\nfragments = []",
            "[scene.sc_07]\ntitle = \"抵京\"\nstory_time = { year = 1033, month = 5, day = 1 }\nfragments = [\"f_07\"]",
        ),
    )
    .unwrap();
    std::fs::write(
        book.paths.knowledge_dir().join("assertions.toml"),
        r#"[[assertion]]
id = "a_03"
subject = "c_shen"
predicate = "alive"
object = false
evidence = ["ev_03"]

[assertion.valid]
from = { year = 1024 }
"#,
    )
    .unwrap();
    let result = book.compile();
    let revived = time_diag(&result, "dead_character_revived").expect("死后出场应报 Error");
    assert_eq!(
        revived.loc.fragment.as_ref().map(|s| s.as_str()),
        Some("f_07")
    );
    let idx = result
        .diagnostics
        .0
        .iter()
        .position(|d| d.code.as_str() == "dead_character_revived")
        .unwrap();
    assert_eq!(result.diag_scenes[idx], vec!["sc_07".to_string()]);
    assert_eq!(time_issue_scenes(&result), set(&["sc_05", "sc_07"]));
}

/// 单条忽略后时间线与诊断面板同结论：忽略掉的问题不再落到场景上；恢复后回来
#[test]
fn ignored_time_issue_disappears_from_timeline_and_returns_on_restore() {
    let book = sample_book();
    let root = Path::new(&book.root);
    assert_eq!(book.time_issue_scenes(), set(&["sc_05"]));

    let result = book.compile();
    ignore_diagnostic(
        root,
        &ignore(&result, "scene_time_regression", "有意的先抑后扬"),
    )
    .unwrap();
    let result = book.compile();
    assert!(
        time_diag(&result, "scene_time_regression").is_none(),
        "诊断面板里消失"
    );
    assert!(time_issue_scenes(&result).is_empty(), "时间线里同样消失");
    assert_eq!(result.ignored_count, 1);
    assert_eq!(
        book.overview().reading[4].kind,
        StepKind::Backward,
        "排布不受忽略影响"
    );

    let list = story_studio_lib::diagnostic_ignore::list_ignores(root).unwrap();
    assert_eq!(list.entries.len(), 1);
    story_studio_lib::diagnostic_ignore::restore_ignore(root, &list.entries[0].id).unwrap();
    assert_eq!(
        book.time_issue_scenes(),
        set(&["sc_05"]),
        "恢复后问题回到时间线"
    );
}

/// 规则关闭后时间线不再展示该问题；重新打开后回来
#[test]
fn disabled_timeline_rule_silences_timeline_issues() {
    let book = sample_book();
    let root = Path::new(&book.root);
    assert_eq!(book.time_issue_scenes(), set(&["sc_05"]));

    set_rule_enabled(root, "timeline_checks", false).unwrap();
    assert!(
        book.time_issue_scenes().is_empty(),
        "规则关闭：时间线与面板都不报"
    );

    set_rule_enabled(root, "timeline_checks", true).unwrap();
    assert_eq!(book.time_issue_scenes(), set(&["sc_05"]));
}

/// 时间线与一致性检查对「时间回退」逐场景同结论：未标注的回退恰好就是
/// `scene_time_regression` 报出的场景，倒叙 / 同一时间 / 推进 / 未知都不报
#[test]
fn reading_steps_agree_with_regression_diagnostics() {
    let book = sample_book();
    // 再补几种边界：模糊标签 + 数值年、只有模糊标签、跨纪元标签
    std::fs::create_dir_all(book.paths.worldview_dir()).unwrap();
    std::fs::write(
        book.paths.worldview_timeline_toml(),
        "eras = [\"创世\", \"灵历\"]\n",
    )
    .unwrap();
    std::fs::write(
        book.paths.structure_toml(),
        format!(
            "{STRUCTURE}{}",
            r#"
[chapter.ch_09]
title = "第九章"
scenes = ["sc_09", "sc_10", "sc_11", "sc_12"]

[scene.sc_09]
title = "标签模糊但有年份"
story_time = { year = 1020, anchor = "某个雨夜" }
fragments = []

[scene.sc_10]
title = "只有模糊标签"
story_time = { anchor = "某个雪夜" }
fragments = []

[scene.sc_11]
title = "灵历"
story_time = { anchor = "灵历1年" }
fragments = []

[scene.sc_12]
title = "回到过去"
story_time = { year = 1000 }
fragments = []
"#
        )
        .replace(
            "chapters = [\"ch_01\", \"ch_02\", \"ch_03\"]",
            "chapters = [\"ch_01\", \"ch_02\", \"ch_03\", \"ch_09\"]",
        ),
    )
    .unwrap();

    let result = book.compile();
    let overview = book.overview();
    assert_eq!(overview.scenes.len(), 12);

    let reported: BTreeSet<String> = result
        .diagnostics
        .0
        .iter()
        .filter(|d| d.code.as_str() == "scene_time_regression")
        .filter_map(|d| d.loc.structure.as_ref().map(|s| s.as_str().to_string()))
        .collect();
    let unmarked_backward: BTreeSet<String> = overview
        .scenes
        .iter()
        .zip(&overview.reading)
        .filter(|(_, step)| step.kind == StepKind::Backward && !step.narrative)
        .map(|(scene, _)| scene.id.clone())
        .collect();
    assert_eq!(
        unmarked_backward, reported,
        "未标注的回退 = 诊断报出的场景，一一对应"
    );

    // 模糊标签 + 数值年：两边都按数值年比较（sc_09 = 1020 年，比前面的 1023-05-01 早 → 回退）
    assert_eq!(overview.scenes[8].time.kind, TimeKind::Numeric);
    assert_eq!(overview.reading[8].kind, StepKind::Backward);
    assert!(reported.contains("sc_09"));
    // 只有模糊标签：不可比，两边都跳过，不改变参照
    assert_eq!(overview.scenes[9].time.kind, TimeKind::Fuzzy);
    assert_eq!(overview.reading[9].kind, StepKind::Unknown);
    assert!(!reported.contains("sc_10"));
    // 跨纪元标签：灵历 1 年晚于全部纯数字年份
    assert_eq!(overview.reading[10].kind, StepKind::Forward);
    assert_eq!(overview.stats.latest.as_ref().unwrap().scene, "sc_11");
    assert_eq!(overview.reading[11].kind, StepKind::Backward);
    assert!(reported.contains("sc_12"));
}

// ---------------------------------------------------------------------------
// 时间编辑
// ---------------------------------------------------------------------------

/// 改时间后时间线重排、诊断跟着变；章节顺序与正文不动
#[test]
fn editing_time_reorders_timeline_without_touching_structure_or_text() {
    let book = sample_book();
    let before = std::fs::read_to_string(book.paths.structure_toml()).unwrap();
    let text_before = std::fs::read_to_string(book.paths.file_for_id("f_01").unwrap()).unwrap();
    assert_eq!(book.time_issue_scenes(), set(&["sc_05"]));

    // sc_05（1022，回退）挪到密信与抵京之间：不再回退，问题随之消失
    let stored =
        mutations::set_scene_story_time(&book.paths, "sc_05", Some("1023-4-15"), None).unwrap();
    assert_eq!(
        (stored.as_ref().unwrap().year, stored.as_ref().unwrap().day),
        (Some(1023), Some(15))
    );
    let overview = book.overview();
    // 密信只到月（1023 年 4 月），4 月 15 日落在它这个月里：先后未定——不再是回退
    assert_eq!(overview.reading[4].kind, StepKind::Undetermined);
    assert_eq!(overview.reading[4].prev.as_deref(), Some("sc_04"));
    assert_eq!(overview.reading[6].kind, StepKind::Forward);
    assert!(
        book.time_issue_scenes().is_empty(),
        "回退消失，问题随之消失"
    );
    let position = overview.story[3].scenes.clone();
    assert_eq!(position, vec![4], "故事顺序里 sc_05 紧跟密信之后");

    // 只改了那一场的 story_time：章节与场景顺序、片段归属、正文原样（按结构比，
    // 不比文本——保存会重排 TOML 排版）
    let shape_of = |text: &str| {
        let structure = story_project_format::StructureFile::from_toml_str(text).unwrap();
        let chapters: Vec<(String, Vec<String>)> = structure
            .book
            .chapters
            .iter()
            .map(|id| (id.clone(), structure.chapter[id].scenes.clone()))
            .collect();
        let fragments: Vec<(String, Vec<String>)> = structure
            .scene
            .iter()
            .map(|(id, sc)| (id.clone(), sc.fragments.clone()))
            .collect();
        (chapters, fragments)
    };
    let after = std::fs::read_to_string(book.paths.structure_toml()).unwrap();
    assert_eq!(shape_of(&after), shape_of(&before));
    assert_eq!(
        std::fs::read_to_string(book.paths.file_for_id("f_01").unwrap()).unwrap(),
        text_before,
        "正文一字不动"
    );

    // 再挪到 1024 年：成为全书最晚的时间，后面的抵京反而成了未标注的回退
    mutations::set_scene_story_time(&book.paths, "sc_05", Some("1024"), None).unwrap();
    let overview = book.overview();
    assert_eq!(overview.stats.latest.as_ref().unwrap().scene, "sc_05");
    assert_eq!(overview.reading[4].kind, StepKind::Forward);
    assert_eq!(overview.reading[6].kind, StepKind::Backward);
    assert_eq!(
        book.time_issue_scenes(),
        set(&["sc_07"]),
        "问题挪到新的回退场景上"
    );

    // 清除时间：回到未设置组
    let stored = mutations::set_scene_story_time(&book.paths, "sc_05", Some(""), None).unwrap();
    assert!(stored.is_none(), "全空不落表");
    let overview = book.overview();
    assert_eq!(overview.stats.unset, 2);
    assert!(overview.reading[4].kind == StepKind::Unknown);
    assert!(
        book.time_issue_scenes().is_empty(),
        "抵京重新与密信比较，不再回退"
    );
}

/// 时间锚与间隔互不影响；「同上」继承；非法输入不改盘
#[test]
fn set_story_time_merges_inherits_and_validates() {
    let book = Book::new(
        "编辑",
        r#"[book]
id = "b_root"
title = "编辑"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "甲"
story_time = { year = 1023, month = 3, gap = "3天" }
fragments = []

[scene.sc_b]
title = "乙"
fragments = []
"#,
    );
    let paths = &book.paths;

    // 只改间隔：时间锚留着
    let stored = mutations::set_scene_story_time(paths, "sc_a", None, Some("十年"))
        .unwrap()
        .unwrap();
    assert_eq!((stored.year, stored.month), (Some(1023), Some(3)));
    assert_eq!(stored.gap.as_deref(), Some("十年"));
    // 只改时间锚：间隔留着
    let stored = mutations::set_scene_story_time(paths, "sc_a", Some("1024-9"), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored.year, stored.month, stored.day),
        (Some(1024), Some(9), None)
    );
    assert_eq!(stored.gap.as_deref(), Some("十年"));
    // 历法标签：非数字按标签原样保存，数值字段一并换掉
    let stored = mutations::set_scene_story_time(paths, "sc_a", Some("灵历3217年"), Some(""))
        .unwrap()
        .unwrap();
    assert_eq!(stored.anchor.as_deref(), Some("灵历3217年"));
    assert_eq!((stored.year, stored.gap.as_deref()), (None, None));
    // 「同上」：沿用阅读序上一场景的时间锚，不继承间隔
    let stored = mutations::set_scene_story_time(paths, "sc_b", Some("同上"), None)
        .unwrap()
        .unwrap();
    assert_eq!(stored.anchor.as_deref(), Some("灵历3217年"));
    assert!(stored.gap.is_none());

    // 非法输入：报错且不写盘
    let before = std::fs::read_to_string(paths.structure_toml()).unwrap();
    let err = mutations::set_scene_story_time(paths, "sc_b", Some("1023-13"), None).unwrap_err();
    assert!(err.to_string().contains("月份无效"), "{err}");
    let err = mutations::set_scene_story_time(paths, "sc_b", None, None).unwrap_err();
    assert!(err.to_string().contains("至少提供"), "{err}");
    let err = mutations::set_scene_story_time(paths, "sc_missing", Some("1023"), None).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::StudioError::NotFound(_)),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(paths.structure_toml()).unwrap(),
        before
    );
}

/// 残缺的数值锚（年月日输入清掉年后拼出的 "-9" / "--"）当场报错，不当成历法标签收下：
/// 收下不会报错，场景的时间却从数值年悄悄变成「时间无法定位」。
/// 正经的历法标签不受影响。
#[test]
fn residual_numeric_anchors_are_rejected_not_stored_as_labels() {
    for bad in ["-9", "--", "-", "-1023-9"] {
        let err = mutations::parse_story_time(bad).unwrap_err();
        assert!(err.contains("年份须为数字"), "{bad}: {err}");
    }
    for label in ["灵历3217年", "公元前44年", "某个雨夜"] {
        assert_eq!(
            mutations::parse_story_time(label)
                .unwrap()
                .unwrap()
                .anchor
                .as_deref(),
            Some(label)
        );
    }

    let book = sample_book();
    let before = std::fs::read_to_string(book.paths.structure_toml()).unwrap();
    let err = mutations::set_scene_story_time(&book.paths, "sc_01", Some("-9"), None).unwrap_err();
    assert!(err.to_string().contains("年份须为数字"), "{err}");
    assert_eq!(
        std::fs::read_to_string(book.paths.structure_toml()).unwrap(),
        before
    );
    assert_eq!(book.overview().scenes[0].time.kind, TimeKind::Numeric);
}

/// 时间没变就不重写 structure.toml（表单原样点保存是常态）：重写既惊动文件监听，
/// 也会把作者手写的排版与注释抹成序列化器的输出
#[test]
fn setting_the_same_story_time_leaves_the_file_untouched() {
    let book = sample_book();
    let path = book.paths.structure_toml();
    let before = std::fs::read_to_string(&path).unwrap();
    assert!(before.contains("story_time = { year = 1023, month = 3 }"));

    // 同一个时间再存一次（数值写法不同、折算后相同）
    let stored = mutations::set_scene_story_time(&book.paths, "sc_01", Some("1023-3"), None)
        .unwrap()
        .unwrap();
    assert_eq!((stored.year, stored.month), (Some(1023), Some(3)));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        before,
        "同值不落盘"
    );

    // 只把间隔清掉（本就没有间隔）：仍然没有变化，不落盘
    mutations::set_scene_story_time(&book.paths, "sc_01", None, Some("")).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

    // 值真的变了才写
    let stored = mutations::set_scene_story_time(&book.paths, "sc_01", Some("1023-4"), None)
        .unwrap()
        .unwrap();
    assert_eq!(stored.month, Some(4));
    assert_ne!(std::fs::read_to_string(&path).unwrap(), before);

    // 场景不存在：报 NotFound，同样不落盘
    let after = std::fs::read_to_string(&path).unwrap();
    let err =
        mutations::set_scene_story_time(&book.paths, "sc_missing", Some("1023"), None).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::StudioError::NotFound(_)),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
}

/// 删除场景后索引与排布随之刷新，不残留幽灵场景
#[test]
fn deleting_scene_refreshes_timeline() {
    let book = sample_book();
    assert_eq!(book.overview().stats.total, 8);

    mutations::delete_scene(&book.paths, "sc_01").unwrap();

    let overview = book.overview();
    assert_eq!(overview.stats.total, 7);
    assert!(overview.scenes.iter().all(|s| s.id != "sc_01"));
    assert_eq!(overview.scenes[0].id, "sc_02", "阅读序下标重排");
    assert_eq!(overview.scenes[0].reading_index, 0);
    // 分组引用的下标都落在 scenes 里，且没有指向已删场景
    let referenced: Vec<usize> = overview
        .story
        .iter()
        .flat_map(|g| g.scenes.iter().copied())
        .collect();
    assert_eq!(referenced.len(), 7);
    assert!(referenced.iter().all(|&i| i < overview.scenes.len()));
    assert!(referenced.iter().all(|&i| overview.scenes[i].id != "sc_01"));
    let result = book.compile();
    assert!(result.diag_scenes.iter().flatten().all(|s| s != "sc_01"));
}

// ---------------------------------------------------------------------------
// 契约与规模
// ---------------------------------------------------------------------------

/// 时间线总览的 JSON 形态是桌面端 / CLI 的契约：字段 camelCase、分组引用下标
#[test]
fn overview_json_shape() {
    let book = sample_book();
    let json = serde_json::to_value(book.overview()).unwrap();
    assert_eq!(json["bookTitle"], "雨夜行");
    assert_eq!(json["stats"]["total"], 8);
    assert_eq!(json["stats"]["dated"], 6);
    assert_eq!(json["story"][0]["kind"], "dated");
    assert_eq!(json["story"][0]["time"]["label"], "1013 年");
    assert_eq!(json["story"][2]["scenes"], serde_json::json!([0, 1]));
    assert_eq!(json["story"][2]["gapDays"], 60);
    assert_eq!(json["story"][2]["gapExact"], false);
    assert_eq!(json["story"][5]["kind"], "unplaced");
    assert_eq!(json["story"][6]["kind"], "unset");
    assert_eq!(json["reading"][2]["kind"], "backward");
    assert_eq!(json["reading"][2]["narrative"], true);
    assert_eq!(json["reading"][2]["prev"], "sc_02");
    assert_eq!(json["reading"][2]["days"], -3347);
    assert_eq!(json["reading"][2]["exact"], false);
    assert_eq!(json["reading"][2]["large"], true);
    // 同一个「1023 年 3 月」：同月，不是同一时刻
    assert_eq!(json["reading"][1]["kind"], "same");
    assert_eq!(json["reading"][1]["precision"], "month");
    assert_eq!(json["scenes"][0]["time"]["kind"], "numeric");
    assert_eq!(json["scenes"][0]["time"]["ordinal"], 10_230_300);
    assert_eq!(
        json["scenes"][0]["appears"],
        serde_json::json!(["c_lin", "l_jiang"])
    );
    assert_eq!(
        json["scenes"][0]["mentioned"],
        serde_json::json!(["c_ghost"])
    );
    assert_eq!(json["scenes"][0]["chapterNo"], 1);
    assert_eq!(json["scenes"][0]["sceneNo"], 1);
    assert_eq!(json["scenes"][7]["time"]["kind"], "fuzzy");
    assert_eq!(json["scenes"][5]["time"]["kind"], "unset");
    // 时间覆盖的范围（日序号）：只到月的覆盖整月，未设置的没有
    let range = &json["scenes"][0]["time"]["range"];
    assert_eq!(
        (range["start"].is_i64(), range["end"].is_i64()),
        (true, true)
    );
    assert_ne!(range["start"], range["end"]);
    assert_eq!(json["scenes"][5]["time"]["range"], serde_json::Value::Null);
    assert_eq!(json["largeJumpDays"], 360);
    // 完整样例打印出来给前端对照（cargo test -- --nocapture）
    eprintln!("TIMELINE_OVERVIEW_JSON={json}");
}

/// 1000 场景（3000 片段）规模：构建 + 排布耗时在可交互范围内，且结果正确
#[test]
fn thousand_scene_project_builds_quickly() {
    let book = big_book(100, 10, 3);
    let started = Instant::now();
    let index = build_scene_index(&book.paths).unwrap();
    let built = started.elapsed();
    let started = Instant::now();
    let overview = timeline_overview(&index);
    let arranged = started.elapsed();
    eprintln!(
        "TIMELINE_1000: scenes={} fragments={} build={built:?} arrange={arranged:?}",
        overview.scenes.len(),
        overview
            .scenes
            .iter()
            .map(|s| s.fragment_count)
            .sum::<usize>(),
    );

    assert_eq!(overview.scenes.len(), 1000);
    assert_eq!(overview.stats.total, 1000);
    assert_eq!(overview.stats.dated, 1000);
    // 每场一个年份、越写越早：1000 个时间组按年份升序，正好是阅读序倒过来
    assert_eq!(overview.story.len(), 1000);
    assert!(overview
        .story
        .iter()
        .all(|g| g.kind == GroupKind::Dated && g.scenes.len() == 1));
    let ordered: Vec<usize> = overview
        .story
        .iter()
        .flat_map(|g| g.scenes.iter().copied())
        .collect();
    assert!(
        ordered.windows(2).all(|w| w[0] > w[1]),
        "故事顺序整体倒过来"
    );
    assert_eq!(overview.stats.earliest.as_ref().unwrap().scene, "sc_099_09");
    assert_eq!(overview.stats.latest.as_ref().unwrap().scene, "sc_000_00");
    assert_eq!(overview.reading[0].kind, StepKind::First);
    // 相邻两年、都只到年：确定是回退，但只能确定至少 1 天，够不上大跨度
    assert!(overview.reading[1..].iter().all(|s| {
        s.kind == StepKind::Backward && !s.narrative && s.days == Some(-1) && !s.large
    }));
    // 出场锚点逐场景汇总：3 段 × 2 个出场实体，去重后 2 个；只提及的不算
    assert!(overview.scenes.iter().all(|s| {
        s.appears == vec!["c_hero".to_string(), "c_shen".to_string()]
            && s.mentioned == vec!["c_ghost".to_string()]
    }));
    // 宽松上界：只防数量级退化（debug 构建下留足余量）
    assert!(
        built < std::time::Duration::from_secs(20),
        "建索引过慢：{built:?}"
    );
    assert!(
        arranged < std::time::Duration::from_secs(2),
        "排布过慢：{arranged:?}"
    );
    // 分组函数单独可用（热力图等复用方不走总览）
    assert_eq!(story_groups(&index.scenes).len(), overview.story.len());
}

/// 生成 chapters × scenes_per_chapter 个场景、每场 fragments 个片段的项目
fn big_book(chapters: usize, scenes_per_chapter: usize, fragments: usize) -> Book {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path(), "长篇").unwrap();
    let paths = ProjectPaths::new(dir.path());
    std::fs::create_dir_all(paths.fragments_dir()).unwrap();
    std::fs::create_dir_all(paths.characters_dir()).unwrap();
    for (id, name) in [("c_hero", "林川"), ("c_shen", "沈青")] {
        std::fs::write(
            paths.characters_dir().join(format!("{id}.toml")),
            format!("id = \"{id}\"\ndisplay_name = \"{name}\"\n"),
        )
        .unwrap();
    }
    let chapter_ids: Vec<String> = (0..chapters).map(|c| format!("ch_{c:03}")).collect();
    let mut structure = format!(
        "[book]\nid = \"b_root\"\ntitle = \"长篇\"\nchapters = [{}]\n\n",
        chapter_ids
            .iter()
            .map(|id| format!("\"{id}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut fragment_seq = 0usize;
    for (c, chapter_id) in chapter_ids.iter().enumerate() {
        let scene_ids: Vec<String> = (0..scenes_per_chapter)
            .map(|s| format!("sc_{c:03}_{s:02}"))
            .collect();
        structure.push_str(&format!(
            "[chapter.{chapter_id}]\ntitle = \"第{c}章\"\nscenes = [{}]\n\n",
            scene_ids
                .iter()
                .map(|id| format!("\"{id}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        for (s, scene_id) in scene_ids.iter().enumerate() {
            let fids: Vec<String> = (0..fragments)
                .map(|_| {
                    let id = format!("f_{fragment_seq:05}");
                    fragment_seq += 1;
                    id
                })
                .collect();
            // 时间越写越早：每场比上一场早一年
            let year = 2000 - (c * scenes_per_chapter + s);
            structure.push_str(&format!(
                "[scene.{scene_id}]\ntitle = \"场景 {c}-{s}\"\npov = \"c_hero\"\nsummary = \"第 {} 个场景的摘要\"\nstory_time = {{ year = {year} }}\nfragments = [{}]\n\n",
                c * scenes_per_chapter + s,
                fids.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(", ")
            ));
            for fid in &fids {
                std::fs::write(
                    paths.file_for_id(fid).unwrap(),
                    format!(
                        "---\nid: {fid}\nanchors:\n  - entity: c_hero\n    role: appears\n  - entity: c_shen\n    role: appears\n  - entity: c_ghost\n    role: mentioned\n---\n\n{}\n",
                        "正文段落。".repeat(200)
                    ),
                )
                .unwrap();
            }
        }
    }
    std::fs::write(paths.structure_toml(), structure).unwrap();
    let root = dir.path().display().to_string();
    Book {
        _dir: dir,
        root,
        paths,
    }
}

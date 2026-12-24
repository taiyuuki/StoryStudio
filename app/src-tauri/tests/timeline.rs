//! 桌面命令层：全书故事时间线的 Tauri 接线回归。
//!
//! 排布 / 统计 / 诊断归属等核心语义已在 studio-lib 覆盖；这里验证 Tauri
//! 薄封装的契约：三态参数搬运（缺失 = 不改 / 空串 = 清除）、DiagDto 的
//! 场景映射与时间旗标逐条对齐、写入只动 story_time 不动章节顺序与正文。
//! 直接调用命令函数（与 `#[tauri::command]` 生成的包装同签名）。

use story_project_format::structure_toml::StoryTimeDef;
use story_project_format::ProjectPaths;
use story_studio_app_lib::commands;
use story_studio_lib::mutations;
use story_studio_lib::{GroupKind, TimeKind, TimePrecisionInfo};

/// 通过命令建的最小项目：一章一景一片（时间编辑 / 清空回归用）
fn fresh_project(name: &str) -> (tempfile::TempDir, String, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), name).unwrap();
    let p = ProjectPaths::new(dir.path());
    let chapter = mutations::create_chapter(&p, "第一章").unwrap();
    let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
    let frag = mutations::create_fragment(&p, &scene, "雨落在窗上。").unwrap();
    let root = dir.path().display().to_string();
    (dir, root, chapter, scene, frag)
}

/// 直接写 structure.toml 的项目（时间线排布 / 编译诊断回归用）
fn structure_project(name: &str, structure: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), name).unwrap();
    let p = ProjectPaths::new(dir.path());
    std::fs::write(p.structure_toml(), structure).unwrap();
    let root = dir.path().display().to_string();
    (dir, root)
}

/// 两章三场：前两场同一时间，最后一场未设置
const SAME_TIME: &str = r#"[book]
id = "b_root"
title = "雨夜行"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_a", "sc_b"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_c"]

[scene.sc_a]
title = "渡口"
story_time = { year = 1023, month = 3 }
fragments = []

[scene.sc_b]
title = "同一夜"
story_time = { year = 1023, month = 3 }
fragments = []

[scene.sc_c]
title = "赴京"
fragments = []
"#;

/// 时间推进里夹一段未标注的回退，外加一个 pov 悬空的非时间问题
const REGRESSION: &str = r#"[book]
id = "b_root"
title = "回退"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_now", "sc_past", "sc_pov"]

[scene.sc_now]
title = "现在"
story_time = { year = 1024 }
fragments = []

[scene.sc_past]
title = "旧宅"
story_time = { year = 1022 }
fragments = []

[scene.sc_pov]
title = "来客"
pov = "c_ghost"
fragments = []
"#;

/// 空项目：时间线是空的而不是报错（新建书就能打开时间线面板）
#[test]
fn empty_project_has_an_empty_timeline() {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), "空书").unwrap();
    let root = dir.path().display().to_string();

    let overview = tauri::async_runtime::block_on(commands::timeline_overview(root)).unwrap();
    assert!(overview.scenes.is_empty(), "{:?}", overview.scenes);
    assert!(overview.story.is_empty());
    assert_eq!(overview.stats.total, 0);
    assert_eq!(overview.stats.dated, 0);
    assert_eq!(overview.stats.unset, 0);
}

/// 多场景项目：scenes 按阅读序；story 分组按时间升序、同时间成组、
/// 未设置时间的殿后；stats 与首尾时间点正确
#[test]
fn overview_orders_reading_and_story() {
    let (_dir, root) = structure_project("雨夜行", SAME_TIME);

    let overview = tauri::async_runtime::block_on(commands::timeline_overview(root)).unwrap();
    let ids: Vec<&str> = overview.scenes.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["sc_a", "sc_b", "sc_c"], "scenes 按阅读序");
    for (i, s) in overview.scenes.iter().enumerate() {
        assert_eq!(s.reading_index, i, "下标即 readingIndex");
    }

    // 同一晚的 sc_a / sc_b 成一组；未设置时间的 sc_c 合成一个组殿后
    assert_eq!(overview.story.len(), 2, "{:?}", overview.story);
    let dated = &overview.story[0];
    assert_eq!(dated.kind, GroupKind::Dated);
    assert_eq!(dated.scenes, vec![0, 1], "同序数成组，组内按阅读序");
    assert_eq!(
        dated.time.as_ref().map(|t| t.label.as_str()),
        Some("1023 年 3 月"),
        "组标签取组内第一个场景"
    );
    assert_eq!(dated.gap_days, None, "首个 dated 组没有间隔");
    let unset = &overview.story[1];
    assert_eq!(unset.kind, GroupKind::Unset);
    assert_eq!(unset.scenes, vec![2]);
    assert!(unset.time.is_none(), "未设置组不带时间");

    let stats = &overview.stats;
    assert_eq!(
        (stats.total, stats.dated, stats.unplaced, stats.unset),
        (3, 2, 0, 1)
    );
    let earliest = stats.earliest.as_ref().expect("有 dated 组就有最早");
    assert_eq!(
        (earliest.scene.as_str(), earliest.label.as_str()),
        ("sc_a", "1023 年 3 月")
    );
    let latest = stats.latest.as_ref().expect("有 dated 组就有最晚");
    assert_eq!(latest.scene, "sc_a");
}

/// 设置故事时间的完整往返：命令返回落盘值，get_scene 读回一致，
/// 时间线总览给出格式化标签与折算序数
#[test]
fn set_scene_story_time_round_trips_through_get_and_overview() {
    let (_dir, root, _chapter, scene, _frag) = fresh_project("往返");

    let set =
        commands::set_scene_story_time(root.clone(), scene.clone(), Some("1023-9-15".into()), None)
            .unwrap();
    assert_eq!(
        set,
        Some(StoryTimeDef {
            year: Some(1023),
            month: Some(9),
            day: Some(15),
            anchor: None,
            gap: None,
        })
    );

    let detail = commands::get_scene(root.clone(), scene.clone()).unwrap();
    assert_eq!(detail.story_time, set, "get_scene 读到的 story_time 一致");

    let overview = tauri::async_runtime::block_on(commands::timeline_overview(root)).unwrap();
    let entry = overview
        .scenes
        .iter()
        .find(|s| s.id == scene)
        .expect("场景应在索引里");
    assert_eq!(entry.time.kind, TimeKind::Numeric);
    assert_eq!(entry.time.precision, TimePrecisionInfo::Day);
    assert_eq!(entry.time.label, "1023 年 9 月 15 日");
    assert_eq!(
        (entry.time.year, entry.time.month, entry.time.day),
        (Some(1023), Some(9), Some(15))
    );
    assert!(entry.time.ordinal.is_some(), "数值日精度可比");
}

/// 三态边界：非法值报错且不落盘；场景不存在报错；空串清除后读回未设置
#[test]
fn set_scene_story_time_rejects_bad_input_and_clears() {
    let (_dir, root, _chapter, scene, _frag) = fresh_project("校验");
    let p = ProjectPaths::new(&root);
    commands::set_scene_story_time(root.clone(), scene.clone(), Some("1023-9-15".into()), None)
        .unwrap();

    // 非法月份（13）：Err 且 structure.toml 原样
    let before = std::fs::read_to_string(p.structure_toml()).unwrap();
    let err =
        commands::set_scene_story_time(root.clone(), scene.clone(), Some("1023-13".into()), None)
            .unwrap_err();
    assert!(err.contains("月份"), "错误应说明月份无效: {err}");
    let after = std::fs::read_to_string(p.structure_toml()).unwrap();
    assert_eq!(before, after, "非法输入不得落盘");

    // 场景不存在：Err 且指名场景
    let err = commands::set_scene_story_time(
        root.clone(),
        "sc_missing".into(),
        Some("1023-1-1".into()),
        None,
    )
    .unwrap_err();
    assert!(err.contains("sc_missing"), "{err}");

    // 清除（空串 = 清时间锚）：返回 None，get_scene 读回未设置
    let cleared =
        commands::set_scene_story_time(root.clone(), scene.clone(), Some(String::new()), None)
            .unwrap();
    assert_eq!(cleared, None);
    let detail = commands::get_scene(root, scene).unwrap();
    assert_eq!(detail.story_time, None, "清空后 story_time 为未设置");
}

/// compile_project 的 DiagDto 新字段：场景映射与诊断列表逐条对齐，
/// 时间旗标只挂在时间诊断码上（时间线视图据此挂接事件卡片）
#[test]
fn compile_diag_dto_carries_scene_mapping_and_time_flag() {
    let (_dir, root) = structure_project("回退", REGRESSION);

    let dto = commands::compile_project(root).unwrap();
    assert!(dto.ok, "{:?}", dto.error);

    // 时间相关：未标注回退的 Hint 落在时间回退的那个场景
    let regression = dto
        .diagnostics
        .iter()
        .find(|d| d.code == "scene_time_regression")
        .expect("未标注回退应报 Hint");
    assert!(regression.time_related);
    assert_eq!(
        regression.scenes,
        vec!["sc_past".to_string()],
        "回退提示挂在时间回退的场景上"
    );

    // 非时间相关：pov 悬空同样映射到其结构定位的场景，但不进时间线
    let orphan = dto
        .diagnostics
        .iter()
        .find(|d| d.code == "orphan_pov_target")
        .expect("pov 指向不存在的角色应报 orphan_pov_target");
    assert!(!orphan.time_related);
    assert_eq!(orphan.scenes, vec!["sc_pov".to_string()]);

    // 全列表不变式：每条诊断都带场景映射字段，旗标与核心判定一致
    for d in &dto.diagnostics {
        assert_eq!(
            d.time_related,
            story_studio_lib::timeline::is_time_diagnostic(&d.code),
            "{}",
            d.code
        );
    }
}

/// 时间编辑只动 story_time：章节的 scenes 数组与片段文件内容前后不变
#[test]
fn set_scene_story_time_touches_only_story_time() {
    let (_dir, root, chapter, scene, frag) = fresh_project("只动时间");
    let p = ProjectPaths::new(&root);

    let structure_before = std::fs::read_to_string(p.structure_toml()).unwrap();
    let frag_before = std::fs::read_to_string(p.file_for_id(&frag).unwrap()).unwrap();

    commands::set_scene_story_time(
        root.clone(),
        scene.clone(),
        Some("灵历三年".into()),
        Some("三天".into()),
    )
    .unwrap();

    let st_before = story_project_format::StructureFile::from_toml_str(&structure_before).unwrap();
    let st_after = story_project_format::StructureFile::from_toml_str(
        &std::fs::read_to_string(p.structure_toml()).unwrap(),
    )
    .unwrap();
    assert_eq!(
        st_before.chapter[&chapter].scenes, st_after.chapter[&chapter].scenes,
        "章节的 scenes 数组不动"
    );
    assert_eq!(
        st_before.scene[&scene].fragments, st_after.scene[&scene].fragments,
        "场景的片段列表不动"
    );
    assert_eq!(
        st_after.scene[&scene]
            .story_time
            .as_ref()
            .map(|d| d.anchor.as_deref()),
        Some(Some("灵历三年")),
        "story_time 确实写入（区别于什么都没发生）"
    );

    let frag_after = std::fs::read_to_string(p.file_for_id(&frag).unwrap()).unwrap();
    assert_eq!(frag_before, frag_after, "片段文件不动");
}

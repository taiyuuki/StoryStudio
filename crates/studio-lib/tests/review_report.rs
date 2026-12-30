//! review_report 入口 — 真实临时项目 → 报告产物
//!
//! 三条用例钉住入口的真实行为：
//! 1. 空结构项目（只有书名）：报告照常产出（统计全 0、暂无章节、暂无问题），
//!    全书 / 筛选两种范围与文件名后缀都成立
//! 2. 不存在的目录：错误按 `StudioError` 原样上抛、不产出半份报告
//! 3. 真实夹具（mutations 建章建景 + 故事时间回退）：编译链路走到审稿模型，
//!    报告含分布 / 清单 / 规则名与范围行；按模型回传的 key 做筛选报告，
//!    范围行、本范围统计与文件名后缀与全书口径衔接

use std::path::Path;

use story_project_format::init_project;
use story_studio_lib::mutations::{create_chapter, create_scene, set_scene_story_time};
use story_studio_lib::review_report::{render_report_markdown, review_report, ReportSelection};
use story_studio_lib::{review_overview, ProjectPaths};

/// 空结构临时项目：只有书名（init_project 落进 structure.toml），没有章节
fn temp_project(book_title: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), book_title).unwrap();
    tmp
}

#[test]
fn review_report_on_empty_project_renders_whole_book() {
    let tmp = temp_project("雨夜行");
    let dir: &Path = tmp.path();

    let report = review_report(dir, None).unwrap();
    assert_eq!(report.filename, "审稿报告-雨夜行.md");
    assert!(report.content.starts_with("# 《雨夜行》审稿报告"));
    assert!(report.content.contains("> 范围：全书（0 条）"));
    assert!(report.content.contains("暂无章节"));
    assert!(report.content.contains("暂无问题"));
    // 入口与纯函数同源：入口渲染的正文与直接渲染一致
    let overview = review_overview(dir).unwrap();
    assert_eq!(
        report.content,
        render_report_markdown(&overview, None),
        "入口与纯函数的渲染应逐字节一致"
    );
}

#[test]
fn review_report_on_empty_project_with_selection() {
    let tmp = temp_project("雨夜行");
    let dir: &Path = tmp.path();

    // 空筛选（可见 0 条）也应产出合法报告，文件名带筛选后缀
    let selection = ReportSelection {
        issue_keys: Vec::new(),
    };
    let report = review_report(dir, Some(&selection)).unwrap();
    assert_eq!(report.filename, "审稿报告-雨夜行-筛选0条.md");
    assert!(report
        .content
        .contains("> 范围：当前筛选结果（0 条，全书共 0 条）"));
    assert!(report.content.contains("暂无问题"));
}

#[test]
fn review_report_on_missing_directory_propagates_error() {
    // 结构 / 目录缺失时错误按 StudioError 原样上抛，不产出半份报告
    let tmp = temp_project("t");
    let mut missing = tmp.path().to_path_buf();
    missing.push("不存在的目录");

    let result = review_report(&missing, None);
    assert!(result.is_err(), "不存在的目录应报错，实际：{result:?}");
}

/// 一章两景：前一景 1024 年、后一景 1023 年 → `scene_time_regression` Hint
/// （`timeline_checks` 规则，展示名「时间线冲突」）
fn regression_fixture(dir: &Path) {
    let paths = ProjectPaths::new(dir);
    let ch = create_chapter(&paths, "第一章").unwrap();
    let sc1 = create_scene(&paths, &ch, "渡口", None).unwrap();
    let sc2 = create_scene(&paths, &ch, "码头", None).unwrap();
    set_scene_story_time(&paths, &sc1, Some("1024"), None).unwrap();
    set_scene_story_time(&paths, &sc2, Some("1023"), None).unwrap();
}

#[test]
fn review_report_on_real_fixture_renders_overview_and_selection() {
    let tmp = temp_project("雨夜行");
    regression_fixture(tmp.path());

    // 全书报告：范围行、分布与清单齐全，规则名按规则目录给出
    let report = review_report(tmp.path(), None).unwrap();
    assert_eq!(report.filename, "审稿报告-雨夜行.md");
    assert!(report.content.contains("> 范围：全书（1 条）"));
    assert!(report.content.contains("## 全书统计"));
    assert!(report.content.contains("## 问题分布"));
    assert!(report.content.contains("## 问题清单"));
    assert!(report.content.contains("时间线冲突"), "应含规则展示名");

    // 筛选报告：用模型回传的 key（与工作台可见键同源），范围行按命中数写
    let overview = review_overview(tmp.path()).unwrap();
    assert_eq!(overview.issues.len(), 1, "夹具应恰好报出一条问题");
    assert_eq!(overview.issues[0].code, "scene_time_regression");
    let selection = ReportSelection {
        issue_keys: vec![overview.issues[0].key.clone()],
    };
    let filtered = review_report(tmp.path(), Some(&selection)).unwrap();
    assert!(filtered
        .content
        .contains("> 范围：当前筛选结果（1 条，全书共 1 条）"));
    assert!(filtered.content.contains("## 本范围统计"));
    assert_eq!(filtered.filename, "审稿报告-雨夜行-筛选1条.md");
}

/// 稳定键纳入证据摘要后（返修 review-fix/key）：两条只有消息不同的同码问题
/// key 互异，报告只回传其中一条的 key 时清单只列那一条 —— 键冲突时这里会
/// 把两条全列出来
#[test]
fn report_selection_with_one_key_lists_only_that_issue() {
    let tmp = temp_project("雨夜行");
    let dir: &Path = tmp.path();
    let paths = story_studio_lib::ProjectPaths::new(dir);
    story_studio_lib::mutations::create_thread(&paths, "神秘信", "", "main", None, None, None)
        .unwrap();
    story_studio_lib::mutations::create_thread(&paths, "古盒", "", "main", None, None, None)
        .unwrap();

    let overview = review_overview(dir).unwrap();
    let unused: Vec<_> = overview
        .issues
        .iter()
        .filter(|i| i.code == "unused_thread")
        .collect();
    assert_eq!(unused.len(), 2, "夹具应报出两条未埋设 main 线索");

    // 只回传古盒一条的 key
    let selected = unused
        .iter()
        .find(|i| i.message.contains("古盒"))
        .expect("古盒应在清单里");
    let selection = ReportSelection {
        issue_keys: vec![selected.key.clone()],
    };
    let report = review_report(dir, Some(&selection)).unwrap();

    assert!(report.content.contains(&format!(
        "> 范围：当前筛选结果（1 条，全书共 {} 条）",
        overview.stats.counts.total
    )));
    let list = report.content.split("## 问题清单").nth(1).unwrap();
    let entries = list
        .lines()
        .filter(|l| l.starts_with("### ") && l.contains(". ["))
        .count();
    assert_eq!(entries, 1, "问题清单只列选中的那一条");
    assert!(report.content.contains("古盒"));
    assert!(
        !report.content.contains("神秘信"),
        "未选中的那条不得混进清单：{}",
        report.content
    );
}

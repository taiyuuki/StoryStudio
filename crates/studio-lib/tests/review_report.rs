//! review_report 入口 — 临时项目 → 报告产物
//!
//! 依赖 feat/review-model 的 `review_overview` 真实现（当前是占位，恒返回
//! 「审稿数据模型尚未实现」）：本用例在该实现合入前无法通过，先以 #[ignore]
//! 挂起（不挡 CI）；合入后运行下面的命令复验：
//!
//! ```sh
//! cargo test -p story-studio-lib --test review_report -- --ignored
//! ```

use std::path::Path;

use story_studio_lib::review_report::{review_report, ReportSelection};

/// 空结构临时项目：只有书名（init_project 落进 structure.toml），没有章节。
/// 报告应照常产出：统计全 0、暂无章节、暂无问题。
fn temp_project(book_title: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    story_project_format::init_project(tmp.path(), book_title).unwrap();
    tmp
}

#[test]
#[ignore = "等待 feat/review-model（review_overview）合入后复验：当前占位实现恒返回 Err"]
fn review_report_on_temp_project_renders_whole_book() {
    let tmp = temp_project("雨夜行");
    let dir: &Path = tmp.path();

    let report = review_report(dir, None).unwrap();
    assert_eq!(report.filename, "审稿报告-雨夜行.md");
    assert!(report.content.starts_with("# 《雨夜行》审稿报告"));
    assert!(report.content.contains("> 范围：全书（0 条）"));
    assert!(report.content.contains("暂无章节"));
    assert!(report.content.contains("暂无问题"));
}

#[test]
#[ignore = "等待 feat/review-model（review_overview）合入后复验：当前占位实现恒返回 Err"]
fn review_report_on_temp_project_with_selection() {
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
#[ignore = "等待 feat/review-model（review_overview）合入后复验：当前占位实现恒返回 Err"]
fn review_report_propagates_model_error() {
    // A 合入后本用例改回真实语义；现在钉住「入口错误原样上抛」这一契约的形状：
    // 占位实现的错误是 Config，合入前它是唯一预期错误。合入后若此处失败，
    // 应替换为对解析失败等真实错误路径的断言。
    let tmp = temp_project("t");
    let err = review_report(tmp.path(), None).unwrap_err();
    assert!(matches!(
        err,
        story_studio_lib::error::StudioError::Config(_)
    ));
}

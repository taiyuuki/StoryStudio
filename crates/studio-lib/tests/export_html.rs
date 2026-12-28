//! export_html 集成回归（RFC-0013）—— studio-lib 编排层
//!
//! HTML 渲染由 `story_exporter::HtmlExporter` 负责（feat/export-html-core），
//! 本套件验证编排行为：parse_project → HtmlExporter → ExportOutput 的参数
//! 传递、错误传播、选项透传与「导出是纯读操作」。

use std::path::Path;

use story_project_format::init::init_project;
use story_project_format::ProjectPaths;
use story_studio_lib::mutations::{self, EntityKind};

/// 搭一个最小项目：书《测试之书》、一章一景两段正文、一名角色。
/// 返回（tempdir 守卫、项目根）。
fn project() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path(), "测试之书").unwrap();
    let p = ProjectPaths::new(dir.path());
    let chapter = mutations::create_chapter(&p, "第一章 风起").unwrap();
    let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
    mutations::create_fragment(&p, &scene, "林风推开门，雨水顺着屋檐滴落。").unwrap();
    mutations::create_fragment(&p, &scene, "屋内烛火摇曳。").unwrap();
    mutations::create_entity(&p, EntityKind::Character, "林风").unwrap();
    let root = dir.path().to_path_buf();
    (dir, root)
}

/// 递归收集目录下所有常规文件：相对路径 → 内容字节（排序后可直接比对）
fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let path = entry.path();
            if path.is_dir() {
                walk(&path, &format!("{name}/"), out);
            } else if path.is_file() {
                out.push((name, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

// ---------------------------------------------------------------------------
// 1. 正常导出
// ---------------------------------------------------------------------------

#[test]
fn exports_html_with_book_chapter_and_body() {
    let (_dir, root) = project();
    let output = story_studio_lib::export_html(&root, false, false, false).unwrap();
    assert_eq!(output.filename, "manuscript.html");
    assert!(output.content.starts_with("<!DOCTYPE html>"));
    assert!(output.content.contains("测试之书"), "应含书名");
    assert!(output.content.contains("第一章 风起"), "应含章节标题");
    assert!(output.content.contains("林风推开门"), "应含正文");
    assert!(output.content.contains("屋内烛火摇曳"));
}

// ---------------------------------------------------------------------------
// 2. 选项透传：include_appendix / chapter_numbering
// ---------------------------------------------------------------------------

#[test]
fn include_appendix_switch_adds_character_appendix() {
    let (_dir, root) = project();
    let with = story_studio_lib::export_html(&root, true, false, false).unwrap();
    assert!(with.content.contains("附录：角色表"));

    let without = story_studio_lib::export_html(&root, false, false, false).unwrap();
    assert!(!without.content.contains("附录：角色表"));
}

#[test]
fn chapter_numbering_switch_adds_prefix() {
    let (_dir, root) = project();
    let numbered = story_studio_lib::export_html(&root, false, false, true).unwrap();
    assert!(numbered.content.contains("第1章"), "编号版应含「第1章」");

    let plain = story_studio_lib::export_html(&root, false, false, false).unwrap();
    assert!(!plain.content.contains("第1章"), "默认编号关闭");
}

// ---------------------------------------------------------------------------
// 3. 错误传播：不存在的目录 / 空目录
// ---------------------------------------------------------------------------

#[test]
fn missing_project_dir_is_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("不存在");
    let err = story_studio_lib::export_html(&missing, false, false, false).unwrap_err();
    assert!(matches!(err, story_studio_lib::StudioError::Parse { .. }));
}

#[test]
fn empty_dir_without_project_toml_is_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    let err = story_studio_lib::export_html(dir.path(), false, false, false).unwrap_err();
    assert!(matches!(err, story_studio_lib::StudioError::Parse { .. }));
}

// ---------------------------------------------------------------------------
// 4. Unicode 路径与标题
// ---------------------------------------------------------------------------

#[test]
fn unicode_project_dir_and_titles_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("中文 小说 目录");
    init_project(&root, "夜航书").unwrap();
    let p = ProjectPaths::new(&root);
    let chapter = mutations::create_chapter(&p, "第二章 潮 汐").unwrap();
    let scene = mutations::create_scene(&p, &chapter, "灯塔", None).unwrap();
    mutations::create_fragment(&p, &scene, "潮水漫过防波堤。").unwrap();

    let output = story_studio_lib::export_html(&root, false, false, false).unwrap();
    assert_eq!(output.filename, "manuscript.html");
    assert!(output.content.starts_with("<!DOCTYPE html>"));
    assert!(output.content.contains("夜航书"));
    assert!(output.content.contains("第二章 潮 汐"));
    assert!(output.content.contains("潮水漫过防波堤。"));
}

// ---------------------------------------------------------------------------
// 5. 导出是纯读操作：项目文件逐一不变
// ---------------------------------------------------------------------------

#[test]
fn export_does_not_modify_project_files() {
    let (_dir, root) = project();
    let before = snapshot(&root);
    assert!(!before.is_empty());

    story_studio_lib::export_html(&root, true, true, true).unwrap();

    assert_eq!(snapshot(&root), before, "导出前后项目文件必须逐字节一致");
    // 多次导出同样不得改动项目
    story_studio_lib::export_html(&root, false, false, false).unwrap();
    assert_eq!(snapshot(&root), before);
}

// ---------------------------------------------------------------------------
// 6. 空项目（init 后无章节）可导出，不 panic
// ---------------------------------------------------------------------------

#[test]
fn empty_project_exports_without_panic() {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path(), "空书").unwrap();
    let output = story_studio_lib::export_html(dir.path(), false, false, false).unwrap();
    assert_eq!(output.filename, "manuscript.html");
    assert!(output.content.starts_with("<!DOCTYPE html>"));
    assert!(output.content.contains("空书"));
}

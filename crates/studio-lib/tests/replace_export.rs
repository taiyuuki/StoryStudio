//! 验收场景 23：替换后 Markdown / TXT / HTML 导出（整本与按章）读到的都是磁盘上的
//! 最新正文，三种格式一致地反映替换结果；撤销后同样回到原文。导出没有缓存，替换
//! 事务直接写盘——这里把「替换 → 导出 → 撤销 → 导出」钉成回归。

use story_project_format::{init_project, ProjectPaths};
use story_studio_lib::replace_batch::{ExecuteOutcome, Selection, UndoOutcome};
use story_studio_lib::{export, mutations, replace, replace_engine};

const QUERY: &str = "林昭";
const REPLACED: &str = "沈昭";
const HITS: usize = 4;

/// 2 章 2 场景 2 片段：第一个片段里命中 3 处（同一片段多处），第二个片段 1 处
fn setup() -> (tempfile::TempDir, ProjectPaths) {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path(), "replace-export").unwrap();
    let paths = ProjectPaths::new(dir.path());
    let chapter = mutations::create_chapter(&paths, "第一章 雨夜").unwrap();
    let scene = mutations::create_scene(&paths, &chapter, "雨夜", None).unwrap();
    mutations::create_fragment(&paths, &scene, "林昭推开门，林昭看见林昭的剑。").unwrap();
    let chapter2 = mutations::create_chapter(&paths, "第二章").unwrap();
    let scene2 = mutations::create_scene(&paths, &chapter2, "第二天", None).unwrap();
    mutations::create_fragment(&paths, &scene2, "「林昭。」她说。").unwrap();
    (dir, paths)
}

fn options() -> replace_engine::MatchOptions {
    replace_engine::MatchOptions {
        query: QUERY.into(),
        replacement: REPLACED.into(),
        case_sensitive: true,
        regex: false,
    }
}

/// 五种导出各自的全文：整本 Markdown / TXT / HTML 与按章 Markdown / TXT
fn exported(root: &std::path::Path) -> Vec<(&'static str, String)> {
    let join = |files: Vec<story_studio_lib::ChapterFile>| {
        files
            .into_iter()
            .map(|f| f.content)
            .collect::<Vec<_>>()
            .join("\n")
    };
    vec![
        (
            "整本 Markdown",
            export::export_markdown(root, false, false, false)
                .unwrap()
                .content,
        ),
        (
            "整本 TXT",
            export::export_txt(root, false, false, false, false)
                .unwrap()
                .content,
        ),
        (
            "整本 HTML",
            export::export_html(root, false, false, false)
                .unwrap()
                .content,
        ),
        (
            "按章 Markdown",
            join(export::export_chapters_markdown(root, false, false, false).unwrap()),
        ),
        (
            "按章 TXT",
            join(export::export_chapters_txt(root, false, false, false, false).unwrap()),
        ),
    ]
}

/// 每种导出里旧名恰好 `old` 处、新名恰好 `new` 处
fn assert_counts(root: &std::path::Path, stage: &str, old: usize, new: usize) {
    for (name, content) in exported(root) {
        assert_eq!(
            content.matches(QUERY).count(),
            old,
            "{stage}：{name} 里旧名出现次数不对"
        );
        assert_eq!(
            content.matches(REPLACED).count(),
            new,
            "{stage}：{name} 里新名出现次数不对"
        );
    }
}

#[test]
fn exports_reflect_replaced_text_after_batch_and_after_undo() {
    let (dir, _paths) = setup();
    let root = dir.path();
    assert_counts(root, "替换前", HITS, 0);

    let plan = replace::preview(root, &options(), &replace_engine::ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, HITS);
    assert_eq!(plan.summary.changed_fragments, 2);

    let batch_id = match replace::execute(root, &plan.plan_id, &Selection::All).unwrap() {
        ExecuteOutcome::Applied { batch, .. } => batch.id,
        other => panic!("期望 Applied，得到 {other:?}"),
    };
    assert_counts(root, "替换后", 0, HITS);

    match replace::undo(root, &batch_id).unwrap() {
        UndoOutcome::Undone { .. } => {}
        other => panic!("期望 Undone，得到 {other:?}"),
    }
    assert_counts(root, "撤销后", HITS, 0);
}

/// 部分勾选：没勾的片段保持原样，导出里新旧名并存且次数精确
#[test]
fn partial_selection_shows_both_names_in_exports() {
    let (dir, _paths) = setup();
    let root = dir.path();

    let plan = replace::preview(root, &options(), &replace_engine::ReplaceScope::All).unwrap();
    // 只替换阅读顺序最后一个片段里的那一处
    let last_fragment = plan.fragments.last().unwrap().fragment_id.clone();
    let selected: Vec<String> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == last_fragment)
        .map(|m| m.id.clone())
        .collect();
    assert_eq!(selected.len(), 1);

    let outcome =
        replace::execute(root, &plan.plan_id, &Selection::Matches { ids: selected }).unwrap();
    match outcome {
        ExecuteOutcome::Applied { batch, .. } => assert_eq!(batch.total_matches, 1),
        other => panic!("期望 Applied，得到 {other:?}"),
    }
    assert_counts(root, "部分替换后", HITS - 1, 1);
}

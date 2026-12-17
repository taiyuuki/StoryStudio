//! 手动合并的输入稿与结果是三份不同的正文。
use story_project_format::{FragmentFile, ProjectPaths};
use story_studio_lib::history;
use story_studio_lib::mutations::{self, ConflictChoice, FragmentResolve};

fn restored_inputs(local: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), "merge").unwrap();
    let paths = ProjectPaths::new(dir.path());
    let chapter = mutations::create_chapter(&paths, "第一章").unwrap();
    let scene = mutations::create_scene(&paths, &chapter, "雨夜", None).unwrap();
    let id = mutations::create_fragment(&paths, &scene, "C").unwrap();
    let result = mutations::resolve_fragment_conflict_with_original(
        &paths,
        &id,
        Some(&scene),
        ConflictChoice::Merge,
        "M",
        Some("C\n"),
        Some(local),
    )
    .unwrap();
    assert!(matches!(result, FragmentResolve::Resolved { body: Some(body) } if body == "M\n"));
    let read = || {
        FragmentFile::parse(&std::fs::read_to_string(paths.file_for_id(&id).unwrap()).unwrap())
            .unwrap()
            .text
    };
    assert_eq!(read(), "M\n");
    let mut restored = Vec::new();
    for version in history::list_versions(&paths, &id).unwrap() {
        history::restore_version(&paths, &id, version.timestamp).unwrap();
        restored.push(read());
    }
    restored.sort();
    restored
}

#[test]
fn manual_merge_restores_both_inputs() {
    assert_eq!(restored_inputs("L"), ["C\n", "L\n"]);
}

#[test]
fn original_markdown_indentation_survives_merge() {
    assert_eq!(restored_inputs("    L\n"), ["    L\n", "C\n"]);
}

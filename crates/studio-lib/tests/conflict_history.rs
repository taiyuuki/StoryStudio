//! 冲突解决 × 版本历史 跨功能回归 — 解决冲突留下的快照必须可恢复。
//!
//! 桌面冲突对话框（write_fragment / resolve_fragment_conflict）落盘前把
//! 本地稿与磁盘稿都强制留进版本历史；本测试保证这条承诺兑现：
//! 两稿都能 restore 回来，接受删除后凭 tombstone 挂回原场景。

use story_project_format::{FragmentFile, ProjectPaths, StructureFile};
use story_studio_lib::mutations::{self, ConflictChoice, FragmentResolve};
use story_studio_lib::{history, journal};

fn temp_project() -> (tempfile::TempDir, ProjectPaths) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), "conflict-history-test").unwrap();
    let paths = ProjectPaths::new(dir.path());
    (dir, paths)
}

fn scene_id(paths: &ProjectPaths) -> String {
    let id = mutations::create_chapter(paths, "第一章").unwrap();
    mutations::create_scene(paths, &id, "雨夜", None).unwrap()
}

fn external_write(paths: &ProjectPaths, id: &str, body: &str) {
    std::fs::write(
        paths.file_for_id(id).unwrap(),
        format!("---\nid: {id}\n---\n\n{body}"),
    )
    .unwrap();
}

fn disk_body(paths: &ProjectPaths, id: &str) -> String {
    FragmentFile::parse(&std::fs::read_to_string(paths.file_for_id(id).unwrap()).unwrap())
        .unwrap()
        .text
}

fn version_bodies(paths: &ProjectPaths, id: &str) -> Vec<(u64, String)> {
    history::list_versions(paths, id)
        .unwrap()
        .into_iter()
        .map(|v| {
            let body = FragmentFile::parse(&history::read_version(paths, id, v.timestamp).unwrap())
                .unwrap()
                .text;
            (v.timestamp, body)
        })
        .collect()
}

#[test]
fn conflict_snapshots_are_restorable() {
    let (_dir, paths) = temp_project();
    let scene = scene_id(&paths);
    let id = mutations::create_fragment(&paths, &scene, "夜雨敲窗，他提灯走过长巷。").unwrap();
    external_write(&paths, &id, "外部改写\n");

    // 本地稿覆盖磁盘：决策前两稿都留底
    let reply = mutations::resolve_fragment_conflict(
        &paths,
        &id,
        Some(&scene),
        ConflictChoice::KeepLocal,
        "本地定稿",
        Some("外部改写\n"),
    )
    .unwrap();
    let FragmentResolve::Resolved { body: Some(body) } = reply else {
        panic!("keep_local 应当落盘成功");
    };
    assert_eq!(body, "本地定稿\n");
    assert_eq!(disk_body(&paths, &id), "本地定稿\n");

    // 两稿都可读出，且都能 restore 回来
    let mut versions = version_bodies(&paths, &id);
    versions.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(
        versions.iter().map(|(_, b)| b.as_str()).collect::<Vec<_>>(),
        vec!["外部改写\n", "本地定稿\n"],
        "磁盘稿与本地稿各留一版"
    );
    let ts_of_disk = versions[0].0;
    let restored = history::restore_version(&paths, &id, ts_of_disk).unwrap();
    assert_eq!(restored.body, "外部改写\n");
    assert_eq!(disk_body(&paths, &id), "外部改写\n");
    assert_eq!(
        restored.reattach,
        history::ReattachStatus::AlreadyRegistered,
        "普通回滚不动结构"
    );
    // 恢复前当前内容（本地定稿）已自动留底，恢复本身可再撤销
    assert!(version_bodies(&paths, &id)
        .iter()
        .any(|(_, b)| b == "本地定稿\n"));
}

#[test]
fn accept_delete_then_restore_reattaches_scene() {
    let (_dir, paths) = temp_project();
    let scene = scene_id(&paths);
    let id = mutations::create_fragment(&paths, &scene, "被删后仍要可找回的一段。").unwrap();
    let history_dir = paths.root().join(".novelstudio").join("history").join(&id);

    // 外部删除片段文件 → 冲突（disk=None）→ 接受删除（本地稿 = 编辑器里的原文）
    std::fs::remove_file(paths.file_for_id(&id).unwrap()).unwrap();
    let reply = mutations::resolve_fragment_conflict(
        &paths,
        &id,
        Some(&scene),
        ConflictChoice::TakeDisk,
        "被删后仍要可找回的一段。",
        None,
    )
    .unwrap();
    assert!(matches!(reply, FragmentResolve::Resolved { body: None }));
    assert!(!paths.file_for_id(&id).unwrap().exists(), "不静默重建孤儿");
    let structure = StructureFile::from_toml_str(
        &std::fs::read_to_string(paths.structure_toml()).unwrap(),
    )
    .unwrap();
    assert!(
        !structure
            .scene
            .get(&scene)
            .unwrap()
            .fragments
            .contains(&id),
        "阅读序摘掉引用"
    );
    // 删除事实有据可查：本地稿快照 + 删除归属（tombstone）+ 取证日志
    assert_eq!(version_bodies(&paths, &id).len(), 1, "本地稿留底");
    let tombstone = std::fs::read_to_string(history_dir.join("deleted.toml")).unwrap();
    assert!(tombstone.contains(&format!("scene = {scene:?}")));
    let log = std::fs::read_to_string(journal::journal_path(paths.root())).unwrap();
    assert!(log.contains("conflict_snapshot"));
    assert!(log.contains("conflict_accept_delete"));

    // 从版本历史恢复：文件回来，并凭 tombstone 挂回原场景，记录随后清除
    let ts = version_bodies(&paths, &id)[0].0;
    let restored = history::restore_version(&paths, &id, ts).unwrap();
    assert_eq!(restored.body, "被删后仍要可找回的一段。\n");
    assert_eq!(
        restored.reattach,
        history::ReattachStatus::Reattached {
            scene_id: scene.clone(),
            position: 0,
        }
    );
    assert_eq!(disk_body(&paths, &id), "被删后仍要可找回的一段。\n");
    let structure = StructureFile::from_toml_str(
        &std::fs::read_to_string(paths.structure_toml()).unwrap(),
    )
    .unwrap();
    assert!(structure.scene.get(&scene).unwrap().fragments.contains(&id));
    assert!(!history_dir.join("deleted.toml").exists(), "挂回成功后清除记录");
}

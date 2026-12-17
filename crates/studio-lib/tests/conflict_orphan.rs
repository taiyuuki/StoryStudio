//! 冲突解决 × 删除归属 / 挂回失败 回归（#8/F8）。
//!
//! ① 接受删除时，归属记录（tombstone）写不进去就必须中止：摘除阅读序引用
//!    依赖这份记录才能在恢复时挂回，否则还原出的是没有归属的孤儿。
//! ② 原场景与文件都已删除时选择「保留本地」：正文写出但挂不回阅读序，
//!    必须显式报告失败和正文位置，不能报成「已解决」。

use story_project_format::{FragmentFile, ProjectPaths, StructureFile};
use story_studio_lib::mutations::{self, ConflictChoice};
use story_studio_lib::{history, journal};

fn temp_project() -> (tempfile::TempDir, ProjectPaths) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), "conflict-orphan-test").unwrap();
    let paths = ProjectPaths::new(dir.path());
    (dir, paths)
}

fn scene_with_fragment(paths: &ProjectPaths) -> (String, String) {
    let chapter = mutations::create_chapter(paths, "第一章").unwrap();
    let scene = mutations::create_scene(paths, &chapter, "雨夜", None).unwrap();
    let id = mutations::create_fragment(paths, &scene, "被删后仍要可找回的一段。").unwrap();
    (scene, id)
}

fn history_dir(paths: &ProjectPaths, id: &str) -> std::path::PathBuf {
    paths.root().join(".novelstudio").join("history").join(id)
}

fn structure(paths: &ProjectPaths) -> StructureFile {
    StructureFile::from_toml_str(&std::fs::read_to_string(paths.structure_toml()).unwrap()).unwrap()
}

fn version_bodies(paths: &ProjectPaths, id: &str) -> Vec<String> {
    history::list_versions(paths, id)
        .unwrap()
        .into_iter()
        .map(|v| {
            FragmentFile::parse(&history::read_version(paths, id, v.timestamp).unwrap())
                .unwrap()
                .text
        })
        .collect()
}

fn disk_body(paths: &ProjectPaths, id: &str) -> String {
    FragmentFile::parse(&std::fs::read_to_string(paths.file_for_id(id).unwrap()).unwrap())
        .unwrap()
        .text
}

/// ① 归属记录写不进（deleted.toml 被同名目录占住）→ 接受删除必须中止，
/// 阅读序引用原样保留；本地稿仍已留底。
#[test]
fn accept_delete_aborts_when_tombstone_cannot_persist() {
    let (_dir, paths) = temp_project();
    let (scene, id) = scene_with_fragment(&paths);
    std::fs::remove_file(paths.file_for_id(&id).unwrap()).unwrap();
    let dir = history_dir(&paths, &id);
    std::fs::create_dir_all(dir.join("deleted.toml")).unwrap();

    let reply = mutations::resolve_fragment_conflict(
        &paths,
        &id,
        Some(&scene),
        ConflictChoice::TakeDisk,
        "被删后仍要可找回的一段。",
        None,
    );
    let err = reply.expect_err("归属写不进去就不能摘除引用");
    assert!(
        err.to_string().contains("deleted.toml"),
        "错误要指出归属记录位置: {err}"
    );

    let st = structure(&paths);
    assert!(
        st.scene[&scene].fragments.contains(&id),
        "引用未摘除，仍可凭结构找回"
    );
    assert!(!paths.file_for_id(&id).unwrap().exists(), "不静默重建孤儿");
    assert_eq!(
        version_bodies(&paths, &id),
        vec!["被删后仍要可找回的一段。\n"],
        "本地稿已留底"
    );
    let log = std::fs::read_to_string(journal::journal_path(paths.root())).unwrap();
    assert!(
        !log.contains("conflict_accept_delete"),
        "未记接受删除: {log}"
    );
    assert!(
        log.contains("conflict_disk_deleted"),
        "磁盘缺失事实仍记日志"
    );
}

/// ② 原场景与文件都已删除，选择「保留本地」：正文写出了，但挂不回阅读序，
/// 必须报失败并给出正文位置，不能报成「已解决」。
#[test]
fn keep_local_with_scene_gone_reports_orphan_and_body_location() {
    let (_dir, paths) = temp_project();
    let (scene, id) = scene_with_fragment(&paths);
    // 应用内删掉整个场景：片段级联删除、阅读序里再无归属
    mutations::delete_scene(&paths, &scene).unwrap();
    assert!(!paths.file_for_id(&id).unwrap().exists());

    let reply = mutations::resolve_fragment_conflict(
        &paths,
        &id,
        Some(&scene),
        ConflictChoice::KeepLocal,
        "我的稿",
        None,
    );
    let err = reply.expect_err("挂不回阅读序就不能报已解决");
    let msg = err.to_string();
    let frag = paths.file_for_id(&id).unwrap();
    assert!(
        msg.contains(&frag.display().to_string()),
        "要告知正文位置: {msg}"
    );
    assert!(msg.contains(&scene), "要指出无法挂回的原因: {msg}");

    assert_eq!(disk_body(&paths, &id), "我的稿\n", "正文确实写出，未丢");
    assert!(
        !structure(&paths).scene.contains_key(&scene),
        "结构不被静默改动"
    );
    assert!(
        version_bodies(&paths, &id).contains(&"我的稿\n".to_string()),
        "本地稿留底"
    );
}

/// 对照：原场景仍在时，保留本地照常挂回并报已解决。
#[test]
fn keep_local_with_scene_intact_still_resolves() {
    let (_dir, paths) = temp_project();
    let (scene, id) = scene_with_fragment(&paths);
    std::fs::remove_file(paths.file_for_id(&id).unwrap()).unwrap();
    let reply = mutations::resolve_fragment_conflict(
        &paths,
        &id,
        Some(&scene),
        ConflictChoice::KeepLocal,
        "我的稿",
        None,
    )
    .unwrap();
    assert!(
        matches!(reply, mutations::FragmentResolve::Resolved { body: Some(b) } if b == "我的稿\n")
    );
    assert!(structure(&paths).scene[&scene].fragments.contains(&id));
}

/// 调用方不知道场景（scene_id=None）时，归属从阅读序里的实际位置补记；
/// 摘除后凭它仍能挂回原位。
#[test]
fn accept_delete_without_scene_id_records_ownership_from_structure() {
    let (_dir, paths) = temp_project();
    let chapter = mutations::create_chapter(&paths, "第一章").unwrap();
    let scene = mutations::create_scene(&paths, &chapter, "雨夜", None).unwrap();
    let first = mutations::create_fragment(&paths, &scene, "第一段。").unwrap();
    let id = mutations::create_fragment(&paths, &scene, "第二段，被外部删掉。").unwrap();
    std::fs::remove_file(paths.file_for_id(&id).unwrap()).unwrap();

    let reply = mutations::resolve_fragment_conflict(
        &paths,
        &id,
        None,
        ConflictChoice::TakeDisk,
        "第二段，被外部删掉。",
        None,
    )
    .unwrap();
    assert!(matches!(
        reply,
        mutations::FragmentResolve::Resolved { body: None }
    ));
    assert_eq!(
        structure(&paths).scene[&scene].fragments,
        vec![first.clone()],
        "只摘掉这一段"
    );
    let tombstone = std::fs::read_to_string(history_dir(&paths, &id).join("deleted.toml")).unwrap();
    assert!(
        tombstone.contains(&format!("scene = {scene:?}")) && tombstone.contains("position = 1"),
        "{tombstone}"
    );

    let ts = history::list_versions(&paths, &id).unwrap()[0].timestamp;
    let restored = history::restore_version(&paths, &id, ts).unwrap();
    assert_eq!(
        restored.reattach,
        history::ReattachStatus::Reattached {
            scene_id: scene.clone(),
            position: 1
        }
    );
}

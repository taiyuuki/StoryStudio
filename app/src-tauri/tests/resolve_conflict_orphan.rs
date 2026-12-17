//! 桌面命令层：冲突解决的归属/挂回失败必须以 `Err(String)` 到达前端
//! （前端据此判「处理失败」、保留草稿），不能落成 `resolved`。
//!
//! 对应 studio-lib 的 conflict_orphan 回归；直接调用命令函数（与
//! `#[tauri::command]` 生成的包装同签名）。

use story_project_format::ProjectPaths;
use story_studio_lib::mutations;

fn project() -> (tempfile::TempDir, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), "冲突归属测试").unwrap();
    let p = ProjectPaths::new(dir.path());
    let chapter = mutations::create_chapter(&p, "第一章").unwrap();
    let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
    let id = mutations::create_fragment(&p, &scene, "A").unwrap();
    let root = dir.path().display().to_string();
    (dir, root, scene, id)
}

#[test]
fn orphaned_keep_local_is_an_error_naming_the_body_location() {
    let (_dir, root, scene, id) = project();
    let p = ProjectPaths::new(&root);
    mutations::delete_scene(&p, &scene).unwrap();
    let reply = story_studio_app_lib::commands::resolve_fragment_conflict(
        root.clone(),
        id.clone(),
        Some(scene.clone()),
        "keep_local".into(),
        "我的稿".into(),
        None,
        None,
    );
    let err = reply.expect_err("挂不回阅读序不能报 resolved");
    let frag = p.file_for_id(&id).unwrap();
    assert!(err.contains(&frag.display().to_string()), "{err}");
    assert!(err.contains(&scene), "{err}");
    assert_eq!(
        story_project_format::FragmentFile::parse(&std::fs::read_to_string(&frag).unwrap())
            .unwrap()
            .text,
        "我的稿\n",
        "正文已写出"
    );
}

#[test]
fn accept_delete_without_persisted_tombstone_keeps_reference() {
    let (_dir, root, scene, id) = project();
    let p = ProjectPaths::new(&root);
    std::fs::remove_file(p.file_for_id(&id).unwrap()).unwrap();
    std::fs::create_dir_all(
        p.root()
            .join(".novelstudio")
            .join("history")
            .join(&id)
            .join("deleted.toml"),
    )
    .unwrap();
    let reply = story_studio_app_lib::commands::resolve_fragment_conflict(
        root.clone(),
        id.clone(),
        Some(scene.clone()),
        "take_disk".into(),
        String::new(),
        None,
        None,
    );
    let err = reply.expect_err("归属写不进去不能报 resolved");
    assert!(err.contains("deleted.toml"), "{err}");
    // get_scene 会隐去文件缺失的片段，直接核对阅读序文件
    let st = story_project_format::StructureFile::from_toml_str(
        &std::fs::read_to_string(p.structure_toml()).unwrap(),
    )
    .unwrap();
    assert_eq!(
        st.scene[&scene].fragments,
        vec![id.clone()],
        "阅读序引用保留"
    );
    assert!(!p.file_for_id(&id).unwrap().exists(), "不静默重建孤儿");
}

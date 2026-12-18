//! 桌面命令层回归 #8/F9：接受删除后，片段从场景里消失，桌面凭
//! tombstone + 版本历史仍要能列出并恢复——找回入口不能依赖片段
//! 还挂在某个 FragmentBlock 上。直接调用命令函数（与
//! `#[tauri::command]` 生成的包装同签名）。

use story_project_format::ProjectPaths;
use story_studio_lib::mutations;

fn project(name: &str) -> (tempfile::TempDir, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), name).unwrap();
    let p = ProjectPaths::new(dir.path());
    let chapter = mutations::create_chapter(&p, "第一章").unwrap();
    let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
    let id = mutations::create_fragment(&p, &scene, "A").unwrap();
    let root = dir.path().display().to_string();
    (dir, root, scene, id)
}

/// 单片段场景接受删除：唯一片段已删，列表仍给出场景与位置，
/// 按版本恢复后片段回到场景、不再留在找回列表里（重开项目同理——
/// 列表读的是磁盘上的 tombstone 与版本目录，不依赖内存状态）。
#[test]
fn accepted_delete_is_listed_and_restorable() {
    let (_dir, root, scene, id) = project("找回测试");
    let p = ProjectPaths::new(&root);

    // 外部删除片段文件 → 冲突 → 接受删除
    std::fs::remove_file(p.file_for_id(&id).unwrap()).unwrap();
    let reply = story_studio_app_lib::commands::resolve_fragment_conflict(
        root.clone(),
        id.clone(),
        Some(scene.clone()),
        "take_disk".into(),
        "本地草稿".into(),
        None,
        None,
    );
    assert!(reply.is_ok(), "接受删除应成功: {reply:?}");
    let after = story_studio_app_lib::commands::get_scene(root.clone(), scene.clone()).unwrap();
    assert!(after.fragments.is_empty(), "场景片段应已清空");

    // 找回列表：凭 tombstone 给出归属，凭版本目录给出最新一版
    let listed = story_studio_app_lib::commands::deleted_fragments(root.clone()).unwrap();
    assert_eq!(listed.len(), 1, "唯一已删片段应列出: {listed:?}");
    let entry = &listed[0];
    assert_eq!(entry.fragment_id, id);
    assert_eq!(entry.scene_id, scene);
    assert_eq!(entry.position, 0);
    let ts = entry.latest.timestamp;

    // 恢复：片段回到场景原位，列表随之清空
    let frag =
        story_studio_app_lib::commands::fragment_restore_version(root.clone(), id.clone(), ts)
            .unwrap();
    assert_eq!(frag.text.trim(), "本地草稿");
    let restored = story_studio_app_lib::commands::get_scene(root.clone(), scene).unwrap();
    assert_eq!(restored.fragments.len(), 1);
    assert_eq!(restored.fragments[0].id, id);
    let relisted = story_studio_app_lib::commands::deleted_fragments(root).unwrap();
    assert!(
        relisted.is_empty(),
        "恢复后不再出现在找回列表: {relisted:?}"
    );
}

/// 列表按项目根隔离：A 书的已删片段不会出现在 B 书的找回列表；
/// 片段仍挂在阅读序里时即便留有 tombstone 也不列出（#19 留下的
/// stale 记录），不给在用片段安「已删」入口。
#[test]
fn listing_is_project_scoped_and_skips_live_fragments() {
    let (_dir, root, scene, id) = project("甲书");
    let (_dir_b, root_b, _scene_b, id_b) = project("乙书");
    let p = ProjectPaths::new(&root);

    std::fs::remove_file(p.file_for_id(&id).unwrap()).unwrap();
    let reply = story_studio_app_lib::commands::resolve_fragment_conflict(
        root.clone(),
        id.clone(),
        Some(scene.clone()),
        "take_disk".into(),
        String::new(),
        None,
        None,
    );
    assert!(reply.is_ok(), "接受删除应成功: {reply:?}");

    // A 书列出自己的已删片段，B 书看不见它
    let a = story_studio_app_lib::commands::deleted_fragments(root).unwrap();
    assert_eq!(a.iter().map(|d| &d.fragment_id).collect::<Vec<_>>(), [&id]);
    let b = story_studio_app_lib::commands::deleted_fragments(root_b.clone()).unwrap();
    assert!(
        b.iter().all(|d| d.fragment_id != id),
        "A 书片段不落进 B 书列表: {b:?}"
    );

    // 片段仍在阅读序（B 书自己新建的）＋ 有版本 ＋ 残留 tombstone：不列出
    let pb = ProjectPaths::new(&root_b);
    story_studio_lib::history::force_snapshot(&pb, &id_b);
    story_studio_lib::history::write_tombstone(&pb, &id_b, &_scene_b, 0);
    let live = story_studio_app_lib::commands::deleted_fragments(root_b.clone()).unwrap();
    assert!(
        live.iter().all(|d| d.fragment_id != id_b),
        "仍在场景里的片段不列为已删: {live:?}"
    );
}

//! 版本历史完整性回归（#8/F7）：异常目录下强制留档仍可读。
//!
//! 覆盖三种目录输入：20 个未来时间戳的快照、连续双份快照、
//! `deleted.toml` 是目录。承诺：修剪不删刚写且可读的快照；读取不因
//! 单个坏条目整体失败；错误传到调用方；成功回执对应的快照确实可读。

use story_project_format::ProjectPaths;
use story_studio_lib::{history, journal};

fn temp_project() -> (tempfile::TempDir, ProjectPaths) {
    let dir = tempfile::tempdir().unwrap();
    story_project_format::init_project(dir.path(), "history-integrity-test").unwrap();
    let paths = ProjectPaths::new(dir.path());
    (dir, paths)
}

fn history_dir(paths: &ProjectPaths, id: &str) -> std::path::PathBuf {
    paths.root().join(".novelstudio").join("history").join(id)
}

fn frag(body: &str) -> String {
    format!("---\nid: f_0100\n---\n\n{body}")
}

/// 目录里所有可读快照的正文（按时间倒序）
fn readable_bodies(paths: &ProjectPaths, id: &str) -> Vec<String> {
    history::list_versions(paths, id)
        .unwrap()
        .into_iter()
        .map(|v| {
            let full = history::read_version(paths, id, v.timestamp).unwrap();
            full.split_once("\n\n").map(|(_, b)| b.to_string()).unwrap()
        })
        .collect()
}

/// 预置 20 个合法毫秒名、全部晚于当前系统时间的快照（快时钟机器复制来的项目）
fn seed_future_snapshots(paths: &ProjectPaths, id: &str) -> Vec<u64> {
    let dir = history_dir(paths, id);
    std::fs::create_dir_all(&dir).unwrap();
    (0..history::KEEP_VERSIONS)
        .map(|i| {
            let ts = journal::now_ms() + 3_600_000 + (i as u64) * 1000;
            std::fs::write(dir.join(format!("{ts}.md")), frag(&format!("未来{i}"))).unwrap();
            ts
        })
        .collect()
}

#[test]
fn snapshot_survives_prune_when_existing_snapshots_are_in_the_future() {
    let (_dir, paths) = temp_project();
    let seeded = seed_future_snapshots(&paths, "f_0100");

    history::snapshot_content(&paths, "f_0100", &frag("刚留的稿")).unwrap();

    let bodies = readable_bodies(&paths, "f_0100");
    assert!(
        bodies.iter().any(|b| b == "刚留的稿"),
        "刚写入的快照被修剪掉了: {bodies:?}"
    );
    assert_eq!(bodies.len(), history::KEEP_VERSIONS, "仍只保留上限份数");
    // 未来快照只被淘汰最旧的一份，其余仍在
    let newest_ts = history::list_versions(&paths, "f_0100").unwrap()[0].timestamp;
    assert!(
        newest_ts > *seeded.iter().max().unwrap(),
        "新快照应排在所有未来快照之后"
    );
}

#[test]
fn consecutive_double_snapshots_both_survive() {
    let (_dir, paths) = temp_project();
    seed_future_snapshots(&paths, "f_0100");

    // 冲突决策连续留磁盘稿与本地稿两份
    history::snapshot_content(&paths, "f_0100", &frag("磁盘稿")).unwrap();
    history::snapshot_content(&paths, "f_0100", &frag("本地稿")).unwrap();

    let bodies = readable_bodies(&paths, "f_0100");
    assert!(
        bodies.iter().any(|b| b == "磁盘稿"),
        "第一份丢失: {bodies:?}"
    );
    assert!(
        bodies.iter().any(|b| b == "本地稿"),
        "第二份丢失: {bodies:?}"
    );
    let versions = history::list_versions(&paths, "f_0100").unwrap();
    assert_eq!(versions.len(), history::KEEP_VERSIONS);
    assert!(
        versions[0].timestamp > versions[1].timestamp,
        "两份快照时间戳必须可区分"
    );
}

#[test]
fn deleted_toml_directory_and_bad_entry_do_not_break_history() {
    let (_dir, paths) = temp_project();
    let dir = history_dir(&paths, "f_0100");
    std::fs::create_dir_all(dir.join("deleted.toml")).unwrap(); // 目录而非文件
    let ts = journal::now_ms() - 10_000;
    std::fs::create_dir_all(dir.join(format!("{ts}.md"))).unwrap(); // 坏条目：目录
    std::fs::write(dir.join(format!("{ts}-2.md")), frag("同毫秒好稿")).unwrap();

    // 留档成功，且不触碰非版本条目
    history::snapshot_content(&paths, "f_0100", &frag("新稿")).unwrap();
    assert!(dir.join("deleted.toml").is_dir());
    assert!(dir.join(format!("{ts}.md")).is_dir(), "修剪不删非文件条目");

    // 读取：坏条目被跳过，取同时间戳的可读版本
    assert_eq!(
        history::read_version(&paths, "f_0100", ts).unwrap(),
        frag("同毫秒好稿")
    );
    let bodies = readable_bodies(&paths, "f_0100");
    assert_eq!(bodies, vec!["新稿".to_string(), "同毫秒好稿".to_string()]);
}

#[test]
fn read_errors_reach_the_caller() {
    let (_dir, paths) = temp_project();
    let dir = history_dir(&paths, "f_0100");
    let ts = journal::now_ms() - 10_000;
    std::fs::create_dir_all(dir.join(format!("{ts}.md"))).unwrap(); // 唯一条目不可读
    assert!(
        history::read_version(&paths, "f_0100", ts).is_err(),
        "无可读版本必须是 Err"
    );
    assert!(
        history::list_versions(&paths, "f_0100").unwrap().is_empty(),
        "坏条目不入列表"
    );
}

#[test]
fn snapshot_write_failure_reaches_the_caller() {
    let (_dir, paths) = temp_project();
    // 历史目录位置被普通文件占住 → create_dir_all 失败
    std::fs::create_dir_all(paths.root().join(".novelstudio").join("history")).unwrap();
    std::fs::write(
        paths
            .root()
            .join(".novelstudio")
            .join("history")
            .join("f_0100"),
        "x",
    )
    .unwrap();
    assert!(history::snapshot_content(&paths, "f_0100", &frag("稿")).is_err());
}

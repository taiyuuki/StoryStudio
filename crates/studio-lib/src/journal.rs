//! 写入取证日志 — 正文落盘的"黑匣子"
//!
//! 写入（片段正文、版本快照）后回读比对，并把成败记入日志，丢稿时可以
//! 对账排查。设计取舍：
//! - 成功也逐条落日志（本应用写入已被编辑器防抖到 ~800ms/次，一行追加
//!   的开销可忽略，无需攒批与后台线程）
//! - 失败与回读校验不一致立即记录，且以 `verify_fail` 区分"写入报错"
//!   与"写入声称成功但内容对不上"两种事故
//! - 日志超 1MB 轮转为 `.1`（只保留一代）
//! - 取证日志自身的任何 IO 失败都不影响正文写入路径（best-effort）
//!
//! 存放于 `.novelstudio/logs/write-journal.log`，不入 git。

use std::path::{Path, PathBuf};

use crate::error::StudioError;

/// 测试缝（不出现在文档里）：提交前钩子。生产环境从不设置，调用为空操作。
#[doc(hidden)]
pub mod test_hooks {
    use std::path::Path;

    /// 钩子触发点（`commit_verified` 内的确定性时点）
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Stage {
        /// 暂存文件回读校验之后、核对目标之前
        AfterStagedVerify,
        /// 核对目标之后、交换（落位）之前
        BeforeSwap,
    }

    /// 「提交前」钩子类型：参数是目标路径与触发点，钩子自行按路径过滤
    pub type BeforeCommitHook = Box<dyn FnMut(&Path, Stage)>;

    thread_local! {
        static BEFORE_COMMIT: std::cell::RefCell<Option<BeforeCommitHook>> =
            const { std::cell::RefCell::new(None) };
    }

    /// 安装 / 卸载「提交前」钩子（线程局部；测试结束须置回 None）
    pub fn set_before_commit(hook: Option<BeforeCommitHook>) {
        BEFORE_COMMIT.with(|h| *h.borrow_mut() = hook);
    }

    /// 触发钩子（仅本模块内部使用）
    pub(super) fn call(target: &Path, stage: Stage) {
        BEFORE_COMMIT.with(|h| {
            if let Some(hook) = h.borrow_mut().as_mut() {
                hook(target, stage);
            }
        });
    }
}

/// 日志轮转阈值（字节）
const ROTATE_BYTES: u64 = 1024 * 1024;

/// 当前毫秒时间戳（UNIX epoch 起）
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 取证日志路径：`.novelstudio/logs/write-journal.log`
pub fn journal_path(root: &Path) -> PathBuf {
    root.join(".novelstudio")
        .join("logs")
        .join("write-journal.log")
}

/// 追加一条取证记录（best-effort，绝不向上传播错误）
///
/// `note` 记录补充信息（错误消息 / 回读差异摘要等）。
pub fn record(root: &Path, op: &str, target: &Path, bytes: usize, ok: bool, note: Option<&str>) {
    let path = journal_path(root);
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() >= ROTATE_BYTES {
            // 轮转：旧日志 → .1（覆盖上一代）
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
    }
    // 路径记相对根（跨机器迁移后仍可读）；分隔符统一为 /，Windows 下日志格式保持一致
    let rel = target.strip_prefix(root).unwrap_or(target);
    let shown = rel.to_string_lossy().replace('\\', "/");
    let outcome = if ok { "ok" } else { "fail" };
    let note = note
        .map(|n| n.replace(['\n', '\r'], " "))
        .unwrap_or_default();
    let line = format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        now_ms(),
        op,
        shown,
        bytes,
        outcome,
        note
    );
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// 原子写入并回读校验：写 `.tmp` → fsync → 回读比对 → rename 到位。
///
/// 这是片段正文的唯一写出口——杜绝两种事故：
/// - "写入返回成功但磁盘上不是这份内容"（回读对不上）
/// - 半截写入（先截断后写，中途崩溃/断电）——rename 之前原文件分毫未动，
///   即使回读校验失败，磁盘上留的也是完整的旧版本
pub fn write_verified(
    root: &Path,
    op: &str,
    target: &Path,
    content: &str,
) -> Result<(), StudioError> {
    let staged = stage_verified(root, op, target, content)?;
    // 回读校验通过，rename 落位；失败时清理暂存文件
    if let Err(e) = story_project_format::atomic::commit(&staged, target) {
        record(root, op, target, content.len(), false, Some(&e.to_string()));
        return Err(StudioError::Io(format!(
            "写入 {} 失败: {e}",
            target.display()
        )));
    }
    record(root, op, target, content.len(), true, None);
    Ok(())
}

/// 暂存写入 + fsync + 回读校验（[`write_verified`] 与 [`commit_verified`]
/// 共用的第一步）。失败时清理暂存文件并记取证日志。
fn stage_verified(
    root: &Path,
    op: &str,
    target: &Path,
    content: &str,
) -> Result<PathBuf, StudioError> {
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let bytes = content.len();
    // 回读校验对暂存文件做：通过后才落位，原文件只在验证通过后被替换
    let staged = match story_project_format::atomic::write_staged(target, content) {
        Ok(tmp) => tmp,
        Err(e) => {
            record(root, op, target, bytes, false, Some(&e.to_string()));
            return Err(StudioError::Io(format!(
                "写入 {} 失败: {e}",
                target.display()
            )));
        }
    };
    match std::fs::read(&staged) {
        Ok(readback) if readback == content.as_bytes() => Ok(staged),
        other => {
            let note = match other {
                Ok(b) => format!("回读 {} 字节，与写入的 {} 字节不一致", b.len(), bytes),
                Err(e) => format!("回读失败: {e}"),
            };
            let _ = std::fs::remove_file(&staged);
            // 回读不一致是最高级别的事故信号，单独标记（此时原文件未被触碰）
            record(
                root,
                op,
                target,
                bytes,
                false,
                Some(&format!("verify_fail: {note}")),
            );
            Err(StudioError::Io(format!(
                "这次保存似乎没有写进磁盘（{}）。请再保存一次；若反复失败，详情已记录在项目 .novelstudio/logs/ 中",
                note
            )))
        }
    }
}

/// 带预期旧内容的提交结局
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    /// 已提交：目标位置上被替换掉的正是 `expected_old`
    Committed,
    /// 提交前目标已不是预期版本：我们的内容未落盘。`found` = 核对 /
    /// 换回时目标位置上的内容（None = 读不到 / 已消失）
    Conflict { found: Option<String> },
}

/// = [`write_staged`](story_project_format::atomic::write_staged) + 回读校验
/// + 核对目标仍是 `expected_old` + **保留被替换版本的提交**。
///
/// 这是批量替换五条写入路径（正向写 / 回滚 / 恢复续做 / 恢复回退 / 撤销）
/// 的唯一写出口。除「提交窗口」的竞写保护外，其余行为与 [`write_verified`]
/// 完全一致（暂存 + fsync + 回读校验 + 取证日志）。
///
/// # 提交窗口的竞写保护
///
/// 暂存校验之后、落位之前有一段窗口，不守锁的外部编辑器会在这段时间里
/// 保存（原子 rename 换入新稿）。顺序与对策：
///
/// 1. 暂存写入 + fsync，回读 == content；
/// 2. 核对目标 == `expected_old`（此时被外部改过 → 清理暂存，未覆盖）；
/// 3. **保留式提交**：交换原语（macOS `renamex_np(RENAME_SWAP)` / Linux
///    `renameat2(RENAME_EXCHANGE)` / Windows `ReplaceFileW`）在同一个原子
///    操作里完成「目标 ← 新内容、被换下版本 → displaced」。核对 displaced：
///    是 `expected_old` → 删除，提交成功；是外部写者换进来的新稿 → 换回
///    目标（外部内容一字不丢），我们的内容不落盘，报告冲突。极端情况下
///    换不干净的外部版本会先存进 `.novelstudio/replace/raced/`，绝不删除
///    任何未知版本。核对之后目标被外部移除 → `Conflict { found: None }`，
///    同样不覆盖。`Conflict.found` 报告的是核对 / 换回时目标位置上的外部
///    内容（不是我们暂存的内容）。
///
/// 平台 / 文件系统没有交换原语时退回「硬链接留底 + 核对 + rename」：
/// 硬链接之后、rename 之前仍有极短窗口可能覆盖外部写入（macOS APFS 与
/// Linux 主流文件系统都走交换，不受此限）。
pub fn commit_verified(
    root: &Path,
    op: &str,
    target: &Path,
    content: &str,
    expected_old: &str,
) -> Result<CommitOutcome, StudioError> {
    // 第 1 步：暂存写入 + fsync + 回读校验（与 write_verified 同一逻辑）
    let staged = stage_verified(root, op, target, content)?;
    let bytes = content.len();
    test_hooks::call(target, test_hooks::Stage::AfterStagedVerify);

    // 第 2 步：核对目标仍是预期旧版本。不等 / 读不到 / 已消失 → 未覆盖
    match std::fs::read_to_string(target) {
        Ok(c) if c == expected_old => {}
        found => {
            let _ = std::fs::remove_file(&staged);
            record(
                root,
                op,
                target,
                bytes,
                false,
                Some("提交前目标已被外部修改，未覆盖"),
            );
            return Ok(CommitOutcome::Conflict { found: found.ok() });
        }
    }

    // 第 3 步：保留式提交（钩子：核对目标之后、交换之前）
    test_hooks::call(target, test_hooks::Stage::BeforeSwap);
    match story_project_format::atomic::commit_swapped(&staged, target) {
        Ok(story_project_format::atomic::Swapped::Exchanged { displaced }) => {
            // 交换瞬间目标位置上的内容落在 displaced：核对它是谁写的
            let displaced_content = std::fs::read_to_string(&displaced).ok();
            if displaced_content.as_deref() == Some(expected_old) {
                // 被换下的正是预期旧版本：清理，提交成功
                let _ = std::fs::remove_file(&displaced);
                record(root, op, target, bytes, true, None);
                return Ok(CommitOutcome::Committed);
            }
            // 外部写者在第 2 步核对与交换之间落盘：把外部版本换回目标。
            // `found` 如实报告核对 / 换回时目标位置上的（外部）内容
            let first_external = displaced_content;
            let mut restored_cleanly = false;
            for _attempt in 0..3 {
                test_hooks::call(target, test_hooks::Stage::BeforeSwap);
                let restored =
                    match story_project_format::atomic::restore_swapped(&displaced, target) {
                        Ok(outcome) => outcome,
                        Err(e) => {
                            let _ = std::fs::remove_file(&staged);
                            record(root, op, target, bytes, false, Some(&e.to_string()));
                            return Err(StudioError::Io(format!(
                                "写入 {} 失败: {e}",
                                target.display()
                            )));
                        }
                    };
                match restored {
                    // Windows：ReplaceFileW 已消耗备份文件，外部版本已在
                    // target 上——换回完成（不再读 displaced）
                    story_project_format::atomic::RestoreOutcome::Restored => {
                        restored_cleanly = true;
                        break;
                    }
                    // unix：displaced 现在持有 target 换回前的内容
                    story_project_format::atomic::RestoreOutcome::Swapped => {
                        if !displaced.exists() {
                            // 防御：交换成功后 displaced 不应消失；视为已换回
                            restored_cleanly = true;
                            break;
                        }
                        match std::fs::read_to_string(&displaced) {
                            // 外部版本已回到目标、我们的内容在 displaced 上
                            Ok(c) if c == content => {
                                let _ = std::fs::remove_file(&displaced);
                                restored_cleanly = true;
                                break;
                            }
                            // 期间又有外部写入落在 target：再换一次把它送回
                            Ok(_) => {}
                            // 存在但读不到：同样再换；耗尽后走竞写保存
                            Err(_) => {}
                        }
                    }
                }
            }
            if restored_cleanly {
                record(
                    root,
                    op,
                    target,
                    bytes,
                    false,
                    Some("提交前目标已被外部修改，未覆盖；外部版本已换回目标位置"),
                );
                return Ok(CommitOutcome::Conflict {
                    found: first_external,
                });
            }
            // 3 次仍未把 displaced 上的未知版本换干净：先把竞写版本存到
            // .novelstudio/replace/raced/（绝不删除未知版本——只有妥善保存
            // 之后才清理 displaced）
            let raced_content = std::fs::read_to_string(&displaced).ok();
            let raced = save_raced_copy(root, target, raced_content.as_deref());
            let note = match (&raced, &raced_content) {
                (Some(path), _) => format!(
                    "提交前目标已被外部修改，未覆盖；竞写版本已保存到 {}",
                    path.display()
                ),
                (None, Some(_)) => "提交前目标已被外部修改，未覆盖；竞写版本保存失败".to_string(),
                (None, None) => {
                    "提交前目标已被外部修改，未覆盖；竞写版本内容不可读，已保留在原位置".to_string()
                }
            };
            record(root, op, target, bytes, false, Some(&note));
            if raced.is_some() {
                let _ = std::fs::remove_file(&displaced);
            }
            Ok(CommitOutcome::Conflict {
                found: raced_content.or(first_external),
            })
        }
        Ok(story_project_format::atomic::Swapped::Unsupported) => {
            // 退路：硬链接留底旧版本 → 核对 → rename。
            // 注意：硬链接之后、rename 之前仍有极短窗口，外部写入会被
            // rename 覆盖（主流文件系统都走交换，不受此限）
            let preserve = preserve_path(target);
            if let Err(e) = std::fs::hard_link(target, &preserve) {
                let _ = std::fs::remove_file(&staged);
                if e.kind() == std::io::ErrorKind::NotFound {
                    // 目标在第 2 步核对之后被外部移除：未覆盖
                    record(
                        root,
                        op,
                        target,
                        bytes,
                        false,
                        Some("提交前目标已被外部移除，未覆盖"),
                    );
                    return Ok(CommitOutcome::Conflict { found: None });
                }
                record(root, op, target, bytes, false, Some(&e.to_string()));
                return Err(StudioError::Io(format!(
                    "写入 {} 失败: {e}",
                    target.display()
                )));
            }
            match std::fs::read_to_string(&preserve) {
                Ok(p) if p == expected_old => {}
                found => {
                    let _ = std::fs::remove_file(&preserve);
                    let _ = std::fs::remove_file(&staged);
                    record(
                        root,
                        op,
                        target,
                        bytes,
                        false,
                        Some("提交前目标已被外部修改，未覆盖"),
                    );
                    return Ok(CommitOutcome::Conflict { found: found.ok() });
                }
            }
            test_hooks::call(target, test_hooks::Stage::BeforeSwap);
            if let Err(e) = story_project_format::atomic::commit(&staged, target) {
                let _ = std::fs::remove_file(&preserve);
                record(root, op, target, bytes, false, Some(&e.to_string()));
                return Err(StudioError::Io(format!(
                    "写入 {} 失败: {e}",
                    target.display()
                )));
            }
            let _ = std::fs::remove_file(&preserve);
            record(root, op, target, bytes, true, None);
            Ok(CommitOutcome::Committed)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            if e.kind() == std::io::ErrorKind::NotFound {
                // 目标在第 2 步核对之后被外部移除（staged 刚校验过必然存在，
                // NotFound 只能是 target 没了）：未覆盖
                record(
                    root,
                    op,
                    target,
                    bytes,
                    false,
                    Some("提交前目标已被外部移除，未覆盖"),
                );
                return Ok(CommitOutcome::Conflict { found: None });
            }
            record(root, op, target, bytes, false, Some(&e.to_string()));
            Err(StudioError::Io(format!(
                "写入 {} 失败: {e}",
                target.display()
            )))
        }
    }
}

/// 同目录下的留底临时名：`foo.md.<pid>.<seq>.replace-preserve`
fn preserve_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map_or_else(|| std::ffi::OsString::from("file"), |n| n.to_os_string());
    static PRESERVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = PRESERVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    name.push(format!(".{}.{}.replace-preserve", std::process::id(), seq));
    target.with_file_name(name)
}

/// 把交换中换不干净的竞写版本存到 `.novelstudio/replace/raced/`：
/// `<fragment文件名>.<时间戳>.md`。best-effort；返回保存路径。
fn save_raced_copy(root: &Path, target: &Path, content: Option<&str>) -> Option<PathBuf> {
    let content = content?;
    let dir = root.join(".novelstudio").join("replace").join("raced");
    let _ = std::fs::create_dir_all(&dir);
    let stem = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let path = dir.join(format!("{}.{}.md", stem, now_ms()));
    match story_project_format::atomic::write(&path, content) {
        Ok(()) => Some(path),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        (dir, root)
    }

    #[test]
    fn verified_write_roundtrips_and_journals() {
        let (_dir, root) = temp_root();
        let paths = story_project_format::ProjectPaths::new(&root);
        let target = paths.fragments_dir().join("f_0001.md");
        write_verified(
            &root,
            "fragment_write",
            &target,
            "---\nid: f_0001\n---\n\n正文",
        )
        .unwrap();

        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("fragment_write"));
        assert!(log.contains("ok"));
        assert!(log.contains("f_0001.md"));
    }

    #[test]
    fn record_never_panics_on_unwritable_path() {
        let (dir, root) = temp_root();
        // 日志目录被同名文件占用 → create_dir_all 失败 → 静默跳过
        std::fs::write(root.join(".novelstudio"), "not a dir").unwrap();
        record(&root, "op", Path::new("/tmp/x.md"), 10, true, None);
        assert!(dir.path().exists());
    }

    #[test]
    fn record_strips_root_prefix() {
        let (_dir, root) = temp_root();
        let paths = story_project_format::ProjectPaths::new(&root);
        let target = paths.fragments_dir().join("f_0002.md");
        record(&root, "op", &target, 3, false, Some("line1\nline2"));
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("fragments/f_0002.md"));
        let line = log.trim_end_matches('\n');
        assert!(!line.contains('\n'), "note 中的换行必须被压平: {log}");
    }

    // =========================================================================
    // commit_verified：提交窗口的竞写保护
    // =========================================================================

    struct HookGuard;

    impl HookGuard {
        fn install(hook: test_hooks::BeforeCommitHook) -> Self {
            test_hooks::set_before_commit(Some(hook));
            HookGuard
        }
    }

    impl Drop for HookGuard {
        fn drop(&mut self) {
            test_hooks::set_before_commit(None);
        }
    }

    /// 目录下没有任何暂存 / 留底残渣
    fn assert_no_leftovers(dir: &Path) {
        let leftovers: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name();
                let n = name.to_string_lossy();
                n.ends_with(".tmp") || n.contains(".replace-preserve") || n.ends_with(".displaced")
            })
            .collect();
        assert!(leftovers.is_empty(), "不应残留临时文件: {leftovers:?}");
    }

    /// 探测当前文件系统是否支持交换原语（决定「交换前换稿」用例能否运行）
    fn exchange_supported_here() -> bool {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, "1").unwrap();
        std::fs::write(&b, "2").unwrap();
        matches!(story_project_format::atomic::exchange(&a, &b), Ok(true))
    }

    #[test]
    fn commit_verified_commits_when_target_is_expected_old() {
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();

        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        assert_eq!(outcome, CommitOutcome::Committed);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "新稿");
        assert_no_leftovers(&root);
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("cw_write") && log.contains("ok"), "{log}");
    }

    #[test]
    fn commit_verified_conflicts_when_swapped_after_staged_verify() {
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();
        let hooked = target.clone();

        // 暂存回读校验之后、核对目标之前：外部编辑器换入新稿
        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage == test_hooks::Stage::AfterStagedVerify {
                let _ = std::fs::write(&hooked, "外部新稿");
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        drop(_guard);

        assert_eq!(
            outcome,
            CommitOutcome::Conflict {
                found: Some("外部新稿".to_string())
            }
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "外部新稿");
        assert_no_leftovers(&root);
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("未覆盖"), "{log}");
    }

    /// 交换前换稿（关键用例）：外部版本被换回目标、我们的内容不落盘，
    /// `found` 是外部内容（不是我们暂存的新稿）。平台语义自洽——unix 交换
    /// 后 displaced 被调用方清理；Windows 换回后备份文件被消耗（两条路都
    /// 走到同一个 Conflict 结果）
    #[test]
    fn commit_verified_conflicts_before_swap_and_restores_external() {
        if !exchange_supported_here() {
            println!("跳过：当前文件系统不支持交换原语（退路的硬链接窗口会覆盖外部写入）");
            return;
        }
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();
        let hooked = target.clone();

        // 核对目标之后、交换之前：外部编辑器换入新稿
        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage == test_hooks::Stage::BeforeSwap {
                let _ = std::fs::write(&hooked, "外部新稿");
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        drop(_guard);

        assert_eq!(
            outcome,
            CommitOutcome::Conflict {
                found: Some("外部新稿".to_string())
            },
            "found 必须是换回时的外部内容，而不是我们暂存的新稿"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "外部新稿",
            "外部版本应被换回目标位置"
        );
        assert_no_leftovers(&root);
    }

    /// 核对通过之后、交换之前目标被外部移除 → Conflict { found: None }，
    /// 不报写入失败、不留残渣
    #[test]
    fn commit_verified_conflicts_when_target_removed_before_swap() {
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();
        let hooked = target.clone();

        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage == test_hooks::Stage::BeforeSwap {
                let _ = std::fs::remove_file(&hooked);
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        drop(_guard);

        assert_eq!(outcome, CommitOutcome::Conflict { found: None });
        assert!(!target.exists(), "没有任何内容被写回去");
        assert_no_leftovers(&root);
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("已被外部移除，未覆盖"), "{log}");
    }
}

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
    /// 未覆盖；外部版本已回到目标位置。`found` = 核对 / 换回时目标位置上
    /// 出现过的外部内容（None = 读不到 / 已消失）；`preserved` = 换回期间
    /// 多出来的另一份外部版本的保全路径（None = 没有多余版本需要保全）
    Conflict {
        found: Option<String>,
        preserved: Option<PathBuf>,
    },
    /// 未覆盖；目标位置状态不确定（目标缺失 / 换回失败 / 保全失败）。
    /// 被换下的外部版本在 `preserved`（保全成功 = raced 副本路径；保全
    /// 失败 = displaced 原地保留的路径），需人工处理；`reason` 说明原因
    Manual {
        found: Option<String>,
        preserved: PathBuf,
        reason: String,
    },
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
///    是 `expected_old` → 删除，提交成功；是外部写者换进来的新稿 → **按
///    实际内容判断归属**，在没有确认它回到目标或被保全之前绝不删除：
///    - 换回循环（最多 3 次）按每次返回的 displaced 继续（unix 交换路径
///      不变；Windows backup 文件每次都是新路径）：displaced == 我们的
///      content → 清理，换回干净 → `Conflict { preserved: None }`；displaced
///      是其它内容（期间又有外部写入）→ 再换一次把最新一份送回目标；
///    - 换回失败（目标缺失 / 权限 / 其它）：不删除任何副本。目标已不在 →
///      把外部版本直接放回原路径，成功 → `Conflict { preserved: None }`
///      （我们的内容不在盘上）；放不回或目标仍在 → 保全到
///      `.novelstudio/replace/raced/<目标文件名>.<时间戳>.md`（rename 优先、
///      复制兜底），成功 → `Manual { preserved: raced 路径 }`，失败 →
///      displaced 原地保留 → `Manual { preserved: displaced 路径 }`；
///    - 3 次换回仍未收敛（连续竞写，displaced 上是另一份外部版本）：同样
///      保全，成功 → `Conflict { preserved: Some(raced 路径) }`，失败 →
///      `Manual { preserved: displaced 路径 }`。
///
///    `found` 报告核对 / 换回时在目标位置出现过的外部内容（不是我们暂存的
///    内容）；每种结局都记取证日志（含副本路径）。
///
/// 平台 / 文件系统没有交换原语时退回「硬链接留底 + 核对 + rename」：
/// 硬链接之后、rename 之前仍有极短窗口可能覆盖外部写入（macOS APFS 与
/// Linux 主流文件系统都走交换，不受此限）；退路的留底核对不等时按
/// `Conflict` 返回，不删除任何未知文件（硬链接与目标共享同一份数据）。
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
            return Ok(CommitOutcome::Conflict {
                found: found.ok(),
                preserved: None,
            });
        }
    }

    // 第 3 步：保留式提交（钩子：核对目标之后、交换之前）
    test_hooks::call(target, test_hooks::Stage::BeforeSwap);
    match story_project_format::atomic::commit_swapped(&staged, target) {
        Ok(story_project_format::atomic::Swapped::Exchanged { displaced }) => {
            // 交换瞬间目标位置上的内容落在 displaced：核对它是谁写的。
            // 换回循环按每次返回的 displaced 继续（unix 交换路径不变；
            // Windows ReplaceFileW / 测试缝后端每次返回新写出的 backup
            // 文件，旧 displaced 被消耗）
            let mut displaced = displaced;
            let displaced_content = std::fs::read_to_string(&displaced).ok();
            if displaced_content.as_deref() == Some(expected_old) {
                // 被换下的正是预期旧版本：清理，提交成功
                let _ = std::fs::remove_file(&displaced);
                record(root, op, target, bytes, true, None);
                return Ok(CommitOutcome::Committed);
            }
            // 外部写者在第 2 步核对与交换之间落盘：把外部版本换回目标。
            // 在没有确认它回到目标或被保全之前绝不删除任何副本；
            // `found` 如实报告核对 / 换回时目标位置上的（外部）内容
            let first_external = displaced_content;
            let mut restored_cleanly = false;
            for _attempt in 0..3 {
                test_hooks::call(target, test_hooks::Stage::BeforeSwap);
                let restored =
                    match story_project_format::atomic::restore_swapped(&displaced, target) {
                        Ok(outcome) => outcome,
                        // 换回失败（目标缺失 / 权限 / 其它）：绝不删除任何副本
                        Err(e) => {
                            return restore_failed(
                                root,
                                op,
                                target,
                                bytes,
                                &displaced,
                                first_external,
                                e,
                            );
                        }
                    };
                let story_project_format::atomic::RestoreOutcome::Swapped { displaced: next } =
                    restored;
                if !next.exists() {
                    // 防御：换回成功后 displaced 不应消失；视为已换回
                    restored_cleanly = true;
                    break;
                }
                match std::fs::read_to_string(&next) {
                    // 外部版本已回到目标、我们的内容在 displaced 上：清理，换回干净
                    Ok(c) if c == content => {
                        let _ = std::fs::remove_file(&next);
                        restored_cleanly = true;
                        break;
                    }
                    // 期间又有外部写入落在 target（displaced 上是另一份外部
                    // 版本）：再换一次把最新一份送回目标。读不到也同样再换，
                    // 耗尽后走竞写保全
                    _ => displaced = next,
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
                    preserved: None,
                });
            }
            // 3 次仍未收敛（连续竞写，displaced 上是另一份外部版本）：保全
            // 到 .novelstudio/replace/raced/（rename 优先、复制兜底），绝不
            // 删除未知版本——只有妥善保存之后才清理 displaced
            let raced_content = std::fs::read_to_string(&displaced).ok();
            match preserve_raced_copy(root, target, &displaced, raced_content.as_deref()) {
                Some(raced_path) => {
                    record(
                        root,
                        op,
                        target,
                        bytes,
                        false,
                        Some(&format!(
                            "提交前目标已被外部修改，未覆盖；较新的外部版本未能换回，已保存到 {}",
                            raced_path.display()
                        )),
                    );
                    Ok(CommitOutcome::Conflict {
                        found: raced_content.or(first_external),
                        preserved: Some(raced_path),
                    })
                }
                None => {
                    // 保全失败：displaced 原地保留，需人工处理
                    record(
                        root,
                        op,
                        target,
                        bytes,
                        false,
                        Some(&format!(
                            "提交前目标已被外部修改，未覆盖；较新的外部版本保全失败，已保留在 {}，需人工处理",
                            displaced.display()
                        )),
                    );
                    Ok(CommitOutcome::Manual {
                        found: raced_content.or(first_external),
                        preserved: displaced,
                        reason: "连续竞写未能换回，且竞写版本保全失败".to_string(),
                    })
                }
            }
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
                    return Ok(CommitOutcome::Conflict {
                        found: None,
                        preserved: None,
                    });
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
                    return Ok(CommitOutcome::Conflict {
                        found: found.ok(),
                        preserved: None,
                    });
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
                return Ok(CommitOutcome::Conflict {
                    found: None,
                    preserved: None,
                });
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

/// 保全竞写副本的进程内序号：文件名 `<目标文件名>.<毫秒时间戳>.<序号>.md`，
/// 同一毫秒内连续保全不会互相覆盖（覆盖 = 丢掉上一份外部稿件）
static RACED_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 保全竞写版本到 `.novelstudio/replace/raced/`：`<目标文件名>.<时间戳>.<序号>.md`。
/// 优先 rename（同卷移动：不占新空间、不产生第二份需要清理的副本），失败
/// 再复制（[`write`](story_project_format::atomic::write)，复制成功后删除
/// 源）。两者都失败时**不动源文件**并返回 None——调用方把 displaced 原地
/// 保留，绝不删除未知版本。目标路径若已存在则换下一个序号，绝不覆盖已保全的副本
fn preserve_raced_copy(
    root: &Path,
    target: &Path,
    source: &Path,
    content: Option<&str>,
) -> Option<PathBuf> {
    let dir = root.join(".novelstudio").join("replace").join("raced");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let stem = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let (path, fresh) = fresh_raced_path(&dir, &stem, now_ms());
    if !fresh {
        return None; // 序号耗尽（不可能发生）：宁可不保全，也不覆盖已保全的副本
    }
    if std::fs::rename(source, &path).is_ok() {
        return Some(path);
    }
    // rename 失败（跨卷 / 源目录不可写等）：复制兜底；内容读不到就无法复制
    let content = content?;
    if story_project_format::atomic::write(&path, content).is_ok() {
        // 复制成功后删除源（best-effort：删不掉也只是多留一份，保全本身已成功）
        let _ = std::fs::remove_file(source);
        return Some(path);
    }
    None
}

/// 尚不存在的保全路径（毫秒时间戳 + 进程内序号；`ms` 由调用方传入以便
/// 确定性测试）；1000 次仍撞名返回 `fresh = false`
fn fresh_raced_path(dir: &Path, stem: &str, ms: u64) -> (PathBuf, bool) {
    let first = RACED_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    fresh_raced_path_from(dir, stem, ms, first)
}

/// 从 `first_seq` 起找一个尚不存在的保全路径（跨进程撞名时换下一个序号，
/// 绝不返回已存在的文件名——rename 会把它覆盖掉）
fn fresh_raced_path_from(dir: &Path, stem: &str, ms: u64, first_seq: u64) -> (PathBuf, bool) {
    for seq in first_seq..first_seq + 1000 {
        let path = dir.join(format!("{}.{}.{}.md", stem, ms, seq));
        if !path.exists() {
            return (path, true);
        }
    }
    (dir.join(format!("{}.{}.x.md", stem, ms)), false)
}

/// 把 displaced 上的外部版本放回已不存在的目标路径。先 hard_link（目标若在
/// 这一瞬被外部重建，link 因 EEXIST 失败而不是把它覆盖掉），成功后 displaced
/// 只剩目标这一个名字；不支持硬链接的文件系统退回 rename（目标仍不存在才做）。
/// 两种做法都不会覆盖任何已存在的文件；失败时 displaced 原样保留
fn put_back_no_clobber(displaced: &Path, target: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(displaced, target) {
        Ok(()) => {
            let _ = std::fs::remove_file(displaced);
            Ok(())
        }
        Err(e) if target.exists() => Err(e),
        Err(_) => std::fs::rename(displaced, target),
    }
}

/// 换回失败（目标缺失 / 权限 / 其它）的处置：绝不删除任何副本。
/// - 目标已不在：把 displaced 上的外部版本直接放回原路径；成功 →
///   `Conflict { found, preserved: None }`（外部版本在目标位置，我们的
///   内容不在盘上）；
/// - 放不回或目标仍在：保全到 `.novelstudio/replace/raced/`（rename 优先、
///   复制兜底），成功 → `Manual { preserved: raced 路径 }`；保全也失败 →
///   displaced 原地保留 → `Manual { preserved: displaced 路径 }`。
///
/// 每种结局都记取证日志（含路径）。
fn restore_failed(
    root: &Path,
    op: &str,
    target: &Path,
    bytes: usize,
    displaced: &Path,
    first_external: Option<String>,
    restore_err: std::io::Error,
) -> Result<CommitOutcome, StudioError> {
    let displaced_content = std::fs::read_to_string(displaced).ok();
    if !target.exists() {
        match put_back_no_clobber(displaced, target) {
            Ok(()) => {
                record(
                    root,
                    op,
                    target,
                    bytes,
                    false,
                    Some(&format!(
                        "换回失败（{restore_err}）；目标位置已被外部移除，外部版本已放回目标位置"
                    )),
                );
                return Ok(CommitOutcome::Conflict {
                    found: displaced_content.or(first_external),
                    preserved: None,
                });
            }
            Err(_) => { /* 放不回：走保全 */ }
        }
    }
    let reason = format!("换回失败: {restore_err}");
    match preserve_raced_copy(root, target, displaced, displaced_content.as_deref()) {
        Some(preserved) => {
            record(
                root,
                op,
                target,
                bytes,
                false,
                Some(&format!(
                    "{reason}；目标位置状态不确定，外部版本已保全到 {}，需人工处理",
                    preserved.display()
                )),
            );
            Ok(CommitOutcome::Manual {
                found: displaced_content.or(first_external),
                preserved,
                reason,
            })
        }
        None => {
            // 保全失败：displaced 原地保留，绝不删除未知版本
            record(
                root,
                op,
                target,
                bytes,
                false,
                Some(&format!(
                    "{reason}；目标位置状态不确定，外部版本保全失败，已保留在 {}，需人工处理",
                    displaced.display()
                )),
            );
            Ok(CommitOutcome::Manual {
                found: displaced_content.or(first_external),
                preserved: displaced.to_path_buf(),
                reason: format!("{reason}；竞写版本保全失败"),
            })
        }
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
                found: Some("外部新稿".to_string()),
                preserved: None,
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

        // 核对目标之后、交换之前：外部编辑器换入新稿（单次保存——只在该
        // 片段的第 1 次交换前回调时写，换回期间的回调不再覆盖）
        let seen = std::cell::Cell::new(0usize);
        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage == test_hooks::Stage::BeforeSwap {
                let n = seen.get() + 1;
                seen.set(n);
                if n == 1 {
                    let _ = std::fs::write(&hooked, "外部新稿");
                }
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        drop(_guard);

        assert_eq!(
            outcome,
            CommitOutcome::Conflict {
                found: Some("外部新稿".to_string()),
                preserved: None,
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

        assert_eq!(
            outcome,
            CommitOutcome::Conflict {
                found: None,
                preserved: None,
            }
        );
        assert!(!target.exists(), "没有任何内容被写回去");
        assert_no_leftovers(&root);
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("已被外部移除，未覆盖"), "{log}");
    }

    // =========================================================================
    // 换回失败与连续竞写：外部版本的保全（绝不删除未知版本）
    // =========================================================================

    /// 换回失败且目标缺失（外部把目标改名移走）：displaced 上的外部版本
    /// 必须 rename 放回原路径 → `Conflict`，目标内容 == 外部版本，无残渣，
    /// 我们的内容不在盘上
    #[test]
    fn commit_verified_restore_failure_puts_external_back_at_target() {
        if !exchange_supported_here() {
            println!("跳过：当前文件系统不支持交换原语");
            return;
        }
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();
        let hooked = target.clone();

        // 第 1 次交换前保存外部新稿甲；第 2 次回调（换回前）把目标改名移走
        let seen = std::cell::Cell::new(0usize);
        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage != test_hooks::Stage::BeforeSwap {
                return;
            }
            let n = seen.get() + 1;
            seen.set(n);
            match n {
                1 => {
                    let _ = std::fs::write(&hooked, "外部新稿甲");
                }
                2 => {
                    let moved = hooked.with_extension("moved-away");
                    let _ = std::fs::rename(&hooked, moved);
                }
                _ => {}
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        drop(_guard);

        assert_eq!(
            outcome,
            CommitOutcome::Conflict {
                found: Some("外部新稿甲".to_string()),
                preserved: None,
            },
            "外部版本应被放回目标位置（Conflict，而不是删除）"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "外部新稿甲");
        assert_no_leftovers(&root);
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("放回目标位置"), "{log}");
    }

    /// 换回失败且保全目录不可用（raced 路径被普通文件占用）：displaced
    /// 原地保留 → `Manual`，`preserved` 指向仍存在的副本且内容 == 外部版本
    #[cfg(unix)]
    #[test]
    fn commit_verified_reports_manual_when_preserve_dir_unavailable() {
        use std::os::unix::fs::PermissionsExt;
        if !exchange_supported_here() {
            println!("跳过：当前文件系统不支持交换原语");
            return;
        }
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();
        // raced 路径被普通文件占用 → create_dir_all 必失败 → 保全必失败
        std::fs::create_dir_all(root.join(".novelstudio").join("replace")).unwrap();
        std::fs::write(
            root.join(".novelstudio").join("replace").join("raced"),
            "占位，不是目录",
        )
        .unwrap();
        let hooked = target.clone();

        // 第 1 次交换前保存外部新稿甲；第 2 次回调（换回前）把目标所在目录
        // 切成只读——换回必失败（EACCES），目标仍在 → 走保全分支 → 失败
        let seen = std::cell::Cell::new(0usize);
        let ro_dir = root.clone();
        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage != test_hooks::Stage::BeforeSwap {
                return;
            }
            let n = seen.get() + 1;
            seen.set(n);
            if n == 1 {
                let _ = std::fs::write(&hooked, "外部新稿甲");
            } else if n == 2 {
                let mut perms = std::fs::metadata(&ro_dir).unwrap().permissions();
                perms.set_mode(0o555);
                let _ = std::fs::set_permissions(&ro_dir, perms);
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        // 恢复目录权限，让临时目录能被正常清理
        let mut perms = std::fs::metadata(&root).unwrap().permissions();
        perms.set_mode(0o755);
        let _ = std::fs::set_permissions(&root, perms);
        drop(_guard);

        let CommitOutcome::Manual {
            found,
            preserved,
            reason,
        } = outcome
        else {
            panic!("保全失败必须报 Manual，实际: {outcome:?}");
        };
        assert_eq!(found.as_deref(), Some("外部新稿甲"));
        assert!(reason.contains("换回失败"), "{reason}");
        assert!(preserved.exists(), "displaced 副本必须原地保留");
        assert_eq!(
            std::fs::read_to_string(&preserved).unwrap(),
            "外部新稿甲",
            "保留的副本内容必须是外部版本"
        );
        assert!(
            preserved.extension().is_some_and(|e| e == "tmp"),
            "保全失败时 preserved 应是 displaced 原路径: {preserved:?}"
        );
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains("需人工处理"), "{log}");
    }

    /// 连续两份竞写：3 次换回仍未收敛 → 较新的一份保全到 raced 目录，
    /// `Conflict.preserved` 是 raced 路径；外部新稿甲留在目标位置
    #[test]
    fn commit_verified_preserves_continuous_race_in_raced_dir() {
        if !exchange_supported_here() {
            println!("跳过：当前文件系统不支持交换原语");
            return;
        }
        let (_dir, root) = temp_root();
        let target = root.join("frag.md");
        std::fs::write(&target, "旧稿").unwrap();
        let hooked = target.clone();

        let seen = std::cell::Cell::new(0usize);
        let _guard = HookGuard::install(Box::new(move |_t, stage| {
            if stage != test_hooks::Stage::BeforeSwap {
                return;
            }
            let n = seen.get() + 1;
            seen.set(n);
            match n {
                1 => {
                    let _ = std::fs::write(&hooked, "外部新稿甲");
                }
                2 => {
                    let _ = std::fs::write(&hooked, "外部新稿乙");
                }
                _ => {}
            }
        }));
        let outcome = commit_verified(&root, "cw_write", &target, "新稿", "旧稿").unwrap();
        drop(_guard);

        let CommitOutcome::Conflict {
            found,
            preserved: raced,
        } = outcome
        else {
            panic!("连续竞写应保全第二份并报 Conflict，实际: {outcome:?}");
        };
        let raced = raced.expect("第二份竞写版本必须被保全到 raced 目录");
        assert!(
            raced.starts_with(root.join(".novelstudio").join("replace").join("raced")),
            "preserved 应是 raced 路径: {raced:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&raced).unwrap(),
            "外部新稿乙",
            "raced 副本应是换不回来的那一份"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "外部新稿甲",
            "第一次换入的外部新稿应留在目标位置"
        );
        assert_eq!(found.as_deref(), Some("外部新稿乙"));
        assert_no_leftovers(&root);
        let log = std::fs::read_to_string(journal_path(&root)).unwrap();
        assert!(log.contains(&raced.display().to_string()), "{log}");
    }

    /// 保全路径带进程内序号：同一毫秒内连续取两个路径必然不同；候选路径已被占用时
    /// 换下一个，绝不返回一个已存在的文件名
    #[test]
    fn fresh_raced_path_never_returns_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let (a, fresh_a) = fresh_raced_path(dir.path(), "f_0001.md", 42);
        let (b, fresh_b) = fresh_raced_path(dir.path(), "f_0001.md", 42);
        assert!(fresh_a && fresh_b);
        assert_ne!(a, b, "同一毫秒内两个保全路径必须不同");
        std::fs::write(&a, "已保全的外部稿").unwrap();
        let (c, fresh_c) = fresh_raced_path(dir.path(), "f_0001.md", 42);
        assert!(fresh_c);
        assert!(
            !c.exists(),
            "绝不返回已存在的文件名（否则 rename 会覆盖上一份）"
        );
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "已保全的外部稿");

        // 跨进程撞名（另一进程用同一毫秒同一序号保全过）：从同一序号再取，必须跳过
        // 已存在的文件，换下一个序号
        let (d, _) = fresh_raced_path_from(dir.path(), "f_0002.md", 42, 7);
        std::fs::write(&d, "另一进程保全的外部稿").unwrap();
        let (e, fresh_e) = fresh_raced_path_from(dir.path(), "f_0002.md", 42, 7);
        assert!(fresh_e);
        assert_ne!(e, d, "撞名时必须换下一个序号");
        assert!(!e.exists());
        assert_eq!(std::fs::read_to_string(&d).unwrap(), "另一进程保全的外部稿");
    }

    /// 保全路径带进程内序号：同一毫秒内连续保全两份不同内容，两份都在、互不覆盖
    #[test]
    fn preserve_raced_copy_never_overwrites_previous_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let target = root.join("fragments").join("f_0001.md");
        let a = root.join("a.tmp");
        let b = root.join("b.tmp");
        std::fs::write(&a, "外部稿甲").unwrap();
        std::fs::write(&b, "外部稿乙").unwrap();
        let pa = preserve_raced_copy(root, &target, &a, Some("外部稿甲")).unwrap();
        let pb = preserve_raced_copy(root, &target, &b, Some("外部稿乙")).unwrap();
        assert_ne!(pa, pb, "两次保全必须是不同的文件");
        assert_eq!(std::fs::read_to_string(&pa).unwrap(), "外部稿甲");
        assert_eq!(std::fs::read_to_string(&pb).unwrap(), "外部稿乙");
        assert!(!a.exists() && !b.exists(), "rename 保全后源文件已移走");
    }

    /// 保全的 rename 与复制都失败（raced 目录只读、rename 进不去、临时文件建不出来）：
    /// 返回 None 且源文件原样保留——绝不删除唯一副本
    #[cfg(unix)]
    #[test]
    fn preserve_raced_copy_keeps_source_when_copy_fails() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let target = root.join("fragments").join("f_0001.md");
        let source = root.join("f_0001.md.7.tmp");
        std::fs::write(&source, "外部稿甲").unwrap();
        let raced = root.join(".novelstudio").join("replace").join("raced");
        std::fs::create_dir_all(&raced).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&raced).unwrap().permissions();
            perms.set_mode(0o555);
            std::fs::set_permissions(&raced, perms).unwrap();
        }
        let out = preserve_raced_copy(root, &target, &source, Some("外部稿甲"));
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&raced).unwrap().permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&raced, perms);
        }
        assert!(out.is_none(), "保全失败必须如实返回 None");
        assert_eq!(
            std::fs::read_to_string(&source).unwrap(),
            "外部稿甲",
            "唯一副本必须原样保留"
        );
    }

    /// 放回目标不覆盖已存在的文件：目标若被外部重建，displaced 原样保留、目标内容不动
    #[test]
    fn put_back_does_not_clobber_recreated_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f_0001.md");
        let displaced = dir.path().join("f_0001.md.1.tmp");
        std::fs::write(&displaced, "外部稿甲").unwrap();
        // 目标已被外部重建为另一份内容
        std::fs::write(&target, "外部稿乙").unwrap();
        assert!(put_back_no_clobber(&displaced, &target).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "外部稿乙");
        assert_eq!(
            std::fs::read_to_string(&displaced).unwrap(),
            "外部稿甲",
            "放不回时副本必须原样保留"
        );

        // 目标确实不存在：放回，displaced 只剩目标这一个名字
        std::fs::remove_file(&target).unwrap();
        put_back_no_clobber(&displaced, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "外部稿甲");
        assert!(!displaced.exists());
    }
}

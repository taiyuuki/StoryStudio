//! 原子写入 — 同目录写 `.tmp` → fsync → rename。
//!
//! 半截写入（`fs::write` 先截断后写，中途崩溃 / 断电）是文本项目最致命的
//! 损坏方式：磁盘上留下半个 TOML / 半章正文。rename 在同一文件系统上是
//! 原子的，换来的是更强的保证——**任一时刻磁盘上要么是完整旧文件，要么
//! 是完整新文件**。
//!
//! 顺序：临时文件写入并 `sync_all`，rename 之后同步父目录（unix）——
//! 只同步文件不同步目录的话，掉电后 rename 这个目录项本身可能丢失。
//!
//! 临时文件名带 pid + 进程内序号：桌面端与 MCP 外部 Agent 双进程写同一
//! 本书时（跨进程锁只闸到"写操作串行"，管不到 tmp 文件名），保证两个
//! 进程的暂存文件互不相踩。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 目标同目录下的暂存文件名：`foo.toml.<pid>.<seq>.tmp`
fn staged_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map_or_else(|| std::ffi::OsString::from("file"), |n| n.to_os_string());
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".{}.{}.tmp", std::process::id(), seq));
    target.with_file_name(name)
}

/// 第一步：内容写入暂存文件并 fsync，返回暂存路径。原文件不受任何影响。
pub fn write_staged(target: impl AsRef<Path>, content: &str) -> std::io::Result<PathBuf> {
    let target = target.as_ref();
    let tmp = staged_path(target);
    let mut f = File::create(&tmp)?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    Ok(tmp)
}

/// 第二步：暂存文件 rename 到位并同步父目录（unix）。失败时清理暂存文件。
pub fn commit(staged: &Path, target: impl AsRef<Path>) -> std::io::Result<()> {
    let target = target.as_ref();
    match fs::rename(staged, target) {
        Ok(()) => {
            sync_parent_dir(target);
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(staged);
            Err(e)
        }
    }
}

/// 原子写入整份内容（= [`write_staged`] + [`commit`]）。
pub fn write(target: impl AsRef<Path>, content: &str) -> std::io::Result<()> {
    match write_staged(&target, content) {
        Ok(staged) => commit(&staged, target),
        Err(e) => Err(e),
    }
}

/// rename 落位后同步父目录，防掉电丢目录项。Windows 无法以 std 打开目录，跳过。
#[cfg(unix)]
fn sync_parent_dir(target: &Path) {
    if let Some(dir) = target.parent() {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_target: &Path) {}

// ============================================================================
// 交换式提交：替换目标的同时保留被替换的版本
// ============================================================================
//
// 提交窗口竞写的解法：`commit` 的 rename 会把「核对之后、落位之前」换入的
// 外部新稿直接盖掉。交换原语（macOS `renamex_np(RENAME_SWAP)`、Linux
// `renameat2(RENAME_EXCHANGE)`）在同一个原子操作里完成「目标 ← 暂存内容、
// 被替换版本 → displaced」，调用方随后核对 displaced：是预期旧版本则删除，
// 是外部写者的新稿则换回目标——任何人的字都不会丢。

/// 测试缝（不出现在文档里）：交换后端。生产环境从不设置，默认走平台原语。
#[doc(hidden)]
pub mod test_hooks {
    /// 交换后端
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SwapBackend {
        /// 用两次 rename 模拟 Windows `ReplaceFileW` 的结果语义：
        /// 先 rename(target→backup)，再 rename(replacement→target)，backup
        /// 用 `.displaced` 命名——`commit_swapped` / `restore_swapped` 在该
        /// 后端下返回与 Windows 相同的结局：displaced 路径每次都变、旧
        /// displaced 被消耗。供 macOS/Linux 上验证「按返回的 displaced
        /// 继续」的调用方逻辑。
        ReplaceWithBackup,
    }

    thread_local! {
        static SWAP_BACKEND: std::cell::RefCell<Option<SwapBackend>> =
            const { std::cell::RefCell::new(None) };
    }

    /// 安装 / 卸载交换后端（线程局部；测试结束须置回 None）
    pub fn set_swap_backend(backend: Option<SwapBackend>) {
        SWAP_BACKEND.with(|b| *b.borrow_mut() = backend);
    }

    /// 当前后端（仅本模块内部使用）
    pub(super) fn current_backend() -> Option<SwapBackend> {
        SWAP_BACKEND.with(|b| *b.borrow())
    }
}

/// 测试缝后端：两次 rename 模拟 `ReplaceFileW(target, replacement, backup)`。
/// 第一步失败（target 不存在 / 权限等）原样报错；第二步失败时尽力把 backup
/// 放回 target（真实 `ReplaceFileW` 是原子的，模拟做不到，尽力不留半截盘面）
fn commit_swapped_replace_with_backup(staged: &Path, target: &Path) -> std::io::Result<Swapped> {
    let backup = displaced_path(target);
    std::fs::rename(target, &backup)?;
    match std::fs::rename(staged, target) {
        Ok(()) => {
            sync_parent_dir(target);
            Ok(Swapped::Exchanged { displaced: backup })
        }
        Err(e) => {
            let _ = std::fs::rename(&backup, target);
            Err(e)
        }
    }
}

/// 测试缝后端：两次 rename 模拟 `ReplaceFileW(target, displaced, backup)`，
/// 返回新写出的 backup 路径（旧 displaced 被消耗），与 Windows 语义一致
fn restore_swapped_replace_with_backup(
    displaced: &Path,
    target: &Path,
) -> std::io::Result<RestoreOutcome> {
    let backup = displaced_path(target);
    std::fs::rename(target, &backup)?;
    match std::fs::rename(displaced, target) {
        Ok(()) => {
            sync_parent_dir(target);
            Ok(RestoreOutcome::Swapped { displaced: backup })
        }
        Err(e) => {
            let _ = std::fs::rename(&backup, target);
            Err(e)
        }
    }
}

/// [`Swapped`]：[`commit_swapped`] 的结局
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Swapped {
    /// 已交换：`target` ← `staged` 内容；交换瞬间 `target` 位置上的内容
    /// （无论是谁写的）落在 `displaced` 路径上
    Exchanged {
        /// 被替换下来的版本所在的路径。
        /// unix = `staged` 路径本身（交换后它持有旧目标内容）；
        /// Windows = 同目录 `foo.md.<pid>.<seq>.displaced` 备份文件
        /// （由 `ReplaceFileW` 写出，`restore_swapped` 后被消耗）
        displaced: PathBuf,
    },
    /// 平台 / 文件系统不支持（调用方退回「核对后 rename」）
    Unsupported,
}

/// 原子交换两个已存在的路径。
///
/// `Ok(true)` = 已交换（此后 `a` 上是 `b` 的原内容，`b` 上是 `a` 的原内容）；
/// `Ok(false)` = 平台 / 文件系统不支持交换原语（调用方退回核对后 rename）；
/// `Err` = 交换本身失败（路径不存在 / 权限等）。
pub fn exchange(a: impl AsRef<Path>, b: impl AsRef<Path>) -> std::io::Result<bool> {
    let a = a.as_ref();
    let b = b.as_ref();
    exchange_raw(a, b)
}

/// `target` ← `staged`，交换瞬间 `target` 位置上的内容保留到 `displaced`。
///
/// 与 [`commit`] 的差别：rename 只保证"换入新内容"，谁也不记得被换掉的
/// 是什么；交换式提交把被换下的版本交还给调用方核对，外部写者换进来的
/// 新稿因此可以被完整换回，而不是被静默覆盖。
pub fn commit_swapped(staged: &Path, target: &Path) -> std::io::Result<Swapped> {
    if test_hooks::current_backend() == Some(test_hooks::SwapBackend::ReplaceWithBackup) {
        return commit_swapped_replace_with_backup(staged, target);
    }
    commit_swapped_raw(staged, target)
}

/// [`restore_swapped`] 的结局：只有一种——已换回，且换回前 `target` 位置
/// 上的内容保留在 `displaced`。换回前目标位置上无论是什么（包括换回期间
/// 又一次外部写入的新稿）都落在这份 displaced 上，由调用方核对内容后清理
/// 或继续换回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// 已换回。返回的 `displaced` 路径按平台不同：
    /// - unix = 交换后的原 displaced 路径（**路径不变**，内容换成换回前
    ///   target 的内容）；
    /// - Windows `ReplaceFileW` / 测试缝 `ReplaceWithBackup` 后端 = 本次
    ///   写出的 backup 文件（**新路径** `foo.md.<pid>.<seq>.displaced`；
    ///   传入的旧 displaced 作为 replacement 被消耗、不再存在）。
    ///
    /// 调用方必须按返回值继续换回循环，不能沿用第一次交换得到的路径。
    Swapped { displaced: PathBuf },
}

/// 把 `displaced` 上的内容换回 `target`（撤销一次 [`commit_swapped`]）。
///
/// 换回前 `target` 位置上的内容保留在返回的 `displaced` 上：
/// - unix = 再交换一次，返回的 `displaced` 与传入路径相同（内容互换）；
/// - Windows = `ReplaceFileW(target, displaced, backup)`，backup 参数
///   **不得为空**——换回前 target 上的内容（可能是换回期间又一次外部
///   写入的新稿）必须保留下来，否则会在连续竞写中丢稿；返回的
///   `displaced` 是新写出的 backup 文件，传入的 displaced 被消耗。
pub fn restore_swapped(displaced: &Path, target: &Path) -> std::io::Result<RestoreOutcome> {
    if test_hooks::current_backend() == Some(test_hooks::SwapBackend::ReplaceWithBackup) {
        return restore_swapped_replace_with_backup(displaced, target);
    }
    restore_swapped_raw(displaced, target)
}

/// 同目录下的 displaced（备份）文件名：`foo.md.<pid>.<seq>.displaced`
fn displaced_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map_or_else(|| std::ffi::OsString::from("file"), |n| n.to_os_string());
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".{}.{}.displaced", std::process::id(), seq));
    target.with_file_name(name)
}

/// `EINVAL` / `ENOSYS` / `EOPNOTSUPP` / `EXDEV` → 不支持；其余原样返回
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
fn unsupported_or_err(e: std::io::Error) -> std::io::Result<bool> {
    match e.raw_os_error() {
        Some(code)
            if code == libc::EINVAL
                || code == libc::ENOSYS
                || code == libc::EOPNOTSUPP
                || code == libc::EXDEV =>
        {
            Ok(false)
        }
        _ => Err(e),
    }
}

#[cfg(target_vendor = "apple")]
fn exchange_raw(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(a.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "路径含 NUL"))?;
    let to = CString::new(b.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "路径含 NUL"))?;
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    if rc == 0 {
        Ok(true)
    } else {
        unsupported_or_err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn exchange_raw(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::ffi::CString;
    use std::os::raw::{c_int, c_ulong};
    use std::os::unix::ffi::OsStrExt;
    const AT_FDCWD: c_int = -100;
    const RENAME_EXCHANGE: c_ulong = 2;
    let from = CString::new(a.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "路径含 NUL"))?;
    let to = CString::new(b.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "路径含 NUL"))?;
    // 走 syscall 而非 glibc 的 renameat2 包装：老 glibc 没有该符号
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            AT_FDCWD,
            from.as_ptr(),
            AT_FDCWD,
            to.as_ptr(),
            RENAME_EXCHANGE,
        ) as c_int
    };
    if rc == 0 {
        Ok(true)
    } else {
        unsupported_or_err(std::io::Error::last_os_error())
    }
}

#[cfg(all(unix, not(any(target_vendor = "apple", target_os = "linux"))))]
fn exchange_raw(_a: &Path, _b: &Path) -> std::io::Result<bool> {
    Ok(false) // 其它 unix 平台暂无交换原语封装
}

#[cfg(not(unix))]
fn exchange_raw(_a: &Path, _b: &Path) -> std::io::Result<bool> {
    Ok(false) // Windows 没有交换原语
}

#[cfg(unix)]
fn commit_swapped_raw(staged: &Path, target: &Path) -> std::io::Result<Swapped> {
    match exchange_raw(staged, target)? {
        true => {
            sync_parent_dir(target);
            Ok(Swapped::Exchanged {
                displaced: staged.to_path_buf(),
            })
        }
        false => Ok(Swapped::Unsupported),
    }
}

#[cfg(not(any(unix, windows)))]
fn commit_swapped_raw(_staged: &Path, _target: &Path) -> std::io::Result<Swapped> {
    Ok(Swapped::Unsupported)
}

#[cfg(unix)]
fn restore_swapped_raw(displaced: &Path, target: &Path) -> std::io::Result<RestoreOutcome> {
    match exchange_raw(displaced, target)? {
        true => {
            sync_parent_dir(target);
            // displaced 上现在是 target 换回前的内容（unix 路径不变），
            // 由调用方核对并清理
            Ok(RestoreOutcome::Swapped {
                displaced: displaced.to_path_buf(),
            })
        }
        // 首次交换成功过、恢复却报不支持：同一文件系统上不应发生，如实报错
        false => Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "当前文件系统不支持交换原语，无法恢复被替换版本",
        )),
    }
}

#[cfg(not(any(unix, windows)))]
fn restore_swapped_raw(_displaced: &Path, _target: &Path) -> std::io::Result<RestoreOutcome> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "当前平台不支持交换式恢复",
    ))
}

#[cfg(windows)]
const REPLACEFILE_WRITE_THROUGH: u32 = 0x1;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn ReplaceFileW(
        lpreplacedfilename: *const u16,
        lpreplacementfilename: *const u16,
        lpbackupfilename: *const u16,
        dwreplaceflags: u32,
        lpexclude: *mut core::ffi::c_void,
        lpreserved: *mut core::ffi::c_void,
    ) -> i32;
}

#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn commit_swapped_raw(staged: &Path, target: &Path) -> std::io::Result<Swapped> {
    let backup = displaced_path(target);
    let ok = unsafe {
        ReplaceFileW(
            wide(target).as_ptr(),
            wide(staged).as_ptr(),
            wide(&backup).as_ptr(),
            REPLACEFILE_WRITE_THROUGH,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
        )
    };
    if ok != 0 {
        sync_parent_dir(target);
        Ok(Swapped::Exchanged { displaced: backup })
    } else {
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            // ERROR_INVALID_FUNCTION(1) / ERROR_NOT_SUPPORTED(50) /
            // ERROR_CALL_NOT_IMPLEMENTED(120)：文件系统 / 平台不支持替换
            Some(1) | Some(50) | Some(120) => Ok(Swapped::Unsupported),
            _ => Err(partial_replace_error(e, &backup)),
        }
    }
}

/// `ReplaceFileW` 的部分失败（ERROR_UNABLE_TO_REMOVE_REPLACED 1175 /
/// ERROR_UNABLE_TO_MOVE_REPLACEMENT 1176 / ERROR_UNABLE_TO_MOVE_REPLACEMENT_2
/// 1177）：被替换的原文件可能已经被挪到 backup 名下。这里不动它，只把它的位置
/// 写进错误信息——调用方据此如实报告，绝不删除
#[cfg(windows)]
fn partial_replace_error(e: std::io::Error, backup: &Path) -> std::io::Error {
    if backup.exists() {
        std::io::Error::new(
            e.kind(),
            format!("{e}；被换下的原文件保留在 {}", backup.display()),
        )
    } else {
        e
    }
}

#[cfg(windows)]
fn restore_swapped_raw(displaced: &Path, target: &Path) -> std::io::Result<RestoreOutcome> {
    // backup 参数不得为空：换回前 target 上的内容（可能是换回期间又一次
    // 外部写入的新稿）必须保留下来，否则会在连续竞写中丢稿。文件名沿用
    // `<目标名>.<pid>.<seq>.displaced` 风格保证唯一（ReplaceFileW 要求
    // backup 文件不存在，由它创建）
    let backup = displaced_path(target);
    let ok = unsafe {
        ReplaceFileW(
            wide(target).as_ptr(),
            wide(displaced).as_ptr(),
            wide(&backup).as_ptr(),
            REPLACEFILE_WRITE_THROUGH,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
        )
    };
    if ok != 0 {
        sync_parent_dir(target);
        // 返回新写出的 backup 路径；旧 displaced 作为 replacement 已被
        // 消耗、不再存在
        Ok(RestoreOutcome::Swapped { displaced: backup })
    } else {
        Err(partial_replace_error(
            std::io::Error::last_os_error(),
            &backup,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_creates_and_replaces_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("structure.toml");

        write(&target, "第一版").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "第一版");

        write(&target, "第二版").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "第二版");

        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "成功后不应残留 .tmp: {leftovers:?}");
    }

    #[test]
    fn commit_failure_cleans_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        // 目标是个已存在的目录 → rename 必失败 → 暂存文件应被清理
        let target = dir.path().join("occupied");
        std::fs::create_dir(&target).unwrap();

        let staged = write_staged(&target, "内容").unwrap();
        assert!(commit(&staged, &target).is_err());
        assert!(!staged.exists(), "失败的暂存文件必须清理");
    }

    #[cfg(unix)]
    #[test]
    fn failed_stage_keeps_original_intact() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("scene.md");
        std::fs::write(&target, "完好原文").unwrap();

        // 父目录去写权限 → 暂存文件建不出来 → 原文件必须原样
        let mut perms = std::fs::metadata(dir.path()).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(dir.path(), perms).unwrap();
        let result = write(&target, "新内容");
        let mut perms = std::fs::metadata(dir.path()).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(dir.path(), perms).unwrap();

        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "完好原文");
    }

    /// 交换原语：交换后两路径内容互换。当前文件系统不支持时 Ok(false)，
    /// 盘面不动（同一断言覆盖两个分支，保证 Unsupported 分支有运行时观察）
    #[test]
    fn exchange_swaps_two_paths_or_reports_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.md");
        let b = dir.path().join("b.md");
        std::fs::write(&a, "甲的内容").unwrap();
        std::fs::write(&b, "乙的内容").unwrap();

        match exchange(&a, &b).unwrap() {
            true => {
                assert_eq!(std::fs::read_to_string(&a).unwrap(), "乙的内容");
                assert_eq!(std::fs::read_to_string(&b).unwrap(), "甲的内容");
            }
            false => {
                assert_eq!(std::fs::read_to_string(&a).unwrap(), "甲的内容");
                assert_eq!(std::fs::read_to_string(&b).unwrap(), "乙的内容");
            }
        }
    }

    /// commit_swapped：target ← staged，被替换版本落在 displaced；
    /// restore_swapped 把 displaced 上的内容换回 target。
    /// 交换路径逐字节断言；Unsupported 路径断言盘面与原语结果自洽
    #[test]
    fn commit_swapped_preserves_displaced_and_restore_swapped_restores() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("scene.md");
        std::fs::write(&target, "磁盘上的旧版本").unwrap();
        let staged = write_staged(&target, "要提交的新内容").unwrap();

        match commit_swapped(&staged, &target).unwrap() {
            Swapped::Exchanged { displaced } => {
                assert_eq!(std::fs::read_to_string(&target).unwrap(), "要提交的新内容");
                assert_eq!(
                    std::fs::read_to_string(&displaced).unwrap(),
                    "磁盘上的旧版本",
                    "被替换版本必须完整落在 displaced 上"
                );
                // 撤销：displaced 内容换回 target。平台语义自洽：
                // unix 交换 → 返回的 displaced 与传入同路径（内容换成我们
                // 的新内容）；Windows ReplaceFileW → 新 backup 路径，旧
                // displaced 被消耗
                let RestoreOutcome::Swapped { displaced: after } =
                    restore_swapped(&displaced, &target).unwrap();
                assert_eq!(std::fs::read_to_string(&target).unwrap(), "磁盘上的旧版本");
                if cfg!(windows) {
                    assert!(after != displaced, "Windows 换回应返回新 backup 路径");
                    assert!(!displaced.exists(), "Windows 换回后旧 displaced 应已被消耗");
                } else {
                    assert_eq!(after, displaced, "unix 交换路径的 displaced 路径不变");
                    assert!(displaced.exists(), "unix 交换后 displaced 应仍在");
                }
                assert_eq!(
                    std::fs::read_to_string(&after).unwrap(),
                    "要提交的新内容",
                    "换回前 target 上的内容必须保留在返回的 displaced 上"
                );
                std::fs::remove_file(&after).unwrap();
            }
            Swapped::Unsupported => {
                // 退路：盘面未动，暂存文件仍持有新内容
                assert_eq!(std::fs::read_to_string(&target).unwrap(), "磁盘上的旧版本");
                assert!(staged.exists());
                std::fs::remove_file(&staged).unwrap();
            }
        }
    }

    /// Windows 专用：`ReplaceFileW` 的 backup 参数必须保留换回前目标内容。
    /// commit 后目标上又出现一份竞写内容 → 换回后 target ← 第一次被换下的
    /// 内容、新返回的 displaced ← 第二份内容，两份都在、都能读
    #[cfg(windows)]
    #[test]
    fn windows_restore_preserves_target_content_in_new_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("scene.md");
        std::fs::write(&target, "磁盘上的旧版本").unwrap();
        let staged = write_staged(&target, "要提交的新内容").unwrap();

        let displaced = match commit_swapped(&staged, &target).unwrap() {
            Swapped::Exchanged { displaced } => displaced,
            Swapped::Unsupported => panic!("Windows 必须支持 ReplaceFileW 替换"),
        };
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "要提交的新内容");
        assert_eq!(
            std::fs::read_to_string(&displaced).unwrap(),
            "磁盘上的旧版本"
        );

        // 换回前目标上又出现一份外部内容（连续竞写）
        std::fs::write(&target, "换回前又落盘的竞写内容").unwrap();
        let RestoreOutcome::Swapped { displaced: backup2 } =
            restore_swapped(&displaced, &target).unwrap();
        // 目标 ← 第一次被换下的内容；新 displaced ← 第二份内容；旧 displaced 被消耗
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "磁盘上的旧版本");
        assert_eq!(
            std::fs::read_to_string(&backup2).unwrap(),
            "换回前又落盘的竞写内容"
        );
        assert!(backup2 != displaced, "每次换回应返回新的 backup 路径");
        assert!(!displaced.exists(), "旧 displaced 应已被 ReplaceFileW 消耗");
        std::fs::remove_file(&backup2).unwrap();
    }

    /// 测试缝后端（ReplaceWithBackup，任意平台可跑）：两次 rename 模拟
    /// ReplaceFileW——displaced 路径每次都变、旧 displaced 被消耗
    #[test]
    fn replace_with_backup_backend_mimics_replacefile_semantics() {
        use test_hooks::SwapBackend;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("scene.md");
        std::fs::write(&target, "磁盘上的旧版本").unwrap();
        let staged = write_staged(&target, "要提交的新内容").unwrap();

        test_hooks::set_swap_backend(Some(SwapBackend::ReplaceWithBackup));
        let displaced = match commit_swapped(&staged, &target).unwrap() {
            Swapped::Exchanged { displaced } => displaced,
            Swapped::Unsupported => panic!("测试缝后端不应报 Unsupported"),
        };
        assert!(staged != displaced, "模拟后端的 displaced 是新 backup 路径");
        assert!(!staged.exists(), "暂存文件应已落位到 target");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "要提交的新内容");
        assert_eq!(
            std::fs::read_to_string(&displaced).unwrap(),
            "磁盘上的旧版本"
        );

        std::fs::write(&target, "换回前又落盘的竞写内容").unwrap();
        let RestoreOutcome::Swapped { displaced: backup2 } =
            restore_swapped(&displaced, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "磁盘上的旧版本");
        assert_eq!(
            std::fs::read_to_string(&backup2).unwrap(),
            "换回前又落盘的竞写内容"
        );
        assert!(backup2 != displaced && !displaced.exists());
        std::fs::remove_file(&backup2).unwrap();
        test_hooks::set_swap_backend(None);
    }

    /// 交换原语对缺失路径不得报成功：有交换原语的平台上路径不存在是系统调用
    /// 失败 → Err（不是 Ok(false)：不支持与失败是两回事）；没有交换原语的平台
    /// （Windows 走 ReplaceFileW、不经过这里；其它 unix 暂无封装）原语一律报
    /// 「不支持」→ Ok(false)，同样不是成功。盘面都不动
    #[test]
    fn exchange_of_missing_path_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("ghost-a.md");
        let b = dir.path().join("ghost-b.md");
        std::fs::write(&b, "存在").unwrap();
        // 本平台有没有交换原语：用一对存在的文件探一次（与上面用例同一口径）
        let probe_a = dir.path().join("probe-a.md");
        let probe_b = dir.path().join("probe-b.md");
        std::fs::write(&probe_a, "1").unwrap();
        std::fs::write(&probe_b, "2").unwrap();
        let supported = exchange(&probe_a, &probe_b).unwrap();
        if supported {
            assert!(exchange(&a, &b).is_err(), "缺失路径必须是失败，不是不支持");
        } else {
            assert!(
                !exchange(&a, &b).unwrap(),
                "没有交换原语的平台：缺失路径也只能报不支持，不得报成功"
            );
        }
        assert!(!a.exists(), "盘面不动");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "存在");
    }
}

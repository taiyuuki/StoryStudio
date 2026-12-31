//! 全书查找替换 — 批量事务与恢复（接口冻结；实现见 feat/replace-transaction）
//!
//! 职责：把一份已核对过的 [`ReplacePlan`]（或一笔已完成的批次）作为一个
//! **事务**落到磁盘：先写恢复快照，再逐片段原子写入并记录进度；出错自动
//! 回滚；进程崩溃后能从盘面识别未完成批次并续做 / 回退；撤销是全有或全无的
//! 一致性校验，本身也记成一笔批次。本模块不加任何闸——调用方（Tauri 层）
//! 持项目写闸（`crate::project_lock`），整段事务在同一把写锁内完成。
//!
//! # 批次记录（落盘，`.novelstudio/` 内，不入 git）
//!
//! ```text
//! .novelstudio/replace/batches/<batch_id>/
//!   manifest.json    元数据 + 状态 + 每片段进度（权威状态；每次状态变化原子重写）
//!   snapshots.json   { "<fragment_id>": { "before": 整份原文件, "after": 整份新文件 } }
//!   progress.log     追加式进度日志：每写完 / 回滚一个片段追加一行并 fsync
//! ```
//!
//! 事务顺序（[`execute`]）：
//! 1. 建目录，写 `snapshots.json`（全部 before / after）→ fsync → 回读核对；
//!    写 `manifest.json`（state = Applying）。任一步失败：零写入，不产生批次记录
//! 2. 每个片段写之前，把 before 留进该片段的版本历史（`history::snapshot_content`）；
//!    留底失败 → 中止（进入第 4 步回滚）
//! 3. 逐片段：再读盘核对 == before → `journal::write_verified` 写 after →
//!    `progress.log` 追加一行并 fsync → `stats::record_change`（Manual 来源）
//! 4. 第 N 个片段写入失败：对其前面已写入的片段逐个（核对 == after 后）写回
//!    before。全部恢复 → `RolledBack`；有恢复不了的 → `FailedPartial`（盘面停在
//!    明确可恢复的状态，`manifest.json` 逐片段标明）
//! 5. 全部写完 → `Applied`
//!
//! 进程崩溃只会停在 Applying：`list_batches` / `batch_detail` 读到 Applying 的
//! 记录时按盘面重算每片段的真实状态（== after 写过、== before 未写、其它冲突），
//! 界面据此显示「未完成」；[`recover`] 在写闸内按同一判定续做（Complete）或
//! 回退（Rollback），遇冲突即停、一处不写。
//!
//! 撤销（[`undo`]）：只对 Applied 批次；对每个片段核对当前磁盘 == after，
//! 全部一致才动手（当前内容留进版本历史，再写回 before），并记成一笔
//! `kind = Undo` 的新批次（原批次 `Undone` + `undoneBy`）。任一片段不一致 →
//! `Conflict` 列出冲突片段，一处不动。撤销批次本身不可再撤销。
//!
//! 保留策略：最多保留最近 50 笔处于终态（Applied / RolledBack / Undone）的批次，
//! 创建新批次时清理更早的；Applying 与 FailedPartial 永不自动清理。
//!
//! 契约（接口冻结）：类型字段不得增删改名，函数签名不变。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::StudioError;
use crate::replace_engine::{MatchOptions, ReplacePlan, ReplaceScope};

// ============================================================================
// 数据模型
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BatchKind {
    /// 批量替换
    Replace,
    /// 撤销某笔替换
    Undo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BatchState {
    /// 已建记录、尚未写完（进程崩溃会停在这里）
    Applying,
    /// 全部写入并回读校验通过
    Applied,
    /// 写入失败后已把写过的片段全部恢复成替换前内容
    RolledBack,
    /// 写入失败且自动回滚未能全部完成（需人工恢复）
    FailedPartial,
    /// 已被一笔撤销批次整体撤销
    Undone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FragmentBatchStatus {
    /// 尚未写入
    Pending,
    /// 已写入（盘面 == after）
    Written,
    /// 写入后已回滚（盘面 == before）
    RolledBack,
    /// 盘面既不是 before 也不是 after（预览 / 写入后被别处改过）
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchFragment {
    pub fragment_id: String,
    pub scene_id: String,
    pub chapter_id: String,
    pub chapter_title: String,
    /// 该片段应用的命中数
    pub match_count: usize,
    pub status: FragmentBatchStatus,
}

/// 批次摘要（历史列表用；`writtenFragments` 等按盘面现状给出）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchSummary {
    pub id: String,
    pub kind: BatchKind,
    pub created_ms: u64,
    /// 进入终态的时间；Applying 为 None
    pub finished_ms: Option<u64>,
    pub state: BatchState,
    /// 替换条件（撤销批次记的是原批次的条件，展示用）
    pub options: MatchOptions,
    pub scope: ReplaceScope,
    pub total_matches: usize,
    pub total_fragments: usize,
    /// 当前已写入的片段数
    pub written_fragments: usize,
    pub chapters: usize,
    /// 失败 / 未完成原因
    pub message: Option<String>,
    /// 被哪笔撤销批次撤销
    pub undone_by: Option<String>,
    /// 撤销批次：撤销的是哪一笔
    pub undoes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDetail {
    pub summary: BatchSummary,
    pub fragments: Vec<BatchFragment>,
}

/// 执行时的选择：全部匹配项，或明确的匹配项 ID 列表（必须是计划里的 ID）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Selection {
    All,
    Matches { ids: Vec<String> },
}

/// 冲突片段（撤销 / 恢复被阻止时逐条列出）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FragmentConflict {
    pub fragment_id: String,
    pub scene_id: String,
    pub chapter_title: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ExecuteOutcome {
    /// 全部写入成功
    Applied {
        batch: BatchSummary,
        changed_fragment_ids: Vec<String>,
    },
    /// 预览后被选中的片段在盘上变了或不在原位置：一处都没写，列出变化的片段
    Stale { changed_fragment_ids: Vec<String> },
    /// 写入过程出错，附带批次的真实状态：
    /// `RolledBack` = 已全部回滚、盘面未变；`FailedPartial` = 需人工恢复
    Failed {
        batch: Option<BatchSummary>,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum UndoOutcome {
    Undone {
        batch: BatchSummary,
        undo_batch_id: String,
        changed_fragment_ids: Vec<String>,
    },
    /// 当前内容与批次写入结果不一致：一处都没动
    Conflict {
        conflicts: Vec<FragmentConflict>,
        message: String,
    },
    Failed {
        batch: Option<BatchSummary>,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoverAction {
    /// 续做：把未写的片段写完（盘面 == before 才写；== after 视为已写）
    Complete,
    /// 回退：把已写的片段恢复成替换前内容（盘面 == after 才恢复）
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RecoverOutcome {
    Recovered {
        batch: BatchSummary,
        changed_fragment_ids: Vec<String>,
    },
    Conflict {
        conflicts: Vec<FragmentConflict>,
        message: String,
    },
    Failed {
        batch: Option<BatchSummary>,
        message: String,
    },
}

// ============================================================================
// API
// ============================================================================

/// 按计划执行批量替换（调用方持写闸，且已按指纹核对过计划）。
///
/// 只写 `selection` 选中的命中所在的片段；每个片段只应用它被选中的命中。
/// 永远返回 `Ok(ExecuteOutcome)`——写入失败通过 `Failed` 如实报告，不伪装成功。
pub fn execute(
    root: &Path,
    plan: &ReplacePlan,
    selection: &Selection,
) -> Result<ExecuteOutcome, StudioError> {
    let _ = (root, plan, selection);
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 撤销一笔 Applied 批次（调用方持写闸）；见模块文档
pub fn undo(root: &Path, batch_id: &str) -> Result<UndoOutcome, StudioError> {
    let _ = (root, batch_id);
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 全部批次摘要，按创建时间倒序；Applying 的记录按盘面现状给出进度
pub fn list_batches(root: &Path) -> Result<Vec<BatchSummary>, StudioError> {
    let _ = root;
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 单笔批次详情（逐片段状态按盘面现状给出）
pub fn batch_detail(root: &Path, batch_id: &str) -> Result<BatchDetail, StudioError> {
    let _ = (root, batch_id);
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 恢复未完成的批次（Applying / FailedPartial）：续做或回退（调用方持写闸）
pub fn recover(
    root: &Path,
    batch_id: &str,
    action: RecoverAction,
) -> Result<RecoverOutcome, StudioError> {
    let _ = (root, batch_id, action);
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 测试缝（不出现在文档里）：故障注入。生产环境从不设置，调用为空操作。
#[doc(hidden)]
pub mod test_hooks {
    /// 故障点
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Fault {
        /// 写批次快照（snapshots.json）时失败（模拟备份失败 / 磁盘空间不足）
        SnapshotWrite,
        /// 给第 n 个（1 起）片段留版本历史时失败
        HistorySnapshot { nth: usize },
        /// 写第 n 个（1 起）片段正文时失败（模拟第 N 个文件写入失败）
        FragmentWrite { nth: usize },
        /// 自动回滚时写第 n 个（1 起）片段失败
        RollbackWrite { nth: usize },
        /// 写完第 n 个（1 起）片段后模拟进程崩溃：立即停止、不回滚、
        /// 不更新 manifest（盘面停在 Applying）
        CrashAfterWrites { nth: usize },
    }

    /// 安装 / 卸载钩子（线程局部；测试结束须置回 None）
    pub fn set_fault(fault: Option<Fault>) {
        let _ = fault;
    }
}

//! 全书查找替换 — 对外入口（接口冻结；实现见 feat/replace-transaction）
//!
//! 把预览引擎（[`crate::replace_engine`]）与批量事务（[`crate::replace_batch`]）
//! 接成完整流程，并保管进程内的计划表：预览算出的计划留在后端，前端只拿
//! `planId` 与展示数据；执行时只回传 `planId` 与勾选的匹配项 ID，**不接受**
//! 前端传入的文件路径、偏移量或改写后的正文。
//!
//! 不加任何闸：调用方（Tauri 层）按操作持项目的读守卫（预览 / 列表 / 详情）
//! 或写守卫（执行 / 撤销 / 恢复），与 MCP、CLI 的写在同一把项目锁上排队。
//!
//! 契约（接口冻结）：类型字段不得增删改名，函数签名不变。

use std::path::Path;

use crate::error::StudioError;
use crate::replace_batch::{
    batch_detail as batch_detail_inner, execute as execute_batch,
    list_batches as list_batches_inner, recover as recover_batch, undo as undo_batch,
};
pub use crate::replace_batch::{
    BatchDetail, BatchFragment, BatchKind, BatchState, BatchSummary, ExecuteOutcome,
    FragmentBatchStatus, FragmentConflict, RecoverAction, RecoverOutcome, Selection, UndoOutcome,
};
pub use crate::replace_engine::{
    apply_matches, content_fingerprint, preview as compute_plan, MatchOptions, PlanFragment,
    PlanMatch, PlanSummary, ReplacePlan, ReplaceScope, UnreadableFragment, CONTEXT_CHARS,
};

/// 进程内计划表最多保留的计划数（更早的淘汰）
pub const MAX_PLANS: usize = 8;

/// 计算计划并登记到进程内计划表（调用方持读守卫）
pub fn preview(
    root: &Path,
    options: &MatchOptions,
    scope: &ReplaceScope,
) -> Result<ReplacePlan, StudioError> {
    let _ = (root, options, scope);
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 按计划 ID 执行（调用方持写闸）：
/// 1. 从计划表取回计划；取不到（已淘汰 / 进程重启）→ `Config`「预览已失效，请重新预览」
/// 2. `root` 与计划的 `project_root`、`book_id` 必须一致，否则 `Config`
/// 3. 逐个核对选中命中所在的片段：文件指纹 == 计划指纹，且仍在计划的场景 / 章节
///    位置上；任一不符 → `Ok(Stale { changed_fragment_ids })`，一处不写
/// 4. 交给 [`execute_batch`]
pub fn execute(
    root: &Path,
    plan_id: &str,
    selection: &Selection,
) -> Result<ExecuteOutcome, StudioError> {
    let _ = (root, plan_id, selection, execute_batch);
    Err(StudioError::Config("契约桩：待任务 B 实现".into()))
}

/// 撤销一笔批次（调用方持写闸）；见 [`crate::replace_batch`]
pub fn undo(root: &Path, batch_id: &str) -> Result<UndoOutcome, StudioError> {
    undo_batch(root, batch_id)
}

/// 批次历史（调用方持读守卫）
pub fn list_batches(root: &Path) -> Result<Vec<BatchSummary>, StudioError> {
    list_batches_inner(root)
}

/// 批次详情（调用方持读守卫）
pub fn batch_detail(root: &Path, batch_id: &str) -> Result<BatchDetail, StudioError> {
    batch_detail_inner(root, batch_id)
}

/// 恢复未完成批次（调用方持写闸）
pub fn recover(
    root: &Path,
    batch_id: &str,
    action: RecoverAction,
) -> Result<RecoverOutcome, StudioError> {
    recover_batch(root, batch_id, action)
}

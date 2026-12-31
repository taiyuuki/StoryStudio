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

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use story_project_format::ProjectPaths;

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

/// 进程内计划表最多保留的计划数（更早的淘汰）。
///
/// 淘汰只是内存安全阀，不是正确性机制（取不到计划报「预览已失效，请重新
/// 预览」）。数值留出余量：计划表是进程级共享，同一进程里并行的测试会互相
/// 登记计划，贴着用例数上限会让别人的计划在执行前被淘汰
pub const MAX_PLANS: usize = 16;

/// 进程内计划表：登记顺序保存，超出 [`MAX_PLANS`] 淘汰最早登记的计划
static PLANS: OnceLock<Mutex<Vec<ReplacePlan>>> = OnceLock::new();

fn plan_table() -> &'static Mutex<Vec<ReplacePlan>> {
    PLANS.get_or_init(|| Mutex::new(Vec::new()))
}

fn register_plan_inner(plan: ReplacePlan) {
    let mut table = plan_table().lock().unwrap();
    // 同 plan_id 重新登记时覆盖（预览重试不产生重复条目）
    match table.iter_mut().find(|p| p.plan_id == plan.plan_id) {
        Some(slot) => *slot = plan,
        None => {
            table.push(plan);
            while table.len() > MAX_PLANS {
                table.remove(0); // 淘汰最早登记的
            }
        }
    }
}

/// 测试缝（不出现在文档里）：登记手工构造的计划。引擎由并行任务实现，
/// 端到端用例先用它把计划送进计划表；与真实引擎的联调在集成时完成。
#[doc(hidden)]
pub fn register_plan(plan: ReplacePlan) {
    register_plan_inner(plan);
}

/// 计算计划并登记到进程内计划表（调用方持读守卫）
pub fn preview(
    root: &Path,
    options: &MatchOptions,
    scope: &ReplaceScope,
) -> Result<ReplacePlan, StudioError> {
    let plan = crate::replace_engine::preview(root, options, scope)?;
    register_plan_inner(plan.clone());
    Ok(plan)
}

/// 按计划 ID 执行（调用方持写闸）：
/// 1. 从计划表取回计划；取不到（已淘汰 / 进程重启）→ `Config`「预览已失效，请重新预览」
/// 2. `root` 与计划的 `project_root`、`book_id` 必须一致，否则 `Config`
/// 3. 逐个核对**会写入的片段**（至少有一条「被选中且替换后正文会变」的命中，
///    与 [`execute_batch`] 的写入范围同口径）：文件指纹 == 计划指纹，仍挂在
///    计划的场景 / 章节上，章节仍在当前阅读序（`structure.book.chapters`）里，
///    并仍落在所选范围之内（章 / 场景按 ID 核对；卷归属按当前盘面重算，与
///    预览同口径）；任一不符 → `Ok(Stale { changed_fragment_ids })`，一处不写
/// 4. 交给 [`execute_batch`]
pub fn execute(
    root: &Path,
    plan_id: &str,
    selection: &Selection,
) -> Result<ExecuteOutcome, StudioError> {
    // 1. 取回计划（进程重启 / 被淘汰后计划表为空，必须重新预览）
    let plan = {
        let table = plan_table().lock().unwrap();
        table.iter().find(|p| p.plan_id == plan_id).cloned()
    }
    .ok_or_else(|| StudioError::Config("预览已失效，请重新预览".into()))?;

    // 2. 项目根与书目必须一致：计划里的偏移量只对那份内容成立
    if root.to_string_lossy() != plan.project_root {
        return Err(StudioError::Config(format!(
            "预览属于其它项目（{}），请重新预览",
            plan.project_root
        )));
    }
    let paths = ProjectPaths::new(root);
    let structure = crate::mutations::load_structure(&paths)?;
    if structure.book.id != plan.book_id {
        return Err(StudioError::Config("书目与预览时不一致，请重新预览".into()));
    }

    // 3. 选中命中必须都在计划里（防前端回传过期的匹配项 ID）。
    //    用 HashSet：全选时这一步对每条命中都要查一次，全书的命中量级上万，
    //    Vec::contains 会退化成 O(n²)
    let selected_ids: HashSet<&str> = match selection {
        Selection::All => plan.matches.iter().map(|m| m.id.as_str()).collect(),
        Selection::Matches { ids } => {
            if ids.is_empty() {
                return Err(StudioError::Config("没有选中任何匹配项".into()));
            }
            let known: HashSet<&str> = plan.matches.iter().map(|m| m.id.as_str()).collect();
            if let Some(unknown) = ids.iter().find(|id| !known.contains(id.as_str())) {
                return Err(StudioError::Config(format!(
                    "预览已失效：包含未知匹配项 {unknown}"
                )));
            }
            ids.iter().map(String::as_str).collect()
        }
    };

    // 4. 逐片段核对：指纹一致、仍挂在计划的场景 / 章节位置上，且仍在当前
    //    阅读序与所选范围之内（卷归属按当前盘面重算）；任一不符 → Stale
    //    （只核对会写入的片段，与 [`execute_batch`] 的写入范围同口径：至少有
    //    一条「被选中且替换后正文会变（matched != replaced）」的命中；
    //    changes == false、未被选中、或选中命中全是原样替换的片段不在范围内。
    //    用户在预览后把章节移卷 / 移出阅读序、把片段挪走，计划就该作废，
    //    不能按旧范围继续改写）
    let selected_fragments: HashSet<&str> = plan
        .matches
        .iter()
        .filter(|m| selected_ids.contains(&m.id.as_str()) && m.matched != m.replaced)
        .map(|m| m.fragment_id.as_str())
        .collect();
    // 卷归属与引擎预览同口径：走 `scene_index::load_volumes`（chapters.toml 的
    // volume_order + outline.toml 卷名），缺失按 0；卷数据损坏只影响卷号归零，
    // 与预览同样的宽容语义，不因此报错
    let mut volume_warnings = Vec::new();
    let (_, chapter_volumes) = crate::scene_index::load_volumes(&paths, &mut volume_warnings);
    let mut stale = Vec::new();
    for pf in &plan.fragments {
        if !pf.changes || !selected_fragments.contains(pf.fragment_id.as_str()) {
            continue;
        }
        // 阅读序：章在 book.chapters 里、场景挂在章下、片段挂在场景下
        let in_reading_order = structure.book.chapters.iter().any(|c| c == &pf.chapter_id)
            && structure
                .chapter
                .get(&pf.chapter_id)
                .is_some_and(|c| c.scenes.iter().any(|s| s == &pf.scene_id))
            && structure
                .scene
                .get(&pf.scene_id)
                .is_some_and(|s| s.fragments.iter().any(|f| f == &pf.fragment_id));
        // 范围归属：与引擎预览的收窄口径一致
        let in_scope =
            scope_covers_fragment(&plan.scope, &pf.chapter_id, &pf.scene_id, &chapter_volumes);
        let fresh = paths
            .file_for_id(&pf.fragment_id)
            .and_then(|p| std::fs::read_to_string(p).ok());
        let intact = match fresh {
            Some(content) => {
                crate::replace_engine::content_fingerprint(&content) == pf.fingerprint
                    && in_reading_order
                    && in_scope
            }
            None => false,
        };
        if !intact {
            stale.push(pf.fragment_id.clone());
        }
    }
    if !stale.is_empty() {
        return Ok(ExecuteOutcome::Stale {
            changed_fragment_ids: stale,
        });
    }
    execute_batch(root, &plan, selection)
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

/// 范围归属核对（与引擎预览的收窄口径一致）：计划里的片段是否仍落在所选范围。
/// 卷序号取当前盘面的 chapters.toml / outline.toml——与
/// `replace_engine::build_plan` 一样走 `scene_index::load_volumes`，缺失按 0；
/// `All` 只要求片段仍在阅读序里（阅读序本身在调用处单独核对）
fn scope_covers_fragment(
    scope: &ReplaceScope,
    chapter_id: &str,
    scene_id: &str,
    chapter_volumes: &BTreeMap<String, u32>,
) -> bool {
    match scope {
        ReplaceScope::All => true,
        ReplaceScope::Volume { order } => {
            chapter_volumes.get(chapter_id).copied().unwrap_or(0) == *order
        }
        ReplaceScope::Chapter { id } => id == chapter_id,
        ReplaceScope::Scene { id } => id == scene_id,
    }
}

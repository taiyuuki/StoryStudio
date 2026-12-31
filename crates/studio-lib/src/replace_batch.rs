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
//! 入口（[`crate::replace::execute`]）按计划指纹预检之后，[`execute`] 构造
//! 事务时会再次读盘，并按同一指纹逐片段复核：读到的内容不是预检通过的那
//! 一份（预检与构造之间被外部换稿 / 读不到）→ 整批 [`ExecuteOutcome::Stale`]，
//! 零写入、不建批次记录、不留版本历史。
//!
//! 事务顺序（[`execute`]）：
//! 1. 建目录，写 `snapshots.json`（全部 before / after）→ fsync → 回读核对；
//!    写 `manifest.json`（state = Applying）。任一步失败：零写入，不产生批次记录
//! 2. 每个片段写之前，把 before 留进该片段的版本历史（`history::snapshot_content`）；
//!    留底失败 → 中止（进入第 4 步回滚）
//! 3. 逐片段：再读盘核对 == before → `journal::commit_verified` 保留式写入
//!    after（提交窗口里被外部换稿的原样换回目标，绝不覆盖）→
//!    `progress.log` 追加一行并 fsync → `stats::record_change`（Manual 来源）
//! 4. 第 N 个片段写入失败：对其前面已写入的片段逐个（核对 == after 后）写回
//!    before。全部恢复 → `RolledBack`；有恢复不了的 → `FailedPartial`（盘面停在
//!    明确可恢复的状态，`manifest.json` 逐片段标明）。提交遇 `Manual`（换回
//!    失败 / 连续竞写，目标位置状态不确定、外部内容已保全）同样停在
//!    `FailedPartial`——绝不宣称「已全部回滚 / 盘面未变」
//! 5. 全部写完 → `Applied`
//!
//! 进程崩溃只会停在 Applying：`list_batches` / `batch_detail` 读到 Applying 的
//! 记录时按盘面重算每片段的真实状态（== after 写过、== before 未写、其它冲突），
//! 界面据此显示「未完成」；[`recover`] 在写闸内按同一判定续做（Complete）或
//! 回退（Rollback），遇冲突即停、一处不写。每个待写片段动手前还会重读核对
//! （必须仍是分类时看到的内容）：恢复期间被外部改动的片段记为冲突、绝不
//! 覆盖，也不给它留版本历史快照；写前核对之后才被换稿的片段由提交路径
//! 拦下（外部新稿原样换回，不动它的快照）；已写片段如实记录，批次保持
//! 未完成、可在历史里再次恢复。
//!
//! 撤销（[`undo`]）：只对 Applied 批次；对每个片段核对当前磁盘 == after，
//! 全部一致才动手（当前内容留进版本历史，再写回 before），并记成一笔
//! `kind = Undo` 的新批次（原批次 `Undone` + `undoneBy`）。任一片段不一致 →
//! `Conflict` 列出冲突片段，一处不动。撤销批次本身不可再撤销。
//!
//! 「撤销写入完成」与「原批次清单改成 Undone」是两次独立的原子写：中间的
//! 崩溃 / 写失败会让原批次清单停在 Applied。以撤销批次的终态为权威做两级
//! 处理——读路径按「存在 Applied 的撤销批次」推导原批次为 Undone（读时
//! 推导，不写盘；撤销未完成则说明「撤销未完成」且再次撤销被拒）；写路径
//! （再次 undo / [`recover`] 收尾撤销批次）在写闸内把清单自愈。
//!
//! 保留策略：最多保留最近 50 笔处于终态（Applied / RolledBack / Undone）的批次，
//! 创建新批次时清理更早的；Applying 与 FailedPartial 永不自动清理。
//!
//! 外部稿件副本（[`PreservedCopy`]）：提交窗口里被换下、实际保全下来的外部
//! 稿件随发现即时记进清单的 `preserved` 字段（片段 / 副本路径 / 人工处理
//! 提示），经 `preservedCopies` 随列表、详情与全部回执返回；一经写入不被
//! 进度重算覆盖，恢复续做 / 回退新产生的副本追加进原批次清单，撤销批次自己
//! 产生的副本记在撤销批次的清单里。只记录与返回，绝不读写副本内容；副本
//! 路径项目内存相对项目根（按组件以 `/` 拼接，跨机器、跨平台重开仍可定位；
//! 旧清单里的本平台分隔符读时统一为 `/`），项目外存绝对路径；旧清单没有
//! 该字段 → 视为空。
//!
//! 副本记录没能写进盘上清单（批次目录只读等）时，回执的 `recordSaved` 为
//! false，说明里当场给出每份副本的完整路径——不承诺「可在修改记录里找回」；
//! 从盘读出的列表 / 详情恒为 true。清单写失败不触发任何正文写回或删除。
//!
//! 契约（接口冻结）：类型字段不得增删改名，函数签名不变。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use story_project_format::ProjectPaths;

use crate::error::StudioError;
use crate::replace_engine::{MatchOptions, PlanMatch, ReplacePlan, ReplaceScope};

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

/// 提交窗口里被换下、实际保留下来的外部稿件副本。独立于可重算的进度摘要，
/// 一经写入不被 recompute 覆盖；旧清单没有该字段 → 空
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreservedCopy {
    /// 副本对应的片段
    pub fragment_id: String,
    /// 副本实际所在路径：项目内为相对项目根的路径（跨机器重开仍可定位）；
    /// 不在项目内时与 `absolute_path` 相同
    pub path: String,
    /// 保全时的绝对路径（用户可直接在 Finder / 资源管理器定位；项目被移动
    /// 后可能失效）。带 `#[serde(default)]` 兼容更早的记录
    #[serde(default)]
    pub absolute_path: String,
    /// 人工处理提示（说明这份副本的来历与「未覆盖、请人工核对后决定保留
    /// 哪一份」）
    pub note: String,
}

/// Conflict 带副本（副本已保全）的人工处理提示
const PRESERVED_NOTE_CONFLICT: &str =
    "提交窗口里被外部保存的稿件（较新一份），未覆盖，请人工核对后决定保留哪一份";

/// Manual（换回失败、目标位置状态不确定）的人工处理提示
const PRESERVED_NOTE_MANUAL: &str =
    "换回失败，外部稿件未覆盖，已保全；请人工核对目标位置与副本后决定保留哪一份";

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
    /// 提交窗口里实际保留下来的外部稿件副本（由清单的 `preserved` 同步写出；
    /// 旧记录无该字段 → 空）
    #[serde(default)]
    pub preserved_copies: Vec<PreservedCopy>,
    /// 本次回执 / 摘要里的 preserved_copies 是否已确认写入盘上的批次清单。
    /// 只有「批次有副本记录」且「最后一次清单写入失败」时为 false；从盘读出的
    /// list_batches / batch_detail 恒为 true；旧记录缺省 true
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub record_saved: bool,
}

/// `record_saved` 的缺省值：旧清单没有该字段 → 视为已落盘
fn default_true() -> bool {
    true
}

/// `record_saved` 为 true 时不输出键（旧前端 / 旧测试的 JSON 形态不变）；只有
/// 「记录未落盘」这一异常情形才带 `recordSaved: false`
fn is_true(value: &bool) -> bool {
    *value
}

/// 权威操作目标：按当前盘面算出的「这次动作会改写的片段 ID」
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTargets {
    /// 撤销：只对 Applied 的替换批次非空（= 全部片段）
    pub undo: Vec<String>,
    /// 续做：当前仍等于替换前内容、会被写成替换后内容的片段
    pub complete: Vec<String>,
    /// 回退：当前等于替换后内容、会被写回替换前内容的片段
    pub rollback: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDetail {
    pub summary: BatchSummary,
    pub fragments: Vec<BatchFragment>,
    /// 权威操作目标：按当前盘面算出的「这次动作会改写的片段 ID」
    pub action_targets: ActionTargets,
}

/// 执行时的选择：全部匹配项，或明确的匹配项 ID 列表（必须是计划里的 ID）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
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
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExecuteOutcome {
    /// 全部写入成功
    Applied {
        batch: BatchSummary,
        changed_fragment_ids: Vec<String>,
    },
    /// 预览后被选中的片段在盘上变了或不在原位置（入口预检或事务构造时的
    /// 指纹复核发现内容不是通过校验的那一份）：一处都没写，列出变化的片段
    Stale { changed_fragment_ids: Vec<String> },
    /// 写入过程出错，附带批次的真实状态：
    /// `RolledBack` = 已全部回滚、盘面未变；`FailedPartial` = 需人工恢复
    Failed {
        batch: Option<BatchSummary>,
        message: String,
        /// 本次调用实际造成的净改动：盘面内容与调用前不同的片段
        changed_fragment_ids: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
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
        /// 本次调用实际造成的净改动：盘面内容与调用前不同的片段
        changed_fragment_ids: Vec<String>,
    },
    Failed {
        batch: Option<BatchSummary>,
        message: String,
        /// 本次调用实际造成的净改动：盘面内容与调用前不同的片段
        changed_fragment_ids: Vec<String>,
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
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RecoverOutcome {
    Recovered {
        batch: BatchSummary,
        changed_fragment_ids: Vec<String>,
    },
    Conflict {
        conflicts: Vec<FragmentConflict>,
        message: String,
        /// 本次调用实际造成的净改动：盘面内容与调用前不同的片段
        changed_fragment_ids: Vec<String>,
    },
    Failed {
        batch: Option<BatchSummary>,
        message: String,
        /// 本次调用实际造成的净改动：盘面内容与调用前不同的片段
        changed_fragment_ids: Vec<String>,
    },
}

// ============================================================================
// 落盘格式（批次记录的内部形态；仅本模块读写）
// ============================================================================

/// 终态批次（Applied / RolledBack / Undone）保留上限
const KEEP_BATCHES: usize = 50;

/// 故障注入里外部写者追加的标记（保证内容既 != before 也 != after）
const TAMPER_MARKER: &str = "（外部写者插的一句）";

/// manifest.json 的落盘结构：摘要 + 逐片段状态（权威状态，每次状态变化原子重写）
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BatchManifest {
    summary: BatchSummary,
    fragments: Vec<BatchFragment>,
    /// 提交窗口里实际保留下来的外部稿件副本（权威记录；摘要里的
    /// `preservedCopies` 由 [`write_manifest`] 同步写出，重算进度不碰它）。
    /// 旧清单无该字段 → 空
    #[serde(default)]
    preserved: Vec<PreservedCopy>,
    /// 已确认写入盘上清单的副本（键：片段 ID + 路径）。不序列化：读入时就是
    /// 盘上已有的全部副本，每次清单写成功后并入内存里的全部副本。写失败时
    /// 只有「还有副本不在这里」才算记录未落盘——副本早已全部落盘、只是收尾
    /// 写失败的批次，不得被说成「修改记录里看不到这些副本」
    #[serde(skip)]
    saved_copies: HashSet<(String, String)>,
}

/// snapshots.json 的单个片段条目：整份原文件与新文件（含 frontmatter）
#[derive(Debug, Clone, Serialize, Deserialize)]
struct FragmentSnapshot {
    before: String,
    after: String,
}

/// snapshots.json 的落盘结构：fragment_id → 快照（按片段 ID 排序，序列化稳定）
type SnapshotMap = BTreeMap<String, FragmentSnapshot>;

/// 批次记录目录：`.novelstudio/replace/batches/`
fn batches_dir(root: &Path) -> PathBuf {
    root.join(".novelstudio").join("replace").join("batches")
}

fn batch_dir(root: &Path, batch_id: &str) -> PathBuf {
    batches_dir(root).join(batch_id)
}

/// 批次 ID 形态校验（防目录穿越）：`b-` 前缀 + 数字与连字符
fn valid_batch_id(batch_id: &str) -> bool {
    match batch_id.strip_prefix("b-") {
        Some(rest) => !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'),
        None => false,
    }
}

/// 进程内递增序号：同一毫秒里连建多笔批次也不会撞 ID
static BATCH_SEQ: AtomicU64 = AtomicU64::new(1);

fn new_batch_id() -> String {
    format!(
        "b-{}-{}",
        crate::journal::now_ms(),
        BATCH_SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// 批次状态的中文展示名（面向用户的错误消息用）
fn state_zh(state: BatchState) -> &'static str {
    match state {
        BatchState::Applying => "未完成（写入中）",
        BatchState::Applied => "已完成",
        BatchState::RolledBack => "已回滚",
        BatchState::FailedPartial => "失败且未完全恢复",
        BatchState::Undone => "已撤销",
    }
}

// ============================================================================
// 批次记录读写
// ============================================================================

fn load_manifest(dir: &Path) -> Result<BatchManifest, StudioError> {
    let raw = std::fs::read_to_string(dir.join("manifest.json"))
        .map_err(|e| StudioError::Io(format!("读取批次记录失败: {e}")))?;
    let mut manifest: BatchManifest = serde_json::from_str(&raw)
        .map_err(|e| StudioError::Config(format!("批次记录已损坏: {e}")))?;
    // 清单里的 preserved 是权威记录：摘要里的副本列表一律以它为准
    // （旧清单两处都没有 → 双空，兼容旧记录）。旧清单（Windows 写出）的相对
    // 路径带本平台分隔符：读时统一成 `/`，项目搬到别的系统仍能定位副本
    for copy in &mut manifest.preserved {
        copy.path = normalize_rel_path(&copy.path);
    }
    manifest.summary.preserved_copies = manifest.preserved.clone();
    // 记录就是从盘上读出来的：副本清单确实已落盘（清单里残留的 false 不作数）
    manifest.summary.record_saved = true;
    manifest.saved_copies = copy_keys(&manifest.preserved).collect();
    Ok(manifest)
}

fn load_snapshots(dir: &Path) -> Result<SnapshotMap, StudioError> {
    let raw = std::fs::read_to_string(dir.join("snapshots.json"))
        .map_err(|e| StudioError::Io(format!("读取批次快照失败: {e}")))?;
    serde_json::from_str(&raw).map_err(|e| StudioError::Config(format!("批次快照已损坏: {e}")))
}

/// manifest 每次状态变化都整体原子重写：崩溃 / 断电后记录仍然完整可读。
/// 用紧凑 JSON——千片段级别的清单会随片段数线性变大，每次重写都走这条路，
/// pretty 缩进在 debug 构建下是可感知的开销。
///
/// 同时维护摘要的 `record_saved`：盘上清单不带「未落盘」标记（写成功的那一刻
/// 记录就落盘了），写失败时把内存摘要标成未落盘——批次有副本记录时，回执
/// 据此当场给出副本位置。清单写失败只是记录问题，不触发任何正文写回或删除
fn write_manifest(
    root: &Path,
    dir: &Path,
    manifest: &mut BatchManifest,
) -> Result<(), StudioError> {
    // 摘要里的副本列表由清单同步写出：preserved 是权威记录，读写都保持一致
    manifest.summary.preserved_copies = manifest.preserved.clone();
    manifest.summary.record_saved = true;
    let result = serde_json::to_string(manifest)
        .map_err(|e| StudioError::Io(format!("批次记录序列化失败: {e}")))
        .and_then(|json| {
            crate::journal::write_verified(
                root,
                "replace_manifest",
                &dir.join("manifest.json"),
                &json,
            )
        });
    match result {
        Ok(()) => manifest.saved_copies.extend(copy_keys(&manifest.preserved)),
        Err(e) => {
            if has_unsaved_copies(manifest) {
                manifest.summary.record_saved = false;
            }
            return Err(e);
        }
    }
    Ok(())
}

/// 副本记录的键：片段 ID + 路径（与去重口径一致）
fn copy_keys(copies: &[PreservedCopy]) -> impl Iterator<Item = (String, String)> + '_ {
    copies
        .iter()
        .map(|c| (c.fragment_id.clone(), c.path.clone()))
}

/// 是否还有副本记录没写进盘上清单
fn has_unsaved_copies(manifest: &BatchManifest) -> bool {
    copy_keys(&manifest.preserved).any(|k| !manifest.saved_copies.contains(&k))
}

/// 回执说明的收尾：批次有副本记录、且最后一次清单写入失败（`record_saved`
/// 为 false）时，在原说明之后追加「历史记录保存失败」与逐份副本的绝对路径
/// ——修改记录里看不到这些副本，回执是用户唯一能拿到位置的地方。其余情况
/// 原样返回。`record_error` 是最后一次清单写入失败的原因
fn receipt_message(
    manifest: &BatchManifest,
    record_error: Option<&str>,
    message: String,
) -> String {
    if manifest.summary.record_saved || !has_unsaved_copies(manifest) {
        return message;
    }
    let copies = manifest
        .preserved
        .iter()
        .filter(|c| {
            !manifest
                .saved_copies
                .contains(&(c.fragment_id.clone(), c.path.clone()))
        })
        .map(|c| format!("片段 {}：{}", c.fragment_id, c.absolute_path))
        .collect::<Vec<_>>()
        .join("；");
    format!(
        "{message}；历史记录保存失败（{}），修改记录里看不到这些副本，请立即按下面的位置人工核对：{copies}",
        record_error.unwrap_or("原因未知")
    )
}

/// 副本路径的可移植口径：项目内 → 相对项目根、按组件以 `/` 拼接的路径
/// （跨机器、跨平台重开仍可定位）；不在项目内 → 绝对路径
fn preserved_path_rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(portable_rel_path)
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

/// 相对路径的可移植形态：按组件拼接、统一 `/` 分隔——Windows 写出的清单
/// （`.novelstudio\replace\raced\x.md`）搬到 macOS / Linux 后仍能拼出有效
/// 路径。空相对路径没有组件，回退到整体字符串
fn portable_rel_path(rel: &Path) -> String {
    if rel.as_os_str().is_empty() {
        return rel.to_string_lossy().into_owned();
    }
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// 读到的副本路径是否为「项目内相对路径」：不以 `/` 或 `\` 开头，也不是
/// Windows 盘符路径（`C:\` / `C:/`）
fn is_relative_path_str(path: &str) -> bool {
    let bytes = path.as_bytes();
    let windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    !(path.starts_with('/') || path.starts_with('\\') || windows_drive)
}

/// 清单里的副本路径规范化：项目内相对路径里的 `\` 统一成 `/`（与
/// [`portable_rel_path`] 写出的形态一致）；绝对路径——含 Windows 盘符路径与
/// UNC——原样保留
fn normalize_rel_path(path: &str) -> String {
    if path.contains('\\') && is_relative_path_str(path) {
        path.replace('\\', "/")
    } else {
        path.to_string()
    }
}

/// 把提交窗口里实际保全下来的外部稿件副本追加进当前清单（同一片段同一副本
/// 只记一条；多个片段 / 多份副本各记各的），随后尽力同步写盘——副本发现之后
/// 就落记录，避免崩溃窗口把它弄丢。只记录与返回，不读不写副本内容。
fn note_preserved_copy(
    root: &Path,
    dir: &Path,
    manifest: &mut BatchManifest,
    fragment_id: &str,
    preserved: &Path,
    note: &str,
) {
    let record = PreservedCopy {
        fragment_id: fragment_id.to_string(),
        path: preserved_path_rel(root, preserved),
        absolute_path: preserved.to_string_lossy().into_owned(),
        note: note.to_string(),
    };
    if manifest
        .preserved
        .iter()
        .any(|c| c.fragment_id == record.fragment_id && c.path == record.path)
    {
        return; // 同一片段同一副本：不重复记
    }
    manifest.preserved.push(record);
    // 尽力而为；收尾的清单重写仍会带上。写不进去时 write_manifest 把摘要标成
    // 「记录未落盘」，收尾回执据此当场给出副本位置（见 receipt_message）
    let _ = write_manifest(root, dir, manifest);
}

fn write_snapshots(root: &Path, dir: &Path, snapshots: &SnapshotMap) -> Result<(), StudioError> {
    // 故障点：模拟备份失败 / 磁盘空间不足
    if fault_at(|f| matches!(f, test_hooks::Fault::SnapshotWrite)) {
        return Err(StudioError::Io(
            "测试注入：批次快照写入失败（模拟备份失败 / 磁盘空间不足）".into(),
        ));
    }
    let json = serde_json::to_string(snapshots)
        .map_err(|e| StudioError::Io(format!("批次快照序列化失败: {e}")))?;
    crate::journal::write_verified(
        root,
        "replace_snapshots",
        &dir.join("snapshots.json"),
        &json,
    )
}

/// 进度日志：追加一行并 fsync。崩溃后靠它与盘面对账（manifest 只反映到
/// 最后一次成功重写为止，progress.log + 盘面内容是更细粒度的事实）
fn append_progress(progress: &Path, op: &str, fragment_id: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(progress)?;
    writeln!(f, "{}\t{op}\t{fragment_id}", crate::journal::now_ms())?;
    f.sync_data()
}

// ============================================================================
// 事务核心（执行与撤销共用）
// ============================================================================

/// 事务里单个片段的写入计划（内容都是整份文件，frontmatter 分毫不动）
struct PendingWrite {
    fragment_id: String,
    scene_id: String,
    chapter_id: String,
    chapter_title: String,
    /// 本片段将被应用的命中数
    match_count: usize,
    /// 写入前的整份文件内容
    before: String,
    /// 写入后的整份文件内容
    after: String,
}

/// 事务结局
enum TxEnd {
    /// 全部写入并回读校验通过（终态 Applied）
    Done {
        summary: BatchSummary,
        changed_fragment_ids: Vec<String>,
    },
    /// 触发崩溃注入：写完第 nth 个片段后立即停止——不回滚、不更新记录
    Crash { summary: BatchSummary, nth: usize },
    /// 备份失败：零写入，不产生批次记录
    BackupFailed { message: String },
    /// 写入中止；全部恢复 → RolledBack，未恢复完 → FailedPartial
    Aborted {
        summary: BatchSummary,
        message: String,
    },
}

/// 事务的批次身份信息：执行（Replace）与撤销（Undo）共用同一事务核心，
/// 差别全部在这里表达
struct TxSpec<'a> {
    kind: BatchKind,
    options: &'a MatchOptions,
    scope: &'a ReplaceScope,
    /// 涉及的章节数
    chapters: usize,
    /// 本批次的命中总数（撤销批次沿用原批次数，展示用）
    total_matches: usize,
    /// 撤销批次：撤销的是哪一笔
    undoes: Option<&'a str>,
}

/// 按模块文档的事务顺序落盘一批片段：备份先行 → 逐片段留底、核对、原子
/// 写入 → 出错自动回滚。
fn run_transaction(root: &Path, spec: TxSpec<'_>, pendings: &[PendingWrite]) -> TxEnd {
    let paths = ProjectPaths::new(root);
    let batch_id = new_batch_id();
    let dir = batch_dir(root, &batch_id);

    // —— 第 1 步：备份先行。任一步失败：零写入、不留批次记录 ——
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return TxEnd::BackupFailed {
            message: format!("无法创建批次记录目录（{}）: {e}", dir.display()),
        };
    }
    let mut snapshots: SnapshotMap = BTreeMap::new();
    for p in pendings {
        snapshots.insert(
            p.fragment_id.clone(),
            FragmentSnapshot {
                before: p.before.clone(),
                after: p.after.clone(),
            },
        );
    }
    if let Err(e) = write_snapshots(root, &dir, &snapshots) {
        let _ = std::fs::remove_dir_all(&dir); // 清理半成品目录
        return TxEnd::BackupFailed {
            message: format!("写入批次快照失败，已放弃（未改动任何片段）: {e}"),
        };
    }
    let mut manifest = BatchManifest {
        summary: BatchSummary {
            id: batch_id,
            kind: spec.kind,
            created_ms: crate::journal::now_ms(),
            finished_ms: None,
            state: BatchState::Applying,
            options: spec.options.clone(),
            scope: spec.scope.clone(),
            total_matches: spec.total_matches,
            total_fragments: pendings.len(),
            written_fragments: 0,
            chapters: spec.chapters,
            message: None,
            undone_by: None,
            undoes: spec.undoes.map(str::to_string),
            preserved_copies: Vec::new(),
            record_saved: true,
        },
        preserved: Vec::new(),
        saved_copies: HashSet::new(),
        fragments: pendings
            .iter()
            .map(|p| BatchFragment {
                fragment_id: p.fragment_id.clone(),
                scene_id: p.scene_id.clone(),
                chapter_id: p.chapter_id.clone(),
                chapter_title: p.chapter_title.clone(),
                match_count: p.match_count,
                status: FragmentBatchStatus::Pending,
            })
            .collect(),
    };
    if let Err(e) = write_manifest(root, &dir, &mut manifest) {
        let _ = std::fs::remove_dir_all(&dir);
        return TxEnd::BackupFailed {
            message: format!("写入批次清单失败，已放弃（未改动任何片段）: {e}"),
        };
    }
    let progress = dir.join("progress.log");

    // —— 第 2、3 步：逐片段留底 + 读盘核对 + 原子写入 ——
    let mut written: Vec<usize> = Vec::new(); // 已落盘的片段下标（回滚范围）
    let mut abort_reason: Option<String> = None;
    let mut crash_nth: Option<usize> = None;
    // 提交窗口被外部换稿的片段（中止时在 manifest 里标 Conflict）
    let mut commit_conflict: Option<usize> = None;
    // 提交遇 Manual（目标位置状态不确定）：批次必须停在 FailedPartial，
    // 不得宣称「已全部回滚 / 盘面未变」；message 指明保全路径与人工处理
    let mut manual_abort: Option<String> = None;
    for (i, p) in pendings.iter().enumerate() {
        let nth = i + 1;
        let before_body = crate::fragment::fragment_body(&p.before).to_string();
        // 版本历史留底：备份未成功不开始写入
        if fault_at(|f| matches!(f, test_hooks::Fault::HistorySnapshot { nth: n } if *n == nth)) {
            abort_reason = Some(format!("第 {nth} 个片段的版本历史留底失败（测试注入）"));
            break;
        }
        if let Err(e) = crate::history::snapshot_content(&paths, &p.fragment_id, &p.before) {
            abort_reason = Some(format!("第 {nth} 个片段的版本历史留底失败: {e}"));
            break;
        }
        // 再读盘核对 == before 才写：绝不覆盖预览之后被别人改过的内容
        let Some(frag_path) = paths.file_for_id(&p.fragment_id) else {
            abort_reason = Some(format!("第 {nth} 个片段 ID 无效（{}）", p.fragment_id));
            break;
        };
        // 故障点：模拟不守锁的外部写者在「计划之后、写入之前」改了盘面
        if fault_at(|f| matches!(f, test_hooks::Fault::TamperBeforeWrite { nth: n } if *n == nth)) {
            let mut tampered = p.before.clone();
            tampered.push_str(TAMPER_MARKER);
            let _ = std::fs::write(&frag_path, &tampered);
        }
        match std::fs::read_to_string(&frag_path) {
            Ok(c) if c == p.before => {}
            Ok(_) => {
                abort_reason = Some(format!(
                    "第 {nth} 个片段在写入前被再次修改（盘面与计划不一致）"
                ));
                break;
            }
            Err(e) => {
                abort_reason = Some(format!("第 {nth} 个片段读取失败: {e}"));
                break;
            }
        }
        if fault_at(|f| matches!(f, test_hooks::Fault::FragmentWrite { nth: n } if *n == nth)) {
            abort_reason = Some(format!("第 {nth} 个片段写入失败（测试注入）"));
            break;
        }
        // 故障点：外部编辑器恰在提交窗口里保存（留底之后、暂存之前；写前
        // 核对已通过，只有提交路径的核对与保留式提交能拦住它）
        for fault in test_hooks::current_faults() {
            if let test_hooks::Fault::ExternalSaveAfterSnapshot {
                nth: fault_nth,
                content,
            } = fault
            {
                if fault_nth == nth {
                    let _ = std::fs::write(&frag_path, &content);
                }
            }
        }
        // 保留式提交：expected = before。提交窗口里换进来的外部新稿会被
        // 原样换回目标，我们的内容不落盘
        match crate::journal::commit_verified(
            root,
            "replace_write",
            &frag_path,
            &p.after,
            &p.before,
        ) {
            Ok(crate::journal::CommitOutcome::Committed) => {}
            Ok(crate::journal::CommitOutcome::Conflict {
                preserved: None, ..
            }) => {
                abort_reason = Some(format!(
                    "第 {nth} 个片段在提交前被外部修改，未覆盖；外部内容已保留"
                ));
                commit_conflict = Some(i);
                break;
            }
            Ok(crate::journal::CommitOutcome::Conflict {
                preserved: Some(path),
                ..
            }) => {
                abort_reason = Some(format!(
                    "第 {nth} 个片段在提交前被外部修改，未覆盖；外部内容已保留；另一份外部版本已保存到 {}",
                    path.display()
                ));
                // 副本已实际保全：先记进清单（防止崩溃窗口把它弄丢）
                note_preserved_copy(
                    root,
                    &dir,
                    &mut manifest,
                    &p.fragment_id,
                    &path,
                    PRESERVED_NOTE_CONFLICT,
                );
                commit_conflict = Some(i);
                break;
            }
            Ok(crate::journal::CommitOutcome::Manual {
                preserved, reason, ..
            }) => {
                // 目标位置状态不确定：该片段标 Conflict，批次 FailedPartial，
                // 已写入的前序片段照常回滚。abort_reason 一并标记（终局判定
                // 以它为准），message 用 manual_abort 的完整版本
                let msg = format!(
                    "第 {nth} 个片段在提交前被外部修改，未覆盖；目标位置状态不确定（{reason}），外部内容已保全到 {}，需人工处理",
                    preserved.display()
                );
                note_preserved_copy(
                    root,
                    &dir,
                    &mut manifest,
                    &p.fragment_id,
                    &preserved,
                    PRESERVED_NOTE_MANUAL,
                );
                manual_abort = Some(msg.clone());
                abort_reason = Some(msg);
                commit_conflict = Some(i);
                break;
            }
            Err(e) => {
                abort_reason = Some(format!("第 {nth} 个片段写入失败: {e}"));
                break;
            }
        }
        // 片段已落盘：从这一刻起它必须进回滚范围（后续任何一步失败都覆盖它）
        written.push(i);
        // 故障点：写完立刻被外部写者改成别的内容（模拟不守锁的编辑器与写入竞速）
        if fault_at(|f| matches!(f, test_hooks::Fault::TamperAfterWrite { nth: n } if *n == nth)) {
            let mut tampered = p.after.clone();
            tampered.push_str(TAMPER_MARKER);
            let _ = std::fs::write(&frag_path, &tampered);
        }
        if let Err(e) = append_progress(&progress, "written", &p.fragment_id) {
            abort_reason = Some(format!("第 {nth} 个片段写入后记录进度失败: {e}"));
            break;
        }
        // 故障点：模拟进程崩溃——立即停止，不回滚、不更新记录（盘面停在 Applying）
        if fault_at(|f| matches!(f, test_hooks::Fault::CrashAfterWrites { nth: n } if *n == nth)) {
            crash_nth = Some(nth);
            break;
        }
        manifest.fragments[i].status = FragmentBatchStatus::Written;
        manifest.summary.written_fragments = written.len();
        if let Err(e) = write_manifest(root, &dir, &mut manifest) {
            abort_reason = Some(format!("更新批次记录失败: {e}"));
            break;
        }
        crate::stats::record_change(
            root,
            Some(&before_body),
            crate::fragment::fragment_body(&p.after),
            crate::stats::WriteSource::Manual,
        );
    }

    if let Some(nth) = crash_nth {
        // 记录停在最后一次成功重写：与盘面共同构成「未完成」的可识别状态
        return TxEnd::Crash {
            summary: manifest.summary,
            nth,
        };
    }

    // —— 第 5 步：全部写完 → Applied ——
    let Some(reason) = abort_reason else {
        manifest.summary.state = BatchState::Applied;
        manifest.summary.finished_ms = Some(crate::journal::now_ms());
        manifest.summary.written_fragments = pendings.len();
        let changed_fragment_ids = pendings
            .iter()
            .map(|p| p.fragment_id.clone())
            .collect::<Vec<_>>();
        return match write_manifest(root, &dir, &mut manifest) {
            Ok(()) => {
                prune_batches(root);
                TxEnd::Done {
                    summary: manifest.summary,
                    changed_fragment_ids,
                }
            }
            Err(e) => {
                // 内容已完整落盘，但记录没闭环：如实停在未完成状态，恢复可收尾
                manifest.summary.state = BatchState::Applying;
                manifest.summary.finished_ms = None;
                TxEnd::Aborted {
                    summary: manifest.summary,
                    message: format!(
                        "全部片段已写入，但批次记录收尾失败（{e}）；批次停在未完成状态，可用「恢复」收尾"
                    ),
                }
            }
        };
    };

    // —— 第 4 步：自动回滚已写入的片段（核对 == after 才写回 before）——
    // 提交窗口被换稿的片段如实标记：盘面既不是 before 也不是 after
    if let Some(idx) = commit_conflict {
        manifest.fragments[idx].status = FragmentBatchStatus::Conflict;
    }
    let mut unrestored = 0usize;
    let mut rollback_error: Option<String> = None;
    // 回滚提交窗口里被外部换稿、未能恢复的片段数
    let mut rollback_conflicts = 0usize;
    // 回滚提交换回期间多出来的另一份外部版本的保全路径
    let mut rollback_preserved: Option<PathBuf> = None;
    // 回滚提交遇 Manual（目标位置状态不确定）：message 指明保全路径
    let mut rollback_manual: Option<String> = None;
    for (k, &i) in written.iter().enumerate() {
        let nth = k + 1;
        let p = &pendings[i];
        if fault_at(|f| matches!(f, test_hooks::Fault::RollbackWrite { nth: n } if *n == nth)) {
            unrestored += 1;
            continue;
        }
        let Some(frag_path) = paths.file_for_id(&p.fragment_id) else {
            unrestored += 1;
            continue;
        };
        // 盘面已不是写入结果（被别处改过）时无法安全恢复：留给人工处置
        match std::fs::read_to_string(&frag_path) {
            Ok(c) if c == p.after => {}
            _ => {
                unrestored += 1;
                continue;
            }
        }
        // 故障点：外部编辑器恰在回滚的提交窗口里保存
        for fault in test_hooks::current_faults() {
            if let test_hooks::Fault::ExternalSaveAfterSnapshot {
                nth: fault_nth,
                content,
            } = fault
            {
                if fault_nth == nth {
                    let _ = std::fs::write(&frag_path, &content);
                }
            }
        }
        // 保留式回滚：expected = after。外部换进来的新稿原样换回，before 不落盘
        match crate::journal::commit_verified(
            root,
            "replace_rollback",
            &frag_path,
            &p.before,
            &p.after,
        ) {
            Ok(crate::journal::CommitOutcome::Committed) => {}
            Ok(crate::journal::CommitOutcome::Conflict {
                preserved: None, ..
            }) => {
                // 回滚提交前被外部换稿：未覆盖、外部内容已保留，留给人工处置
                manifest.fragments[i].status = FragmentBatchStatus::Conflict;
                unrestored += 1;
                rollback_conflicts += 1;
                continue;
            }
            Ok(crate::journal::CommitOutcome::Conflict {
                preserved: Some(path),
                ..
            }) => {
                manifest.fragments[i].status = FragmentBatchStatus::Conflict;
                unrestored += 1;
                rollback_conflicts += 1;
                // 回滚提交窗口保全下来的副本：记进清单（同一片段同一副本去重）
                note_preserved_copy(
                    root,
                    &dir,
                    &mut manifest,
                    &p.fragment_id,
                    &path,
                    PRESERVED_NOTE_CONFLICT,
                );
                rollback_preserved.get_or_insert(path);
                continue;
            }
            Ok(crate::journal::CommitOutcome::Manual {
                preserved, reason, ..
            }) => {
                // 回滚提交失败且目标位置状态不确定：外部内容已保全，留给人工处置
                manifest.fragments[i].status = FragmentBatchStatus::Conflict;
                unrestored += 1;
                note_preserved_copy(
                    root,
                    &dir,
                    &mut manifest,
                    &p.fragment_id,
                    &preserved,
                    PRESERVED_NOTE_MANUAL,
                );
                rollback_manual.get_or_insert(format!(
                    "回滚片段 {} 时提交失败：目标位置状态不确定（{reason}），外部内容已保全到 {}，需人工处理",
                    p.fragment_id,
                    preserved.display()
                ));
                continue;
            }
            Err(e) => {
                unrestored += 1;
                rollback_error.get_or_insert(e.to_string());
                continue;
            }
        }
        let _ = append_progress(&progress, "rolledback", &p.fragment_id);
        manifest.fragments[i].status = FragmentBatchStatus::RolledBack;
        // 回滚期间记录尽力而为：内容恢复优先于记录更新
        let _ = write_manifest(root, &dir, &mut manifest);
    }
    let restored_all = unrestored == 0;
    let rollback_note = match rollback_error {
        Some(e) => format!("；最后一次回滚写入失败: {e}"),
        None => String::new(),
    };
    let mut rollback_conflict_note = if rollback_conflicts > 0 {
        format!(
            "；{rollback_conflicts} 个片段在回滚提交前被外部修改，未覆盖；外部内容已保留，需人工处理"
        )
    } else {
        String::new()
    };
    if let Some(path) = rollback_preserved {
        rollback_conflict_note.push_str(&format!("；另一份外部版本已保存到 {}", path.display()));
    }
    let rollback_manual_note = rollback_manual
        .map(|m| format!("；{m}"))
        .unwrap_or_default();
    let manual_happened = manual_abort.is_some();
    let (state, outcome_note) = if let Some(manual_msg) = manual_abort {
        // Manual：目标位置状态不确定。无论已写入片段是否回滚完毕，批次都
        // 必须停在 FailedPartial，不得宣称「已全部回滚 / 盘面未变」
        let mut note = manual_msg;
        if unrestored > 0 {
            note.push_str(&format!(
                "；另有 {unrestored} 个片段仍是替换后的内容，需人工恢复（可用「恢复」回退）{rollback_note}{rollback_manual_note}"
            ));
        }
        (BatchState::FailedPartial, note)
    } else if restored_all {
        if commit_conflict.is_some() {
            // 冲突片段盘面是外部新稿：不能宣称「盘面未变」
            (
                BatchState::RolledBack,
                format!("批量替换中止，已回滚全部已写入片段：{reason}"),
            )
        } else {
            (
                BatchState::RolledBack,
                format!("批量替换失败，已自动回滚（盘面未变）：{reason}"),
            )
        }
    } else {
        (
            BatchState::FailedPartial,
            format!(
                "批量替换失败，且自动回滚未能全部完成：{reason}；{unrestored} 个片段仍是替换后的内容，需人工恢复（可用「恢复」回退）{rollback_note}{rollback_conflict_note}{rollback_manual_note}"
            ),
        )
    };
    manifest.summary.state = state;
    manifest.summary.finished_ms = Some(crate::journal::now_ms());
    manifest.summary.written_fragments = manifest
        .fragments
        .iter()
        .filter(|f| f.status == FragmentBatchStatus::Written)
        .count();
    manifest.summary.message = Some(if manual_happened {
        "写入失败，需人工处理".to_string()
    } else if restored_all {
        "写入失败，已自动回滚".to_string()
    } else {
        "写入失败，自动回滚未完成，需人工恢复".to_string()
    });
    let record_error = write_manifest(root, &dir, &mut manifest)
        .err()
        .map(|e| e.to_string());
    prune_batches(root); // RolledBack 是终态，参与保留策略
                         // 收尾写失败且批次有副本记录：回执当场给出每份副本的位置
    let message = receipt_message(&manifest, record_error.as_deref(), outcome_note);
    TxEnd::Aborted {
        summary: manifest.summary,
        message,
    }
}

// ============================================================================
// API
// ============================================================================

/// 事务失败回执的净改动：当前盘面仍是本事务写入目标（== `pending.after`）的
/// 片段。替换事务的目标是替换后内容（全部回滚成功 → 盘面 == before → 空；
/// `FailedPartial` → 已写且未回滚的那些留在目标状态）；撤销事务的目标是原
/// 批次的替换前内容（undo pendings 的 after 即它）。提交窗口 / 回滚提交前被
/// 外部换稿的片段盘面既不是 before 也不是 after，不算净改动；读不到的片段
/// 同样不算（无法确认在目标状态）
fn targets_still_on_disk(root: &Path, pendings: &[PendingWrite]) -> Vec<String> {
    let paths = ProjectPaths::new(root);
    pendings
        .iter()
        .filter(|p| {
            paths
                .file_for_id(&p.fragment_id)
                .and_then(|path| std::fs::read_to_string(path).ok())
                .is_some_and(|current| current == p.after)
        })
        .map(|p| p.fragment_id.clone())
        .collect()
}

/// 按计划执行批量替换（调用方持写闸，且已按指纹核对过计划）。
///
/// 只写 `selection` 选中的命中所在的片段；每个片段只应用它被选中的命中，
/// 且只统计「替换后正文会变」的选中命中。构造事务时会按计划指纹再次复核
/// 每个要写的片段：预检之后盘面被换稿 / 读不到 → 整批 `Stale`，零写入。
/// 永远返回 `Ok(ExecuteOutcome)`——写入失败通过 `Failed` 如实报告，不伪装成功。
pub fn execute(
    root: &Path,
    plan: &ReplacePlan,
    selection: &Selection,
) -> Result<ExecuteOutcome, StudioError> {
    let paths = ProjectPaths::new(root);

    // 解析选择：fragment_id → 选中的命中
    let mut selected: HashMap<&str, Vec<&PlanMatch>> = HashMap::new();
    match selection {
        Selection::All => {
            for m in &plan.matches {
                selected.entry(m.fragment_id.as_str()).or_default().push(m);
            }
        }
        Selection::Matches { ids } => {
            if ids.is_empty() {
                return Err(StudioError::Config("没有选中任何匹配项".into()));
            }
            let by_id: HashMap<&str, &PlanMatch> =
                plan.matches.iter().map(|m| (m.id.as_str(), m)).collect();
            for id in ids {
                let m = by_id.get(id.as_str()).ok_or_else(|| {
                    StudioError::Config(format!("预览已失效：包含未知匹配项 {id}"))
                })?;
                selected.entry(m.fragment_id.as_str()).or_default().push(m);
            }
        }
    }

    // 写入范围：选中的命中里替换后正文真的会变的片段（阅读序）。
    // 读到的盘面必须仍是入口预检通过的那一份——预检与构造之间被外部换稿
    // 的片段整批作废，一行都不写
    let mut pendings: Vec<PendingWrite> = Vec::new();
    let mut stale: Vec<String> = Vec::new();
    let mut read_nth = 0usize; // 走到读盘这一步的片段序号（1 起，阅读序）
    for pf in &plan.fragments {
        if !pf.changes {
            continue; // 正文不变的片段不写（nothing to do）
        }
        let Some(matches) = selected.get(pf.fragment_id.as_str()) else {
            continue; // 该片段没有选中任何命中
        };
        let mut matches: Vec<&PlanMatch> = matches.clone();
        matches.sort_by_key(|m| m.start); // 防御性按正文顺序排列

        // 按所选子集核对：只有「替换后正文会变」的命中才算数，全部选中项
        // 都原样替换（matched == replaced）的片段不写入、不计数
        let changing = matches.iter().filter(|m| m.matched != m.replaced).count();
        if changing == 0 {
            continue;
        }
        let Some(frag_path) = paths.file_for_id(&pf.fragment_id) else {
            return Err(StudioError::Config(format!(
                "无效的片段 ID: {}",
                pf.fragment_id
            )));
        };
        read_nth += 1;
        // 故障点：模拟「入口预检通过之后、事务构造读取之前」不守锁的外部
        // 写者把该片段整体换成新稿
        for fault in test_hooks::current_faults() {
            if let test_hooks::Fault::SwapBeforePrepare { nth, content } = fault {
                if nth == read_nth {
                    let _ = std::fs::write(&frag_path, &content);
                }
            }
        }
        // 故障点：模拟「入口预检通过之后、事务构造读取之前」外部写者删稿
        if fault_at(
            |f| matches!(f, test_hooks::Fault::RemoveBeforePrepare { nth: n } if *n == read_nth),
        ) {
            let _ = std::fs::remove_file(&frag_path);
        }
        // 预检之后盘面可能已被换掉：按计划指纹复核，读不到同样按过期处理
        // （预检刚通过，这里读不到说明内容变了）
        let Ok(before) = std::fs::read_to_string(&frag_path) else {
            stale.push(pf.fragment_id.clone());
            continue;
        };
        if crate::replace_engine::content_fingerprint(&before) != pf.fingerprint {
            stale.push(pf.fragment_id.clone());
            continue;
        }
        // 新文件内容 = frontmatter 前缀（分毫不动）++ 应用选中命中后的新正文
        let body = crate::fragment::fragment_body(&before);
        let offset = before.len() - body.len();
        let after_body = crate::replace_engine::apply_matches(body, &matches)?;
        let mut after = String::with_capacity(offset + after_body.len());
        after.push_str(&before[..offset]);
        after.push_str(&after_body);
        if after == before {
            continue; // 防御：正文仍无变化就不写
        }
        pendings.push(PendingWrite {
            fragment_id: pf.fragment_id.clone(),
            scene_id: pf.scene_id.clone(),
            chapter_id: pf.chapter_id.clone(),
            chapter_title: pf.chapter_title.clone(),
            match_count: changing,
            before,
            after,
        });
    }
    // 有任何片段在构造时发现内容不是通过校验的那一份：整批 Stale，
    // 一行都没写、不建批次记录、不留版本历史
    if !stale.is_empty() {
        return Ok(ExecuteOutcome::Stale {
            changed_fragment_ids: stale,
        });
    }
    if pendings.is_empty() {
        return Err(StudioError::Config("所选匹配项替换后正文无变化".into()));
    }
    let chapters = pendings
        .iter()
        .map(|p| p.chapter_id.as_str())
        .collect::<HashSet<_>>()
        .len();
    let total_matches: usize = pendings.iter().map(|p| p.match_count).sum();
    let spec = TxSpec {
        kind: BatchKind::Replace,
        options: &plan.options,
        scope: &plan.scope,
        chapters,
        total_matches,
        undoes: None,
    };
    Ok(match run_transaction(root, spec, &pendings) {
        TxEnd::Done {
            summary,
            changed_fragment_ids,
        } => ExecuteOutcome::Applied {
            batch: summary,
            changed_fragment_ids,
        },
        TxEnd::Crash { summary, nth } => {
            let (written, total) = (summary.written_fragments, summary.total_fragments);
            ExecuteOutcome::Failed {
                batch: Some(summary),
                message: format!(
                    "写入在第 {nth} 个片段后中断：已写入 {written} / {total} 个片段，未自动回滚；可用「恢复」续做或回退"
                ),
                changed_fragment_ids: targets_still_on_disk(root, &pendings),
            }
        }
        TxEnd::BackupFailed { message } => ExecuteOutcome::Failed {
            batch: None,
            message,
            changed_fragment_ids: targets_still_on_disk(root, &pendings),
        },
        TxEnd::Aborted { summary, message } => ExecuteOutcome::Failed {
            batch: Some(summary),
            message,
            changed_fragment_ids: targets_still_on_disk(root, &pendings),
        },
    })
}

/// 撤销一笔 Applied 批次（调用方持写闸）；见模块文档
pub fn undo(root: &Path, batch_id: &str) -> Result<UndoOutcome, StudioError> {
    let paths = ProjectPaths::new(root);
    if !valid_batch_id(batch_id) {
        return Err(StudioError::Config(format!("无效的批次 ID: {batch_id}")));
    }
    let dir = batch_dir(root, batch_id);
    let manifest = load_manifest(&dir)
        .map_err(|_| StudioError::NotFound(format!("批次 '{batch_id}' 不存在或记录损坏")))?;

    // 撤销资格：只对 Applied 的替换批次；撤销批次本身不可再撤销
    if manifest.summary.kind == BatchKind::Undo {
        return Err(StudioError::Config(
            "撤销批次本身不能再撤销；如需回到替换后的内容，请重新预览并执行该替换".into(),
        ));
    }
    if manifest.summary.state != BatchState::Applied {
        return Err(StudioError::Config(format!(
            "只能撤销已完成的替换批次（该批次当前状态：{}）",
            state_zh(manifest.summary.state)
        )));
    }
    // 撤销关系检查：盘面可能已被某笔撤销批次回退而清单没来得及闭环
    // （收尾写失败 / 崩溃窗口）。写闸内先自愈再拒绝，避免对半回退的盘面
    // 再发起一次撤销。
    if let Some(undo_ref) = find_undo_of(root, batch_id) {
        match undo_ref.state {
            BatchState::Applied => {
                // 盘面已回到替换前：闭环原批次清单（失败靠读时推导兜底），拒绝重复撤销
                self_heal_undone_original(root, batch_id, &undo_ref.id);
                return Err(StudioError::Config(format!(
                    "该批次已被撤销（撤销批次 {}）；已自动修正其记录",
                    undo_ref.id
                )));
            }
            BatchState::Applying | BatchState::FailedPartial => {
                return Err(StudioError::Config(
                    "该批次的撤销尚未完成，请先在历史里处理这笔撤销".into(),
                ));
            }
            _ => {} // 回退掉的撤销批次没有生效，原批次仍可正常撤销
        }
    }
    let snapshots = load_snapshots(&dir)
        .map_err(|e| StudioError::Config(format!("批次快照记录损坏，无法撤销: {e}")))?;

    // 全有或全无：先核对全部片段当前磁盘 == after，任一不符即一处不动
    let mut currents: Vec<String> = Vec::with_capacity(manifest.fragments.len());
    let mut conflicts = Vec::new();
    for f in &manifest.fragments {
        let Some(snap) = snapshots.get(&f.fragment_id) else {
            return Err(StudioError::Config(format!(
                "批次快照缺少片段 {} 的记录，无法撤销",
                f.fragment_id
            )));
        };
        let Some(frag_path) = paths.file_for_id(&f.fragment_id) else {
            return Err(StudioError::Config(format!(
                "无效的片段 ID: {}",
                f.fragment_id
            )));
        };
        match std::fs::read_to_string(&frag_path) {
            Ok(c) if c == snap.after => currents.push(c),
            Ok(_) => conflicts.push(FragmentConflict {
                fragment_id: f.fragment_id.clone(),
                scene_id: f.scene_id.clone(),
                chapter_title: f.chapter_title.clone(),
                reason: "已继续编辑，与替换结果不一致".into(),
            }),
            Err(e) => conflicts.push(FragmentConflict {
                fragment_id: f.fragment_id.clone(),
                scene_id: f.scene_id.clone(),
                chapter_title: f.chapter_title.clone(),
                reason: format!("片段文件读取失败: {e}"),
            }),
        }
    }
    if !conflicts.is_empty() {
        let count = conflicts.len();
        return Ok(UndoOutcome::Conflict {
            conflicts,
            message: format!(
                "{count} 个片段的当前内容与该批次替换结果不一致，未做任何改动；若不一致源于更晚的批次，请先撤销更晚的批次"
            ),
            // 全有或全无：冲突时本次一处未写，净改动为空
            changed_fragment_ids: Vec::new(),
        });
    }

    // 撤销事务：before = 当前内容（== 原 after），after = 原批次 before。
    // 与替换走同一条事务路径（留底、核对、原子写、出错回滚）。
    let pendings: Vec<PendingWrite> = manifest
        .fragments
        .iter()
        .zip(currents)
        .map(|(f, current)| PendingWrite {
            fragment_id: f.fragment_id.clone(),
            scene_id: f.scene_id.clone(),
            chapter_id: f.chapter_id.clone(),
            chapter_title: f.chapter_title.clone(),
            match_count: f.match_count,
            before: current,
            after: snapshots[&f.fragment_id].before.clone(),
        })
        .collect();
    let spec = TxSpec {
        kind: BatchKind::Undo,
        options: &manifest.summary.options,
        scope: &manifest.summary.scope,
        chapters: manifest.summary.chapters,
        total_matches: manifest.summary.total_matches,
        undoes: Some(batch_id),
    };
    match run_transaction(root, spec, &pendings) {
        TxEnd::Done {
            summary: undo_summary,
            changed_fragment_ids,
        } => {
            // 内容已回到替换前：原批次随之闭环为 Undone + undoneBy
            let mut updated = manifest;
            updated.summary.state = BatchState::Undone;
            updated.summary.undone_by = Some(undo_summary.id.clone());
            if let Err(e) = write_manifest(root, &dir, &mut updated) {
                return Ok(UndoOutcome::Failed {
                    batch: Some(undo_summary),
                    message: format!(
                        "撤销写入已完成，但原批次记录更新失败（{e}）；请勿重复撤销，可检查 .novelstudio/replace/batches 中的记录"
                    ),
                    // 撤销写入已全部落盘：盘面 == 原批次 before，恰是净改动全集
                    changed_fragment_ids,
                });
            }
            Ok(UndoOutcome::Undone {
                undo_batch_id: undo_summary.id.clone(),
                batch: undo_summary,
                changed_fragment_ids,
            })
        }
        TxEnd::Crash { summary, nth } => Ok(UndoOutcome::Failed {
            batch: Some(summary),
            message: format!(
                "撤销写入在第 {nth} 个片段后中断：未自动回滚；撤销批次处于未完成状态，可用「恢复」续做或回退"
            ),
            // 已写片段的盘面 == 撤销目标（原批次 before），即本次的净改动
            changed_fragment_ids: targets_still_on_disk(root, &pendings),
        }),
        TxEnd::BackupFailed { message } => Ok(UndoOutcome::Failed {
            batch: None,
            message,
            changed_fragment_ids: targets_still_on_disk(root, &pendings),
        }),
        TxEnd::Aborted { summary, message } => Ok(UndoOutcome::Failed {
            batch: Some(summary),
            message,
            changed_fragment_ids: targets_still_on_disk(root, &pendings),
        }),
    }
}

/// 全部批次摘要，按创建时间倒序；Applying 的记录按盘面现状给出进度，
/// 撤销闭环缺失的批次按撤销关系推导有效状态（读路径不写盘）
pub fn list_batches(root: &Path) -> Result<Vec<BatchSummary>, StudioError> {
    let entries = match std::fs::read_dir(batches_dir(root)) {
        Ok(e) => e,
        Err(_) => return Ok(Vec::new()), // 还没有任何批次
    };
    let undo_index = find_undo_index(root);
    let mut summaries = Vec::new();
    let mut skipped = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !valid_batch_id(&name) {
            continue; // 非批次记录形态的目录不理会
        }
        match load_manifest(&path) {
            Ok(mut m) => {
                recompute_unfinished(root, &path, &mut m);
                summaries.push(m.summary);
            }
            Err(_) => skipped += 1, // 损坏 / 读不出：跳过，稍后统一说明
        }
    }
    for summary in &mut summaries {
        if let Some(undo_ref) = undo_index.effective(&summary.id) {
            apply_undo_derivation(summary, undo_ref);
        }
    }
    summaries.sort_by_key(|s| std::cmp::Reverse(s.created_ms));
    if skipped > 0 {
        // BatchSummary 没有全局消息字段：把说明附在最新一笔的消息里（不整体失败）
        if let Some(first) = summaries.first_mut() {
            let note = format!("另有 {skipped} 个批次记录损坏，已跳过");
            first.message = Some(match first.message.take() {
                Some(m) => format!("{m}；{note}"),
                None => note,
            });
        }
    }
    Ok(summaries)
}

/// 单笔批次详情（逐片段状态按盘面现状给出，撤销闭环按撤销关系推导；
/// `action_targets` 由重算后的逐片段状态推出，不再读盘）
pub fn batch_detail(root: &Path, batch_id: &str) -> Result<BatchDetail, StudioError> {
    if !valid_batch_id(batch_id) {
        return Err(StudioError::Config(format!("无效的批次 ID: {batch_id}")));
    }
    let dir = batch_dir(root, batch_id);
    let mut manifest = load_manifest(&dir)
        .map_err(|_| StudioError::NotFound(format!("批次 '{batch_id}' 不存在或记录损坏")))?;
    recompute_unfinished(root, &dir, &mut manifest);
    if let Some(undo_ref) = find_undo_of(root, batch_id) {
        apply_undo_derivation(&mut manifest.summary, &undo_ref);
    }
    let action_targets = action_targets_of(&manifest.summary, &manifest.fragments);
    Ok(BatchDetail {
        summary: manifest.summary,
        fragments: manifest.fragments,
        action_targets,
    })
}

/// 由 [`recompute_unfinished`] 重算后的逐片段状态推权威操作目标（复用它的
/// 盘面核对结果，不再读盘）：
/// - undo：Applied 的替换批次 = 全部片段，其余为空
/// - 未完成批次（Applying / FailedPartial）：complete = 盘面仍是替换前内容
///   的片段（Pending / RolledBack 状态），rollback = 盘面已是替换后内容的
///   片段（Written 状态）；Conflict 片段不在任何目标里
/// - 终态批次（Applied / RolledBack / Undone）：complete 与 rollback 为空
fn action_targets_of(summary: &BatchSummary, fragments: &[BatchFragment]) -> ActionTargets {
    let undo = match (summary.kind, summary.state) {
        (BatchKind::Replace, BatchState::Applied) => {
            fragments.iter().map(|f| f.fragment_id.clone()).collect()
        }
        _ => Vec::new(),
    };
    let (complete, rollback) = match summary.state {
        BatchState::Applying | BatchState::FailedPartial => {
            let complete = fragments
                .iter()
                .filter(|f| {
                    matches!(
                        f.status,
                        FragmentBatchStatus::Pending | FragmentBatchStatus::RolledBack
                    )
                })
                .map(|f| f.fragment_id.clone())
                .collect();
            let rollback = fragments
                .iter()
                .filter(|f| f.status == FragmentBatchStatus::Written)
                .map(|f| f.fragment_id.clone())
                .collect();
            (complete, rollback)
        }
        _ => (Vec::new(), Vec::new()),
    };
    ActionTargets {
        undo,
        complete,
        rollback,
    }
}

/// 恢复未完成的批次（Applying / FailedPartial）：续做或回退（调用方持写闸）。
///
/// 每个待写片段动手前都会重读核对（必须仍是分类时看到的内容）：恢复期间
/// 被外部改动的片段记入 `Conflict`、绝不覆盖，也不给它留版本历史快照；
/// 核对之后、提交之前才被换稿的片段由提交路径拦下（外部新稿原样换回）；
/// 已写片段如实记录，批次保持未完成、可在历史里再次恢复。
pub fn recover(
    root: &Path,
    batch_id: &str,
    action: RecoverAction,
) -> Result<RecoverOutcome, StudioError> {
    let paths = ProjectPaths::new(root);
    if !valid_batch_id(batch_id) {
        return Err(StudioError::Config(format!("无效的批次 ID: {batch_id}")));
    }
    let dir = batch_dir(root, batch_id);
    let mut manifest = load_manifest(&dir)
        .map_err(|_| StudioError::NotFound(format!("批次 '{batch_id}' 不存在或记录损坏")))?;
    if !matches!(
        manifest.summary.state,
        BatchState::Applying | BatchState::FailedPartial
    ) {
        return Err(StudioError::Config(format!(
            "该批次已处于终态（{}），无需恢复",
            state_zh(manifest.summary.state)
        )));
    }
    let snapshots = load_snapshots(&dir)
        .map_err(|e| StudioError::Config(format!("批次快照记录损坏，无法恢复: {e}")))?;

    // 先按盘面给每个片段分类；有任何冲突立即停，一处不写
    enum Step {
        /// 需要写入（Complete：当前 == before，写 after；Rollback：当前 == after，写回 before）
        Write { current: String, path: PathBuf },
        /// 已是目标状态，视为已写（== after）
        SkipWritten,
        /// 已是替换前内容，视为已回退（== before）
        SkipUnwritten,
    }
    let mut steps: Vec<Step> = Vec::with_capacity(manifest.fragments.len());
    let mut conflicts = Vec::new();
    for f in &manifest.fragments {
        let Some(snap) = snapshots.get(&f.fragment_id) else {
            return Err(StudioError::Config(format!(
                "批次快照缺少片段 {} 的记录，无法恢复",
                f.fragment_id
            )));
        };
        let Some(frag_path) = paths.file_for_id(&f.fragment_id) else {
            return Err(StudioError::Config(format!(
                "无效的片段 ID: {}",
                f.fragment_id
            )));
        };
        match std::fs::read_to_string(&frag_path) {
            Ok(c) if c == snap.after => match action {
                RecoverAction::Complete => steps.push(Step::SkipWritten),
                RecoverAction::Rollback => steps.push(Step::Write {
                    current: c,
                    path: frag_path,
                }),
            },
            Ok(c) if c == snap.before => match action {
                RecoverAction::Complete => steps.push(Step::Write {
                    current: c,
                    path: frag_path,
                }),
                RecoverAction::Rollback => steps.push(Step::SkipUnwritten),
            },
            Ok(_) => conflicts.push(FragmentConflict {
                fragment_id: f.fragment_id.clone(),
                scene_id: f.scene_id.clone(),
                chapter_title: f.chapter_title.clone(),
                reason: "当前内容既不是替换前也不是替换后的状态（可能已被继续编辑）".into(),
            }),
            Err(e) => conflicts.push(FragmentConflict {
                fragment_id: f.fragment_id.clone(),
                scene_id: f.scene_id.clone(),
                chapter_title: f.chapter_title.clone(),
                reason: format!("片段文件读取失败: {e}"),
            }),
        }
    }
    if !conflicts.is_empty() {
        let count = conflicts.len();
        return Ok(RecoverOutcome::Conflict {
            conflicts,
            message: format!("{count} 个片段当前内容无法确认，未做任何改动；请先核对内容"),
            // 分类阶段就停：一处未写，净改动为空
            changed_fragment_ids: Vec::new(),
        });
    }

    let progress = dir.join("progress.log");
    let mut changed = Vec::new();
    let mut fail_message: Option<String> = None;
    // 写入途中发现恢复期间被外部改动的片段（写前重读核对不通过）
    let mut write_conflict: Option<FragmentConflict> = None;
    let mut write_nth = 0usize; // 待写入片段的序号（1 起，按 Step::Write 顺序）
    for (i, step) in steps.into_iter().enumerate() {
        let fragment_id = manifest.fragments[i].fragment_id.clone();
        match step {
            Step::SkipWritten => manifest.fragments[i].status = FragmentBatchStatus::Written,
            Step::SkipUnwritten => manifest.fragments[i].status = FragmentBatchStatus::RolledBack,
            Step::Write { current, path } => {
                write_nth += 1;
                // 故障点：模拟「分类核对之后、恢复写入之前」不守锁的外部
                // 写者把该片段整体换成新稿
                for fault in test_hooks::current_faults() {
                    if let test_hooks::Fault::SwapBeforeRecoverWrite { nth, content } = fault {
                        if nth == write_nth {
                            let _ = std::fs::write(&path, &content);
                        }
                    }
                }
                // 写前重读核对 == 分类时看到的内容：恢复期间被外部改动的
                // 文件绝不覆盖，也不给它留版本历史快照；立即停止
                let stopped_reason = match std::fs::read_to_string(&path) {
                    Ok(c) if c == current => None,
                    Ok(_) => Some("恢复期间被修改，与恢复开始时的内容不一致，未覆盖".to_string()),
                    Err(e) => Some(format!("恢复期间读取失败（{e}），未覆盖")),
                };
                if let Some(reason) = stopped_reason {
                    write_conflict = Some(FragmentConflict {
                        fragment_id: fragment_id.clone(),
                        scene_id: manifest.fragments[i].scene_id.clone(),
                        chapter_title: manifest.fragments[i].chapter_title.clone(),
                        reason,
                    });
                    break;
                }
                // 留底当前内容：恢复也是一次正文覆写，同样可回退
                if let Err(e) = crate::history::snapshot_content(&paths, &fragment_id, &current) {
                    fail_message = Some(format!(
                        "恢复中止：片段 {fragment_id} 版本历史留底失败: {e}"
                    ));
                    break;
                }
                // 故障点：外部编辑器恰在恢复的提交窗口里保存（留底之后、
                // 暂存之前；写前重读核对已通过，只有提交路径能拦住它）
                for fault in test_hooks::current_faults() {
                    if let test_hooks::Fault::ExternalSaveAfterSnapshot {
                        nth: fault_nth,
                        content,
                    } = fault
                    {
                        if fault_nth == write_nth {
                            let _ = std::fs::write(&path, &content);
                        }
                    }
                }
                let snapshot = &snapshots[&fragment_id]; // 分类阶段已确认存在
                let target = match action {
                    RecoverAction::Complete => &snapshot.after,
                    RecoverAction::Rollback => &snapshot.before,
                };
                // 保留式提交：expected = 分类时看到的内容。提交窗口里换进来
                // 的外部新稿会被原样换回目标，恢复内容不落盘
                match crate::journal::commit_verified(
                    root,
                    "replace_recover",
                    &path,
                    target,
                    &current,
                ) {
                    Ok(crate::journal::CommitOutcome::Committed) => {}
                    Ok(crate::journal::CommitOutcome::Conflict {
                        preserved: None, ..
                    }) => {
                        write_conflict = Some(FragmentConflict {
                            fragment_id: fragment_id.clone(),
                            scene_id: manifest.fragments[i].scene_id.clone(),
                            chapter_title: manifest.fragments[i].chapter_title.clone(),
                            reason: "提交前被外部修改（未覆盖；外部内容已保留）".to_string(),
                        });
                        break;
                    }
                    Ok(crate::journal::CommitOutcome::Conflict {
                        preserved: Some(path),
                        ..
                    }) => {
                        write_conflict = Some(FragmentConflict {
                            fragment_id: fragment_id.clone(),
                            scene_id: manifest.fragments[i].scene_id.clone(),
                            chapter_title: manifest.fragments[i].chapter_title.clone(),
                            reason: format!(
                                "提交前被外部修改（未覆盖；外部内容已保留；另一份外部版本已保存到 {}）",
                                path.display()
                            ),
                        });
                        // 恢复提交窗口保全下来的副本：记进原批次清单（去重）
                        note_preserved_copy(
                            root,
                            &dir,
                            &mut manifest,
                            &fragment_id,
                            &path,
                            PRESERVED_NOTE_CONFLICT,
                        );
                        break;
                    }
                    Ok(crate::journal::CommitOutcome::Manual {
                        preserved, reason, ..
                    }) => {
                        // 目标位置状态不确定：提交本身已落位（盘面 == 目标
                        // 内容）时按已写成记账；盘面不确定时按冲突标记。
                        // 批次仍未完成（状态不变），message 指明保全路径
                        let landed = std::fs::read_to_string(&path).is_ok_and(|c| c == *target);
                        if landed {
                            changed.push(fragment_id.clone());
                            manifest.fragments[i].status = match action {
                                RecoverAction::Complete => FragmentBatchStatus::Written,
                                RecoverAction::Rollback => FragmentBatchStatus::RolledBack,
                            };
                        } else {
                            manifest.fragments[i].status = FragmentBatchStatus::Conflict;
                        }
                        // 恢复提交保留下来的副本：记进原批次清单（去重）
                        note_preserved_copy(
                            root,
                            &dir,
                            &mut manifest,
                            &fragment_id,
                            &preserved,
                            PRESERVED_NOTE_MANUAL,
                        );
                        fail_message = Some(format!(
                            "恢复中止：片段 {fragment_id} 提交失败：目标位置状态不确定（{reason}），外部内容已保全到 {}，需人工处理",
                            preserved.display()
                        ));
                        break;
                    }
                    Err(e) => {
                        fail_message = Some(format!("恢复中止：片段 {fragment_id} 写入失败: {e}"));
                        break;
                    }
                }
                // 正文已落盘：先记账（changed + manifest 片段状态），再写
                // 进度日志 / 统计——日志、清单、统计任一失败都不能把已落盘
                // 的改动漏掉
                changed.push(fragment_id.clone());
                manifest.fragments[i].status = match action {
                    RecoverAction::Complete => FragmentBatchStatus::Written,
                    RecoverAction::Rollback => FragmentBatchStatus::RolledBack,
                };
                let op = match action {
                    RecoverAction::Complete => "written",
                    RecoverAction::Rollback => "rolledback",
                };
                if let Err(e) = append_progress(&progress, op, &fragment_id) {
                    fail_message = Some(format!("恢复中止：片段 {fragment_id} 进度记录失败: {e}"));
                    break;
                }
                crate::stats::record_change(
                    root,
                    Some(crate::fragment::fragment_body(&current)),
                    crate::fragment::fragment_body(target),
                    crate::stats::WriteSource::Manual,
                );
                let _ = write_manifest(root, &dir, &mut manifest); // 尽力而为；收尾再统一写
            }
        }
    }

    manifest.summary.written_fragments = manifest
        .fragments
        .iter()
        .filter(|f| f.status == FragmentBatchStatus::Written)
        .count();
    if let Some(conflict) = write_conflict {
        // 已写片段的记录与盘面保持一致后如实报告：外部新稿一字未动，批次
        // 仍未完成，可在历史里再次恢复。收尾写失败且批次有副本记录时，回执
        // 当场给出每份副本的位置（Conflict 回执不带批次，只体现在说明里）
        let record_error = write_manifest(root, &dir, &mut manifest)
            .err()
            .map(|e| e.to_string());
        let action_word = match action {
            RecoverAction::Complete => "续做",
            RecoverAction::Rollback => "回退",
        };
        return Ok(RecoverOutcome::Conflict {
            conflicts: vec![conflict],
            message: receipt_message(
                &manifest,
                record_error.as_deref(),
                format!(
                    "已{action_word} {} 个片段后停止，批次仍未完成，可在历史里再次恢复",
                    changed.len()
                ),
            ),
            // 净改动以分类时记下的盘面为基准：本调用已写成的片段（被外部
            // 换稿拦下的片段不是我们改的，不算）
            changed_fragment_ids: changed,
        });
    }
    if fail_message.is_none() {
        manifest.summary.state = match action {
            RecoverAction::Complete => BatchState::Applied,
            RecoverAction::Rollback => BatchState::RolledBack,
        };
        manifest.summary.finished_ms = Some(crate::journal::now_ms());
        manifest.summary.message = None;
        match write_manifest(root, &dir, &mut manifest) {
            Ok(()) => {
                // 撤销批次收尾为 Applied：同步闭环它撤销的原批次（best-effort，
                // 原批次清单写失败时读时推导兜底）
                if manifest.summary.state == BatchState::Applied {
                    if let Some(original_id) = manifest.summary.undoes.clone() {
                        self_heal_undone_original(root, &original_id, &manifest.summary.id);
                    }
                }
            }
            Err(e) => {
                fail_message = Some(receipt_message(
                    &manifest,
                    Some(&e.to_string()),
                    format!("恢复已完成，但批次记录收尾失败（{e}）；可再次执行恢复收尾记录"),
                ));
            }
        }
    } else {
        let record_error = write_manifest(root, &dir, &mut manifest)
            .err()
            .map(|e| e.to_string());
        fail_message = fail_message.map(|m| receipt_message(&manifest, record_error.as_deref(), m));
    }
    if let Some(message) = fail_message {
        return Ok(RecoverOutcome::Failed {
            batch: Some(manifest.summary),
            message,
            // 净改动以分类时记下的盘面为基准：本调用已写成的片段
            changed_fragment_ids: changed,
        });
    }
    prune_batches(root);
    Ok(RecoverOutcome::Recovered {
        batch: manifest.summary,
        changed_fragment_ids: changed,
    })
}

// ============================================================================
// 未完成批次的盘面核对（崩溃识别）
// ============================================================================

/// Applying / FailedPartial 的记录以盘面内容为准重算每片段状态与进度：
/// == after → Written；== before → 未写入（回滚阶段里记录已标 RolledBack
/// 的保持 RolledBack）；其它 → Conflict。终态记录以 manifest 为准。
fn recompute_unfinished(root: &Path, dir: &Path, manifest: &mut BatchManifest) {
    if !matches!(
        manifest.summary.state,
        BatchState::Applying | BatchState::FailedPartial
    ) {
        manifest.summary.written_fragments = manifest
            .fragments
            .iter()
            .filter(|f| f.status == FragmentBatchStatus::Written)
            .count();
        return;
    }
    let snapshots = match load_snapshots(dir) {
        Ok(s) => s,
        Err(_) => {
            // 快照缺失 / 损坏时无法核对盘面：如实标注，状态维持记录原样
            manifest.summary.message =
                Some("批次快照记录损坏，无法按盘面核对进度；需人工检查".into());
            return;
        }
    };
    let paths = ProjectPaths::new(root);
    let rolled_phase = manifest.summary.state == BatchState::FailedPartial;
    for f in &mut manifest.fragments {
        let (Some(snap), Some(path)) = (
            snapshots.get(&f.fragment_id),
            paths.file_for_id(&f.fragment_id),
        ) else {
            f.status = FragmentBatchStatus::Conflict;
            continue;
        };
        f.status = match std::fs::read_to_string(&path) {
            Ok(c) if c == snap.after => FragmentBatchStatus::Written,
            Ok(c) if c == snap.before => {
                if rolled_phase && f.status == FragmentBatchStatus::RolledBack {
                    FragmentBatchStatus::RolledBack
                } else {
                    FragmentBatchStatus::Pending
                }
            }
            _ => FragmentBatchStatus::Conflict,
        };
    }
    let total = manifest.fragments.len();
    let written = manifest
        .fragments
        .iter()
        .filter(|f| f.status == FragmentBatchStatus::Written)
        .count();
    manifest.summary.written_fragments = written;
    let note = if rolled_phase {
        "上次批量替换未完成（需人工恢复）"
    } else {
        "上次批量替换未完成"
    };
    manifest.summary.message = Some(format!("{note}：已写入 {written} / {total}"));
}

// ============================================================================
// 撤销闭环的读时推导与自愈
// ============================================================================
//
// 「撤销写入完成」与「原批次清单改成 Undone」是两次独立的原子写，中间的
// 崩溃 / 写失败会让原批次的清单永远停在 Applied（而盘面已回到替换前）。
// 以撤销批次的终态为权威做两级处理：
// - 读路径（list_batches / batch_detail）：只要存在 Applied 的撤销批次就把
//   原批次推导为 Undone（撤销中途未完成则给出说明）——不写盘；
// - 写路径（再次 undo / recover 收尾撤销批次）：在写闸内把原批次清单自愈。

/// 撤销关系索引：原批次 ID → 指向它的全部撤销批次。批次数量受保留策略
/// 约束，索引重建成本很低；查询时再挑「生效的那笔」——只要存在一笔已
/// 闭环（Applied）的撤销批次，原批次即视为已撤销（取其中最新的）；一笔
/// 都没有时取最新的未完成撤销批次（用于「撤销未完成」提示）。
#[derive(Default)]
struct UndoIndex {
    by_original: HashMap<String, Vec<BatchSummary>>,
}

impl UndoIndex {
    fn note(&mut self, summary: &BatchSummary) {
        if summary.kind != BatchKind::Undo {
            return;
        }
        if let Some(original_id) = summary.undoes.clone() {
            self.by_original
                .entry(original_id)
                .or_default()
                .push(summary.clone());
        }
    }

    /// 对原批次生效的撤销批次
    fn effective(&self, original_id: &str) -> Option<&BatchSummary> {
        let list = self.by_original.get(original_id)?;
        let newest_applied = list
            .iter()
            .filter(|s| s.state == BatchState::Applied)
            .max_by_key(|s| s.created_ms);
        newest_applied.or_else(|| list.iter().max_by_key(|s| s.created_ms))
    }
}

/// 扫描全部批次记录，建立撤销关系索引（只读）
fn find_undo_index(root: &Path) -> UndoIndex {
    let mut index = UndoIndex::default();
    let Ok(entries) = std::fs::read_dir(batches_dir(root)) else {
        return index;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !valid_batch_id(&name) {
            continue;
        }
        if let Ok(m) = load_manifest(&path) {
            index.note(&m.summary);
        }
    }
    index
}

/// 在批次记录里找对 `original_id` 生效的撤销批次（无 → None）
fn find_undo_of(root: &Path, original_id: &str) -> Option<BatchSummary> {
    find_undo_index(root).effective(original_id).cloned()
}

/// 读时推导：原批次清单若停在 Applied 而撤销批次已闭环 / 未完成，按撤销
/// 批次的状态给出有效状态与说明。只改摘要，不写盘。
fn apply_undo_derivation(summary: &mut BatchSummary, undo_ref: &BatchSummary) {
    if summary.state != BatchState::Applied {
        return; // 只有 Applied 可能停留在「撤销已生效但未闭环」的窗口
    }
    match undo_ref.state {
        BatchState::Applied => {
            summary.state = BatchState::Undone;
            summary.undone_by = Some(undo_ref.id.clone());
        }
        BatchState::Applying | BatchState::FailedPartial => {
            summary.message = Some(format!(
                "该批次的撤销未完成（撤销批次 {}）：请先在历史里处理这笔撤销",
                undo_ref.id
            ));
        }
        _ => {} // 回退掉的撤销批次没有生效，原批次维持 Applied
    }
}

/// 写时自愈：把「盘面已被撤销但清单仍是 Applied」的原批次清单闭环为
/// Undone + undoneBy。best-effort——失败时读时推导兜底；已非 Applied 的
/// 清单不动（正常闭环过的批次走不到这里）。
fn self_heal_undone_original(root: &Path, original_id: &str, undo_batch_id: &str) {
    if !valid_batch_id(original_id) {
        return;
    }
    let dir = batch_dir(root, original_id);
    let Ok(mut m) = load_manifest(&dir) else {
        return;
    };
    if m.summary.kind != BatchKind::Replace || m.summary.state != BatchState::Applied {
        return;
    }
    m.summary.state = BatchState::Undone;
    m.summary.undone_by = Some(undo_batch_id.to_string());
    let _ = write_manifest(root, &dir, &mut m);
}

// ============================================================================
// 保留策略
// ============================================================================

/// 终态批次超过上限时按创建时间淘汰最旧；Applying 与 FailedPartial 永不
/// 自动清理（未完成批次必须保持可恢复）。best-effort：失败不影响调用方。
fn prune_batches(root: &Path) {
    let entries = match std::fs::read_dir(batches_dir(root)) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut terminal: Vec<(u64, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !valid_batch_id(&name) {
            continue;
        }
        if let Ok(m) = load_manifest(&path) {
            if matches!(
                m.summary.state,
                BatchState::Applied | BatchState::RolledBack | BatchState::Undone
            ) {
                terminal.push((m.summary.created_ms, name, path));
            }
        }
    }
    if terminal.len() <= KEEP_BATCHES {
        return;
    }
    terminal.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let excess = terminal.len() - KEEP_BATCHES;
    for (_, _, path) in terminal.iter().take(excess) {
        if std::fs::remove_dir_all(path).is_ok() {
            crate::journal::record(root, "replace_prune", path, 0, true, None);
        }
    }
}

// ============================================================================
// 测试缝
// ============================================================================

/// 当前线程是否命中注入的故障（可能同时注入多个，如「写入失败 + 回滚也失败」）
fn fault_at(pred: impl Fn(&test_hooks::Fault) -> bool) -> bool {
    test_hooks::current_faults().iter().any(pred)
}

/// 测试缝（不出现在文档里）：向指定批次的清单追加一条副本记录（与真实
/// 写入路径同一套去重与落盘逻辑），供集成测试构造「同一副本被重复报告」
/// 的场景。生产环境从不调用。
#[doc(hidden)]
pub fn test_note_preserved_copy(
    root: &Path,
    batch_id: &str,
    fragment_id: &str,
    preserved: &Path,
    note: &str,
) -> Result<(), StudioError> {
    if !valid_batch_id(batch_id) {
        return Err(StudioError::Config(format!("无效的批次 ID: {batch_id}")));
    }
    let dir = batch_dir(root, batch_id);
    let mut manifest = load_manifest(&dir)?;
    note_preserved_copy(root, &dir, &mut manifest, fragment_id, preserved, note);
    Ok(())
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
        /// 第 n 个（1 起）片段写入前，先把盘面改成别的内容
        /// （模拟「计划之后、写入之前」不守锁的外部写者）
        TamperBeforeWrite { nth: usize },
        /// 第 n 个（1 起）片段写入后，立刻把它改成别的内容
        /// （模拟不守锁的外部编辑器与写入竞速）
        TamperAfterWrite { nth: usize },
        /// 「入口预检通过之后、事务构造读取之前」，第 n 个（1 起，按阅读序
        /// 走到读盘这一步的片段计）片段文件被不守锁的外部写者**整体换成
        /// content**（模拟预检与构造之间换入新稿；验证事务按计划指纹复核）
        SwapBeforePrepare { nth: usize, content: String },
        /// 「入口预检通过之后、事务构造读取之前」，第 n 个（1 起，口径同
        /// [`Fault::SwapBeforePrepare`]）片段文件被删掉（模拟外部写者删稿；
        /// 验证读不到的片段整批 Stale 而非静默跳过）
        RemoveBeforePrepare { nth: usize },
        /// 「恢复分类核对之后、写入之前」，第 n 个（1 起，按 Step::Write 的
        /// 顺序计）片段文件被不守锁的外部写者**整体换成 content**
        /// （模拟恢复期间换稿；验证恢复写入前的重读核对）
        SwapBeforeRecoverWrite { nth: usize, content: String },
        /// 给第 n 个（1 起，按当前循环顺序计）片段留完版本历史之后、暂存
        /// 之前，把目标文件**整体换成 content**（模拟外部编辑器恰在提交
        /// 窗口里保存；验证提交前核对与保留式提交）。放在写前重读核对
        /// **之后**触发：核对拦不住它，只有提交路径的核对能拦住
        ExternalSaveAfterSnapshot { nth: usize, content: String },
    }

    thread_local! {
        static FAULTS: std::cell::RefCell<Vec<Fault>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// 安装 / 卸载钩子（线程局部；测试结束须置回 None）
    pub fn set_fault(fault: Option<Fault>) {
        FAULTS.with(|f| {
            *f.borrow_mut() = fault.map(|fault| vec![fault]).unwrap_or_default();
        });
    }

    /// 同时安装多个故障（测试需要「写入失败 + 回滚也失败」这类组合）；
    /// 测试结束须置回空
    #[doc(hidden)]
    pub fn set_faults(faults: Vec<Fault>) {
        FAULTS.with(|f| *f.borrow_mut() = faults);
    }

    /// 读取当前故障集（仅本模块内部使用）
    pub(super) fn current_faults() -> Vec<Fault> {
        FAULTS.with(|f| f.borrow().clone())
    }
}

// ============================================================================
// 单元测试：副本记录的去重与路径口径（集成行为见 tests/replace_batch.rs）
// ============================================================================

#[cfg(test)]
mod preserved_copy_tests {
    use super::*;

    fn seed_manifest(root: &Path, batch_id: &str) -> PathBuf {
        let dir = batch_dir(root, batch_id);
        std::fs::create_dir_all(&dir).unwrap();
        let mut manifest = BatchManifest {
            summary: BatchSummary {
                id: batch_id.to_string(),
                kind: BatchKind::Replace,
                created_ms: 1,
                finished_ms: None,
                state: BatchState::Applying,
                options: crate::replace_engine::MatchOptions {
                    query: "旧".into(),
                    replacement: "新".into(),
                    case_sensitive: false,
                    regex: false,
                },
                scope: crate::replace_engine::ReplaceScope::All,
                total_matches: 1,
                total_fragments: 1,
                written_fragments: 0,
                chapters: 1,
                message: None,
                undone_by: None,
                undoes: None,
                preserved_copies: Vec::new(),
                record_saved: true,
            },
            fragments: Vec::new(),
            preserved: Vec::new(),
            saved_copies: HashSet::new(),
        };
        write_manifest(root, &dir, &mut manifest).unwrap();
        dir
    }

    /// 同一片段同一副本只记一条；不同片段 / 不同路径各记各的；项目内存
    /// 相对路径、项目外存绝对路径；absolute_path 始终为绝对路径
    #[test]
    fn note_preserved_copy_dedups_and_normalizes_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let batch_id = "b-1-1";
        let batch = seed_manifest(&root, batch_id);
        let mut manifest = load_manifest(&batch).unwrap();

        let raced_dir = root.join(".novelstudio").join("replace").join("raced");
        std::fs::create_dir_all(&raced_dir).unwrap();
        let copy_a = raced_dir.join("f.md.1.1.md");
        let copy_b = raced_dir.join("f.md.1.2.md");

        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f1",
            &copy_a,
            PRESERVED_NOTE_CONFLICT,
        );
        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f1",
            &copy_a,
            PRESERVED_NOTE_CONFLICT,
        );
        assert_eq!(
            manifest.preserved.len(),
            1,
            "同一片段同一副本重复报告只保留一条"
        );
        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f2",
            &copy_a,
            PRESERVED_NOTE_MANUAL,
        );
        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f1",
            &copy_b,
            PRESERVED_NOTE_CONFLICT,
        );
        assert_eq!(manifest.preserved.len(), 3, "不同片段 / 不同副本各记各的");

        // 项目内 → 相对项目根、按组件以 / 拼接（与本平台分隔符无关）；absolute_path
        // 为绝对路径
        let rel_a = Path::new(".novelstudio")
            .join("replace")
            .join("raced")
            .join("f.md.1.1.md");
        assert_eq!(manifest.preserved[0].fragment_id, "f1");
        assert_eq!(
            manifest.preserved[0].path, ".novelstudio/replace/raced/f.md.1.1.md",
            "相对路径应为可移植形态"
        );
        assert_eq!(
            manifest.preserved[0].path,
            portable_rel_path(&rel_a),
            "写出形态与按组件拼接一致"
        );
        assert_eq!(
            manifest.preserved[0].absolute_path,
            copy_a.to_string_lossy()
        );
        assert_eq!(manifest.preserved[0].note, PRESERVED_NOTE_CONFLICT);
        assert_eq!(manifest.preserved[1].note, PRESERVED_NOTE_MANUAL);

        // 项目外 → path 与 absolute_path 都是绝对路径
        let outside = std::env::temp_dir().join("story-studio-preserved-outside.md");
        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f3",
            &outside,
            PRESERVED_NOTE_MANUAL,
        );
        assert_eq!(manifest.preserved[3].path, outside.to_string_lossy());
        assert_eq!(
            manifest.preserved[3].absolute_path,
            outside.to_string_lossy()
        );

        // 记录与摘要同步写出：磁盘清单与内存 summary 一致
        assert_eq!(manifest.summary.preserved_copies.len(), 4);
        let reloaded = load_manifest(&batch).unwrap();
        assert_eq!(reloaded.preserved.len(), 4);
        assert_eq!(reloaded.summary.preserved_copies, reloaded.preserved);
        let raw = std::fs::read_to_string(batch.join("manifest.json")).unwrap();
        assert!(raw.contains("\"preservedCopies\""), "{raw}");
        assert!(raw.contains("\"absolutePath\""), "{raw}");
    }

    /// 相对路径按组件以 `/` 拼接：与本平台分隔符无关（Windows 写出的清单搬到
    /// macOS / Linux 仍是有效路径）；空相对路径回退为空串
    #[test]
    fn portable_rel_path_joins_components_with_slash() {
        let rel = Path::new(".novelstudio")
            .join("replace")
            .join("raced")
            .join("f.md.1.0.md");
        let out = portable_rel_path(&rel);
        assert_eq!(out, ".novelstudio/replace/raced/f.md.1.0.md");
        assert!(!out.contains('\\'), "可移植形态不含本平台分隔符: {out}");
        // 各组件与 Path::components 一致
        let components: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(out, components.join("/"));
        // 冗余分隔符与 `.` 组件被规范化
        assert_eq!(portable_rel_path(Path::new("a/./b//c.md")), "a/b/c.md");
        assert_eq!(portable_rel_path(Path::new("")), "");
        // 绝对路径不经这里：项目外副本的路径与 absolute_path 都是原样绝对路径
        let outside = std::env::temp_dir().join("story-studio-portable-outside.md");
        assert_eq!(
            preserved_path_rel(Path::new("/nonexistent-root"), &outside),
            outside.to_string_lossy()
        );
    }

    /// 读入的副本路径：只有「项目内相对路径」里的 `\` 才统一成 `/`；Windows
    /// 盘符路径、UNC、unix 绝对路径、以 `\` 开头的根相对路径都原样保留
    #[test]
    fn normalize_rel_path_only_touches_project_relative_paths() {
        assert!(is_relative_path_str(".novelstudio\\replace\\raced\\f.md"));
        assert!(is_relative_path_str("fragments/f_0001.md"));
        assert!(!is_relative_path_str("/tmp/x.md"), "unix 绝对路径");
        assert!(!is_relative_path_str("\\\\server\\share\\x.md"), "UNC");
        assert!(!is_relative_path_str("\\rooted\\x.md"), "以 \\ 开头");
        assert!(!is_relative_path_str("C:\\书稿\\x.md"), "Windows 盘符");
        assert!(
            !is_relative_path_str("D:/书稿/x.md"),
            "Windows 盘符（正斜杠）"
        );
        assert!(
            is_relative_path_str("C:drive-relative\\x.md"),
            "没有分隔符的盘符前缀按相对处理"
        );

        assert_eq!(
            normalize_rel_path(".novelstudio\\replace\\raced\\f.md.1.0.md"),
            ".novelstudio/replace/raced/f.md.1.0.md"
        );
        assert_eq!(
            normalize_rel_path("fragments\\f_0001.md.46794.14.tmp"),
            "fragments/f_0001.md.46794.14.tmp"
        );
        // 与写出形态一致：同一个位置在 Windows 写出、在别处读入，得到同一字符串
        let rel = Path::new(".novelstudio")
            .join("replace")
            .join("raced")
            .join("f.md.1.0.md");
        assert_eq!(
            normalize_rel_path(&rel.to_string_lossy().replace('/', "\\")),
            portable_rel_path(&rel)
        );
        // 原样保留
        assert_eq!(
            normalize_rel_path(".novelstudio/replace/raced/f.md"),
            ".novelstudio/replace/raced/f.md"
        );
        assert_eq!(
            normalize_rel_path("C:\\书稿\\.novelstudio\\x.md"),
            "C:\\书稿\\.novelstudio\\x.md"
        );
        assert_eq!(
            normalize_rel_path("\\\\server\\share\\x.md"),
            "\\\\server\\share\\x.md"
        );
        assert_eq!(normalize_rel_path("\\rooted\\x.md"), "\\rooted\\x.md");
        assert_eq!(
            normalize_rel_path("/tmp/weird\\name.md"),
            "/tmp/weird\\name.md"
        );
        assert_eq!(normalize_rel_path("C:/书稿/x.md"), "C:/书稿/x.md");
        assert_eq!(normalize_rel_path(""), "");
    }

    /// 旧清单（Windows 写出、摘要里残留 recordSaved: false）读入后：副本路径
    /// 规范化、摘要副本列表以清单为准、record_saved 恒为 true；absolute_path
    /// 原样保留
    #[test]
    fn load_manifest_normalizes_legacy_paths_and_reads_record_saved_true() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let batch = seed_manifest(&root, "b-legacy-1");

        // 手写旧形态：Windows 反斜杠相对路径 + 残留的 recordSaved: false
        let copy = |fragment_id: &str, path: &str, absolute_path: &str| PreservedCopy {
            fragment_id: fragment_id.to_string(),
            path: path.to_string(),
            absolute_path: absolute_path.to_string(),
            note: PRESERVED_NOTE_CONFLICT.to_string(),
        };
        let legacy = BatchManifest {
            summary: BatchSummary {
                record_saved: false,
                preserved_copies: vec![copy("stale", "should\\be\\replaced", "")],
                ..load_manifest(&batch).unwrap().summary
            },
            fragments: Vec::new(),
            saved_copies: HashSet::new(),
            preserved: vec![
                copy(
                    "f1",
                    ".novelstudio\\replace\\raced\\f.md.1.0.md",
                    "C:\\书稿\\.novelstudio\\replace\\raced\\f.md.1.0.md",
                ),
                copy("f2", "C:\\书稿\\x.md", "C:\\书稿\\x.md"),
                copy("f3", "\\\\server\\share\\x.md", "\\\\server\\share\\x.md"),
            ],
        };
        std::fs::write(
            batch.join("manifest.json"),
            serde_json::to_string(&legacy).unwrap(),
        )
        .unwrap();

        let loaded = load_manifest(&batch).unwrap();
        assert_eq!(
            loaded.preserved[0].path,
            ".novelstudio/replace/raced/f.md.1.0.md"
        );
        assert_eq!(
            loaded.preserved[0].absolute_path,
            "C:\\书稿\\.novelstudio\\replace\\raced\\f.md.1.0.md",
            "absolute_path 是旧位置的绝对路径，原样保留"
        );
        assert_eq!(loaded.preserved[1].path, "C:\\书稿\\x.md");
        assert_eq!(loaded.preserved[2].path, "\\\\server\\share\\x.md");
        // 摘要以清单为准（过期的摘要副本列表被替换），且记录确已落盘
        assert_eq!(loaded.summary.preserved_copies, loaded.preserved);
        assert!(loaded.summary.record_saved, "从盘读出的记录恒为已落盘");
    }

    /// record_saved 由 write_manifest 单点维护：写成功 → true；写失败且批次有
    /// 副本记录 → false，收尾重试成功回到 true；没有副本记录时写失败不改标记。
    /// 盘上清单从不含 recordSaved: false
    #[cfg(unix)]
    #[test]
    fn write_manifest_tracks_record_saved_and_disk_never_carries_false() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let batch = seed_manifest(&root, "b-unsaved-1");
        let mut manifest = load_manifest(&batch).unwrap();
        let raced_dir = root.join(".novelstudio").join("replace").join("raced");
        std::fs::create_dir_all(&raced_dir).unwrap();
        let copy_a = raced_dir.join("f.md.1.1.md");
        let copy_b = raced_dir.join("f.md.1.2.md");

        // 目录可写：即时落盘成功 → 已落盘，回执说明原样
        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f1",
            &copy_a,
            PRESERVED_NOTE_CONFLICT,
        );
        assert!(manifest.summary.record_saved);
        let raw = std::fs::read_to_string(batch.join("manifest.json")).unwrap();
        assert!(
            raw.contains("f.md.1.1.md") && !raw.contains("recordSaved"),
            "{raw}"
        );
        assert_eq!(
            receipt_message(&manifest, Some("不应出现"), "基础说明".into()),
            "基础说明"
        );

        // 目录只读：即时落盘失败 → 未落盘；盘上清单停留在上一次成功写入
        std::fs::set_permissions(&batch, std::fs::Permissions::from_mode(0o555)).unwrap();
        note_preserved_copy(
            &root,
            &batch,
            &mut manifest,
            "f2",
            &copy_b,
            PRESERVED_NOTE_MANUAL,
        );
        assert!(
            !manifest.summary.record_saved,
            "写失败且有副本记录 → 未落盘"
        );
        let raw = std::fs::read_to_string(batch.join("manifest.json")).unwrap();
        assert!(!raw.contains("f.md.1.2.md"), "{raw}");
        // 收尾也写失败：回执说明追加固定文案与**没落盘**副本的绝对路径——f1 早已
        // 落盘（修改记录里找得到），只列 f2
        let err = write_manifest(&root, &batch, &mut manifest)
            .unwrap_err()
            .to_string();
        assert!(!manifest.summary.record_saved);
        assert_eq!(
            receipt_message(&manifest, Some(&err), "基础说明".into()),
            format!(
                "基础说明；历史记录保存失败（{err}），修改记录里看不到这些副本，请立即按下面的位置人工核对：\
                 片段 f2：{}",
                copy_b.display()
            )
        );
        assert!(
            receipt_message(&manifest, None, "基础说明".into())
                .contains("历史记录保存失败（原因未知）"),
            "拿不到失败原因时也要给出提示"
        );

        // 恢复可写后收尾重试成功 → 回到已落盘，说明保持现状；盘上清单带两份副本
        // 且不含 recordSaved 键（内存里的 false 不会写进盘）
        std::fs::set_permissions(&batch, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_manifest(&root, &batch, &mut manifest).unwrap();
        assert!(manifest.summary.record_saved);
        assert_eq!(
            receipt_message(&manifest, Some("不应出现"), "基础说明".into()),
            "基础说明"
        );
        let raw = std::fs::read_to_string(batch.join("manifest.json")).unwrap();
        assert!(
            raw.contains("f.md.1.2.md") && !raw.contains("recordSaved"),
            "{raw}"
        );
        let reloaded = load_manifest(&batch).unwrap();
        assert_eq!(reloaded.preserved.len(), 2);

        // 精确口径（同一测试续）：副本早已全部落盘、只是收尾写失败 → 记录仍算
        // 已落盘，回执不得说「修改记录里看不到这些副本」
        std::fs::set_permissions(&batch, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_manifest(&root, &batch, &mut manifest).unwrap();
        assert!(manifest.summary.record_saved);
        std::fs::set_permissions(&batch, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(write_manifest(&root, &batch, &mut manifest).is_err());
        assert!(
            manifest.summary.record_saved,
            "副本早已落盘，只是收尾写失败：不得报成看不到副本"
        );
        assert_eq!(
            receipt_message(&manifest, Some("E"), "收尾失败".into()),
            "收尾失败"
        );
        std::fs::set_permissions(&batch, std::fs::Permissions::from_mode(0o755)).unwrap();

        // 没有副本记录的批次：清单写失败不改标记、不追加提示
        let quiet = seed_manifest(&root, "b-unsaved-2");
        let mut quiet_manifest = load_manifest(&quiet).unwrap();
        std::fs::set_permissions(&quiet, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(write_manifest(&root, &quiet, &mut quiet_manifest).is_err());
        assert!(
            quiet_manifest.summary.record_saved,
            "无副本记录 → 不标未落盘"
        );
        assert_eq!(
            receipt_message(&quiet_manifest, Some("E"), "基础说明".into()),
            "基础说明"
        );
        std::fs::set_permissions(&quiet, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

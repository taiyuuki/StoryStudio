//! 全书审稿 — 编译结果 + 场景索引 → 审稿数据模型（统计、卷章归属、问题清单）
//!
//! 只读派生：输入一次 [`crate::compile::CompileResult`]（单条忽略已应用、
//! `diag_scenes` 已算好）与一份 [`crate::scene_index::SceneIndex`]，不读正文、不跑
//! 规则、不调 AI。桌面审稿工作台与审稿报告（[`crate::review_report`]）共用这一个
//! 模型，统计口径只有一份。
//!
//! 归属规则（确定性，不推测）：
//! - 一条诊断的场景 = `CompileResult::diag_scenes[i]`（结构定位的场景 / 片段所属
//!   场景 / 断言证据所在场景，阅读序去重）；章节 = 这些场景所属章节（阅读序去重）
//! - 一条问题涉及多章时计入**每一章**（章 / 卷计数是「涉及」口径，全书合计按条数计）
//! - 定位不到任何场景的问题 `chapter_ids` 为空，归入「无法归属」：排在清单末尾、
//!   单独计数，绝不遗漏
//! - 清单顺序即阅读顺序：首个涉及章节的阅读序 → 首个场景阅读序 → 严重度 → code → key
//!
//! 契约（接口冻结；实现见 feat/review-model）：类型字段不得增删改名，函数签名不变。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::compile::CompileResult;
use crate::error::StudioError;
use crate::scene_index::SceneIndex;

// ============================================================================
// 数据模型
// ============================================================================

/// 全书审稿总览
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOverview {
    pub book_title: String,
    pub stats: ReviewStats,
    /// 卷（卷序号升序；有未分卷章节时末尾附 `order = 0` 的「未分卷」）
    pub volumes: Vec<ReviewVolume>,
    /// 全部章节，阅读序（含没有问题的）
    pub chapters: Vec<ReviewChapter>,
    /// 问题清单，阅读序（无法归属的在最后）
    pub issues: Vec<ReviewIssue>,
    /// 出现过问题的规则类型（规则 ID 升序），含展示名与修复建议
    pub rules: Vec<ReviewRule>,
    /// 不阻断的数据问题（场景索引等的 warnings）
    pub warnings: Vec<String>,
}

/// 各级问题计数（卷 / 章 / 规则 / 全书共用）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCounts {
    pub error: usize,
    pub warning: usize,
    pub hint: usize,
    pub info: usize,
    /// = error + warning + hint + info
    pub total: usize,
}

/// 全书统计
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewStats {
    /// 当前未解决、未被忽略的问题（与桌面诊断面板同口径）
    pub counts: ReviewCounts,
    /// 生效中的单条忽略吞掉的非 Error 诊断数（`CompileResult::ignored_count`）
    pub ignored: usize,
    /// 无法归属章节的问题数
    pub unattributed: usize,
    pub chapter_count: usize,
    pub scene_count: usize,
    pub fragment_count: usize,
}

/// 一卷的分布
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewVolume {
    /// 卷序号（1 起）；0 = 未分卷
    pub order: u32,
    /// 卷名；未分卷为「未分卷」
    pub name: String,
    /// 涉及本卷的问题（按条去重）
    pub counts: ReviewCounts,
    pub chapter_count: usize,
}

/// 一章的分布
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewChapter {
    pub id: String,
    pub title: String,
    /// 所属卷序号（1 起）；0 = 未分卷
    pub volume_order: u32,
    /// 阅读序章号（1 起）
    pub chapter_no: usize,
    /// 涉及本章的问题（按条去重）
    pub counts: ReviewCounts,
    pub state: ReviewChapterState,
}

/// 章节状态。编译成功即全部章节检查完毕；「尚未完成检查」是调用方在加载中 /
/// 编译失败时的展示态，不在这里表达
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewChapterState {
    #[default]
    Clean,
    Issues,
}

/// 问题涉及的一个场景
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSceneRef {
    pub id: String,
    pub title: Option<String>,
    pub chapter_id: String,
    pub chapter_no: usize,
    pub scene_no: usize,
}

/// 一条待审问题（= 一条未被忽略的诊断 + 归属信息）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewIssue {
    /// 稳定键：`source|code|entity|fragment|structure|assertion`（缺项为空串）。
    /// 同一次编译结果内唯一；报告按它回传筛选结果
    pub key: String,
    /// "error" | "warning" | "hint" | "info"
    pub severity: String,
    pub code: String,
    /// 规则 ID（解析器 / 语义校验器产出时为 None）
    pub rule: Option<String>,
    /// 规则类型键，与 [`ReviewRule::id`] 对应：编译规则 ID / "parser" / "validator:<name>"
    pub rule_key: String,
    /// 规则展示名（解析器 → 「解析器」）
    pub rule_name: String,
    /// 稳定来源串（`diagnostic_ignore::source_key`，忽略请求用）
    pub source: String,
    pub message: String,
    pub entity: Option<String>,
    /// 实体显示名（实体已不存在时为 None）
    pub entity_name: Option<String>,
    pub fragment: Option<String>,
    pub structure: Option<String>,
    pub assertion: Option<String>,
    /// 可否单条忽略（非 Error、有具体目标）；Error 永不可忽略
    pub ignorable: bool,
    pub ignore_blocker: Option<String>,
    pub time_related: bool,
    /// 相关场景（阅读序去重）
    pub scenes: Vec<ReviewSceneRef>,
    /// 涉及的章节 ID（阅读序去重）；空 = 无法归属
    pub chapter_ids: Vec<String>,
}

/// 一种规则类型
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRule {
    /// 规则 ID；解析器诊断归为 "parser"
    pub id: String,
    pub name: String,
    /// 修复建议（按规则静态给出，一句话，不含 AI）
    pub advice: String,
    pub counts: ReviewCounts,
}

// ============================================================================
// API
// ============================================================================

/// 审稿总览入口：编译项目 + 构建场景索引 → 模型。
/// 解析失败 / structure.toml 损坏等按 `StudioError` 原样上抛（调用方展示
/// 「尚未完成检查」）。
pub fn review_overview(dir: &Path) -> Result<ReviewOverview, StudioError> {
    let _ = dir;
    // 占位：由 feat/review-model 实现
    Err(StudioError::Config("审稿数据模型尚未实现".into()))
}

/// 纯函数：由一次编译结果与场景索引构建模型（确定性，不读盘）。
pub fn build_review_overview(result: &CompileResult, index: &SceneIndex) -> ReviewOverview {
    let _ = (result, index);
    // 占位：由 feat/review-model 实现
    ReviewOverview::default()
}

/// 问题的稳定键（与 [`ReviewIssue::key`] 同一格式）
pub fn issue_key(
    source: &str,
    code: &str,
    entity: Option<&str>,
    fragment: Option<&str>,
    structure: Option<&str>,
    assertion: Option<&str>,
) -> String {
    format!(
        "{source}|{code}|{}|{}|{}|{}",
        entity.unwrap_or(""),
        fragment.unwrap_or(""),
        structure.unwrap_or(""),
        assertion.unwrap_or("")
    )
}

//! 全书审稿报告 — Markdown 导出
//!
//! 内容全部来自 [`crate::review::ReviewOverview`]（与审稿工作台同一模型、同一
//! 口径）。两种范围：
//! - **全书报告**（`selection = None`）：全书统计 + 问题分布 + 全部问题清单
//! - **当前筛选结果**（`selection = Some(keys)`）：全书统计作背景，另给本范围
//!   统计与分布，只列这些 key 的问题；key 在最新总览里已不存在的条目不列，
//!   并在报告里注明条数
//!
//! 契约（接口冻结；实现见 feat/review-report）：类型字段不得增删改名，函数签名不变。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::StudioError;
use crate::review::ReviewOverview;

/// 报告范围：工作台当前可见问题的稳定键（`ReviewIssue::key`）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSelection {
    #[serde(default)]
    pub issue_keys: Vec<String>,
}

/// 报告产物
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReport {
    /// Markdown 内容
    pub content: String,
    /// 建议文件名（含扩展名，已过滤文件系统非法字符）
    pub filename: String,
}

/// 报告入口：编译项目 → 审稿总览 → 渲染 Markdown。
pub fn review_report(
    dir: &Path,
    selection: Option<&ReportSelection>,
) -> Result<ReviewReport, StudioError> {
    let _ = (dir, selection);
    // 占位：由 feat/review-report 实现
    Err(StudioError::Config("审稿报告尚未实现".into()))
}

/// 纯函数：由总览渲染 Markdown（确定性）。
pub fn render_report_markdown(
    overview: &ReviewOverview,
    selection: Option<&ReportSelection>,
) -> String {
    let _ = (overview, selection);
    // 占位：由 feat/review-report 实现
    String::new()
}

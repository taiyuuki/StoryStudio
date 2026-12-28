//! HTML Exporter — 导出为单个可离线阅读的 HTML 文件（RFC-0013 §8）
//!
//! 契约（接口冻结；实现见 feat/export-html-core）：
//!
//! - `HtmlExporter::new()` / `Default`，实现 [`Exporter`]，`format()` 为 `ExportFormat::Html`
//! - `export()` 返回 `ExportOutput { content, filename: "manuscript.html" }`
//! - 不提供分章节导出（本轮只做整本单文件）
//! - 生效选项：`scope`、`include_appendix`、`scene_titles`、`chapter_numbering`
//!   （语义与 Markdown / TXT 一致，章节标题文本同 `format_chapter_heading`）；
//!   `anchor_handling` 与其他格式一致恒为剥离（`collect_manuscript` 已剥离）；
//!   `paragraph_indent` 仅 TXT 生效，HTML 由内嵌 CSS 负责段首缩进
//! - 文档保证：`<!DOCTYPE html>`、`<html lang="zh-CN">`、`<meta charset="utf-8">`、
//!   `<title>` 为书名；目录 `<nav id="toc">`；每章 `<section class="chapter" id="chapter-N">`
//!   （N 为章节序号，绝不由标题派生，重复标题不冲突）；附录 `<section id="appendix">`
//! - 安全：全部文本转义，正文里的原始 HTML 只作文字显示；不输出 `<script>` / `<link>` /
//!   `<img>` / 内联事件属性，CSS 不引用任何外部资源；生成结果确定（同一 IR 两次导出逐字节一致）

use story_ir::StoryIR;

use crate::{ExportError, ExportFormat, ExportOptions, ExportOutput, Exporter};

// ============================================================================
// HtmlExporter
// ============================================================================

#[derive(Debug)]
pub struct HtmlExporter;

impl HtmlExporter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for HtmlExporter {
    fn default() -> Self {
        Self::new()
    }
}

impl Exporter for HtmlExporter {
    fn format(&self) -> ExportFormat {
        ExportFormat::Html
    }

    fn export(&self, _ir: &StoryIR, _options: &ExportOptions) -> Result<ExportOutput, ExportError> {
        // 占位：由 feat/export-html-core 实现整体替换
        Err(ExportError::Failed("HTML 导出尚未实现".into()))
    }
}

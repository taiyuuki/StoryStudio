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
//! - 清单顺序即阅读顺序：首个涉及章节的阅读序 → 首个场景阅读序 → 严重度 →
//!   code → 六段前缀 → 消息文本 → key（同前缀组按消息排，确定性且可读）
//!
//! 契约（接口冻结；实现见 feat/review-model）：类型字段不得增删改名，函数签名不变。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};
use story_compiler::DiagnosticSource;
use story_project_format::ProjectPaths;

use crate::compile::{compile_project, CompileResult};
use crate::compiler_config::{rule_advice, rule_display_name};
use crate::diagnostic_ignore;
use crate::error::StudioError;
use crate::scene_index::{build_scene_index, SceneEntry, SceneIndex};
use crate::timeline;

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
    /// 稳定键：`source|code|entity|fragment|structure|assertion|<证据摘要>`
    /// （缺项为空串；摘要 = message 的双种子 FNV-1a 128 位，见 [`issue_key`]）。
    /// 完全重复的问题按产出序追加 `#2` / `#3`，一份总览内两两不同；
    /// 报告按它回传筛选结果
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
    let result = compile_project(dir)?;
    let index = build_scene_index(&ProjectPaths::new(dir))?;
    Ok(build_review_overview(&result, &index))
}

/// 纯函数：由一次编译结果与场景索引构建模型（确定性，不读盘）。
///
/// `diagnostics` 与 `diag_scenes` 逐条 zip（长度不一致按较短者，不 panic）：
/// 每条诊断按 `diag_scenes` 给的场景归属到章节 / 卷（查不到索引的场景跳过），
/// 并按级别、规则类型累计。清单顺序与全部计数口径见模块文档。
pub fn build_review_overview(result: &CompileResult, index: &SceneIndex) -> ReviewOverview {
    // —— 一次建好的查找索引：数千章、数万诊断时避免循环里线性查找（O(n²)）——
    let scene_by_id: HashMap<&str, &SceneEntry> =
        index.scenes.iter().map(|s| (s.id.as_str(), s)).collect();
    // 章节 ID → (阅读序下标, 卷序号)
    let chapter_lookup: HashMap<&str, (usize, u32)> = index
        .chapters
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), (i, c.volume_order)))
        .collect();
    let entity_names: HashMap<&str, &str> = index
        .entities
        .iter()
        .map(|e| (e.id.as_str(), e.display_name.as_str()))
        .collect();

    let mut book_counts = ReviewCounts::default();
    let mut chapter_counts = vec![ReviewCounts::default(); index.chapters.len()];
    let mut volume_counts: BTreeMap<u32, ReviewCounts> = BTreeMap::new();
    let mut rule_counts: BTreeMap<String, ReviewCounts> = BTreeMap::new();
    let mut unattributed = 0usize;
    let mut rows: Vec<(IssueSortKey, ReviewIssue)> = Vec::with_capacity(result.diagnostics.0.len());
    // 「六段前缀 + 证据摘要」→ 已出现次数：完全重复的问题按产出序编号（#2 / #3…）
    let mut key_occurrences: HashMap<String, usize> = HashMap::new();

    // diagnostics 与 diag_scenes 由编译结果保证逐条对齐；长度不一致按较短者，
    // 绝不 panic（`iter().zip()` 天然取较短者）
    for (d, scene_ids) in result.diagnostics.0.iter().zip(result.diag_scenes.iter()) {
        let severity = d.severity.as_str();
        let code = d.code.as_str();
        let source = diagnostic_ignore::source_key(&d.source);
        let (rule, rule_key, rule_name) = match &d.source {
            DiagnosticSource::Compiler { rule_id } => (
                Some(rule_id.clone()),
                rule_id.clone(),
                rule_display_name(rule_id),
            ),
            DiagnosticSource::Parser => (None, "parser".to_string(), "解析器".to_string()),
            DiagnosticSource::SemanticValidator { name } => (
                None,
                format!("validator:{name}"),
                if name.is_empty() {
                    "语义校验".to_string()
                } else {
                    name.clone()
                },
            ),
        };
        let ignore_blocker = diagnostic_ignore::ignorable_reason(d);

        // —— 归属：diag_scenes 的场景逐个查索引（保持给的阅读序），章节去重 ——
        let mut scenes = Vec::with_capacity(scene_ids.len());
        let mut chapter_ids: Vec<String> = Vec::new();
        let mut first_reading = 0usize;
        for scene_id in scene_ids {
            let Some(entry) = scene_by_id.get(scene_id.as_str()) else {
                continue; // 场景 ID 不在索引里：跳过
            };
            if scenes.is_empty() {
                first_reading = entry.reading_index;
            }
            if !chapter_ids.iter().any(|c| c == &entry.chapter_id) {
                chapter_ids.push(entry.chapter_id.clone());
            }
            scenes.push(ReviewSceneRef {
                id: entry.id.clone(),
                title: entry.title.clone(),
                chapter_id: entry.chapter_id.clone(),
                chapter_no: entry.chapter_no,
                scene_no: entry.scene_no,
            });
        }

        // —— 计数：全书按条；章按涉及（每章一次）；卷同一卷只计一次；规则按类型 ——
        bump(&mut book_counts, severity);
        let mut seen_volumes: BTreeSet<u32> = BTreeSet::new();
        for chapter_id in &chapter_ids {
            let Some(&(chapter_idx, volume_order)) = chapter_lookup.get(chapter_id.as_str()) else {
                continue; // 不在章节索引里的章（畸形索引）无从计数
            };
            bump(&mut chapter_counts[chapter_idx], severity);
            if seen_volumes.insert(volume_order) {
                bump(volume_counts.entry(volume_order).or_default(), severity);
            }
        }
        if chapter_ids.is_empty() {
            unattributed += 1;
        }
        bump(rule_counts.entry(rule_key.clone()).or_default(), severity);

        // —— 稳定键：六段前缀 + 证据摘要（message 双种子 FNV-1a，见 [`issue_key`]）。
        // 来源、code、定位、消息全同的完全重复诊断按产出序编号（第 1 条不带后缀），
        // 保证一份总览内 key 两两不同；severity 不参与判重 ——
        let base = issue_key(
            &source,
            code,
            d.loc.entity.as_ref().map(|s| s.as_str()),
            d.loc.fragment.as_ref().map(|s| s.as_str()),
            d.loc.structure.as_ref().map(|s| s.as_str()),
            d.loc.assertion.as_ref().map(|s| s.as_str()),
            &d.message,
            0,
        );
        let occurrence = {
            let seen = key_occurrences.entry(base.clone()).or_insert(0);
            let n = *seen;
            *seen += 1;
            n
        };

        let issue = ReviewIssue {
            key: with_occurrence(base, occurrence),
            severity: severity.to_string(),
            code: code.to_string(),
            rule,
            rule_key: rule_key.clone(),
            rule_name,
            source,
            message: d.message.clone(),
            entity: d.loc.entity.as_ref().map(|s| s.as_str().to_string()),
            entity_name: d
                .loc
                .entity
                .as_ref()
                .and_then(|s| entity_names.get(s.as_str()))
                .map(|name| (*name).to_string()),
            fragment: d.loc.fragment.as_ref().map(|s| s.as_str().to_string()),
            structure: d.loc.structure.as_ref().map(|s| s.as_str().to_string()),
            assertion: d.loc.assertion.as_ref().map(|s| s.as_str().to_string()),
            ignorable: ignore_blocker.is_none(),
            ignore_blocker,
            time_related: timeline::is_time_diagnostic(code),
            scenes,
            chapter_ids,
        };
        let first_chapter = issue
            .chapter_ids
            .first()
            .and_then(|id| chapter_lookup.get(id.as_str()))
            .map(|&(chapter_idx, _)| chapter_idx)
            .unwrap_or(0);
        rows.push((
            IssueSortKey {
                unattributed: u8::from(issue.chapter_ids.is_empty()),
                first_chapter,
                first_reading,
                severity: severity_rank(severity),
                code: issue.code.clone(),
                prefix: issue_prefix(
                    &issue.source,
                    &issue.code,
                    issue.entity.as_deref(),
                    issue.fragment.as_deref(),
                    issue.structure.as_deref(),
                    issue.assertion.as_deref(),
                ),
                message: issue.message.clone(),
                key: issue.key.clone(),
            },
            issue,
        ));
    }

    // 清单排序（稳定排序：同键保持诊断产出序）：可归属在前，按（首个章节的
    // 阅读序 → 首个场景阅读序 → 严重度 → code → 六段前缀 → 消息文本 → key）；
    // 无法归属的排最后，组内同样只按（严重度 → code → 前缀 → 消息 → key）。
    // 不同定位的同 code 问题由前缀分出先后，与无摘要时代顺序一致；同前缀组
    // （如同码同定位的多条 unused_thread）按消息文本排，确定性且可读
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let issues: Vec<ReviewIssue> = rows.into_iter().map(|(_, issue)| issue).collect();

    // —— 章节：全部按阅读序（含没有问题的）——
    let chapters: Vec<ReviewChapter> = index
        .chapters
        .iter()
        .enumerate()
        .map(|(i, chapter)| {
            let counts = std::mem::take(&mut chapter_counts[i]);
            ReviewChapter {
                id: chapter.id.clone(),
                title: chapter.title.clone(),
                volume_order: chapter.volume_order,
                chapter_no: i + 1,
                state: if counts.total > 0 {
                    ReviewChapterState::Issues
                } else {
                    ReviewChapterState::Clean
                },
                counts,
            }
        })
        .collect();

    // —— 卷：卷序号升序 + 章数；有未分卷章节且列表还没有 order 0 时末尾附「未分卷」——
    let chapters_in_volume = |volume: u32| {
        index
            .chapters
            .iter()
            .filter(|c| c.volume_order == volume)
            .count()
    };
    let mut volumes: Vec<ReviewVolume> = index
        .volumes
        .iter()
        .map(|v| ReviewVolume {
            order: v.order,
            name: v.name.clone(),
            counts: volume_counts.remove(&v.order).unwrap_or_default(),
            chapter_count: chapters_in_volume(v.order),
        })
        .collect();
    volumes.sort_by_key(|v| v.order);
    if index.chapters.iter().any(|c| c.volume_order == 0) && !volumes.iter().any(|v| v.order == 0) {
        volumes.push(ReviewVolume {
            order: 0,
            name: "未分卷".to_string(),
            counts: volume_counts.remove(&0).unwrap_or_default(),
            chapter_count: chapters_in_volume(0),
        });
    }

    // —— 规则类型：rule_key 升序，含展示名与修复建议 ——
    let rules: Vec<ReviewRule> = rule_counts
        .into_iter()
        .map(|(rule_key, counts)| ReviewRule {
            id: rule_key.clone(),
            name: rule_key_display_name(&rule_key),
            advice: rule_advice(&rule_key),
            counts,
        })
        .collect();

    ReviewOverview {
        book_title: index.book_title.clone(),
        stats: ReviewStats {
            counts: book_counts,
            ignored: result.ignored_count,
            unattributed,
            chapter_count: index.chapters.len(),
            scene_count: index.scenes.len(),
            fragment_count: result.stats.fragment_count,
        },
        volumes,
        chapters,
        issues,
        rules,
        warnings: index.warnings.clone(),
    }
}

// ============================================================================
// 构建辅助
// ============================================================================

/// 四级计数的累加。非标准级别不计入（真实编译只产出四级）；`total` 恒等于
/// 四级之和。
fn bump(counts: &mut ReviewCounts, severity: &str) {
    match severity {
        "error" => counts.error += 1,
        "warning" => counts.warning += 1,
        "hint" => counts.hint += 1,
        "info" => counts.info += 1,
        _ => {}
    }
    counts.total = counts.error + counts.warning + counts.hint + counts.info;
}

/// 严重度的清单排序权重：Error < Warning < Hint < Info（非标准级别殿后）
fn severity_rank(severity: &str) -> u8 {
    match severity {
        "error" => 0,
        "warning" => 1,
        "hint" => 2,
        "info" => 3,
        _ => 4,
    }
}

/// 规则类型键 → 展示名（与单条问题的 `rule_name` 同一口径）：
/// `validator:<name>` → name（空则「语义校验」）、`"parser"` → 「解析器」、
/// 其余按规则 ID 查 [`rule_display_name`]（未知回退 ID 本身）。
fn rule_key_display_name(rule_key: &str) -> String {
    if let Some(name) = rule_key.strip_prefix("validator:") {
        return if name.is_empty() {
            "语义校验".to_string()
        } else {
            name.to_string()
        };
    }
    if rule_key == "parser" {
        return "解析器".to_string();
    }
    rule_display_name(rule_key)
}

/// 清单排序键（契约的阅读顺序）。`unattributed` 0 = 可归属（在前）、
/// 1 = 无法归属（殿后，组内仅按 severity / code / 前缀 / 消息 / key 比较）
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct IssueSortKey {
    unattributed: u8,
    first_chapter: usize,
    first_reading: usize,
    severity: u8,
    code: String,
    /// 六段前缀（`source|code|entity|fragment|structure|assertion`）：不同
    /// 定位的同 code 问题在这里分出先后，消息文本不掺和
    prefix: String,
    /// 证据消息文本：同前缀组（如同码同定位的多条线索）按它排
    message: String,
    key: String,
}

/// 六段前缀（`source|code|entity|fragment|structure|assertion`，缺项为空串）。
/// 稳定键的明文部分：排序用，也被 [`issue_key`] 拼上证据摘要
fn issue_prefix(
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

/// 证据摘要：message 的 UTF-8 字节做两个不同种子的 FNV-1a 64 位
/// （算法与 [`crate::diagnostic_ignore::entry_id`] 相同），32 个小写十六进制
/// 字符。只对 message 摘要，其余键段保持明文
fn evidence_digest(message: &str) -> String {
    let bytes = message.as_bytes();
    format!(
        "{:016x}{:016x}",
        diagnostic_ignore::fnv1a(0xcbf29ce484222325, bytes),
        diagnostic_ignore::fnv1a(0x9e3779b97f4a7c15, bytes),
    )
}

/// 重复序号：0 = 不带后缀（第 1 条），n ≥ 1 = 追加 `#{n+1}`（第 2、3 条…）
fn with_occurrence(mut key: String, occurrence: usize) -> String {
    if occurrence > 0 {
        key.push_str(&format!("#{}", occurrence + 1));
    }
    key
}

/// 问题的稳定键（与 [`ReviewIssue::key`] 同一格式）：
/// `{source}|{code}|{entity}|{fragment}|{structure}|{assertion}|{证据摘要}`。
///
/// 证据摘要让「同码同定位、只有消息不同」的问题（如两条未埋设线索的
/// `unused_thread`）key 互异；同一次构建里来源、code、定位、message 全同的
/// 完全重复问题由调用方按产出序传 `occurrence`（0 = 不带后缀，n ≥ 1 →
/// 追加 `#{n+1}`），保证一份总览内 key 两两不同。severity 不参与键
#[allow(clippy::too_many_arguments)] // 稳定键七段 + 重复序号逐段直通（契约冻结的签名）
pub fn issue_key(
    source: &str,
    code: &str,
    entity: Option<&str>,
    fragment: Option<&str>,
    structure: Option<&str>,
    assertion: Option<&str>,
    message: &str,
    occurrence: usize,
) -> String {
    let base = format!(
        "{}|{}",
        issue_prefix(source, code, entity, fragment, structure, assertion),
        evidence_digest(message),
    );
    with_occurrence(base, occurrence)
}

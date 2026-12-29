//! 全书审稿报告 — Markdown 导出
//!
//! 内容全部来自 [`crate::review::ReviewOverview`]（与审稿工作台同一模型、同一
//! 口径）。两种范围：
//! - **全书报告**（`selection = None`）：全书统计 + 问题分布 + 全部问题清单
//! - **当前筛选结果**（`selection = Some(keys)`）：全书统计作背景，另给本范围
//!   统计与分布，只列这些 key 的问题；key 在最新总览里已不存在的条目不列，
//!   并在范围行注明条数
//!
//! 渲染是纯函数：不读盘、不写时间戳，同一份总览与筛选两次渲染逐字节相同，
//! 报告可以进版本库 diff。所有动态文本（书名 / 章节 / 场景 / 实体 / 消息 /
//! 建议）统一走 [`esc`]：标题里的 `|`、换行会撑破 Markdown 表格，`<...>` 会被
//! 渲染器当 HTML，转义并压平换行一次规避。
//!
//! 契约（接口冻结；实现见 feat/review-report）：类型字段不得增删改名，函数签名不变。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::StudioError;
use crate::review::{ReviewChapter, ReviewCounts, ReviewIssue, ReviewOverview};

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
    let overview = crate::review::review_overview(dir)?;

    // 切一次范围，文件名与正文共用同一份 selected（条数口径一致，也不用
    // 在两万条问题上白筛第二遍）
    let (selected, missing) = select_issues(&overview, selection);
    let scope_count = selection.is_some().then_some(selected.len());
    let filename = report_filename(&overview.book_title, scope_count);
    let content = render_report_from_selected(&overview, selection.is_some(), &selected, missing);
    Ok(ReviewReport { content, filename })
}

/// 纯函数：由总览渲染 Markdown（确定性）。
pub fn render_report_markdown(
    overview: &ReviewOverview,
    selection: Option<&ReportSelection>,
) -> String {
    let (selected, missing) = select_issues(overview, selection);
    render_report_from_selected(overview, selection.is_some(), &selected, missing)
}

/// 渲染主体（`render_report_markdown` 与入口共用）：范围内问题已切好，
/// `filtered` 与 `selection.is_some()` 同义，单传避免再持有筛选键。
fn render_report_from_selected(
    overview: &ReviewOverview,
    filtered: bool,
    selected: &[&ReviewIssue],
    missing: usize,
) -> String {
    let stats = &overview.stats;

    let mut md = String::new();

    // 标题：书名与文件名同一规则（trim 后为空则省略书名段）
    let book = overview.book_title.trim();
    if book.is_empty() {
        md.push_str("# 审稿报告\n");
    } else {
        md.push_str(&format!("# 《{}》审稿报告\n", esc(book)));
    }
    md.push('\n');

    // 范围行。已消失的条目数只在真有缺项时出现——「另有 0 条」没有信息量
    if filtered {
        md.push_str(&format!(
            "> 范围：当前筛选结果（{} 条，全书共 {} 条",
            selected.len(),
            stats.counts.total,
        ));
        if missing > 0 {
            md.push_str(&format!("；另有 {missing} 条导出时已不存在"));
        }
        md.push_str("）\n");
    } else {
        md.push_str(&format!("> 范围：全书（{} 条）\n", stats.counts.total));
    }
    md.push('\n');

    // 全书统计：与工作台顶栏同口径（counts / ignored / unattributed 原样落表）
    md.push_str("## 全书统计\n\n");
    counts_table(&mut md, &stats.counts, stats.ignored, stats.unattributed);
    md.push_str(&format!(
        "\n章节 {} · 场景 {} · 段落 {}\n",
        stats.chapter_count, stats.scene_count, stats.fragment_count,
    ));

    // 本范围统计：同一张表，只汇总所选问题；「已忽略」是全书口径的数字
    // （忽略按全书生效），沿用并注明，避免被误读成本范围内忽略了多少
    if filtered {
        let scope_counts = sum_counts(selected);
        let scope_unattributed = selected.iter().filter(|i| i.chapter_ids.is_empty()).count();
        md.push_str("\n## 本范围统计\n\n");
        counts_table(&mut md, &scope_counts, stats.ignored, scope_unattributed);
        md.push_str("\n> 已忽略一列沿用全书统计：忽略按全书生效，不区分筛选范围。\n");
    }

    // 问题分布：按卷分节（模型保证卷序号升序、未分卷排末尾），章表按阅读序
    md.push_str("\n## 问题分布\n");
    if overview.volumes.is_empty() {
        md.push_str("\n暂无章节。\n");
    } else {
        // 章计数 = 本章「涉及」的范围内问题（跨章问题每章各计一次，
        // 与模型的卷 / 章计数同口径）；全书报告的范围内问题就是全部问题
        let mut chapter_counts: HashMap<&str, ReviewCounts> = HashMap::new();
        for issue in selected {
            for id in &issue.chapter_ids {
                bump(
                    chapter_counts.entry(id.as_str()).or_default(),
                    &issue.severity,
                );
            }
        }

        for volume in &overview.volumes {
            // 未分卷只出「### 未分卷」：再拼卷名会得到「未分卷 · 未分卷」；
            // 卷名自带「第…卷」（作者常直接命名为「第一卷·渡口」）时同样只
            // 渲染卷名，否则重复出现两次卷号
            md.push_str(&format!(
                "\n### {}\n\n",
                esc(&volume_display(volume.order, &volume.name))
            ));
            md.push_str("| 章节 | 错误 | 警告 | 提示 | 信息 | 合计 |\n");
            md.push_str("| --- | --- | --- | --- | --- | --- |\n");

            // 没问题的章也进表（保持阅读序），再在表下紧凑点名
            let mut clean = Vec::new();
            for ch in overview
                .chapters
                .iter()
                .filter(|c| c.volume_order == volume.order)
            {
                let counts = chapter_counts
                    .get(ch.id.as_str())
                    .cloned()
                    .unwrap_or_default();
                let title = chapter_title(ch);
                md.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} |\n",
                    esc(&title),
                    counts.error,
                    counts.warning,
                    counts.hint,
                    counts.info,
                    counts.total,
                ));
                if counts.total == 0 {
                    clean.push(title);
                }
            }
            if !clean.is_empty() {
                let lead = if filtered {
                    "本范围内无问题的章节"
                } else {
                    "无问题的章节"
                };
                md.push_str(&format!("\n{lead}：{}\n", esc(&clean.join("、"))));
            }
        }

        // 无法归属：单独一节收尾，不落进任何卷章表
        let unattributed = if filtered {
            selected.iter().filter(|i| i.chapter_ids.is_empty()).count()
        } else {
            stats.unattributed
        };
        if unattributed > 0 {
            md.push_str(&format!(
                "\n### 无法归属\n\n无法归属章节的问题 {unattributed} 条。\n"
            ));
        }
    }

    // 问题清单：模型给的顺序即阅读序（无法归属在最后），筛选报告只列选中的
    md.push_str("\n## 问题清单\n");
    if selected.is_empty() {
        md.push_str("\n暂无问题。\n");
    } else {
        let chapters: HashMap<&str, &ReviewChapter> = overview
            .chapters
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect();
        // 卷序号 → 卷显示名：与分布节标题同一规则（自带卷号 / 未分卷只出卷名）
        let volume_names: HashMap<u32, String> = overview
            .volumes
            .iter()
            .map(|v| (v.order, volume_display(v.order, &v.name)))
            .collect();
        let advices: HashMap<&str, &str> = overview
            .rules
            .iter()
            .map(|r| (r.id.as_str(), r.advice.as_str()))
            .collect();

        for (no, issue) in selected.iter().enumerate() {
            md.push_str(&format!(
                "\n### {}. [{}] {}\n\n",
                no + 1,
                severity_label(&issue.severity),
                esc(&issue.rule_name),
            ));

            // 位置：涉及的每章逐个列（跨章问题在一行里用「；」串起）；
            // 章都找不到（含本来就无法归属）的按无法归属展示。
            // 卷名段与分布节标题同一规则；章的卷不在目录里（畸形数据）退回标签
            let mut places = Vec::new();
            for id in &issue.chapter_ids {
                if let Some(ch) = chapters.get(id.as_str()) {
                    let fallback = volume_label(ch.volume_order);
                    let vol_name = volume_names
                        .get(&ch.volume_order)
                        .map(String::as_str)
                        .unwrap_or(fallback.as_str());
                    places.push(format!("{} · 第{}章 {}", vol_name, ch.chapter_no, ch.title,));
                }
            }
            if places.is_empty() {
                md.push_str("- 位置：无法归属章节\n");
            } else {
                md.push_str(&format!("- 位置：{}\n", esc(&places.join("；"))));
            }

            if !issue.scenes.is_empty() {
                let scenes = issue
                    .scenes
                    .iter()
                    .map(|s| {
                        let title = s.title.as_deref().unwrap_or("未命名场景");
                        format!("第{}章 · {}（第{}场）", s.chapter_no, title, s.scene_no)
                    })
                    .collect::<Vec<_>>()
                    .join("；");
                md.push_str(&format!("- 场景：{}\n", esc(&scenes)));
            }

            // 实体名可能已失效（entity_name = None），此时没有可读的名字可给，
            // 宁可不列也不放原始 ID 进报告
            if let Some(name) = issue.entity_name.as_deref().filter(|n| !n.is_empty()) {
                md.push_str(&format!("- 涉及实体：{}\n", esc(name)));
            }

            md.push_str(&format!("- 说明：{}\n", esc(&issue.message)));

            // 建议按规则类型静态给出；类型缺失或建议为空（解析器等无建议）不列
            if let Some(advice) = advices
                .get(issue.rule_key.as_str())
                .copied()
                .filter(|a| !a.is_empty())
            {
                md.push_str(&format!("- 建议：{}\n", esc(advice)));
            }
        }
    }

    md
}

// ============================================================================
// 渲染辅助
// ============================================================================

/// CommonMark 可转义标点：反斜杠转义后按字面渲染——`|` 不再分隔表格、
/// `<x>` 不再走 HTML 通道、`*` / `_` 不再起强调。
fn needs_escape(c: char) -> bool {
    matches!(
        c,
        '\\' | '`'
            | '*'
            | '_'
            | '{'
            | '}'
            | '['
            | ']'
            | '('
            | ')'
            | '#'
            | '+'
            | '-'
            | '.'
            | '!'
            | '|'
            | '<'
            | '>'
    )
}

/// Markdown 转义 + 压平换行：换行替换为空格（表格单元格不允许换行，
/// 列表条目里的换行会把条目截断）。
fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            c if needs_escape(c) => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// 非零整数 → 中文数字（足够卷序使用；1 → 一，10 → 十，21 → 二十一，
/// 101 → 一百零一）。开头不补「一」：10 是「十」不是「一十」。
fn cn_number(n: u32) -> String {
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    const UNITS: [(u32, &str); 4] = [(1000, "千"), (100, "百"), (10, "十"), (1, "")];

    let mut out = String::new();
    let mut leading = false; // 已输出过非零位（决定零是否要补）
    let mut zero_pushed = false;
    for &(unit, name) in &UNITS {
        let digit = ((n / unit) % 10) as usize;
        if digit == 0 {
            // 中间的零只在后面还有非零位时补一次（100 → 一百，不补零）
            if leading && !zero_pushed && !n.is_multiple_of(unit) {
                out.push_str(DIGITS[0]);
                zero_pushed = true;
            }
            continue;
        }
        // 「一十」在开头省成「十」：10 → 十，11 → 十一
        if !(unit == 10 && digit == 1 && !leading) {
            out.push_str(DIGITS[digit]);
        }
        out.push_str(name);
        leading = true;
        zero_pushed = false;
    }
    if out.is_empty() {
        out.push_str(DIGITS[0]);
    }
    out
}

/// 卷标签：0 = 未分卷，其余「第N卷」（中文数字）
fn volume_label(order: u32) -> String {
    if order == 0 {
        "未分卷".to_string()
    } else {
        format!("第{}卷", cn_number(order))
    }
}

/// 卷名是否自带「第…卷」标签（如「第一卷·渡口」「第 2 卷 北境」）：
/// 此时标题只渲染卷名本身，避免「第一卷 · 第一卷·渡口」的重复
fn volume_name_has_label(name: &str) -> bool {
    let trimmed = name.trim_start();
    trimmed.starts_with('第') && trimmed.contains('卷')
}

/// 卷显示名：自带「第…卷」或未分卷时只出卷名，否则「标签 · 卷名」。
/// 分布节标题与问题清单的「位置」行共用，保证报告内口径一致
fn volume_display(order: u32, name: &str) -> String {
    if order == 0 || volume_name_has_label(name) {
        name.to_string()
    } else {
        format!("{} · {}", volume_label(order), name)
    }
}

/// 严重度 → 中文标签；未知级别原样保留（模型只产四档，这里兜底不 panic）
fn severity_label(severity: &str) -> &str {
    match severity {
        "error" => "错误",
        "warning" => "警告",
        "hint" => "提示",
        "info" => "信息",
        other => other,
    }
}

/// 章显示名（分布表与「无问题的章节」共用，保证两处一致）
fn chapter_title(ch: &ReviewChapter) -> String {
    format!("第{}章 {}", ch.chapter_no, ch.title)
}

/// 按严重度把一条问题计入 counts；未知级别不计（保持 total = 四档之和）
fn bump(counts: &mut ReviewCounts, severity: &str) {
    match severity {
        "error" => counts.error += 1,
        "warning" => counts.warning += 1,
        "hint" => counts.hint += 1,
        "info" => counts.info += 1,
        _ => return,
    }
    counts.total += 1;
}

/// 范围内问题的四档汇总
fn sum_counts(selected: &[&ReviewIssue]) -> ReviewCounts {
    let mut counts = ReviewCounts::default();
    for issue in selected {
        bump(&mut counts, &issue.severity);
    }
    counts
}

/// 统计表（全书 / 本范围共用一张表）
fn counts_table(md: &mut String, counts: &ReviewCounts, ignored: usize, unattributed: usize) {
    md.push_str("| 错误 | 警告 | 提示 | 信息 | 合计 | 已忽略 | 无法归属 |\n");
    md.push_str("| --- | --- | --- | --- | --- | --- | --- |\n");
    md.push_str(&format!(
        "| {} | {} | {} | {} | {} | {} | {} |\n",
        counts.error, counts.warning, counts.hint, counts.info, counts.total, ignored, unattributed,
    ));
}

/// 按筛选键切出范围内问题；`missing` = 键在最新总览里已不存在的条数
/// （工作台快照与最新编译之间可能隔了一次重编译）。
fn select_issues<'a>(
    overview: &'a ReviewOverview,
    selection: Option<&ReportSelection>,
) -> (Vec<&'a ReviewIssue>, usize) {
    match selection {
        None => (overview.issues.iter().collect(), 0),
        Some(sel) => {
            // 键数与问题数同阶时对 Vec 做 contains 是 O(n×m) 次字符串比较
            // （2 万 × 2 万 = 4 亿次）；两侧各收进一个 HashSet，命中与缺失
            // 都降为 O(1) 查找
            let keys: HashSet<&str> = sel.issue_keys.iter().map(String::as_str).collect();
            let present: HashSet<&str> = overview.issues.iter().map(|i| i.key.as_str()).collect();
            let hit: Vec<&ReviewIssue> = overview
                .issues
                .iter()
                .filter(|i| keys.contains(i.key.as_str()))
                .collect();
            let missing = sel
                .issue_keys
                .iter()
                .filter(|k| !present.contains(k.as_str()))
                .count();
            (hit, missing)
        }
    }
}

/// 文件系统非法字符（跨平台取 Windows 最严限制）→ `_`，再去首尾空白
fn sanitize_book_title(title: &str) -> String {
    title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 报告文件名：`审稿报告-<书名>.md`；筛选范围追加 `-筛选<N>条`。
/// 书名清不干净都不挡导出：为空就省略书名段（`审稿报告.md`）。
fn report_filename(book_title: &str, scope_count: Option<usize>) -> String {
    let book = sanitize_book_title(book_title);
    let stem = match (book.is_empty(), scope_count) {
        (true, Some(n)) => format!("审稿报告-筛选{n}条"),
        (false, Some(n)) => format!("审稿报告-{book}-筛选{n}条"),
        (true, None) => "审稿报告".to_string(),
        (false, None) => format!("审稿报告-{book}"),
    };
    format!("{stem}.md")
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::{
        ReviewChapterState, ReviewRule, ReviewSceneRef, ReviewStats, ReviewVolume,
    };

    // ── 构造辅助（全部手工给值，不依赖 feat/review-model）──────

    fn counts(e: usize, w: usize, h: usize, i: usize) -> ReviewCounts {
        ReviewCounts {
            error: e,
            warning: w,
            hint: h,
            info: i,
            total: e + w + h + i,
        }
    }

    fn scene(chapter_no: usize, title: Option<&str>, scene_no: usize) -> ReviewSceneRef {
        ReviewSceneRef {
            id: format!("sc_{chapter_no}_{scene_no}"),
            title: title.map(String::from),
            chapter_id: format!("ch_{chapter_no}"),
            chapter_no,
            scene_no,
        }
    }

    fn issue(
        key: &str,
        severity: &str,
        rule_key: &str,
        rule_name: &str,
        message: &str,
        chapter_ids: &[&str],
    ) -> ReviewIssue {
        ReviewIssue {
            key: key.into(),
            severity: severity.into(),
            code: "code_x".into(),
            rule: Some("r1".into()),
            rule_key: rule_key.into(),
            rule_name: rule_name.into(),
            source: "src".into(),
            message: message.into(),
            entity: None,
            entity_name: None,
            fragment: None,
            structure: None,
            assertion: None,
            ignorable: severity != "error",
            ignore_blocker: None,
            time_related: false,
            scenes: Vec::new(),
            chapter_ids: chapter_ids.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    fn chapter(id: &str, title: &str, volume_order: u32, no: usize) -> ReviewChapter {
        ReviewChapter {
            id: id.into(),
            title: title.into(),
            volume_order,
            chapter_no: no,
            counts: ReviewCounts::default(),
            state: ReviewChapterState::Clean,
        }
    }

    fn volume(order: u32, name: &str) -> ReviewVolume {
        ReviewVolume {
            order,
            name: name.into(),
            counts: ReviewCounts::default(),
            chapter_count: 0,
        }
    }

    fn rule(id: &str, name: &str, advice: &str) -> ReviewRule {
        ReviewRule {
            id: id.into(),
            name: name.into(),
            advice: advice.into(),
            counts: ReviewCounts::default(),
        }
    }

    fn stats(counts: ReviewCounts, ignored: usize, unattributed: usize) -> ReviewStats {
        ReviewStats {
            counts,
            ignored,
            unattributed,
            chapter_count: 4,
            scene_count: 5,
            fragment_count: 20,
        }
    }

    /// 标准样例：两卷 + 未分卷；4 章；4 条问题（1 条跨卷、1 条无法归属）
    fn sample_overview() -> ReviewOverview {
        ReviewOverview {
            book_title: "雨夜行".into(),
            stats: stats(counts(2, 1, 1, 0), 1, 1),
            volumes: vec![volume(1, "北境"), volume(2, "南疆"), volume(0, "未分卷")],
            chapters: vec![
                chapter("ch_1", "雨夜", 1, 1),
                chapter("ch_2", "客栈", 1, 2),
                chapter("ch_3", "渡口", 2, 3),
                chapter("ch_4", "插曲", 0, 4),
            ],
            issues: vec![
                issue(
                    "k1",
                    "error",
                    "pov_missing",
                    "POV 缺失",
                    "场景缺少视角角色",
                    &["ch_1"],
                ),
                issue(
                    "k2",
                    "warning",
                    "orphan_ref",
                    "指代未锚定",
                    "指代无法落到实体",
                    &["ch_1", "ch_3"],
                ),
                issue(
                    "k3",
                    "hint",
                    "tense_mix",
                    "时态混用",
                    "同一场景出现两种时态",
                    &["ch_2"],
                ),
                issue("k4", "error", "rule_x", "孤儿断言", "断言的证据不存在", &[]),
            ],
            rules: vec![
                rule("pov_missing", "POV 缺失", "为场景设置视角角色"),
                rule("orphan_ref", "指代未锚定", "为指代补充出场锚点或建档"),
            ],
            warnings: Vec::new(),
        }
    }

    /// 行内未转义的 `|` 数（`\|` 不算）：合法表格行 = 列数 + 1
    fn unescaped_pipes(line: &str) -> usize {
        let mut n = 0;
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    chars.next(); // 被转义的字符不算分隔符
                }
                '|' => n += 1,
                _ => {}
            }
        }
        n
    }

    fn table_lines(md: &str, pipes: usize) -> Vec<&str> {
        md.lines()
            .filter(|l| l.starts_with('|') && unescaped_pipes(l) == pipes)
            .collect()
    }

    // ── 空书 ────────────────────────────────────────────────

    #[test]
    fn empty_book_renders_valid_report() {
        let overview = ReviewOverview::default();
        let md = render_report_markdown(&overview, None);

        assert!(md.contains("# 审稿报告"));
        assert!(md.contains("> 范围：全书（0 条）"));
        // 统计全 0
        assert!(md.contains("| 0 | 0 | 0 | 0 | 0 | 0 | 0 |"));
        assert!(md.contains("章节 0 · 场景 0 · 段落 0"));
        assert!(md.contains("暂无章节"));
        assert!(md.contains("暂无问题"));
        // 没有卷节也没有无法归属节
        assert!(!md.contains("### "));
        // 报告应以单个换行结尾，表格结构完整
        assert!(md.ends_with("暂无问题。\n"));
    }

    #[test]
    fn empty_book_with_title_still_renders() {
        let overview = ReviewOverview {
            book_title: "无题草稿".into(),
            ..ReviewOverview::default()
        };
        let md = render_report_markdown(&overview, None);
        assert!(md.contains("# 《无题草稿》审稿报告"));
        assert_eq!(
            report_filename(&overview.book_title, None),
            "审稿报告-无题草稿.md"
        );
    }

    // ── 全书报告结构 ────────────────────────────────────────

    #[test]
    fn full_report_structure_matches_overview() {
        let overview = sample_overview();
        let md = render_report_markdown(&overview, None);

        assert!(md.contains("# 《雨夜行》审稿报告"));
        assert!(md.contains("> 范围：全书（4 条）"));
        // 全书统计表：错误 2 · 警告 1 · 提示 1 · 信息 0 · 合计 4 · 已忽略 1 · 无法归属 1
        assert!(md.contains("| 2 | 1 | 1 | 0 | 4 | 1 | 1 |"));
        assert!(md.contains("章节 4 · 场景 5 · 段落 20"));
        assert!(md.contains("## 全书统计"));
        assert!(!md.contains("## 本范围统计"), "全书报告不应有本范围统计节");
        assert!(md.contains("## 问题分布"));
        assert!(md.contains("## 问题清单"));
    }

    #[test]
    fn issue_list_count_equals_total_for_full_report() {
        let overview = sample_overview();
        let md = render_report_markdown(&overview, None);

        // 问题清单条数 = stats.counts.total（模型口径不变量）
        let list = md.split("## 问题清单").nth(1).unwrap();
        let entries = list
            .lines()
            .filter(|l| l.starts_with("### ") && l.contains(". ["))
            .count();
        assert_eq!(entries, overview.stats.counts.total);
        assert_eq!(overview.stats.counts.total, 4);
    }

    #[test]
    fn volume_sums_cover_every_issue_at_least_once() {
        let overview = sample_overview();
        let md = render_report_markdown(&overview, None);

        // 各卷章表「合计」之和 ≥ 全书条数：跨章 / 跨卷问题按章重复计入
        let dist = md.split("## 问题分布").nth(1).unwrap();
        let dist = dist.split("## 问题清单").next().unwrap();
        // 章级合计按阅读序：ch1=2（k1+k2）、ch2=1（k3）、ch3=1（k2 跨卷重复计入）、ch4=0
        let sums: Vec<usize> = table_lines(dist, 7)
            .iter()
            .filter(|l| !l.contains("章节") && !l.contains("---")) // 跳过表头与分隔行
            .map(|l| l.split('|').nth(6).unwrap().trim().parse().unwrap())
            .collect();
        assert_eq!(sums, vec![2, 1, 1, 0]);
        // 各章合计之和 ≥ 全书条数：跨章问题按章重复计入（k2 计了两次）
        let total: usize = sums.iter().sum();
        assert!(total >= overview.stats.counts.total);
        assert_eq!(total, 4);
    }

    // ── 无法归属 ────────────────────────────────────────────

    #[test]
    fn unattributed_issue_only_in_its_section() {
        let overview = sample_overview();
        let md = render_report_markdown(&overview, None);

        assert!(md.contains("### 无法归属"));
        assert!(md.contains("无法归属章节的问题 1 条"));
        // 清单里该条的「位置」是固定文案，不挂任何卷章
        assert_eq!(md.matches("- 位置：无法归属章节").count(), 1);
        assert!(!md.contains("无法归属章节的问题 0 条"));
    }

    // ── 卷序与无问题章节 ────────────────────────────────────

    #[test]
    fn volumes_render_in_model_order_including_unassigned() {
        let overview = sample_overview();
        let md = render_report_markdown(&overview, None);

        let first = md.find("### 第一卷 · 北境").unwrap();
        let second = md.find("### 第二卷 · 南疆").unwrap();
        let last = md.find("### 未分卷").unwrap();
        assert!(first < second && second < last);
        // 未分卷的卷名与标签同名，标题不能再拼一遍（「### 未分卷 · 未分卷」）
        assert!(!md.contains("未分卷 · 未分卷"));
        assert!(md.contains("\n### 未分卷\n"));
    }

    /// 卷名自带「第…卷」时标题只渲染卷名（作者命名常含卷号，如「第一卷·渡口」），
    /// 普通卷名仍保持「标签 · 卷名」
    #[test]
    fn volume_title_skips_label_when_name_already_has_one() {
        // 自带卷号（两种常见写法）：只出卷名，不重复拼标签
        let mut overview = sample_overview();
        overview.volumes[0].name = "第一卷·渡口".into();
        overview.volumes[1].name = "第 2 卷 南疆".into();
        let md = render_report_markdown(&overview, None);
        assert!(md.contains("### 第一卷·渡口"));
        assert!(md.contains("### 第 2 卷 南疆"));
        assert!(!md.contains("第一卷 · 第一卷·渡口"));

        // 普通卷名（不带卷号）：保持「标签 · 卷名」
        let md = render_report_markdown(&sample_overview(), None);
        assert!(md.contains("### 第一卷 · 北境"));
        assert!(md.contains("### 第二卷 · 南疆"));
        // 「位置」行与分节标题同一口径：普通卷名时卷名段也是「标签 · 卷名」
        assert!(md.contains("- 位置：第一卷 · 北境 · 第1章 雨夜"));

        // 自带卷号的卷在「位置」行同样只出卷名
        let mut named = sample_overview();
        named.volumes[0].name = "第一卷·渡口".into();
        named.volumes[1].name = "第 2 卷 南疆".into();
        let md = render_report_markdown(&named, None);
        // k1 挂卷一的 ch_1；k2 跨卷（卷一 ch_1 + 卷二 ch_3），每章各一段
        assert!(md.contains("- 位置：第一卷·渡口 · 第1章 雨夜"));
        assert!(md.contains("- 位置：第一卷·渡口 · 第1章 雨夜；第 2 卷 南疆 · 第3章 渡口"));
        assert!(!md.contains("- 位置：第一卷 · 第1章"));
    }

    #[test]
    fn clean_chapters_listed_compactly() {
        let overview = sample_overview();
        let md = render_report_markdown(&overview, None);

        // ch_4 无问题：进表（0 计数）+ 紧凑点名
        assert!(md.contains("| 第4章 插曲 | 0 | 0 | 0 | 0 | 0 |"));
        assert!(md.contains("无问题的章节：第4章 插曲"));

        // 全部章都有问题时紧凑行不出现
        let mut full = sample_overview();
        full.issues.push(issue(
            "k5",
            "info",
            "rule_y",
            "节奏拖沓",
            "连续三场无推进",
            &["ch_4"],
        ));
        let md = render_report_markdown(&full, None);
        assert!(!md.contains("无问题的章节"));
    }

    // ── 筛选报告 ────────────────────────────────────────────

    #[test]
    fn filtered_report_lists_only_selected() {
        let overview = sample_overview();
        let selection = ReportSelection {
            issue_keys: vec!["k1".into(), "k3".into()],
        };
        let md = render_report_markdown(&overview, Some(&selection));

        // 范围行：2 条命中
        assert!(md.contains("> 范围：当前筛选结果（2 条，全书共 4 条）"));
        // 全书统计仍作背景
        assert!(md.contains("| 2 | 1 | 1 | 0 | 4 | 1 | 1 |"));
        // 本范围统计：错误 1 + 提示 1 = 合计 2；无法归属 0；已忽略沿用全书 1
        assert!(md.contains("## 本范围统计"));
        assert!(md.contains("| 1 | 0 | 1 | 0 | 2 | 1 | 0 |"));
        assert!(md.contains("> 已忽略一列沿用全书统计"));
        // 清单只有选中的两条
        let list = md.split("## 问题清单").nth(1).unwrap();
        let entries = list
            .lines()
            .filter(|l| l.starts_with("### ") && l.contains(". ["))
            .count();
        assert_eq!(entries, 2);
        assert!(md.contains("POV 缺失"));
        assert!(md.contains("时态混用"));
        assert!(!md.contains("指代未锚定"));
        assert!(!md.contains("孤儿断言"));
    }

    #[test]
    fn filtered_distribution_counts_scope_only() {
        let overview = sample_overview();
        let selection = ReportSelection {
            issue_keys: vec!["k2".into()], // 跨卷：ch1 与 ch3 各计一次
        };
        let md = render_report_markdown(&overview, Some(&selection));

        let dist = md.split("## 问题分布").nth(1).unwrap();
        let dist = dist.split("## 问题清单").next().unwrap();
        assert!(md.contains("> 范围：当前筛选结果（1 条，全书共 4 条）"));
        // ch1 与 ch3 各有一条本范围问题
        assert!(md.contains("| 第1章 雨夜 | 0 | 1 | 0 | 0 | 1 |"));
        assert!(md.contains("| 第3章 渡口 | 0 | 1 | 0 | 0 | 1 |"));
        assert!(table_lines(dist, 7)
            .iter()
            .any(|l| l.contains("第2章 客栈 | 0 | 0 | 0 | 0 | 0 |")));
        // 命名改为「本范围内无问题的章节」，按卷各自点名（ch2 在卷一节、ch4 在未分卷节）
        assert!(md.contains("本范围内无问题的章节：第2章 客栈"));
        assert!(md.contains("本范围内无问题的章节：第4章 插曲"));
        assert!(!md.contains("\n无问题的章节："));
    }

    #[test]
    fn filtered_zero_hits_renders_empty_scope() {
        let overview = sample_overview();
        let selection = ReportSelection { issue_keys: vec![] };
        let md = render_report_markdown(&overview, Some(&selection));

        assert!(md.contains("> 范围：当前筛选结果（0 条，全书共 4 条）"));
        assert!(md.contains("| 0 | 0 | 0 | 0 | 0 | 1 | 0 |")); // 已忽略仍是全书数字
        assert!(md.contains("暂无问题"));
        assert_eq!(
            report_filename(&overview.book_title, Some(0)),
            "审稿报告-雨夜行-筛选0条.md"
        );
    }

    #[test]
    fn filtered_missing_keys_are_counted_and_noted() {
        let overview = sample_overview();
        let selection = ReportSelection {
            issue_keys: vec!["k1".into(), "gone_1".into(), "gone_2".into()],
        };
        let md = render_report_markdown(&overview, Some(&selection));

        assert!(md.contains("> 范围：当前筛选结果（1 条，全书共 4 条；另有 2 条导出时已不存在）"));
        // 清单只列仍存在的 1 条
        let list = md.split("## 问题清单").nth(1).unwrap();
        let entries = list
            .lines()
            .filter(|l| l.starts_with("### ") && l.contains(". ["))
            .count();
        assert_eq!(entries, 1);

        // 全部命中时不写「另有」
        let full = ReportSelection {
            issue_keys: vec!["k1".into(), "k2".into(), "k3".into(), "k4".into()],
        };
        let md = render_report_markdown(&overview, Some(&full));
        assert!(md.contains("> 范围：当前筛选结果（4 条，全书共 4 条）"));
        assert!(!md.contains("已不存在"));
    }

    #[test]
    fn filtered_count_equals_hit_keys() {
        let overview = sample_overview();
        let keys = vec!["k2".into(), "k4".into(), "gone".into()];
        let selection = ReportSelection { issue_keys: keys };
        let md = render_report_markdown(&overview, Some(&selection));
        let list = md.split("## 问题清单").nth(1).unwrap();
        let entries = list
            .lines()
            .filter(|l| l.starts_with("### ") && l.contains(". ["))
            .count();
        assert_eq!(entries, 2); // k2 + k4（k4 无法归属也照列）
    }

    // ── 转义 ────────────────────────────────────────────────

    #[test]
    fn escapes_keep_tables_and_text_safe() {
        let mut overview = sample_overview();
        overview.book_title = "雨|夜".into();
        overview.volumes[0].name = "北境<一>".into();
        overview.chapters[0].title = "雨夜|下\n暴雨".into();
        overview.issues[0].message = "场景缺少<视角> *角色*".into();
        overview.rules[0].advice = "设置|视角".into();

        let md = render_report_markdown(&overview, None);

        // 特殊字符全部转义、换行压成空格
        assert!(md.contains("# 《雨\\|夜》审稿报告"));
        assert!(md.contains("第1章 雨夜\\|下 暴雨"));
        assert!(md.contains("场景缺少\\<视角\\> \\*角色\\*"));
        assert!(md.contains("设置\\|视角"));
        assert!(!md.contains('\n') || md.lines().all(|l| !l.contains("<视角>")));

        // 六列表格数据行恰好 7 个未转义竖线：标题再长也不破表
        let dist = md.split("## 问题分布").nth(1).unwrap();
        let dist = dist.split("## 问题清单").next().unwrap();
        for line in table_lines(dist, 7) {
            assert_eq!(unescaped_pipes(line), 7, "行 {line} 竖线数应等于 7");
        }
        // 全书统计表 7 列 → 8 个竖线
        let stat_table = md.split("## 全书统计").nth(1).unwrap();
        let stat_table = stat_table.split("## ").next().unwrap();
        for line in table_lines(stat_table, 8) {
            assert_eq!(unescaped_pipes(line), 8);
        }
    }

    #[test]
    fn unknown_severity_is_not_counted() {
        let mut overview = ReviewOverview::default();
        overview
            .issues
            .push(issue("k1", "fatal", "rule", "规则", "消息", &["ch_1"]));
        let counts = sum_counts(&overview.issues.iter().collect::<Vec<_>>());
        assert_eq!(counts.total, 0, "未知级别不计入合计（保持四档之和）");
    }

    // ── 确定性 ──────────────────────────────────────────────

    #[test]
    fn rendering_is_deterministic() {
        let overview = sample_overview();
        let selection = ReportSelection {
            issue_keys: vec!["k1".into(), "k2".into()],
        };
        let a = render_report_markdown(&overview, Some(&selection));
        let b = render_report_markdown(&overview, Some(&selection));
        assert_eq!(a, b);
        let c = render_report_markdown(&overview, None);
        let d = render_report_markdown(&overview, None);
        assert_eq!(c, d);
    }

    // ── 问题清单位置 / 场景 / 实体 / 建议 ──────────────────

    #[test]
    fn issue_entries_render_location_scenes_entity_advice() {
        let mut overview = sample_overview();
        overview.issues[1].scenes = vec![scene(1, Some("渡口"), 1), scene(3, None, 2)];
        overview.issues[1].entity_name = Some("林风".into());
        // rule_x 没有 rules 记录 → 无建议行；tense_mix 建议为空 → 也无建议行
        let selection = ReportSelection {
            issue_keys: vec!["k2".into(), "k3".into()],
        };
        let md = render_report_markdown(&overview, Some(&selection));

        // 跨章位置逐个列
        assert!(md.contains("- 位置：第一卷 · 北境 · 第1章 雨夜；第二卷 · 南疆 · 第3章 渡口"));
        // 场景：有标题用标题，无标题回退「未命名场景」
        assert!(md.contains("- 场景：第1章 · 渡口（第1场）；第3章 · 未命名场景（第2场）"));
        assert!(md.contains("- 涉及实体：林风"));
        assert!(md.contains("- 说明：指代无法落到实体"));
        assert!(md.contains("- 建议：为指代补充出场锚点或建档"));
        // 建议缺失（无规则记录 / 建议为空）不列建议行
        let k3_block = md
            .split("### 2.")
            .nth(1)
            .unwrap()
            .split("### ")
            .next()
            .unwrap();
        assert!(!k3_block.contains("- 建议"));
    }

    // ── 文件名 ──────────────────────────────────────────────

    #[test]
    fn filename_filters_illegal_characters() {
        assert_eq!(report_filename("雨:夜*行?", None), "审稿报告-雨_夜_行_.md");
        assert_eq!(
            report_filename("a/b\\c\"d<e>f|g", None),
            "审稿报告-a_b_c_d_e_f_g.md"
        );
    }

    #[test]
    fn filename_uses_scope_suffix_for_filtered_reports() {
        assert_eq!(
            report_filename("雨夜行", Some(3)),
            "审稿报告-雨夜行-筛选3条.md"
        );
    }

    #[test]
    fn filename_falls_back_without_book_title() {
        assert_eq!(report_filename("", None), "审稿报告.md");
        assert_eq!(report_filename("   ", Some(2)), "审稿报告-筛选2条.md");
        assert_eq!(report_filename("|*?", None), "审稿报告-___.md"); // 非法字符替换后非空，不触发回退
    }

    // ── 中文卷号 ────────────────────────────────────────────

    #[test]
    fn cn_number_covers_common_volume_orders() {
        assert_eq!(cn_number(1), "一");
        assert_eq!(cn_number(9), "九");
        assert_eq!(cn_number(10), "十");
        assert_eq!(cn_number(11), "十一");
        assert_eq!(cn_number(20), "二十");
        assert_eq!(cn_number(21), "二十一");
        assert_eq!(cn_number(100), "一百");
        assert_eq!(cn_number(101), "一百零一");
        assert_eq!(cn_number(110), "一百一十");
        assert_eq!(cn_number(1210), "一千二百一十");
    }

    #[test]
    fn volume_label_handles_unassigned() {
        assert_eq!(volume_label(0), "未分卷");
        assert_eq!(volume_label(3), "第三卷");
    }

    // ── 规模 ────────────────────────────────────────────────

    /// 大书 + 全量筛选在预算内完成：键收进 HashSet 后是 O(n + m)。变异实测
    /// （Apple Silicon debug 构建）：HashSet 版 ~85ms，退回 Vec 线性 contains
    /// ~1.15s（每次命中平均扫到键表中部，期望比较次数 ≈ n×m/2，全量与半量
    /// 相近，所以不随键数翻倍）。阈值 1000ms：HashSet 版留 10 倍余量，CI
    /// 共享 runner 慢 5 倍仍 < 750ms；Vec 退化版本机已过线、CI 更慢，稳定失败
    #[test]
    fn large_report_renders_within_budget() {
        use std::time::{Duration, Instant};

        let volumes: Vec<ReviewVolume> = (1..=100)
            .map(|order| volume(order, &format!("第{order}卷")))
            .collect();
        let chapters: Vec<ReviewChapter> = (0..20_000usize)
            .map(|i| {
                chapter(
                    &format!("ch_{i:05}"),
                    &format!("第{}章", i + 1),
                    (i / 200) as u32 + 1,
                    i + 1,
                )
            })
            .collect();
        let issues: Vec<ReviewIssue> = (0..20_000usize)
            .map(|i| {
                issue(
                    &format!("k{i:05}"),
                    ["error", "warning", "hint", "info"][i % 4],
                    "pov_missing",
                    "POV 缺失",
                    "场景缺少视角角色",
                    &[&format!("ch_{i:05}")],
                )
            })
            .collect();
        let overview = ReviewOverview {
            book_title: "大书".into(),
            stats: ReviewStats {
                counts: counts(5_000, 5_000, 5_000, 5_000),
                chapter_count: 20_000,
                ..Default::default()
            },
            volumes,
            chapters,
            issues,
            ..Default::default()
        };
        // 全量筛选（2 万键）：Vec 版的比较次数随键数线性放大，全量比半量
        // 慢约 4 倍，而 HashSet 版只是多收 1 万个键
        let selection = ReportSelection {
            issue_keys: (0..20_000usize).map(|i| format!("k{i:05}")).collect(),
        };

        let start = Instant::now();
        let md = render_report_markdown(&overview, Some(&selection));
        let elapsed = start.elapsed();
        println!("render_report_markdown：2 万条问题筛 2 万键，耗时 {elapsed:?}");

        assert!(md.contains("> 范围：当前筛选结果（20000 条，全书共 20000 条）"));
        // 清单条数 = 命中数（条目标题形如「### 1. [错误] …」）
        let list = md.split("## 问题清单").nth(1).unwrap();
        let entries = list
            .lines()
            .filter(|l| l.starts_with("### ") && l.contains(". ["))
            .count();
        assert_eq!(entries, 20_000);
        // 阈值取 1000ms：本机正常 ~85ms（10 倍余量），CI 慢 5 倍仍在 750ms 内；
        // Vec 退化版本机实测 ~1.15s 已过线，CI 更慢，稳定失败
        assert!(
            elapsed < Duration::from_millis(1000),
            "渲染耗时超出预算（debug 构建）：{elapsed:?}"
        );
    }
}

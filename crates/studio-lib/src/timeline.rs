//! 时间线工具 — 纪元加载与锚点序数解析，
//! 以及全书时间线的排布语义（步进分类、倒叙标记、时间诊断归类）。
//!
//! 设计要点：检查靠拓扑序与间隔，历法只管比较与展示。
//! - 纯数字锚（1023 / 1023-9-15）视为单一纪元（era 0）
//! - 历法标签锚（"灵历3217年"）按 worldview/timeline.toml 的 eras 位置折算序数
//! - 解析不了的标签是合法数据（只展示不比较），返回 None 而非报错
//!
//! 编译的时间线检查（`compile::check_timeline_conflicts`）、场景索引
//! （[`crate::scene_index`]）、CLI 与 Agent 工具都从这里取序数与判定阈值——
//! 时间比较只有这一套实现，桌面端前端只对这里给出的序数做整数比较。

use serde::{Deserialize, Serialize};
use story_project_format::{ProjectPaths, WorldviewSectionFile};

/// 纪元跨度基数：每个纪元预留 10_000 个年份的序数空间——年份数值 < 10_000 时
/// 跨纪元比较恒正确（再大的年份会越进下一个纪元的区间）
pub const ERA_SPAN: i64 = 100_000_000;

/// 从 worldview/timeline.toml 读取有序纪元表（文件缺失/解析失败返回空表）
pub fn load_eras(paths: &ProjectPaths) -> Vec<String> {
    let Ok(content) = std::fs::read_to_string(paths.worldview_timeline_toml()) else {
        return Vec::new();
    };
    story_project_format::TimelineFile::from_toml_str(&content)
        .map(|t| t.eras)
        .unwrap_or_default()
}

/// 把时间锚解析为可比较序数。
///
/// - `1023` / `1023-9` / `1023-9-15` / `1023年9月15日` → 单纪元数值
/// - `灵历3217` / `灵历3217-9` / `灵历3217年9月15日` → 纪元位置 × 跨度 + 年月日
/// - 其余（"某年""很久以前"等模糊描述）→ None（合法，仅展示）
pub fn anchor_ordinal(anchor: &str, eras: &[String]) -> Option<i64> {
    let t = anchor.trim();
    if t.is_empty() {
        return None;
    }

    // 纯数字形态 → 单纪元
    if t.starts_with(|c: char| c.is_ascii_digit()) {
        return ymd_ordinal(t, 0);
    }

    // 纪元前缀形态：最长纪元名优先（防"灵历"与"灵历新"前缀互撞）
    let matched = eras
        .iter()
        .enumerate()
        .filter_map(|(idx, era)| t.strip_prefix(era.as_str()).map(|rest| (idx, era, rest)))
        .max_by_key(|(_, era, _)| era.chars().count());

    if let Some((era_idx, _era, rest)) = matched {
        return ymd_ordinal(rest, era_idx as i64);
    }

    None
}

/// `year[-month[-day]]` 与其中文写法（"1023年9月15日"）→ 序数。
/// 容忍「年」「月」字、分隔符与无数字后缀
/// （"1025年春"按 1025 年计，季节词暂不参与比较）
fn ymd_ordinal(s: &str, era_idx: i64) -> Option<i64> {
    let year_str = leading_num(s)?;
    let year: i64 = year_str.parse().ok()?;
    let after_year = trim_seps(
        s[year_str.len()..]
            .trim_start_matches(' ')
            .trim_start_matches('年'),
    );
    let month_str = leading_num(after_year);
    let month: i64 = month_str.as_ref().and_then(|m| m.parse().ok()).unwrap_or(0);
    // 月后要剥「月」字再读日："3217年9月15日" 此前读不到日，与 "3217年9月" 同序数
    let after_month = month_str
        .map(|m| {
            after_year[m.len()..]
                .trim_start_matches(' ')
                .trim_start_matches('月')
        })
        .map(trim_seps)
        .unwrap_or(after_year);
    let day: i64 = leading_num(after_month)
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    Some(era_idx * ERA_SPAN + year * YEAR_DIGITS + month * 100 + day)
}

/// 年月日之间的分隔符（可有可无）
fn trim_seps(s: &str) -> &str {
    s.trim_start_matches([' ', '\t', '-', '/', '.', '／'])
}

/// 开头的连续数字段
fn leading_num(s: &str) -> Option<String> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

/// 加载项目纪元表并解析锚点（工具层便捷组合）
pub fn resolve_anchor(paths: &ProjectPaths, anchor: &str) -> Option<i64> {
    anchor_ordinal(anchor, &load_eras(paths))
}

// ============================================================================
// 时间线语义 — 序数刻度 / 跨度 / 倒叙标记 / 步进 / 诊断归类
// ============================================================================

/// 序数里「年」的位宽：序数 = 纪元 × [`ERA_SPAN`] + 年 × 10_000 + 月 × 100 + 日
const YEAR_DIGITS: i64 = 10_000;
/// 近似天数换算：每月按 30 天、每年按 360 天（与间隔核对同口径，只用于量级判断）
pub const DAYS_PER_MONTH: i64 = 30;
pub const DAYS_PER_YEAR: i64 = 360;
/// 「时间跨度较大」的判定阈值（天）：相邻可比场景相隔一年及以上。
/// 只是叙事结构提示，不是诊断——倒叙与跳时间都是合法写法。
pub const LARGE_JUMP_DAYS: i64 = DAYS_PER_YEAR;

/// 数值锚 → 单纪元序数，与 [`anchor_ordinal`] 对纯数字锚的折算同一刻度
/// （纪元 0）。编译的时间线检查与场景索引共用这一处，不各算一套。
pub fn numeric_ordinal(year: i32, month: Option<u8>, day: Option<u8>) -> i64 {
    year as i64 * YEAR_DIGITS + month.unwrap_or(0) as i64 * 100 + day.unwrap_or(0) as i64
}

/// 序数 → (纪元序号, 年, 月, 日)。只对非负序数有意义：历法标签锚解析出的
/// 年份恒为非负，负年份数值锚请直接用字段值，不要走这里反推。
pub fn ordinal_parts(ord: i64) -> (i64, i64, u8, u8) {
    let era = ord.div_euclid(ERA_SPAN);
    let rest = ord.rem_euclid(ERA_SPAN);
    let year = rest / YEAR_DIGITS;
    let tail = rest % YEAR_DIGITS;
    (era, year, (tail / 100) as u8, (tail % 100) as u8)
}

/// 序数各分量 → 近似天数（每个纪元按 10_000 年计，跨纪元仍可比）
pub fn approx_days(era: i64, year: i64, month: i64, day: i64) -> i64 {
    era * (ERA_SPAN / YEAR_DIGITS) * DAYS_PER_YEAR
        + year * DAYS_PER_YEAR
        + month * DAYS_PER_MONTH
        + day
}

/// 时间跨度的人话表述：`15 天` / `约 3 个月` / `约 10 年`
pub fn format_span(days: i64) -> String {
    let abs = days.abs();
    if abs >= DAYS_PER_YEAR {
        format!("约 {} 年", (abs + DAYS_PER_YEAR / 2) / DAYS_PER_YEAR)
    } else if abs >= DAYS_PER_MONTH {
        format!("约 {} 个月", (abs + DAYS_PER_MONTH / 2) / DAYS_PER_MONTH)
    } else {
        format!("{abs} 天")
    }
}

/// 倒叙 / 插叙标记：场景标题或叙事功能含回忆类字样。
///
/// 编译的时间线检查据此豁免「叙事时间倒流」提示，时间线视图据此把时间回退
/// 显示为叙事结构提示而不是问题——两处共用同一份标记，结论不会打架。
pub fn is_flashback_scene(title: Option<&str>, function: Option<&str>) -> bool {
    const MARKERS: [&str; 9] = [
        "回忆",
        "闪回",
        "倒叙",
        "插叙",
        "往事",
        "当年",
        "多年前",
        "多年后",
        "flashback",
    ];
    let hay = format!(
        "{} {}",
        title.unwrap_or_default(),
        function.unwrap_or_default()
    )
    .to_lowercase();
    MARKERS.iter().any(|m| hay.contains(m))
}

/// 与故事时间相关的诊断码。时间线视图只挂接这些码的问题；是否真的在报告
/// 由编译结果决定（规则关闭、单条忽略都已在编译结果里生效）。
pub const TIME_DIAGNOSTIC_CODES: &[&str] = &[
    "scene_time_regression",
    "time_anchor_mismatch",
    "time_gap_mismatch",
    "dead_character_revived",
    "age_inconsistency",
    "validity_window_illegal",
];

/// 诊断码是否属于故事时间相关的问题
pub fn is_time_diagnostic(code: &str) -> bool {
    TIME_DIAGNOSTIC_CODES.contains(&code)
}

/// 阅读序上相邻可比场景之间的时间关系
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepKind {
    /// 阅读序上第一个可比时间的场景（之前没有参照）
    First,
    /// 时间向前推进
    Forward,
    /// 时间回退
    Backward,
    /// 与参照场景同一时间
    Same,
    /// 本场景时间未知或无法比较（不改变后续场景的参照）
    Unknown,
}

/// 步进分类的输入：一个场景的可比时间与倒叙标记
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepInput<'a> {
    pub id: &'a str,
    /// 可比较序数（None = 未设置或无法可靠比较）
    pub ordinal: Option<i64>,
    /// 近似天数（与 ordinal 同起同落）
    pub days: Option<i64>,
    pub flashback: bool,
}

/// 一个场景相对「阅读序在先的最近一个可比场景」的时间步
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeStep {
    pub kind: StepKind,
    /// 参照场景的 ID（first 时为 None；unknown 时沿用之前的参照）
    pub prev: Option<String>,
    /// 与参照场景的近似间隔（负数 = 回退），first / unknown 时为 None
    pub approx_days: Option<i64>,
    /// 间隔达到 [`LARGE_JUMP_DAYS`]
    pub large: bool,
    /// 时间回退已被标注为倒叙 / 插叙（叙事结构提示，不是问题）
    pub narrative: bool,
}

/// 步进分类。`prev` 是上一次分类返回的参照；本场景时间不可比时不改变参照
/// （未设时间的场景被跳过，而不是把「未知」当成新的基准）。
///
/// 返回 (本场景的时间步, 下一步的参照)。
pub fn classify_step<'a>(
    prev: Option<&'a StepInput<'a>>,
    cur: &'a StepInput<'a>,
) -> (TimeStep, Option<&'a StepInput<'a>>) {
    let unknown = TimeStep {
        kind: StepKind::Unknown,
        prev: prev.map(|p| p.id.to_string()),
        approx_days: None,
        large: false,
        narrative: false,
    };
    let (Some(ord), Some(days)) = (cur.ordinal, cur.days) else {
        return (unknown, prev);
    };
    let Some(p) = prev else {
        return (
            TimeStep {
                kind: StepKind::First,
                prev: None,
                approx_days: None,
                large: false,
                narrative: false,
            },
            Some(cur),
        );
    };
    let (Some(p_ord), Some(p_days)) = (p.ordinal, p.days) else {
        return (unknown, prev);
    };
    let span = days - p_days;
    let step = if ord == p_ord {
        TimeStep {
            kind: StepKind::Same,
            prev: Some(p.id.to_string()),
            approx_days: Some(0),
            large: false,
            narrative: false,
        }
    } else if ord < p_ord {
        TimeStep {
            kind: StepKind::Backward,
            prev: Some(p.id.to_string()),
            approx_days: Some(span),
            large: span.abs() >= LARGE_JUMP_DAYS,
            // 回退落在倒叙 / 插叙场景上，或离开一段倒叙回到主线：都是叙事结构
            narrative: cur.flashback || p.flashback,
        }
    } else {
        TimeStep {
            kind: StepKind::Forward,
            prev: Some(p.id.to_string()),
            approx_days: Some(span),
            large: span >= LARGE_JUMP_DAYS,
            narrative: false,
        }
    };
    (step, Some(cur))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ERAS: &[&str] = &["创世", "灵历", "开元"];

    fn eras() -> Vec<String> {
        ERAS.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn numeric_anchors_compare() {
        assert!(
            anchor_ordinal("1023", &eras()).unwrap() < anchor_ordinal("1024", &eras()).unwrap()
        );
        assert!(
            anchor_ordinal("1023-3", &eras()).unwrap()
                < anchor_ordinal("1023-9-15", &eras()).unwrap()
        );
    }

    #[test]
    fn era_anchors_compare_across_eras() {
        let e = eras();
        let a = anchor_ordinal("灵历3217", &e).unwrap();
        let b = anchor_ordinal("灵历3218", &e).unwrap();
        let c = anchor_ordinal("开元1", &e).unwrap();
        let d = anchor_ordinal("创世999", &e).unwrap();
        assert!(a < b, "同纪元按年比");
        assert!(b < c, "后纪元整体晚于前纪元");
        assert!(d < a, "首纪元早于后续纪元");
        assert_eq!(
            anchor_ordinal("灵历3217年", &e),
            Some(a),
            "中文年号后缀容忍"
        );
        assert!(
            anchor_ordinal("灵历3217-9", &e).unwrap() > a,
            "纪元内月日放大"
        );
    }

    #[test]
    fn fuzzy_anchors_are_none_not_error() {
        let e = eras();
        assert_eq!(anchor_ordinal("某年", &e), None);
        assert_eq!(anchor_ordinal("很久以前", &e), None);
        assert_eq!(anchor_ordinal("不存在的纪元5", &e), None);
        assert_eq!(anchor_ordinal("开元三年", &e), None, "中文数字年暂不支持");
    }

    #[test]
    fn anchor_ordinals_cover_numeric_and_era_labels() {
        let eras = vec!["创世".to_string(), "灵历".to_string()];
        assert!(
            anchor_ordinal("1024-5-3", &eras).unwrap()
                < anchor_ordinal("1024-5-10", &eras).unwrap()
        );
        assert!(
            anchor_ordinal("灵历3217", &eras).unwrap() > anchor_ordinal("创世9999", &eras).unwrap()
        );
        assert_eq!(anchor_ordinal("某个雨夜", &eras), None, "模糊锚不比较");
    }

    /// 各种写法折算到同一序数：连字符、中文年月日、带空格
    #[test]
    fn anchor_spellings_agree_on_one_ordinal() {
        let e = eras();
        let dashed = anchor_ordinal("灵历3217-9-15", &e).unwrap();
        assert_eq!(anchor_ordinal("灵历3217年9月15日", &e), Some(dashed));
        assert_eq!(anchor_ordinal("灵历3217年9月15", &e), Some(dashed));
        assert_eq!(anchor_ordinal("灵历3217 年 9 月 15 日", &e), Some(dashed));
        assert_eq!(
            anchor_ordinal("1023年9月15日", &e),
            anchor_ordinal("1023-9-15", &e)
        );
        // 同月不同日不再被当成同一时间
        assert!(
            anchor_ordinal("灵历3217年9月10日", &e).unwrap() < dashed,
            "日参与比较"
        );
        // 没有日：月精度；季节词仍不参与
        assert_eq!(
            anchor_ordinal("灵历3217年9月", &e),
            anchor_ordinal("灵历3217-9", &e)
        );
        assert_eq!(anchor_ordinal("1025年春", &e), anchor_ordinal("1025", &e));
        assert_eq!(anchor_ordinal("1025 年", &e), anchor_ordinal("1025", &e));
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    fn pt(id: &str, ordinal: Option<i64>, days: Option<i64>, flashback: bool) -> StepInput<'_> {
        StepInput {
            id,
            ordinal,
            days,
            flashback,
        }
    }

    /// 数值锚与文本锚同一刻度：`1023-9-15` 折算出的序数等于字段的直接折算
    #[test]
    fn numeric_ordinal_matches_text_anchor() {
        assert_eq!(
            numeric_ordinal(1023, Some(9), Some(15)),
            anchor_ordinal("1023-9-15", &[]).unwrap()
        );
        assert_eq!(numeric_ordinal(1023, None, None), 1023 * 10_000);
        assert_eq!(
            ordinal_parts(
                anchor_ordinal("灵历3217-9-15", &["创世".to_string(), "灵历".to_string()]).unwrap()
            ),
            (1, 3217, 9, 15)
        );
    }

    /// 跨度表述：天 / 月 / 年三档
    #[test]
    fn span_labels() {
        assert_eq!(format_span(0), "0 天");
        assert_eq!(format_span(15), "15 天");
        assert_eq!(format_span(-15), "15 天");
        assert_eq!(format_span(75), "约 3 个月");
        assert_eq!(format_span(3600), "约 10 年");
    }

    /// 倒叙标记：标题 / 功能任一命中，英文不区分大小写
    #[test]
    fn flashback_markers() {
        assert!(is_flashback_scene(Some("闪回：三年前"), None));
        assert!(is_flashback_scene(None, Some("插叙")));
        assert!(is_flashback_scene(None, Some("Flashback")));
        assert!(!is_flashback_scene(Some("雨夜"), Some("高潮")));
    }

    /// 步进：首个可比 → 前进 → 回退（倒叙豁免为叙事提示）→ 同一时间；
    /// 未知时间不改变参照，下一步仍与之前的可比场景比较
    #[test]
    fn steps_classify_against_previous_comparable() {
        let a = pt("a", Some(100), Some(10), false);
        let unknown = pt("u", None, None, false);
        let b = pt("b", Some(300), Some(30), false);
        let c = pt("c", Some(100), Some(10), false);
        let d = pt("d", Some(100), Some(10), true);

        let (s0, r0) = classify_step(None, &a);
        assert_eq!(s0.kind, StepKind::First);
        assert!(std::ptr::eq(r0.unwrap(), &a));

        // 未知：参照不变
        let (su, ru) = classify_step(r0, &unknown);
        assert_eq!(su.kind, StepKind::Unknown);
        assert_eq!(su.prev.as_deref(), Some("a"));
        assert!(std::ptr::eq(ru.unwrap(), &a));

        let (sb, rb) = classify_step(ru, &b);
        assert_eq!(sb.kind, StepKind::Forward);
        assert_eq!(sb.prev.as_deref(), Some("a"));
        assert_eq!(sb.approx_days, Some(20));
        assert!(!sb.large);

        let (sc, rc) = classify_step(rb, &c);
        assert_eq!(sc.kind, StepKind::Backward);
        assert_eq!(sc.approx_days, Some(-20));
        assert!(!sc.narrative, "未标注倒叙的回退不是叙事提示");

        let (sd, rd) = classify_step(rc, &d);
        assert_eq!(sd.kind, StepKind::Same);
        assert_eq!(sd.prev.as_deref(), Some("c"));

        // 回退到倒叙场景：叙事结构提示
        let e = pt("e", Some(50), Some(5), true);
        let (se, _) = classify_step(rd, &e);
        assert_eq!(se.kind, StepKind::Backward);
        assert!(se.narrative);

        // 大跨度
        let far = pt(
            "far",
            Some(100 + 360 * 10_000 / 100),
            Some(10 + 3600),
            false,
        );
        let (sf, _) = classify_step(Some(&a), &far);
        assert_eq!(sf.kind, StepKind::Forward);
        assert!(sf.large);
    }

    /// 时间诊断码归类
    #[test]
    fn time_diagnostic_codes() {
        assert!(is_time_diagnostic("scene_time_regression"));
        assert!(is_time_diagnostic("age_inconsistency"));
        assert!(!is_time_diagnostic("orphan_pov_target"));
    }
}

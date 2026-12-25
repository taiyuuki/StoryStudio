//! 时间线工具 — 纪元加载与锚点序数解析，
//! 以及全书时间线的排布语义（步进分类、倒叙标记、时间诊断归类）。
//!
//! 设计要点：检查靠拓扑序与间隔，历法只管比较与展示。
//! - 纯数字锚（1023 / 1023-9-15）视为单一纪元（era 0）
//! - 历法标签锚（"灵历3217年"）按 worldview/timeline.toml 的 eras 位置折算序数
//! - 解析不了的标签是合法数据（只展示不比较），返回 None 而非报错
//!
//! 编译的时间线检查（`compile::check_timeline_conflicts`）、场景索引
//! （[`crate::scene_index`]）、CLI 与 Agent 工具都从这里取序数、精度、范围与判定
//! 阈值——时间比较只有这一套实现；桌面端前端镜像同一套范围判定
//! （`app/src/stores/timeline.ts`，用例钉在本模块的输出上）。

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
///
/// 只管排序与分组。要判先后、算间隔，用 [`ComparableTime::anchor`]——精度与范围
/// 从解析出的年月日直接算，不要拿序数反推
pub fn anchor_ordinal(anchor: &str, eras: &[String]) -> Option<i64> {
    ComparableTime::anchor(anchor, eras).map(|t| t.ordinal)
}

/// 时间锚 → (纪元序号, 年, 月, 日)：直接取解析出的数字。月、日为 0 表示没有写到那一级
fn anchor_ymd(anchor: &str, eras: &[String]) -> Option<(i64, i64, i64, i64)> {
    let t = anchor.trim();
    if t.is_empty() {
        return None;
    }

    // 纯数字形态 → 单纪元
    if t.starts_with(|c: char| c.is_ascii_digit()) {
        return ymd_parts(t, 0);
    }

    // 纪元前缀形态：最长纪元名优先（防"灵历"与"灵历新"前缀互撞）
    let matched = eras
        .iter()
        .enumerate()
        .filter_map(|(idx, era)| t.strip_prefix(era.as_str()).map(|rest| (idx, era, rest)))
        .max_by_key(|(_, era, _)| era.chars().count());

    matched.and_then(|(era_idx, _era, rest)| ymd_parts(rest, era_idx as i64))
}

/// `year[-month[-day]]` 与其中文写法（"1023年9月15日"）→ (纪元序号, 年, 月, 日)。
/// 容忍「年」「月」字、分隔符与无数字后缀
/// （"1025年春"按 1025 年计，季节词暂不参与比较）
fn ymd_parts(s: &str, era_idx: i64) -> Option<(i64, i64, i64, i64)> {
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
    Some((era_idx, year, month, day))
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

/// 把天数说成「约 N 个月 / 约 N 年」时的取整口径。只管文案，不参与比较：
/// 相隔多少天本身按日历算（见 [`TimeRange`]）
pub const DAYS_PER_MONTH: i64 = 30;
pub const DAYS_PER_YEAR: i64 = 360;

/// 「时间跨度较大」的判定阈值（天）：相邻可比场景至少相隔约一年。
/// 只是叙事结构提示，不是诊断——倒叙与跳时间都是合法写法。
pub const LARGE_JUMP_DAYS: i64 = DAYS_PER_YEAR;

/// 数值时间的月、日收拢成规范形态：没有月（None 或 0）就不看日。手改 structure.toml
/// 写出「2025 年 0 月 15 日」时按整年算——排序、范围、精度、展示标签都取这一份，
/// 场景索引与编译检查不会一个说「到日」、一个说「到年」
pub fn normalize_ymd(month: Option<u8>, day: Option<u8>) -> (Option<u8>, Option<u8>) {
    let month = month.filter(|m| *m > 0);

    (month, day.filter(|d| *d > 0).filter(|_| month.is_some()))
}

/// 数值锚 → 单纪元序数，与 [`anchor_ordinal`] 对纯数字锚的折算同一刻度
/// （纪元 0）。只管排序与分组；先后与间隔用 [`ComparableTime::numeric`]
pub fn numeric_ordinal(year: i32, month: Option<u8>, day: Option<u8>) -> i64 {
    ComparableTime::numeric(year, month, day).ordinal
}

/// 一个可比时间落到序数刻度上的完整结果：精度、排序序数、覆盖范围。
///
/// 场景索引、编译的时间线检查、CLI 与 Agent 工具都从这里取：三者由同一份
/// (纪元, 年, 月, 日) 直接算出。不要先算序数再拿序数反推年月日——序数只是
/// 「纪元位 + 年 × 10_000 + 月 × 100 + 日」的拼数，负年份、出界的月日一反推就
/// 走样（负年份折进别的纪元，100 个月进位成下一年），同一份数据会算出两个范围
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComparableTime {
    /// 作者写到了哪一级：年 / 月 / 日
    pub precision: crate::scene_index::TimePrecisionInfo,
    /// 排序与分组用的序数
    pub ordinal: i64,
    /// 先后关系与间隔按它算
    pub range: TimeRange,
}

impl ComparableTime {
    /// (纪元序号, 年, 月, 日) → 精度、序数、范围。月、日为 0 表示作者没有写到那一级；
    /// 月、日出界时范围按边界收拢（见 [`TimeRange::from_parts`]），序数照原数排
    pub fn from_ymd(era: i64, year: i64, month: i64, day: i64) -> Self {
        let precision = if month == 0 {
            crate::scene_index::TimePrecisionInfo::Year
        } else if day == 0 {
            crate::scene_index::TimePrecisionInfo::Month
        } else {
            crate::scene_index::TimePrecisionInfo::Day
        };
        Self {
            precision,
            ordinal: era * ERA_SPAN + year * YEAR_DIGITS + month * 100 + day,
            range: TimeRange::from_parts(era, year, month, day),
        }
    }

    /// 数值时间（structure.toml 的 `year` / `month` / `day`）：单纪元
    pub fn numeric(year: i32, month: Option<u8>, day: Option<u8>) -> Self {
        let (month, day) = normalize_ymd(month, day);

        Self::from_ymd(
            0,
            year as i64,
            month.unwrap_or(0) as i64,
            day.unwrap_or(0) as i64,
        )
    }

    /// 时间锚（`1023-9-15` / `灵历3217年9月15日`）；解析不了的标签返回 None
    pub fn anchor(anchor: &str, eras: &[String]) -> Option<Self> {
        anchor_ymd(anchor, eras)
            .map(|(era, year, month, day)| Self::from_ymd(era, year, month, day))
    }
}

/// 一个可比时间在时间轴上覆盖的范围：闭区间，单位是绝对日序号。
///
/// 到日的时间是一个时刻（`start == end`）；只到月的覆盖整个月，只到年的覆盖
/// 整年。先后关系按范围比：两个范围完全分开才能判定推进或回退，范围重叠则
/// 先后未定——只到年的「2025 年」与「2025 年 12 月 31 日」重叠，不能把前者
/// 当成 2025-01-01 去比出一个回退来。排序与分组不在这里，仍按序数。
///
/// 日序号按 12 个月的历法算：月长与闰年沿用公历规则。项目里的数值时间写入时
/// 已限定月份 1–12、日 1–31，本身就是这套历法的形状；自定义纪元照旧由序数的
/// 纪元位区分，这里只是给每个纪元另起一段日序号，不改动纪元本身。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeRange {
    pub start: i64,
    pub end: i64,
}

/// 一个纪元在日序号刻度上占的宽度：纪元位宽 10_000 年 × 最长的一年 366 天
const ERA_DAYS: i64 = (ERA_SPAN / YEAR_DIGITS) * 366;

impl TimeRange {
    /// 是不是一个时刻（到日）
    pub fn is_point(&self) -> bool {
        self.start == self.end
    }

    /// 序数折回的 (纪元, 年, 月, 日) → 覆盖范围。月、日为 0 表示作者没有写到那一级。
    /// 超出 12 个月 / 当月天数的写法按边界收拢，只为得到一个稳定的范围——排序仍按原序数
    pub fn from_parts(era: i64, year: i64, month: i64, day: i64) -> Self {
        let base = era * ERA_DAYS;
        if month == 0 {
            return Self {
                start: base + days_from_civil(year, 1, 1),
                end: base + days_from_civil(year, 12, 31),
            };
        }
        let month = month.clamp(1, 12) as u32;
        let last = last_day_of_month(year, month) as i64;
        if day == 0 {
            return Self {
                start: base + days_from_civil(year, month, 1),
                end: base + days_from_civil(year, month, last as u32),
            };
        }
        let point = base + days_from_civil(year, month, day.clamp(1, last) as u32);

        Self {
            start: point,
            end: point,
        }
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 某年某月的天数
pub fn last_day_of_month(year: i64, month: u32) -> u32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 日期 → 绝对日序号（前推格里历，1970-01-01 为第 0 天）。只做日期算术，
/// 纪元的位置由 [`TimeRange::from_parts`] 另加
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let mp = (month as i64 + 9) % 12; // 三月为 0 …… 二月为 11
    let doy = (153 * mp + 2) / 5 + day as i64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146_096]

    era * 146_097 + doe - 719_468
}

/// 两个时间间隔怎么说：两端都到日是精确值，照实说；有一端只到月 / 年只能确定
/// 下限，说「至少」。时间步（`days` / `exact`）与故事顺序的组间隔共用
pub fn gap_label(days: i64, exact: bool) -> String {
    if exact {
        format_span(days)
    } else {
        format!("至少 {}", format_span_lower(days))
    }
}

/// 同一组里的场景是什么关系：到日是同时发生，只到月 / 年只能说发生在同月 / 同年
pub fn same_time_phrase(precision: Option<crate::scene_index::TimePrecisionInfo>) -> &'static str {
    use crate::scene_index::TimePrecisionInfo;
    match precision {
        Some(TimePrecisionInfo::Month) => "发生在同月",
        Some(TimePrecisionInfo::Year) => "发生在同年",
        _ => "同时发生",
    }
}

/// 两个时间落在同一级上的说法：到日是同一时间，只到月 / 年只能说同月 / 同年
pub fn shared_time_label(precision: Option<crate::scene_index::TimePrecisionInfo>) -> &'static str {
    use crate::scene_index::TimePrecisionInfo;
    match precision {
        Some(TimePrecisionInfo::Year) => "同年",
        Some(TimePrecisionInfo::Month) => "同月",
        _ => "同一时间",
    }
}

/// 时间跨度的人话表述（精确值）：`15 天` / `约 3 个月` / `约 10 年`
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

/// 跨度只能确定下限时（有一端只到月 / 年）的说法：向下取整，保证「至少」成立
/// ——59 天是「至少 1 个月」，不是 2 个月；满一年按 365 天算
pub fn format_span_lower(days: i64) -> String {
    let abs = days.abs();
    if abs >= 365 {
        format!("{} 年", abs / 365)
    } else if abs >= DAYS_PER_MONTH {
        format!("{} 个月", abs / DAYS_PER_MONTH)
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
    /// 时间向前推进（与参照的范围完全分开，且在它之后）
    Forward,
    /// 时间回退（与参照的范围完全分开，且在它之前）
    Backward,
    /// 与参照是同一时刻，或同一个只到月 / 年的时间段（看 `precision`）
    Same,
    /// 两个时间的范围重叠，先后未定（「2025 年」与「2025 年 12 月 31 日」）
    Undetermined,
    /// 本场景时间未知或无法比较（不改变后续场景的参照）
    Unknown,
}

/// 步进分类的输入：一个场景的可比时间与倒叙标记
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepInput<'a> {
    pub id: &'a str,
    /// 可比较时间覆盖的范围（None = 未设置或无法可靠比较）
    pub range: Option<TimeRange>,
    pub precision: crate::scene_index::TimePrecisionInfo,
    pub flashback: bool,
}

/// 一个场景相对「阅读序在先的最近一个可比场景」的时间步
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeStep {
    pub kind: StepKind,
    /// 参照场景的 ID（first 时为 None；unknown 时沿用之前的参照）
    pub prev: Option<String>,
    /// 与参照相隔的天数，负数 = 回退。first / unknown / undetermined 为 None，
    /// same 为 Some(0)；forward / backward 是**可以确定的最少**相隔天数
    pub days: Option<i64>,
    /// `days` 是不是精确值：两端都到日才是；有一端只到月 / 年，只能说「至少」
    pub exact: bool,
    /// 间隔达到 [`LARGE_JUMP_DAYS`]（只看可以确定的那部分）
    pub large: bool,
    /// 时间回退已被标注为倒叙 / 插叙（叙事结构提示，不是问题）
    pub narrative: bool,
    /// same / undetermined 时两者的共同精度：年 → 同年，月 → 同月，日 → 同一时间。
    /// 其余为 None
    pub precision: Option<crate::scene_index::TimePrecisionInfo>,
}

impl TimeStep {
    fn unknown(prev: Option<&str>) -> Self {
        Self {
            kind: StepKind::Unknown,
            prev: prev.map(str::to_string),
            days: None,
            exact: false,
            large: false,
            narrative: false,
            precision: None,
        }
    }
}

/// 步进分类。`prev` 是上一次分类返回的参照；本场景时间不可比时不改变参照
/// （未设时间的场景被跳过，而不是把「未知」当成新的基准）。
///
/// 先后关系按范围比：两个范围完全分开才判定推进或回退；完全重合是同一时刻
/// （或同一个只到月 / 年的时间段）；其余重叠一律「先后未定」，不替低精度的
/// 时间编造确切的先后。可比较的场景——包括先后未定的——都成为下一步的参照。
///
/// 返回 (本场景的时间步, 下一步的参照)。
pub fn classify_step<'a>(
    prev: Option<&'a StepInput<'a>>,
    cur: &'a StepInput<'a>,
) -> (TimeStep, Option<&'a StepInput<'a>>) {
    let Some(range) = cur.range else {
        return (TimeStep::unknown(prev.map(|p| p.id)), prev);
    };
    let Some(p) = prev else {
        return (
            TimeStep {
                kind: StepKind::First,
                prev: None,
                days: None,
                exact: false,
                large: false,
                narrative: false,
                precision: None,
            },
            Some(cur),
        );
    };
    let Some(p_range) = p.range else {
        return (TimeStep::unknown(prev.map(|p| p.id)), prev);
    };
    let with = |kind, days, exact, large, narrative, precision| TimeStep {
        kind,
        prev: Some(p.id.to_string()),
        days,
        exact,
        large,
        narrative,
        precision,
    };
    let step = if range == p_range {
        with(
            StepKind::Same,
            Some(0),
            range.is_point(),
            false,
            false,
            Some(cur.precision.coarser(p.precision)),
        )
    } else if range.end < p_range.start {
        let gap = p_range.start - range.end;

        // 回退落在倒叙 / 插叙场景上，或离开一段倒叙回到主线：都是叙事结构
        with(
            StepKind::Backward,
            Some(-gap),
            range.is_point() && p_range.is_point(),
            gap >= LARGE_JUMP_DAYS,
            cur.flashback || p.flashback,
            None,
        )
    } else if range.start > p_range.end {
        let gap = range.start - p_range.end;

        with(
            StepKind::Forward,
            Some(gap),
            range.is_point() && p_range.is_point(),
            gap >= LARGE_JUMP_DAYS,
            false,
            None,
        )
    } else {
        with(
            StepKind::Undetermined,
            None,
            false,
            false,
            false,
            Some(cur.precision.coarser(p.precision)),
        )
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

    /// 日期算术：已知锚点、跨月 / 跨年、闰年规则
    #[test]
    fn civil_day_numbers_follow_the_calendar() {
        let d = |y: i64, m: u32, day: u32| days_from_civil(y, m, day);
        assert_eq!(d(1970, 1, 1), 0);
        assert_eq!(d(2000, 3, 1), 11_017);
        assert_eq!(d(2025, 2, 1) - d(2025, 1, 31), 1, "正月末到二月初一");
        assert_eq!(d(2026, 1, 1) - d(2025, 12, 31), 1, "除夕到元日");
        assert_eq!(d(2025, 3, 1) - d(2025, 2, 28), 1, "平年二月 28 天");
        assert_eq!(d(2024, 3, 1) - d(2024, 2, 28), 2, "闰年二月 29 天");
        assert_eq!(d(2025, 1, 1) - d(2024, 1, 1), 366);
        assert_eq!(d(2100, 1, 1) - d(2099, 1, 1), 365, "整百年不闰");
        assert_eq!(d(2001, 1, 1) - d(2000, 1, 1), 366, "四百年闰");
    }

    /// 范围：到日是一个点，只到月覆盖整月，只到年覆盖整年；纪元各占一段
    #[test]
    fn ranges_cover_the_stated_precision() {
        let new_year = TimeRange::from_parts(0, 2025, 1, 1);
        let new_year_eve = TimeRange::from_parts(0, 2025, 12, 31);
        assert!(new_year_eve.is_point());

        let year = TimeRange::from_parts(0, 2025, 0, 0);
        assert!(!year.is_point());
        assert_eq!((year.start, year.end), (new_year.start, new_year_eve.end));
        assert_eq!(year.end - year.start + 1, 365);

        let february = TimeRange::from_parts(0, 2024, 2, 0);
        assert_eq!(february.end - february.start + 1, 29, "闰年二月");
        let march = TimeRange::from_parts(0, 2025, 3, 0);
        assert_eq!(march.end - march.start + 1, 31);

        // 不存在的日期按边界收拢：范围稳定，排序仍看原序数
        assert_eq!(
            TimeRange::from_parts(0, 2025, 2, 30),
            TimeRange::from_parts(0, 2025, 2, 28)
        );
        assert_eq!(
            TimeRange::from_parts(0, 2025, 13, 0).end - TimeRange::from_parts(0, 2025, 13, 0).start
                + 1,
            31,
            "超出 12 的月份收拢到十二月"
        );

        // 纪元：后一个纪元的任何一天都晚于前一个纪元
        assert!(
            TimeRange::from_parts(1, 0, 0, 0).start > TimeRange::from_parts(0, 9999, 12, 31).end
        );
        // 同一天落在不同纪元，范围不同
        assert_ne!(
            TimeRange::from_parts(1, 3, 9, 15),
            TimeRange::from_parts(0, 3, 9, 15)
        );
    }

    /// 精度、序数、范围直接由年月日算：负年份、出界的月日不会像「序数反推」那样走样
    #[test]
    fn comparable_time_comes_from_the_fields_not_from_the_ordinal() {
        use crate::scene_index::TimePrecisionInfo::{Day, Month, Year};

        let d = |y: i64, m: u32, day: u32| days_from_civil(y, m, day);

        // 负年份：就是那一年本身，不折进别的纪元
        let eve = ComparableTime::numeric(-1, Some(12), Some(31));
        assert_eq!(eve.precision, Day);
        assert_eq!(
            (eve.range.start, eve.range.end),
            (d(-1, 12, 31), d(-1, 12, 31))
        );
        assert_eq!(eve.ordinal, -YEAR_DIGITS + 1231);

        // 没写到的那一级：只到月覆盖整月，只到年覆盖整年，没有月就不看日
        let march = ComparableTime::numeric(2025, Some(3), None);
        assert_eq!(march.precision, Month);
        assert_eq!(
            (march.range.start, march.range.end),
            (d(2025, 3, 1), d(2025, 3, 31))
        );
        let year = ComparableTime::numeric(2025, None, Some(15));
        assert_eq!((year.precision, year.ordinal), (Year, 2025 * YEAR_DIGITS));

        // 出界的月日：范围按边界收拢，序数照原数排——标签锚写出同一个日期是同一个结果
        let numeric = ComparableTime::numeric(2025, Some(100), Some(5));
        let label = ComparableTime::anchor("2025年100月5日", &[]).unwrap();
        assert_eq!(numeric, label);
        assert_eq!(numeric.precision, Day);
        assert_eq!(numeric.range.start, d(2025, 12, 5));
        assert_eq!(numeric.ordinal, 2025 * YEAR_DIGITS + 100 * 100 + 5);

        // 年份大到占进纪元位：范围仍是纪元 0 的那一天
        let far = ComparableTime::numeric(10000, Some(6), Some(1));
        assert_eq!(far.range.start, d(10000, 6, 1));
    }

    /// 同一个日期，标签锚与数值时间折算出的精度、序数、范围完全相同
    #[test]
    fn anchor_and_numeric_times_are_the_same_comparable() {
        use crate::scene_index::TimePrecisionInfo::Day;

        let e = eras();
        assert_eq!(
            ComparableTime::anchor("1023-9-15", &e),
            Some(ComparableTime::numeric(1023, Some(9), Some(15)))
        );
        assert_eq!(
            ComparableTime::anchor("1025年春", &e),
            Some(ComparableTime::numeric(1025, None, None))
        );

        let label = ComparableTime::anchor("灵历3217年9月15日", &e).unwrap();
        assert_eq!(
            label.ordinal,
            anchor_ordinal("灵历3217年9月15日", &e).unwrap()
        );
        assert_eq!(label.precision, Day);
        // 纪元在日序号刻度上另起一段
        let same_day = ComparableTime::numeric(3217, Some(9), Some(15));
        assert_eq!(
            label.range.start - same_day.range.start,
            (ERA_SPAN / YEAR_DIGITS) * 366
        );

        assert_eq!(ComparableTime::anchor("某个雨夜", &e), None, "模糊锚不比较");
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;
    use crate::scene_index::TimePrecisionInfo::{Day, Month, None as NoTime, Year};

    /// 一个可比时间：月、日为 0 表示作者没有写到那一级
    fn pt(id: &str, year: i64, month: i64, day: i64, flashback: bool) -> StepInput<'_> {
        StepInput {
            id,
            range: Some(TimeRange::from_parts(0, year, month, day)),
            precision: if day > 0 {
                Day
            } else if month > 0 {
                Month
            } else {
                Year
            },
            flashback,
        }
    }

    fn unknown(id: &str) -> StepInput<'_> {
        StepInput {
            id,
            range: None,
            precision: NoTime,
            flashback: false,
        }
    }

    fn step_of(prev: StepInput<'_>, cur: StepInput<'_>) -> TimeStep {
        classify_step(Some(&prev), &cur).0
    }

    /// 数值锚与文本锚同一刻度：`1023-9-15` 折算出的序数等于字段的直接折算
    #[test]
    fn numeric_ordinal_matches_text_anchor() {
        assert_eq!(
            numeric_ordinal(1023, Some(9), Some(15)),
            anchor_ordinal("1023-9-15", &[]).unwrap()
        );
        assert_eq!(numeric_ordinal(1023, None, None), 1023 * 10_000);
        // 标签锚落在它的纪元与日期上
        let e = ["创世".to_string(), "灵历".to_string()];
        assert_eq!(
            ComparableTime::anchor("灵历3217-9-15", &e),
            Some(ComparableTime::from_ymd(1, 3217, 9, 15))
        );
    }

    /// 跨度表述：天 / 月 / 年三档
    #[test]
    fn span_labels() {
        assert_eq!(format_span(0), "0 天");
        assert_eq!(format_span(15), "15 天");
        assert_eq!(format_span(-15), "15 天");
        assert_eq!(format_span(75), "约 3 个月");
        assert_eq!(format_span(365), "约 1 年");
        assert_eq!(format_span(3600), "约 10 年");
    }

    /// 下限表述：向下取整，「至少」必须成立
    #[test]
    fn span_labels_for_lower_bounds() {
        assert_eq!(format_span_lower(0), "0 天");
        assert_eq!(format_span_lower(29), "29 天");
        assert_eq!(format_span_lower(59), "1 个月");
        assert_eq!(format_span_lower(364), "12 个月");
        assert_eq!(format_span_lower(365), "1 年");
        assert_eq!(format_span_lower(-3348), "9 年");
        assert_eq!(format_span_lower(730), "2 年");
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
        let a = pt("a", 1023, 3, 15, false);
        let unknown = unknown("u");
        let b = pt("b", 1023, 3, 20, false);
        let c = pt("c", 1023, 3, 15, false);
        let d = pt("d", 1023, 3, 15, true);
        let e = pt("e", 1023, 3, 10, true);
        let far = pt("far", 1033, 3, 16, false);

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
        assert_eq!((sb.days, sb.exact), (Some(5), true));
        assert!(!sb.large);

        let (sc, rc) = classify_step(rb, &c);
        assert_eq!(sc.kind, StepKind::Backward);
        assert_eq!((sc.days, sc.exact), (Some(-5), true));
        assert!(!sc.narrative, "未标注倒叙的回退不是叙事提示");

        let (sd, rd) = classify_step(rc, &d);
        assert_eq!(sd.kind, StepKind::Same);
        assert_eq!((sd.precision, sd.exact), (Some(Day), true));
        assert_eq!(sd.prev.as_deref(), Some("c"));

        // 回退到倒叙场景：叙事结构提示
        let (se, _) = classify_step(rd, &e);
        assert_eq!(se.kind, StepKind::Backward);
        assert!(se.narrative);

        // 大跨度
        let sf = step_of(a, far);
        assert_eq!(sf.kind, StepKind::Forward);
        assert!(sf.days.unwrap() > 3600);
        assert!(sf.large);
    }

    /// 验收用例：只到年 / 月的时间是一个范围，先后关系只在范围完全分开时才确定
    #[test]
    fn partial_times_compare_as_ranges() {
        // 2025-12-31 → 2025 年：范围重叠，先后未定——不是「回退 391 天」
        let s = step_of(pt("a", 2025, 12, 31, false), pt("b", 2025, 0, 0, false));
        assert_eq!(s.kind, StepKind::Undetermined);
        assert_eq!(s.precision, Some(Year));
        assert_eq!((s.days, s.large, s.narrative), (None, false, false));

        // 2025-01-31 → 2025-02-01、2025-12-31 → 2026-01-01：各推进 1 天，不是 0 天
        for (prev, cur) in [
            ((2025, 1, 31), (2025, 2, 1)),
            ((2025, 12, 31), (2026, 1, 1)),
        ] {
            let s = step_of(
                pt("a", prev.0, prev.1, prev.2, false),
                pt("b", cur.0, cur.1, cur.2, false),
            );
            assert_eq!(
                (s.kind, s.days, s.exact),
                (StepKind::Forward, Some(1), true),
                "{prev:?} → {cur:?}"
            );
        }

        // 2025 年 → 2025 年：同一个时间段，但不是同一时刻
        let s = step_of(pt("a", 2025, 0, 0, false), pt("b", 2025, 0, 0, false));
        assert_eq!(
            (s.kind, s.precision, s.exact),
            (StepKind::Same, Some(Year), false)
        );
        assert_eq!(s.days, Some(0));
        let s = step_of(pt("a", 2025, 3, 0, false), pt("b", 2025, 3, 0, false));
        assert_eq!((s.kind, s.precision), (StepKind::Same, Some(Month)));

        // 2025 年 3 月 → 2025 年 3 月 15 日：先后未定，同月
        let s = step_of(pt("a", 2025, 3, 0, false), pt("b", 2025, 3, 15, false));
        assert_eq!((s.kind, s.precision), (StepKind::Undetermined, Some(Month)));

        // 2025 年 → 2026 年 3 月：确定推进，但只能说至少 60 天（2026-03-01 − 2025-12-31）
        let s = step_of(pt("a", 2025, 0, 0, false), pt("b", 2026, 3, 0, false));
        assert_eq!(
            (s.kind, s.days, s.exact),
            (StepKind::Forward, Some(60), false)
        );

        // 2024 年 6 月 1 日 → 2025 年：确定推进，至少 214 天
        let s = step_of(pt("a", 2024, 6, 1, false), pt("b", 2025, 0, 0, false));
        assert_eq!(
            (s.kind, s.days, s.exact),
            (StepKind::Forward, Some(214), false)
        );

        // 2023 年 → 2020 年：确定回退，至少 731 天 → 大跨度
        let s = step_of(pt("a", 2023, 0, 0, false), pt("b", 2020, 0, 0, false));
        assert_eq!(s.kind, StepKind::Backward);
        assert_eq!((s.days, s.large), (Some(-731), true));

        // 大跨度只看可以确定的那部分：2025 年 → 2026 年 2 月至少 32 天，不算大跨度
        let s = step_of(pt("a", 2025, 0, 0, false), pt("b", 2026, 2, 0, false));
        assert_eq!((s.days, s.large), (Some(32), false));

        // 先后未定的场景同样是下一步的参照
        let a = pt("a", 2025, 12, 31, false);
        let b = pt("b", 2025, 0, 0, false);
        let (_, next) = classify_step(Some(&a), &b);
        assert_eq!(next.map(|n| n.id), Some("b"));
    }

    /// 时间诊断码归类
    #[test]
    fn time_diagnostic_codes() {
        assert!(is_time_diagnostic("scene_time_regression"));
        assert!(is_time_diagnostic("age_inconsistency"));
        assert!(!is_time_diagnostic("orphan_pov_target"));
    }
}

//! 场景索引 — 全书场景的只读派生视图（时间线、CLI 与 Agent 工具的共享查询）
//!
//! 把散落在 structure.toml（结构与故事时间）、chapters.toml + outline.toml（卷）、
//! worldview/timeline.toml（纪元）、实体档案与片段 frontmatter（显式锚点）里的
//! 事实收成一张按阅读序排列的轻量索引。桌面端时间线、`story-studio timeline`
//! 与 `get_story_timeline` 工具共用它；后续的出场热力图、伏笔看板可直接复用。
//!
//! 边界（刻意收窄）：
//! - **不读片段正文**：每个片段文件只读文件头，取到 frontmatter 结束即止
//! - 不建 IR、不跑编译、不调 AI；诊断由调用方拿编译结果按场景挂接
//!   （见 [`crate::compile`] 的 `diag_scenes`）
//! - 只读路径不写盘：遗留卷副本只在内存里合并，不做迁移落盘
//! - 时间比较只走 [`crate::timeline`] 的序数折算，与编译的时间线检查同一刻度

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use story_project_format::structure_toml::StoryTimeDef;
use story_project_format::{
    ChaptersFile, EntityFile, FragmentFile, OutlineFile, ProjectPaths, StructureFile,
};

use crate::error::StudioError;
use crate::timeline::{self, TimeRange};

/// 片段文件头的读取上限：frontmatter 远小于此；只有真的超过才回退整读一次
const FRONTMATTER_HEAD_BYTES: u64 = 16 * 1024;

// ============================================================================
// 索引结构
// ============================================================================

/// 全书场景索引（阅读序）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneIndex {
    pub book_title: String,
    /// 有序纪元表（worldview/timeline.toml 的 eras）
    pub eras: Vec<String>,
    pub volumes: Vec<VolumeBrief>,
    /// 阅读序章节
    pub chapters: Vec<ChapterBrief>,
    pub entities: Vec<EntityBrief>,
    /// 阅读序场景：下标即 readingIndex
    pub scenes: Vec<SceneEntry>,
    /// 不阻断索引构建的数据问题（结构不一致、片段读不出等）
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeBrief {
    /// 卷序号（1 起）
    pub order: u32,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterBrief {
    pub id: String,
    pub title: String,
    /// 所属卷序号（1 起）；0 = 未分卷
    pub volume_order: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityBrief {
    pub id: String,
    /// character | location | item | organization
    pub kind: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
}

/// 一个场景在索引里的全部事实
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneEntry {
    pub id: String,
    pub chapter_id: String,
    /// 第几章（阅读序，1 起）
    pub chapter_no: usize,
    /// 章内第几场（1 起）
    pub scene_no: usize,
    /// 阅读序下标（等于在 scenes 里的下标）
    pub reading_index: usize,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub pov: Option<String>,
    pub mood: Option<String>,
    pub function: Option<String>,
    pub fragment_count: usize,
    /// 首个片段（进入正文时的定位目标）
    pub first_fragment: Option<String>,
    /// 标题 / 叙事功能带倒叙 / 插叙标记（[`timeline::is_flashback_scene`]）
    pub flashback: bool,
    pub time: SceneTimeInfo,
    /// 显式锚点里出场（appears）的实体，按场景内首次出现排序
    pub appears: Vec<String>,
    /// 被提及但不在场（mentioned）
    pub mentioned: Vec<String>,
    /// 间接指代（referenced）
    pub referenced: Vec<String>,
}

/// 时间锚的来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TimeKind {
    /// 数值锚（year / month / day 字段）
    Numeric,
    /// 历法标签锚，且按项目纪元表可比较（"灵历3217年"、"1023年春"）
    Label,
    /// 有时间标注，但历法无法解析、无法可靠比较（"某个雨夜"）
    Fuzzy,
    /// 只标了与上一场景的间隔，没有时间锚
    GapOnly,
    /// 未设置时间
    #[default]
    Unset,
}

/// 时间精度
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TimePrecisionInfo {
    Day,
    Month,
    Year,
    /// 没有可比较的时间
    #[default]
    None,
}

impl TimePrecisionInfo {
    /// 两个时间里较粗的一端：先后关系落到哪一级上说（同年 / 同月 / 同一时间）
    pub fn coarser(self, other: Self) -> Self {
        let rank = |p: Self| match p {
            Self::Year => 3,
            Self::Month => 2,
            Self::Day => 1,
            Self::None => 0,
        };
        if rank(self) >= rank(other) {
            self
        } else {
            other
        }
    }
}

/// 场景的故事时间：作者写的原值 + 核心层折算出的可比序数
///
/// 不替缺失的日期编造具体时间：只有年的写法就是年精度，间隔不会被折算成
/// 时间点，解析不了的标签原样保留并明确标成「无法定位」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneTimeInfo {
    pub kind: TimeKind,
    pub precision: TimePrecisionInfo,
    /// 可比较序数（None = 未设置或无法可靠比较）：只管排序与分组
    pub ordinal: Option<i64>,
    /// 这个时间覆盖的范围，与 ordinal 同起同落；先后关系与间隔都按它算
    pub range: Option<TimeRange>,
    /// 展示标签：数值锚格式化为「1023 年 9 月 15 日」，标签锚用作者原文；
    /// 未设置为空串
    pub label: String,
    pub year: Option<i32>,
    pub month: Option<u8>,
    pub day: Option<u8>,
    pub anchor: Option<String>,
    pub gap: Option<String>,
}

impl SceneTimeInfo {
    /// 解析场景的故事时间，优先级：可比较的标签锚 > 数值锚 > 不可比较。
    /// 编译的时间线检查经 [`Self::of_scene`] 走的也是这一份。
    ///
    /// 解析不了的标签不会让场景凭空「无法定位」：作者同时填了数值年时就按数值年
    /// 比较（标签原文保留在 `anchor` 里供展示）；只有标签、没有数值才是「无法定位」。
    pub fn resolve(def: Option<&StoryTimeDef>, eras: &[String]) -> Self {
        let Some(def) = def.filter(|d| !crate::mutations::is_empty_story_time(d)) else {
            return Self::default();
        };
        // 作者原值原样保留（间隔不折算成时间点）
        let mut info = Self {
            year: def.year,
            month: def.month,
            day: def.day,
            gap: trimmed(&def.gap),
            ..Self::default()
        };

        if let Some(anchor) = trimmed(&def.anchor) {
            info.anchor = Some(anchor.clone());
            if let Some(t) = timeline::ComparableTime::anchor(&anchor, eras) {
                info.kind = TimeKind::Label;
                info.precision = t.precision;
                info.ordinal = Some(t.ordinal);
                info.range = Some(t.range);
                info.label = anchor;
                return info;
            }
            if def.year.is_none() {
                info.kind = TimeKind::Fuzzy;
                info.label = anchor;
                return info;
            }
        }

        if let Some(year) = def.year {
            // 没有月就不看日（手改出的「0 月 15 日」按整年算）：精度、序数、范围
            // 由同一处从收拢后的月日直接算，标签也从收拢后的月日来
            let t = timeline::ComparableTime::numeric(year, def.month, def.day);
            let (month, day) = timeline::normalize_ymd(def.month, def.day);
            info.kind = TimeKind::Numeric;
            info.precision = t.precision;
            info.ordinal = Some(t.ordinal);
            info.range = Some(t.range);
            info.label = format_numeric(year, month, day);

            return info;
        }

        if info.gap.is_some() {
            info.kind = TimeKind::GapOnly;
        }
        info
    }

    /// 编译的时间线检查用：从 IR 场景节点取故事时间，与 [`Self::resolve`] 是同一份
    /// 解析。IR 的数值时间只在写了 `year` 时存在，标签锚与间隔原样带过来，所以两处
    /// 不会一个按年月日算范围、一个按序数反推
    pub fn of_scene(scene: &story_ir::SceneNode, eras: &[String]) -> Self {
        let cal = scene.story_time.as_ref();

        Self::resolve(
            Some(&StoryTimeDef {
                year: cal.map(|c| c.year),
                month: cal.and_then(|c| c.month),
                day: cal.and_then(|c| c.day),
                anchor: scene.story_time_anchor.clone(),
                gap: scene.story_time_gap.clone(),
            }),
            eras,
        )
    }

    /// 有时间锚（含无法定位的模糊标注）
    pub fn has_time(&self) -> bool {
        matches!(
            self.kind,
            TimeKind::Numeric | TimeKind::Label | TimeKind::Fuzzy
        )
    }

    /// 时间可比（已落到序数刻度上）
    pub fn comparable(&self) -> bool {
        self.ordinal.is_some()
    }
}

/// 去空白；空串视为没有
fn trimmed(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 数值锚的展示标签：`1023 年` / `1023 年 9 月` / `1023 年 9 月 15 日`
fn format_numeric(year: i32, month: Option<u8>, day: Option<u8>) -> String {
    match (month, day) {
        (Some(m), Some(d)) => format!("{year} 年 {m} 月 {d} 日"),
        (Some(m), None) => format!("{year} 年 {m} 月"),
        _ => format!("{year} 年"),
    }
}

// ============================================================================
// 构建
// ============================================================================

/// 构建全书场景索引。structure.toml 缺失或损坏才失败；其余数据源不存在按空处理，
/// 存在但解析不了则按空处理并记入 warnings（卷 / 纪元悄悄失效必须让作者看得见；
/// 索引是只读的概览，不该被单个坏文件拖垮）。
pub fn build_scene_index(paths: &ProjectPaths) -> Result<SceneIndex, StudioError> {
    let structure = crate::mutations::load_structure(paths)?;
    let mut warnings = Vec::new();
    let eras = read_optional_toml::<story_project_format::TimelineFile>(
        &paths.worldview_timeline_toml(),
        "worldview/timeline.toml",
        &mut warnings,
    )
    .map(|t| t.eras)
    .unwrap_or_default();
    let (volumes, chapter_volumes) = load_volumes(paths, &mut warnings);
    let entities = load_entities(paths);
    let lookup = EntityLookup::new(&entities);

    let anchor_roles = collect_anchor_roles(paths, &structure, &lookup, &mut warnings);

    let mut chapters = Vec::new();
    let mut scenes = Vec::new();
    let mut placed: BTreeSet<&str> = BTreeSet::new();
    for ch_id in &structure.book.chapters {
        let Some(ch) = structure.chapter.get(ch_id) else {
            warnings.push(format!(
                "章节 {ch_id} 在 book.chapters 中但缺少定义，未计入索引"
            ));
            continue;
        };
        chapters.push(ChapterBrief {
            id: ch_id.clone(),
            title: ch.title.clone(),
            volume_order: chapter_volumes.get(ch_id).copied().unwrap_or(0),
        });
        let chapter_no = chapters.len();
        let mut scene_no = 0usize;
        for sc_id in &ch.scenes {
            let Some(sc) = structure.scene.get(sc_id) else {
                warnings.push(format!(
                    "场景 {sc_id} 在章节 {ch_id} 的 scenes 中但缺少定义，未计入索引"
                ));
                continue;
            };
            placed.insert(sc_id.as_str());
            scene_no += 1;
            let roles = anchor_roles.get(sc_id);
            scenes.push(SceneEntry {
                id: sc_id.clone(),
                chapter_id: ch_id.clone(),
                chapter_no,
                scene_no,
                reading_index: scenes.len(),
                title: sc.title.clone(),
                summary: sc.summary.clone(),
                pov: sc.pov.clone(),
                mood: sc.mood.clone(),
                function: sc.function.clone(),
                fragment_count: sc.fragments.len(),
                first_fragment: sc.fragments.first().cloned(),
                flashback: timeline::is_flashback_scene(
                    sc.title.as_deref(),
                    sc.function.as_deref(),
                ),
                time: SceneTimeInfo::resolve(sc.story_time.as_ref(), &eras),
                appears: roles.map(|r| r.appears.clone()).unwrap_or_default(),
                mentioned: roles.map(|r| r.mentioned.clone()).unwrap_or_default(),
                referenced: roles.map(|r| r.referenced.clone()).unwrap_or_default(),
            });
        }
    }
    for sc_id in structure.scene.keys() {
        if !placed.contains(sc_id.as_str()) {
            warnings.push(format!("场景 {sc_id} 未挂在任何章节下，未计入索引"));
        }
    }

    Ok(SceneIndex {
        book_title: structure.book.title,
        eras,
        volumes,
        chapters,
        entities,
        scenes,
        warnings,
    })
}

/// 读一个可选的 TOML 数据源：文件不存在或为空 = 没有这项数据（静默）；
/// 存在但解析不了 → 记 warning 后按空处理。
fn read_optional_toml<T: serde::de::DeserializeOwned>(
    path: &Path,
    label: &str,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let content = std::fs::read_to_string(path).ok()?;
    if content.trim().is_empty() {
        return None;
    }
    match toml::from_str(&content) {
        Ok(value) => Some(value),
        Err(err) => {
            warnings.push(format!("{label} 解析失败，按空处理：{err}"));
            None
        }
    }
}

/// 卷与章 → 卷映射。读取 outline.toml 的卷与 chapters.toml 的 `chapter_id` /
/// `volume_order`；遗留卷副本用 `unify_volumes` 在内存里对齐，**不落盘**
/// （迁移落盘是 `load_chapters_unified` 的事，只读查询不该顺手改项目文件）。
///
/// 公开给桌面壳（`ChapterDto.volume_order`，全书查找替换的范围下拉据此显示
/// 「所在卷」）与预览引擎（`replace_engine`）共用同一口径，避免各读一份
/// chapters.toml / outline.toml 后漂移。
pub fn load_volumes(
    paths: &ProjectPaths,
    warnings: &mut Vec<String>,
) -> (Vec<VolumeBrief>, BTreeMap<String, u32>) {
    let mut chapters =
        read_optional_toml::<ChaptersFile>(&paths.chapters_toml(), "chapters.toml", warnings)
            .unwrap_or_default();
    let mut outline =
        read_optional_toml::<OutlineFile>(&paths.outline_toml(), "outline.toml", warnings)
            .unwrap_or_default();
    let _remap = story_project_format::unify_volumes(&mut outline, &mut chapters);

    let volumes = story_project_format::unified_groups(&outline)
        .into_iter()
        .map(|v| VolumeBrief {
            order: v.order,
            name: v.name,
        })
        .collect();
    // 同一 chapter_id 出现多次（多行脉络绑到一章）时取首行
    let mut by_chapter: BTreeMap<String, u32> = BTreeMap::new();
    for c in &chapters.chapters {
        if let Some(id) = &c.chapter_id {
            by_chapter.entry(id.clone()).or_insert(c.volume_order);
        }
    }
    (volumes, by_chapter)
}

/// 实体档案（四类目录，按 ID 排序保证确定性）
fn load_entities(paths: &ProjectPaths) -> Vec<EntityBrief> {
    let mut out = Vec::new();
    for (kind, dir) in [
        ("character", paths.characters_dir()),
        ("location", paths.locations_dir()),
        ("item", paths.items_dir()),
        ("organization", paths.organizations_dir()),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let Some(content) = std::fs::read_to_string(&path).ok() else {
                continue;
            };
            let Ok(file) = EntityFile::from_toml_str(&content) else {
                continue;
            };
            out.push(EntityBrief {
                id: file.id,
                kind: kind.to_string(),
                display_name: file.display_name,
                symbol: file.symbol,
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// 一个场景里各实体的锚点角色
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SceneRoles {
    appears: Vec<String>,
    mentioned: Vec<String>,
    referenced: Vec<String>,
}

/// 锚点引用 → StableId 的解析，与解析管线的 `resolve_entity_id` 同序：
/// 先按 StableId 直查，再按 symbol；都不是就原样保留（悬空引用由一致性检查报告）。
struct EntityLookup<'a> {
    ids: BTreeSet<&'a str>,
    symbols: BTreeMap<&'a str, &'a str>,
}

impl<'a> EntityLookup<'a> {
    fn new(entities: &'a [EntityBrief]) -> Self {
        Self {
            ids: entities.iter().map(|e| e.id.as_str()).collect(),
            symbols: entities
                .iter()
                .filter_map(|e| e.symbol.as_deref().map(|s| (s, e.id.as_str())))
                .collect(),
        }
    }

    fn resolve(&self, reference: &str) -> String {
        if self.ids.contains(reference) {
            reference.to_string()
        } else {
            self.symbols
                .get(reference)
                .copied()
                .unwrap_or(reference)
                .to_string()
        }
    }
}

/// 汇总各场景的显式锚点：每个片段只读文件头取 frontmatter，不读正文。
///
/// 同一实体在同一场景多个片段里角色不同时取最强的（appears > mentioned >
/// referenced，与 `mutations` 的锚点合并同序）；列表按场景内首次出现排序。
/// 只走挂在章节下的场景——没挂进阅读序的场景定义不进索引，也不为它们读片段。
fn collect_anchor_roles(
    paths: &ProjectPaths,
    structure: &StructureFile,
    lookup: &EntityLookup<'_>,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, SceneRoles> {
    // scene → (entity → (首见位置, 角色强度))
    let mut seen: BTreeMap<&str, BTreeMap<String, (usize, u8)>> = BTreeMap::new();
    let mut next_pos = 0usize;
    for ch_id in &structure.book.chapters {
        let Some(chapter) = structure.chapter.get(ch_id) else {
            continue;
        };
        for sc_id in &chapter.scenes {
            let Some(scene) = structure.scene.get(sc_id) else {
                continue;
            };
            for fid in &scene.fragments {
                for anchor in read_frontmatter_anchors(paths, fid, warnings) {
                    let entity = lookup.resolve(&anchor.entity);
                    let rank = anchor_role_rank(&anchor.role);
                    let slot = seen
                        .entry(sc_id.as_str())
                        .or_default()
                        .entry(entity)
                        .or_insert((next_pos, rank));
                    slot.1 = slot.1.max(rank);
                    next_pos += 1;
                }
            }
        }
    }

    let mut out = BTreeMap::new();
    for (sc_id, entities) in seen {
        let mut ordered: Vec<(String, (usize, u8))> = entities.into_iter().collect();
        ordered.sort_by_key(|(_, (pos, _))| *pos);
        let mut roles = SceneRoles::default();
        for (entity, (_, rank)) in ordered {
            match rank {
                3 => roles.appears.push(entity),
                2 => roles.mentioned.push(entity),
                _ => roles.referenced.push(entity),
            }
        }
        out.insert(sc_id.to_string(), roles);
    }
    out
}

/// 锚点 role 的强度：appears > mentioned > referenced
fn anchor_role_rank(role: &str) -> u8 {
    match role {
        "appears" => 3,
        "mentioned" => 2,
        _ => 1,
    }
}

/// 读一个片段文件的 frontmatter 锚点。文件不存在 / 无法解析时返回空并记 warning
/// （这些问题由解析管线与一致性检查负责报告，索引只保证自己不崩）。
fn read_frontmatter_anchors(
    paths: &ProjectPaths,
    fragment_id: &str,
    warnings: &mut Vec<String>,
) -> Vec<story_project_format::fragment_file::AnchorEntry> {
    let mut unreadable = || warnings.push(format!("片段 {fragment_id} 无法读取，出场锚点未计入"));
    let Some(path) = paths.file_for_id(fragment_id) else {
        return Vec::new();
    };
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(_) => {
            unreadable();
            return Vec::new();
        }
    };
    let mut head = Vec::new();
    if file
        .by_ref()
        .take(FRONTMATTER_HEAD_BYTES)
        .read_to_end(&mut head)
        .is_err()
    {
        unreadable();
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&head);
    let parsed = match FragmentFile::parse(&text) {
        Ok(parsed) => Some(parsed),
        // 文件头就到顶了：frontmatter 真的超过上限，整读一次
        Err(story_project_format::fragment_file::FragmentFileError::NoFrontmatterDelim)
            if head.len() as u64 >= FRONTMATTER_HEAD_BYTES =>
        {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|full| FragmentFile::parse(&full).ok())
        }
        Err(_) => None,
    };
    match parsed {
        Some(parsed) => parsed.frontmatter.anchors,
        None => {
            warnings.push(format!(
                "片段 {fragment_id} 的 frontmatter 无法解析，出场锚点未计入"
            ));
            Vec::new()
        }
    }
}

// ============================================================================
// 时间线总览 — 排布 / 统计
// ============================================================================

/// 全书时间线总览：场景索引 + 两种顺序的排布结果
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineOverview {
    pub book_title: String,
    pub eras: Vec<String>,
    pub volumes: Vec<VolumeBrief>,
    pub chapters: Vec<ChapterBrief>,
    pub entities: Vec<EntityBrief>,
    /// 阅读序场景（下标即 readingIndex）
    pub scenes: Vec<SceneEntry>,
    /// 故事顺序：按时间分组的场景（引用 readingIndex）
    pub story: Vec<StoryGroup>,
    /// 阅读顺序：各场景的时间步（下标即 readingIndex）
    pub reading: Vec<TimeStep>,
    pub stats: TimelineStats,
    /// 「时间跨度较大」阈值（天）；前端只拿它做整数比较
    pub large_jump_days: i64,
    pub warnings: Vec<String>,
}

/// 故事顺序里的一个时间组
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryGroup {
    pub kind: GroupKind,
    /// 组的时间（未设置 / 无法定位的组为 None）
    pub time: Option<GroupTime>,
    /// 组内场景的 readingIndex，按阅读序稳定排列
    pub scenes: Vec<usize>,
    /// 与上一个有时间组之间**至少**相隔的天数。两组时间范围重叠时（「2025 年」
    /// 之后是它年内的一天）先后未定，为 None
    pub gap_days: Option<i64>,
    /// `gap_days` 是不是精确值：两组都到日才是；否则只到月 / 年，只能说「至少」
    pub gap_exact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GroupKind {
    /// 有可比较时间的组
    Dated,
    /// 有时间标注但历法无法解析，未参与排序
    Unplaced,
    /// 未设置时间
    Unset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupTime {
    pub ordinal: i64,
    /// 组的时间覆盖的范围（组内场景同序数，范围也相同）
    pub range: TimeRange,
    /// 组内第一个场景（阅读序）的展示标签
    pub label: String,
    pub precision: TimePrecisionInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineStats {
    pub total: usize,
    /// 时间可比（参与故事顺序排序）
    pub dated: usize,
    /// 有时间标注但无法定位
    pub unplaced: usize,
    /// 未设置时间（含只标了间隔的）
    pub unset: usize,
    pub earliest: Option<TimePoint>,
    pub latest: Option<TimePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimePoint {
    pub scene: String,
    pub label: String,
}

/// 阅读顺序时间步的类型别名（判定逻辑在 [`timeline::classify_step`]）
pub type TimeStep = timeline::TimeStep;

/// 由场景索引排出全书时间线（纯计算，不读盘）。
///
/// 故事顺序：可比场景按序数升序、同序数按阅读序；随后是无法定位的组、
/// 未设置的组（各自保持阅读序）。阅读顺序的时间步按各场景时间的覆盖范围
/// 比较（[`timeline::classify_step`]），阈值由核心层给定。
pub fn timeline_overview(index: &SceneIndex) -> TimelineOverview {
    let story = story_groups(&index.scenes);
    let reading = reading_steps(&index.scenes);

    let dated: Vec<&StoryGroup> = story
        .iter()
        .filter(|g| g.kind == GroupKind::Dated)
        .collect();
    let count_of = |kind: GroupKind| {
        story
            .iter()
            .filter(|g| g.kind == kind)
            .map(|g| g.scenes.len())
            .sum()
    };
    let point = |group: &StoryGroup| -> Option<TimePoint> {
        Some(TimePoint {
            scene: index.scenes[*group.scenes.first()?].id.clone(),
            label: group.time.as_ref()?.label.clone(),
        })
    };
    let stats = TimelineStats {
        total: index.scenes.len(),
        dated: count_of(GroupKind::Dated),
        unplaced: count_of(GroupKind::Unplaced),
        unset: count_of(GroupKind::Unset),
        earliest: dated.first().and_then(|g| point(g)),
        latest: dated.last().and_then(|g| point(g)),
    };

    TimelineOverview {
        book_title: index.book_title.clone(),
        eras: index.eras.clone(),
        volumes: index.volumes.clone(),
        chapters: index.chapters.clone(),
        entities: index.entities.clone(),
        scenes: index.scenes.clone(),
        story,
        reading,
        stats,
        large_jump_days: timeline::LARGE_JUMP_DAYS,
        warnings: index.warnings.clone(),
    }
}

/// 阅读序各场景的时间步：参照是阅读序在先的最近一个可比场景
pub fn reading_steps(scenes: &[SceneEntry]) -> Vec<TimeStep> {
    let inputs: Vec<timeline::StepInput<'_>> = scenes
        .iter()
        .map(|s| timeline::StepInput {
            id: s.id.as_str(),
            range: s.time.range,
            precision: s.time.precision,
            flashback: s.flashback,
        })
        .collect();
    let mut reference: Option<&timeline::StepInput<'_>> = None;
    inputs
        .iter()
        .map(|cur| {
            let (step, next) = timeline::classify_step(reference, cur);
            reference = next;
            step
        })
        .collect()
}

/// 故事顺序分组（见 [`timeline_overview``]）
pub fn story_groups(scenes: &[SceneEntry]) -> Vec<StoryGroup> {
    let mut dated: Vec<usize> = Vec::new();
    let mut unplaced: Vec<usize> = Vec::new();
    let mut unset: Vec<usize> = Vec::new();
    for (idx, scene) in scenes.iter().enumerate() {
        if scene.time.comparable() {
            dated.push(idx);
        } else if scene.time.has_time() {
            unplaced.push(idx);
        } else {
            unset.push(idx);
        }
    }
    // 稳定排序：同序数保持阅读序
    dated.sort_by_key(|&i| (scenes[i].time.ordinal, i));

    let mut groups = Vec::new();
    let mut start = 0usize;
    while start < dated.len() {
        let ordinal = scenes[dated[start]].time.ordinal.unwrap_or_default();
        let mut end = start + 1;
        while end < dated.len() && scenes[dated[end]].time.ordinal == Some(ordinal) {
            end += 1;
        }
        let head = &scenes[dated[start]];
        groups.push(StoryGroup {
            kind: GroupKind::Dated,
            time: Some(GroupTime {
                ordinal,
                range: head.time.range.unwrap_or_default(),
                label: head.time.label.clone(),
                precision: head.time.precision,
            }),
            scenes: dated[start..end].to_vec(),
            gap_days: None,
            gap_exact: false,
        });
        start = end;
    }
    fill_group_gaps(&mut groups);
    if !unplaced.is_empty() {
        groups.push(StoryGroup {
            kind: GroupKind::Unplaced,
            time: None,
            scenes: unplaced,
            gap_days: None,
            gap_exact: false,
        });
    }
    if !unset.is_empty() {
        groups.push(StoryGroup {
            kind: GroupKind::Unset,
            time: None,
            scenes: unset,
            gap_days: None,
            gap_exact: false,
        });
    }
    groups
}

/// 给相邻的两个有时间组补上间隔。两组范围完全分开（后一组的起点晚于前一组的
/// 终点）才有确定的间隔；重叠说明先后未定（「2025 年」之后是它年内的一天），不补
fn fill_group_gaps(groups: &mut [StoryGroup]) {
    for i in 1..groups.len() {
        groups[i].gap_days = None;
        groups[i].gap_exact = false;
        if let (Some(prev), Some(cur)) = (groups[i - 1].time.as_ref(), groups[i].time.as_ref()) {
            if cur.range.start > prev.range.end {
                groups[i].gap_days = Some(cur.range.start - prev.range.end);
                groups[i].gap_exact = cur.range.is_point() && prev.range.is_point();
            }
        }
    }
}

/// 按命中集合裁剪故事顺序分组：保持组序与组内顺序，丢掉空组，
/// 间隔按裁剪后相邻的时间组重算（被筛掉的组不参与「距上一时间点」）。
pub fn restrict_story_groups(groups: &[StoryGroup], keep: &BTreeSet<usize>) -> Vec<StoryGroup> {
    let mut kept: Vec<StoryGroup> = groups
        .iter()
        .filter_map(|group| {
            let scenes: Vec<usize> = group
                .scenes
                .iter()
                .copied()
                .filter(|i| keep.contains(i))
                .collect();
            (!scenes.is_empty()).then(|| StoryGroup {
                scenes,
                ..group.clone()
            })
        })
        .collect();
    for group in &mut kept {
        group.gap_days = None;
        group.gap_exact = false;
    }
    fill_group_gaps(&mut kept);
    kept
}

// ============================================================================
// 筛选
// ============================================================================

/// 时间状态筛选
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TimeState {
    #[default]
    Any,
    Dated,
    Unplaced,
    Unset,
}

/// 时间线筛选条件（全部可组合；None / 默认值 = 不限）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineFilter {
    pub volume: Option<u32>,
    pub chapter: Option<String>,
    /// 涉及该实体：POV、出场、提及或指代任一命中
    pub character: Option<String>,
    /// 角色筛选只认确认出场（appears 锚点），不含提及 / 指代 / POV
    pub character_confirmed_only: bool,
    pub pov: Option<String>,
    pub time_state: TimeState,
    /// 场景标题 / 摘要 / ID 的关键词（不区分大小写的子串）
    pub keyword: Option<String>,
    /// 只看带时间相关诊断的场景
    pub issues_only: bool,
}

impl TimelineFilter {
    /// 单个场景是否命中。`with_issues` = 该场景当前有未被忽略 / 未被规则关闭的
    /// 时间相关诊断（由调用方从编译结果给出，筛选自己不判断诊断）。
    pub fn matches(
        &self,
        scene: &SceneEntry,
        chapter_volume: u32,
        with_issues: &BTreeSet<String>,
    ) -> bool {
        if let Some(volume) = self.volume {
            if chapter_volume != volume {
                return false;
            }
        }
        if let Some(chapter) = &self.chapter {
            if &scene.chapter_id != chapter {
                return false;
            }
        }
        if let Some(character) = &self.character {
            let confirmed = scene.appears.iter().any(|e| e == character);
            let involved = confirmed
                || scene.pov.as_deref() == Some(character.as_str())
                || scene.mentioned.iter().any(|e| e == character)
                || scene.referenced.iter().any(|e| e == character);
            if !(if self.character_confirmed_only {
                confirmed
            } else {
                involved
            }) {
                return false;
            }
        }
        if let Some(pov) = &self.pov {
            if scene.pov.as_deref() != Some(pov.as_str()) {
                return false;
            }
        }
        let state_ok = match self.time_state {
            TimeState::Any => true,
            TimeState::Dated => scene.time.comparable(),
            TimeState::Unplaced => scene.time.kind == TimeKind::Fuzzy,
            TimeState::Unset => !scene.time.has_time(),
        };
        if !state_ok {
            return false;
        }
        if self.issues_only && !with_issues.contains(&scene.id) {
            return false;
        }
        if let Some(keyword) = self.keyword.as_deref().map(str::trim) {
            if !keyword.is_empty() {
                let needle = keyword.to_lowercase();
                let hay = format!(
                    "{} {} {}",
                    scene.title.as_deref().unwrap_or_default(),
                    scene.summary.as_deref().unwrap_or_default(),
                    scene.id
                )
                .to_lowercase();
                if !hay.contains(&needle) {
                    return false;
                }
            }
        }
        true
    }

    /// 命中场景的阅读序下标
    pub fn matching_indices(
        &self,
        overview: &TimelineOverview,
        with_issues: &BTreeSet<String>,
    ) -> Vec<usize> {
        let volume_of = |scene: &SceneEntry| -> u32 {
            overview
                .chapters
                .iter()
                .find(|c| c.id == scene.chapter_id)
                .map_or(0, |c| c.volume_order)
        };
        (0..overview.scenes.len())
            .filter(|&idx| {
                self.matches(
                    &overview.scenes[idx],
                    volume_of(&overview.scenes[idx]),
                    with_issues,
                )
            })
            .collect()
    }

    /// 按命中集合裁剪故事顺序分组（见 [`restrict_story_groups`]）
    pub fn story_groups_of(
        &self,
        overview: &TimelineOverview,
        keep: &BTreeSet<usize>,
    ) -> Vec<StoryGroup> {
        restrict_story_groups(&overview.story, keep)
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use story_project_format::init::init_project;

    fn eras() -> Vec<String> {
        vec!["创世".into(), "灵历".into()]
    }

    fn resolve(def: Option<StoryTimeDef>) -> SceneTimeInfo {
        SceneTimeInfo::resolve(def.as_ref(), &eras())
    }

    fn time(year: i32, month: Option<u8>, day: Option<u8>) -> Option<StoryTimeDef> {
        Some(StoryTimeDef {
            year: Some(year),
            month,
            day,
            anchor: None,
            gap: None,
        })
    }

    /// 各类时间写法的解析结果：来源、精度、可比性与标签
    #[test]
    fn time_info_covers_every_kind() {
        // 未设置
        let unset = resolve(None);
        assert_eq!(unset.kind, TimeKind::Unset);
        assert!(!unset.comparable());
        assert!(!unset.has_time());
        assert_eq!(unset.label, "");
        assert_eq!(unset.precision, TimePrecisionInfo::None);

        // 数值：年 / 年月 / 年月日
        let y = resolve(time(1023, None, None));
        assert_eq!(y.kind, TimeKind::Numeric);
        assert_eq!(y.precision, TimePrecisionInfo::Year);
        assert_eq!(y.label, "1023 年");
        assert_eq!(y.ordinal, Some(1023 * 10_000));
        let ym = resolve(time(1023, Some(9), None));
        assert_eq!(ym.precision, TimePrecisionInfo::Month);
        assert_eq!(ym.label, "1023 年 9 月");
        let ymd = resolve(time(1023, Some(9), Some(15)));
        assert_eq!(ymd.precision, TimePrecisionInfo::Day);
        assert_eq!(ymd.label, "1023 年 9 月 15 日");
        assert!(y.ordinal < ym.ordinal && ym.ordinal < ymd.ordinal);
        // 范围：只有年的覆盖整年，到日的是一个点
        let range = |info: &SceneTimeInfo| info.range.unwrap();
        assert_eq!(
            (range(&y).start, range(&y).end),
            (
                timeline::days_from_civil(1023, 1, 1),
                timeline::days_from_civil(1023, 12, 31)
            )
        );
        assert!(range(&ymd).is_point());
        assert!(range(&y).start < range(&ym).start && range(&ym).start < range(&ymd).start);
        // 不编造缺失的日期：只有年的写法月日就是空的
        assert_eq!((y.year, y.month, y.day), (Some(1023), None, None));

        // 历法标签锚：可比较，跨纪元
        let label = resolve(Some(StoryTimeDef {
            anchor: Some("灵历3217年".into()),
            ..Default::default()
        }));
        assert_eq!(label.kind, TimeKind::Label);
        assert_eq!(label.precision, TimePrecisionInfo::Year);
        assert_eq!(label.label, "灵历3217年");
        let old = resolve(Some(StoryTimeDef {
            anchor: Some("创世9999年".into()),
            ..Default::default()
        }));
        assert!(old.ordinal < label.ordinal, "后纪元整体晚于前纪元");
        assert!(
            old.range.unwrap().end < label.range.unwrap().start,
            "后纪元的一整年都晚于前纪元"
        );
        let labeled_day = resolve(Some(StoryTimeDef {
            anchor: Some("灵历3217-9-15".into()),
            ..Default::default()
        }));
        assert_eq!(labeled_day.precision, TimePrecisionInfo::Day);

        // 数字开头的标签锚：按年比较，季节词不参与
        let spring = resolve(Some(StoryTimeDef {
            anchor: Some("1023年春".into()),
            ..Default::default()
        }));
        assert_eq!(spring.ordinal, y.ordinal);
        assert_eq!(spring.label, "1023年春");

        // 模糊：有标注、无法定位
        let fuzzy = resolve(Some(StoryTimeDef {
            anchor: Some("某个雨夜".into()),
            ..Default::default()
        }));
        assert_eq!(fuzzy.kind, TimeKind::Fuzzy);
        assert!(fuzzy.has_time() && !fuzzy.comparable());
        assert_eq!(fuzzy.label, "某个雨夜");
        // 未声明纪元的标签同样无法定位
        let unknown_era = resolve(Some(StoryTimeDef {
            anchor: Some("开元三年".into()),
            ..Default::default()
        }));
        assert_eq!(unknown_era.kind, TimeKind::Fuzzy);

        // 只有间隔：没有时间锚，按未设置归类，间隔原样保留
        let gap_only = resolve(Some(StoryTimeDef {
            gap: Some("3天".into()),
            ..Default::default()
        }));
        assert_eq!(gap_only.kind, TimeKind::GapOnly);
        assert!(!gap_only.has_time());
        assert_eq!(gap_only.gap.as_deref(), Some("3天"));

        // 空表等价于未设置
        let empty = resolve(Some(StoryTimeDef::default()));
        assert_eq!(empty.kind, TimeKind::Unset);

        // 时间 + 间隔并存：间隔不影响序数
        let with_gap = resolve(Some(StoryTimeDef {
            year: Some(1023),
            month: Some(9),
            day: Some(15),
            gap: Some("3天".into()),
            anchor: None,
        }));
        assert_eq!(with_gap.ordinal, ymd.ordinal);
        assert_eq!(with_gap.gap.as_deref(), Some("3天"));
    }

    /// 可比较的标签锚优先于数值字段（与编译的时间线检查同一优先级）；
    /// 解析不了的标签也不拖出数值字段来编造时间点
    #[test]
    fn label_anchor_takes_precedence() {
        let both = resolve(Some(StoryTimeDef {
            year: Some(1023),
            anchor: Some("灵历3217年".into()),
            ..Default::default()
        }));
        assert_eq!(both.kind, TimeKind::Label);
        assert_eq!(
            both.ordinal.unwrap() / timeline::ERA_SPAN,
            1,
            "按标签锚落在灵历纪元"
        );

        // 解析不了的标签 + 数值：按数值年比较（与编译的时间线检查同一回退），
        // 标签原文保留；不会因为标签模糊就丢掉可比性
        let fuzzy_with_number = resolve(Some(StoryTimeDef {
            year: Some(1023),
            anchor: Some("某个雨夜".into()),
            ..Default::default()
        }));
        assert_eq!(fuzzy_with_number.kind, TimeKind::Numeric);
        assert_eq!(fuzzy_with_number.ordinal, Some(1023 * 10_000));
        assert_eq!(fuzzy_with_number.label, "1023 年");
        assert_eq!(fuzzy_with_number.anchor.as_deref(), Some("某个雨夜"));

        // 只有模糊标签、没有数值：无法定位
        let fuzzy_only = resolve(Some(StoryTimeDef {
            anchor: Some("某个雨夜".into()),
            ..Default::default()
        }));
        assert_eq!(fuzzy_only.kind, TimeKind::Fuzzy);
        assert_eq!(fuzzy_only.ordinal, None);
        assert_eq!(fuzzy_only.label, "某个雨夜");
    }

    /// 序列化形态是前端 / CLI 的契约：camelCase、空字段不丢
    #[test]
    fn serde_shape_is_camel_case() {
        let info = resolve(time(1023, Some(9), None));
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["kind"], "numeric");
        assert_eq!(json["precision"], "month");
        assert_eq!(json["ordinal"], 10_230_900);
        assert_eq!(json["label"], "1023 年 9 月");
        assert_eq!(json["anchor"], serde_json::Value::Null);
        let fuzzy = serde_json::to_value(resolve(Some(StoryTimeDef {
            anchor: Some("某个雨夜".into()),
            gap: Some("3天".into()),
            ..Default::default()
        })))
        .unwrap();
        assert_eq!(fuzzy["kind"], "fuzzy");
        assert_eq!(fuzzy["gap"], "3天");
        let gap_only = serde_json::to_value(resolve(Some(StoryTimeDef {
            gap: Some("3天".into()),
            ..Default::default()
        })))
        .unwrap();
        assert_eq!(gap_only["kind"], "gapOnly");
    }

    /// 筛选：卷 / 章 / 角色（含「仅确认出场」）/ POV / 时间状态 / 关键词 / 问题
    #[test]
    fn filter_combines_conditions() {
        let mut overview = TimelineOverview {
            chapters: vec![
                ChapterBrief {
                    id: "ch_01".into(),
                    title: "一".into(),
                    volume_order: 1,
                },
                ChapterBrief {
                    id: "ch_02".into(),
                    title: "二".into(),
                    volume_order: 2,
                },
            ],
            ..Default::default()
        };
        let scene = |id: &str,
                     chapter: &str,
                     pov: Option<&str>,
                     appears: &[&str],
                     mentioned: &[&str],
                     title: &str| SceneEntry {
            id: id.into(),
            chapter_id: chapter.into(),
            pov: pov.map(str::to_string),
            appears: appears.iter().map(|s| s.to_string()).collect(),
            mentioned: mentioned.iter().map(|s| s.to_string()).collect(),
            title: Some(title.into()),
            time: SceneTimeInfo {
                kind: TimeKind::Numeric,
                ordinal: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
        overview.scenes = vec![
            scene(
                "sc_01",
                "ch_01",
                Some("c_hero"),
                &["c_hero", "c_old"],
                &["c_ghost"],
                "雨夜初遇",
            ),
            scene("sc_02", "ch_01", None, &[], &["c_hero"], "密信"),
            scene("sc_03", "ch_02", Some("c_hero"), &["c_hero"], &[], "赴京"),
        ];
        overview.scenes[2].time = SceneTimeInfo {
            kind: TimeKind::Unset,
            ..Default::default()
        };
        overview.scenes[1].time = SceneTimeInfo {
            kind: TimeKind::Fuzzy,
            label: "某个雨夜".into(),
            ..Default::default()
        };
        let none = BTreeSet::new();
        let ids = |f: &TimelineFilter, issues: &BTreeSet<String>| {
            f.matching_indices(&overview, issues)
                .into_iter()
                .map(|i| overview.scenes[i].id.clone())
                .collect::<Vec<_>>()
        };

        assert_eq!(
            ids(&TimelineFilter::default(), &none),
            ["sc_01", "sc_02", "sc_03"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    volume: Some(2),
                    ..Default::default()
                },
                &none
            ),
            ["sc_03"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    chapter: Some("ch_01".into()),
                    ..Default::default()
                },
                &none
            ),
            ["sc_01", "sc_02"]
        );
        // 角色涉及：POV / 出场 / 提及任一命中
        assert_eq!(
            ids(
                &TimelineFilter {
                    character: Some("c_hero".into()),
                    ..Default::default()
                },
                &none
            ),
            ["sc_01", "sc_02", "sc_03"]
        );
        // 仅确认出场：只提了名字的不算
        assert_eq!(
            ids(
                &TimelineFilter {
                    character: Some("c_hero".into()),
                    character_confirmed_only: true,
                    ..Default::default()
                },
                &none
            ),
            ["sc_01", "sc_03"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    pov: Some("c_hero".into()),
                    ..Default::default()
                },
                &none
            ),
            ["sc_01", "sc_03"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    time_state: TimeState::Dated,
                    ..Default::default()
                },
                &none
            ),
            ["sc_01"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    time_state: TimeState::Unplaced,
                    ..Default::default()
                },
                &none
            ),
            ["sc_02"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    time_state: TimeState::Unset,
                    ..Default::default()
                },
                &none
            ),
            ["sc_03"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    keyword: Some("赴京".into()),
                    ..Default::default()
                },
                &none
            ),
            ["sc_03"]
        );
        assert_eq!(
            ids(
                &TimelineFilter {
                    keyword: Some("SC_02".into()),
                    ..Default::default()
                },
                &none
            ),
            ["sc_02"],
            "关键词对 ID 也不区分大小写"
        );
        let issues: BTreeSet<String> = ["sc_01", "sc_02"].into_iter().map(str::to_string).collect();
        assert_eq!(
            ids(
                &TimelineFilter {
                    issues_only: true,
                    ..Default::default()
                },
                &issues
            ),
            ["sc_01", "sc_02"]
        );
        // 时间状态不短路其余条件：时间可比 ∧ 有关键词 ∧ 有问题
        assert_eq!(
            ids(
                &TimelineFilter {
                    time_state: TimeState::Dated,
                    keyword: Some("雨夜".into()),
                    issues_only: true,
                    ..Default::default()
                },
                &issues
            ),
            ["sc_01"]
        );
        // 组合：角色 + 仅问题
        assert_eq!(
            ids(
                &TimelineFilter {
                    character: Some("c_hero".into()),
                    issues_only: true,
                    ..Default::default()
                },
                &issues
            ),
            ["sc_01", "sc_02"]
        );
    }

    /// 一个场景条目：ordinal 只管排序，range 是它覆盖的时间范围
    fn entry(
        id: &str,
        kind: TimeKind,
        ordinal: Option<i64>,
        range: Option<TimeRange>,
    ) -> SceneEntry {
        SceneEntry {
            id: id.into(),
            time: SceneTimeInfo {
                kind,
                ordinal,
                range,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// 故事顺序：升序分组，同时间成组且保持阅读序，模糊与未设置殿后；
    /// 组间隔只在两组范围完全分开时才有
    #[test]
    fn story_groups_order_and_tie_break() {
        let point = |day: i64| {
            Some(TimeRange {
                start: day,
                end: day,
            })
        };
        let span = |start: i64, end: i64| Some(TimeRange { start, end });
        let scenes = vec![
            entry("s0", TimeKind::Numeric, Some(200), point(210)),
            entry("s1", TimeKind::Unset, None, None),
            entry("s2", TimeKind::Numeric, Some(100), span(110, 120)),
            entry("s3", TimeKind::Numeric, Some(200), point(210)),
            entry("s4", TimeKind::Fuzzy, None, None),
            entry("s5", TimeKind::GapOnly, None, None),
            entry("s6", TimeKind::Label, Some(200), point(210)),
        ];
        let shape = |groups: &[StoryGroup]| -> Vec<(GroupKind, Vec<&str>, Option<i64>, bool)> {
            groups
                .iter()
                .map(|g| {
                    (
                        g.kind,
                        g.scenes.iter().map(|&i| scenes[i].id.as_str()).collect(),
                        g.gap_days,
                        g.gap_exact,
                    )
                })
                .collect()
        };
        let groups = story_groups(&scenes);
        assert_eq!(
            shape(&groups),
            vec![
                (GroupKind::Dated, vec!["s2"], None, false),
                // 210 − 120：前一组是一段时间，90 天只是下限
                (GroupKind::Dated, vec!["s0", "s3", "s6"], Some(90), false),
                (GroupKind::Unplaced, vec!["s4"], None, false),
                (GroupKind::Unset, vec!["s1", "s5"], None, false),
            ],
            "同序数成组、组内保持阅读序"
        );
        assert_eq!(
            groups[1].time.as_ref().unwrap().label,
            "",
            "组标签取组内首个场景的标签"
        );

        // 裁剪：丢掉空组，间隔按留下的相邻时间组重算
        let keep: BTreeSet<usize> = [1, 2, 3, 4].into_iter().collect();
        let restricted = restrict_story_groups(&groups, &keep);
        assert_eq!(
            shape(&restricted),
            vec![
                (GroupKind::Dated, vec!["s2"], None, false),
                (GroupKind::Dated, vec!["s3"], Some(90), false),
                (GroupKind::Unplaced, vec!["s4"], None, false),
                (GroupKind::Unset, vec!["s1"], None, false),
            ]
        );

        let overview = timeline_overview(&SceneIndex {
            scenes,
            ..Default::default()
        });
        assert_eq!(overview.stats.total, 7);
        assert_eq!(overview.stats.dated, 4);
        assert_eq!(overview.stats.unplaced, 1);
        assert_eq!(overview.stats.unset, 2);
        assert_eq!(overview.stats.earliest.as_ref().unwrap().scene, "s2");
        assert_eq!(overview.stats.latest.as_ref().unwrap().scene, "s0");
        assert_eq!(overview.large_jump_days, timeline::LARGE_JUMP_DAYS);
    }

    /// 与上一组范围重叠的组没有确定的间隔：「2025 年」之后是它年内的一天
    #[test]
    fn overlapping_groups_have_no_certain_gap() {
        let dated = |id: &str, year: i32, month: Option<u8>, day: Option<u8>| SceneEntry {
            id: id.into(),
            time: SceneTimeInfo::resolve(time(year, month, day).as_ref(), &[]),
            ..Default::default()
        };
        let scenes = vec![
            dated("y", 2025, None, None),
            dated("d", 2025, Some(12), Some(31)),
            dated("m", 2026, Some(2), None),
        ];
        let groups = story_groups(&scenes);
        assert_eq!(groups.len(), 3);
        assert_eq!(
            (groups[1].gap_days, groups[1].gap_exact),
            (None, false),
            "「2025 年」包含「2025 年 12 月 31 日」，间隔未定"
        );
        // 除夕 → 2026 年 2 月：确定相隔，但二月可能是一号也可能是廿八，只能说下限
        assert_eq!((groups[2].gap_days, groups[2].gap_exact), (Some(32), false));
    }

    /// 阅读顺序步进：前进 / 回退 / 同一时间 / 大跨度 / 倒叙提示，
    /// 未设时间的场景不改变参照
    type StepRow<'a> = (timeline::StepKind, Option<&'a str>, Option<i64>, bool, bool);

    #[test]
    fn reading_steps_follow_reading_order() {
        let dated =
            |id: &str, year: i32, month: Option<u8>, day: Option<u8>, flashback: bool| SceneEntry {
                id: id.into(),
                time: SceneTimeInfo::resolve(time(year, month, day).as_ref(), &[]),
                flashback,
                ..Default::default()
            };
        let scenes = vec![
            dated("a", 100, Some(1), Some(1), false),
            entry("u", TimeKind::Unset, None, None),
            dated("b", 100, Some(1), Some(15), false),
            dated("c", 100, Some(1), Some(1), false),
            dated("d", 100, Some(1), Some(1), false),
            dated("e", 90, None, None, true),
            dated("f", 1000, None, None, false),
        ];
        let steps = reading_steps(&scenes);
        let shape: Vec<StepRow<'_>> = steps
            .iter()
            .map(|s| (s.kind, s.prev.as_deref(), s.days, s.large, s.narrative))
            .collect();
        use timeline::StepKind::{Backward, First, Forward, Same, Unknown};
        assert_eq!(
            shape,
            vec![
                (First, None, None, false, false),
                (Unknown, Some("a"), None, false, false),
                (Forward, Some("a"), Some(14), false, false),
                (Backward, Some("b"), Some(-14), false, false),
                (Same, Some("c"), Some(0), false, false),
                // 回到 90 年（整年）：至少 3288 天（100-01-01 − 90-12-31）
                (Backward, Some("d"), Some(-3288), true, true),
                // 90 年（整年）→ 1000 年（整年）：至少 332_006 天
                (Forward, Some("e"), Some(332_006), true, false),
            ]
        );
        // 只到年的两端：间隔不是精确值；到日的两端才是
        assert!(!steps[5].exact && !steps[6].exact);
        assert!(steps[2].exact && steps[3].exact && steps[4].exact);
    }

    /// 锚点角色：场景内最强角色胜出、按首见排序、symbol 解析成 ID；只读文件头
    #[test]
    fn anchor_roles_are_strongest_per_scene() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "锚点").unwrap();
        let paths = ProjectPaths::new(tmp.path());
        let structure = r#"[book]
id = "b_root"
title = "锚点"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "同场多段"
fragments = ["f_0001", "f_0002"]

[scene.sc_b]
title = "另一场"
fragments = ["f_0003"]

[scene.sc_orphan]
title = "不在章节里"
fragments = ["f_orphan"]
"#;
        std::fs::write(paths.structure_toml(), structure).unwrap();
        std::fs::create_dir_all(paths.fragments_dir()).unwrap();
        let file = |id: &str, anchors: &str, body: &str| {
            std::fs::write(
                paths.file_for_id(id).unwrap(),
                format!("---\nid: {id}\n{anchors}---\n\n{body}"),
            )
            .unwrap()
        };
        file(
            "f_0001",
            "anchors:\n  - entity: c_01\n    role: mentioned\n  - entity: l_01\n    role: appears\n",
            &"正文".repeat(20_000),
        );
        file(
            "f_0002",
            "anchors:\n  - entity: c_01\n    role: appears\n  - entity: hero\n    role: appears\n  - entity: c_02\n    role: mentioned\n",
            "短正文",
        );
        file("f_0003", "", "无锚点");

        std::fs::create_dir_all(paths.characters_dir()).unwrap();
        for (id, body) in [
            ("c_hero", "symbol = \"hero\"\n"),
            ("c_02", ""),
            // c_03 的 symbol 恰好是 c_02 的 ID：引用「c_02」必须按 ID 解析到 c_02
            ("c_03", "symbol = \"c_02\"\n"),
        ] {
            std::fs::write(
                paths.characters_dir().join(format!("{id}.toml")),
                format!("id = \"{id}\"\n{body}display_name = \"{id}\"\n"),
            )
            .unwrap();
        }
        let entities = load_entities(&paths);

        let structure = StructureFile::from_toml_str(structure).unwrap();
        let mut warnings = Vec::new();
        let roles = collect_anchor_roles(
            &paths,
            &structure,
            &EntityLookup::new(&entities),
            &mut warnings,
        );
        // 没挂在章节下的场景不为它读片段：f_orphan 不存在也不该产生 warning
        assert!(warnings.is_empty(), "{warnings:?}");
        let a = &roles["sc_a"];
        // c_01 在前一片段是提及、后一片段是出场 → 取出场；列表按场景内首见排序
        assert_eq!(a.appears, vec!["c_01", "l_01", "c_hero"]);
        assert_eq!(
            a.mentioned,
            vec!["c_02"],
            "ID 优先于 symbol，与解析管线同序"
        );
        assert!(a.referenced.is_empty());
        assert!(!roles.contains_key("sc_b"));
        assert!(!roles.contains_key("sc_orphan"));
    }

    /// 坏片段不拖垮索引：读不出 / frontmatter 损坏的片段记 warning、锚点按空处理
    #[test]
    fn unreadable_fragments_only_warn() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "坏片段").unwrap();
        let paths = ProjectPaths::new(tmp.path());
        std::fs::write(
            paths.structure_toml(),
            r#"[book]
id = "b_root"
title = "坏片段"
chapters = ["ch_01"]

[chapter.ch_01]
title = "一"
scenes = ["sc_a"]

[scene.sc_a]
title = "一场"
fragments = ["f_gone", "f_bad"]
"#,
        )
        .unwrap();
        std::fs::create_dir_all(paths.fragments_dir()).unwrap();
        std::fs::write(paths.file_for_id("f_bad").unwrap(), "没有 frontmatter").unwrap();

        let index = build_scene_index(&paths).unwrap();
        assert_eq!(index.scenes.len(), 1);
        assert_eq!(index.scenes[0].fragment_count, 2);
        assert!(index.scenes[0].appears.is_empty());
        assert_eq!(index.warnings.len(), 2, "{:?}", index.warnings);
        assert!(index.warnings[0].contains("f_gone"));
        assert!(index.warnings[1].contains("f_bad"));
    }

    /// 端到端：卷 / 章 / 场景编号、出场与地点、模糊时间殿后、空项目
    #[test]
    fn build_index_end_to_end() {
        let empty = tempfile::tempdir().unwrap();
        init_project(empty.path(), "空书").unwrap();
        let empty_index = build_scene_index(&ProjectPaths::new(empty.path())).unwrap();
        assert!(empty_index.scenes.is_empty());
        let empty_overview = timeline_overview(&empty_index);
        assert!(empty_overview.story.is_empty());
        assert_eq!(empty_overview.stats, TimelineStats::default());

        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "雨夜行").unwrap();
        let paths = ProjectPaths::new(tmp.path());
        std::fs::write(
            paths.structure_toml(),
            r#"[book]
id = "b_root"
title = "雨夜行"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01", "sc_01_02"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_02_01"]

[scene.sc_01_01]
title = "渡口"
pov = "c_01"
summary = "初遇"
story_time = { year = 1023, month = 3 }
fragments = ["f_0001"]

[scene.sc_01_02]
title = "回忆：十年前"
function = "倒叙"
story_time = { year = 1013 }
fragments = []

[scene.sc_02_01]
title = "赴京"
story_time = { anchor = "某个雨夜" }
fragments = []

[scene.sc_orphan]
title = "不在章节里"
fragments = []
"#,
        )
        .unwrap();
        std::fs::create_dir_all(paths.fragments_dir()).unwrap();
        std::fs::create_dir_all(paths.characters_dir()).unwrap();
        std::fs::create_dir_all(paths.locations_dir()).unwrap();
        std::fs::write(
            paths.file_for_id("f_0001").unwrap(),
            "---\nid: f_0001\nanchors:\n  - entity: c_01\n    role: appears\n  - entity: l_01\n    role: appears\n---\n\n正文\n",
        )
        .unwrap();
        std::fs::write(
            paths.characters_dir().join("c_01.toml"),
            "id = \"c_01\"\ndisplay_name = \"林川\"\n",
        )
        .unwrap();
        std::fs::write(
            paths.locations_dir().join("l_01.toml"),
            "id = \"l_01\"\ndisplay_name = \"江南\"\n",
        )
        .unwrap();
        // 卷：outline.toml 定义卷，chapters.toml 把第一章归入第 2 卷
        std::fs::write(
            paths.outline_toml(),
            "[[volumes]]\nname = \"第一卷\"\n\n[[volumes]]\nname = \"第二卷 上山\"\n",
        )
        .unwrap();
        std::fs::write(
            paths.chapters_toml(),
            "[[chapters]]\nchapter_id = \"ch_01\"\ntitle = \"第一章\"\nvolume_order = 2\n",
        )
        .unwrap();

        let index = build_scene_index(&paths).unwrap();
        assert_eq!(index.book_title, "雨夜行");
        assert_eq!(
            index.warnings,
            vec!["场景 sc_orphan 未挂在任何章节下，未计入索引".to_string()]
        );
        let vols: Vec<(u32, &str)> = index
            .volumes
            .iter()
            .map(|v| (v.order, v.name.as_str()))
            .collect();
        assert_eq!(vols, vec![(1, "第一卷"), (2, "第二卷 上山")]);
        assert_eq!(index.chapters[0].volume_order, 2);
        assert_eq!(index.chapters[1].volume_order, 0, "未分卷");
        let kinds: Vec<(&str, &str, &str)> = index
            .entities
            .iter()
            .map(|e| (e.id.as_str(), e.kind.as_str(), e.display_name.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![("c_01", "character", "林川"), ("l_01", "location", "江南")]
        );

        let ids: Vec<&str> = index.scenes.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["sc_01_01", "sc_01_02", "sc_02_01"]);
        let first = &index.scenes[0];
        assert_eq!(
            (first.chapter_no, first.scene_no, first.reading_index),
            (1, 1, 0)
        );
        assert_eq!(first.appears, vec!["c_01", "l_01"]);
        assert_eq!(first.first_fragment.as_deref(), Some("f_0001"));
        assert_eq!(first.time.label, "1023 年 3 月");
        assert_eq!(index.scenes[1].scene_no, 2);
        assert_eq!(index.scenes[2].chapter_no, 2);
        assert!(index.scenes[1].flashback, "标题 / 功能带倒叙标记");
        assert!(!first.flashback);

        let overview = timeline_overview(&index);
        let shape: Vec<(GroupKind, Vec<&str>)> = overview
            .story
            .iter()
            .map(|g| {
                (
                    g.kind,
                    g.scenes
                        .iter()
                        .map(|&i| overview.scenes[i].id.as_str())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (GroupKind::Dated, vec!["sc_01_02"]),
                (GroupKind::Dated, vec!["sc_01_01"]),
                (GroupKind::Unplaced, vec!["sc_02_01"]),
            ]
        );
        // 1013 年 → 1023 年 3 月：确定相隔的部分是 1013 年最后一天到 1023 年 3 月 1 日，
        // 只能说下限（3347 天）
        assert_eq!(
            (overview.story[1].gap_days, overview.story[1].gap_exact),
            (Some(3347), false)
        );
        // 阅读序：第二章比第一章晚读，但时间回退落在倒叙场景 → 叙事提示而非问题
        assert_eq!(overview.reading[1].kind, timeline::StepKind::Backward);
        assert!(overview.reading[1].narrative);
        assert_eq!(overview.reading[2].kind, timeline::StepKind::Unknown);
        assert_eq!(overview.stats.dated, 2);
        assert_eq!(overview.stats.unplaced, 1);
        assert_eq!(overview.stats.unset, 0);
    }

    /// 只读查询不写盘：带遗留卷副本的项目，建索引后 chapters.toml / outline.toml 原样
    #[test]
    fn building_index_never_writes_project_files() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "只读").unwrap();
        let paths = ProjectPaths::new(tmp.path());
        let legacy = "[[volumes]]\nname = \"旧卷\"\norder = 1\n\n[[chapters]]\nchapter_id = \"ch_01\"\ntitle = \"一\"\nvolume_order = 1\n";
        std::fs::write(paths.chapters_toml(), legacy).unwrap();
        std::fs::write(paths.outline_toml(), "title = \"灯\"\n").unwrap();

        let index = build_scene_index(&paths).unwrap();
        assert_eq!(index.volumes.len(), 1, "遗留卷副本在内存里对齐进卷列表");

        assert_eq!(
            std::fs::read_to_string(paths.chapters_toml()).unwrap(),
            legacy
        );
        assert_eq!(
            std::fs::read_to_string(paths.outline_toml()).unwrap(),
            "title = \"灯\"\n"
        );
    }

    /// 卷 / 纪元文件损坏时不静默：索引照常建出来，warnings 点名文件；
    /// 文件不存在则没有任何提示
    #[test]
    fn corrupt_optional_sources_are_reported_not_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "坏配置").unwrap();
        let paths = ProjectPaths::new(tmp.path());
        std::fs::create_dir_all(paths.worldview_dir()).unwrap();
        std::fs::write(paths.chapters_toml(), "[[chapters\n").unwrap();
        std::fs::write(paths.outline_toml(), "[[volumes]]\nname = 1\n").unwrap();
        std::fs::write(paths.worldview_timeline_toml(), "eras = [\"创世\"\n").unwrap();

        let index = build_scene_index(&paths).unwrap();
        let joined = index.warnings.join("\n");
        assert!(
            joined.contains("worldview/timeline.toml 解析失败"),
            "{joined}"
        );
        assert!(joined.contains("chapters.toml 解析失败"), "{joined}");
        assert!(joined.contains("outline.toml 解析失败"), "{joined}");
        assert!(index.volumes.is_empty() && index.eras.is_empty());

        // 三个文件都不存在：按「没有这项数据」处理，不产生 warning
        for path in [
            paths.chapters_toml(),
            paths.outline_toml(),
            paths.worldview_timeline_toml(),
        ] {
            std::fs::remove_file(path).unwrap();
        }
        let index = build_scene_index(&paths).unwrap();
        assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    }
}

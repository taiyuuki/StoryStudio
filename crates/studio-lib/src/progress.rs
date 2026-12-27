//! 写作进度看板 — 只读快照的数据形状（第一版只读分析）。
//!
//! 把「计划」（chapters.toml 章节脉络）与「正文」（structure.toml 阅读结构 +
//! 片段文件）按 `chapterId` 关联，回答三个问题：全书已写多少、各卷各章进展
//! 如何、接下来可以继续哪一章。本模块只有数据定义；快照由
//! [`progress_overview`] 构建，字数增量由 [`scene_words_for_fragments`] 给出。
//!
//! 不变量（构建方与消费方共同遵守）：
//! - **只读**：不进写闸、不迁移（不得走 `load_chapters_unified` 这类会落盘的
//!   读取）、不写盘、不调 AI。
//! - **字数口径**：沿用 [`story_ir::count_words`]，按阅读结构里的实际正文统计
//!   （与工作台章节树、编辑器同口径）；与码字统计的手写 / AI 历史累计量无关。
//! - **关联只认 chapterId**：不按标题、不按数组位置。计划章的 `chapter_id` 为
//!   None 是「虚拟计划章」（尚未落实到结构）；structure 里有正文而没有任何计划章
//!   指向它的，是「无计划的正文章」。
//! - **两种独立指标**：计划完成度只看计划里的 `status`（planned / writing /
//!   completed），绝不因为有字就推断完稿；字数进度只看正文。
//! - **不重复累计**：同一片段被多个场景引用、同一正文被多个计划章绑定，都只
//!   算一次并给出提示。
//! - **统计不完整要说清楚**：片段读不出、配置损坏都进 `warnings`；字数因片段
//!   读不出而偏少时 `complete` 为 false。structure.toml 解析失败或不一致属于
//!   整个项目打不开的问题，直接报错（不出快照）。

use serde::Serialize;

// ============================================================================
// progress_overview — 整份只读快照
// ============================================================================

/// 写作进度看板的整份快照
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressOverview {
    /// 书名（structure.toml `[book] title`）
    pub book_title: String,

    /// 全书目标字数（outline.toml `[story] target_words`）；未设或书籍信息读不出为 None
    pub target_words: Option<u64>,

    /// 单章目标字数（outline.toml `[story] chapter_words`）；未设为 None
    pub chapter_target_words: Option<u64>,

    /// 按阅读结构实际正文统计的全书字数（含没有计划的正文章；不重复累计）
    pub total_words: u64,

    /// 阅读结构里的章节数 / 场景数
    pub chapter_count: usize,
    pub scene_count: usize,

    /// 计划章指标（按 chapters.toml 的条数，每条计划算一章）。文件缺失 = 没有计划
    /// （Some 且各项为 0）；文件存在但读不出 = None（配 `plan_unreadable` 提示）
    pub plan: Option<ProgressPlanStats>,

    /// 已声明的卷（outline.toml `[[volumes]]`，数组序即卷序号），附该卷的字数与章数。
    /// 未分卷（序号 0）不在这里，由行的 `volume_order = 0` 表达
    pub volumes: Vec<ProgressVolume>,

    /// 全部行：计划章（含虚拟章）与无计划的正文章，一行一章、不重复。
    /// 顺序固定：先按卷（未分卷排最后），卷内先计划章（按计划序号）、再无计划的
    /// 正文章（按阅读序）。消费方可另行排序，但归属不随顺序变化
    pub chapters: Vec<ProgressChapter>,

    /// 统计不完整 / 计划与正文对不上的提示，逐条展示
    pub warnings: Vec<ProgressWarning>,

    /// 字数统计是否完整：false = 有片段读不出，全书与相关章的字数偏少
    pub complete: bool,
}

/// 计划章指标：四个数都是 chapters.toml 的条数
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressPlanStats {
    pub total: usize,
    pub planned: usize,
    pub writing: usize,
    pub completed: usize,
}

/// 一卷的汇总
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressVolume {
    /// 卷序号（1-based，数组序）
    pub order: u32,
    pub name: String,
    pub theme: Option<String>,
    pub summary: Option<String>,
    /// 落在这一卷的计划章数
    pub chapter_count: usize,
    /// 这一卷已关联正文的总字数
    pub word_count: u64,
}

/// 看板上的一行：一章的计划与正文
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressChapter {
    /// structure.toml 的章节 ID。虚拟计划章为 None；计划指向了不存在的章节时保留
    /// 计划里写的 ID（配 `dangling_plan_ref` 提示，`reading_index` 为 None）
    pub chapter_id: Option<String>,

    /// 显示标题：有正文取 structure 的章节标题，否则取计划标题
    pub title: String,

    /// 阅读序下标（structure.toml `book.chapters` 里的位置，0-based）；没有正文为 None
    pub reading_index: Option<usize>,

    /// 所属卷序号；0 = 未分卷（计划没分卷，或根本没有计划）
    pub volume_order: u32,

    /// 本章实际正文字数（各场景之和，不重复累计）
    pub word_count: u64,
    pub fragment_count: usize,

    /// 本章场景（阅读序）；没有正文为空数组。「继续写作」从这里挑场景
    pub scenes: Vec<ProgressScene>,

    /// 计划信息；没有计划章指向本章为 None
    pub plan: Option<ProgressPlan>,

    /// 除本行挂的那一条之外，还有几条计划章绑到同一正文（0 = 正常）
    pub duplicate_plan_count: usize,
}

/// 一条章节计划（chapters.toml 的一条）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressPlan {
    /// 在 chapters.toml 里的序号（1-based）；同名章靠它区分
    pub index: usize,
    pub title: String,

    /// planned | writing | completed（非法值按 planned 计并给提示）
    pub status: String,
    pub summary: Option<String>,
    pub goal: Option<String>,
    pub beats: Vec<String>,
    pub hook: Option<String>,
    pub notes: Option<String>,
}

/// 一个场景的正文字数
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressScene {
    pub id: String,
    pub chapter_id: String,
    pub title: Option<String>,
    /// structure 里列出的片段数（含读不出的）
    pub fragment_count: usize,
    pub word_count: u64,
}

/// 一条提示
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressWarning {
    /// unreadable_fragment | missing_fragment | duplicate_fragment_binding
    /// | duplicate_plan_binding | dangling_plan_ref | invalid_plan_status
    /// | unknown_volume | plan_unreadable | meta_unreadable
    pub kind: String,
    /// 涉及的对象（片段 / 场景 / 章节 ID、计划章标题等），便于定位；没有就 None
    pub subject: Option<String>,
    pub message: String,
}

// ============================================================================
// scene_words_for_fragments — 按变更片段重算所属场景的字数
// ============================================================================

/// 一批片段变更之后，受影响场景的最新字数（只读这些场景的片段，不扫全书）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneWordsReport {
    /// 每个受影响场景一条（去重，阅读序）
    pub scenes: Vec<SceneWordsEntry>,
    /// 不在阅读结构任何场景里的片段（孤儿文件 / 已从结构移除）
    pub unknown_fragment_ids: Vec<String>,
    /// 列在结构里但读不出的片段（对应场景的字数偏少）
    pub unreadable_fragment_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneWordsEntry {
    pub scene_id: String,
    pub chapter_id: String,
    /// structure 里列出的片段数（含读不出的）
    pub fragment_count: usize,
    pub word_count: u64,
}

// ============================================================================
// 实现 — 只读快照构建
// ============================================================================

use std::collections::{HashMap, HashSet};

use story_project_format::{
    fragment_file::FragmentFile, is_valid_status, unified_groups, unify_volumes, ChapterDef,
    ChaptersFile, OutlineFile, ProjectPaths, SceneDef, StructureFile,
};

use crate::error::StudioError;

/// 读 structure.toml（阅读结构的唯一真相源）。文件缺失 / 解析失败属于「整个
/// 项目打不开」级别的问题，直接报错不出快照；错误说法与桌面端
/// `dto.rs::load_chapter_dtos` 一致。
fn load_structure(paths: &ProjectPaths) -> Result<StructureFile, StudioError> {
    let path = paths.structure_toml();
    let content = std::fs::read_to_string(&path)
        .map_err(|e| StudioError::Io(format!("读取 {} 失败: {e}", path.display())))?;
    StructureFile::from_toml_str(&content)
        .map_err(|e| StudioError::Config(format!("structure.toml 解析失败: {e}")))
}

/// 阅读序展开的一章：章节 ID、定义，及其场景（按 `ch_def.scenes` 顺序）
struct ReadingChapter<'a> {
    /// 0-based 阅读序下标
    index: usize,
    id: &'a str,
    def: &'a ChapterDef,
    scenes: Vec<ReadingScene<'a>>,
}

struct ReadingScene<'a> {
    id: &'a str,
    def: &'a SceneDef,
}

/// 把 structure.toml 展开成阅读序（章节按 `book.chapters` 顺序、场景按
/// `ch_def.scenes` 顺序），口径与 `load_chapter_dtos` 相同：引用缺失直接
/// `Err`。structure 里未被 `book.chapters` 引用的孤立章节 / 场景定义与
/// `load_chapter_dtos` 一样忽略——不参与字数统计，也不出行。
fn reading_order(structure: &StructureFile) -> Result<Vec<ReadingChapter<'_>>, StudioError> {
    let mut out = Vec::new();
    for (index, ch_id) in structure.book.chapters.iter().enumerate() {
        let ch_def = structure.chapter.get(ch_id).ok_or_else(|| {
            StudioError::Config(format!(
                "structure.toml 不一致: 章节 {ch_id} 在 book.chapters 中但缺少定义"
            ))
        })?;
        let mut scenes = Vec::new();
        for sc_id in &ch_def.scenes {
            let sc_def = structure.scene.get(sc_id).ok_or_else(|| {
                StudioError::Config(format!(
                    "structure.toml 不一致: 场景 {sc_id} 在章节 scenes 中但缺少定义"
                ))
            })?;
            scenes.push(ReadingScene {
                id: sc_id,
                def: sc_def,
            });
        }
        out.push(ReadingChapter {
            index,
            id: ch_id,
            def: ch_def,
            scenes,
        });
    }
    Ok(out)
}

/// 片段读取结果三态——区分 `missing_fragment`（只提示）与
/// `unreadable_fragment`（提示 + `complete` 置 false）两种提示
enum FragmentWords {
    /// 读到正文并完成字数统计
    Words(u64),
    /// ID 非法或文件不存在（missing_fragment）
    Missing,
    /// 文件存在但读不出 / 解析失败（unreadable_fragment）
    Unreadable,
}

/// 读一个片段并统计正文字数。
///
/// 仓库里现成的片段读取各有侧重、口径不合：`scene_index` 只读 frontmatter
/// 头部（时间线锚点用），`fragment.rs` 侧只写不读；桌面端 `dto.rs::load_fragment_file`
/// 在 app 层、库层引用不到（且返回值不区分「不存在」与「解析失败」）。这里按
/// 字数统计的需要写一个最小私有辅助，口径与 `load_chapter_dtos` / `get_scene`
/// 一致：`paths.file_for_id` 定位 + `FragmentFile::parse` + [`story_ir::count_words`]。
fn read_fragment_words(paths: &ProjectPaths, fragment_id: &str) -> FragmentWords {
    let Some(path) = paths.file_for_id(fragment_id) else {
        return FragmentWords::Missing;
    };
    if !path.exists() {
        return FragmentWords::Missing;
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(_) => return FragmentWords::Unreadable,
    };
    match FragmentFile::parse(&content) {
        Ok(ff) => FragmentWords::Words(u64::from(story_ir::count_words(&ff.text))),
        Err(_) => FragmentWords::Unreadable,
    }
}

/// 一章的字数统计（与 [`reading_order`] 的展开顺序对齐）
struct ChapterWords {
    /// 归入本章的字数（片段去重后）
    word_count: u64,
    /// 各场景的字数（场景内全部可读片段之和，不去重）
    scene_words: Vec<u64>,
}

/// 沿阅读序逐场景读片段并统计字数。场景字数 = 该场景列出的全部片段之和
/// （读不出的跳过）；章 / 全书字数对片段 ID 去重——同一片段全书多处出现只
/// 累计一次（归属首次出现的场景），每多出一次给一条 `duplicate_fragment_binding`。
fn count_words_along_reading(
    paths: &ProjectPaths,
    reading: &[ReadingChapter<'_>],
    warnings: &mut Vec<ProgressWarning>,
) -> (Vec<ChapterWords>, u64) {
    let mut counted: HashSet<&str> = HashSet::new();
    let mut total_words = 0u64;
    let mut out = Vec::with_capacity(reading.len());

    for ch in reading {
        let mut chapter_words = 0u64;
        let mut scene_words = Vec::with_capacity(ch.scenes.len());
        for scene in &ch.scenes {
            let mut words = 0u64;
            for fid in &scene.def.fragments {
                match read_fragment_words(paths, fid) {
                    FragmentWords::Words(w) => {
                        // 场景字数含该场景列出的每个可读片段（重复的也计）
                        words += w;
                        if counted.insert(fid) {
                            // 全书首次出现：计入本章与全书
                            chapter_words += w;
                            total_words += w;
                        } else {
                            warnings.push(ProgressWarning {
                                kind: "duplicate_fragment_binding".into(),
                                subject: Some((*fid).to_string()),
                                message: format!(
                                    "片段 {fid} 被多个场景引用，全书字数只计一次（归属首次出现的场景）"
                                ),
                            });
                        }
                    }
                    FragmentWords::Missing => warnings.push(ProgressWarning {
                        kind: "missing_fragment".into(),
                        subject: Some((*fid).to_string()),
                        message: format!("片段 {fid} 文件不存在，字数未计入"),
                    }),
                    FragmentWords::Unreadable => {
                        warnings.push(ProgressWarning {
                            kind: "unreadable_fragment".into(),
                            subject: Some((*fid).to_string()),
                            message: format!("片段 {fid} 无法读取，字数未计入"),
                        });
                    }
                }
            }
            scene_words.push(words);
        }
        out.push(ChapterWords {
            word_count: chapter_words,
            scene_words,
        });
    }

    (out, total_words)
}

/// 构建整份只读快照。全程只读，不进写闸、不迁移、不写盘（卷的遗留副本只在
/// 内存里统一，绝不走 `load_chapters_unified` 那样的落盘迁移）。
pub fn progress_overview(paths: &ProjectPaths) -> Result<ProgressOverview, StudioError> {
    let structure = load_structure(paths)?;
    let reading = reading_order(&structure)?;
    let scene_count: usize = reading.iter().map(|ch| ch.scenes.len()).sum();

    let mut warnings = Vec::new();
    let (chapter_words, total_words, complete) = {
        let (words, total) = count_words_along_reading(paths, &reading, &mut warnings);
        // complete = false 当且仅当出现过 unreadable_fragment（missing 只提示）
        let complete = warnings.iter().all(|w| w.kind != "unreadable_fragment");
        (words, total, complete)
    };

    // outline.toml：文件不存在或为空按默认；存在但读不出 → 目标与卷都不可用，
    // 给 meta_unreadable（书名始终取 structure 的标题）
    let mut outline_ok = true;
    let mut outline = match std::fs::read_to_string(paths.outline_toml()) {
        Ok(content) if !content.trim().is_empty() => match OutlineFile::from_toml_str(&content) {
            Ok(outline) => outline,
            Err(err) => {
                outline_ok = false;
                warnings.push(ProgressWarning {
                    kind: "meta_unreadable".into(),
                    subject: None,
                    message: format!("outline.toml 解析失败: {err}，目标字数与卷信息不可用"),
                });
                OutlineFile::default()
            }
        },
        _ => OutlineFile::default(),
    };

    // chapters.toml：文件不存在或为空 = 没有计划（plan Some 全 0，无提示）；
    // 存在但读不出 = plan None + plan_unreadable，正文行照常统计
    let mut chapters_ok = true;
    let mut chapters = match std::fs::read_to_string(paths.chapters_toml()) {
        Ok(content) if !content.trim().is_empty() => match ChaptersFile::from_toml_str(&content) {
            Ok(chapters) => chapters,
            Err(err) => {
                chapters_ok = false;
                warnings.push(ProgressWarning {
                    kind: "plan_unreadable".into(),
                    subject: None,
                    message: format!("chapters.toml 解析失败: {err}，章节计划不可用"),
                });
                ChaptersFile::default()
            }
        },
        _ => ChaptersFile::default(),
    };

    // 卷统一只在两份文件都解析成功时做，且只在内存里合并（unify_volumes 是
    // 纯内存操作；落盘迁移是 load_chapters_unified 的事，只读快照不走）。
    // 任一损坏则不合并：outline 损坏 → 卷为空；chapters 损坏 → 卷取 outline 侧。
    if outline_ok && chapters_ok {
        unify_volumes(&mut outline, &mut chapters);
    }
    let mut volumes: Vec<ProgressVolume> = unified_groups(&outline)
        .into_iter()
        .map(|v| ProgressVolume {
            order: v.order,
            name: v.name,
            theme: v.theme,
            summary: v.summary,
            chapter_count: 0,
            word_count: 0,
        })
        .collect();

    // 目标字数：Some(0) 视为未设（避免前端拿它做除数）
    let target_words = outline.story.target_words.filter(|&w| w > 0);
    let chapter_target_words = outline.story.chapter_words.filter(|&w| w > 0);

    // ── 计划 → 行 ─────────────────────────────────────────────
    // 行的排序键：卷（未分卷排最后）→ 计划章先于无计划正文章 → 计划序号 /
    // 阅读序。sort_kind: 0 = 有计划的行，1 = 无计划的正文章
    struct Row {
        chapter_id: Option<String>,
        title: String,
        reading_index: Option<usize>,
        volume_order: u32,
        word_count: u64,
        fragment_count: usize,
        scenes: Vec<ProgressScene>,
        plan: Option<ProgressPlan>,
        duplicate_plan_count: usize,
        sort_section: u32,
        sort_kind: u8,
        sort_order: usize,
    }

    let section = |vo: u32| if vo == 0 { u32::MAX } else { vo };
    // 阅读序章节 ID → 下标，供计划绑定与「继续写作」场景映射
    let reading_by_id: HashMap<&str, usize> = reading
        .iter()
        .enumerate()
        .map(|(i, ch)| (ch.id, i))
        .collect();
    let mut rows: Vec<Row> = Vec::new();
    // 已绑定计划的正文章 → 胜出的计划序号（duplicate_plan_binding 按「一行一章」合并）
    let mut bound: HashMap<&str, usize> = HashMap::new();
    // 未声明的卷序号 → (引用它的计划条数, 第一条计划标题)；循环结束后逐卷聚合
    // 出一条提示，避免几百条计划引用同一个坏卷号时逐条刷屏
    let mut unknown_volumes: HashMap<u32, (usize, String)> = HashMap::new();
    let mut plan_stats = ProgressPlanStats {
        total: 0,
        planned: 0,
        writing: 0,
        completed: 0,
    };

    for (i, entry) in chapters.chapters.iter().enumerate() {
        let plan_index = i + 1;
        plan_stats.total += 1;

        // 状态归一化：非法值写成 planned（前端好查标签），计数按 planned 并提示
        let status = if is_valid_status(&entry.status) {
            entry.status.clone()
        } else {
            warnings.push(ProgressWarning {
                kind: "invalid_plan_status".into(),
                subject: Some(entry.title.clone()),
                message: format!(
                    "计划「{}」的状态值 \"{}\" 非法（应为 planned / writing / completed），按 planned 处理",
                    entry.title, entry.status
                ),
            });
            "planned".to_string()
        };
        match status.as_str() {
            "writing" => plan_stats.writing += 1,
            "completed" => plan_stats.completed += 1,
            _ => plan_stats.planned += 1,
        }

        // 卷号：统一后的值；引用未声明的卷按未分卷（0）处理，提示先聚合、
        // 循环后逐卷出一条。outline 读不出时卷信息不可用已由 meta_unreadable
        // 说明，不再逐条报（直接按未分卷）
        let mut volume_order = entry.volume_order;
        if volume_order > 0 && volume_order as usize > volumes.len() {
            if outline_ok {
                let stats = unknown_volumes
                    .entry(volume_order)
                    .or_insert((0, entry.title.clone()));
                stats.0 += 1;
            }
            volume_order = 0;
        }

        let plan = ProgressPlan {
            index: plan_index,
            title: entry.title.clone(),
            status,
            summary: entry.summary.clone(),
            goal: entry.goal.clone(),
            beats: entry.beats.clone(),
            hook: entry.hook.clone(),
            notes: entry.notes.clone(),
        };

        match &entry.chapter_id {
            // 只认阅读结构（book.chapters）里的章节：definition 存在但未被
            // book.chapters 引用的孤立章节不算（与 load_chapter_dtos 忽略孤
            // 立定义的口径一致），指向它的计划按失效引用处理
            Some(ch_id) if reading_by_id.contains_key(ch_id.as_str()) => {
                if let Some(first) = bound.get(ch_id.as_str()) {
                    // 该正文章已绑了别的计划：只按首条展示，本条不再单独出行
                    warnings.push(ProgressWarning {
                        kind: "duplicate_plan_binding".into(),
                        subject: Some(ch_id.clone()),
                        message: format!(
                            "章节 {ch_id} 被多条计划绑定，只按第 {first} 条展示；「{}」（第 {plan_index} 条）不单独成行",
                            entry.title
                        ),
                    });
                    if let Some(row) = rows
                        .iter_mut()
                        .find(|r| r.chapter_id.as_deref() == Some(ch_id.as_str()))
                    {
                        row.duplicate_plan_count += 1;
                    }
                } else {
                    // 绑定到正文章：行用 structure 的章节标题与正文字数
                    bound.insert(ch_id.as_str(), plan_index);
                    let ci = reading_by_id[ch_id.as_str()];
                    let ch = &reading[ci];
                    rows.push(Row {
                        chapter_id: Some(ch_id.clone()),
                        title: ch.def.title.clone(),
                        reading_index: Some(ch.index),
                        volume_order,
                        word_count: chapter_words[ci].word_count,
                        fragment_count: ch.scenes.iter().map(|s| s.def.fragments.len()).sum(),
                        scenes: ch
                            .scenes
                            .iter()
                            .enumerate()
                            .map(|(si, sc)| ProgressScene {
                                id: sc.id.to_string(),
                                chapter_id: ch.id.to_string(),
                                title: sc.def.title.clone(),
                                fragment_count: sc.def.fragments.len(),
                                word_count: chapter_words[ci].scene_words[si],
                            })
                            .collect(),
                        plan: Some(plan),
                        duplicate_plan_count: 0,
                        sort_section: section(volume_order),
                        sort_kind: 0,
                        sort_order: plan_index,
                    });
                }
            }
            Some(ch_id) => {
                // 指向了不存在的章节：失效引用，单独成行（无正文）
                warnings.push(ProgressWarning {
                    kind: "dangling_plan_ref".into(),
                    subject: Some(entry.title.clone()),
                    message: format!(
                        "计划「{}」指向的章节 {ch_id} 在 structure.toml 中不存在",
                        entry.title
                    ),
                });
                rows.push(Row {
                    chapter_id: Some(ch_id.clone()),
                    title: entry.title.clone(),
                    reading_index: None,
                    volume_order,
                    word_count: 0,
                    fragment_count: 0,
                    scenes: Vec::new(),
                    plan: Some(plan),
                    duplicate_plan_count: 0,
                    sort_section: section(volume_order),
                    sort_kind: 0,
                    sort_order: plan_index,
                });
            }
            None => {
                // 虚拟计划章（尚未落实到结构）
                rows.push(Row {
                    chapter_id: None,
                    title: entry.title.clone(),
                    reading_index: None,
                    volume_order,
                    word_count: 0,
                    fragment_count: 0,
                    scenes: Vec::new(),
                    plan: Some(plan),
                    duplicate_plan_count: 0,
                    sort_section: section(volume_order),
                    sort_kind: 0,
                    sort_order: plan_index,
                });
            }
        }
    }

    // ── 未声明卷的提示：逐卷聚合出一条（卷号升序保证确定性） ──────────
    let mut unknown_orders: Vec<u32> = unknown_volumes.keys().copied().collect();
    unknown_orders.sort_unstable();
    for order in unknown_orders {
        let (count, first_title) = &unknown_volumes[&order];
        warnings.push(ProgressWarning {
            kind: "unknown_volume".into(),
            subject: Some(first_title.clone()),
            message: format!(
                "卷序号 {order} 未声明（{count} 条计划引用：第一条「{first_title}」），按未分卷处理"
            ),
        });
    }

    // ── 无计划的正文章 → 行（永远未分卷，排在该卷计划章之后） ──────────
    for (ci, ch) in reading.iter().enumerate() {
        if bound.contains_key(ch.id) {
            continue;
        }
        rows.push(Row {
            chapter_id: Some(ch.id.to_string()),
            title: ch.def.title.clone(),
            reading_index: Some(ch.index),
            volume_order: 0,
            word_count: chapter_words[ci].word_count,
            fragment_count: ch.scenes.iter().map(|s| s.def.fragments.len()).sum(),
            scenes: ch
                .scenes
                .iter()
                .enumerate()
                .map(|(si, sc)| ProgressScene {
                    id: sc.id.to_string(),
                    chapter_id: ch.id.to_string(),
                    title: sc.def.title.clone(),
                    fragment_count: sc.def.fragments.len(),
                    word_count: chapter_words[ci].scene_words[si],
                })
                .collect(),
            plan: None,
            duplicate_plan_count: 0,
            sort_section: u32::MAX,
            sort_kind: 1,
            sort_order: ch.index,
        });
    }

    // 行序：先按卷（未分卷最后），卷内先计划章（按计划序号）再无计划正文章（按阅读序）
    rows.sort_by_key(|r| (r.sort_section, r.sort_kind, r.sort_order));

    // 卷汇总：落在该卷的行数与字数（无计划的正文章永远在 0 卷，不进 volumes）
    for row in &rows {
        if row.volume_order > 0 {
            if let Some(v) = volumes.iter_mut().find(|v| v.order == row.volume_order) {
                v.chapter_count += 1;
                v.word_count += row.word_count;
            }
        }
    }

    Ok(ProgressOverview {
        book_title: structure.book.title.clone(),
        target_words,
        chapter_target_words,
        total_words,
        chapter_count: structure.book.chapters.len(),
        scene_count,
        // chapters.toml 存在但读不出 → None（其余情况都是 Some：没有计划 = Some 全 0）
        plan: chapters_ok.then_some(plan_stats),
        volumes,
        chapters: rows
            .into_iter()
            .map(|r| ProgressChapter {
                chapter_id: r.chapter_id,
                title: r.title,
                reading_index: r.reading_index,
                volume_order: r.volume_order,
                word_count: r.word_count,
                fragment_count: r.fragment_count,
                scenes: r.scenes,
                plan: r.plan,
                duplicate_plan_count: r.duplicate_plan_count,
            })
            .collect(),
        warnings,
        complete,
    })
}

/// 一批片段变更之后，重算受影响场景的最新字数。只读受影响场景（完整重读其
/// 全部片段），不扫全书、不写盘。
pub fn scene_words_for_fragments(
    paths: &ProjectPaths,
    fragment_ids: &[String],
) -> Result<SceneWordsReport, StudioError> {
    // 去重（保留首次出现顺序）；空输入直接返回，连 structure 都不读
    let mut seen: HashSet<&str> = HashSet::new();
    let requested: Vec<&str> = fragment_ids
        .iter()
        .map(String::as_str)
        .filter(|id| seen.insert(id))
        .collect();
    if requested.is_empty() {
        return Ok(SceneWordsReport {
            scenes: Vec::new(),
            unknown_fragment_ids: Vec::new(),
            unreadable_fragment_ids: Vec::new(),
        });
    }

    let structure = load_structure(paths)?;
    let reading = reading_order(&structure)?;
    let requested_set: HashSet<&str> = requested.iter().copied().collect();

    // 受影响场景：阅读序遍历，含至少一个请求片段的各出一条
    let mut unknown_fragment_ids: Vec<String> = Vec::new();
    for id in &requested {
        if !reading.iter().any(|ch| {
            ch.scenes
                .iter()
                .any(|sc| sc.def.fragments.iter().any(|f| f == id))
        }) {
            unknown_fragment_ids.push((*id).to_string());
        }
    }

    // 完整重读受影响场景的全部片段（不只请求的那几个），字数口径同上；
    // 读不出 / 不存在的片段进 unreadable_fragment_ids（让前端知道场景字数偏少）
    let mut unreadable_fragment_ids: Vec<String> = Vec::new();
    let mut scenes = Vec::new();
    for ch in &reading {
        for sc in &ch.scenes {
            if !sc
                .def
                .fragments
                .iter()
                .any(|f| requested_set.contains(f.as_str()))
            {
                continue;
            }
            let mut word_count = 0u64;
            for fid in &sc.def.fragments {
                match read_fragment_words(paths, fid) {
                    FragmentWords::Words(w) => word_count += w,
                    FragmentWords::Missing | FragmentWords::Unreadable => {
                        if !unreadable_fragment_ids.iter().any(|u| u == fid) {
                            unreadable_fragment_ids.push(fid.clone());
                        }
                    }
                }
            }
            scenes.push(SceneWordsEntry {
                scene_id: sc.id.to_string(),
                chapter_id: ch.id.to_string(),
                fragment_count: sc.def.fragments.len(),
                word_count,
            });
        }
    }

    Ok(SceneWordsReport {
        scenes,
        unknown_fragment_ids,
        unreadable_fragment_ids,
    })
}

// ============================================================================
// 测试 — tempdir 手写 toml / 片段文件
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// n 个中文字组成的正文串（count_words 对 CJK 每字计 1）
    fn zh(n: usize) -> String {
        "字".repeat(n)
    }

    /// 写一个片段文件（frontmatter + 正文），格式同 fragment_file.rs 的样例
    fn write_fragment(paths: &ProjectPaths, id: &str, body: &str) {
        let path = paths.file_for_id(id).expect("片段 ID 应合法");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("---\nid: {id}\n---\n\n{body}\n")).unwrap();
    }

    /// 在临时目录手写 toml 与片段文件搭一本最小书（只写这些文件，不落其它）
    fn build_project(
        structure: &str,
        outline: Option<&str>,
        chapters: Option<&str>,
        fragments: &[(&str, &str)],
    ) -> (tempfile::TempDir, ProjectPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = ProjectPaths::new(tmp.path());
        std::fs::create_dir_all(paths.root()).unwrap();
        std::fs::write(paths.structure_toml(), structure).unwrap();
        if let Some(outline) = outline {
            std::fs::write(paths.outline_toml(), outline).unwrap();
        }
        if let Some(chapters) = chapters {
            std::fs::write(paths.chapters_toml(), chapters).unwrap();
        }
        for (id, body) in fragments {
            write_fragment(&paths, id, body);
        }
        (tmp, paths)
    }

    /// 三章四场景的阅读结构：ch_01 两个场景、ch_02 / ch_03 各一个
    const STRUCTURE_3CH: &str = r#"
[book]
id = "b_0001"
title = "验收书"
chapters = ["ch_01", "ch_02", "ch_03"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_a", "sc_01_b"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_02_a"]

[chapter.ch_03]
title = "第三章"
scenes = ["sc_03_a"]

[scene.sc_01_a]
title = "推门"
fragments = ["f_a1"]

[scene.sc_01_b]
fragments = ["f_a2"]

[scene.sc_02_a]
title = "渡河"
fragments = ["f_b1"]

[scene.sc_03_a]
fragments = ["f_c1"]
"#;

    /// 主管验收第 2 条的数字：ch_01 completed 400 字（250 + 150）、ch_02 writing
    /// 200 字、一条虚拟计划章、ch_03 100 字无计划；目标 1000 / 单章 300
    fn build_acceptance_book() -> (tempfile::TempDir, ProjectPaths) {
        build_project(
            STRUCTURE_3CH,
            Some(
                r#"
[story]
target_words = 1000
chapter_words = 300

[[volumes]]
name = "第一卷 风起"
"#,
            ),
            Some(
                r#"
[[chapters]]
chapter_id = "ch_01"
title = "第一章"
volume_order = 1
status = "completed"

[[chapters]]
chapter_id = "ch_02"
title = "第二章"
volume_order = 1
status = "writing"

[[chapters]]
title = "第三章（虚拟）"
status = "planned"
"#,
            ),
            &[
                ("f_a1", &zh(250)),
                ("f_a2", &zh(150)),
                ("f_b1", &zh(200)),
                // ASCII 连续串计 1（"ok ok" = 2 而不是 4），与 story_ir::count_words 同口径
                ("f_c1", &format!("ok ok{}", zh(98))),
            ],
        )
    }

    fn warning_kinds(ov: &ProgressOverview) -> Vec<&str> {
        ov.warnings.iter().map(|w| w.kind.as_str()).collect()
    }

    // ── 1. 主管验收第 2 条的数字 ──────────────────────────────────

    #[test]
    fn acceptance_numbers_match() {
        let (_tmp, paths) = build_acceptance_book();
        let ov = progress_overview(&paths).unwrap();

        // 全书 700 / 目标 1000 / 单章目标 300
        assert_eq!(ov.total_words, 700, "ch_01 400 + ch_02 200 + ch_03 100");
        assert_eq!(ov.target_words, Some(1000));
        assert_eq!(ov.chapter_target_words, Some(300));

        // 计划 3 条：completed / writing / planned 各 1
        let plan = ov.plan.as_ref().unwrap();
        assert_eq!(
            (plan.total, plan.planned, plan.writing, plan.completed),
            (3, 1, 1, 1)
        );

        // 行序 [ch_01, ch_02, 虚拟章, ch_03]
        assert_eq!(ov.chapters.len(), 4);
        assert_eq!(ov.chapters[0].chapter_id.as_deref(), Some("ch_01"));
        assert_eq!(ov.chapters[1].chapter_id.as_deref(), Some("ch_02"));
        assert_eq!(
            ov.chapters[2].chapter_id, None,
            "第三条计划没有 chapter_id → 虚拟章"
        );
        assert_eq!(ov.chapters[3].chapter_id.as_deref(), Some("ch_03"));

        // 逐章字数与场景
        assert_eq!(ov.chapters[0].word_count, 400);
        assert_eq!(ov.chapters[0].fragment_count, 2);
        assert_eq!(ov.chapters[0].scenes[0].word_count, 250);
        assert_eq!(ov.chapters[0].scenes[1].word_count, 150);
        assert_eq!(ov.chapters[1].word_count, 200);
        assert_eq!(ov.chapters[0].plan.as_ref().unwrap().status, "completed");
        assert_eq!(ov.chapters[1].plan.as_ref().unwrap().status, "writing");

        // 无计划的正文章：plan None、未分卷，标题取 structure
        assert!(ov.chapters[3].plan.is_none());
        assert_eq!(ov.chapters[3].volume_order, 0);
        assert_eq!(ov.chapters[3].title, "第三章");
        assert_eq!(ov.chapters[3].reading_index, Some(2));
        assert_eq!(
            ov.chapters[3].word_count, 100,
            "ASCII 串计 1：\"ok ok\" + 98 字 = 100"
        );

        // 虚拟章行：标题取计划标题
        assert_eq!(ov.chapters[2].title, "第三章（虚拟）");
        assert_eq!(ov.chapters[2].reading_index, None);

        // 汇总
        assert_eq!(ov.chapter_count, 3);
        assert_eq!(ov.scene_count, 4);
        assert_eq!(ov.volumes.len(), 1);
        assert_eq!(ov.volumes[0].word_count, 600, "卷字数 = ch_01 + ch_02");
        assert_eq!(ov.volumes[0].chapter_count, 2);
        assert!(ov.complete);
        assert!(ov.warnings.is_empty(), "正常书没有提示：{:?}", ov.warnings);
    }

    // ── 2. 调换计划顺序、同名不改变归属 ────────────────────────────

    #[test]
    fn plan_order_and_same_title_do_not_change_binding() {
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some("[[volumes]]\nname = \"第一卷 风起\"\n"),
            Some(
                r#"
[[chapters]]
title = "第三章（虚拟）"
status = "planned"

[[chapters]]
chapter_id = "ch_02"
title = "同名章"
volume_order = 1
status = "writing"

[[chapters]]
chapter_id = "ch_01"
title = "同名章"
volume_order = 1
status = "completed"
"#,
            ),
            &[
                ("f_a1", &zh(250)),
                ("f_a2", &zh(150)),
                ("f_b1", &zh(200)),
                ("f_c1", &zh(100)),
            ],
        );
        let ov = progress_overview(&paths).unwrap();

        // 归属不变：ch_01 仍 400 字 completed、ch_02 仍 200 字 writing，
        // reading_index 按正文结构、显示标题取 structure 的章节标题（不取同名计划标题）
        assert_eq!(
            ov.chapters[0].chapter_id.as_deref(),
            Some("ch_02"),
            "卷内按计划序：ch_02 的计划在前"
        );
        assert_eq!(ov.chapters[0].word_count, 200);
        assert_eq!(ov.chapters[0].plan.as_ref().unwrap().status, "writing");
        assert_eq!(ov.chapters[0].plan.as_ref().unwrap().index, 2);
        assert_eq!(ov.chapters[0].reading_index, Some(1));
        assert_eq!(ov.chapters[0].title, "第二章", "有正文取 structure 标题");
        assert_eq!(ov.chapters[1].chapter_id.as_deref(), Some("ch_01"));
        assert_eq!(ov.chapters[1].word_count, 400);
        assert_eq!(ov.chapters[1].plan.as_ref().unwrap().status, "completed");
        assert_eq!(ov.chapters[1].plan.as_ref().unwrap().index, 3);
        assert_eq!(ov.chapters[1].reading_index, Some(0));
        assert_eq!(ov.chapters[1].title, "第一章");

        // 虚拟 / 无计划判定不变，只是卷内行序随计划序
        assert_eq!(ov.chapters[2].chapter_id, None);
        assert_eq!(ov.chapters[2].plan.as_ref().unwrap().index, 1);
        assert_eq!(ov.chapters[3].chapter_id.as_deref(), Some("ch_03"));
        assert!(ov.chapters[3].plan.is_none());
        assert_eq!(ov.total_words, 700);
    }

    // ── 3. 未设目标（None / Some(0) 视为未设） ─────────────────────

    #[test]
    fn missing_or_zero_target_words_are_none() {
        // 没有 target_words
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some("[story]\nchapter_words = 100\n"),
            None,
            &[("f_a1", &zh(10))],
        );
        let ov = progress_overview(&paths).unwrap();
        assert_eq!(ov.target_words, None);
        assert_eq!(ov.chapter_target_words, Some(100));

        // target_words = 0 视为未设（避免前端除零）
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some("[story]\ntarget_words = 0\nchapter_words = 0\n"),
            None,
            &[("f_a1", &zh(10))],
        );
        let ov = progress_overview(&paths).unwrap();
        assert_eq!(ov.target_words, None, "Some(0) 视为未设");
        assert_eq!(ov.chapter_target_words, None);
    }

    // ── 4. 超过目标 ────────────────────────────────────────────

    #[test]
    fn over_target_keeps_both_values() {
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some("[story]\ntarget_words = 500\n"),
            None,
            &[("f_a1", &zh(700))],
        );
        let ov = progress_overview(&paths).unwrap();
        assert_eq!(ov.total_words, 700);
        assert_eq!(ov.target_words, Some(500));
    }

    // ── 5. 损坏片段 / 缺失片段 ──────────────────────────────────

    #[test]
    fn unreadable_and_missing_fragments_warn() {
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "破损书"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_a"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_02_a"]

[scene.sc_01_a]
fragments = ["f_ok", "f_broken"]

[scene.sc_02_a]
fragments = ["f_gone"]
"#,
            None,
            None,
            // f_gone 不写文件（missing_fragment）
            &[("f_ok", &zh(10))],
        );
        // f_broken 直接写损坏内容（write_fragment 会包一层合法 frontmatter）
        let broken = paths.file_for_id("f_broken").unwrap();
        std::fs::write(broken, "---\nid: [invalid\n---\n\n正文\n").unwrap();
        let ov = progress_overview(&paths).unwrap();

        let kinds = warning_kinds(&ov);
        assert!(kinds.contains(&"unreadable_fragment"), "{:?}", ov.warnings);
        assert!(kinds.contains(&"missing_fragment"), "{:?}", ov.warnings);
        assert!(!ov.complete, "出现过 unreadable_fragment → complete false");

        // 该场景字数只算读得出的（f_ok 10 字，f_broken 跳过）
        assert_eq!(
            ov.chapters[0].scenes[0].fragment_count, 2,
            "fragment_count 含读不出的"
        );
        assert_eq!(ov.chapters[0].scenes[0].word_count, 10);
        // 缺失片段的场景：字数 0，但 complete 不因 missing 再变（已是 false，由 unreadable 决定）
        assert_eq!(ov.chapters[1].scenes[0].word_count, 0);

        // 只有 missing、没有 unreadable 时 complete 保持 true
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "缺失书"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_a"]

[scene.sc_01_a]
fragments = ["f_gone"]
"#,
            None,
            None,
            &[],
        );
        let ov = progress_overview(&paths).unwrap();
        assert_eq!(warning_kinds(&ov), vec!["missing_fragment"]);
        assert!(ov.complete, "missing_fragment 只提示，不置 complete false");
    }

    // ── 6. 重复绑定 / 失效引用 / 非法状态 / 未知卷 ──────────────────

    #[test]
    fn duplicate_and_dangling_and_invalid_status_and_unknown_volume() {
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "重复书"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_a"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_02_a"]

[scene.sc_01_a]
fragments = ["f_dup", "f_x1"]

[scene.sc_02_a]
fragments = ["f_dup", "f_x2"]
"#,
            Some("[[volumes]]\nname = \"卷一\"\n"),
            Some(
                r#"
[[chapters]]
chapter_id = "ch_01"
title = "第一章"
volume_order = 1
status = "writing"

[[chapters]]
chapter_id = "ch_01"
title = "第一章（重复绑定）"
volume_order = 1
status = "completed"

[[chapters]]
chapter_id = "ch_99"
title = "失效计划"
volume_order = 5
status = "draft"
"#,
            ),
            &[("f_dup", &zh(50)), ("f_x1", &zh(20)), ("f_x2", &zh(30))],
        );
        let ov = progress_overview(&paths).unwrap();

        // 片段去重：全书只算一次（50 + 20 + 30），两场景字数都包含它
        assert_eq!(ov.total_words, 100, "f_dup 挂两个场景只计一次");
        let kinds: Vec<&str> = warning_kinds(&ov);
        assert_eq!(
            kinds
                .iter()
                .filter(|k| **k == "duplicate_fragment_binding")
                .count(),
            1,
            "每多出一次给一条提示"
        );
        let ch01 = ov
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some("ch_01"))
            .unwrap();
        let ch02 = ov
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some("ch_02"))
            .unwrap();
        assert_eq!(ch01.scenes[0].word_count, 70);
        assert_eq!(ch02.scenes[0].word_count, 80);
        // 章字数不重复累计：ch_01 = 70（含 f_dup 首现），ch_02 = 30（f_dup 不再计）
        assert_eq!(ch01.word_count, 70);
        assert_eq!(ch02.word_count, 30);

        // 两条计划绑同一章：第一条挂上，行 duplicate_plan_count = 1
        assert_eq!(ch01.plan.as_ref().unwrap().index, 1);
        assert_eq!(ch01.duplicate_plan_count, 1, "第二条不单独成行，只计数");

        // 失效引用：单独成行，reading_index None、无正文
        let dangling = ov
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some("ch_99"))
            .unwrap();
        assert_eq!(dangling.reading_index, None);
        assert_eq!(dangling.word_count, 0);
        assert!(dangling.scenes.is_empty());
        assert_eq!(dangling.plan.as_ref().unwrap().title, "失效计划");
        assert!(kinds.contains(&"dangling_plan_ref"));

        // 非法 status：归一化为 planned 并提示
        assert_eq!(dangling.plan.as_ref().unwrap().status, "planned");
        assert!(kinds.contains(&"invalid_plan_status"));

        // 未知卷：卷序号超出已声明卷数 → 按 0，聚合出一条（subject = 第一条引用计划标题）
        assert_eq!(dangling.volume_order, 0);
        assert!(kinds.contains(&"unknown_volume"));
        let unknown = ov
            .warnings
            .iter()
            .find(|w| w.kind == "unknown_volume")
            .unwrap();
        assert_eq!(unknown.subject.as_deref(), Some("失效计划"));
        assert!(
            unknown
                .message
                .contains("卷序号 5 未声明（1 条计划引用：第一条「失效计划」）"),
            "{:?}",
            unknown.message
        );

        // 计划指标：重复绑定的计划也各算一条；非法状态按 planned 计数
        let plan = ov.plan.as_ref().unwrap();
        assert_eq!(
            (plan.total, plan.planned, plan.writing, plan.completed),
            (3, 1, 1, 1)
        );

        // 行序：卷内计划章（ch_01）在前；ch_99 失效计划因 unknown_volume 按 0 卷
        // 处理，作为计划行落在未分区段（kind 0），排在无计划的 ch_02（kind 1）之前
        let ids: Vec<Option<&str>> = ov
            .chapters
            .iter()
            .map(|c| c.chapter_id.as_deref())
            .collect();
        assert_eq!(ids, vec![Some("ch_01"), Some("ch_99"), Some("ch_02")]);
    }

    // ── 7. 文件读不出 ──────────────────────────────────────────

    #[test]
    fn unreadable_chapters_toml_yields_plan_none() {
        // chapter_id 期望字符串，整数必然解析失败
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            None,
            Some("[[chapters]]\nchapter_id = 123\n"),
            &[
                ("f_a1", &zh(100)),
                ("f_a2", &zh(1)),
                ("f_b1", &zh(1)),
                ("f_c1", &zh(1)),
            ],
        );
        let ov = progress_overview(&paths).unwrap();
        assert!(
            ov.plan.is_none(),
            "chapters.toml 存在但解析失败 → plan None"
        );
        assert_eq!(warning_kinds(&ov), vec!["plan_unreadable"]);
        // 正文行照常统计、plan None、未分卷
        assert_eq!(ov.chapters.len(), 3);
        assert!(ov.chapters.iter().all(|c| c.plan.is_none()));
        assert!(ov.chapters.iter().all(|c| c.volume_order == 0));
        assert_eq!(
            ov.chapters[0].word_count, 101,
            "正文照常统计：f_a1 100 + f_a2 1"
        );
    }

    #[test]
    fn unreadable_outline_toml_yields_meta_unreadable() {
        // target_words 期望整数，字符串必然解析失败
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some("[story]\ntarget_words = \"不是数字\"\n"),
            Some("[[chapters]]\nchapter_id = \"ch_01\"\ntitle = \"第一章\"\nvolume_order = 1\n"),
            &[
                ("f_a1", &zh(100)),
                ("f_a2", &zh(1)),
                ("f_b1", &zh(1)),
                ("f_c1", &zh(1)),
            ],
        );
        let ov = progress_overview(&paths).unwrap();
        assert_eq!(ov.target_words, None);
        assert_eq!(ov.chapter_target_words, None);
        assert!(warning_kinds(&ov).contains(&"meta_unreadable"));
        assert_eq!(ov.book_title, "验收书", "书名仍取 structure 的标题");
        assert!(ov.volumes.is_empty(), "outline 读不出 → 卷不可用");
        // 卷不可用时计划的卷引用全部静默按未分卷（meta_unreadable 已说明卷信息
        // 不可用，不再逐条报 unknown_volume）
        assert!(ov.chapters.iter().all(|c| c.volume_order == 0));
        assert!(
            !warning_kinds(&ov).contains(&"unknown_volume"),
            "outline 损坏时不应逐条报 unknown_volume：{:?}",
            ov.warnings
        );
    }

    #[test]
    fn unknown_volume_warns_once_per_order_not_per_plan() {
        // 三条计划引用同一个未声明的卷序号 7 → 只出一条 unknown_volume
        let (_tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some("[[volumes]]\nname = \"卷一\"\n"),
            Some(
                r#"
[[chapters]]
chapter_id = "ch_01"
title = "第一章"
volume_order = 7
status = "planned"

[[chapters]]
chapter_id = "ch_02"
title = "第二章"
volume_order = 7
status = "planned"

[[chapters]]
chapter_id = "ch_03"
title = "第三章"
volume_order = 7
status = "planned"
"#,
            ),
            &[
                ("f_a1", &zh(100)),
                ("f_a2", &zh(1)),
                ("f_b1", &zh(1)),
                ("f_c1", &zh(1)),
            ],
        );
        let ov = progress_overview(&paths).unwrap();

        let unknowns: Vec<&ProgressWarning> = ov
            .warnings
            .iter()
            .filter(|w| w.kind == "unknown_volume")
            .collect();
        assert_eq!(
            unknowns.len(),
            1,
            "同一卷序号只出一条提示：{:?}",
            ov.warnings
        );
        assert_eq!(
            unknowns[0].subject.as_deref(),
            Some("第一章"),
            "subject 取第一条引用计划标题"
        );
        assert!(
            unknowns[0]
                .message
                .contains("卷序号 7 未声明（3 条计划引用：第一条「第一章」）"),
            "{:?}",
            unknowns[0].message
        );
        // 行仍按未分卷处理：三行全在卷 0、排最后
        assert!(ov.chapters.iter().all(|c| c.volume_order == 0));
        assert_eq!(ov.volumes.len(), 1);
        assert_eq!(ov.volumes[0].chapter_count, 0, "卷一没有章");
    }

    // ── 8. 只读不写盘（含遗留卷副本的内存统一） ─────────────────────

    /// 整个目录的快照：相对路径 + mtime + 内容字节，按路径排序
    fn snapshot(dir: &Path) -> Vec<(String, std::time::SystemTime, Vec<u8>)> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, std::time::SystemTime, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                let meta = entry.metadata().unwrap();
                if meta.is_dir() {
                    walk(&entry.path(), &format!("{name}/"), out);
                } else {
                    out.push((
                        name,
                        meta.modified().unwrap(),
                        std::fs::read(entry.path()).unwrap(),
                    ));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, "", &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    #[test]
    fn read_only_no_disk_writes_with_legacy_volumes() {
        // 遗留形态：chapters.toml 带 [[volumes]] 副本（load_chapters_unified 会
        // 迁移落盘的形态），outline.toml 也有卷
        let (tmp, paths) = build_project(
            STRUCTURE_3CH,
            Some(
                r#"
[story]
target_words = 1000

[[volumes]]
name = "卷乙"

[[volumes]]
name = "卷丙"
"#,
            ),
            Some(
                r#"
[[volumes]]
name = "卷甲"
order = 1

[[volumes]]
name = "卷乙"
order = 2

[[chapters]]
chapter_id = "ch_01"
title = "第一章"
volume_order = 1
status = "writing"

[[chapters]]
chapter_id = "ch_02"
title = "第二章"
volume_order = 2
status = "completed"
"#,
            ),
            &[
                ("f_a1", &zh(250)),
                ("f_a2", &zh(150)),
                ("f_b1", &zh(200)),
                ("f_c1", &zh(100)),
            ],
        );

        let before = snapshot(tmp.path());
        let ov = progress_overview(&paths).unwrap();
        let report = scene_words_for_fragments(&paths, &["f_a1".into(), "f_c1".into()]).unwrap();
        let after = snapshot(tmp.path());
        assert_eq!(before, after, "两个函数前后目录快照完全一致（含 mtime）");

        // 卷按统一后的序号归位：同名对齐——「卷乙」仍是第 1 卷（数组序 1），
        // 「卷丙」是 outline 第 2 卷；「卷甲」是 outline 没有的遗留卷，追加为
        // 第 3 卷，ch_01 的旧序号 1 重映射为 3
        assert_eq!(ov.volumes.len(), 3);
        assert_eq!(
            (ov.volumes[0].order, ov.volumes[0].name.as_str()),
            (1, "卷乙")
        );
        assert_eq!(
            (ov.volumes[1].order, ov.volumes[1].name.as_str()),
            (2, "卷丙")
        );
        assert_eq!(
            (ov.volumes[2].order, ov.volumes[2].name.as_str()),
            (3, "卷甲")
        );
        let ch01 = ov
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some("ch_01"))
            .unwrap();
        let ch02 = ov
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some("ch_02"))
            .unwrap();
        assert_eq!(ch01.volume_order, 3, "遗留卷甲(1) 追加为第 3 卷");
        assert_eq!(ch02.volume_order, 1, "同名卷乙对齐为第 1 卷");
        assert_eq!(ov.volumes[2].word_count, 400);
        assert_eq!(ov.volumes[0].word_count, 200);
        assert_eq!(ov.volumes[1].word_count, 0, "卷丙没有章");
        // 行序：卷 1（ch_02）在前、卷 3（ch_01）在后、未分卷（ch_03）最后
        assert_eq!(
            ov.chapters
                .iter()
                .map(|c| c.chapter_id.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("ch_02"), Some("ch_01"), Some("ch_03")]
        );

        // scene_words_for_fragments 也不写盘（快照断言已覆盖），顺带核对内容
        assert_eq!(report.scenes.len(), 2);
    }

    // ── 9. scene_words_for_fragments ────────────────────────────

    #[test]
    fn scene_words_report_scenes_in_reading_order() {
        let (_tmp, paths) = build_acceptance_book();
        // 请求乱序 + 已知 ID 重复两次 + 未知 ID 重复两次（去重必须对两类都生效）
        let report = scene_words_for_fragments(
            &paths,
            &[
                "f_b1".into(),
                "f_a2".into(),
                "f_unknown".into(),
                "f_a2".into(),
                "f_unknown".into(),
            ],
        )
        .unwrap();

        // 受影响场景按阅读序：sc_01_b（f_a2）在 sc_02_a（f_b1）之前
        assert_eq!(report.scenes.len(), 2, "f_a2 请求两次只出一条场景条目");
        assert_eq!(report.scenes[0].scene_id, "sc_01_b");
        assert_eq!(report.scenes[0].chapter_id, "ch_01");
        assert_eq!(
            report.scenes[0].word_count, 150,
            "重读该场景全部片段的最新值"
        );
        assert_eq!(report.scenes[0].fragment_count, 1);
        assert_eq!(report.scenes[1].scene_id, "sc_02_a");
        assert_eq!(report.scenes[1].word_count, 200);
        assert_eq!(
            report.unknown_fragment_ids,
            vec!["f_unknown"],
            "f_unknown 请求两次只归档一次"
        );
        assert!(report.unreadable_fragment_ids.is_empty());

        // 只重读受影响场景：ch_03 的片段没动
        assert!(!report.scenes.iter().any(|s| s.chapter_id == "ch_03"));
    }

    #[test]
    fn scene_words_report_collects_unreadable_ids() {
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "破损书"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_a"]

[scene.sc_01_a]
fragments = ["f_ok", "f_bad"]
"#,
            None,
            None,
            &[("f_ok", &zh(30))],
        );
        // f_bad 直接写损坏内容（write_fragment 会包一层合法 frontmatter）
        let bad = paths.file_for_id("f_bad").unwrap();
        std::fs::write(bad, "---\nid: [invalid\n---\n\n正文\n").unwrap();
        let report = scene_words_for_fragments(&paths, &["f_bad".into(), "f_gone".into()]).unwrap();
        // f_bad 列在结构里但读不出、f_gone 不在任何场景（unknown）
        assert_eq!(report.unreadable_fragment_ids, vec!["f_bad"]);
        assert_eq!(report.unknown_fragment_ids, vec!["f_gone"]);
        assert_eq!(report.scenes.len(), 1);
        assert_eq!(report.scenes[0].scene_id, "sc_01_a");
        assert_eq!(report.scenes[0].fragment_count, 2, "含读不出的片段");
        assert_eq!(report.scenes[0].word_count, 30, "只算读得出的");
    }

    #[test]
    fn scene_words_empty_input_reads_nothing() {
        // structure 损坏 + 空输入 → 不读任何文件，直接返回全空
        let (_tmp, paths) = build_project("这个 toml 是坏的 [", None, None, &[]);
        let report = scene_words_for_fragments(&paths, &[]).unwrap();
        assert!(report.scenes.is_empty());
        assert!(report.unknown_fragment_ids.is_empty());
        assert!(report.unreadable_fragment_ids.is_empty());

        // 同一损坏的 structure + 非空输入 → Err
        assert!(scene_words_for_fragments(&paths, &["f_a1".into()]).is_err());
    }

    // ── 10. structure 不一致 → Err ──────────────────────────────

    #[test]
    fn inconsistent_structure_errors() {
        // book.chapters 引用了没有定义的章节
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "缺章书"
chapters = ["ch_01", "ch_09"]

[chapter.ch_01]
title = "第一章"
scenes = []
"#,
            None,
            None,
            &[],
        );
        let err = progress_overview(&paths).unwrap_err().to_string();
        assert!(err.contains("structure.toml 不一致"), "{err}");
        assert!(err.contains("ch_09"), "{err}");

        // 章节 scenes 引用了没有定义的场景
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "缺景书"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_x"]
"#,
            None,
            None,
            &[],
        );
        let err = progress_overview(&paths).unwrap_err().to_string();
        assert!(err.contains("structure.toml 不一致"), "{err}");
        assert!(err.contains("sc_x"), "{err}");

        // structure.toml 解析失败 → Err（口径同 load_chapter_dtos）
        let (_tmp, paths) = build_project("structure 不是 toml ]", None, None, &[]);
        let err = progress_overview(&paths).unwrap_err().to_string();
        assert!(err.contains("structure.toml 解析失败"), "{err}");
    }

    // ── 边界：孤立章节定义不是阅读结构，指向它的计划按失效引用处理 ──────

    #[test]
    fn orphan_chapter_definition_targeted_plan_is_dangling() {
        // ch_x 有 [chapter.ch_x] 定义但不在 book.chapters 里：不算正文章
        let (_tmp, paths) = build_project(
            r#"
[book]
id = "b_0001"
title = "孤儿书"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = []

[chapter.ch_x]
title = "孤立章"
scenes = []
"#,
            None,
            Some("[[chapters]]\nchapter_id = \"ch_x\"\ntitle = \"指向孤儿的计划\"\n"),
            &[],
        );
        let ov = progress_overview(&paths).unwrap();
        let kinds = warning_kinds(&ov);
        assert!(kinds.contains(&"dangling_plan_ref"), "{:?}", ov.warnings);
        let row = ov
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some("ch_x"))
            .expect("指向孤立定义的计划按失效引用单独成行");
        assert_eq!(row.reading_index, None);
        assert_eq!(row.word_count, 0);
    }
}

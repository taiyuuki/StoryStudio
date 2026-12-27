//! 线索活动与沉寂分析 — Agent 备稿「伏笔沉寂预警」与桌面端「伏笔追踪看板」的共享查询。
//!
//! 此前沉寂判断只活在 `tools/prepare.rs` 里，输出是一行行给 Agent 看的文本；
//! 桌面看板要的是同一份判断的结构化结果（触点、最近动静、相隔章数、失效引用），
//! 于是把「怎么算」抽到这里成为纯函数，两个调用方各带各的数据源：
//! - Agent 用文档图（完整 IR）投影出场景表；
//! - 桌面用 [`crate::scene_index`]（只读片段头的轻量索引）。
//!
//! 口径要点（与 Agent 历史行为逐字兼容）：
//! - 状态：弃用 > 已回收 > 已揭示 > 已埋设 > 构想；
//! - 触点 = planted_at ∪ revealed_at ∪ resolved_at ∪ 各 knowledge.state_timeline；
//! - 「最近动静」按**章**计数（场景 → 章序位），沉寂 = 相隔章数 ≥ 阈值（主线 10 / 支线 20）；
//! - planned 的 due_volume 是「计划埋设卷」不是回收期限，不参与沉寂；
//! - 失效引用（场景不在结构里）可见但不可跳转，不产生沉寂。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use story_project_format::threads_file::{ObserverDef, ThreadDef, ThreadsFile};
use story_project_format::{EntityFile, ProjectPaths};

use crate::error::StudioError;
use crate::scene_index::ChapterBrief;

/// 主线线索沉寂阈值（章）：已埋/已揭后超过这么多章无任何动静 → 沉寂
pub const STALE_MAIN_CHAPTERS: usize = 10;
/// 支线阈值（章）
pub const STALE_MINOR_CHAPTERS: usize = 20;

/// 场景在阅读序里的位置——调用方按自己的数据源填（Agent 用文档图，桌面用场景索引）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacedScene {
    pub id: String,
    /// 所属章节的 0-based 阅读序位
    pub chapter_pos: usize,
    /// 全书阅读序下标
    pub reading_index: usize,
    pub title: Option<String>,
}

/// 参照位置（写作前沿）是怎么定的
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BoardReferenceSource {
    /// 当前场景所在章
    Scene,
    /// 明确指定的章
    Chapter,
    /// 没有参照（沉寂无从谈起）
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardReference {
    pub source: BoardReferenceSource,
    /// source = scene 时是调用方传入的场景 ID
    pub scene_id: Option<String>,
    pub chapter_id: Option<String>,
    /// 阅读序章号（1 起）；没有参照时为 None
    pub chapter_no: Option<usize>,
    pub total_chapters: usize,
}

/// 一个触点：叙事锚点（planted / revealed / resolved）或一次认知变化（knowledge）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadAnchor {
    /// "planted" | "revealed" | "resolved" | "knowledge"
    pub kind: String,
    /// threads.toml 原文场景 ID；在结构里找不到时 located = false（失效引用，可见不可跳）
    pub scene: String,
    /// reader | author | omniscient | character | organization；叙事锚点为 None
    pub observer_kind: Option<String>,
    /// character / organization 的实体 ID
    pub observer_id: Option<String>,
    /// 读者 / 作者 / 全知 / 实体显示名（找不到档案时用 ID）
    pub observer_label: Option<String>,
    /// known | suspected | unknown；叙事锚点为 None
    pub state: Option<String>,
    pub located: bool,
    pub chapter_id: Option<String>,
    /// 阅读序章号（1 起）；定位不到时为 None
    pub chapter_no: Option<usize>,
    /// 章内场景号（1 起）
    pub scene_no: Option<usize>,
    pub scene_title: Option<String>,
    /// 已定位且在参照章之后（预告、倒填的触点）：不算沉寂
    pub future: bool,
}

/// 最近一动：落在同一个场景上的全部来源
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTouch {
    pub scene_id: String,
    pub scene_title: Option<String>,
    pub scene_no: usize,
    pub chapter_id: String,
    pub chapter_no: usize,
    pub sources: Vec<ThreadAnchor>,
}

/// 一条线索的完整活动分析
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadActivity {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    /// 原样：main | minor
    pub priority: String,
    pub is_main: bool,
    /// 弃用 > 已回收 > 已揭示 > 已埋设 > 构想（与 get_threads 同一推导）
    pub status: String,
    pub scope: Option<String>,
    /// 计划埋设卷——只是计划，不是回收期限，不参与沉寂判断
    pub due_volume: Option<u32>,
    /// 全部触点（含失效引用），已定位的按阅读序在前
    pub anchors: Vec<ThreadAnchor>,
    /// 全部触点都定位不到时为 None
    pub latest: Option<ThreadTouch>,
    /// 参照章位 − 最近动静章位，饱和到 0；没有参照或没有可定位触点时为 None
    pub dormant_chapters: Option<usize>,
    /// 主线 10、支线 20
    pub threshold: usize,
    /// 已埋设 / 已揭示且未回收，且 dormant_chapters ≥ threshold
    pub dormant: bool,
    /// 同标题的线索不止一条（看板显示 ID 区分）
    pub duplicate_title: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadThresholds {
    pub main: usize,
    pub minor: usize,
}

/// 桌面伏笔追踪看板的一次只读快照
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadBoardOverview {
    pub reference: BoardReference,
    /// 阅读序章节（与时间线索引同一份），供选章与章号
    pub chapters: Vec<ChapterBrief>,
    /// 待关注的排前面：沉寂者 → 未沉寂的已埋设 / 已揭示 → 构想 → 已回收 → 弃用
    pub threads: Vec<ThreadActivity>,
    pub thresholds: ThreadThresholds,
    /// 不阻断的数据问题（片段读不出等）
    pub warnings: Vec<String>,
}

/// 从 ThreadDef 的 loose-typed 字段推导状态（与 ThreadStatus::derive 逻辑一致）：
/// 弃用 > 已回收 > 已揭示 > 已埋设 > 构想。
pub fn derive_thread_status(t: &ThreadDef) -> &'static str {
    if t.abandoned {
        "abandoned"
    } else if t.resolved_at.is_some() {
        "resolved"
    } else if t.revealed_at.is_some() {
        "revealed"
    } else if t.planted_at.is_some() {
        "planted"
    } else {
        "planned"
    }
}

/// [`analyze_thread_activity`] 的输入：调用方自带场景表与参照位置
pub struct ThreadActivityInput<'a> {
    pub threads: &'a [ThreadDef],
    /// 阅读序章节 ID
    pub chapter_ids: &'a [String],
    /// 阅读序场景表（章内序按出现顺序计数）
    pub scenes: &'a [PlacedScene],
    /// 参照章的 0-based 序位；None = 没有参照（相隔与沉寂无从谈起）
    pub reference_chapter_pos: Option<usize>,
    /// 实体 ID → 显示名（可为空表，缺了就用 ID）
    pub entity_names: &'a HashMap<String, String>,
}

/// 纯函数：逐条分析线索活动，保持 threads.toml 顺序（看板排序是 [`sort_for_board`] 的事）。
///
/// 触点按 planted → revealed → resolved → knowledge（各时间线条目）枚举后，
/// 已定位的按阅读序排前、失效引用稳定地垫在后；「最近动静」取已定位触点里
/// 阅读序最晚的场景，`latest.sources` 收齐落在该场景上的全部触点。
pub fn analyze_thread_activity(input: &ThreadActivityInput) -> Vec<ThreadActivity> {
    let by_id: HashMap<&str, &PlacedScene> =
        input.scenes.iter().map(|s| (s.id.as_str(), s)).collect();
    // 章内场景序（1 起）：场景表按阅读序给出，同一章里按出现顺序计数
    let mut per_chapter: HashMap<usize, usize> = HashMap::new();
    let scene_no: HashMap<&str, usize> = input
        .scenes
        .iter()
        .map(|s| {
            let n = per_chapter
                .entry(s.chapter_pos)
                .and_modify(|n| *n += 1)
                .or_insert(1);
            (s.id.as_str(), *n)
        })
        .collect();
    let locator = SceneLocator {
        by_id,
        scene_no,
        chapter_ids: input.chapter_ids,
        reference_pos: input.reference_chapter_pos,
    };

    // 同名线索（精确匹配标题）在看板上要用 ID 区分
    let mut title_counts: HashMap<&str, usize> = HashMap::new();
    for t in input.threads {
        *title_counts.entry(t.title.as_str()).or_insert(0) += 1;
    }

    // 观察者三元组（kind / id / 显示标签）：内建观察者译中文，实体查档案名
    let observer_parts =
        |observer: &ObserverDef| -> (Option<String>, Option<String>, Option<String>) {
            match observer {
                ObserverDef::Builtin(s) => {
                    let label = match s.as_str() {
                        "reader" => "读者",
                        "author" => "作者",
                        "omniscient" => "全知",
                        other => other,
                    };
                    (Some(s.clone()), None, Some(label.to_string()))
                }
                ObserverDef::Character { character } => (
                    Some("character".to_string()),
                    Some(character.clone()),
                    Some(
                        input
                            .entity_names
                            .get(character)
                            .cloned()
                            .unwrap_or_else(|| character.clone()),
                    ),
                ),
                ObserverDef::Organization { organization } => (
                    Some("organization".to_string()),
                    Some(organization.clone()),
                    Some(
                        input
                            .entity_names
                            .get(organization)
                            .cloned()
                            .unwrap_or_else(|| organization.clone()),
                    ),
                ),
            }
        };

    let mut out = Vec::with_capacity(input.threads.len());
    for t in input.threads {
        let status = derive_thread_status(t);
        let is_main = t.priority == "main";
        let threshold = if is_main {
            STALE_MAIN_CHAPTERS
        } else {
            STALE_MINOR_CHAPTERS
        };

        // 全部触点：三个叙事锚 + 各观察者的认知时间线条目
        let mut anchors: Vec<ThreadAnchor> = Vec::new();
        if let Some(s) = &t.planted_at {
            anchors.push(locator.anchor("planted", s));
        }
        if let Some(s) = &t.revealed_at {
            anchors.push(locator.anchor("revealed", s));
        }
        if let Some(s) = &t.resolved_at {
            anchors.push(locator.anchor("resolved", s));
        }
        for k in &t.knowledge {
            for e in &k.state_timeline {
                let mut a = locator.anchor("knowledge", &e.scene);
                let (kind, id, label) = observer_parts(&k.observer);
                a.observer_kind = kind;
                a.observer_id = id;
                a.observer_label = label;
                a.state = Some(e.state.clone());
                anchors.push(a);
            }
        }

        // 已定位的按阅读序在前，失效引用稳定地垫在后
        anchors.sort_by_key(|a| locator.reading_index(&a.scene).unwrap_or(usize::MAX));

        // 最近动静：已定位触点里阅读序最晚的场景；sources 收齐同一场景上的全部触点
        let latest = anchors
            .iter()
            .filter(|a| a.located)
            .max_by_key(|a| locator.reading_index(&a.scene).unwrap_or(0))
            .and_then(|latest_anchor| {
                let placed = locator.by_id.get(latest_anchor.scene.as_str()).copied()?;
                let sources: Vec<ThreadAnchor> = anchors
                    .iter()
                    .filter(|a| a.located && a.scene == latest_anchor.scene)
                    .cloned()
                    .collect();
                Some(ThreadTouch {
                    scene_id: latest_anchor.scene.clone(),
                    scene_title: placed.title.clone(),
                    scene_no: locator
                        .scene_no
                        .get(latest_anchor.scene.as_str())
                        .copied()
                        .unwrap_or(1),
                    chapter_id: input
                        .chapter_ids
                        .get(placed.chapter_pos)
                        .cloned()
                        .unwrap_or_default(),
                    chapter_no: placed.chapter_pos + 1,
                    sources,
                })
            });

        // 相隔章数：参照章位 − 最近动静章位，饱和到 0（触点在参照章之后不出负数）
        let dormant_chapters = match (input.reference_chapter_pos, &latest) {
            (Some(r), Some(l)) => Some(r.saturating_sub(l.chapter_no - 1)),
            _ => None,
        };
        // 只有已埋 / 已揭会沉寂：构想、已回收、弃用永不沉寂；due_volume 不参与
        let dormant = matches!(status, "planted" | "revealed")
            && dormant_chapters.is_some_and(|d| d >= threshold);
        let duplicate_title = title_counts.get(t.title.as_str()).is_some_and(|n| *n > 1);

        out.push(ThreadActivity {
            id: t.id.clone(),
            title: t.title.clone(),
            description: t.description.clone(),
            priority: t.priority.clone(),
            is_main,
            status: status.to_string(),
            scope: t.scope.clone(),
            due_volume: t.due_volume,
            anchors,
            latest,
            dormant_chapters,
            threshold,
            dormant,
            duplicate_title,
        });
    }
    out
}

/// 看板排序：组 1 沉寂 → 组 2 未沉寂的已埋/已揭 → 组 3 构想 → 组 4 已回收 → 组 5 弃用。
/// 组 1/2/4/5 按相隔章数降序（None 最后）、主线优先、ID 升序；
/// 组 3 按计划埋设卷升序（None = 全书长线，排最后）、主线优先、ID 升序。
pub fn sort_for_board(threads: &mut [ThreadActivity]) {
    fn group(t: &ThreadActivity) -> u8 {
        match t.status.as_str() {
            "planted" | "revealed" if t.dormant => 1,
            "planted" | "revealed" => 2,
            "planned" => 3,
            "resolved" => 4,
            _ => 5,
        }
    }
    // Option 升序、None 排最后（None 当作最大）
    fn asc_none_last<T: Ord>(x: Option<T>, y: Option<T>) -> std::cmp::Ordering {
        match (x, y) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(a), Some(b)) => a.cmp(&b),
        }
    }
    threads.sort_by(|a, b| {
        group(a).cmp(&group(b)).then_with(|| match group(a) {
            3 => asc_none_last(a.due_volume, b.due_volume)
                .then_with(|| b.is_main.cmp(&a.is_main))
                .then_with(|| a.id.cmp(&b.id)),
            // Option 的原生序里 None 最小，倒过来即降序且 None 垫底
            _ => b
                .dormant_chapters
                .cmp(&a.dormant_chapters)
                .then_with(|| b.is_main.cmp(&a.is_main))
                .then_with(|| a.id.cmp(&b.id)),
        })
    });
}

/// 桌面入口：只读构建伏笔追踪看板。
///
/// 参照位置：`reference_scene` 优先（当前场景所在章），其次 `reference_chapter`；
/// 两者都缺、或给的东西在结构里找不到 = 没有参照（相隔与沉寂全为 None）。
/// threads.toml 不存在 / 为空 → 空线索表（新建项目）；存在但解析失败、
/// 或读取失败（权限 / 路径被目录占用等，仅豁免「不存在」）→ Err。
/// 不建 IR、不跑编译；要不要丢线程池由调用方（Tauri 命令）决定。
pub fn thread_board_overview(
    paths: &ProjectPaths,
    reference_scene: Option<&str>,
    reference_chapter: Option<&str>,
) -> Result<ThreadBoardOverview, StudioError> {
    let index = crate::scene_index::build_scene_index(paths)?;

    let chapter_ids: Vec<String> = index.chapters.iter().map(|c| c.id.clone()).collect();
    let scenes: Vec<PlacedScene> = index
        .scenes
        .iter()
        .map(|s| PlacedScene {
            id: s.id.clone(),
            chapter_pos: s.chapter_no - 1,
            reading_index: s.reading_index,
            title: s.title.clone(),
        })
        .collect();

    // 参照位置：场景优先，其次章；结构里找不到 = 没有参照
    let from_scene = reference_scene.and_then(|sc_id| {
        index.scenes.iter().find(|s| s.id == sc_id).map(|s| {
            (
                s.chapter_no - 1,
                BoardReference {
                    source: BoardReferenceSource::Scene,
                    scene_id: Some(sc_id.to_string()),
                    chapter_id: Some(s.chapter_id.clone()),
                    chapter_no: Some(s.chapter_no),
                    total_chapters: index.chapters.len(),
                },
            )
        })
    });
    let from_chapter = reference_chapter.and_then(|ch_id| {
        index
            .chapters
            .iter()
            .position(|c| c.id == ch_id)
            .map(|pos| {
                (
                    pos,
                    BoardReference {
                        source: BoardReferenceSource::Chapter,
                        scene_id: None,
                        chapter_id: Some(ch_id.to_string()),
                        chapter_no: Some(pos + 1),
                        total_chapters: index.chapters.len(),
                    },
                )
            })
    });
    let resolved = from_scene.or(from_chapter);
    let reference = resolved
        .as_ref()
        .map(|(_, r)| r.clone())
        .unwrap_or(BoardReference {
            source: BoardReferenceSource::None,
            scene_id: None,
            chapter_id: None,
            chapter_no: None,
            total_chapters: index.chapters.len(),
        });
    let reference_pos = resolved.map(|(pos, _)| pos);

    // threads.toml：不存在 / 空 = 新建项目（空线索表）；存在但坏 = 数据问题，报错；
    // 其它读取错误（权限、路径被目录占用等）也如实报错——静默当成「没有线索」
    // 会让看板显示不对的数据，应走失败 + 重试路径
    let threads = match std::fs::read_to_string(paths.threads_toml()) {
        Ok(content) => {
            ThreadsFile::from_toml_str(&content)
                .map_err(|e| StudioError::Compile(format!("解析 threads.toml 失败: {e}")))?
                .threads
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(StudioError::Io(format!("读取 threads.toml 失败: {e}"))),
    };

    // 观察者实体的显示名（角色 / 组织）：场景索引已把四类实体目录扫成表
    // （ID → 显示名），直接复用——观察者 ID 未必带实体前缀（如 "lin"），
    // file_for_id 只认前缀路由；索引缺漏的再按前缀兜底一次，仍没有就回落 ID
    let mut entity_names: HashMap<String, String> = HashMap::new();
    for e in &index.entities {
        if !e.display_name.is_empty() {
            entity_names.insert(e.id.clone(), e.display_name.clone());
        }
    }
    for t in &threads {
        for k in &t.knowledge {
            let id = match &k.observer {
                ObserverDef::Character { character } => character,
                ObserverDef::Organization { organization } => organization,
                ObserverDef::Builtin(_) => continue,
            };
            if entity_names.contains_key(id) {
                continue;
            }
            if let Some(name) = paths
                .file_for_id(id)
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|c| EntityFile::from_toml_str(&c).ok())
                .map(|e| e.display_name)
                .filter(|n| !n.is_empty())
            {
                entity_names.insert(id.clone(), name);
            }
        }
    }

    let mut threads = analyze_thread_activity(&ThreadActivityInput {
        threads: &threads,
        chapter_ids: &chapter_ids,
        scenes: &scenes,
        reference_chapter_pos: reference_pos,
        entity_names: &entity_names,
    });
    sort_for_board(&mut threads);

    Ok(ThreadBoardOverview {
        reference,
        chapters: index.chapters,
        threads,
        thresholds: ThreadThresholds {
            main: STALE_MAIN_CHAPTERS,
            minor: STALE_MINOR_CHAPTERS,
        },
        warnings: index.warnings,
    })
}

/// 场景定位器：锚点的原始场景 ID → 结构里的位置事实；查不到 = 失效引用
struct SceneLocator<'a> {
    by_id: HashMap<&'a str, &'a PlacedScene>,
    scene_no: HashMap<&'a str, usize>,
    chapter_ids: &'a [String],
    reference_pos: Option<usize>,
}

impl SceneLocator<'_> {
    fn anchor(&self, kind: &str, scene: &str) -> ThreadAnchor {
        let located = self.by_id.get(scene);
        let (chapter_id, chapter_no, scene_no, scene_title, future) = match located {
            Some(s) => (
                self.chapter_ids.get(s.chapter_pos).cloned(),
                Some(s.chapter_pos + 1),
                self.scene_no.get(scene).copied(),
                s.title.clone(),
                self.reference_pos.is_some_and(|r| s.chapter_pos > r),
            ),
            None => (None, None, None, None, false),
        };
        ThreadAnchor {
            kind: kind.to_string(),
            scene: scene.to_string(),
            observer_kind: None,
            observer_id: None,
            observer_label: None,
            state: None,
            located: located.is_some(),
            chapter_id,
            chapter_no,
            scene_no,
            scene_title,
            future,
        }
    }

    fn reading_index(&self, scene: &str) -> Option<usize> {
        self.by_id.get(scene).map(|s| s.reading_index)
    }
}

// ============================================================================
// Tests
// ============================================================================

/// 样例工程（与 app/src/components/workbench/threadboard/threadBoard.fixture.ts 及
/// 主管 oracle 的三份 JSON 同一份书）：40 章 × 每章 2 场景、12 条线索、lin 角色档案。
/// 本文件与 tools/prepare 的测试共用；期望值手写在各用例里，不把 JSON 快照拷进仓库。
#[cfg(test)]
pub(crate) mod sample_project {
    pub const SAMPLE_THREADS_TOML: &str = r#"
[[thread]]
id = "t_yupei"
title = "玉佩的下落"
priority = "main"
description = "母亲留下的玉佩到底去了哪里"
planted_at = "sc_02_1"

[[thread]]
id = "t_letter"
title = "旧信的来客"
priority = "main"
planted_at = "sc_02_1"
[[thread.knowledge]]
observer = { character = "lin" }
state_timeline = [
    { scene = "sc_09_2", state = "known" },
]

[[thread]]
id = "t_minor_19"
title = "码头暗号"
priority = "minor"
planted_at = "sc_11_1"

[[thread]]
id = "t_minor_20"
title = "船工失踪"
priority = "minor"
planted_at = "sc_10_2"

[[thread]]
id = "t_same_chapter"
title = "同章多场"
priority = "minor"
planted_at = "sc_09_1"
[[thread.knowledge]]
observer = "reader"
state_timeline = [
    { scene = "sc_09_2", state = "suspected" },
]

[[thread]]
id = "t_resolved"
title = "血书的秘密"
priority = "main"
planted_at = "sc_03_1"
revealed_at = "sc_05_2"
resolved_at = "sc_08_1"

[[thread]]
id = "t_abandoned"
title = "废弃的水道"
priority = "minor"
planted_at = "sc_04_1"
abandoned = true

[[thread]]
id = "t_planned"
title = "尚未埋下的种子"
priority = "main"
description = "留到卷三再埋"
due_volume = 3

[[thread]]
id = "t_dangling"
title = "指向幽灵场景"
priority = "minor"
planted_at = "sc_ghost"

[[thread]]
id = "t_dup_a"
title = "旧信"
priority = "main"
planted_at = "sc_06_1"

[[thread]]
id = "t_dup_b"
title = "旧信"
priority = "minor"
planted_at = "sc_06_2"

[[thread]]
id = "t_future"
title = "先写到的结局"
priority = "minor"
planted_at = "sc_13_1"
[[thread.knowledge]]
observer = "author"
state_timeline = [
    { scene = "sc_35_1", state = "known" },
]
"#;

    /// 覆盖成样例书：结构（40 章 × 2 场景）、卷（1–20 卷一、其余卷二）、
    /// 章节脉络（volume_order）、线索、观察者档案
    pub fn write_sample_project(dir: &std::path::Path) {
        let mut structure =
            String::from("[book]\nid = \"b_root\"\ntitle = \"样例书\"\nchapters = [");
        let ch_ids: Vec<String> = (1..=40).map(|i| format!("ch_{i:02}")).collect();
        structure.push_str(
            &ch_ids
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", "),
        );
        structure.push_str("]\n");
        for (i, ch) in ch_ids.iter().enumerate() {
            let n = i + 1;
            structure.push_str(&format!(
                "\n[chapter.{ch}]\ntitle = \"标题{n:02}\"\nscenes = [\"sc_{n:02}_1\", \"sc_{n:02}_2\"]\n"
            ));
        }
        for n in 1..=40 {
            for k in 1..=2 {
                structure.push_str(&format!(
                    "\n[scene.sc_{n:02}_{k}]\ntitle = \"场景{n:02}-{k}\"\nfragments = []\n"
                ));
            }
        }
        std::fs::write(dir.join("structure.toml"), structure).unwrap();

        // 卷：outline.toml 定义卷，chapters.toml 把章归入卷
        std::fs::write(
            dir.join("outline.toml"),
            "[[volumes]]\nname = \"卷一\"\n\n[[volumes]]\nname = \"卷二\"\n",
        )
        .unwrap();
        let mut chapters = String::new();
        for n in 1..=40 {
            chapters.push_str(&format!(
                "[[chapters]]\nchapter_id = \"ch_{n:02}\"\ntitle = \"标题{n:02}\"\nvolume_order = {}\nstatus = \"planned\"\n\n",
                if n <= 20 { 1 } else { 2 }
            ));
        }
        std::fs::write(dir.join("chapters.toml"), chapters).unwrap();

        std::fs::write(dir.join("threads.toml"), SAMPLE_THREADS_TOML).unwrap();

        // 观察者 lin 的角色档案（看板把观察者译成显示名「林秀」）
        std::fs::write(
            dir.join("entities/characters/lin.toml"),
            "id = \"lin\"\ndisplay_name = \"林秀\"\n",
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use story_ai_runtime::Tool as _;
    use story_project_format::init::init_project;

    /// 起一个空项目再覆盖成样例书（40 章 × 每章 2 场景 + 12 条线索 + lin 档案）
    fn setup_sample() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "样例书").unwrap();
        sample_project::write_sample_project(tmp.path());
        tmp
    }

    /// 逐线索摘要元组：(id, status, latest 场景, latest 章号, 相隔章数, 是否沉寂, 同名, 锚点数)
    type Row = (
        String,
        String,
        Option<String>,
        Option<usize>,
        Option<usize>,
        bool,
        bool,
        usize,
    );

    #[allow(clippy::too_many_arguments)]
    fn r(
        id: &str,
        status: &str,
        latest_scene: Option<&str>,
        latest_ch: Option<usize>,
        dormant_ch: Option<usize>,
        dormant: bool,
        dup: bool,
        anchors: usize,
    ) -> Row {
        (
            id.to_string(),
            status.to_string(),
            latest_scene.map(|s| s.to_string()),
            latest_ch,
            dormant_ch,
            dormant,
            dup,
            anchors,
        )
    }

    fn row(t: &ThreadActivity) -> Row {
        r(
            &t.id,
            &t.status,
            t.latest.as_ref().map(|l| l.scene_id.as_str()),
            t.latest.as_ref().map(|l| l.chapter_no),
            t.dormant_chapters,
            t.dormant,
            t.duplicate_title,
            t.anchors.len(),
        )
    }

    fn rows(board: &ThreadBoardOverview) -> Vec<Row> {
        board.threads.iter().map(row).collect()
    }

    fn id_order(board: &ThreadBoardOverview) -> Vec<&str> {
        board.threads.iter().map(|t| t.id.as_str()).collect()
    }

    // ── 样例三处参照（对齐 supervisor-notes/oracle 的三份期望） ──────────

    /// 参照 = 当前场景 sc_12_1（第 12 章）：整表顺序 + 逐线索核对
    #[test]
    fn board_at_scene_reference_matches_oracle() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, Some("sc_12_1"), None).unwrap();

        // 参照信息
        assert_eq!(board.reference.source, BoardReferenceSource::Scene);
        assert_eq!(board.reference.scene_id.as_deref(), Some("sc_12_1"));
        assert_eq!(board.reference.chapter_id.as_deref(), Some("ch_12"));
        assert_eq!(board.reference.chapter_no, Some(12));
        assert_eq!(board.reference.total_chapters, 40);

        // 章节表：40 章，阅读序，卷 1–20 卷一、其余卷二
        assert_eq!(board.chapters.len(), 40);
        assert_eq!(board.chapters[0].id, "ch_01");
        assert_eq!(board.chapters[39].id, "ch_40");
        assert_eq!(
            (
                board.chapters[0].volume_order,
                board.chapters[19].volume_order
            ),
            (1, 1)
        );
        assert_eq!(
            (
                board.chapters[20].volume_order,
                board.chapters[39].volume_order
            ),
            (2, 2)
        );

        // 逐线索元组表（oracle scene12.json 手算值）
        let expected: Vec<Row> = vec![
            r(
                "t_yupei",
                "planted",
                Some("sc_02_1"),
                Some(2),
                Some(10),
                true,
                false,
                1,
            ),
            r(
                "t_dup_a",
                "planted",
                Some("sc_06_1"),
                Some(6),
                Some(6),
                false,
                true,
                1,
            ),
            r(
                "t_dup_b",
                "planted",
                Some("sc_06_2"),
                Some(6),
                Some(6),
                false,
                true,
                1,
            ),
            r(
                "t_letter",
                "planted",
                Some("sc_09_2"),
                Some(9),
                Some(3),
                false,
                false,
                2,
            ),
            r(
                "t_same_chapter",
                "planted",
                Some("sc_09_2"),
                Some(9),
                Some(3),
                false,
                false,
                2,
            ),
            r(
                "t_minor_20",
                "planted",
                Some("sc_10_2"),
                Some(10),
                Some(2),
                false,
                false,
                1,
            ),
            r(
                "t_minor_19",
                "planted",
                Some("sc_11_1"),
                Some(11),
                Some(1),
                false,
                false,
                1,
            ),
            r(
                "t_future",
                "planted",
                Some("sc_35_1"),
                Some(35),
                Some(0),
                false,
                false,
                2,
            ),
            r("t_dangling", "planted", None, None, None, false, false, 1),
            r("t_planned", "planned", None, None, None, false, false, 0),
            r(
                "t_resolved",
                "resolved",
                Some("sc_08_1"),
                Some(8),
                Some(4),
                false,
                false,
                3,
            ),
            r(
                "t_abandoned",
                "abandoned",
                Some("sc_04_1"),
                Some(4),
                Some(8),
                false,
                false,
                1,
            ),
        ];
        assert_eq!(rows(&board), expected, "整表顺序与逐线索值应与 oracle 一致");
        assert_eq!(
            id_order(&board),
            vec![
                "t_yupei",
                "t_dup_a",
                "t_dup_b",
                "t_letter",
                "t_same_chapter",
                "t_minor_20",
                "t_minor_19",
                "t_future",
                "t_dangling",
                "t_planned",
                "t_resolved",
                "t_abandoned",
            ]
        );

        // 观察者译名与触点明细：t_letter 的角色认知锚
        let letter = board.threads.iter().find(|t| t.id == "t_letter").unwrap();
        let k = &letter.anchors[1];
        assert_eq!(k.kind, "knowledge");
        assert_eq!(k.observer_kind.as_deref(), Some("character"));
        assert_eq!(k.observer_id.as_deref(), Some("lin"));
        assert_eq!(k.observer_label.as_deref(), Some("林秀"));
        assert_eq!(k.state.as_deref(), Some("known"));
        assert_eq!((k.chapter_no, k.scene_no), (Some(9), Some(2)));
        assert_eq!(k.scene_title.as_deref(), Some("场景09-2"));
        assert!(!k.future);
        // latest 的 sources 只含落在该场景上的触点
        let latest = letter.latest.as_ref().unwrap();
        assert_eq!(latest.sources.len(), 1);
        assert_eq!(latest.sources[0].kind, "knowledge");
        assert_eq!((latest.scene_no, latest.chapter_id.as_str()), (2, "ch_09"));
        // 沉寂者的阈值：主线 10
        let yupei = board.threads.iter().find(|t| t.id == "t_yupei").unwrap();
        assert_eq!(
            (yupei.is_main, yupei.threshold, yupei.dormant_chapters),
            (true, 10, Some(10))
        );
    }

    /// 参照 = 指定第 30 章：支线 19 章不警、20 章警戒（阈值边界）
    #[test]
    fn board_at_chapter_reference_matches_oracle() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, None, Some("ch_30")).unwrap();

        assert_eq!(board.reference.source, BoardReferenceSource::Chapter);
        assert_eq!(board.reference.scene_id, None);
        assert_eq!(board.reference.chapter_id.as_deref(), Some("ch_30"));
        assert_eq!(board.reference.chapter_no, Some(30));

        let expected: Vec<Row> = vec![
            r(
                "t_yupei",
                "planted",
                Some("sc_02_1"),
                Some(2),
                Some(28),
                true,
                false,
                1,
            ),
            r(
                "t_dup_a",
                "planted",
                Some("sc_06_1"),
                Some(6),
                Some(24),
                true,
                true,
                1,
            ),
            r(
                "t_dup_b",
                "planted",
                Some("sc_06_2"),
                Some(6),
                Some(24),
                true,
                true,
                1,
            ),
            r(
                "t_letter",
                "planted",
                Some("sc_09_2"),
                Some(9),
                Some(21),
                true,
                false,
                2,
            ),
            r(
                "t_same_chapter",
                "planted",
                Some("sc_09_2"),
                Some(9),
                Some(21),
                true,
                false,
                2,
            ),
            r(
                "t_minor_20",
                "planted",
                Some("sc_10_2"),
                Some(10),
                Some(20),
                true,
                false,
                1,
            ),
            r(
                "t_minor_19",
                "planted",
                Some("sc_11_1"),
                Some(11),
                Some(19),
                false,
                false,
                1,
            ),
            r(
                "t_future",
                "planted",
                Some("sc_35_1"),
                Some(35),
                Some(0),
                false,
                false,
                2,
            ),
            r("t_dangling", "planted", None, None, None, false, false, 1),
            r("t_planned", "planned", None, None, None, false, false, 0),
            r(
                "t_resolved",
                "resolved",
                Some("sc_08_1"),
                Some(8),
                Some(22),
                false,
                false,
                3,
            ),
            r(
                "t_abandoned",
                "abandoned",
                Some("sc_04_1"),
                Some(4),
                Some(26),
                false,
                false,
                1,
            ),
        ];
        assert_eq!(rows(&board), expected);

        // 阈值边界单列：支线相隔 19（不警）与 20（警）
        let m19 = board.threads.iter().find(|t| t.id == "t_minor_19").unwrap();
        let m20 = board.threads.iter().find(|t| t.id == "t_minor_20").unwrap();
        assert_eq!(
            (m19.dormant_chapters, m19.dormant, m19.threshold),
            (Some(19), false, 20)
        );
        assert_eq!(
            (m20.dormant_chapters, m20.dormant, m20.threshold),
            (Some(20), true, 20)
        );
    }

    /// 没有参照：相隔全 None、全不沉寂，但其余字段照常
    #[test]
    fn board_without_reference_matches_oracle() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, None, None).unwrap();

        assert_eq!(board.reference.source, BoardReferenceSource::None);
        assert_eq!(board.reference.scene_id, None);
        assert_eq!(board.reference.chapter_id, None);
        assert_eq!(board.reference.chapter_no, None);
        assert_eq!(board.reference.total_chapters, 40);

        let expected: Vec<Row> = vec![
            r(
                "t_dup_a",
                "planted",
                Some("sc_06_1"),
                Some(6),
                None,
                false,
                true,
                1,
            ),
            r(
                "t_letter",
                "planted",
                Some("sc_09_2"),
                Some(9),
                None,
                false,
                false,
                2,
            ),
            r(
                "t_yupei",
                "planted",
                Some("sc_02_1"),
                Some(2),
                None,
                false,
                false,
                1,
            ),
            r("t_dangling", "planted", None, None, None, false, false, 1),
            r(
                "t_dup_b",
                "planted",
                Some("sc_06_2"),
                Some(6),
                None,
                false,
                true,
                1,
            ),
            r(
                "t_future",
                "planted",
                Some("sc_35_1"),
                Some(35),
                None,
                false,
                false,
                2,
            ),
            r(
                "t_minor_19",
                "planted",
                Some("sc_11_1"),
                Some(11),
                None,
                false,
                false,
                1,
            ),
            r(
                "t_minor_20",
                "planted",
                Some("sc_10_2"),
                Some(10),
                None,
                false,
                false,
                1,
            ),
            r(
                "t_same_chapter",
                "planted",
                Some("sc_09_2"),
                Some(9),
                None,
                false,
                false,
                2,
            ),
            r("t_planned", "planned", None, None, None, false, false, 0),
            r(
                "t_resolved",
                "resolved",
                Some("sc_08_1"),
                Some(8),
                None,
                false,
                false,
                3,
            ),
            r(
                "t_abandoned",
                "abandoned",
                Some("sc_04_1"),
                Some(4),
                None,
                false,
                false,
                1,
            ),
        ];
        assert_eq!(rows(&board), expected);
        // 无参照时所有触点都不算「未来」
        let future = board.threads.iter().find(|t| t.id == "t_future").unwrap();
        assert!(future.anchors.iter().all(|a| !a.future));
    }

    /// 传入结构里不存在的场景 ID / 章节 ID 也落到「没有参照」；
    /// 场景找不到时回退到章参照（场景优先，其次章）
    #[test]
    fn board_reference_prefers_scene_then_chapter_then_none() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());

        // 未知场景 → 没有参照
        let board = thread_board_overview(&paths, Some("sc_99_9"), None).unwrap();
        assert_eq!(board.reference.source, BoardReferenceSource::None);
        assert_eq!(board.reference.scene_id, None);

        // 未知章节 → 没有参照
        let board = thread_board_overview(&paths, None, Some("ch_99")).unwrap();
        assert_eq!(board.reference.source, BoardReferenceSource::None);

        // 未知场景但章有效 → 回退章参照
        let board = thread_board_overview(&paths, Some("sc_99_9"), Some("ch_30")).unwrap();
        assert_eq!(board.reference.source, BoardReferenceSource::Chapter);
        assert_eq!(board.reference.chapter_id.as_deref(), Some("ch_30"));

        // 场景优先于章：两个都有效时按场景所在章
        let board = thread_board_overview(&paths, Some("sc_09_2"), Some("ch_30")).unwrap();
        assert_eq!(board.reference.source, BoardReferenceSource::Scene);
        assert_eq!(board.reference.chapter_id.as_deref(), Some("ch_09"));
        assert_eq!(board.reference.chapter_no, Some(9));
    }

    /// 同章多场：最近动静取章内阅读序靠后的场景，sources 只含落在该场景上的触点
    #[test]
    fn board_same_chapter_latest_picks_later_scene_and_groups_sources() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, Some("sc_12_1"), None).unwrap();

        let t = board
            .threads
            .iter()
            .find(|t| t.id == "t_same_chapter")
            .unwrap();
        // 锚点：planted 在 sc_09_1，读者认知在 sc_09_2 —— 最近动静是后者
        assert_eq!(t.anchors.len(), 2);
        assert_eq!(t.anchors[0].scene, "sc_09_1");
        assert_eq!(t.anchors[0].scene_no, Some(1));
        assert_eq!(t.anchors[1].scene, "sc_09_2");
        assert_eq!(t.anchors[1].observer_label.as_deref(), Some("读者"));
        assert_eq!(t.anchors[1].state.as_deref(), Some("suspected"));

        let latest = t.latest.as_ref().unwrap();
        assert_eq!(latest.scene_id, "sc_09_2");
        assert_eq!(
            (
                latest.chapter_id.as_str(),
                latest.chapter_no,
                latest.scene_no
            ),
            ("ch_09", 9, 2)
        );
        assert_eq!(latest.scene_title.as_deref(), Some("场景09-2"));
        // sources 只含 sc_09_2 上的触点（planted 落在 sc_09_1，不进来）
        assert_eq!(latest.sources.len(), 1);
        assert_eq!(latest.sources[0].observer_kind.as_deref(), Some("reader"));
    }

    /// 未来触点（参照第 12 章，触点在第 35 章）：相隔 0、不沉寂、触点标 future
    #[test]
    fn board_future_touch_beyond_reference_is_not_dormant() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, Some("sc_12_1"), None).unwrap();

        let t = board.threads.iter().find(|t| t.id == "t_future").unwrap();
        assert_eq!((t.dormant_chapters, t.dormant), (Some(0), false));
        // 两个触点都在参照章之后 → future
        assert_eq!(t.anchors[0].scene, "sc_13_1");
        assert!(t.anchors[0].future);
        assert_eq!(t.anchors[1].scene, "sc_35_1");
        assert!(t.anchors[1].future);
        assert_eq!(t.anchors[1].observer_label.as_deref(), Some("作者"));
        // 最近动静取阅读序最晚的（第 35 章），相隔饱和到 0 不出负数
        assert_eq!(
            t.latest.as_ref().map(|l| l.scene_id.as_str()),
            Some("sc_35_1")
        );

        // 参照第 30 章时：第 13 章的触点不再算未来，第 35 章仍是
        let board = thread_board_overview(&paths, None, Some("ch_30")).unwrap();
        let t = board.threads.iter().find(|t| t.id == "t_future").unwrap();
        assert!(!t.anchors[0].future);
        assert!(t.anchors[1].future);
        assert_eq!(t.dormant_chapters, Some(0));
    }

    /// 失效锚点：located = false、定位字段全 None、latest = None、不沉寂（可见不可跳）
    #[test]
    fn board_dangling_anchor_is_kept_but_not_located() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, Some("sc_12_1"), None).unwrap();

        let t = board.threads.iter().find(|t| t.id == "t_dangling").unwrap();
        assert_eq!(t.anchors.len(), 1);
        let a = &t.anchors[0];
        assert_eq!(a.kind, "planted");
        assert_eq!(a.scene, "sc_ghost");
        assert!(!a.located);
        assert_eq!(a.chapter_id, None);
        assert_eq!(a.chapter_no, None);
        assert_eq!(a.scene_no, None);
        assert_eq!(a.scene_title, None);
        assert!(!a.future);
        assert_eq!(t.latest, None);
        assert_eq!(t.dormant_chapters, None);
        assert!(!t.dormant);
    }

    /// 已回收 / 弃用 / 仅计划埋设永不沉寂；due_volume 是计划埋设卷不是回收期限
    #[test]
    fn board_resolved_abandoned_planned_never_dormant() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        // 参照第 30 章：早已越过 planned 的第 3 卷，沉寂章数也远超主线阈值
        let board = thread_board_overview(&paths, None, Some("ch_30")).unwrap();

        let resolved = board.threads.iter().find(|t| t.id == "t_resolved").unwrap();
        assert_eq!(resolved.status, "resolved");
        assert_eq!(resolved.dormant_chapters, Some(22));
        assert!(!resolved.dormant);

        let abandoned = board
            .threads
            .iter()
            .find(|t| t.id == "t_abandoned")
            .unwrap();
        assert_eq!(abandoned.status, "abandoned");
        assert_eq!(abandoned.dormant_chapters, Some(26));
        assert!(!abandoned.dormant);

        let planned = board.threads.iter().find(|t| t.id == "t_planned").unwrap();
        assert_eq!(planned.status, "planned");
        assert_eq!(planned.due_volume, Some(3));
        assert_eq!(planned.anchors, Vec::new());
        assert!(!planned.dormant);
    }

    /// threads.toml 不存在 → 空线索表 Ok（新建项目）；写坏 → Err
    #[test]
    fn board_missing_or_corrupt_threads_toml() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "样例书").unwrap();
        // 只要结构，不要线索
        let mut structure =
            String::from("[book]\nid = \"b_root\"\ntitle = \"样例书\"\nchapters = [\"ch_01\"]\n");
        structure.push_str("\n[chapter.ch_01]\ntitle = \"标题01\"\nscenes = [\"sc_01_1\"]\n");
        structure.push_str("\n[scene.sc_01_1]\ntitle = \"场景01-1\"\nfragments = []\n");
        std::fs::write(tmp.path().join("structure.toml"), structure).unwrap();
        let paths = ProjectPaths::new(tmp.path());

        // 不存在 → 空表 Ok，参照照常解析
        assert!(!tmp.path().join("threads.toml").exists());
        let board = thread_board_overview(&paths, Some("sc_01_1"), None).unwrap();
        assert!(board.threads.is_empty());
        assert_eq!(board.reference.source, BoardReferenceSource::Scene);
        assert_eq!(board.reference.chapter_no, Some(1));

        // 写坏 → Err
        std::fs::write(tmp.path().join("threads.toml"), "不是 [ 合法的 toml =").unwrap();
        assert!(thread_board_overview(&paths, Some("sc_01_1"), None).is_err());
    }

    /// 读取错误不能静默当成「没有线索」：threads.toml 的位置被目录占用
    /// （权限、IO 故障的同类）→ 必须报 Err（带文件名），让前端走失败 + 重试
    #[test]
    fn board_reports_thread_toml_read_errors_instead_of_silence() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "样例书").unwrap();
        let mut structure =
            String::from("[book]\nid = \"b_root\"\ntitle = \"样例书\"\nchapters = [\"ch_01\"]\n");
        structure.push_str("\n[chapter.ch_01]\ntitle = \"标题01\"\nscenes = [\"sc_01_1\"]\n");
        structure.push_str("\n[scene.sc_01_1]\ntitle = \"场景01-1\"\nfragments = []\n");
        std::fs::write(tmp.path().join("structure.toml"), structure).unwrap();
        // 把 threads.toml 的位置建成一个目录：读取必然失败且不是 NotFound
        std::fs::create_dir(tmp.path().join("threads.toml")).unwrap();
        let paths = ProjectPaths::new(tmp.path());

        let err = thread_board_overview(&paths, Some("sc_01_1"), None).unwrap_err();
        assert!(
            matches!(err, StudioError::Io(ref m) if m.contains("threads.toml")),
            "读取错误应报 Io 且带文件名: {err:?}"
        );
    }

    /// 构想线索永不沉寂——即使它带着认知时间线、即使沉寂章数早已超过阈值
    /// （回归：样例的 t_planned 没有触点，状态过滤对它根本不起作用，
    /// 构想参与沉寂的变异会全绿漏网）
    #[test]
    fn board_planned_with_touches_never_dormant_and_agent_stays_silent() {
        let tmp = setup_sample();
        // 只有一条构想线索：三个叙事锚点都没设，仅一条认知时间线（lin 在 sc_02_1 起已知）
        std::fs::write(
            tmp.path().join("threads.toml"),
            r#"[[thread]]
id = "t_idea"
title = "只有构想的暗线"
priority = "main"
[[thread.knowledge]]
observer = { character = "lin" }
state_timeline = [{ scene = "sc_02_1", state = "known" }]
"#,
        )
        .unwrap();
        let paths = ProjectPaths::new(tmp.path());

        // 参照第 30 章：认知触点在第 2 章 → 相隔 28 ≥ 主线阈值 10，但构想不沉寂
        let board = thread_board_overview(&paths, None, Some("ch_30")).unwrap();
        assert_eq!(board.threads.len(), 1);
        let t = &board.threads[0];
        assert_eq!(t.status, "planned");
        assert_eq!(
            (t.dormant_chapters, t.dormant, t.threshold),
            (Some(28), false, 10)
        );
        assert_eq!(t.anchors.len(), 1);
        assert_eq!(t.anchors[0].kind, "knowledge");
        assert_eq!(
            t.latest
                .as_ref()
                .map(|l| (l.scene_id.as_str(), l.chapter_no)),
            Some(("sc_02_1", 2))
        );

        // Agent 备稿同一参照场景也不出预警（两侧走同一个 analyze）
        let tool = crate::tools::PrepareWritingTool::new(crate::tools::ToolContext::new(
            tmp.path().to_path_buf(),
        ));
        let out = tool
            .execute(&serde_json::json!({ "scene_id": "sc_30_1" }))
            .unwrap();
        assert!(!out.contains("伏笔沉寂预警"), "构想线索不得预警: {out}");
    }

    /// 落在参照章里的触点不算「之后」（future 只对严格在其后的章成立）——
    /// 前端据此显示「在参照章之后」，参照章自身的触点标 future 会误导
    #[test]
    fn board_anchor_in_reference_chapter_is_not_future() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, Some("sc_13_1"), None).unwrap();

        // t_future 的埋设点恰好在参照章（第 13 章）：future == false；第 35 章的仍为 true
        let t = board.threads.iter().find(|t| t.id == "t_future").unwrap();
        let planted = t.anchors.iter().find(|a| a.scene == "sc_13_1").unwrap();
        assert!(!planted.future, "参照章自身的触点不算未来");
        let late = t.anchors.iter().find(|a| a.scene == "sc_35_1").unwrap();
        assert!(late.future);
        // 相隔仍饱和到 0
        assert_eq!(t.dormant_chapters, Some(0));

        // 参照章之前的触点同样不是 future（t_letter：第 2 章埋设、第 9 章认知）
        let letter = board.threads.iter().find(|t| t.id == "t_letter").unwrap();
        assert!(letter.anchors.iter().all(|a| !a.future));
    }

    /// 序列化键名用 camelCase（前端契约：backend.ts 的 DTO）
    #[test]
    fn board_serialization_uses_camel_case_keys() {
        let tmp = setup_sample();
        let paths = ProjectPaths::new(tmp.path());
        let board = thread_board_overview(&paths, Some("sc_12_1"), None).unwrap();
        let v = serde_json::to_value(&board).unwrap();

        // 参照与全表层
        let rf = &v["reference"];
        for key in [
            "source",
            "sceneId",
            "chapterId",
            "chapterNo",
            "totalChapters",
        ] {
            assert!(rf.get(key).is_some(), "reference 缺键 {key}");
        }
        for key in ["reference", "chapters", "threads", "thresholds", "warnings"] {
            assert!(v.get(key).is_some(), "overview 缺键 {key}");
        }
        assert_eq!(v["thresholds"]["main"], 10);
        assert_eq!(v["thresholds"]["minor"], 20);
        assert!(
            v["chapters"][0].get("volumeOrder").is_some(),
            "章节缺键 volumeOrder"
        );

        // 线索层
        let t = &v["threads"][0];
        for key in [
            "id",
            "title",
            "description",
            "priority",
            "isMain",
            "status",
            "scope",
            "dueVolume",
            "anchors",
            "latest",
            "dormantChapters",
            "threshold",
            "dormant",
            "duplicateTitle",
        ] {
            assert!(t.get(key).is_some(), "thread 缺键 {key}");
        }

        // 触点层（t_letter 有 knowledge 锚）
        let letter = v["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == "t_letter")
            .unwrap();
        let a = &letter["anchors"][0];
        for key in [
            "kind",
            "scene",
            "observerKind",
            "observerId",
            "observerLabel",
            "state",
            "located",
            "chapterId",
            "chapterNo",
            "sceneNo",
            "sceneTitle",
            "future",
        ] {
            assert!(a.get(key).is_some(), "anchor 缺键 {key}");
        }
        assert!(letter["latest"].get("sources").is_some());
        assert!(letter["latest"].get("sceneId").is_some());
    }

    // ── 纯函数直接用例（不读盘） ──────────────────────────────

    fn placed(
        id: &str,
        chapter_pos: usize,
        reading_index: usize,
        title: Option<&str>,
    ) -> PlacedScene {
        PlacedScene {
            id: id.to_string(),
            chapter_pos,
            reading_index,
            title: title.map(|t| t.to_string()),
        }
    }

    /// 输入顺序 = 输出顺序；is_main / threshold 按优先级推导；
    /// 已定位触点按阅读序排前（枚举顺序 != 阅读序时也要重排）
    #[test]
    fn analyze_preserves_threads_file_order_and_thresholds() {
        let file = ThreadsFile::from_toml_str(
            r#"
[[thread]]
id = "t_main"
title = "主线"
priority = "main"
planted_at = "sc_00"

[[thread]]
id = "t_minor"
title = "支线"
planted_at = "sc_01"

[[thread]]
id = "t_planned"
title = "构想"
priority = "main"

[[thread]]
id = "t_reorder"
title = "锚点晚于认知"
planted_at = "sc_02"
[[thread.knowledge]]
observer = "reader"
state_timeline = [{ scene = "sc_00", state = "suspected" }]
"#,
        )
        .unwrap();
        let names = HashMap::new();
        let chapters: Vec<String> = (0..3).map(|i| format!("ch_{i:02}")).collect();
        let scenes = vec![
            placed("sc_00", 0, 0, Some("开场")),
            placed("sc_01", 1, 1, None),
            placed("sc_02", 2, 2, Some("收尾")),
        ];
        let out = analyze_thread_activity(&ThreadActivityInput {
            threads: &file.threads,
            chapter_ids: &chapters,
            scenes: &scenes,
            reference_chapter_pos: Some(2),
            entity_names: &names,
        });

        // 输入顺序 = 输出顺序（analyze 不排序，排序是 sort_for_board 的事）
        assert_eq!(
            out.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t_main", "t_minor", "t_planned", "t_reorder"]
        );
        // is_main / threshold：主线 10、支线 20
        assert_eq!(
            out.iter()
                .map(|t| (t.is_main, t.threshold))
                .collect::<Vec<_>>(),
            vec![(true, 10), (false, 20), (true, 10), (false, 20)]
        );
        // 状态推导
        assert_eq!(
            out.iter().map(|t| t.status.as_str()).collect::<Vec<_>>(),
            vec!["planted", "planted", "planned", "planted"]
        );
        // 锚点重排：planted（sc_02）枚举在前，但阅读序在后 → 认知（sc_00）排前
        let reorder = out.iter().find(|t| t.id == "t_reorder").unwrap();
        assert_eq!(reorder.anchors[0].kind, "knowledge");
        assert_eq!(reorder.anchors[1].kind, "planted");
        // 最近动静取阅读序最晚的 sc_02（第 3 章、章内第 1 场、标题取场景表）
        let latest = reorder.latest.as_ref().unwrap();
        assert_eq!(latest.scene_id, "sc_02");
        assert_eq!(latest.chapter_no, 3);
        assert_eq!(latest.scene_no, 1);
        assert_eq!(latest.scene_title.as_deref(), Some("收尾"));
        assert_eq!(reorder.dormant_chapters, Some(0));
    }

    /// 看板排序：沉寂 → 未沉寂已埋/已揭 → 构想（计划卷升序 None 最后）→ 已回收 → 弃用
    #[test]
    fn sort_for_board_groups_and_due_volume_order() {
        let file = ThreadsFile::from_toml_str(
            r#"
[[thread]]
id = "t_b"
title = "长线构想"
priority = "main"

[[thread]]
id = "t_a"
title = "卷三构想"
priority = "minor"
due_volume = 3

[[thread]]
id = "t_c"
title = "卷二构想"
priority = "main"
due_volume = 2

[[thread]]
id = "t_e"
title = "刚动过的支线"
priority = "minor"
planted_at = "sc_01"

[[thread]]
id = "t_d"
title = "沉寂主线"
priority = "main"
planted_at = "sc_00"
"#,
        )
        .unwrap();
        let names = HashMap::new();
        // 21 章，参照第 21 章（pos 20）：t_d 沉寂 20 ≥ 10；t_e 相隔 19 < 20
        let chapters: Vec<String> = (0..21).map(|i| format!("ch_{i:02}")).collect();
        let scenes: Vec<PlacedScene> = (0..21)
            .map(|i| placed(&format!("sc_{i:02}"), i, i, None))
            .collect();
        let mut out = analyze_thread_activity(&ThreadActivityInput {
            threads: &file.threads,
            chapter_ids: &chapters,
            scenes: &scenes,
            reference_chapter_pos: Some(20),
            entity_names: &names,
        });
        assert!(out.iter().find(|t| t.id == "t_d").unwrap().dormant);
        sort_for_board(&mut out);

        // 组 1 沉寂（t_d）→ 组 2 未沉寂已埋（t_e）→ 组 3 构想按计划卷升序、None 最后
        assert_eq!(
            out.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t_d", "t_e", "t_c", "t_a", "t_b"]
        );
    }

    /// 同一条线索既有有效锚点又有失效引用：已定位的按阅读序在前、
    /// 失效引用稳定地垫在后；最近动静与相隔章数不受失效锚点影响
    #[test]
    fn analyze_located_anchors_precede_dangling_in_reading_order() {
        let file = ThreadsFile::from_toml_str(
            r#"
[[thread]]
id = "t_mixed"
title = "一半锚点失效"
priority = "minor"
planted_at = "sc_05_1"
revealed_at = "sc_ghost"
resolved_at = "sc_03_2"
[[thread.knowledge]]
observer = "reader"
state_timeline = [{ scene = "sc_09_1", state = "known" }]
"#,
        )
        .unwrap();
        let names = HashMap::new();
        // 场景表刻意不含 sc_ghost（失效引用）；阅读序：sc_03_2 < sc_05_1 < sc_09_1
        let chapters: Vec<String> = (0..10).map(|i| format!("ch_{i:02}")).collect();
        let scenes = vec![
            placed("sc_03_2", 2, 5, Some("早场")),
            placed("sc_05_1", 4, 8, None),
            placed("sc_09_1", 8, 17, None),
        ];
        let out = analyze_thread_activity(&ThreadActivityInput {
            threads: &file.threads,
            chapter_ids: &chapters,
            scenes: &scenes,
            reference_chapter_pos: Some(9),
            entity_names: &names,
        });

        let t = &out[0];
        // 锚点顺序：有效触点按阅读序（sc_03_2 → sc_05_1 → sc_09_1），
        // 失效引用 sc_ghost 垫底（枚举在 revealed 上，kind 保持 revealed）
        let seq: Vec<&str> = t.anchors.iter().map(|a| a.scene.as_str()).collect();
        assert_eq!(seq, ["sc_03_2", "sc_05_1", "sc_09_1", "sc_ghost"]);
        let last = t.anchors.last().unwrap();
        assert!(!last.located);
        assert_eq!(last.kind, "revealed");
        assert_eq!(last.chapter_id, None);
        // 最近动静取已定位触点里阅读序最晚的 sc_09_1，sources 只含该场景的触点
        let latest = t.latest.as_ref().unwrap();
        assert_eq!(latest.scene_id, "sc_09_1");
        assert_eq!(latest.sources.len(), 1);
        assert_eq!(latest.sources[0].kind, "knowledge");
        assert_eq!(t.dormant_chapters, Some(1));
    }

    /// derive_thread_status：弃用 > 已回收 > 已揭示 > 已埋设 > 构想
    #[test]
    fn derive_thread_status_precedence() {
        let file = ThreadsFile::from_toml_str(
            r#"
[[thread]]
id = "t1"
title = "仅构想"

[[thread]]
id = "t2"
title = "已埋设"
planted_at = "sc_00"

[[thread]]
id = "t3"
title = "已揭示"
planted_at = "sc_00"
revealed_at = "sc_01"

[[thread]]
id = "t4"
title = "已回收"
planted_at = "sc_00"
revealed_at = "sc_01"
resolved_at = "sc_02"

[[thread]]
id = "t5"
title = "弃用盖过一切"
planted_at = "sc_00"
resolved_at = "sc_01"
abandoned = true
"#,
        )
        .unwrap();
        let got: Vec<&str> = file.threads.iter().map(derive_thread_status).collect();
        assert_eq!(
            got,
            vec!["planned", "planted", "revealed", "resolved", "abandoned"]
        );
    }
}

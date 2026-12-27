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

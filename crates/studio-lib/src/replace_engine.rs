//! 全书查找替换 — 匹配与预览引擎（接口冻结；实现见 feat/replace-engine）
//!
//! 职责：按阅读结构扫描正文（片段 frontmatter 之后的 body），在**原始文本**上
//! 计算 Unicode 正确的匹配区间与替换结果，产出可序列化的替换计划 [`ReplacePlan`]。
//! 只读：预览不改任何文件。匹配与替换只在这里算一次，执行阶段按指纹核对后
//! 直接复用计划里的区间与替换文本。
//!
//! 匹配规则：
//! - 普通文本与正则都走 `regex` 引擎（普通文本按字面转义），保证大小写不敏感
//!   匹配在原文上的字节区间正确——`to_lowercase` 会改变部分字符的字节长度，
//!   不能用它定位
//! - 普通文本：替换内容按字面插入；正则：替换内容支持 `$1` / `${name}` 引用
//!   分组，`$$` 表示 `$` 本身（`regex` 的展开语法）
//! - 正则默认按多行模式编译（`(?m)`：`^` `$` 匹配每行边界），跨行匹配由表达式
//!   自己用 `(?s)` 打开；出现零长度匹配直接报错（防批量插入与无限处理）
//! - 同一片段内多次命中逐条给出；替换只扫原文一遍，替换结果里再次出现查找
//!   文本不会被重复替换；替换前后正文完全相同的片段 `changes = false`，
//!   不进入写入范围
//!
//! 范围（[`ReplaceScope`]）：全书 / 指定卷（`order`，0 = 未分卷）/ 指定章节 /
//! 指定场景。卷归属与审稿工作台同口径：`chapters.toml` 的 `volume_order`
//! （同 `scene_index::load_volumes`），卷名取 `outline.toml`。只处理
//! `structure.toml` 阅读结构里登记的片段；frontmatter（id / anchors）永不参与
//! 匹配，文件缺失 / 不可读 / 解析失败的片段列进 `unreadable` 并附原因。
//!
//! 契约（接口冻结）：类型字段不得增删改名，函数签名不变。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::StudioError;

/// 上下文窗（每个匹配项前后各取的字符数，与全书检索同宽）
pub const CONTEXT_CHARS: usize = 40;

// ============================================================================
// 数据模型
// ============================================================================

/// 匹配与替换条件
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchOptions {
    /// 查找内容：普通文本按字面、正则按表达式解释；空白串视为无效
    pub query: String,
    /// 替换内容：普通文本按字面、正则支持 `$1` / `${name}` / `$$`
    pub replacement: String,
    /// 区分大小写（默认不区分）
    #[serde(default)]
    pub case_sensitive: bool,
    /// 正则表达式模式（默认普通文本）
    #[serde(default)]
    pub regex: bool,
}

/// 作用范围
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReplaceScope {
    /// 全书
    All,
    /// 指定卷（`order` 1 起；0 = 未分卷）
    Volume { order: u32 },
    /// 指定章节
    Chapter { id: String },
    /// 指定场景（如当前场景）
    Scene { id: String },
}

/// 计划的总览数字（预览顶栏与确认提示用）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSummary {
    /// 匹配项总数（含 `changes = false` 片段里的命中）
    pub total_matches: usize,
    /// 至少有一处命中的片段数
    pub matched_fragments: usize,
    /// 替换后正文真的会变的片段数（= 写入范围）
    pub changed_fragments: usize,
    /// 涉及的场景 / 章节 / 卷数量（按命中算）
    pub scenes: usize,
    pub chapters: usize,
    pub volumes: usize,
    /// 有命中但替换前后正文完全相同的片段数（不写入）
    pub unchanged_fragments: usize,
    /// 无法处理（缺失 / 不可读 / 解析失败）的片段数
    pub unreadable_fragments: usize,
}

/// 计划里一个有命中的片段
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanFragment {
    pub fragment_id: String,
    pub scene_id: String,
    pub scene_title: Option<String>,
    /// 场景在全书阅读序里的序号（1 起）
    pub scene_no: usize,
    pub chapter_id: String,
    pub chapter_title: String,
    /// 章节阅读序章号（1 起）
    pub chapter_no: usize,
    /// 所属卷序号（1 起）；0 = 未分卷
    pub volume_order: u32,
    /// 卷名；未分卷为 None
    pub volume_name: Option<String>,
    /// 整个片段文件内容的指纹（[`content_fingerprint`]，执行前按它核对）
    pub fingerprint: String,
    /// 命中数
    pub match_count: usize,
    /// 应用全部命中后正文是否真的改变（false = 不进入写入范围）
    pub changes: bool,
}

/// 一个匹配项
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanMatch {
    /// 稳定标识：`<fragment_id>#<ordinal>`
    pub id: String,
    pub fragment_id: String,
    /// 片段内第几处命中（0 起，按正文顺序）
    pub ordinal: usize,
    /// 命中区间（片段正文的字节偏移，`start <= end`，落在字符边界上）
    pub start: usize,
    pub end: usize,
    /// 命中的原文
    pub matched: String,
    /// 替换后的文本（正则已展开分组引用；普通文本即替换内容）
    pub replaced: String,
    /// 命中前的上下文（至多 [`CONTEXT_CHARS`] 个字符）
    pub context_before: String,
    /// 命中后的上下文（至多 [`CONTEXT_CHARS`] 个字符）
    pub context_after: String,
}

/// 无法处理的片段及原因
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadableFragment {
    pub fragment_id: String,
    pub scene_id: String,
    pub chapter_id: String,
    pub reason: String,
}

/// 替换计划：一次预览的完整结果。只含计划，不含任何改写后的完整正文——
/// 执行阶段由后端按指纹核对后用 [`apply_matches`] 重新生成
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacePlan {
    /// 计划标识（后端生成，前端原样回传）
    pub plan_id: String,
    /// 发起预览时的项目根（原样记录，执行时必须一致）
    pub project_root: String,
    /// 项目标识：`structure.toml` 的 `[book].id`（执行时必须一致）
    pub book_id: String,
    /// 生成时间（毫秒时间戳）
    pub created_ms: u64,
    pub options: MatchOptions,
    pub scope: ReplaceScope,
    pub summary: PlanSummary,
    /// 有命中的片段（阅读序）
    pub fragments: Vec<PlanFragment>,
    /// 全部匹配项（阅读序；不再截断到 200 条）
    pub matches: Vec<PlanMatch>,
    /// 无法处理的片段（阅读序）
    pub unreadable: Vec<UnreadableFragment>,
    /// 计划指纹：对条件、范围、各片段指纹与命中区间、无法处理清单的摘要。
    /// 同一项目同一内容重算必然相同；任何一处变化都会不同
    pub plan_hash: String,
}

// ============================================================================
// API
// ============================================================================

/// 计算替换计划（只读，不登记；登记在 [`crate::replace::preview`]）。
///
/// 不加任何闸；调用方（Tauri 层）按需持读守卫以获得一致的快照。
/// 出错条件（均为 `StudioError::Config`，消息面向用户）：
/// - 查找内容为空（纯空白）
/// - 正则语法错误（带 regex 库的原始说明）
/// - 正则可以匹配空内容（零长度匹配）
/// - `structure.toml` 缺失或解析失败；范围指向不存在的章节 / 场景 / 卷
pub fn preview(
    root: &Path,
    options: &MatchOptions,
    scope: &ReplaceScope,
) -> Result<ReplacePlan, StudioError> {
    let _ = (root, options, scope);
    Err(StudioError::Config("契约桩：待任务 A 实现".into()))
}

/// 计算计划但不登记（给定 `plan_id` 与时间；测试与事务层重算用）
pub fn plan_with_id(
    root: &Path,
    options: &MatchOptions,
    scope: &ReplaceScope,
    plan_id: &str,
    created_ms: u64,
) -> Result<ReplacePlan, StudioError> {
    let _ = (root, options, scope, plan_id, created_ms);
    Err(StudioError::Config("契约桩：待任务 A 实现".into()))
}

/// 内容指纹：两个不同种子的 FNV-1a 64 位拼成 128 位小写十六进制
/// （算法同 `diagnostic_ignore::entry_id`）。只用于判断「内容是否变过」，
/// 不作安全用途
pub fn content_fingerprint(content: &str) -> String {
    let bytes = content.as_bytes();
    format!(
        "{:016x}{:016x}",
        crate::diagnostic_ignore::fnv1a(0xcbf29ce484222325, bytes),
        crate::diagnostic_ignore::fnv1a(0x9e3779b97f4a7c15, bytes)
    )
}

/// 对一条片段正文应用一组命中（同一片段、按正文顺序、互不重叠），返回新正文。
///
/// 只做区间替换，不重新扫描：替换结果里再次出现查找文本不会被重复替换。
/// 空切片返回原文。区间越界、落在字符边界之外、乱序或重叠 → `Config`
/// （计划由引擎产出，正常不会触发；这是执行前的最后一道防线）。
pub fn apply_matches(body: &str, matches: &[&PlanMatch]) -> Result<String, StudioError> {
    let mut out = String::with_capacity(body.len());
    let mut cursor = 0usize;
    for m in matches {
        if m.start < cursor
            || m.end < m.start
            || !body.is_char_boundary(m.start)
            || !body.is_char_boundary(m.end)
        {
            return Err(StudioError::Config(format!(
                "匹配区间无效（片段 {} 第 {} 处命中：{}..{}）",
                m.fragment_id, m.ordinal, m.start, m.end
            )));
        }
        out.push_str(&body[cursor..m.start]);
        out.push_str(&m.replaced);
        cursor = m.end;
    }
    out.push_str(&body[cursor..]);
    Ok(out)
}

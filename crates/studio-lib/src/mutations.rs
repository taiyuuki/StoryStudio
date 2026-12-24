//! 共享变更层 — 所有项目文件写入的唯一入口
//!
//! 设计目标：消除 Agent tools 和 commands 之间的平行实现，
//! 所有结构性变更（创建/删除/重命名）都经过本模块。
//!
//! 级联删除策略：
//! - 硬级联（拥有关系）：删 chapter → 连带删其下 scene + fragment 文件；
//!   删 scene → 连带删其下 fragment 文件。
//! - 半级联（关系边引用）：删 entity → 连带清理 relations.toml 中以该实体为
//!   from 或 to 的关系边，避免悬空关系。
//! - 软级联（其他引用）：断言、POV、锚点等引用不会清理，
//!   由 compiler 诊断（orphan_assertion / orphan_reference）暴露。

use std::path::{Path, PathBuf};

use serde::Serialize;
use story_project_format::knowledge_file::{
    AssertionDef, EvidenceDef, EvidenceFile, StoryTimeDef as AssertionStoryTimeDef,
    ValidityDef as AssertionValidityDef,
};
use story_project_format::structure_toml::StoryTimeDef;
use story_project_format::{
    is_valid_status, AnchoringFile, AssertionsFile, ChapterDef, ChapterOutlineDef, ChaptersFile,
    EntityFile, FragmentFile, OutlineFile, ProjectPaths, RelationDef, RelationTimeDef,
    RelationsFile, SceneDef, StructureFile, ThreadsFile, UnresolvedRefDef, ValidityDef,
};

use crate::error::StudioError;
use crate::journal;

// ============================================================================
// 辅助宏/函数：加载或创建默认
// ============================================================================

/// 从 TOML 文件加载，文件不存在或为空则返回 Default。
trait LoadOrDefault: Sized {
    fn load_or_default(path: &Path) -> Result<Self, StudioError>;
}

impl LoadOrDefault for StructureFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl LoadOrDefault for AssertionsFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl LoadOrDefault for EvidenceFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl LoadOrDefault for ThreadsFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl LoadOrDefault for OutlineFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl LoadOrDefault for RelationsFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl LoadOrDefault for AnchoringFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

fn load_toml<T>(path: &Path) -> Result<T, StudioError>
where
    T: for<'de> serde::Deserialize<'de> + Default,
{
    if !path.exists() {
        return Ok(T::default());
    }
    let content = std::fs::read_to_string(path)?;
    if content.trim().is_empty() {
        return Ok(T::default());
    }
    toml::from_str(&content)
        .map_err(|e| StudioError::Config(format!("解析 {} 失败: {e}", path.display())))
}

/// 写入 TOML 文件：先序列化，再原子写入（`.tmp` → fsync → rename）。
pub(crate) trait SaveToml {
    fn save(&self, path: &Path) -> Result<(), StudioError>;
}

impl SaveToml for StructureFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 structure.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl SaveToml for AssertionsFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 assertions.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl SaveToml for EvidenceFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 evidence.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl SaveToml for ThreadsFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 threads.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl SaveToml for OutlineFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 outline.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl LoadOrDefault for ChaptersFile {
    fn load_or_default(path: &Path) -> Result<Self, StudioError> {
        load_toml(path)
    }
}

impl SaveToml for ChaptersFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 chapters.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl SaveToml for RelationsFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 relations.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

impl SaveToml for AnchoringFile {
    fn save(&self, path: &Path) -> Result<(), StudioError> {
        let s = self
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 anchoring.toml 失败: {e}")))?;
        story_project_format::atomic::write(path, &s)?;
        Ok(())
    }
}

/// 读取并解析 structure.toml（必须存在）
pub(crate) fn load_structure(paths: &ProjectPaths) -> Result<StructureFile, StudioError> {
    let path = paths.structure_toml();
    let content = std::fs::read_to_string(&path)
        .map_err(|e| StudioError::Io(format!("读取 structure.toml 失败: {e}")))?;
    StructureFile::from_toml_str(&content)
        .map_err(|e| StudioError::Config(format!("解析 structure.toml 失败: {e}")))
}

/// 读取 chapters.toml，文件不存在或为空时返回 default。
/// 卷的唯一真相源在 outline.toml：读取时顺带完成遗留卷副本的合并迁移。
pub fn load_chapters_file(paths: &ProjectPaths) -> Result<ChaptersFile, StudioError> {
    let (file, _) = story_project_format::load_chapters_unified(paths);
    Ok(file)
}

/// 将 ChaptersFile 写回 chapters.toml。
pub fn save_chapters_file(paths: &ProjectPaths, file: &ChaptersFile) -> Result<(), StudioError> {
    file.save(&paths.chapters_toml())
}

/// 脉络线索引用归一：把 threads 字段里的「线索标题」解析为 threads.toml 中的线索 ID。
///
/// 脉络写入侧对 threads 字段来者不拒（Agent 常传标题），而消费侧
/// （get_scene_context / prepare_writing 的认知快照）一律按 ID 查找——
/// 标题引用会显示成「threads.toml 中不存在」，设计意图与认知矩阵脱钩。
/// 在写入侧统一归一：
/// - 恰是存在的线索 ID → 原样保留
/// - 命中线索标题（精确匹配）→ 换成对应 ID
/// - 都不是 → 保留原值并返回警告（不静默丢数据，回执推动补建或修正）
pub fn resolve_thread_refs(paths: &ProjectPaths, refs: &[String]) -> (Vec<String>, Vec<String>) {
    if refs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let file = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap_or_default();
    let mut resolved = Vec::with_capacity(refs.len());
    let mut warnings = Vec::new();
    for r in refs {
        if file.threads.iter().any(|t| &t.id == r) {
            resolved.push(r.clone());
        } else if let Some(t) = file.threads.iter().find(|t| &t.title == r) {
            resolved.push(t.id.clone());
        } else {
            resolved.push(r.clone());
            warnings
                .push(format!("线索「{r}」在 threads.toml 中不存在（已按原样保留）：请先 create_thread 建立该线索，或修正引用"));
        }
    }
    (resolved, warnings)
}

/// 脉络角色引用归一：把 characters 字段里的「角色名/别名」解析为角色 ID。
///
/// 与 [`resolve_thread_refs`] 同理：消费侧（prepare_writing 的涉及角色速查）
/// 按 ID 匹配，名字引用会被静默跳过。匹配 display_name 与 aliases（精确匹配）；
/// 角色目录扫不到引用对应的实体时保留原值并返回警告。
pub fn resolve_character_refs(paths: &ProjectPaths, refs: &[String]) -> (Vec<String>, Vec<String>) {
    if refs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut roster: Vec<(String, String, Vec<String>)> = Vec::new(); // (id, display_name, aliases)
    let dir = paths.characters_dir();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(entity) = EntityFile::from_toml_str(&content) else {
                continue;
            };
            roster.push((entity.id, entity.display_name, entity.aliases));
        }
    }
    let mut resolved = Vec::with_capacity(refs.len());
    let mut warnings = Vec::new();
    for r in refs {
        if roster.iter().any(|(id, _, _)| id == r) {
            resolved.push(r.clone());
        } else if let Some((id, _, _)) = roster
            .iter()
            .find(|(_, name, aliases)| name == r || aliases.iter().any(|a| a == r))
        {
            resolved.push(id.clone());
        } else {
            resolved.push(r.clone());
            warnings
                .push(format!("角色「{r}」在角色名册中不存在（已按原样保留）：请先 create_character 建档，或修正引用"));
        }
    }
    (resolved, warnings)
}

/// 章节收尾提示（写正文回执用）：scene/fragment 所属章节的全部场景
/// 都已有正文片段、且章节脉络状态未到 completed 时，返回提示行。
///
/// 场景"有正文"以 fragments 列表非空为准（与 parse.empty_scene 同口径）。
pub fn chapter_completion_hint(paths: &ProjectPaths, scene_or_fragment_id: &str) -> Option<String> {
    let scene_id = if scene_or_fragment_id.starts_with("f_") {
        scene_of_fragment_id(paths, scene_or_fragment_id)?
    } else {
        scene_or_fragment_id.to_string()
    };
    let structure = load_structure(paths).ok()?;
    // 定位场景所属章节
    let (ch_id, chapter) = structure
        .chapter
        .iter()
        .find(|(_, ch)| ch.scenes.iter().any(|s| s == &scene_id))?;
    if chapter.scenes.is_empty() {
        return None;
    }
    let all_written = chapter.scenes.iter().all(|s| {
        structure
            .scene
            .get(s)
            .map(|sc| !sc.fragments.is_empty())
            .unwrap_or(false)
    });
    if !all_written {
        return None;
    }
    let chapters = ChaptersFile::load_or_default(&paths.chapters_toml()).ok()?;
    let index = chapters
        .chapters
        .iter()
        .position(|c| c.chapter_id.as_deref() == Some(ch_id))?;
    // 脉络带节拍时，场景数未覆盖节拍数说明骨架尚未建全（逐场增建的写法），
    // 此时"所有已有场景均有正文"不等于"本章写完"，不提示。
    if !chapters.chapters[index].beats.is_empty()
        && chapter.scenes.len() < chapters.chapters[index].beats.len()
    {
        return None;
    }
    if chapters.chapters[index].status == story_project_format::chapters_file::STATUS_COMPLETED {
        return None;
    }
    Some(format!(
        "\n💡 本章 {}「{}」的所有场景均已有正文，可用 update_chapter_outline(index={}, status=\"completed\") 标记本章完成",
        ch_id,
        chapters.chapters[index].title,
        index + 1
    ))
}

/// 本章规划线索仍未埋设的提醒（写正文回执用）：章节脉络 entry.threads 中
/// 存在状态仍为 planned 的线索时返回提示行。动笔阶段作者/AI 专注正文，
/// 线索状态推进最易被遗漏、长期停留在 planned——提示落在写入时机，把
/// 推进动作带进当前上下文。best-effort，不影响写入。
pub fn planned_threads_hint(paths: &ProjectPaths, scene_or_fragment_id: &str) -> Option<String> {
    let scene_id = if scene_or_fragment_id.starts_with("f_") {
        scene_of_fragment_id(paths, scene_or_fragment_id)?
    } else {
        scene_or_fragment_id.to_string()
    };
    let structure = load_structure(paths).ok()?;
    let ch_id = structure
        .chapter
        .iter()
        .find(|(_, ch)| ch.scenes.iter().any(|s| s == &scene_id))
        .map(|(id, _)| id.clone())?;
    let chapters = ChaptersFile::load_or_default(&paths.chapters_toml()).ok()?;
    let entry = chapters
        .chapters
        .iter()
        .find(|c| c.chapter_id.as_deref() == Some(&ch_id))?;
    if entry.threads.is_empty() {
        return None;
    }
    let threads = ThreadsFile::load_or_default(&paths.threads_toml()).ok()?;
    // 与 ThreadStatus::derive 同口径：planned = 四个锚点均未设置
    let planned: Vec<String> = entry
        .threads
        .iter()
        .filter_map(|tid| {
            let t = threads.threads.iter().find(|t| &t.id == tid)?;
            let is_planned = !t.abandoned
                && t.planted_at.is_none()
                && t.revealed_at.is_none()
                && t.resolved_at.is_none();
            is_planned.then(|| format!("{} ({})", t.title, t.id))
        })
        .collect();
    if planned.is_empty() {
        return None;
    }
    Some(format!(
        "\n💡 本章规划线索「{}」仍为 planned，若本场已埋下伏笔，\
         建议 advance_thread（或 write_fragment_text 的 advance_threads 参数）推进",
        planned.join("」「")
    ))
}

/// 场景元数据缺失提示（写正文回执用）：场景已有正文但 summary 或
/// story_time 缺失时返回提示行。这两项直接喂 get_story_recap 的摘要质量
/// 与时间线注记，高速写作时最容易长期空白——提示落在写入时机，把
/// 补齐动作推进到 Agent 的当前上下文里。best-effort，不影响写入。
pub fn scene_metadata_gap_note(paths: &ProjectPaths, scene_or_fragment_id: &str) -> Option<String> {
    let scene_id = if scene_or_fragment_id.starts_with("f_") {
        scene_of_fragment_id(paths, scene_or_fragment_id)?
    } else {
        scene_or_fragment_id.to_string()
    };
    let structure = load_structure(paths).ok()?;
    let scene = structure.scene.get(&scene_id)?;
    if scene.fragments.is_empty() {
        return None; // 尚无正文，元数据缺失是常态（还没到补的时机）
    }
    let mut missing = Vec::new();
    if scene.summary.as_deref().is_none_or(|s| s.trim().is_empty()) {
        missing.push("summary（摘要）");
    }
    if scene.story_time.is_none() {
        missing.push("story_time（故事时间）");
    }
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "\n💡 场景 {scene_id} 已有正文但缺少{}，建议顺手用 update_scene 补齐\
         （影响 get_story_recap 的回顾质量与时间线注记）",
        missing.join("、")
    ))
}

/// story_time 的继承哨兵：传「同上」/「继承」表示沿用阅读序上一场景的时间锚。
pub fn is_inherit_sentinel(raw: &str) -> bool {
    matches!(raw.trim(), "同上" | "继承")
}

/// 故事时间是否为空表：年月日、历法标签、间隔全都没有。
///
/// 空表在数据上等价于「未设置」，不落盘（见 [`resolve_story_time`] 与
/// [`update_scene`]）。
pub fn is_empty_story_time(def: &StoryTimeDef) -> bool {
    def.year.is_none()
        && def.month.is_none()
        && def.day.is_none()
        && def.anchor.as_deref().is_none_or(|a| a.trim().is_empty())
        && def.gap.as_deref().is_none_or(|g| g.trim().is_empty())
}

/// 故事时间是否带时间锚：数值年或历法标签。
///
/// 只有间隔的表不算——间隔描述的是「该场景与它前一场」的关系，换一个场景
/// 就不成立，不能作为「同上」的继承来源。
pub fn has_time_anchor(def: &StoryTimeDef) -> bool {
    def.year.is_some() || def.anchor.as_deref().is_some_and(|a| !a.trim().is_empty())
}

/// 解析故事时间字符串（时间锚的文本形态）。
///
/// 输入: "1925" / "1925-3" / "1925-3-15"（数值锚）/ 任意文本（历法标签锚，
/// 如 灵历3217年 / 某个雨夜；可比较性由项目历法决定，解析不了仅展示）。
/// 返回: 空串 → `Ok(None)`（清除）；其余 → `Ok(Some(def))`，只含时间锚、不带间隔。
pub fn parse_story_time(s: &str) -> Result<Option<StoryTimeDef>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None); // 清除
    }
    // 数值锚：1023 / 1023-9 / 1023-9-15
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        let parts: Vec<&str> = s.split('-').collect();
        let year: i32 = parts[0]
            .parse()
            .map_err(|_| format!("story_time 无效: {s}（年份须为数字）"))?;
        if parts.len() > 3 {
            return Err(format!("story_time 无效: {s}（最多 年-月-日 三段）"));
        }
        let month = match parts.get(1).filter(|x| !x.is_empty()) {
            None => None,
            Some(m) => Some(
                m.parse::<u8>()
                    .map_err(|_| format!("story_time 月份无效: {m}（1-12）"))?,
            ),
        };
        if let Some(m) = month {
            if !(1..=12).contains(&m) {
                return Err(format!("story_time 月份无效: {m}（1-12）"));
            }
        }
        let day = match parts.get(2).filter(|x| !x.is_empty()) {
            None => None,
            Some(d) => Some(
                d.parse::<u8>()
                    .map_err(|_| format!("story_time 日期无效: {d}（1-31）"))?,
            ),
        };
        if let Some(d) = day {
            if !(1..=31).contains(&d) {
                return Err(format!("story_time 日期无效: {d}（1-31）"));
            }
        }
        return Ok(Some(StoryTimeDef {
            year: Some(year),
            month,
            day,
            anchor: None,
            gap: None,
        }));
    }
    // 只由数字与连字符组成、却不以数字开头（"-9"、"--"）：这是残缺的数值锚——
    // 年月日输入清掉年后拼出来的那种。当成历法标签收下不会报错，场景的时间却
    // 从数值年悄悄变成「时间无法定位」；当场拒绝，让调用方看见问题。
    if s.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return Err(format!("story_time 无效: {s}（年份须为数字）"));
    }
    // 历法标签锚
    Ok(Some(StoryTimeDef {
        year: None,
        month: None,
        day: None,
        anchor: Some(s.to_string()),
        gap: None,
    }))
}

/// 解析时间继承：取阅读序上目标场景之前、最近一个**带时间锚**的场景
/// （见 [`has_time_anchor`]；只有间隔的表与空表会被跳过），返回它的时间锚。
///
/// 同章连续场景大多时间相同，逐场重打标签的心智负担由此收敛为一个哨兵词。
/// 只继承时间锚、不继承间隔：间隔是来源场景与它前一场的关系，对本场景不成立。
/// 刻意保持显式（不静默继承）：时间跳切的场景仍须作者亲口声明，否则会
/// 污染 timeline 的叙事时间倒流检测。此前没有任何场景设置过时间锚时返回 Err。
pub fn inherited_story_time(paths: &ProjectPaths, scene_id: &str) -> Result<StoryTimeDef, String> {
    let structure = load_structure(paths).map_err(|e| e.to_string())?;
    let mut seq: Vec<&str> = Vec::new();
    for ch_id in &structure.book.chapters {
        if let Some(ch) = structure.chapter.get(ch_id) {
            seq.extend(ch.scenes.iter().map(|s| s.as_str()));
        }
    }
    let pos = seq
        .iter()
        .position(|s| *s == scene_id)
        .ok_or_else(|| format!("场景 {scene_id} 不在结构树中，无法解析「同上」"))?;
    for prev in seq[..pos].iter().rev() {
        let Some(st) = structure
            .scene
            .get(*prev)
            .and_then(|sc| sc.story_time.as_ref())
        else {
            continue;
        };
        if !has_time_anchor(st) {
            // 只有间隔 / 空表：不是可继承的时间锚，继续往前找
            continue;
        }
        return Ok(StoryTimeDef {
            year: st.year,
            month: st.month,
            day: st.day,
            anchor: st.anchor.clone(),
            gap: None,
        });
    }
    Err(
        "「同上」无可继承：阅读序上此场景之前没有任何场景设置过时间锚（只设了间隔的不算），\
         请直接传时间（数字如 1023-9-15，或历法/相对标签如 灵历3217年、同日正午）"
            .into(),
    )
}

/// 计算场景应写入的故事时间——`update_scene` 的 story_time / gap 与
/// `write_fragment_text` 的 scene_time 共用的唯一一处合并逻辑。
///
/// 以场景现值为基底，只改提供的子字段：
/// - `anchor_raw`：`None` = 不动；空串 = 清除时间锚；「同上」= 继承阅读序上
///   上一场景的时间锚（见 [`inherited_story_time`]）；其余按数字 / 历法标签解析
/// - `gap_raw`：`None` = 不动；空串 = 清除间隔；其余为新的间隔
///
/// 时间锚与间隔互不影响：只提供其一时，另一项保留本场景现值——继承来的时间锚
/// 不带来源场景的间隔。两者都未提供时原样返回现值（空表现范化为「未设置」）。
/// 结果全空时返回 `Ok(None)`：空表不落盘。只计算，不写入。
pub fn resolve_story_time(
    paths: &ProjectPaths,
    scene_id: &str,
    anchor_raw: Option<&str>,
    gap_raw: Option<&str>,
) -> Result<Option<StoryTimeDef>, String> {
    let existing = load_structure(paths)
        .map_err(|e| e.to_string())?
        .scene
        .get(scene_id)
        .and_then(|scene| scene.story_time.clone())
        .filter(|def| !is_empty_story_time(def));
    let mut merged = existing.unwrap_or_default();

    if let Some(raw) = anchor_raw {
        let raw = raw.trim();
        if raw.is_empty() {
            // 只清时间锚，间隔留着
            merged.year = None;
            merged.month = None;
            merged.day = None;
            merged.anchor = None;
        } else {
            let anchor = if is_inherit_sentinel(raw) {
                inherited_story_time(paths, scene_id)?
            } else {
                parse_story_time(raw)?.ok_or_else(|| format!("story_time 无效: {raw}"))?
            };
            merged.year = anchor.year;
            merged.month = anchor.month;
            merged.day = anchor.day;
            merged.anchor = anchor.anchor;
        }
    }
    if let Some(raw) = gap_raw {
        // 只改间隔，时间锚留着
        let gap = raw.trim();
        merged.gap = (!gap.is_empty()).then(|| gap.to_string());
    }

    Ok(if is_empty_story_time(&merged) {
        None
    } else {
        Some(merged)
    })
}

/// 首次写入正文时自动推进脉络状态 planned → writing（幂等，单向）。
///
/// completed 保持人工/质检门槛不自动推进——完成态喂给编译诊断的封卷
/// 判定，误标会连带改变 unused_thread 告警，需要比"有正文"更强的确认。
///
/// 返回 Some(提示行) 表示本次发生了推进；章节无绑定脉络、状态非 planned
/// 或保存失败（best-effort）时返回 None。
pub fn auto_advance_outline_writing(
    paths: &ProjectPaths,
    scene_or_fragment_id: &str,
) -> Option<String> {
    let scene_id = if scene_or_fragment_id.starts_with("f_") {
        scene_of_fragment_id(paths, scene_or_fragment_id)?
    } else {
        scene_or_fragment_id.to_string()
    };
    let structure = load_structure(paths).ok()?;
    let ch_id = structure
        .chapter
        .iter()
        .find(|(_, ch)| ch.scenes.iter().any(|s| s == &scene_id))
        .map(|(id, _)| id.clone())?;

    let mut chapters = ChaptersFile::load_or_default(&paths.chapters_toml()).ok()?;
    let (title, should_advance) = {
        let entry = chapters
            .chapters
            .iter()
            .find(|c| c.chapter_id.as_deref() == Some(&ch_id))?;
        (
            entry.title.clone(),
            entry.status == story_project_format::chapters_file::STATUS_PLANNED,
        )
    };
    if !should_advance {
        return None;
    }
    // 重新可变定位后推进（title 已克隆，避开跨借用）
    let entry = chapters
        .chapters
        .iter_mut()
        .find(|c| c.chapter_id.as_deref() == Some(&ch_id))?;
    entry.status = story_project_format::chapters_file::STATUS_WRITING.to_string();
    if save_chapters_file(paths, &chapters).is_err() {
        return None; // best-effort：推进失败不影响写入主流程
    }
    Some(format!(
        "\n✅ 检测到本章首次写入正文，已自动推进脉络「{title}」状态 planned → writing"
    ))
}

// ---------------------------------------------------------------------------
// 章节脉络变更（逐章生文流水线用；index 为 1-based，与
// tools/chapters.rs 中 get_chapter_outline 展示的编号一致）
// ---------------------------------------------------------------------------

fn chapter_outline_at(
    file: &mut ChaptersFile,
    index: usize,
) -> Result<&mut ChapterOutlineDef, StudioError> {
    let slot = index
        .checked_sub(1)
        .filter(|i| *i < file.chapters.len())
        .ok_or_else(|| {
            StudioError::NotFound(format!(
                "章节脉络 index={index} 不存在（共 {} 章）",
                file.chapters.len()
            ))
        })?;
    Ok(&mut file.chapters[slot])
}

/// 推进单章脉络状态（planned→writing→completed，单向）。
///
/// 返回推进后的状态。
pub fn set_chapter_outline_status(
    paths: &ProjectPaths,
    index: usize,
    status: &str,
) -> Result<String, StudioError> {
    if !is_valid_status(status) {
        return Err(StudioError::Config(format!(
            "status 必须是 planned/writing/completed，收到 '{status}'"
        )));
    }
    let order = |s: &str| -> u8 {
        match s {
            "planned" => 0,
            "writing" => 1,
            _ => 2,
        }
    };

    let mut file = load_chapters_file(paths)?;
    let item = chapter_outline_at(&mut file, index)?;
    if order(status) < order(&item.status) {
        return Err(StudioError::Config(format!(
            "状态仅允许单向推进（planned → writing → completed）：当前为 {}，不能改为 {}",
            item.status, status
        )));
    }
    item.status = status.to_string();
    save_chapters_file(paths, &file)?;
    Ok(status.to_string())
}

/// 回填章节脉络的 chapter_id（对齐 structure.toml）。
///
/// 空字符串清除回填。
pub fn backfill_chapter_outline_id(
    paths: &ProjectPaths,
    index: usize,
    chapter_id: &str,
) -> Result<(), StudioError> {
    let mut file = load_chapters_file(paths)?;
    let item = chapter_outline_at(&mut file, index)?;
    item.chapter_id = if chapter_id.is_empty() {
        None
    } else {
        Some(chapter_id.to_string())
    };
    save_chapters_file(paths, &file)?;
    Ok(())
}

/// 整体替换单章脉络的节拍（beats）。
pub fn update_chapter_outline_beats(
    paths: &ProjectPaths,
    index: usize,
    beats: Vec<String>,
) -> Result<(), StudioError> {
    let mut file = load_chapters_file(paths)?;
    let item = chapter_outline_at(&mut file, index)?;
    item.beats = beats;
    save_chapters_file(paths, &file)?;
    Ok(())
}

/// 追加单章脉络已落实的场景 ID（scenes）。
pub fn append_chapter_outline_scene(
    paths: &ProjectPaths,
    index: usize,
    scene_id: &str,
) -> Result<(), StudioError> {
    let mut file = load_chapters_file(paths)?;
    let item = chapter_outline_at(&mut file, index)?;
    if !item.scenes.iter().any(|s| s == scene_id) {
        item.scenes.push(scene_id.to_string());
    }
    save_chapters_file(paths, &file)?;
    Ok(())
}

// ============================================================================
// ID 生成（集中化，保持各前缀的格式约定）
// ============================================================================

/// 扫描目录中的 `prefix_XXXX.ext` 文件，返回最大十六进制编号
fn find_max_id_hex(dir: &Path, prefix: &str, ext: &str) -> u32 {
    let mut max_num = 0u32;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(num_part) = name.strip_prefix(prefix).and_then(|s| s.strip_suffix(ext)) {
                if let Ok(num) = u32::from_str_radix(num_part, 16) {
                    max_num = max_num.max(num);
                }
            }
        }
    }
    max_num
}

/// 生成下一个 entity ID（角色 c_/地点 l_/道具 i_/组织 o_，4位十六进制）。
///
/// 除目录扫描外，同时把知识层与历史引用（assertions/threads/relations 及
/// 高水位文件）纳入：已删除实体的 ID 若被复用，原先指向它的断言/锚点会
/// 静默改绑到语义完全不同的新实体上——既不报错也无提示。ID 只增不减。
fn next_entity_id(paths: &ProjectPaths, dir: &Path, prefix: &str) -> String {
    let scan_prefix = format!("{prefix}_");
    let mut max = find_max_id_hex(dir, &scan_prefix, ".toml");

    // 知识层引用里的同前缀 ID（悬空引用也是"已分配"）
    for file in [
        paths.knowledge_dir().join("assertions.toml"),
        paths.threads_toml(),
        paths.relations_toml(),
    ] {
        if let Ok(content) = std::fs::read_to_string(&file) {
            max = max.max(max_ref_of_prefix(&content, &scan_prefix));
        }
    }

    // 持久高水位（每前缀一行）
    let watermark_path = paths
        .root()
        .join(".novelstudio")
        .join("entity_id_watermark");
    if let Ok(content) = std::fs::read_to_string(&watermark_path) {
        for line in content.lines() {
            if let Some(value) = line.strip_prefix(&scan_prefix) {
                if let Ok(n) = u32::from_str_radix(value.trim(), 16) {
                    max = max.max(n);
                }
            }
        }
    }

    let next = max + 1;
    let _ = std::fs::create_dir_all(paths.root().join(".novelstudio"));
    // 读改写（同进程串行安全；跨进程由文件锁外的事务性保证近似）
    let mut lines: Vec<String> = std::fs::read_to_string(&watermark_path)
        .map(|c| c.lines().map(str::to_string).collect())
        .unwrap_or_default();
    let entry = format!("{scan_prefix}{next:04X}");
    match lines.iter_mut().find(|l| l.starts_with(&scan_prefix)) {
        Some(slot) => *slot = entry.clone(),
        None => lines.push(entry.clone()),
    }
    let _ = story_project_format::atomic::write(&watermark_path, &lines.join("\n"));

    entry
}

/// 从文本中提取指定前缀（如 l_）十六进制 ID 的最大序号
fn max_ref_of_prefix(content: &str, scan_prefix: &str) -> u32 {
    let prefix_str = scan_prefix.to_string();
    let mut max = 0u32;
    let bytes = content.as_bytes();
    let prefix_bytes = prefix_str.as_bytes();
    let mut i = 0usize;
    while i + prefix_bytes.len() <= bytes.len() {
        if &bytes[i..i + prefix_bytes.len()] == prefix_bytes {
            let start = i + prefix_bytes.len();
            let mut j = start;
            while j < bytes.len() && (bytes[j] as char).is_ascii_hexdigit() {
                j += 1;
            }
            if (3..=6).contains(&(j - start)) {
                if let Ok(n) = u32::from_str_radix(&content[start..j], 16) {
                    max = max.max(n);
                }
            }
            i = j.max(i + prefix_bytes.len());
        } else {
            i += 1;
        }
    }
    max
}

/// 生成下一个 fragment ID（f_，4位十六进制）。
///
/// 除片段目录外，同时把知识层引用（assertions/evidence 中的 f_XXXX）
/// 纳入高水位：已被引用过的 ID 即使文件删除也不回收——否则新片段复用
/// 该 ID 时，外部引用会静默指向全新内容，编译器无从报警。
pub(crate) fn next_fragment_id(paths: &ProjectPaths) -> String {
    let mut max = find_max_id_hex(&paths.fragments_dir(), "f_", ".md");
    for file in ["assertions.toml", "evidence.toml"] {
        if let Ok(content) = std::fs::read_to_string(paths.knowledge_dir().join(file)) {
            max = max.max(max_fragment_ref(&content));
        }
    }

    // 持久高水位：无引用的片段删除后 ID 也不回收，杜绝外部笔记/历史
    // 记录静默指向新内容（目录与知识层引用都看不到已删除的 ID）
    let watermark_path = paths
        .root()
        .join(".novelstudio")
        .join("fragment_id_watermark");
    if let Ok(w) = std::fs::read_to_string(&watermark_path) {
        if let Ok(n) = u32::from_str_radix(w.trim(), 16) {
            max = max.max(n);
        }
    }

    let next = max + 1;
    let _ = std::fs::create_dir_all(paths.root().join(".novelstudio"));
    let _ = story_project_format::atomic::write(&watermark_path, &format!("{next:04X}"));

    format!("f_{next:04X}")
}

/// 从文本中提取 f_XXXX（十六进制）引用的最大序号。
fn max_fragment_ref(content: &str) -> u32 {
    let bytes = content.as_bytes();
    let mut max = 0u32;
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'f' && bytes[i + 1] == b'_' {
            let start = i + 2;
            let mut j = start;
            while j < bytes.len() && (bytes[j] as char).is_ascii_hexdigit() {
                j += 1;
            }
            // 4~6 位十六进制视为 ID（过短/过长的是普通文本）
            if (4..=6).contains(&(j - start)) {
                if let Ok(n) = u32::from_str_radix(&content[start..j], 16) {
                    max = max.max(n);
                }
            }
            i = j.max(i + 2);
        } else {
            i += 1;
        }
    }
    max
}

// ============================================================================
// Entity 变更
// ============================================================================

/// 实体类型（用于路由到正确的子目录）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Character,
    Location,
    Item,
    Organization,
}

impl EntityKind {
    pub fn id_prefix(&self) -> &'static str {
        match self {
            EntityKind::Character => "c",
            EntityKind::Location => "l",
            EntityKind::Item => "i",
            EntityKind::Organization => "o",
        }
    }

    pub fn dir(&self, paths: &ProjectPaths) -> std::path::PathBuf {
        match self {
            EntityKind::Character => paths.characters_dir(),
            EntityKind::Location => paths.locations_dir(),
            EntityKind::Item => paths.items_dir(),
            EntityKind::Organization => paths.organizations_dir(),
        }
    }

    /// 实体类型中文名（提示与错误文案用）
    pub fn type_name_zh(&self) -> &'static str {
        match self {
            EntityKind::Character => "角色",
            EntityKind::Location => "地点",
            EntityKind::Item => "道具",
            EntityKind::Organization => "组织",
        }
    }

    pub fn from_type_str(s: &str) -> Result<Self, StudioError> {
        match s {
            "characters" | "character" => Ok(EntityKind::Character),
            "locations" | "location" => Ok(EntityKind::Location),
            "items" | "item" => Ok(EntityKind::Item),
            "organizations" | "organization" => Ok(EntityKind::Organization),
            other => Err(StudioError::Config(format!("未知实体类型: {other}"))),
        }
    }

    pub fn type_str(&self) -> &'static str {
        match self {
            EntityKind::Character => "characters",
            EntityKind::Location => "locations",
            EntityKind::Item => "items",
            EntityKind::Organization => "organizations",
        }
    }

    /// 根据实体 ID 的前缀推断类型
    pub fn from_id(id: &str) -> Result<Self, StudioError> {
        let prefix = id.split('_').next().unwrap_or("");
        match prefix {
            "c" => Ok(EntityKind::Character),
            "l" => Ok(EntityKind::Location),
            "i" => Ok(EntityKind::Item),
            "o" => Ok(EntityKind::Organization),
            _ => Err(StudioError::Config(format!(
                "无法从 ID '{id}' 推断实体类型"
            ))),
        }
    }
}

/// 创建实体
///
/// 生成新 ID，写入 entities/<subdir>/<id>.toml。
/// 返回新实体的 ID。
pub fn create_entity(
    paths: &ProjectPaths,
    kind: EntityKind,
    name: &str,
) -> Result<String, StudioError> {
    let dir = kind.dir(paths);
    std::fs::create_dir_all(&dir)?;

    let prefix = kind.id_prefix();
    let new_id = next_entity_id(paths, &dir, prefix);

    let entity = match kind {
        EntityKind::Character => EntityFile::new_character(&new_id, name),
        EntityKind::Location => EntityFile::new_location(&new_id, name),
        EntityKind::Item => EntityFile::new_item(&new_id, name),
        EntityKind::Organization => EntityFile::new_organization(&new_id, name),
    };

    let toml_content = entity
        .to_toml_string()
        .map_err(|e| StudioError::Config(format!("序列化实体失败: {e}")))?;
    let file_path = dir.join(format!("{new_id}.toml"));
    story_project_format::atomic::write(&file_path, &toml_content)?;

    Ok(new_id)
}

/// 角色档案的可选字段集（create 时一步建档用，仅 Character）。
///
/// 供 resolve_unresolved_ref 的 create 分支在建档时直接带入，
/// 免去"建档 → 再 update_entity 补档案"的两步。
#[derive(Debug, Clone, Default)]
pub struct CharacterProfileInput {
    pub gender: Option<String>,
    pub occupation: Option<String>,
    pub appearance: Option<String>,
    pub background: Option<String>,
    pub personality: Option<String>,
    pub habits: Option<String>,
}

impl CharacterProfileInput {
    pub fn is_empty(&self) -> bool {
        self.gender.is_none()
            && self.occupation.is_none()
            && self.appearance.is_none()
            && self.background.is_none()
            && self.personality.is_none()
            && self.habits.is_none()
    }
}

/// 将档案字段合并进已存在的角色实体（create_entity 只建空档案）。
///
/// 只覆盖提供的字段，与 update_entity 的合并语义一致。
fn apply_character_profile(
    paths: &ProjectPaths,
    entity_id: &str,
    profile: &CharacterProfileInput,
) -> Result<(), StudioError> {
    let path = paths.characters_dir().join(format!("{entity_id}.toml"));
    let content = std::fs::read_to_string(&path)?;
    let mut entity = EntityFile::from_toml_str(&content)
        .map_err(|e| StudioError::Config(format!("解析实体失败: {e}")))?;
    {
        let p = entity.profile.get_or_insert_with(Default::default);
        if let Some(v) = &profile.gender {
            p.gender = Some(v.clone());
        }
        if let Some(v) = &profile.occupation {
            p.occupation = Some(v.clone());
        }
        if let Some(v) = &profile.appearance {
            p.appearance = Some(v.clone());
        }
        if let Some(v) = &profile.background {
            p.background = Some(v.clone());
        }
        if let Some(v) = &profile.personality {
            p.personality = Some(v.clone());
        }
        if let Some(v) = &profile.habits {
            p.habits = Some(v.clone());
        }
    }
    let toml_content = entity
        .to_toml_string()
        .map_err(|e| StudioError::Config(format!("序列化实体失败: {e}")))?;
    story_project_format::atomic::write(&path, &toml_content)?;
    Ok(())
}

/// 删除实体
///
/// 删除实体自己的 .toml 文件，并清理 relations.toml 中以该实体为端点
/// （from 或 to）的关系边，避免悬空关系。
/// 断言、POV、锚点等其他引用不会清理——由 compiler 诊断暴露悬空引用。
pub fn delete_entity(paths: &ProjectPaths, entity_id: &str) -> Result<(), StudioError> {
    let kind = EntityKind::from_id(entity_id)?;
    let dir = kind.dir(paths);
    let file_path = dir.join(format!("{entity_id}.toml"));

    if !file_path.exists() {
        return Err(StudioError::NotFound(format!("实体 '{entity_id}' 不存在")));
    }

    // 先清理 relations.toml 中引用该实体的关系边（半级联）。
    cleanup_relations_for_entity(paths, entity_id)?;

    std::fs::remove_file(&file_path)?;
    Ok(())
}

/// 清理 relations.toml 中以 `entity_id` 为端点（from 或 to）的所有关系边。
///
/// 若没有任何边命中则不写入文件。返回被移除的边数。
fn cleanup_relations_for_entity(
    paths: &ProjectPaths,
    entity_id: &str,
) -> Result<usize, StudioError> {
    let relations_path = paths.relations_toml();
    let mut file: RelationsFile = RelationsFile::load_or_default(&relations_path)?;

    let before = file.relations.len();
    file.relations
        .retain(|r| r.from != entity_id && r.to != entity_id);
    let removed = before - file.relations.len();

    // 只有发生变更时才回写
    if removed > 0 {
        file.save(&relations_path)?;
    }

    Ok(removed)
}

// ============================================================================
// 实体合并
// ============================================================================

/// merge_entities 的重定向统计（回执展示用）
#[derive(Debug, Default, Clone, Serialize)]
pub struct MergeReport {
    /// 重定向的片段锚点数
    pub anchors: usize,
    /// 重定向的关系端点数（去重/删自环前）
    pub relation_edges: usize,
    /// 合并后删除的自环边数
    pub self_loops_removed: usize,
    /// 重定向的断言 subject 数
    pub assertions: usize,
    /// 重定向后与既有 active 断言完全相同被置为 superseded 的条数
    pub assertions_deduped: usize,
    /// 重定向的场景 POV 数
    pub povs: usize,
    /// 章节脉络 characters 列表中替换的章数
    pub chapter_character_lists: usize,
    /// 线索观察者/关系成员重定向数
    pub thread_refs: usize,
    /// outline 弧线角色重定向数
    pub outline_refs: usize,
    /// 未锚定指代台账 target 重定向数
    pub unresolved_targets: usize,
    /// 吸收进目标档案的别名数
    pub aliases_absorbed: usize,
}

impl MergeReport {
    /// 生成给调用方的回执摘要
    pub fn summary(&self, from_id: &str, into_id: &str) -> String {
        let mut parts = vec![format!(
            "实体 {from_id} 已合并到 {into_id}（原档案名与别名已转入目标档案的别名）"
        )];
        if self.anchors > 0 {
            parts.push(format!("锚点 {} 处", self.anchors));
        }
        if self.relation_edges > 0 {
            let mut s = format!("关系边 {} 条", self.relation_edges);
            if self.self_loops_removed > 0 {
                s.push_str(&format!(
                    "（合并产生自环，删除 {} 条）",
                    self.self_loops_removed
                ));
            }
            parts.push(s);
        }
        if self.assertions > 0 {
            parts.push(format!("断言 {} 条", self.assertions));
        }
        if self.assertions_deduped > 0 {
            parts.push(format!(
                "重定向断言去重 {} 条（与既有 active 断言完全相同，已置为 superseded）",
                self.assertions_deduped
            ));
        }
        if self.povs > 0 {
            parts.push(format!("场景 POV {} 处", self.povs));
        }
        if self.chapter_character_lists > 0 {
            parts.push(format!(
                "章节脉络出场表 {} 章",
                self.chapter_character_lists
            ));
        }
        if self.thread_refs > 0 {
            parts.push(format!("线索观察者/关系成员 {} 处", self.thread_refs));
        }
        if self.outline_refs > 0 {
            parts.push(format!("角色弧线 {} 条", self.outline_refs));
        }
        if self.unresolved_targets > 0 {
            parts.push(format!("未锚定指代归拢目标 {} 条", self.unresolved_targets));
        }
        if self.aliases_absorbed > 0 {
            parts.push(format!("吸收别名 {} 个", self.aliases_absorbed));
        }
        parts.join("，")
    }
}

/// 锚点 role 的去重优先级：appears > mentioned > referenced
fn anchor_role_rank(role: &str) -> u8 {
    match role {
        "appears" => 3,
        "mentioned" => 2,
        _ => 1,
    }
}

/// 合并实体：把 `from_id` 的一切引用重定向到 `into_id`，然后删除 from。
///
/// 典型场景：匿名占位实体（如「九一真凶」）在真名揭晓后并入正式角色档案。
/// 约束：两个实体必须同类型；from 的档案名与别名转入 into 的别名
/// （from 的其他档案字段不合并，由 compiler 的空段提示人工核对）。
///
/// 重定向范围：片段锚点 / relations / 断言 subject / 场景 POV /
/// 章节脉络 characters / 线索观察者与关系成员 / outline 弧线角色 /
/// 未锚定指代台账 target。
pub fn merge_entities(
    paths: &ProjectPaths,
    from_id: &str,
    into_id: &str,
) -> Result<MergeReport, StudioError> {
    if from_id == into_id {
        return Err(StudioError::Config("合并的两个实体不能相同".to_string()));
    }
    let from_kind = EntityKind::from_id(from_id)?;
    let into_kind = EntityKind::from_id(into_id)?;
    if from_kind != into_kind {
        return Err(StudioError::Config(format!(
            "跨类型实体不能合并（{from_id} 是 {from_kind:?}，{into_id} 是 {into_kind:?}）"
        )));
    }
    let from_path = paths
        .file_for_id(from_id)
        .unwrap_or_else(|| Path::new("/nonexistent").to_path_buf());
    let into_path = paths
        .file_for_id(into_id)
        .ok_or_else(|| StudioError::Config(format!("无效的实体 ID: {into_id}")))?;
    if !from_path.exists() {
        return Err(StudioError::NotFound(format!("实体 '{from_id}' 不存在")));
    }
    if !into_path.exists() {
        return Err(StudioError::NotFound(format!("实体 '{into_id}' 不存在")));
    }

    let mut report = MergeReport::default();

    // 1. 名称吸收：from 的 display_name + aliases 并入 into 的 aliases
    let from_content = std::fs::read_to_string(&from_path)?;
    let into_content = std::fs::read_to_string(&into_path)?;
    let from_entity = EntityFile::from_toml_str(&from_content)
        .map_err(|e| StudioError::Config(format!("解析 {from_id} 失败: {e}")))?;
    let mut into_entity = EntityFile::from_toml_str(&into_content)
        .map_err(|e| StudioError::Config(format!("解析 {into_id} 失败: {e}")))?;
    for name in std::iter::once(&from_entity.display_name).chain(from_entity.aliases.iter()) {
        if name != &into_entity.display_name
            && !name.is_empty()
            && !into_entity.aliases.iter().any(|a| a == name)
        {
            into_entity.aliases.push(name.clone());
            report.aliases_absorbed += 1;
        }
    }
    if report.aliases_absorbed > 0 {
        let toml_content = into_entity
            .to_toml_string()
            .map_err(|e| StudioError::Config(format!("序列化 {into_id} 失败: {e}")))?;
        story_project_format::atomic::write(&into_path, &toml_content)?;
    }

    // 2. 片段锚点重定向（同实体去重，保留高优先级 role）
    if let Ok(entries) = std::fs::read_dir(paths.fragments_dir()) {
        for entry in entries.filter_map(|e| e.ok()) {
            let fname = entry.file_name().to_string_lossy().to_string();
            if !fname.ends_with(".md") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(mut fragment) = FragmentFile::parse(&content) else {
                continue;
            };
            let mut changed = false;
            for anchor in &mut fragment.frontmatter.anchors {
                if anchor.entity == from_id {
                    anchor.entity = into_id.to_string();
                    report.anchors += 1;
                    changed = true;
                }
            }
            if changed {
                // 同实体去重：保留 role 优先级高的条目
                let mut merged: Vec<story_project_format::fragment_file::AnchorEntry> = Vec::new();
                for anchor in fragment.frontmatter.anchors {
                    match merged.iter_mut().find(|a| a.entity == anchor.entity) {
                        Some(existing) => {
                            if anchor_role_rank(&anchor.role) > anchor_role_rank(&existing.role) {
                                existing.role = anchor.role;
                            }
                        }
                        None => merged.push(anchor),
                    }
                }
                fragment.frontmatter.anchors = merged;
                crate::journal::write_verified(
                    paths.root(),
                    "entity_merge",
                    &entry.path(),
                    &fragment.to_markdown(),
                )?;
            }
        }
    }

    // 3. relations：端点重定向 + 删自环 + 去重
    let relations_path = paths.relations_toml();
    let mut relations = RelationsFile::load_or_default(&relations_path)?;
    for r in &mut relations.relations {
        let mut hit = false;
        if r.from == from_id {
            r.from = into_id.to_string();
            hit = true;
        }
        if r.to == from_id {
            r.to = into_id.to_string();
            hit = true;
        }
        if hit {
            report.relation_edges += 1;
        }
    }
    let before_dedup = relations.relations.len();
    relations.relations.retain(|r| r.from != r.to);
    report.self_loops_removed = before_dedup - relations.relations.len();
    // 按 (from, to, relation) 去重（保序，保留首个）
    let mut seen = std::collections::BTreeSet::new();
    relations
        .relations
        .retain(|r| seen.insert((r.from.clone(), r.to.clone(), r.relation.clone())));
    if report.relation_edges > 0 || report.self_loops_removed > 0 {
        relations.save(&relations_path)?;
    }

    // 4. 断言 subject / object（object 为实体引用的谓词，如 holds/member_of/located_at）
    let assertions_path = paths.assertions_toml();
    let mut assertions = AssertionsFile::load_or_default(&assertions_path)?;
    let mut assertion_changed = false;
    for a in &mut assertions.assertions {
        let mut hit = false;
        if a.subject == from_id {
            a.subject = into_id.to_string();
            hit = true;
        }
        if matches!(&a.object, toml::Value::String(s) if s == from_id) {
            a.object = toml::Value::String(into_id.to_string());
            hit = true;
        }
        if hit {
            report.assertions += 1;
            assertion_changed = true;
        }
    }
    // 去重：重定向后与目标实体既有 active 断言完全相同（subject+predicate+object）
    // 的会成对生效——add 路径对完全相同断言自动跳过，merge 也要保持这一不变量。
    // 保留先出现的一条（通常是目标实体原有断言，ID 稳定），后出现的置为
    // superseded 保留合并痕迹；重复项的证据引用先转移给保留者。
    {
        let mut keepers: Vec<(String, String, toml::Value, usize)> = Vec::new();
        let mut superseded: Vec<(usize, usize)> = Vec::new();
        for (i, a) in assertions.assertions.iter().enumerate() {
            if matches!(a.status.as_str(), "superseded" | "contradicted") {
                continue;
            }
            let key = (a.subject.clone(), a.predicate.clone(), a.object.clone());
            match keepers
                .iter()
                .position(|(s, p, o, _)| *s == key.0 && *p == key.1 && *o == key.2)
            {
                Some(k) => superseded.push((i, keepers[k].3)),
                None => keepers.push((key.0, key.1, key.2, i)),
            }
        }
        if !superseded.is_empty() {
            for (dupe, keeper) in &superseded {
                let ev = assertions.assertions[*dupe].evidence.clone();
                for e in ev {
                    if !assertions.assertions[*keeper].evidence.contains(&e) {
                        assertions.assertions[*keeper].evidence.push(e);
                    }
                }
                assertions.assertions[*dupe].status = "superseded".to_string();
            }
            report.assertions_deduped = superseded.len();
            assertion_changed = true;
        }
    }
    if assertion_changed {
        assertions.save(&assertions_path)?;
    }

    // 5. 场景 POV
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;
    let mut structure_changed = false;
    for scene in structure.scene.values_mut() {
        if scene.pov.as_deref() == Some(from_id) {
            scene.pov = Some(into_id.to_string());
            report.povs += 1;
            structure_changed = true;
        }
    }
    if structure_changed {
        structure.save(&structure_path)?;
    }

    // 6. 章节脉络 characters
    let mut chapters = load_chapters_file(paths)?;
    let mut chapters_changed = false;
    for ch in chapters.chapters.iter_mut() {
        if ch.characters.iter().any(|c| c == from_id) {
            ch.characters.retain(|c| c != from_id);
            if !ch.characters.iter().any(|c| c == into_id) {
                ch.characters.push(into_id.to_string());
            }
            report.chapter_character_lists += 1;
            chapters_changed = true;
        }
    }
    if chapters_changed {
        save_chapters_file(paths, &chapters)?;
    }

    // 7. 线索观察者 + 关系成员
    let threads_path = paths.threads_toml();
    let mut threads = ThreadsFile::load_or_default(&threads_path)?;
    let mut threads_changed = false;
    for t in threads.threads.iter_mut() {
        for k in &mut t.knowledge {
            let hit = match &mut k.observer {
                story_project_format::threads_file::ObserverDef::Character { character }
                    if character == from_id =>
                {
                    *character = into_id.to_string();
                    true
                }
                story_project_format::threads_file::ObserverDef::Organization { organization }
                    if organization == from_id =>
                {
                    *organization = into_id.to_string();
                    true
                }
                _ => false,
            };
            if hit {
                report.thread_refs += 1;
                threads_changed = true;
            }
        }
        for rel in &mut t.relationships {
            for e in &mut rel.entities {
                if *e == from_id {
                    *e = into_id.to_string();
                    report.thread_refs += 1;
                    threads_changed = true;
                }
            }
            rel.entities.dedup();
        }
    }
    if threads_changed {
        threads.save(&threads_path)?;
    }

    // 8. outline 弧线角色
    let outline_path = paths.outline_toml();
    let mut outline = OutlineFile::load_or_default(&outline_path)?;
    let mut outline_changed = false;
    for arc in outline.arcs.iter_mut() {
        if arc.character == from_id {
            arc.character = into_id.to_string();
            report.outline_refs += 1;
            outline_changed = true;
        }
    }
    if outline_changed {
        outline.save(&outline_path)?;
    }

    // 9. 未锚定指代台账 target
    let anchoring_path = paths.anchoring_toml();
    let mut anchoring = AnchoringFile::load_or_default(&anchoring_path)?;
    let mut anchoring_changed = false;
    for r in &mut anchoring.refs {
        if r.target.as_deref() == Some(from_id) {
            r.target = Some(into_id.to_string());
            report.unresolved_targets += 1;
            anchoring_changed = true;
        }
    }
    if anchoring_changed {
        anchoring.save(&anchoring_path)?;
    }

    // 10. 删除 from 实体文件
    std::fs::remove_file(&from_path)?;

    Ok(report)
}

// ============================================================================
// Structure 变更（Chapter / Scene / Fragment）
// ============================================================================

/// 创建章节
///
/// 生成 ch_XX ID，追加到 book.chapters 数组并写入 chapter 定义。
/// 若 chapters.toml 中存在同名的待写脉络（chapter_id 为空），自动回填
/// chapter_id，避免脉络与结构两套 ID 脱钩。
/// 返回新章节 ID。
pub fn create_chapter(paths: &ProjectPaths, title: &str) -> Result<String, StudioError> {
    create_chapter_linked(paths, title).map(|(id, _)| id)
}

/// create_chapter 与脉络表联动的结果（回执提示用）
#[derive(Debug)]
pub enum OutlineLinkOutcome {
    /// 脉络表为空或无待回填虚拟章：无需联动
    NoCandidate,
    /// 命中同名虚拟章并已回填 chapter_id
    Linked(String),
    /// 未命中同名，但存在标题相近的待回填虚拟章（疑似同一章、写法有出入）
    NearMiss(String),
}

/// 创建章节并联动章节脉络，返回 (新章节 ID, 脉络联动结果)。
///
/// 脉络联动：chapters.toml 存在标题归一化相同的待回填虚拟章时自动
/// 回填 chapter_id；标题只是相近（包含关系或长公共前缀）时不自动回填，
/// 以 NearMiss 暴露给调用方提示人工确认。
pub fn create_chapter_linked(
    paths: &ProjectPaths,
    title: &str,
) -> Result<(String, OutlineLinkOutcome), StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let max_num = structure
        .book
        .chapters
        .iter()
        .filter_map(|ch| ch.strip_prefix("ch_").and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);

    let new_id = format!("ch_{:02}", max_num + 1);
    structure.book.chapters.push(new_id.clone());
    structure.chapter.insert(
        new_id.clone(),
        ChapterDef {
            title: title.to_string(),
            symbol: None,
            scenes: Vec::new(),
        },
    );

    structure.save(&structure_path)?;

    // 按标题自动关联章节脉络（同名且未回填 chapter_id 的待写章）
    let outcome = link_chapter_outline_by_title(paths, &new_id, title);

    Ok((new_id, outcome))
}

/// 标题归一化：去空白、去全半角标点、去"第X章"前缀，用于模糊匹配。
fn normalize_chapter_title(title: &str) -> String {
    let stripped = title.trim();
    // 去"第X章"前缀（X 为数字或中文数字）
    let body = if let Some(rest) = stripped.strip_prefix('第') {
        let chars: Vec<char> = rest.chars().collect();
        let digits: &[char] = &[
            '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '〇', '零', '一', '二', '三', '四',
            '五', '六', '七', '八', '九', '十', '百', '千',
        ];
        let mut i = 0;
        while i < chars.len() && digits.contains(&chars[i]) {
            i += 1;
        }
        if i < chars.len() && (chars[i] == '章' || chars[i] == '回') {
            chars[i + 1..].iter().collect::<String>()
        } else {
            stripped.to_string()
        }
    } else {
        stripped.to_string()
    };
    body.chars()
        .filter(|c| !c.is_whitespace() && !" 　·.。:：，,、-—《》\"'「」『』".contains(*c))
        .collect()
}

/// 在 chapters.toml 中找标题匹配且未回填 chapter_id 的脉络，回填之。
///
/// 未命中同名时不静默了事：存在标题相近的待回填虚拟章时返回 NearMiss，
/// 让调用方在回执里提示——否则脉络条目会永久停留虚拟态且无人知晓。
fn link_chapter_outline_by_title(
    paths: &ProjectPaths,
    chapter_id: &str,
    title: &str,
) -> OutlineLinkOutcome {
    let Ok(mut file) = load_chapters_file(paths) else {
        return OutlineLinkOutcome::NoCandidate;
    };
    if file.chapters.is_empty() {
        return OutlineLinkOutcome::NoCandidate;
    }
    let normalized = normalize_chapter_title(title);
    if normalized.is_empty() {
        return OutlineLinkOutcome::NoCandidate;
    }
    let matched = file
        .chapters
        .iter()
        .position(|c| c.chapter_id.is_none() && normalize_chapter_title(&c.title) == normalized);
    if let Some(index) = matched {
        file.chapters[index].chapter_id = Some(chapter_id.to_string());
        let linked_title = file.chapters[index].title.clone();
        let _ = save_chapters_file(paths, &file);
        return OutlineLinkOutcome::Linked(linked_title);
    }

    // 近似候选：包含关系（任一方向）或公共前缀 ≥4 字，两串都 ≥2 字才有意义
    let near = file.chapters.iter().find(|c| {
        if c.chapter_id.is_some() {
            return false;
        }
        let cand = normalize_chapter_title(&c.title);
        cand.chars().count() >= 2
            && normalized.chars().count() >= 2
            && (cand.contains(&normalized)
                || normalized.contains(&cand)
                || cand
                    .chars()
                    .zip(normalized.chars())
                    .take_while(|(a, b)| a == b)
                    .count()
                    >= 4)
    });
    match near {
        Some(c) => OutlineLinkOutcome::NearMiss(c.title.clone()),
        None => OutlineLinkOutcome::NoCandidate,
    }
}

/// 重命名章节
pub fn rename_chapter(
    paths: &ProjectPaths,
    chapter_id: &str,
    new_title: &str,
) -> Result<(), StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let chapter = structure
        .chapter
        .get_mut(chapter_id)
        .ok_or_else(|| StudioError::NotFound(format!("章节 '{chapter_id}' 不存在")))?;
    chapter.title = new_title.to_string();

    structure.save(&structure_path)?;
    Ok(())
}

/// 删除章节（硬级联）
///
/// 从 book.chapters 移除 + 删除 chapter 条目。
/// 级联删除其下所有 scene 及 scene 下的 fragment 文件。
///
/// 脉络联动：chapters.toml 中指向该章的 chapter_id 被清除（设计记录
/// 保留、退回虚拟章），避免悬空引用。返回被解除关联的脉络标题。
pub fn delete_chapter(
    paths: &ProjectPaths,
    chapter_id: &str,
) -> Result<DeleteChapterOutcome, StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let chapter = structure
        .chapter
        .remove(chapter_id)
        .ok_or_else(|| StudioError::NotFound(format!("章节 '{chapter_id}' 不存在")))?;

    structure.book.chapters.retain(|ch| ch != chapter_id);

    // 级联删除 scene 和 fragment 文件。顺序：先摘条目并**快照**，
    // 再落盘 structure，最后才删正文文件。
    let mut doomed: Vec<String> = Vec::new();
    for scene_id in &chapter.scenes {
        doomed.extend(detach_scene_fragments(paths, &mut structure, scene_id));
    }

    structure.save(&structure_path)?;
    remove_fragment_files(paths, &doomed);

    // 被删对象（场景 + 片段）上若有线索叙事锚点，就地清除防悬空
    let mut removed_ids = chapter.scenes.clone();
    removed_ids.extend(doomed);
    let thread_notes = clear_thread_anchor_refs(paths, &removed_ids);

    let unlinked = unlink_chapter_outline(paths, chapter_id);
    Ok(DeleteChapterOutcome {
        unlinked,
        thread_notes,
    })
}

/// 删除物理章节后，把脉络表里指向它的 chapter_id 清除（退回虚拟章），
/// 并把进度回退到 planned。
///
/// 状态描述的是"这章正文写到哪了"：writing/completed 的依据是物理章节
/// 下的场景与片段，物理章节被级联删除后正文不复存在，进度若不回退，
/// get_project_stats 的「脉络进度 X/Y 完成」与「进行中章节」会指向一段
/// 已被删掉的内容；而 update_chapter_outline 的状态单向校验又让用户
/// 无法手工回退——形成只能手改 TOML 解锁的死锁。
///
/// 返回 (脉络标题, 回退前状态)；无关联或读写失败（best-effort）返回 None。
fn unlink_chapter_outline(
    paths: &ProjectPaths,
    chapter_id: &str,
) -> Option<(String, Option<String>)> {
    let mut file = load_chapters_file(paths).ok()?;
    let entry = file
        .chapters
        .iter_mut()
        .find(|c| c.chapter_id.as_deref() == Some(chapter_id))?;
    entry.chapter_id = None;
    let title = entry.title.clone();
    let reverted = if entry.status != story_project_format::chapters_file::STATUS_PLANNED {
        let prev = entry.status.clone();
        entry.status = story_project_format::chapters_file::STATUS_PLANNED.to_string();
        Some(prev)
    } else {
        None
    };
    save_chapters_file(paths, &file).ok()?;
    Some((title, reverted))
}

/// delete_chapter 的回执信息
#[derive(Debug, Default)]
pub struct DeleteChapterOutcome {
    /// 被解除关联的脉络（标题, 回退前状态）
    pub unlinked: Option<(String, Option<String>)>,
    /// 线索悬空锚点清理提示（best-effort）
    pub thread_notes: Vec<String>,
}

/// 清除指向已删除场景/片段的线索叙事锚点（best-effort）。
///
/// 锚点是线索状态的唯一真相源（状态由锚点推导），正文删除后指向它的
/// 锚点即为悬空——状态会对着不存在的正文计数，compile_check 也无从
/// 校验。删除路径上就地清除（repair_project 兜底历史数据），返回
/// 回执提示行；threads.toml 缺失或落盘失败时返回空（悬空锚点留给
/// repair_project 处理，不在回执里假报成功）。
pub fn clear_thread_anchor_refs(paths: &ProjectPaths, removed_ids: &[String]) -> Vec<String> {
    if removed_ids.is_empty() {
        return Vec::new();
    }
    let removed: std::collections::HashSet<&str> = removed_ids.iter().map(String::as_str).collect();
    let threads_path = paths.root().join("threads.toml");
    let Ok(mut file) = ThreadsFile::load_or_default(&threads_path) else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    for t in &mut file.threads {
        let title = t.title.clone();
        for (label, anchor) in [
            ("埋设", &mut t.planted_at),
            ("揭示", &mut t.revealed_at),
            ("回收", &mut t.resolved_at),
        ] {
            if anchor.as_deref().is_some_and(|v| removed.contains(v)) {
                notes.push(format!(
                    "⚠️ 线索「{title}」的{label}锚点 {} 已随本次删除清除（状态自动回退；\
                     如仍需要请重新 advance_thread 锚定到现存场景）",
                    anchor.as_deref().unwrap_or_default()
                ));
                *anchor = None;
            }
        }
    }
    if notes.is_empty() {
        return notes;
    }
    if file.save(&threads_path).is_err() {
        eprintln!("[delete] 线索悬空锚点清理落盘失败（锚点保留，可稍后 repair_project 处理）");
        return Vec::new();
    }
    notes
}

/// 创建场景
///
/// 生成 sc_XX_YY ID（章节号内递增），追加到 chapter.scenes 并写入 scene 定义。
/// 返回新场景 ID。
pub fn create_scene(
    paths: &ProjectPaths,
    chapter_id: &str,
    title: &str,
    pov: Option<&str>,
) -> Result<String, StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let ch_num = chapter_id.strip_prefix("ch_").unwrap_or("01");

    let chapter = structure
        .chapter
        .get_mut(chapter_id)
        .ok_or_else(|| StudioError::NotFound(format!("章节 '{chapter_id}' 不存在")))?;

    let max_num = chapter
        .scenes
        .iter()
        .filter_map(|s| {
            s.strip_prefix(&format!("sc_{ch_num}_"))
                .and_then(|n| n.parse::<u32>().ok())
        })
        .max()
        .unwrap_or(0);

    let new_id = format!("sc_{ch_num}_{:02}", max_num + 1);
    chapter.scenes.push(new_id.clone());

    let scene_def = SceneDef {
        title: Some(title.to_string()),
        pov: pov.map(|p| p.to_string()),
        ..SceneDef::default()
    };
    structure.scene.insert(new_id.clone(), scene_def);

    structure.save(&structure_path)?;
    Ok(new_id)
}

/// 创建场景并可选写入首个片段（高速写作：建场 + 开笔一次往返完成）。
///
/// `initial_text` 为 None 或空白时只建场。片段创建失败时场景已落盘，
/// 等价于旧两步流程的第二步失败，可重试 write_fragment_text。
/// 返回 (场景 ID, 首个片段 ID；只建场时为 None)。
pub fn create_scene_with_fragment(
    paths: &ProjectPaths,
    chapter_id: &str,
    title: &str,
    pov: Option<&str>,
    initial_text: Option<&str>,
    source: crate::stats::WriteSource,
) -> Result<(String, Option<String>), StudioError> {
    let scene_id = create_scene(paths, chapter_id, title, pov)?;
    let fragment_id = match initial_text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => Some(create_fragment_anchored_source(
            paths,
            &scene_id,
            text,
            &[],
            source,
        )?),
        None => None,
    };
    Ok((scene_id, fragment_id))
}

/// 重命名场景
pub fn rename_scene(
    paths: &ProjectPaths,
    scene_id: &str,
    new_title: &str,
) -> Result<(), StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let scene = structure
        .scene
        .get_mut(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;
    scene.title = Some(new_title.to_string());

    structure.save(&structure_path)?;
    Ok(())
}

/// 更新章节属性（标题、symbol）
pub fn update_chapter(
    paths: &ProjectPaths,
    chapter_id: &str,
    title: Option<&str>,
    symbol: Option<&str>,
) -> Result<Vec<&'static str>, StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let chapter = structure
        .chapter
        .get_mut(chapter_id)
        .ok_or_else(|| StudioError::NotFound(format!("章节 '{chapter_id}' 不存在")))?;

    let mut changes: Vec<&'static str> = Vec::new();
    if let Some(t) = title {
        chapter.title = t.to_string();
        changes.push("title");
    }
    if let Some(s) = symbol {
        chapter.symbol = if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        };
        changes.push("symbol");
    }

    if changes.is_empty() {
        return Ok(changes);
    }
    structure.save(&structure_path)?;
    Ok(changes)
}

/// 场景可更新字段的集合（patch 式更新，None = 不修改该字段）
#[derive(Default)]
pub struct SceneUpdate<'a> {
    pub title: Option<&'a str>,
    pub pov: Option<Option<&'a str>>,
    pub mood: Option<Option<&'a str>>,
    pub function: Option<Option<&'a str>>,
    pub summary: Option<Option<&'a str>>,
    pub story_time: Option<Option<StoryTimeDef>>,
}

/// 更新场景属性（标题、pov、mood、function、story_time）
///
/// 每个字段使用 `Option<Option<T>>` 语义：
/// - 外层 None = 不修改
/// - `Some(None)` = 清空该字段
/// - `Some(Some(v))` = 设为新值
pub fn update_scene(
    paths: &ProjectPaths,
    scene_id: &str,
    update: &SceneUpdate,
) -> Result<Vec<&'static str>, StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let scene = structure
        .scene
        .get_mut(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;

    let mut changes: Vec<&'static str> = Vec::new();
    if let Some(t) = update.title {
        scene.title = Some(t.to_string());
        changes.push("title");
    }
    if let Some(pov) = update.pov {
        scene.pov = pov.map(|s| s.to_string());
        changes.push("pov");
    }
    if let Some(mood) = update.mood {
        scene.mood = mood.map(|s| s.to_string());
        changes.push("mood");
    }
    if let Some(func) = update.function {
        scene.function = func.map(|s| s.to_string());
        changes.push("function");
    }
    if let Some(summary) = update.summary {
        scene.summary = summary.map(|s| s.to_string());
        changes.push("summary");
    }
    if let Some(st) = &update.story_time {
        // 空表等价于「未设置」：任何写入路径都不留下空的 [scene.x.story_time]
        scene.story_time = st.clone().filter(|def| !is_empty_story_time(def));
        changes.push("story_time");
    }

    if changes.is_empty() {
        return Ok(changes);
    }
    structure.save(&structure_path)?;
    Ok(changes)
}

/// 设置场景的故事时间——时间锚与间隔的文本形态，与 Agent 的 `update_scene`
/// 工具、写正文时的 `scene_time` 走同一条合并逻辑（[`resolve_story_time`]）：
///
/// - `None` = 不改；空串 = 清除；其余：数字（`1023-9-15`）、历法 / 相对标签
///   （`灵历3217年`，非数字按标签原样保存）或「同上」（沿用阅读序上一场景的时间锚）
/// - 时间锚与间隔互不影响，只提供其一时另一项保留现值；结果全空即「未设置」，不落表
///
/// 桌面端时间线视图的快捷编辑入口。只改 `structure.toml` 里该场景的
/// `story_time`：不动章节顺序、不动正文；写入走 [`update_scene`] 的原子落盘，
/// 调用方（Tauri 命令 / 工具闸门）负责持项目写锁。返回落盘后的故事时间。
///
/// 值没变就不落盘（表单原样点一次保存是常态）：重写 structure.toml 既会惊动
/// 文件监听、让整棵树白刷新一轮，也会抹掉作者在这个文件里手写的注释。
pub fn set_scene_story_time(
    paths: &ProjectPaths,
    scene_id: &str,
    anchor_raw: Option<&str>,
    gap_raw: Option<&str>,
) -> Result<Option<StoryTimeDef>, StudioError> {
    if anchor_raw.is_none() && gap_raw.is_none() {
        return Err(StudioError::Config(
            "至少提供时间锚或间隔之一（传空串表示清除）".to_string(),
        ));
    }
    let resolved =
        resolve_story_time(paths, scene_id, anchor_raw, gap_raw).map_err(StudioError::Config)?;
    let Some(scene) = load_structure(paths)?.scene.remove(scene_id) else {
        return Err(StudioError::NotFound(format!("场景 '{scene_id}' 不存在")));
    };
    let current = scene.story_time.filter(|def| !is_empty_story_time(def));
    if current != resolved {
        let update = SceneUpdate {
            story_time: Some(resolved.clone()),
            ..SceneUpdate::default()
        };
        update_scene(paths, scene_id, &update)?;
    }
    Ok(resolved)
}

/// 场景拆分：at_fragment_id 及其后的片段移入新场景，新场景插到原场景之后
/// （保持阅读序）。片段文件不动，只调整归属列表。返回新场景 ID。
pub fn split_scene(
    paths: &ProjectPaths,
    scene_id: &str,
    at_fragment_id: &str,
    new_title: Option<&str>,
) -> Result<String, StudioError> {
    let structure = load_structure(paths)?;
    let old = structure
        .scene
        .get(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;
    let pos = old
        .fragments
        .iter()
        .position(|f| f == at_fragment_id)
        .ok_or_else(|| {
            StudioError::NotFound(format!("片段 '{at_fragment_id}' 不在场景 '{scene_id}' 中"))
        })?;
    if pos == 0 {
        return Err(StudioError::Config(
            "拆分点不能是场景的第一个片段（新场景会没有内容）".to_string(),
        ));
    }
    let ch_id = structure
        .chapter
        .iter()
        .find(|(_, ch)| ch.scenes.iter().any(|s| s == scene_id))
        .map(|(id, _)| id.clone())
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 未归属任何章节")))?;
    let title = format!(
        "{}（下）",
        old.title.clone().unwrap_or_else(|| "场景".to_string())
    );
    let title = new_title.unwrap_or(&title).to_string();

    let new_id = create_scene(paths, &ch_id, &title, None)?;
    // create_scene 已保存（新场景在章末），重载后搬运片段并调整顺序
    let mut structure = load_structure(paths)?;
    let tail: Vec<String> = structure
        .scene
        .get_mut(scene_id)
        .unwrap()
        .fragments
        .split_off(pos);
    structure.scene.get_mut(&new_id).unwrap().fragments = tail;
    let chapter = structure.chapter.get_mut(&ch_id).unwrap();
    chapter.scenes.retain(|s| s != &new_id);
    let at = chapter.scenes.iter().position(|s| s == scene_id).unwrap();
    chapter.scenes.insert(at + 1, new_id.clone());
    structure.save(&paths.structure_toml())?;

    // 脉络 scenes 引用同步（best-effort）
    if let Some(index) = load_chapters_file(paths).ok().and_then(|f| {
        f.chapters
            .iter()
            .position(|c| c.scenes.iter().any(|s| s == scene_id))
            .map(|i| i + 1)
    }) {
        let _ = append_chapter_outline_scene(paths, index, &new_id);
    }
    Ok(new_id)
}

/// 合并场景：secondary 的片段按序追加到 primary 末尾，secondary 移除
/// （片段文件不动）。两场景须同章。
pub fn merge_scenes(
    paths: &ProjectPaths,
    primary_id: &str,
    secondary_id: &str,
) -> Result<(), StudioError> {
    if primary_id == secondary_id {
        return Err(StudioError::Config("两个场景不能相同".to_string()));
    }
    let mut structure = load_structure(paths)?;
    let (ch_id, sec_pos) = structure
        .chapter
        .iter()
        .find_map(|(id, ch)| {
            ch.scenes
                .iter()
                .position(|s| s == secondary_id)
                .map(|p| (id.clone(), p))
        })
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{secondary_id}' 不存在")))?;
    let has_primary = structure
        .chapter
        .get(&ch_id)
        .is_some_and(|ch| ch.scenes.iter().any(|s| s == primary_id));
    if !has_primary {
        return Err(StudioError::Config(format!(
            "场景 '{primary_id}' 与 '{secondary_id}' 不在同一章节，不能合并"
        )));
    }

    let moved: Vec<String> = structure
        .scene
        .remove(secondary_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{secondary_id}' 不存在")))?
        .fragments;
    structure
        .scene
        .get_mut(primary_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{primary_id}' 不存在")))?
        .fragments
        .extend(moved);
    let chapter = structure.chapter.get_mut(&ch_id).unwrap();
    chapter.scenes.remove(sec_pos);
    structure.save(&paths.structure_toml())?;

    // 脉络 scenes 引用收拢到 primary（best-effort）
    if let Ok(mut file) = load_chapters_file(paths) {
        let mut changed = false;
        for entry in &mut file.chapters {
            let before = entry.scenes.len();
            entry.scenes.retain(|s| s != secondary_id);
            if !entry.scenes.iter().any(|s| s == primary_id) && before != entry.scenes.len() {
                entry.scenes.push(primary_id.to_string());
            }
            changed |= before != entry.scenes.len();
        }
        if changed {
            let _ = save_chapters_file(paths, &file);
        }
    }
    Ok(())
}

/// 删除场景（硬级联）
///
/// 从所属 chapter.scenes 移除 + 删除 scene 条目。
/// 级联删除其下所有 fragment 文件。
///
/// 顺序：**先快照 → 再落盘 structure → 最后删正文文件**。反序（旧实现
/// 先删文件再写 structure）在写盘失败时留下"structure 仍引用着已不存在
/// 的片段"的半损坏状态，而正文已经没了；而 scene / chapter 级联删除此前
/// **完全不快照**（单片段删除 `delete_fragment` 是快照的），一次误删就
/// 是永久损失。
pub fn delete_scene(paths: &ProjectPaths, scene_id: &str) -> Result<Vec<String>, StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    // 确认 scene 存在
    if !structure.scene.contains_key(scene_id) {
        return Err(StudioError::NotFound(format!("场景 '{scene_id}' 不存在")));
    }

    // 从所属 chapter.scenes 移除
    for chapter in structure.chapter.values_mut() {
        chapter.scenes.retain(|s| s != scene_id);
    }

    let doomed = detach_scene_fragments(paths, &mut structure, scene_id);

    structure.save(&structure_path)?;
    remove_fragment_files(paths, &doomed);

    // 被删对象（场景 + 片段）上若有线索叙事锚点，就地清除防悬空
    let mut removed_ids = vec![scene_id.to_string()];
    removed_ids.extend(doomed);
    Ok(clear_thread_anchor_refs(paths, &removed_ids))
}

/// 从 structure 摘掉 scene 条目，返回其下片段 ID。
///
/// 摘条目之前对每个片段调 [`crate::history::force_snapshot`]——级联删除是
/// 不可逆的物理删除，版本历史是唯一的找回途径；这里用 force（不受节流与
/// 间隔限制），因为删掉之后没有第二次机会。
fn detach_scene_fragments(
    paths: &ProjectPaths,
    structure: &mut StructureFile,
    scene_id: &str,
) -> Vec<String> {
    let Some(scene) = structure.scene.remove(scene_id) else {
        return Vec::new();
    };
    for frag_id in &scene.fragments {
        crate::history::force_snapshot(paths, frag_id);
    }
    scene.fragments
}

/// 删除片段正文文件（级联删除的第二步）。
///
/// 失败不再静默吞掉（旧实现 `.ok()`）：文件删不掉时结构已经摘了引用，
/// 磁盘上会留下"字数统计算它、阅读序看不到它"的孤儿片段，必须在日志里
/// 留痕，否则这类不一致无从排查。
fn remove_fragment_files(paths: &ProjectPaths, fragment_ids: &[String]) {
    let frag_dir = paths.fragments_dir();
    for frag_id in fragment_ids {
        let frag_path = frag_dir.join(format!("{frag_id}.md"));
        if let Err(e) = std::fs::remove_file(&frag_path) {
            // 文件本就不存在不算异常（可能从未落盘或已被清理）
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "[delete] 片段文件删除失败（结构已摘除引用，磁盘可能残留孤儿文件）：\
                     {} → {e}",
                    frag_path.display()
                );
            }
        }
    }
}

// ============================================================================
// Fragment 变更
// ============================================================================

/// 创建新片段
///
/// 生成 f_XXXX ID，写入 fragments/<id>.md（含 frontmatter），
/// 并追加到 scene.fragments 数组。
/// 返回新片段 ID。
pub fn create_fragment(
    paths: &ProjectPaths,
    scene_id: &str,
    text: &str,
) -> Result<String, StudioError> {
    let fragments_dir = paths.fragments_dir();
    std::fs::create_dir_all(&fragments_dir)?;

    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let scene = structure
        .scene
        .get_mut(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;

    let new_id = next_fragment_id(paths);
    let frag_path = fragments_dir.join(format!("{new_id}.md"));

    let file_content = render_fragment_file(&new_id, text);
    crate::journal::write_verified(paths.root(), "fragment_create", &frag_path, &file_content)?;
    crate::stats::record_change(paths.root(), None, text, crate::stats::WriteSource::Manual);

    if !scene.fragments.contains(&new_id) {
        scene.fragments.push(new_id.clone());
        structure.save(&structure_path)?;
    }

    Ok(new_id)
}

/// 覆盖片段正文（保留 frontmatter）
///
/// 如果 fragment_id 不存在则创建新文件（但不更新 structure.toml，
/// 因为新创建的片段应该通过 create_fragment 关联到 scene）。
///
/// 记为手写来源（编辑器保存路径）；Agent 工具走
/// [`write_fragment_text_source`] 并声明 AI 来源。
pub fn write_fragment_text(
    paths: &ProjectPaths,
    fragment_id: &str,
    text: &str,
) -> Result<(), StudioError> {
    write_fragment_text_source(paths, fragment_id, text, crate::stats::WriteSource::Manual)?;
    Ok(())
}

/// 覆盖片段正文（带字数来源）— 节流版本快照 + 回读校验落盘 + 码字记账
pub fn write_fragment_text_source(
    paths: &ProjectPaths,
    fragment_id: &str,
    text: &str,
    source: crate::stats::WriteSource,
) -> Result<bool, StudioError> {
    let frag_path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| StudioError::Config(format!("无效的 fragment ID: {fragment_id}")))?;

    let old = if frag_path.exists() {
        Some(std::fs::read_to_string(&frag_path)?)
    } else {
        None
    };
    let content = match &old {
        Some(old) => preserve_frontmatter(fragment_id, old, text),
        None => render_fragment_file(fragment_id, text),
    };
    commit_fragment(
        paths,
        fragment_id,
        &frag_path,
        old.as_deref(),
        &content,
        text,
        source,
    )
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum FragmentWrite {
    Saved { text: String },
    Conflict { disk: Option<String> },
}

/// 桌面编辑器专用。调用方从重读前到提交后持有项目写闸；不遵守锁的
/// 外部编辑器仍可能在比较后、原子替换前写入，文件系统没有跨程序 CAS。
pub fn write_fragment_text_checked(
    paths: &ProjectPaths,
    fragment_id: &str,
    text: &str,
    expected: &str,
) -> Result<FragmentWrite, StudioError> {
    let path = paths
        .file_for_id(fragment_id)
        .filter(|p| p.parent() == Some(paths.fragments_dir().as_path()))
        .ok_or_else(|| StudioError::Config(format!("无效的片段 ID: {fragment_id}")))?;
    let old = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FragmentWrite::Conflict { disk: None });
        }
        Err(e) => return Err(e.into()),
    };
    let parse = |s: &str| {
        FragmentFile::parse_with_filename_check(s, fragment_id)
            .map_err(|e| StudioError::Config(format!("片段 {fragment_id} 解析失败: {e}")))
    };
    let disk = parse(&old)?.text;
    if disk != expected {
        return Ok(FragmentWrite::Conflict { disk: Some(disk) });
    }

    // 与 get_scene 的解析口径一致（例如写入会补末尾换行）。从即将提交的
    // 内容生成下一版基线，不能把提交后外部程序的另一版误当自己的回执。
    let content = preserve_frontmatter(fragment_id, &old, text);
    let saved = parse(&content)?.text;
    commit_fragment(
        paths,
        fragment_id,
        &path,
        Some(&old),
        &content,
        text,
        crate::stats::WriteSource::Manual,
    )?;
    Ok(FragmentWrite::Saved { text: saved })
}

/// 冲突决策结果。`body` 为最终正文；None 表示用户接受删除、片段已不在。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum FragmentResolve {
    Resolved { body: Option<String> },
    Conflict { disk: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    /// 用本地草稿覆盖磁盘
    KeepLocal,
    /// 放弃本地稿，磁盘为准（磁盘已删则接受删除）
    TakeDisk,
    /// 用用户编辑后的合并稿覆盖磁盘
    Merge,
}

/// 桌面冲突对话框的提交口（调用方持写闸）。
///
/// `expected_disk` 是用户看到并据以决策的磁盘正文（None = 已删除）。写闸内
/// 再次读盘比较，不一致则返回 [`FragmentResolve::Conflict`]，由前端带着合并稿
/// 重回冲突。决策一旦成立，落盘或舍弃之前先把本地稿与磁盘稿各自强制留进
/// 版本历史（不受节流与同毫秒覆盖影响）；磁盘缺失时记下删除事实。任一留底
/// 失败即中止，磁盘分毫不动。采用磁盘不写正文、不记账。
///
/// 两个归属相关的失败同样以 `Err` 返回、不报 `Resolved`：接受删除时删除归属
/// 记录（tombstone）写不进去，阅读序引用原样保留；保留本地/合并时原场景
/// 已不在、挂不回阅读序，正文已写出但错误里给出文件位置，桌面据此不清稿。
pub fn resolve_fragment_conflict(
    paths: &ProjectPaths,
    fragment_id: &str,
    scene_id: Option<&str>,
    choice: ConflictChoice,
    text: &str,
    expected_disk: Option<&str>,
) -> Result<FragmentResolve, StudioError> {
    resolve_fragment_conflict_with_original(
        paths,
        fragment_id,
        scene_id,
        choice,
        text,
        expected_disk,
        None,
    )
}

/// 手动合并时 `original_local` 是合并前未落盘的本地稿，`text` 是待提交的结果。
/// 旧调用没有单独的原稿时仍按原约定留存 `text`。
pub fn resolve_fragment_conflict_with_original(
    paths: &ProjectPaths,
    fragment_id: &str,
    scene_id: Option<&str>,
    choice: ConflictChoice,
    text: &str,
    expected_disk: Option<&str>,
    original_local: Option<&str>,
) -> Result<FragmentResolve, StudioError> {
    let path = fragment_path(paths, fragment_id)?;
    let disk = match std::fs::read_to_string(&path) {
        Ok(content) => {
            let parsed = parse_fragment(fragment_id, &content)?;
            Some((content, parsed.text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let disk_body = disk.as_ref().map(|(_, body)| body.as_str());
    if disk_body != expected_disk {
        return Ok(FragmentResolve::Conflict {
            disk: disk_body.map(str::to_string),
        });
    }

    // 两稿都留底：先磁盘（正在被替换的那份），再本地草稿。
    if let Some((content, _)) = &disk {
        crate::history::snapshot_content(paths, fragment_id, content)?;
    } else {
        // 磁盘缺失：记下删除事实（归属 tombstone），恢复时据此挂回原场景
        crate::history::note_deleted(paths, fragment_id, scene_id);
    }
    if let Some(local) = original_local {
        // 作者原稿不经过生成正文的清洗，保留 Markdown 缩进及形似 YAML 的段落。
        let mut original = FragmentFile::new(fragment_id, local).to_markdown();
        if !original.ends_with('\n') {
            original.push('\n');
        }
        crate::history::snapshot_content(paths, fragment_id, &original)?;
    }
    // 旧调用仍留存 text。合并受阻后改选其他操作时，当前草稿也要留底。
    if original_local.is_none() || (choice != ConflictChoice::Merge && original_local != Some(text))
    {
        let draft = render_fragment_file(fragment_id, text);
        crate::history::snapshot_content(paths, fragment_id, &draft)?;
    }

    match choice {
        ConflictChoice::TakeDisk => {
            if disk.is_none() {
                // 摘除引用依赖归属记录（恢复时据此挂回）：记录必须先持久化成功
                ensure_deletion_ownership(paths, fragment_id)?;
                detach_from_structure(paths, fragment_id)?;
                journal::record(paths.root(), "conflict_accept_delete", &path, 0, true, None);
            }

            return Ok(FragmentResolve::Resolved {
                body: disk_body.map(str::to_string),
            });
        }
        ConflictChoice::KeepLocal | ConflictChoice::Merge => {}
    }

    let content = match &disk {
        Some((old, _)) => preserve_frontmatter(fragment_id, old, text),
        None => render_fragment_file(fragment_id, text),
    };
    let saved = parse_fragment(fragment_id, &content)?.text;
    commit_fragment(
        paths,
        fragment_id,
        &path,
        disk.as_ref()
            .map(|(c, _)| crate::fragment::fragment_body(c)),
        &content,
        text,
        crate::stats::WriteSource::Manual,
    )?;
    match crate::history::ensure_structure_registration(paths, fragment_id) {
        crate::history::ReattachStatus::AlreadyRegistered
        | crate::history::ReattachStatus::Reattached { .. } => {}
        // 正文已落盘但不在任何场景的阅读序里：不能报成「已解决」让桌面清稿
        crate::history::ReattachStatus::Orphaned { reason } => {
            let scene = scene_id
                .map(|s| format!("，原场景 {s}"))
                .unwrap_or_default();
            journal::record(
                paths.root(),
                "conflict_orphan",
                &path,
                0,
                false,
                Some(&reason),
            );
            return Err(StudioError::Io(format!(
                "正文已写入 {}，但无法挂回阅读序（{reason}）{scene}：\
                 片段目前不在任何场景里，本地草稿未清除，请另存或手工迁回场景",
                path.display()
            )));
        }
    }

    Ok(FragmentResolve::Resolved { body: Some(saved) })
}

/// 接受删除前的归属保障：[`detach_from_structure`] 摘掉阅读序引用后，恢复
/// 只能凭 `deleted.toml` 挂回原位，所以记录必须先可读。
///
/// 已有可读记录（应用内删除留下的，带准确位置）不动；没有就按 structure.toml
/// 里的实际位置写一份再回读核对。阅读序里本就没有引用时无可摘除，直接放行；
/// 写不进去（目录被占、权限等）即中止，引用保留。
fn ensure_deletion_ownership(paths: &ProjectPaths, fragment_id: &str) -> Result<(), StudioError> {
    let tombstone = paths
        .root()
        .join(".novelstudio")
        .join("history")
        .join(fragment_id)
        .join("deleted.toml");
    if read_tombstone(&tombstone).is_some() {
        return Ok(());
    }
    let structure_path = paths.structure_toml();
    if !structure_path.exists() {
        return Ok(());
    }
    let structure = load_structure(paths)?;
    let Some((scene_id, pos)) = structure.scene.iter().find_map(|(scene_id, scene)| {
        scene
            .fragments
            .iter()
            .position(|f| f == fragment_id)
            .map(|pos| (scene_id, pos))
    }) else {
        return Ok(());
    };
    crate::history::write_tombstone(paths, fragment_id, scene_id, pos);
    if read_tombstone(&tombstone).is_none() {
        return Err(StudioError::Io(format!(
            "无法写入删除归属记录 {}，已保留阅读序引用、未接受删除",
            tombstone.display()
        )));
    }
    Ok(())
}

/// 回读归属记录（与 history 的 `deleted.toml` 格式一致：`scene = "…"` / `position = N`）
fn read_tombstone(path: &Path) -> Option<(String, usize)> {
    let content = std::fs::read_to_string(path).ok()?;
    let mut scene = None;
    let mut position = None;
    for line in content.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "scene" => scene = Some(value.to_string()),
            "position" => position = value.parse().ok(),
            _ => {}
        }
    }
    Some((scene?, position?))
}

fn fragment_path(paths: &ProjectPaths, fragment_id: &str) -> Result<PathBuf, StudioError> {
    paths
        .file_for_id(fragment_id)
        .filter(|p| p.parent() == Some(paths.fragments_dir().as_path()))
        .ok_or_else(|| StudioError::Config(format!("无效的片段 ID: {fragment_id}")))
}

fn parse_fragment(fragment_id: &str, content: &str) -> Result<FragmentFile, StudioError> {
    FragmentFile::parse_with_filename_check(content, fragment_id)
        .map_err(|e| StudioError::Config(format!("片段 {fragment_id} 解析失败: {e}")))
}

/// 片段文件已不在而 structure.toml 仍引用时摘掉引用，避免悬空引用
fn detach_from_structure(paths: &ProjectPaths, fragment_id: &str) -> Result<(), StudioError> {
    let structure_path = paths.structure_toml();
    if !structure_path.exists() {
        return Ok(());
    }
    let mut structure = load_structure(paths)?;
    let mut changed = false;
    for scene in structure.scene.values_mut() {
        if let Some(pos) = scene.fragments.iter().position(|f| f == fragment_id) {
            scene.fragments.remove(pos);
            changed = true;
        }
    }
    if changed {
        structure.save(&structure_path)?;
    }
    Ok(())
}

fn commit_fragment(
    paths: &ProjectPaths,
    fragment_id: &str,
    path: &Path,
    old: Option<&str>,
    content: &str,
    text: &str,
    source: crate::stats::WriteSource,
) -> Result<bool, StudioError> {
    let stored = old.is_some() && crate::history::maybe_snapshot(paths, fragment_id);
    crate::journal::write_verified(paths.root(), "fragment_write", path, content)?;
    crate::stats::record_change(
        paths.root(),
        old.map(crate::fragment::fragment_body),
        text,
        source,
    );
    Ok(stored)
}

/// 渲染 frontmatter（id + anchors）+ 正文。
///
/// anchors 为空时与 [`render_fragment_file`] 输出一致。
fn render_fragment_file_anchored(
    fragment_id: &str,
    text: &str,
    anchors: &[story_ir::EntityAnchor],
) -> String {
    if anchors.is_empty() {
        return render_fragment_file(fragment_id, text);
    }
    let mut content = format!("---\nid: {fragment_id}\nanchors:\n");
    for anchor in anchors {
        let role = match anchor.role {
            story_ir::AnchorRole::Appears => "appears",
            story_ir::AnchorRole::Mentioned => "mentioned",
            story_ir::AnchorRole::Referenced => "referenced",
        };
        content.push_str(&format!(
            "  - entity: {}\n    role: {role}\n",
            anchor.entity
        ));
    }
    content.push_str("---\n\n");
    // 剥离模型复读的 YAML 块（anchored 渲染曾遗漏此步，导致流水线片段
    // 出现双层 frontmatter，第二层被解析器当正文）
    content.push_str(crate::fragment::strip_leading_frontmatter(text));
    if !content.ends_with('\n') {
        content.push('\n');
    }
    content
}

/// 创建新片段（带 anchors frontmatter）。
///
/// 逐章生文流水线用：AI 输出的 EntityAnchor 随正文一起落盘。
pub fn create_fragment_anchored(
    paths: &ProjectPaths,
    scene_id: &str,
    text: &str,
    anchors: &[story_ir::EntityAnchor],
) -> Result<String, StudioError> {
    create_fragment_anchored_source(
        paths,
        scene_id,
        text,
        anchors,
        crate::stats::WriteSource::Ai,
    )
}

/// 创建新片段（带 anchors frontmatter + 字数来源）。
///
/// 逐章生文流水线 / AI 续写走 AI 来源；编辑器插入空片段走手写来源。
pub fn create_fragment_anchored_source(
    paths: &ProjectPaths,
    scene_id: &str,
    text: &str,
    anchors: &[story_ir::EntityAnchor],
    source: crate::stats::WriteSource,
) -> Result<String, StudioError> {
    let fragments_dir = paths.fragments_dir();
    std::fs::create_dir_all(&fragments_dir)?;

    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;

    let scene = structure
        .scene
        .get_mut(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;

    let new_id = next_fragment_id(paths);
    let frag_path = fragments_dir.join(format!("{new_id}.md"));

    let file_content = render_fragment_file_anchored(&new_id, text, anchors);
    crate::journal::write_verified(paths.root(), "fragment_create", &frag_path, &file_content)?;
    crate::stats::record_change(paths.root(), None, text, source);

    if !scene.fragments.contains(&new_id) {
        scene.fragments.push(new_id.clone());
        structure.save(&structure_path)?;
    }

    Ok(new_id)
}

/// 覆盖片段正文并整体替换 anchors frontmatter。
///
/// 重写场景用：frontmatter 重新渲染（id + anchors），正文整体替换。
/// 记为 AI 来源（流水线重写 / Agent 整体覆写）。
pub fn write_fragment_text_anchored(
    paths: &ProjectPaths,
    fragment_id: &str,
    text: &str,
    anchors: &[story_ir::EntityAnchor],
) -> Result<(), StudioError> {
    let frag_path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| StudioError::Config(format!("无效的 fragment ID: {fragment_id}")))?;

    let old_body = if frag_path.exists() {
        let old = std::fs::read_to_string(&frag_path)?;
        let body = crate::fragment::fragment_body(&old).to_string();
        crate::history::maybe_snapshot(paths, fragment_id);
        Some(body)
    } else {
        None
    };

    let file_content = render_fragment_file_anchored(fragment_id, text, anchors);
    crate::journal::write_verified(paths.root(), "fragment_write", &frag_path, &file_content)?;
    crate::stats::record_change(
        paths.root(),
        old_body.as_deref(),
        text,
        crate::stats::WriteSource::Ai,
    );
    Ok(())
}

/// 向已有片段追加内容（保留 frontmatter）。
///
/// Agent 工具用 → AI 来源。
pub fn append_fragment_text(
    paths: &ProjectPaths,
    fragment_id: &str,
    text: &str,
) -> Result<bool, StudioError> {
    let frag_path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| StudioError::Config(format!("无效的 fragment ID: {fragment_id}")))?;

    if !frag_path.exists() {
        return Err(StudioError::NotFound(format!(
            "片段 '{fragment_id}' 不存在"
        )));
    }

    let old = std::fs::read_to_string(&frag_path)?;
    let stored = crate::history::maybe_snapshot(paths, fragment_id);
    // 追加的文本同样要剥掉模型复读的 YAML 块
    let text = crate::fragment::strip_leading_frontmatter(text);
    let new_content = if let Some(rest) = old.strip_prefix("---") {
        if let Some(end) = rest.find("---") {
            let frontmatter_end = 3 + end + 3;
            let frontmatter = &old[..frontmatter_end];
            let body = old[frontmatter_end..].trim_end();
            format!("{frontmatter}\n\n{body}\n\n{text}\n")
        } else {
            format!("{old}\n\n{text}\n")
        }
    } else {
        format!("{old}\n\n{text}\n")
    };

    crate::journal::write_verified(paths.root(), "fragment_write", &frag_path, &new_content)?;
    crate::stats::record_change(
        paths.root(),
        Some(crate::fragment::fragment_body(&old)),
        crate::fragment::fragment_body(&new_content),
        crate::stats::WriteSource::Ai,
    );
    Ok(stored)
}

/// 为片段添加显式锚点（写入 frontmatter anchors 列表）。
///
/// role：appears（出场）/ mentioned（提及）/ referenced（指代）。
/// 已有相同实体的锚点时更新 role，不重复添加。
pub fn set_fragment_anchor(
    paths: &ProjectPaths,
    fragment_id: &str,
    entity_id: &str,
    role: &str,
) -> Result<(), StudioError> {
    set_fragment_anchors(
        paths,
        fragment_id,
        &[(entity_id.to_string(), role.to_string())],
    )
    .map(|_| ())
}

/// 批量为片段设置显式锚点：一次读盘、合并全部、一次写盘。
///
/// anchors 为 (entity_id, role) 对；同一实体重复出现时后者覆盖 role。
/// 任一实体 ID / role 非法即整体报错，不部分落盘。返回写入的锚点总数。
pub fn set_fragment_anchors(
    paths: &ProjectPaths,
    fragment_id: &str,
    anchors: &[(String, String)],
) -> Result<usize, StudioError> {
    if anchors.is_empty() {
        return Err(StudioError::Config("锚点列表不能为空".to_string()));
    }

    let (frontmatter, body, mut merged) = read_fragment_with_anchors(paths, fragment_id)?;
    let _ = frontmatter;
    for (entity_id, role) in anchors {
        let role = match role.as_str() {
            "appears" => story_ir::AnchorRole::Appears,
            "mentioned" => story_ir::AnchorRole::Mentioned,
            "referenced" => story_ir::AnchorRole::Referenced,
            other => {
                return Err(StudioError::Config(format!(
                    "锚点角色 '{other}' 无效，应为 appears / mentioned / referenced"
                )))
            }
        };
        let entity = story_ir::StableId::new(entity_id)
            .map_err(|_| StudioError::Config(format!("无效的实体 ID: {entity_id}")))?;
        match merged.iter_mut().find(|a| a.entity == entity) {
            Some(a) => a.role = role,
            None => merged.push(story_ir::EntityAnchor { entity, role }),
        }
    }
    let count = merged.len();
    let content = render_fragment_file_anchored(fragment_id, &body, &merged);
    crate::journal::write_verified(
        paths.root(),
        "anchor_update",
        &paths.fragments_dir().join(format!("{fragment_id}.md")),
        &content,
    )?;
    Ok(count)
}

/// 整体替换片段的显式锚点列表（理解锚定用：LLM 判定结果为权威集）。
///
/// anchors 为 (entity_id, role) 对；role 非法值按 appears 处理。
/// 返回写入的锚点数。
pub fn replace_fragment_anchors(
    paths: &ProjectPaths,
    fragment_id: &str,
    anchors: &[(String, String)],
) -> Result<usize, StudioError> {
    let (_frontmatter, body, _old) = read_fragment_with_anchors(paths, fragment_id)?;
    let mut parsed = Vec::with_capacity(anchors.len());
    for (entity_id, role) in anchors {
        let entity = story_ir::StableId::new(entity_id)
            .map_err(|_| StudioError::Config(format!("无效的实体 ID: {entity_id}")))?;
        let r = match role.as_str() {
            "mentioned" => story_ir::AnchorRole::Mentioned,
            "referenced" => story_ir::AnchorRole::Referenced,
            _ => story_ir::AnchorRole::Appears,
        };
        if !parsed
            .iter()
            .any(|a: &story_ir::EntityAnchor| a.entity == entity)
        {
            parsed.push(story_ir::EntityAnchor { entity, role: r });
        }
    }
    let count = parsed.len();
    let content = render_fragment_file_anchored(fragment_id, &body, &parsed);
    crate::journal::write_verified(
        paths.root(),
        "anchor_update",
        &paths.fragments_dir().join(format!("{fragment_id}.md")),
        &content,
    )?;
    Ok(count)
}

/// 移除片段上指定实体的显式锚点。
pub fn remove_fragment_anchor(
    paths: &ProjectPaths,
    fragment_id: &str,
    entity_id: &str,
) -> Result<(), StudioError> {
    let (_frontmatter, body, mut anchors) = read_fragment_with_anchors(paths, fragment_id)?;
    let entity = story_ir::StableId::new(entity_id)
        .map_err(|_| StudioError::Config(format!("无效的实体 ID: {entity_id}")))?;
    let before = anchors.len();
    anchors.retain(|a| a.entity != entity);
    if anchors.len() == before {
        return Err(StudioError::NotFound(format!(
            "片段 '{fragment_id}' 上没有实体 '{entity_id}' 的锚点"
        )));
    }
    let content = render_fragment_file_anchored(fragment_id, &body, &anchors);
    crate::journal::write_verified(
        paths.root(),
        "anchor_update",
        &paths.fragments_dir().join(format!("{fragment_id}.md")),
        &content,
    )?;
    Ok(())
}

// ============================================================================
// 未锚定指代处置（anchoring.toml 台账）
// ============================================================================

/// 同步某片段的未锚定指代台账。
///
/// - 本次上报的指代：新 quote 插入 pending；已有记录仅刷新 hint（保留处置状态）；
/// - 台账中该片段的 quote 已不在正文里的记录删除（改稿自动清理）；
/// - 台账清空时删除 anchoring.toml，不留空文件。
///
/// 返回该片段当前仍为 pending 的 (quote, hint) 列表——回执只展示这些，
/// 已处置（ignored/resolved）的不再重复提示。
pub fn sync_unresolved_refs(
    paths: &ProjectPaths,
    fragment_id: &str,
    body: &str,
    unresolved: &[(String, String)],
) -> Result<Vec<(String, String)>, StudioError> {
    let mut file = AnchoringFile::load_or_default(&paths.anchoring_toml())?;
    let mut changed = false;

    // 清理：正文已不含该 quote 的记录
    let before = file.refs.len();
    file.refs
        .retain(|r| r.fragment_id != fragment_id || body.contains(&r.quote));
    if file.refs.len() != before {
        changed = true;
    }

    // upsert：本次 LLM 上报的未锚定指代
    for (quote, hint) in unresolved {
        if quote.is_empty() || !body.contains(quote.as_str()) {
            continue;
        }
        match file
            .refs
            .iter_mut()
            .find(|r| r.fragment_id == fragment_id && r.quote == *quote)
        {
            Some(r) => {
                if r.hint != *hint {
                    r.hint = hint.clone();
                    changed = true;
                }
            }
            None => {
                file.refs.push(UnresolvedRefDef {
                    fragment_id: fragment_id.to_string(),
                    quote: quote.clone(),
                    hint: hint.clone(),
                    status: "pending".to_string(),
                    target: None,
                });
                changed = true;
            }
        }
    }

    if changed {
        if file.refs.is_empty() {
            let _ = std::fs::remove_file(paths.anchoring_toml());
        } else {
            file.save(&paths.anchoring_toml())?;
        }
    }

    Ok(file
        .refs
        .iter()
        .filter(|r| r.fragment_id == fragment_id && r.is_pending())
        .map(|r| (r.quote.clone(), r.hint.clone()))
        .collect())
}

/// 读取全部未锚定指代记录（按片段 + quote 排序）。
pub fn load_unresolved_refs(paths: &ProjectPaths) -> Result<Vec<UnresolvedRefDef>, StudioError> {
    let file = AnchoringFile::load_or_default(&paths.anchoring_toml())?;
    let mut refs = file.refs;
    refs.sort_by(|a, b| {
        a.fragment_id
            .cmp(&b.fragment_id)
            .then_with(|| a.quote.cmp(&b.quote))
    });
    Ok(refs)
}

// ============================================================================
// 待审指代聚类（处置建议）
// ============================================================================

/// 聚类组的处置建议
#[derive(Debug, PartialEq)]
pub enum RefClusterSuggestion {
    /// hint 点名了名册内实体 → 建议 merge 归拢
    MergeInto { entity_id: String, name: String },
    /// 多条 hint 共同点名名册外线索（人名/组织名等）→ 建议建档后批量归拢。
    /// 线索可能并列多个（如「钱通」「四海商会」——同一覆盖集内互不包含的
    /// 候选都保留，按长度升序），由处置者自行判断用哪个建档案
    CreateNamed(Vec<String>),
    /// 仅对话/提及层面的龙套（锚定 hint 的「仅对话提及」标注，或旧台账
    /// hint 含「提及」）→ 建议忽略
    IgnoreMentioned,
    /// 同称呼跨片段重现，无身份线索 → 疑似同一对象
    SameQuote,
}

/// 一个聚类组：≥2 条待处置指代（fragment_id, quote）
#[derive(Debug)]
pub struct RefCluster {
    pub members: Vec<(String, String)>,
    pub suggestion: RefClusterSuggestion,
}

/// hint 样板词与跨人共现的泛称——出现即无区分度，不作为聚类线索。
/// 同组织不同角色的 hint 常共享职务词（长老/执事/使者），不排除会把
/// 两个不同的人错误并组。
const STOP_HINT_NGRAMS: &[&str] = &[
    "疑似",
    "新角色",
    "新人物",
    "角色",
    "人物",
    "指代",
    "名册",
    "外角色",
    "在场",
    "下属",
    "负责",
    "呈报",
    "汇报",
    "领命",
    "指向",
    "建议",
    "忽略",
    "对话",
    "提及",
    "出场",
    "言行",
    "长老",
    "首座",
    "执事",
    "使者",
    "大人",
    "掌柜",
    "弟子",
    "守卫",
    "杀手",
    "斥候",
    "死士",
    "道人",
    "老者",
    "女人",
    "男人",
    "身影",
    "强者",
    "之人",
];

/// 把待处置指代按「疑似同一对象」聚类（确定性线索，不调 LLM）。
///
/// 规则按信号强度依次消耗条目：
/// 1. hint 含「提及」（含锚定规则 5 的「仅对话提及」标注）→ 建议忽略组；
/// 2. hint 点名了名册内**角色**（display_name/alias 最长命中；组织/地点名
///    在 hint 里几乎总是隶属语境而非归拢目标，命中「新角色/新人物」等
///    字样时同样跳过——那是「某已知势力的新人物」，不是指代目标本身）
///    → 建议归拢组；
/// 3. 多条 hint 共享同一名册外 2-4 字线索（排除样板词与已知实体名）→
///    建议建档组（同一覆盖集的并列线索全保留）；
/// 4. 同称呼（或互为包含的称呼）跨片段重现 → 疑似同一对象组。
///
/// 只输出 ≥2 条的组（单条留在平铺清单即可）；组按成员数降序。
pub fn cluster_pending_refs(
    paths: &ProjectPaths,
    pending: &[&UnresolvedRefDef],
) -> Vec<RefCluster> {
    if pending.len() < 2 {
        return Vec::new();
    }
    let known_all = known_entity_names(paths, false);
    let known_chars = known_entity_names(paths, true);
    let mut assigned = vec![false; pending.len()];
    let mut clusters: Vec<RefCluster> = Vec::new();

    // —— 规则 1：仅对话/提及龙套 → 建议忽略 ——
    let mut members = Vec::new();
    for (i, r) in pending.iter().enumerate() {
        if r.hint.contains("提及") {
            members.push((r.fragment_id.clone(), r.quote.clone()));
            assigned[i] = true;
        }
    }
    if members.len() >= 2 {
        clusters.push(RefCluster {
            members,
            suggestion: RefClusterSuggestion::IgnoreMentioned,
        });
    } else if !members.is_empty() {
        // 只有一条提及类 → 回滚，留给后续规则/平铺
        for (i, r) in pending.iter().enumerate() {
            if r.hint.contains("提及") {
                assigned[i] = false;
            }
        }
    }

    // —— 规则 2：hint 点名名册内角色 → 建议归拢 ——
    for (i, r) in pending.iter().enumerate() {
        if assigned[i] {
            continue;
        }
        let suggests_new = ["新角色", "新人物", "新组织", "新地点", "新势力"]
            .iter()
            .any(|k| r.hint.contains(k));
        if suggests_new {
            continue;
        }
        if let Some((id, name)) = longest_known_name_in(&known_chars, &r.hint) {
            let entry = (r.fragment_id.clone(), r.quote.clone());
            assigned[i] = true;
            match clusters.iter_mut().find(|c| {
                matches!(&c.suggestion,
                        RefClusterSuggestion::MergeInto { entity_id, .. } if *entity_id == id)
            }) {
                Some(c) => c.members.push(entry),
                None => clusters.push(RefCluster {
                    members: vec![entry],
                    suggestion: RefClusterSuggestion::MergeInto {
                        entity_id: id,
                        name,
                    },
                }),
            }
        }
    }

    // —— 规则 3：共享名册外线索（2-4 字 CJK n-gram）→ 建议建档 ——
    // 候选 → 覆盖的未分组条目集合；按覆盖集去重并列线索，集合大者优先。
    // 提取前先剥掉样板词（以非 CJK 字符回填切断跨界 n-gram，防止
    // 「疑似新角色」跨界切出「似新角」这类垃圾候选）
    let mut coverage: Vec<(String, std::collections::BTreeSet<usize>)> = Vec::new();
    for (i, r) in pending.iter().enumerate() {
        if assigned[i] {
            continue;
        }
        for cand in cjk_ngrams(&strip_stopwords(&r.hint), 2, 4) {
            // 与已知实体名互为包含的片段（组织名/部门名）无区分度，排除
            if known_all
                .iter()
                .any(|(_, n)| cand.contains(n.as_str()) || n.contains(&cand))
            {
                continue;
            }
            match coverage.iter_mut().find(|(c, _)| *c == cand) {
                Some((_, set)) => {
                    set.insert(i);
                }
                None => coverage.push((
                    cand,
                    std::iter::once(i).collect::<std::collections::BTreeSet<usize>>(),
                )),
            }
        }
    }
    // 按覆盖大小降序处理；同一覆盖集收集全部候选作为并列线索
    let mut coverage_sets: Vec<(std::collections::BTreeSet<usize>, Vec<String>)> = Vec::new();
    for (cand, set) in coverage {
        if set.len() < 2 {
            continue;
        }
        match coverage_sets.iter_mut().find(|(s, _)| *s == set) {
            Some((_, cands)) => cands.push(cand),
            None => coverage_sets.push((set, vec![cand])),
        }
    }
    coverage_sets.sort_by_key(|(set, _)| std::cmp::Reverse(set.len()));
    for (set, mut cands) in coverage_sets {
        let free: std::collections::BTreeSet<usize> =
            set.iter().copied().filter(|i| !assigned[*i]).collect();
        if free.len() < 2 {
            continue;
        }
        // 并列线索内互为包含的只留长者（「王玄通」吸收「玄通」），展示取前 3
        cands.sort_by_key(|c| std::cmp::Reverse(c.chars().count()));
        let mut kept: Vec<String> = Vec::new();
        for c in &cands {
            if !kept.iter().any(|k| k.contains(c.as_str())) {
                kept.push(c.clone());
            }
        }
        kept.reverse(); // 展示按长度升序
        kept.truncate(3);
        let members = free
            .iter()
            .map(|i| (pending[*i].fragment_id.clone(), pending[*i].quote.clone()))
            .collect();
        for i in free {
            assigned[i] = true;
        }
        clusters.push(RefCluster {
            members,
            suggestion: RefClusterSuggestion::CreateNamed(kept),
        });
    }

    // —— 规则 4：同称呼（含互为包含）跨片段 → 疑似同一对象 ——
    let mut by_quote: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, r) in pending.iter().enumerate() {
        if assigned[i] {
            continue;
        }
        match by_quote.iter_mut().find(|(q, _)| *q == r.quote) {
            Some((_, v)) => v.push(i),
            None => by_quote.push((r.quote.clone(), vec![i])),
        }
    }
    // 包含合并：短称呼是长称呼子串的组并为一组（如「黑衣斥候」⊂长称呼）
    let mut merged: Vec<(String, Vec<usize>)> = Vec::new();
    for (q, idxs) in by_quote {
        let mut target: Option<usize> = None;
        for (j, (mq, _)) in merged.iter().enumerate() {
            if mq.contains(&q) || q.contains(mq.as_str()) {
                target = Some(j);
                break;
            }
        }
        match target {
            Some(j) => merged[j].1.extend(idxs),
            None => merged.push((q, idxs)),
        }
    }
    for (_, idxs) in merged {
        if idxs.len() < 2 {
            continue;
        }
        let members = idxs
            .iter()
            .map(|i| (pending[*i].fragment_id.clone(), pending[*i].quote.clone()))
            .collect();
        for i in idxs {
            assigned[i] = true;
        }
        clusters.push(RefCluster {
            members,
            suggestion: RefClusterSuggestion::SameQuote,
        });
    }

    clusters.sort_by_key(|c| std::cmp::Reverse(c.members.len()));
    clusters
}

/// 名册内实体名 → (entity_id, name)，长度 ≥2 才有区分度。
/// display_name 与别名都算。`characters_only` 为 true 时只收角色
/// （归拢目标判定用——组织/地点名出现在 hint 里通常是隶属语境）。
fn known_entity_names(paths: &ProjectPaths, characters_only: bool) -> Vec<(String, String)> {
    let dirs: Vec<std::path::PathBuf> = if characters_only {
        vec![paths.characters_dir()]
    } else {
        vec![
            paths.characters_dir(),
            paths.locations_dir(),
            paths.items_dir(),
            paths.organizations_dir(),
        ]
    };
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let fname = entry.file_name().to_string_lossy().to_string();
            if !fname.ends_with(".toml") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(entity) = story_project_format::EntityFile::from_toml_str(&content) else {
                continue;
            };
            let id = fname.trim_end_matches(".toml").to_string();
            for name in std::iter::once(entity.display_name.clone())
                .chain(entity.aliases.iter().cloned())
                .filter(|n| n.chars().count() >= 2)
            {
                out.push((id.clone(), name));
            }
        }
    }
    out
}

/// hint 中出现的最长已知实体名（最长命中避免别名/全名歧义）
fn longest_known_name_in(known: &[(String, String)], hint: &str) -> Option<(String, String)> {
    known
        .iter()
        .filter(|(_, n)| hint.contains(n.as_str()))
        .max_by_key(|(_, n)| n.chars().count())
        .cloned()
}

/// 从 hint 中剥掉全部样板词（以非 CJK 字符回填，切断跨界 n-gram），
/// 供聚类线索提取前清洗。
fn strip_stopwords(text: &str) -> String {
    let mut s = text.to_string();
    for st in STOP_HINT_NGRAMS {
        if s.contains(st) {
            s = s.replace(st, "·");
        }
    }
    s
}

/// 提取 CJK 连续段中 [min_len, max_len] 长度的全部子串
fn cjk_ngrams(text: &str, min_len: usize, max_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let is_cjk = |c: char| ('\u{4E00}'..='\u{9FFF}').contains(&c);
    let mut run: Vec<char> = Vec::new();
    let flush = |run: &mut Vec<char>, out: &mut Vec<String>| {
        for start in 0..run.len() {
            for len in min_len..=max_len {
                if start + len > run.len() {
                    break;
                }
                out.push(run[start..start + len].iter().collect());
            }
        }
        run.clear();
    };
    for c in text.chars() {
        if is_cjk(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// 对未锚定指代做处置。
///
/// action：
/// - `ignore`  — 忽略，后续锚定不再提示；
/// - `merge`   — 归拢到已有实体（target_entity_id 必填），并为片段补锚点；
/// - `create`  — 新建档案（name 必填；匿名指代可用占位名如「九一真凶」，
///   真名揭晓后用 merge_entities 合并），并为片段补锚点。角色可经
///   profile 一步带入性别/职业/外貌/背景/性格/习性，免去再 update_entity。
///
/// 返回给调用方的回执摘要。
// 单条便捷包装：与复数版参数一一对应，收成结构体会造成两套形态
#[allow(clippy::too_many_arguments)]
pub fn resolve_unresolved_ref(
    paths: &ProjectPaths,
    fragment_id: &str,
    quote: &str,
    action: &str,
    target_entity_id: Option<&str>,
    name: Option<&str>,
    kind: Option<&str>,
    profile: Option<&CharacterProfileInput>,
) -> Result<String, StudioError> {
    resolve_unresolved_refs(
        paths,
        &[(fragment_id.to_string(), quote.to_string())],
        action,
        target_entity_id,
        name,
        kind,
        profile,
    )
}

/// 批量处置未锚定指代：一次台账读写，action / target / name / kind 对每条生效。
///
/// refs 为 (fragment_id, quote) 列表。典型场景：同一实体的多个代称
/// （「摆的人」「写的人」…）一次归拢——create 只新建**一个**档案，
/// 全部指代与涉及的片段（每片段一次写盘）都归到它。
///
/// 单条时回执与「未找到即 Err」的行为和逐条调用完全一致；
/// 多条时未命中的条目记入回执继续处理其余，不整体失败。
pub fn resolve_unresolved_refs(
    paths: &ProjectPaths,
    refs: &[(String, String)],
    action: &str,
    target_entity_id: Option<&str>,
    name: Option<&str>,
    kind: Option<&str>,
    profile: Option<&CharacterProfileInput>,
) -> Result<String, StudioError> {
    if refs.is_empty() {
        return Err(StudioError::Config("refs 不能为空".to_string()));
    }
    let single = refs.len() == 1;
    let anchoring_path = paths.anchoring_toml();
    let mut file = AnchoringFile::load_or_default(&anchoring_path)?;

    // 定位每条记录：单条未找到直接 Err（兼容逐条行为），多条收集后继续
    let mut found: Vec<usize> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for (fragment_id, quote) in refs {
        match file.index_of(fragment_id, quote) {
            Some(i) => found.push(i),
            None => missing.push(format!("{fragment_id}「{quote}」")),
        }
    }
    if single && !missing.is_empty() {
        let (fragment_id, quote) = &refs[0];
        return Err(StudioError::NotFound(format!(
            "未找到指代记录：片段 {fragment_id} 的 \"{quote}\""
        )));
    }

    // 目标实体：merge 校验传入 ID；create 新建一个（全部指代共享）
    let mut profile_applied = false;
    let target: String = match action {
        "ignore" => String::new(),
        "merge" => {
            let target = target_entity_id.ok_or_else(|| {
                StudioError::Config("merge 处置需要 target_entity_id".to_string())
            })?;
            validate_entity_exists(paths, target)?;
            target.to_string()
        }
        "create" => {
            let name = name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| StudioError::Config("create 处置需要 name".to_string()))?;
            let kind = EntityKind::from_type_str(kind.unwrap_or("characters"))?;
            let id = create_entity(paths, kind, name)?;
            // 一步建档：档案字段直接带入（仅角色）
            if kind == EntityKind::Character {
                if let Some(p) = profile.filter(|p| !p.is_empty()) {
                    apply_character_profile(paths, &id, p)?;
                    profile_applied = true;
                }
            }
            id
        }
        other => {
            return Err(StudioError::Config(format!(
                "无效的处置动作 '{other}'，应为 ignore / merge / create"
            )))
        }
    };

    // 涉及的片段各补一次锚点（同片段多条指代不重复写盘）
    if !found.is_empty() && action != "ignore" {
        let mut anchored: Vec<String> = Vec::new();
        for i in &found {
            let fragment_id = file.refs[*i].fragment_id.clone();
            if anchored.contains(&fragment_id) {
                continue;
            }
            anchored.push(fragment_id.clone());
            set_fragment_anchor(paths, &fragment_id, &target, "referenced")?;
        }
    }

    for i in &found {
        if action == "ignore" {
            file.refs[*i].status = "ignored".into();
            file.refs[*i].target = None;
        } else {
            file.refs[*i].status = "resolved".into();
            file.refs[*i].target = Some(target.clone());
        }
    }

    file.save(&anchoring_path)?;

    if single {
        let (_, quote) = &refs[0];
        return Ok(match action {
            "ignore" => format!("已忽略 \"{quote}\"（后续锚定不再提示）"),
            "merge" => format!("\"{quote}\" 已归拢到 {target}"),
            _ => format!(
                "已为 \"{quote}\" 建档 {target}「{}」并补锚点{}",
                name.unwrap_or(""),
                if profile_applied {
                    "，档案字段已写入"
                } else {
                    ""
                }
            ),
        });
    }

    let mut out = match action {
        "ignore" => format!("已批量忽略 {} 条指代", found.len()),
        "merge" => format!("已批量归拢 {} 条指代到 {target}", found.len()),
        _ => format!(
            "已建档 {target}「{}」，{} 条指代全部归拢并补锚点{}",
            name.unwrap_or(""),
            found.len(),
            if profile_applied {
                "，档案字段已写入"
            } else {
                ""
            }
        ),
    };
    if !missing.is_empty() {
        out.push_str(&format!(
            "；未找到 {} 条（片段与 quote 需与台账完全一致）：{}",
            missing.len(),
            missing.join("、")
        ));
    }
    Ok(out)
}

/// 批量删除未锚定指代记录：从 anchoring.toml 硬移除。
///
/// 与 ignore 的区别：ignore 保留记录、后续锚定不再提示；delete 直接移除
/// 记录——正文仍包含该 quote 时，下次片段重锚定会作为全新 pending 再次
/// 出现（sync_unresolved_refs 的 upsert 语义）。对 resolved 记录仅清台账，
/// 不撤销已写入片段 frontmatter 的锚点。
///
/// refs 为 (fragment_id, quote) 列表；单条未找到直接 Err，多条未命中记入
/// 回执继续处理其余，与 resolve_unresolved_refs 的行为对齐。
pub fn delete_unresolved_refs(
    paths: &ProjectPaths,
    refs: &[(String, String)],
) -> Result<String, StudioError> {
    if refs.is_empty() {
        return Err(StudioError::Config("refs 不能为空".to_string()));
    }
    let single = refs.len() == 1;
    let anchoring_path = paths.anchoring_toml();
    let mut file = AnchoringFile::load_or_default(&anchoring_path)?;

    let mut missing: Vec<String> = Vec::new();
    for (fragment_id, quote) in refs {
        if file.index_of(fragment_id, quote).is_none() {
            missing.push(format!("{fragment_id}「{quote}」"));
        }
    }
    if single && !missing.is_empty() {
        let (fragment_id, quote) = &refs[0];
        return Err(StudioError::NotFound(format!(
            "未找到指代记录：片段 {fragment_id} 的 \"{quote}\""
        )));
    }

    let keys: Vec<(&str, &str)> = refs.iter().map(|(f, q)| (f.as_str(), q.as_str())).collect();
    let before = file.refs.len();
    file.refs
        .retain(|r| !keys.contains(&(r.fragment_id.as_str(), r.quote.as_str())));
    let removed = before - file.refs.len();

    if removed > 0 {
        if file.refs.is_empty() {
            let _ = std::fs::remove_file(&anchoring_path);
        } else {
            file.save(&anchoring_path)?;
        }
    }

    let mut out = if single {
        format!(
            "已删除指代 \"{}\"（正文仍在时下次锚定会重新出现）",
            refs[0].1
        )
    } else {
        format!("已删除 {removed} 条指代记录")
    };
    if !missing.is_empty() {
        out.push_str(&format!(
            "；未找到 {} 条（片段与 quote 需与台账完全一致）：{}",
            missing.len(),
            missing.join("、")
        ));
    }
    Ok(out)
}

/// 校验实体文件存在（按 ID 前缀路由）。
fn validate_entity_exists(paths: &ProjectPaths, entity_id: &str) -> Result<(), StudioError> {
    let path = paths
        .file_for_id(entity_id)
        .ok_or_else(|| StudioError::Config(format!("无效的实体 ID: {entity_id}")))?;
    if !path.exists() {
        return Err(StudioError::NotFound(format!("实体 '{entity_id}' 不存在")));
    }
    Ok(())
}

/// 读取片段文件，拆出（frontmatter 原文, 正文, 锚点列表）。
fn read_fragment_with_anchors(
    paths: &ProjectPaths,
    fragment_id: &str,
) -> Result<(String, String, Vec<story_ir::EntityAnchor>), StudioError> {
    let path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| StudioError::Config(format!("无效的片段 ID: {fragment_id}")))?;
    if !path.exists() {
        return Err(StudioError::NotFound(format!(
            "片段 '{fragment_id}' 不存在"
        )));
    }
    let content = std::fs::read_to_string(&path)?;

    let frontmatter;
    let body_raw;
    if let Some(rest) = content.strip_prefix("---") {
        if let Some(end) = rest.find("---") {
            let frontmatter_end = 3 + end + 3;
            frontmatter = content[..frontmatter_end].to_string();
            body_raw = content[frontmatter_end..].to_string();
        } else {
            return Err(StudioError::Config(format!(
                "片段 '{fragment_id}' 的 frontmatter 缺少闭合 ---"
            )));
        }
    } else {
        frontmatter = String::new();
        body_raw = content;
    }

    // 解析 anchors：- entity: c_XXXX / role: appears
    let mut anchors = Vec::new();
    if let Some(rest) = frontmatter.strip_prefix("---") {
        if let Some(end) = rest.find("---") {
            let mut current_entity: Option<story_ir::StableId> = None;
            for line in rest[..end].lines() {
                let t = line.trim_start_matches([' ', '-']);
                if let Some(id) = t.strip_prefix("entity:") {
                    if let Ok(sid) = story_ir::StableId::new(id.trim()) {
                        current_entity = Some(sid);
                    }
                } else if let Some(r) = t.strip_prefix("role:") {
                    let role = match r.trim() {
                        "mentioned" => story_ir::AnchorRole::Mentioned,
                        "referenced" => story_ir::AnchorRole::Referenced,
                        _ => story_ir::AnchorRole::Appears,
                    };
                    if let Some(entity) = current_entity.take() {
                        anchors.push(story_ir::EntityAnchor { entity, role });
                    }
                }
            }
        }
    }

    let body = body_raw.trim_start_matches(['\r', '\n']).to_string();
    Ok((frontmatter, body, anchors))
}

/// 删除片段
///
/// 删除 .md 文件 + 从所属 scene.fragments 移除。
pub fn delete_fragment(
    paths: &ProjectPaths,
    fragment_id: &str,
) -> Result<Vec<String>, StudioError> {
    let frag_path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| StudioError::Config(format!("无效的 fragment ID: {fragment_id}")))?;

    if !frag_path.exists() {
        return Err(StudioError::NotFound(format!(
            "片段 '{fragment_id}' 不存在"
        )));
    }

    // 删除前把即将消失的内容强制留底到版本历史（目录随项目走，可手工找回）
    crate::history::force_snapshot(paths, fragment_id);

    // 从 scene.fragments 移除引用；移除前记录原场景与位置（tombstone），
    // 供 restore_fragment_version 把恢复的片段挂回原位
    //
    // 顺序：**先落盘结构、再删文件**。反序（旧实现先 remove_file 再 save）
    // 在 save 失败时留下"structure 仍引用着已删除片段"的悬空引用，而正文
    // 已经没了——最坏情况变成磁盘上多一个不再被引用的孤儿文件，可恢复、
    // 有日志可查。
    let structure_path = paths.structure_toml();
    if structure_path.exists() {
        let mut structure = load_structure(paths)?;
        let mut changed = false;
        let mut recorded = false;
        for (sc_id, scene) in structure.scene.iter_mut() {
            if let Some(pos) = scene.fragments.iter().position(|f| f == fragment_id) {
                scene.fragments.remove(pos);
                changed = true;
                if !recorded {
                    crate::history::write_tombstone(paths, fragment_id, sc_id, pos);
                    recorded = true;
                }
            }
        }
        if changed {
            structure.save(&structure_path)?;
        }
    }

    match std::fs::remove_file(&frag_path) {
        Ok(()) => {
            crate::journal::record(paths.root(), "fragment_delete", &frag_path, 0, true, None)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!(
            "[delete] 片段文件删除失败（结构已摘除引用，磁盘可能残留孤儿文件）：\
             {} → {e}",
            frag_path.display()
        ),
    }

    // 片段上若有线索叙事锚点（planted/revealed/resolved 可锚到片段），
    // 就地清除防悬空
    Ok(clear_thread_anchor_refs(paths, &[fragment_id.to_string()]))
}

/// 在指定片段之后插入新片段到 scene.fragments（用于 split）
///
/// 新片段的 .md 文件应已创建；本函数只更新 structure.toml 的顺序数组。
pub fn insert_fragment_after(
    paths: &ProjectPaths,
    scene_id: &str,
    after_id: &str,
    new_id: &str,
) -> Result<(), StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;
    let scene = structure
        .scene
        .get_mut(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;

    // 真实"移到其后"语义：new_id 已在列表中（create_fragment 会把新片段推到
    // 场景末尾）时先移除再插入，否则会被防重逻辑留在原位（末尾）——
    // 拆分场景时造成叙事顺序错乱。移除可能使 after_id 索引前移，需重新定位。
    scene.fragments.retain(|f| f != new_id);
    let pos = scene
        .fragments
        .iter()
        .position(|f| f == after_id)
        .ok_or_else(|| {
            StudioError::NotFound(format!("片段 '{after_id}' 不在场景 '{scene_id}' 中"))
        })?;

    scene.fragments.insert(pos + 1, new_id.to_string());
    structure.save(&structure_path)?;
    Ok(())
}

/// 移动片段到同场景内的新位置
///
/// new_index 是"移除该片段后的目标位置"（0-based）。
/// 例如场景有 [A, B, C]，把 B 移到末尾：移除后是 [A, C]（长度 2），目标位置 2（追加）。
pub fn move_fragment(
    paths: &ProjectPaths,
    scene_id: &str,
    fragment_id: &str,
    new_index: usize,
) -> Result<(), StudioError> {
    let structure_path = paths.structure_toml();
    let mut structure = load_structure(paths)?;
    let scene = structure
        .scene
        .get_mut(scene_id)
        .ok_or_else(|| StudioError::NotFound(format!("场景 '{scene_id}' 不存在")))?;

    let pos = scene
        .fragments
        .iter()
        .position(|f| f == fragment_id)
        .ok_or_else(|| {
            StudioError::NotFound(format!("片段 '{fragment_id}' 不在场景 '{scene_id}' 中"))
        })?;

    // 移除后校验 new_index 范围
    scene.fragments.remove(pos);
    if new_index > scene.fragments.len() {
        return Err(StudioError::Config(format!(
            "目标位置 {new_index} 超出范围（移除后有效范围 0-{}）",
            scene.fragments.len()
        )));
    }
    scene.fragments.insert(new_index, fragment_id.to_string());
    structure.save(&structure_path)?;
    Ok(())
}

/// 合并两个片段：把 secondary 的正文与 anchors 合并到 primary，然后删除 secondary
///
/// anchors 会去重（按 entity+role 组合）。primary 的 frontmatter 保留，
/// secondary 的 anchors 追加（去重）。正文拼接为 primary 正文 + 空行 + secondary 正文。
pub fn merge_fragments(
    paths: &ProjectPaths,
    primary_id: &str,
    secondary_id: &str,
) -> Result<(), StudioError> {
    if primary_id == secondary_id {
        return Err(StudioError::Config("不能合并片段到自身".to_string()));
    }

    let primary_path = paths
        .file_for_id(primary_id)
        .ok_or_else(|| StudioError::Config(format!("无效的 fragment ID: {primary_id}")))?;
    let secondary_path = paths
        .file_for_id(secondary_id)
        .ok_or_else(|| StudioError::Config(format!("无效的 fragment ID: {secondary_id}")))?;

    if !primary_path.exists() {
        return Err(StudioError::NotFound(format!("片段 '{primary_id}' 不存在")));
    }
    if !secondary_path.exists() {
        return Err(StudioError::NotFound(format!(
            "片段 '{secondary_id}' 不存在"
        )));
    }

    // 精确解析两个片段（保留 anchors）
    let primary_content = std::fs::read_to_string(&primary_path)?;
    let secondary_content = std::fs::read_to_string(&secondary_path)?;
    let mut primary = FragmentFile::parse(&primary_content)
        .map_err(|e| StudioError::Config(format!("解析 {primary_id} 失败: {e}")))?;
    let secondary = FragmentFile::parse(&secondary_content)
        .map_err(|e| StudioError::Config(format!("解析 {secondary_id} 失败: {e}")))?;

    // 合并正文
    let merged_text = if primary.text.is_empty() {
        secondary.text.clone()
    } else if secondary.text.is_empty() {
        primary.text.clone()
    } else {
        format!("{}\n\n{}", primary.text.trim_end(), secondary.text)
    };
    primary.text = merged_text;

    // 合并 anchors（去重：按 entity + role）
    for anchor in &secondary.frontmatter.anchors {
        let exists = primary
            .frontmatter
            .anchors
            .iter()
            .any(|a| a.entity == anchor.entity && a.role == anchor.role);
        if !exists {
            primary.frontmatter.anchors.push(anchor.clone());
        }
    }

    // 写回 primary
    story_project_format::atomic::write(&primary_path, &primary.to_markdown())?;

    // 删除 secondary 前留底：合并是"内容进 primary、身份消失"，正文虽还在
    // primary 里，但合错了对象（选错 secondary）就没有第二次机会——
    // 版本历史是唯一的回头路。
    crate::history::force_snapshot(paths, secondary_id);

    // 顺序：先改 structure、再删文件（反序在 save 失败时会留下指向已删文件
    // 的悬空引用）
    let structure_path = paths.structure_toml();
    if structure_path.exists() {
        let mut structure = load_structure(paths)?;
        let mut changed = false;
        for scene in structure.scene.values_mut() {
            let before = scene.fragments.len();
            scene.fragments.retain(|f| f != secondary_id);
            if scene.fragments.len() != before {
                changed = true;
            }
        }
        if changed {
            structure.save(&structure_path)?;
        }
    }

    match std::fs::remove_file(&secondary_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!(
            "[merge_fragments] 被合并片段文件删除失败（结构已摘除引用，磁盘残留孤儿文件）：\
             {} → {e}",
            secondary_path.display()
        ),
    }

    Ok(())
}

/// 渲染 fragment 文件内容（frontmatter + 正文）
fn render_fragment_file(fragment_id: &str, text: &str) -> String {
    let mut content = format!("---\nid: {fragment_id}\n---\n\n");
    // 剥离模型复读的 YAML 块，避免叠成双层 frontmatter
    content.push_str(crate::fragment::strip_leading_frontmatter(text));
    if !content.ends_with('\n') {
        content.push('\n');
    }
    content
}

/// 保留旧 frontmatter，替换正文
fn preserve_frontmatter(fragment_id: &str, old: &str, new_text: &str) -> String {
    if let Some(rest) = old.strip_prefix("---") {
        // 与 FragmentFile::parse 一样只认行首分隔符，保留注释中的 ---。
        if let Some(end) = rest.find("\n---") {
            let frontmatter_end = 3 + end + 4;
            let frontmatter = &old[..frontmatter_end];
            let mut result = format!(
                "{frontmatter}\n\n{}",
                crate::fragment::strip_leading_frontmatter(new_text)
            );
            if !result.ends_with('\n') {
                result.push('\n');
            }
            result
        } else {
            render_fragment_file(fragment_id, new_text)
        }
    } else {
        render_fragment_file(fragment_id, new_text)
    }
}

// ============================================================================
// Assertion 变更
// ============================================================================

/// add_assertion 的结果
#[derive(Debug, Clone)]
pub struct AddAssertionOutcome {
    pub id: String,
    /// 被新断言自动取代（status → superseded）的旧断言 ID
    pub superseded: Vec<String>,
    /// 与已有 active 断言完全相同，直接复用未新建
    pub deduplicated: bool,
    /// 同主体同谓词下仍处 active 的其他旧值（仅非自动覆盖谓词，
    /// 如 occupation/holds——可多值并存，但同一身份/职位的演进
    /// 应由调用方决定是否废弃旧值）
    pub coexisting: Vec<String>,
}

/// toml object 值转可读字符串（String 去引号）
fn object_value_to_string(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// 时变谓词：新断言落地时，同主体同谓词的旧 active 断言自动置为 superseded。
/// （located_at/status 描述"当前状态"，alive/age 随剧情推进会被覆盖）
const AUTO_SUPERSEDE_PREDICATES: [&str; 4] = ["located_at", "status", "alive", "age"];

fn is_active_status(s: &str) -> bool {
    s.is_empty() || s == "active"
}

/// 添加断言
///
/// 生成 a_XXXX ID（十进制 4 位），写入 knowledge/assertions.toml。
/// 根据 predicate 自动转换 object 的 TOML 类型（alive→布尔，age→整数，其他→字符串）。
///
/// 数据一致性约束（保持断言与编译器/证据登记表同步）：
/// - `evidence` 传片段 ID 时会自动在 knowledge/evidence.toml 建立对应证据条目
///   （ev_XXXX，loc 指向该片段），断言引用证据 ID 而非片段 ID——编译器按证据
///   登记表校验，直接写片段 ID 会误报"证据不存在"。
/// - 时变谓词（located_at/status/alive/age）自动将同主体同谓词的旧 active
///   断言置为 superseded，避免"人在坟地又在老宅"式的状态堆积。
/// - 与已有 active 断言完全相同（主体+谓词+值）时不重复创建。
pub fn add_assertion(
    paths: &ProjectPaths,
    subject: &str,
    predicate: &str,
    object: &str,
    evidence: Option<&str>,
) -> Result<AddAssertionOutcome, StudioError> {
    add_assertions(
        paths,
        &[(
            subject.to_string(),
            predicate.to_string(),
            object.to_string(),
            evidence.map(str::to_string),
        )],
    )
    .map(|mut v| v.remove(0))
}

/// 批量添加断言：一次读写 assertions.toml（证据登记逐条进行）。
///
/// items 为 (subject, predicate, object, evidence_fragment) 列表，
/// 返回与输入顺序对应的每条结果。任一条失败（如证据片段不存在）则
/// 整体报错，断言不部分落盘。
pub fn add_assertions(
    paths: &ProjectPaths,
    items: &[(String, String, String, Option<String>)],
) -> Result<Vec<AddAssertionOutcome>, StudioError> {
    add_assertions_valid(paths, items, None)
}

/// 单条添加断言（带生效区间，场景锚）：与关系边的时变声明对齐。
///
/// 窗口语义同 add_relation：valid_from_scene = 该场景起成立，
/// valid_until_scene = 到该场景前已不成立；场景锚需真实存在。
/// 只声明一端时另一端无界。
pub fn add_assertion_windowed(
    paths: &ProjectPaths,
    subject: &str,
    predicate: &str,
    object: &str,
    evidence: Option<&str>,
    valid_from_scene: Option<&str>,
    valid_until_scene: Option<&str>,
) -> Result<AddAssertionOutcome, StudioError> {
    if let Some(scene) = valid_from_scene {
        ensure_narrative_anchor_exists(paths, scene)?;
    }
    if let Some(scene) = valid_until_scene {
        ensure_narrative_anchor_exists(paths, scene)?;
    }
    let scene_def = |scene: &str| AssertionStoryTimeDef {
        year: None,
        month: None,
        day: None,
        scene: Some(scene.to_string()),
    };
    let valid =
        (valid_from_scene.is_some() || valid_until_scene.is_some()).then(|| AssertionValidityDef {
            from: valid_from_scene.map(scene_def),
            until: valid_until_scene.map(scene_def),
        });
    add_assertions_valid(
        paths,
        &[(
            subject.to_string(),
            predicate.to_string(),
            object.to_string(),
            evidence.map(str::to_string),
        )],
        valid,
    )
    .map(|mut v| v.remove(0))
}

/// 批量添加断言的核心实现；valid 为全部条目共享的生效窗口（None=无窗口）。
fn add_assertions_valid(
    paths: &ProjectPaths,
    items: &[(String, String, String, Option<String>)],
    valid: Option<AssertionValidityDef>,
) -> Result<Vec<AddAssertionOutcome>, StudioError> {
    if items.is_empty() {
        return Err(StudioError::Config("assertions 不能为空".to_string()));
    }
    let assertions_path = paths.knowledge_dir().join("assertions.toml");
    std::fs::create_dir_all(paths.knowledge_dir())?;

    let mut file: AssertionsFile = AssertionsFile::load_or_default(&assertions_path)?;
    let mut outcomes = Vec::with_capacity(items.len());
    for (subject, predicate, object, evidence) in items {
        outcomes.push(apply_assertion(
            paths,
            &mut file,
            subject,
            predicate,
            object,
            evidence.as_deref(),
            valid.clone(),
        )?);
    }
    file.save(&assertions_path)?;
    Ok(outcomes)
}

/// 在已加载的断言文件上应用一条断言（查重 / 时变自动失效 / 并存收集 /
/// 证据登记 / 追加），不落盘——单条与批量共用。valid 为生效区间（可 None）。
fn apply_assertion(
    paths: &ProjectPaths,
    file: &mut AssertionsFile,
    subject: &str,
    predicate: &str,
    object: &str,
    evidence: Option<&str>,
    valid: Option<AssertionValidityDef>,
) -> Result<AddAssertionOutcome, StudioError> {
    let object_value = coerce_object_value(predicate, object);

    // 查重：完全相同的 active 断言直接复用（不登记证据，避免孤儿条目）
    if let Some(existing) = file.assertions.iter().find(|a| {
        a.subject == subject
            && a.predicate == predicate
            && is_active_status(&a.status)
            && a.object == object_value
    }) {
        return Ok(AddAssertionOutcome {
            id: existing.id.clone(),
            superseded: Vec::new(),
            deduplicated: true,
            coexisting: Vec::new(),
        });
    }

    // 时变谓词：旧 active 断言自动失效；
    // 可多值谓词（occupation/holds 等）收集并存旧值供调用方判断
    let mut superseded = Vec::new();
    let mut coexisting = Vec::new();
    if AUTO_SUPERSEDE_PREDICATES.contains(&predicate) {
        for a in file.assertions.iter_mut() {
            if a.subject == subject && a.predicate == predicate && is_active_status(&a.status) {
                a.status = "superseded".to_string();
                superseded.push(a.id.clone());
            }
        }
    } else {
        for a in file.assertions.iter() {
            if a.subject == subject
                && a.predicate == predicate
                && is_active_status(&a.status)
                && a.object != object_value
            {
                coexisting.push(object_value_to_string(&a.object));
            }
        }
    }

    // 证据：片段 ID → evidence.toml 登记条目（ev_XXXX）
    let evidence_list: Vec<String> = match evidence {
        Some(fragment_id) => vec![register_evidence(paths, fragment_id)?],
        None => Vec::new(),
    };

    let max_num = file
        .assertions
        .iter()
        .filter_map(|a| a.id.strip_prefix("a_").and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);

    let new_id = format!("a_{:04}", max_num + 1);

    file.assertions.push(AssertionDef {
        id: new_id.clone(),
        subject: subject.to_string(),
        predicate: predicate.to_string(),
        object: object_value,
        status: "active".to_string(),
        extracted_by: "manual".to_string(),
        evidence: evidence_list,
        valid,
    });

    Ok(AddAssertionOutcome {
        id: new_id,
        superseded,
        deduplicated: false,
        coexisting,
    })
}

/// 为片段建立（或复用）evidence.toml 登记条目，返回证据 ID（ev_XXXX）。
///
/// 同一片段已有条目时直接复用；片段文件不存在时报错，避免产生指向
/// 不存在片段的证据。
fn register_evidence(paths: &ProjectPaths, fragment_id: &str) -> Result<String, StudioError> {
    let frag_path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| StudioError::Config(format!("无效的片段 ID: {fragment_id}")))?;
    if !frag_path.exists() {
        return Err(StudioError::NotFound(format!(
            "证据片段 '{fragment_id}' 不存在，请先写正文再挂证据"
        )));
    }

    let evidence_path = paths.knowledge_dir().join("evidence.toml");
    let mut file = EvidenceFile::load_or_default(&evidence_path)?;

    if let Some(existing) = file.evidence.iter().find(|e| e.loc == fragment_id) {
        return Ok(existing.id.clone());
    }

    let max_num = file
        .evidence
        .iter()
        .filter_map(|e| e.id.strip_prefix("ev_").and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);
    let id = format!("ev_{:04}", max_num + 1);

    // 摘录登记时的正文快照（头/中/尾三点采样）：evidence 依据的是当时的
    // 内容，留快照才能在片段被改写后核对事实依据是否已漂移
    let (quote, quote_mid, quote_tail) = std::fs::read_to_string(&frag_path)
        .ok()
        .map(|content| evidence_excerpt_set(crate::fragment::fragment_body(&content)))
        .unwrap_or_default();

    file.evidence.push(EvidenceDef {
        id: id.clone(),
        loc: fragment_id.to_string(),
        quote,
        quote_mid: Some(quote_mid),
        quote_tail: Some(quote_tail),
        source: "manual".to_string(),
    });
    file.save(&evidence_path)?;
    Ok(id)
}

/// 证据引文摘录：片段正文的开头快照（空白折叠为单空格，上限 80 字）。
///
/// 摘录是漂移比对的锚，不是展示文本——超长截断**不追加省略号**：
/// '…' 不会出现在正文里，带上它会让「正文包含摘录」恒为 false，
/// 导致每个长片段登记证据后必误报漂移（曾在引入时踩过）。
/// 三点采样摘录集：头 / 中 / 尾各取一段空白折叠后的快照。
///
/// 只靠开头摘录时，长片段中后段的改写完全无感（误安全感）；三点采样把
/// 检测面扩到全文。中/尾各取 60 字：短片段（折叠后 <120 字）时三段互相
/// 重叠，退化为近似全文比对。采样点之间的局部润色仍不可见——这是有界
/// 漏报的取舍：全文哈希会把任何无关润色都变成预警，噪声淹没问题本身。
fn evidence_excerpt_set(body: &str) -> (String, String, String) {
    const HEAD_CHARS: usize = 80;
    const SPAN_CHARS: usize = 60;
    let flat = collapse_whitespace(body);
    let chars: Vec<char> = flat.chars().collect();
    let take = |start: usize| -> String {
        let s = start.min(chars.len());
        chars[s..(s + SPAN_CHARS).min(chars.len())].iter().collect()
    };
    let head: String = chars[..HEAD_CHARS.min(chars.len())].iter().collect();
    let mid = take(chars.len() / 2);
    let tail_start = chars.len().saturating_sub(SPAN_CHARS);
    let tail = take(tail_start);
    // 极短正文时 mid/tail 是 head 的子串，比对冗余但无害；保持非空使
    // 「空摘录跳过核验」的旧口径不误触发
    (head, mid, tail)
}

/// 空白折叠：连续空白折为单空格、去首尾（与摘录登记口径一致）
fn collapse_whitespace(body: &str) -> String {
    let mut out = String::new();
    for ch in body.trim().chars() {
        if ch.is_whitespace() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out.trim_end().to_string()
}

/// 重锚证据摘录：按 evidence_id（单条）或 fragment_id（该片段的全部条目）
/// 重读片段正文，刷新 evidence.toml 里的 quote 基线。
///
/// 正文被合理编辑后使用——漂移告警核实"事实仍成立"后的确认动作。
/// 返回刷新的 (证据 ID, 片段 ID) 列表。
pub fn refresh_evidence(
    paths: &ProjectPaths,
    evidence_id: Option<&str>,
    fragment_id: Option<&str>,
) -> Result<Vec<(String, String)>, StudioError> {
    if evidence_id.is_none() && fragment_id.is_none() {
        return Err(StudioError::Config(
            "至少提供 evidence_id 或 fragment_id 之一".to_string(),
        ));
    }
    let evidence_path = paths.knowledge_dir().join("evidence.toml");
    let mut file = EvidenceFile::load_or_default(&evidence_path)?;

    let mut refreshed = Vec::new();
    for entry in file.evidence.iter_mut() {
        let matched = match (evidence_id, fragment_id) {
            (Some(eid), _) if entry.id == eid => true,
            (_, Some(fid)) => entry.loc == fid,
            _ => false,
        };
        if !matched {
            continue;
        }
        let frag_path = paths
            .file_for_id(&entry.loc)
            .ok_or_else(|| StudioError::Config(format!("无效的片段 ID: {}", entry.loc)))?;
        let (quote, quote_mid, quote_tail) = std::fs::read_to_string(&frag_path)
            .map(|content| evidence_excerpt_set(crate::fragment::fragment_body(&content)))
            .unwrap_or_default();
        if quote.is_empty() {
            return Err(StudioError::NotFound(format!(
                "证据 {} 指向的片段 {} 无正文可摘录",
                entry.id, entry.loc
            )));
        }
        entry.quote = quote;
        entry.quote_mid = Some(quote_mid);
        entry.quote_tail = Some(quote_tail);
        refreshed.push((entry.id.clone(), entry.loc.clone()));
    }

    if refreshed.is_empty() {
        return Err(StudioError::NotFound(
            "没有匹配的证据条目（检查 evidence_id / fragment_id）".to_string(),
        ));
    }
    file.save(&evidence_path)?;
    Ok(refreshed)
}

/// 证据使用警示（修改/删除正文回执用）：片段被 active 断言登记为证据时
/// 返回提示行。`removed = true` 表示片段已删除（证据悬空，将由编译器
/// evidence_mismatch 告警），`false` 表示内容被改写（事实依据可能漂移）。
///
/// best-effort：知识库文件缺失或读取失败时返回 None，不影响主流程。
pub fn evidence_usage_note(
    paths: &ProjectPaths,
    fragment_id: &str,
    removed: bool,
) -> Option<String> {
    let evidence_file =
        EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).ok()?;
    let ev_ids: Vec<&str> = evidence_file
        .evidence
        .iter()
        .filter(|e| e.loc == fragment_id)
        .map(|e| e.id.as_str())
        .collect();
    if ev_ids.is_empty() {
        return None;
    }

    // 改动场景先核验基线：登记摘录仍包含于当前正文 → 事实依据未动，
    // 不提示（润色/错字修正不该被断言预警打断——与编译器漂移检测同口径）。
    // 旧数据摘录为空无从核验，保守仍提示。
    if !removed {
        let basis_intact = (|| -> Option<bool> {
            let frag_path = paths.file_for_id(fragment_id)?;
            let content = std::fs::read_to_string(frag_path).ok()?;
            let flat: String = crate::fragment::fragment_body(&content)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let excerpt_hit = |excerpt: &str| -> bool {
                let q: String = excerpt.chars().filter(|c| !c.is_whitespace()).collect();
                let q = q.trim_end_matches('…');
                q.is_empty() || flat.contains(q)
            };
            Some(
                evidence_file.evidence.iter().all(|e| {
                    if !ev_ids.contains(&e.id.as_str()) || e.quote.is_empty() {
                        return true; // 非本片段条目/空摘录不在本层核验（空摘录见下）
                    }
                    // 三点采样：任一采样段失配即视为基线偏离（中后段改写
                    // 也要拦下，不再只看开头）
                    excerpt_hit(&e.quote)
                        && e.quote_mid.as_deref().map(excerpt_hit) != Some(false)
                        && e.quote_tail.as_deref().map(excerpt_hit) != Some(false)
                }) && evidence_file
                    .evidence
                    .iter()
                    .all(|e| !ev_ids.contains(&e.id.as_str()) || !e.quote.is_empty()),
            )
        })();
        if basis_intact == Some(true) {
            return None;
        }
    }

    // 只列 active 断言：superseded/contradicted 的证据漂移无需打扰
    let assertions = AssertionsFile::load_or_default(&paths.assertions_toml()).ok()?;
    let uses: Vec<String> = assertions
        .assertions
        .iter()
        .filter(|a| {
            is_active_status(&a.status) && a.evidence.iter().any(|ev| ev_ids.contains(&ev.as_str()))
        })
        .map(|a| format!("{}（{} {}）", a.id, a.subject, a.predicate))
        .collect();
    if uses.is_empty() {
        return None;
    }

    let mut note = if removed {
        format!(
            "\n⚠️ 此片段是 {} 条 active 断言的证据，删除后证据将悬空（compile_check 的 evidence_mismatch 会告警）：",
            uses.len()
        )
    } else {
        format!(
            "\n⚠️ 此片段是 {} 条 active 断言的证据，且登记摘录已偏离当前正文（事实依据被动过）：",
            uses.len()
        )
    };
    let head: Vec<String> = uses.iter().take(5).map(|u| format!("  - {u}")).collect();
    note.push_str(&head.join("\n"));
    note.push_str(
        "\n若情节已变，请核实断言（query_assertions 查看，retire_assertion / delete_assertion 处理）；\
         事实仍成立时用 refresh_evidence(fragment_id=...) 刷新摘录基线",
    );
    Some(note)
}

// ============================================================================
// 数据修复（一次性维护）
// ============================================================================

/// repair_project 的结果报告
#[derive(Debug, Clone, Default)]
pub struct RepairReport {
    /// 清除正文残留 YAML 块的片段
    pub fragments_cleaned: Vec<String>,
    /// 证据字段从片段 ID 重建为证据条目的断言数
    pub assertions_fixed: usize,
    /// 证据指向的片段文件不存在、跳过的引用数
    pub evidence_skipped: usize,
    /// 清除悬空 chapter_id（指向已不存在的物理章节）的脉络条目（标题）
    pub outline_links_cleared: Vec<String>,
    /// 进度回退 planned 的脉络条目（格式「标题（writing → planned）」）——
    /// 状态非 planned 但对应正文已不存在（虚拟章/悬空关联/物理章无片段）
    pub outline_status_reverted: Vec<String>,
    /// 清除悬空叙事锚点（planted_at/revealed_at/resolved_at 指向已删除的
    /// 场景/片段）的线索（格式「标题：埋设 sc_04_01」）
    pub thread_anchors_cleared: Vec<String>,
    /// 回填 revealed_at（已 resolved 但缺揭示锚）的线索（标题）
    pub threads_revealed_backfilled: Vec<String>,
    /// 删除的孤儿证据条目（不再被任何断言引用的 ev_XXXX）
    pub evidence_orphans_removed: Vec<String>,
}

/// 收集项目中现存的可锚定对象 ID：场景 ID + 片段 ID。
///
/// 片段除结构树（阅读序）外也计入磁盘上仍在的 .md 文件——结构树暂时
/// 摘除但文件还在（如级联删除失败留痕）的不算消失，避免误清可找回的锚点。
fn existing_anchor_ids(paths: &ProjectPaths) -> std::collections::HashSet<String> {
    let mut ids: std::collections::HashSet<String> = load_structure(paths)
        .map(|s| {
            s.scene
                .keys()
                .cloned()
                .chain(s.scene.values().flat_map(|sc| sc.fragments.iter().cloned()))
                .collect()
        })
        .unwrap_or_default();
    if let Ok(entries) = std::fs::read_dir(paths.fragments_dir()) {
        for e in entries.flatten() {
            if let Ok(name) = e.file_name().into_string() {
                if let Some(stem) = name.strip_suffix(".md") {
                    ids.insert(stem.to_string());
                }
            }
        }
    }
    ids
}

/// 判断锚点值是否为 ID 形态（sc_ / f_ 前缀）。
///
/// 锚点也允许自由文本（如历法标签），非 ID 形态的值无法验证存在性，
/// 不在本工具的处理范围内。
fn anchor_id_shaped(v: &str) -> bool {
    v.starts_with("sc_") || v.starts_with("f_")
}

/// 一次性数据修复（历史脏数据兜底）：
///
/// 1. 片段正文开头残留的模型复读 YAML 块（曾因写入路径未剥离而叠加的
///    双层 frontmatter，第二层会被解析器当作正文显示）
/// 2. 断言 evidence 字段直接存片段 ID（f_XXXX）→ 重建为 evidence.toml
///    登记条目（ev_XXXX），消除编译器"证据不存在"误报
/// 3. 章节脉络 chapter_id 指向已不存在的物理章节（删除章节时脉络未
///    同步）→ 清除引用、条目退回虚拟章，消除双轨间的悬空指向
/// 4. 线索已 resolved（resolved_at）但缺 revealed_at（advance_thread
///    单向推进，终态后无法补锚）→ 回填 revealed_at = resolved_at，
///    消除 resolve_without_reveal 告警（scope=pov 暗线豁免不处理）
pub fn repair_project(dir: &Path) -> Result<RepairReport, StudioError> {
    let paths = ProjectPaths::new(dir);
    let mut report = RepairReport::default();

    // —— 1. 清洗片段正文残留的 YAML 块 ——
    let fragments_dir = paths.fragments_dir();
    if fragments_dir.exists() {
        let mut names: Vec<String> = std::fs::read_dir(&fragments_dir)?
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".md"))
            .collect();
        names.sort();

        for name in &names {
            let path = fragments_dir.join(name);
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let fragment_id = name.trim_end_matches(".md");

            // 全文扫描清理 id/anchors 残块（开头与中部一视同仁）。
            // 头部合法 frontmatter 保留；若其缺失 id: 字段则整体重渲染规范化。
            let (frontmatter, body) = if let Some(rest) = content.strip_prefix("---") {
                if let Some(end) = rest.find("---") {
                    let frontmatter_end = 3 + end + 3;
                    (&content[..frontmatter_end], &content[frontmatter_end..])
                } else {
                    continue;
                }
            } else {
                continue;
            };

            let (clean_body, body_changed) = crate::fragment::strip_residue_blocks(body);
            let head_has_id = frontmatter.lines().any(|l| {
                l.trim().starts_with("id:") && l["id:".len()..].trim_start().starts_with("f_")
            });

            let cleaned = if body_changed || !head_has_id {
                let normalized_body = crate::fragment::strip_all_leading_frontmatter(&clean_body);
                render_fragment_file(fragment_id, normalized_body)
            } else {
                continue;
            };

            if cleaned != content {
                story_project_format::atomic::write(&path, &cleaned)?;
                report.fragments_cleaned.push(fragment_id.to_string());
            }
        }
    }

    // —— 2. 断言证据：片段 ID → 证据登记条目 ——
    let assertions_path = paths.knowledge_dir().join("assertions.toml");
    if assertions_path.exists() {
        let mut file: AssertionsFile = AssertionsFile::load_or_default(&assertions_path)?;
        let mut fixed_ids: Vec<String> = Vec::new();

        for assertion in file.assertions.iter_mut() {
            let mut new_evidence = Vec::with_capacity(assertion.evidence.len());
            let mut changed = false;
            for ev in &assertion.evidence {
                // 旧格式：evidence 里存的是片段 ID（f_XXXX）
                if ev.starts_with("f_") {
                    match register_evidence(&paths, ev) {
                        Ok(ev_id) => {
                            new_evidence.push(ev_id);
                            changed = true;
                        }
                        Err(_) => {
                            // 片段文件不存在：保留原值，由编译器告警暴露
                            report.evidence_skipped += 1;
                            new_evidence.push(ev.clone());
                        }
                    }
                } else {
                    new_evidence.push(ev.clone());
                }
            }
            if changed {
                assertion.evidence = new_evidence;
                fixed_ids.push(assertion.id.clone());
            }
        }

        if !fixed_ids.is_empty() {
            file.save(&assertions_path)?;
            report.assertions_fixed = fixed_ids.len();
        }

        // —— 2.5 孤儿证据：不再被任何断言引用的登记条目（历史删除断言
        //        未级联、手工编辑等留下的死数据）→ 删除 ——
        let evidence_path = paths.knowledge_dir().join("evidence.toml");
        if evidence_path.exists() {
            let referenced: std::collections::HashSet<&String> = file
                .assertions
                .iter()
                .flat_map(|a| a.evidence.iter())
                .collect();
            let mut evidence = EvidenceFile::load_or_default(&evidence_path)?;
            let orphans: Vec<String> = evidence
                .evidence
                .iter()
                .filter(|e| !referenced.contains(&e.id))
                .map(|e| e.id.clone())
                .collect();
            if !orphans.is_empty() {
                evidence.evidence.retain(|e| referenced.contains(&e.id));
                evidence.save(&evidence_path)?;
                report.evidence_orphans_removed = orphans;
            }
        }
    }

    // —— 3. 脉络双轨一致性：悬空 chapter_id 清除 + 孤儿进度回退 ——
    if paths.chapters_toml().exists() {
        // structure.toml 缺失/解析失败视为无物理章节：所有指向都算悬空
        let structure = load_structure(&paths);
        let physical: std::collections::HashSet<String> = structure
            .as_ref()
            .map(|s| s.chapter.keys().cloned().collect())
            .unwrap_or_default();
        // 有正文的物理章节：至少一个场景挂着片段。进度状态的依据是正文，
        // 指向无正文章节（或虚拟章）的 writing/completed 都是对不存在
        // 内容的错误断言。
        let contentful: std::collections::HashSet<String> = structure
            .as_ref()
            .map(|s| {
                s.chapter
                    .iter()
                    .filter(|(_, ch)| {
                        ch.scenes
                            .iter()
                            .any(|sc| s.scene.get(sc).is_some_and(|d| !d.fragments.is_empty()))
                    })
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut file = load_chapters_file(&paths)?;
        let mut links_cleared = Vec::new();
        for entry in &mut file.chapters {
            if let Some(id) = &entry.chapter_id {
                if !physical.contains(id) {
                    entry.chapter_id = None;
                    links_cleared.push(entry.title.clone());
                }
            }
            // 孤儿进度：非 planned 但无正文支撑（虚拟章 / 关联悬空 / 物理章无片段）
            if entry.status != story_project_format::chapters_file::STATUS_PLANNED
                && !entry
                    .chapter_id
                    .as_deref()
                    .is_some_and(|id| contentful.contains(id))
            {
                let note = format!("{}（{} → planned）", entry.title, entry.status);
                entry.status = story_project_format::chapters_file::STATUS_PLANNED.to_string();
                report.outline_status_reverted.push(note);
            }
        }
        if !links_cleared.is_empty() || !report.outline_status_reverted.is_empty() {
            report.outline_links_cleared = links_cleared;
            save_chapters_file(&paths, &file)?;
        }
    }

    // —— 4. 已 resolved 缺 revealed_at 的线索：回填揭示锚 ——
    // 回填口径：revealed_at = resolved_at（回收即最晚揭示点）。
    // scope=pov 的暗线允许 planted 直接 resolved（编译规则本身豁免），跳过。
    let threads_path = paths.root().join("threads.toml");
    if threads_path.exists() {
        let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;
        let mut changed = false;
        for t in &mut file.threads {
            if t.resolved_at.is_some()
                && t.revealed_at.is_none()
                && t.scope.as_deref() != Some("pov")
            {
                t.revealed_at = t.resolved_at.clone();
                report.threads_revealed_backfilled.push(t.title.clone());
                changed = true;
            }
        }

        // —— 5. 线索叙事锚点悬空：指向不存在的场景/片段时清除 ——
        // 锚点是线索状态的唯一真相源（状态由锚点推导），指向已删除对象
        // 的锚点会让状态对着不存在的正文计数；清除后状态自动回退。
        // 仅处理 ID 形态的锚点，自由文本（历法标签等）不验证存在性。
        let existing = existing_anchor_ids(&paths);
        for t in &mut file.threads {
            let title = t.title.clone();
            for (label, anchor) in [
                ("埋设", &mut t.planted_at),
                ("揭示", &mut t.revealed_at),
                ("回收", &mut t.resolved_at),
            ] {
                let clear = anchor
                    .as_deref()
                    .is_some_and(|v| anchor_id_shaped(v) && !existing.contains(v));
                if clear {
                    let note =
                        format!("{title}：{label} {}", anchor.as_deref().unwrap_or_default());
                    report.thread_anchors_cleared.push(note);
                    *anchor = None;
                    changed = true;
                }
            }
        }
        if changed {
            file.save(&threads_path)?;
        }
    }

    Ok(report)
}

/// 根据 predicate 把字符串形式的 object 转换为合适类型的 toml::Value。
///
/// - alive：解析为布尔。true/"true"/"存活"/"活着"/"alive" → true；false/"false"/"已故"/"死亡"/"dead" → false。
///   （修复 AI 误传 predicate 字面量 "alive" 作为值的 bug）
/// - age：解析为整数，解析失败则退回字符串。
/// - 其他（holds/located_at/member_of/identity 等）：保持字符串。
fn coerce_object_value(predicate: &str, object: &str) -> toml::Value {
    match predicate {
        "alive" => {
            let lower = object.trim().to_lowercase();
            // 明确的 false 语义
            let is_false = matches!(
                lower.as_str(),
                "false" | "已故" | "死亡" | "死了" | "dead" | "0" | "no"
            );
            toml::Value::Boolean(!is_false)
        }
        "age" => match object.trim().parse::<i64>() {
            Ok(n) => toml::Value::Integer(n),
            Err(_) => toml::Value::String(object.to_string()),
        },
        _ => toml::Value::String(object.to_string()),
    }
}

/// 移除断言上的一个证据引用。
///
/// `fragment_id` 为片段 ID：会先在 evidence.toml 中解析出该片段对应的
/// 证据 ID（ev_XXXX），再从断言上移除这些证据引用。
/// 被移除的证据条目若不再被任何断言引用，一并从 evidence.toml 删除
/// （同 delete_assertion 的级联——否则留下无主孤儿条目）。
pub fn remove_evidence(
    paths: &ProjectPaths,
    assertion_id: &str,
    fragment_id: &str,
) -> Result<(), StudioError> {
    let evidence_path = paths.knowledge_dir().join("evidence.toml");
    let mut evidence_file = EvidenceFile::load_or_default(&evidence_path)?;

    // 片段 ID → 该片段的所有证据 ID（兼容直接传 ev_ ID 的调用方）
    let ev_ids: Vec<String> = if fragment_id.starts_with("ev_") {
        vec![fragment_id.to_string()]
    } else {
        evidence_file
            .evidence
            .iter()
            .filter(|e| e.loc == fragment_id)
            .map(|e| e.id.clone())
            .collect()
    };

    let assertions_path = paths.knowledge_dir().join("assertions.toml");

    let mut file = AssertionsFile::load_or_default(&assertions_path)?;

    let assertion = file
        .assertions
        .iter_mut()
        .find(|a| a.id == assertion_id)
        .ok_or_else(|| StudioError::NotFound(format!("断言 '{assertion_id}' 不存在")))?;

    let before = assertion.evidence.len();
    assertion.evidence.retain(|e| !ev_ids.contains(e));
    if assertion.evidence.len() == before {
        return Err(StudioError::NotFound(format!(
            "证据 '{fragment_id}' 未在断言 '{assertion_id}' 上找到"
        )));
    }

    file.save(&assertions_path)?;

    // 级联：被移除的证据条目若不再被任何断言引用，一并删除
    // （证据按片段登记、可被多条断言共享，只删无主的）
    let still_used: std::collections::HashSet<&String> = file
        .assertions
        .iter()
        .flat_map(|a| a.evidence.iter())
        .collect();
    let orphaned: Vec<String> = ev_ids
        .into_iter()
        .filter(|ev| !still_used.contains(ev))
        .collect();
    if orphaned.is_empty() {
        return Ok(());
    }
    let before = evidence_file.evidence.len();
    evidence_file.evidence.retain(|e| !orphaned.contains(&e.id));
    if evidence_file.evidence.len() != before {
        evidence_file.save(&evidence_path)?;
    }
    Ok(())
}

/// 删除单条断言（按 id）
///
/// QuickFix 使用：删除孤儿断言 / 非法有效期断言。
/// 删除断言（含证据级联）。
///
/// 断言引用的证据条目（evidence.toml，按片段登记、可被多条断言共享）若在
/// 删除后不再被任何断言引用，一并删除——否则会留下无主的孤儿证据（含
/// 过时摘录），编译器不报、repair 不清、也没有工具能删。
///
/// 返回一并删除的证据条目 ID（仅被该断言独占引用的那些）。
pub fn delete_assertion(
    paths: &ProjectPaths,
    assertion_id: &str,
) -> Result<Vec<String>, StudioError> {
    let assertions_path = paths.knowledge_dir().join("assertions.toml");

    let mut file = AssertionsFile::load_or_default(&assertions_path)?;

    let Some(idx) = file.assertions.iter().position(|a| a.id == assertion_id) else {
        return Err(StudioError::NotFound(format!(
            "断言 '{assertion_id}' 不存在"
        )));
    };
    let removed_evidence = file.assertions.remove(idx).evidence;
    file.save(&assertions_path)?;

    // 级联：证据条目按片段登记、可共享（多条断言引同一 ev_XXXX），
    // 只删独占引用的；仍被其他断言引用的保留
    let still_used: std::collections::HashSet<&String> = file
        .assertions
        .iter()
        .flat_map(|a| a.evidence.iter())
        .collect();
    let orphaned: Vec<String> = removed_evidence
        .into_iter()
        .filter(|ev| !still_used.contains(ev))
        .collect();
    if orphaned.is_empty() {
        return Ok(Vec::new());
    }
    let evidence_path = paths.knowledge_dir().join("evidence.toml");
    let mut evidence = EvidenceFile::load_or_default(&evidence_path)?;
    let before = evidence.evidence.len();
    evidence.evidence.retain(|e| !orphaned.contains(&e.id));
    if evidence.evidence.len() != before {
        evidence.save(&evidence_path)?;
    }
    Ok(orphaned)
}

/// 修改断言状态（active / superseded / contradicted）
///
/// QuickFix 使用：将矛盾断言标记为 contradicted（软解决，不删数据）。
/// status 必须是合法的 AssertionStatus 字符串。
pub fn set_assertion_status(
    paths: &ProjectPaths,
    assertion_id: &str,
    status: &str,
) -> Result<(), StudioError> {
    // 校验 status 合法性
    let normalized = match status {
        "active" | "superseded" | "contradicted" => status,
        _ => {
            return Err(StudioError::Config(format!(
                "非法的断言状态 '{status}'，应为 active / superseded / contradicted"
            )))
        }
    };

    let assertions_path = paths.knowledge_dir().join("assertions.toml");

    let mut file: AssertionsFile = AssertionsFile::load_or_default(&assertions_path)?;

    let assertion = file
        .assertions
        .iter_mut()
        .find(|a| a.id == assertion_id)
        .ok_or_else(|| StudioError::NotFound(format!("断言 '{assertion_id}' 不存在")))?;

    assertion.status = normalized.to_string();
    file.save(&assertions_path)?;
    Ok(())
}

/// 原地更新断言字段（subject / predicate / object / 证据）
///
/// 与 add_assertion 的区别：保留原 ID、status、extracted_by 与生效窗口，
/// 只改字段本身——UI 手动编辑用，避免"改一个错字也要废弃旧值另建新条"。
///
/// - object 仍按谓词做类型转换（coerce_object_value）。
/// - 断言自身为 active 时沿用 add 的时变语义：同主体同谓词的其他 active
///   断言自动置 superseded（防止改完出现两条并存的"当前状态"）；非时变
///   谓词收集并存旧值。编辑 superseded/contradicted 的历史条目则不影响
///   任何 active 断言。
/// - evidence_fragment 传 Some 时登记（或复用）该片段证据并追加（去重）；
///   None 时保留原证据不动——UI 的空占位不应误清既有证据。
pub fn update_assertion(
    paths: &ProjectPaths,
    assertion_id: &str,
    subject: &str,
    predicate: &str,
    object: &str,
    evidence_fragment: Option<&str>,
) -> Result<AddAssertionOutcome, StudioError> {
    let assertions_path = paths.knowledge_dir().join("assertions.toml");

    let mut file = AssertionsFile::load_or_default(&assertions_path)?;

    let idx = file
        .assertions
        .iter()
        .position(|a| a.id == assertion_id)
        .ok_or_else(|| StudioError::NotFound(format!("断言 '{assertion_id}' 不存在")))?;

    let object_value = coerce_object_value(predicate, object);
    let was_active = is_active_status(&file.assertions[idx].status);

    // 时变谓词：编辑 active 断言时，同主体同谓词（按更新后的值）的其他
    // active 断言自动失效；可多值谓词收集并存旧值供调用方判断
    let mut superseded = Vec::new();
    let mut coexisting = Vec::new();
    if was_active {
        if AUTO_SUPERSEDE_PREDICATES.contains(&predicate) {
            for a in file.assertions.iter_mut() {
                if a.id != assertion_id
                    && a.subject == subject
                    && a.predicate == predicate
                    && is_active_status(&a.status)
                {
                    a.status = "superseded".to_string();
                    superseded.push(a.id.clone());
                }
            }
        } else {
            for a in file.assertions.iter() {
                if a.id != assertion_id
                    && a.subject == subject
                    && a.predicate == predicate
                    && is_active_status(&a.status)
                    && a.object != object_value
                {
                    coexisting.push(object_value_to_string(&a.object));
                }
            }
        }
    }

    // 证据：Some → 登记/复用并追加（去重）；None → 保留原证据
    if let Some(fragment_id) = evidence_fragment {
        let ev = register_evidence(paths, fragment_id)?;
        let assertion = &mut file.assertions[idx];
        if !assertion.evidence.contains(&ev) {
            assertion.evidence.push(ev);
        }
    }

    let assertion = &mut file.assertions[idx];
    assertion.subject = subject.to_string();
    assertion.predicate = predicate.to_string();
    assertion.object = object_value;

    file.save(&assertions_path)?;

    Ok(AddAssertionOutcome {
        id: assertion_id.to_string(),
        superseded,
        deduplicated: false,
        coexisting,
    })
}

// ============================================================================
// Relation 变更
// ============================================================================

/// 带时变窗口与对称声明的关系输入项
#[derive(Debug, Clone)]
pub struct RelationInput {
    pub from: String,
    pub to: String,
    pub relation: String,
    /// 生效场景锚（None = 自故事开始）
    pub valid_from_scene: Option<String>,
    /// 失效场景锚（不含该场景；None = 直到故事结束）
    pub valid_until_scene: Option<String>,
    /// 对称关系（rival_of/family_of 等）：自动同时创建 to→from 反向边
    pub symmetric: bool,
}

impl RelationInput {
    /// 无窗口、不对称的最简三元组（旧 add_relation 语义）
    pub fn simple(from: &str, to: &str, relation: &str) -> Self {
        Self {
            from: from.to_string(),
            to: to.to_string(),
            relation: relation.to_string(),
            valid_from_scene: None,
            valid_until_scene: None,
            symmetric: false,
        }
    }
}

/// 添加角色关系边
///
/// 生成 se_XXXX ID（十进制 4 位），写入 relations.toml。
/// 返回新关系 ID。
pub fn add_relation(
    paths: &ProjectPaths,
    from: &str,
    to: &str,
    relation: &str,
) -> Result<String, StudioError> {
    add_relation_full(paths, &[RelationInput::simple(from, to, relation)])
        .map(|mut ids| ids.remove(0))
}

/// 批量添加角色关系：一次读写 relations.toml。
///
/// relations 为 (from, to, relation) 三元组列表，返回与输入顺序对应的新关系 ID。
pub fn add_relations(
    paths: &ProjectPaths,
    relations: &[(String, String, String)],
) -> Result<Vec<String>, StudioError> {
    let items: Vec<RelationInput> = relations
        .iter()
        .map(|(f, t, r)| RelationInput::simple(f, t, r))
        .collect();
    add_relation_full(paths, &items)
}

/// 批量添加关系（完整形态）：支持场景锚定的生效区间与对称声明。
///
/// - valid_from/valid_until_scene 绑定叙事坐标（场景/片段 ID，按阅读序比较），
///   关系随剧情演变（相识 → 反目 → 和解）不再只能靠删边重加
/// - symmetric=true 时为每条输入创建 from→to 与 to→from 两条边（同一关系
///   类型，适合 rival_of/family_of 等对称关系）；有向关系（mentor_of 等）
///   请传 false 并按方向分别声明
///
/// 返回实际创建的全部关系 ID（对称时每条输入产生 2 个）。
pub fn add_relation_full(
    paths: &ProjectPaths,
    items: &[RelationInput],
) -> Result<Vec<String>, StudioError> {
    if items.is_empty() {
        return Err(StudioError::Config("relations 不能为空".to_string()));
    }

    // 空字段防御：from/to/relation 任一为空即整体拒绝（不落半批坏边）
    for item in items {
        if item.from.trim().is_empty()
            || item.to.trim().is_empty()
            || item.relation.trim().is_empty()
        {
            return Err(StudioError::Config(format!(
                "关系条目的 from/to/relation 不能为空（收到 from='{}', to='{}', relation='{}'）",
                item.from, item.to, item.relation
            )));
        }
    }

    // 场景锚存在性前置校验（失败则整体不落盘）
    for item in items {
        if let Some(scene) = &item.valid_from_scene {
            ensure_narrative_anchor_exists(paths, scene)?;
        }
        if let Some(scene) = &item.valid_until_scene {
            ensure_narrative_anchor_exists(paths, scene)?;
        }
    }

    let relations_path = paths.relations_toml();
    let mut file: RelationsFile = RelationsFile::load_or_default(&relations_path)?;

    // se_ 前缀 + 4 位十进制自增
    let mut max_num = file
        .relations
        .iter()
        .filter_map(|r| r.id.strip_prefix("se_").and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);

    let mut ids = Vec::new();
    for item in items {
        let scene_def = |scene: &str| RelationTimeDef {
            year: None,
            month: None,
            day: None,
            scene: Some(scene.to_string()),
        };
        let valid = if item.valid_from_scene.is_some() || item.valid_until_scene.is_some() {
            Some(ValidityDef {
                from: item.valid_from_scene.as_deref().map(scene_def),
                until: item.valid_until_scene.as_deref().map(scene_def),
            })
        } else {
            None
        };

        max_num += 1;
        let forward_id = format!("se_{max_num:04}");
        file.relations.push(RelationDef {
            id: forward_id.clone(),
            from: item.from.clone(),
            to: item.to.clone(),
            relation: item.relation.clone(),
            valid: valid.clone(),
            evidence: vec![],
        });
        ids.push(forward_id);

        if item.symmetric {
            max_num += 1;
            let reverse_id = format!("se_{max_num:04}");
            file.relations.push(RelationDef {
                id: reverse_id.clone(),
                from: item.to.clone(),
                to: item.from.clone(),
                relation: item.relation.clone(),
                valid,
                evidence: vec![],
            });
            ids.push(reverse_id);
        }
    }

    file.save(&relations_path)?;
    Ok(ids)
}

/// 校验叙事锚（场景/片段 ID）在 structure.toml 中存在，避免悬空时变边界。
fn ensure_narrative_anchor_exists(paths: &ProjectPaths, id: &str) -> Result<(), StudioError> {
    let structure = load_structure(paths)?;
    let is_scene = structure.scene.contains_key(id);
    let is_fragment = structure
        .scene
        .values()
        .any(|s| s.fragments.iter().any(|f| f == id));
    if !is_scene && !is_fragment {
        return Err(StudioError::NotFound(format!(
            "场景/片段 '{id}' 不存在，无法作为关系的生效/失效锚点"
        )));
    }
    Ok(())
}

/// 更新关系边的生效区间（按 relation_id）。
///
/// from/until 均为 Option<Option<&str>>：外层 None = 不修改该边界，
/// Some(None) = 清除（改为无界），Some(Some(scene_id)) = 设置场景锚。
/// 更新关系边的生效区间（时变窗口）。
///
/// 对称声明创建的成对边（如 rival_of + symmetric 自动生成的反向边）会被
/// **自动同步**相同窗口——只改一边时 at_scene 过滤会得到「A 不再与 B
/// 对峙、B 仍与 A 对峙」的破碎语义。返回同步到的孪生边 ID（无孪生为 None），
/// 供回执说明。
pub fn update_relation_valid(
    paths: &ProjectPaths,
    relation_id: &str,
    from: Option<Option<&str>>,
    until: Option<Option<&str>>,
) -> Result<Option<String>, StudioError> {
    if from.is_none() && until.is_none() {
        return Err(StudioError::Config(
            "至少提供一个要修改的边界（valid_from_scene / valid_until_scene）".to_string(),
        ));
    }
    if let Some(Some(scene)) = from {
        ensure_narrative_anchor_exists(paths, scene)?;
    }
    if let Some(Some(scene)) = until {
        ensure_narrative_anchor_exists(paths, scene)?;
    }

    let relations_path = paths.relations_toml();
    let mut file: RelationsFile = RelationsFile::load_or_default(&relations_path)?;
    let edge = file
        .relations
        .iter_mut()
        .find(|r| r.id == relation_id)
        .ok_or_else(|| StudioError::NotFound(format!("关系 '{relation_id}' 不存在")))?;

    let scene_def = |scene: &str| RelationTimeDef {
        year: None,
        month: None,
        day: None,
        scene: Some(scene.to_string()),
    };
    let mut valid = edge.valid.clone().unwrap_or_default();
    if let Some(bound) = from {
        valid.from = bound.map(scene_def);
    }
    if let Some(bound) = until {
        valid.until = bound.map(scene_def);
    }
    edge.valid = (valid.from.is_some() || valid.until.is_some()).then_some(valid);
    let (rel_kind, edge_from, edge_to) =
        (edge.relation.clone(), edge.from.clone(), edge.to.clone());

    // 对称孪生边同步（同类型、from/to 互换）：窗口是这一对边共同的事实
    let twin_id = file
        .relations
        .iter()
        .find(|r| {
            r.id != relation_id && r.relation == rel_kind && r.from == edge_to && r.to == edge_from
        })
        .map(|r| r.id.clone());
    if let Some(tid) = &twin_id {
        if let Some(twin) = file.relations.iter_mut().find(|r| &r.id == tid) {
            let mut valid = twin.valid.clone().unwrap_or_default();
            if let Some(bound) = from {
                valid.from = bound.map(scene_def);
            }
            if let Some(bound) = until {
                valid.until = bound.map(scene_def);
            }
            twin.valid = (valid.from.is_some() || valid.until.is_some()).then_some(valid);
        }
    }

    file.save(&relations_path)?;
    Ok(twin_id)
}

/// 查找关系边的对称孪生（同类型、from/to 互换的另一条边）。
///
/// remove_relation 前调用，提示调用方对称声明创建的成对边需一并处理。
pub fn find_symmetric_twin(paths: &ProjectPaths, relation_id: &str) -> Option<String> {
    let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).ok()?;
    let edge = file.relations.iter().find(|r| r.id == relation_id)?;
    file.relations
        .iter()
        .find(|r| {
            r.id != edge.id && r.relation == edge.relation && r.from == edge.to && r.to == edge.from
        })
        .map(|r| r.id.clone())
}

/// 移除角色关系边
pub fn remove_relation(paths: &ProjectPaths, relation_id: &str) -> Result<(), StudioError> {
    let relations_path = paths.relations_toml();

    let mut file: RelationsFile = RelationsFile::load_or_default(&relations_path)?;

    let before = file.relations.len();
    file.relations.retain(|r| r.id != relation_id);
    if file.relations.len() == before {
        return Err(StudioError::NotFound(format!(
            "关系 '{relation_id}' 不存在"
        )));
    }

    file.save(&relations_path)?;
    Ok(())
}

// ============================================================================
// Thread 变更
// ============================================================================

/// 创建叙事线索
///
/// 生成 t_XXX ID（十进制 3 位），写入 threads.toml。
/// 返回新线索 ID。
pub fn create_thread(
    paths: &ProjectPaths,
    title: &str,
    description: &str,
    priority: &str,
    planted_at: Option<&str>,
    due_volume: Option<u32>,
    scope: Option<&str>,
) -> Result<String, StudioError> {
    let threads_path = paths.root().join("threads.toml");
    let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;

    let max_num = file
        .threads
        .iter()
        .filter_map(|t| t.id.strip_prefix("t_").and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);

    let new_id = format!("t_{:03}", max_num + 1);

    file.threads
        .push(story_project_format::threads_file::ThreadDef {
            id: new_id.clone(),
            title: title.to_string(),
            description: Some(description.to_string()),
            priority: if priority.is_empty() {
                "minor".to_string()
            } else {
                priority.to_string()
            },
            // 仅暗线落盘 scope 字段，明线（reader）保持缺省
            scope: (scope.map(str::trim) == Some("pov")).then(|| "pov".to_string()),
            due_volume: due_volume.filter(|v| *v > 0),
            planted_at: planted_at.map(|s| s.to_string()),
            revealed_at: None,
            resolved_at: None,
            abandoned: false,
            goal: None,
            tags: vec![],
            assertions: vec![],
            resolves: vec![],
            resolved_by: vec![],
            knowledge: vec![],
            relationships: vec![],
        });

    file.save(&threads_path)?;

    // 埋设点为场景或片段时，自动初始化可见性时间线：
    // 在场角色（POV + 锚点实体）known，读者 suspected。
    // 避免新线索时间线空白、依赖手工逐个补 set_thread_knowledge。
    if let Some(anchor) = planted_at {
        let resolved = if anchor.starts_with("sc_") {
            Some((anchor.to_string(), None))
        } else if anchor.starts_with("f_") {
            // 片段 → 所属场景；时间线锚定到场景（与 advance_thread 一致）
            scene_of_fragment_id(paths, anchor).map(|sc| (sc, Some(anchor.to_string())))
        } else {
            None
        };
        if let Some((scene_id, frag_filter)) = resolved {
            for observer in scene_observers(paths, &scene_id, frag_filter.as_deref()) {
                let _ = set_thread_knowledge(paths, &new_id, &observer, "known", &scene_id);
            }
            let _ = set_thread_knowledge(paths, &new_id, "reader", "suspected", &scene_id);
        }
    }

    Ok(new_id)
}

/// 找到片段所属的场景 ID（structure.toml 的 scene.fragments 反查）。
fn scene_of_fragment_id(paths: &ProjectPaths, fragment_id: &str) -> Option<String> {
    let structure = load_structure(paths).ok()?;
    structure
        .scene
        .iter()
        .find(|(_, sc)| sc.fragments.iter().any(|f| f == fragment_id))
        .map(|(sc_id, _)| sc_id.clone())
}

/// 收集场景的观察者：POV 角色 + 场景片段 frontmatter 中锚定的实体。
/// `only_fragment` 为 Some 时只取该片段的锚点（埋设点为片段时更精确）。
/// 解析失败时尽力返回（只含 POV 或为空），不阻断建线索。
fn scene_observers(
    paths: &ProjectPaths,
    scene_id: &str,
    only_fragment: Option<&str>,
) -> Vec<String> {
    let mut observers: Vec<String> = Vec::new();

    let structure = load_structure(paths).ok();
    if let Some(structure) = structure.as_ref() {
        if let Some(scene) = structure.scene.get(scene_id) {
            if let Some(pov) = &scene.pov {
                observers.push(pov.clone());
            }
            let fragment_ids: Vec<&String> = match only_fragment {
                Some(fid) => scene
                    .fragments
                    .iter()
                    .filter(|f| f.as_str() == fid)
                    .collect(),
                None => scene.fragments.iter().collect(),
            };
            for fid in fragment_ids {
                let Ok(content) =
                    std::fs::read_to_string(paths.fragments_dir().join(format!("{fid}.md")))
                else {
                    continue;
                };
                // frontmatter 内的 "  - entity: c_XXXX" 行
                if let Some(rest) = content.strip_prefix("---") {
                    if let Some(end) = rest.find("---") {
                        for line in rest[..end].lines() {
                            let trimmed = line.trim_start_matches([' ', '-']);
                            if let Some(id) = trimmed.strip_prefix("entity:") {
                                let id = id.trim().to_string();
                                if !observers.contains(&id) {
                                    observers.push(id);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    observers
}

/// 修改叙事线索的核心字段。
///
/// 只更新提供的字段（None 跳过）。tags 以逗号分隔传入，整体覆盖。
/// 返回实际修改的字段名列表。
#[allow(clippy::too_many_arguments)] // 逐字段 Option 更新，与 Tauri/Agent 两侧直通
pub fn update_thread(
    paths: &ProjectPaths,
    thread_id: &str,
    title: Option<&str>,
    description: Option<&str>,
    goal: Option<&str>,
    priority: Option<&str>,
    tags: Option<&[String]>,
    due_volume: Option<Option<u32>>,
    scope: Option<&str>,
) -> Result<Vec<&'static str>, StudioError> {
    let threads_path = paths.threads_toml();
    let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;

    let thread = file
        .threads
        .iter_mut()
        .find(|t| t.id == thread_id)
        .ok_or_else(|| StudioError::NotFound(format!("线索 '{thread_id}' 不存在")))?;

    let mut changed: Vec<&'static str> = Vec::new();

    if let Some(v) = title {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            return Err(StudioError::Config("线索标题不能为空".into()));
        }
        thread.title = trimmed.to_string();
        changed.push("title");
    }
    if let Some(v) = description {
        // 空串 = 清除描述
        thread.description = (!v.trim().is_empty()).then(|| v.trim().to_string());
        changed.push("description");
    }
    if let Some(v) = goal {
        // 空串 = 清除目标
        thread.goal = (!v.trim().is_empty()).then(|| v.trim().to_string());
        changed.push("goal");
    }
    if let Some(v) = priority {
        // 校验 priority 合法值
        if !matches!(v, "main" | "minor") {
            return Err(StudioError::Config(format!(
                "非法的优先级 '{v}'，应为 main / minor"
            )));
        }
        thread.priority = v.to_string();
        changed.push("priority");
    }
    if let Some(tags) = tags {
        thread.tags = tags.to_vec();
        changed.push("tags");
    }
    if let Some(v) = due_volume {
        // None=全书长线（清除），Some(n)=计划第 n 卷埋设（0 视为清除）
        thread.due_volume = v.filter(|n| *n > 0);
        changed.push("due_volume");
    }
    if let Some(v) = scope {
        // reader/空串 = 恢复明线（清除字段），pov = 暗线
        if !matches!(v.trim(), "pov" | "reader" | "") {
            return Err(StudioError::Config(format!(
                "非法的线索范围 '{}'，应为 pov / reader",
                v.trim()
            )));
        }
        thread.scope = (v.trim() == "pov").then(|| "pov".to_string());
        changed.push("scope");
    }

    file.save(&threads_path)?;
    Ok(changed)
}

/// 推进叙事线索的状态。
///
/// status 映射到对应的叙事锚点：
/// - `planted`  → planted_at = scene_id
/// - `revealed` → revealed_at = scene_id
/// - `resolved` → resolved_at = scene_id
/// - `abandoned`→ abandoned = true（忽略 scene_id）
///
/// 前向推进保留已有锚点（不回退），符合叙事历史记录语义。
/// planted/revealed/resolved 需要传 scene_id 作为叙事锚点。
pub fn advance_thread(
    paths: &ProjectPaths,
    thread_id: &str,
    status: &str,
    scene_id: Option<&str>,
) -> Result<&'static str, StudioError> {
    advance_threads(
        paths,
        &[(
            thread_id.to_string(),
            status.to_string(),
            scene_id.map(str::to_string),
        )],
    )
    .map(|mut v| v.remove(0))
}

/// 批量推进线索状态：一次读写 threads.toml（单条与批量共用）。
///
/// items 为 (thread_id, status, scene_id) 列表；任一条校验失败
/// （状态非法 / 缺锚点 / 回退 / 线索不存在）则整体报错，不部分落盘。
/// revealed/resolved 触发的 reader 联动知情在同一文件上统一补记。
pub fn advance_threads(
    paths: &ProjectPaths,
    items: &[(String, String, Option<String>)],
) -> Result<Vec<&'static str>, StudioError> {
    if items.is_empty() {
        return Err(StudioError::Config("advances 不能为空".to_string()));
    }
    let threads_path = paths.threads_toml();
    let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;

    let mut results = Vec::with_capacity(items.len());
    // (thread_id, scene) — revealed/resolved 需要联动 reader 知情的条目
    let mut reader_notes: Vec<(String, String)> = Vec::new();
    for (thread_id, status, scene_id) in items {
        let new_status = apply_thread_advance(&mut file, thread_id, status, scene_id.as_deref())?;
        if matches!(new_status, "revealed" | "resolved") {
            if let Some(anchor) = scene_id {
                let scene = if anchor.starts_with("sc_") {
                    Some(anchor.clone())
                } else if anchor.starts_with("f_") {
                    scene_of_fragment_id(paths, anchor)
                } else {
                    None
                };
                if let Some(scene) = scene {
                    reader_notes.push((thread_id.clone(), scene));
                }
            }
        }
        results.push(new_status);
    }

    // 揭示/收束时联动 reader（默认观察者）的知晓状态：自动置为 known。
    // 线索既已对读者揭开，逐章手工补 set_thread_knowledge(reader) 属于
    // 纯机械操作；角色层知情涉及逐人判断，保留手工维护。
    for (thread_id, scene) in &reader_notes {
        let _ = apply_thread_knowledge(&mut file, thread_id, "reader", "known", scene);
    }

    file.save(&threads_path)?;
    Ok(results)
}

/// 在已加载的线索文件上推进单条线索（校验 + 变更），不落盘。
fn apply_thread_advance(
    file: &mut ThreadsFile,
    thread_id: &str,
    status: &str,
    scene_id: Option<&str>,
) -> Result<&'static str, StudioError> {
    let normalized = match status {
        "planted" | "revealed" | "resolved" | "abandoned" => status,
        _ => {
            return Err(StudioError::Config(format!(
                "非法的线索状态 '{status}'，应为 planted / revealed / resolved / abandoned"
            )))
        }
    };

    // 非 abandoned 状态需要 scene_id 锚点
    if normalized != "abandoned" && scene_id.map(|s| s.is_empty()).unwrap_or(true) {
        return Err(StudioError::Config(format!(
            "推进到 '{normalized}' 状态需要提供 scene_id 锚点"
        )));
    }

    let thread = file
        .threads
        .iter_mut()
        .find(|t| t.id == thread_id)
        .ok_or_else(|| StudioError::NotFound(format!("线索 '{thread_id}' 不存在")))?;

    // 单向推进（与 set_chapter_outline_status 同语义）：回退直接报错，
    // 避免静默改写历史锚点（如 revealed 后重设 planted_at）
    let current = if thread.resolved_at.is_some() {
        "resolved"
    } else if thread.revealed_at.is_some() {
        "revealed"
    } else {
        "planted"
    };
    let rank = |st: &str| match st {
        "planted" => 0u8,
        "revealed" => 1,
        _ => 2,
    };
    if normalized != "abandoned" && rank(normalized) < rank(current) {
        return Err(StudioError::Config(format!(
            "线索状态只能单向推进，当前为 {current}，不能回退到 {normalized}"
        )));
    }

    let new_status: &'static str = match normalized {
        "planted" => {
            thread.planted_at = Some(scene_id.unwrap().to_string());
            "planted"
        }
        "revealed" => {
            thread.revealed_at = Some(scene_id.unwrap().to_string());
            "revealed"
        }
        "resolved" => {
            thread.resolved_at = Some(scene_id.unwrap().to_string());
            "resolved"
        }
        "abandoned" => {
            thread.abandoned = true;
            "abandoned"
        }
        // unreachable：上面已校验
        _ => unreachable!(),
    };

    Ok(new_status)
}

/// 删除叙事线索（按 id）。
///
/// 软删除：只删 thread 自身，悬空引用（如 outline.storyline.thread）由 compiler 诊断暴露。
pub fn delete_thread(paths: &ProjectPaths, thread_id: &str) -> Result<(), StudioError> {
    let threads_path = paths.threads_toml();
    let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;

    let before = file.threads.len();
    file.threads.retain(|t| t.id != thread_id);
    if file.threads.len() == before {
        return Err(StudioError::NotFound(format!("线索 '{thread_id}' 不存在")));
    }

    file.save(&threads_path)?;
    Ok(())
}

/// 比较两个 ObserverDef 是否相同（ObserverDef 未派生 PartialEq，手写比较）。
fn observer_matches(
    a: &story_project_format::threads_file::ObserverDef,
    b: &story_project_format::threads_file::ObserverDef,
) -> bool {
    use story_project_format::threads_file::ObserverDef;
    matches!(
        (a, b),
        (ObserverDef::Builtin(sa), ObserverDef::Builtin(sb)) if sa == sb
    ) || matches!(
        (a, b),
        (ObserverDef::Character { character: ca }, ObserverDef::Character { character: cb }) if ca == cb
    ) || matches!(
        (a, b),
        (ObserverDef::Organization { organization: oa }, ObserverDef::Organization { organization: ob }) if oa == ob
    )
}

/// 将原始 observer 字符串解析为 ObserverDef。
///
/// - `"reader"` / `"author"` / `"omniscient"` → Builtin
/// - `"c_XXXX"` → Character
/// - `"o_XXXX"` → Organization
fn parse_observer(s: &str) -> story_project_format::threads_file::ObserverDef {
    use story_project_format::threads_file::ObserverDef;
    if s.starts_with("c_") {
        ObserverDef::Character {
            character: s.to_string(),
        }
    } else if s.starts_with("o_") {
        ObserverDef::Organization {
            organization: s.to_string(),
        }
    } else {
        ObserverDef::Builtin(s.to_string())
    }
}

/// 设置线索的可见性记录。
///
/// 在指定场景为指定观察者记录知晓程度的变化（追加到时间线）。
/// 如果同观察者同场景已有记录，则覆盖（更新而非重复）。
///
/// - `observer`：原始字符串（`"reader"` / `"c_001"` / `"o_001"` 等）
/// - `state`：`unknown` / `suspected` / `known`
/// - `scene_id`：叙事锚点场景 ID
pub fn set_thread_knowledge(
    paths: &ProjectPaths,
    thread_id: &str,
    observer: &str,
    state: &str,
    scene_id: &str,
) -> Result<(), StudioError> {
    set_thread_knowledge_batch(
        paths,
        &[(
            thread_id.to_string(),
            observer.to_string(),
            state.to_string(),
            scene_id.to_string(),
        )],
    )
}

/// 批量记录线索可见性：一次读写 threads.toml（单条与批量共用）。
///
/// items 为 (thread_id, observer, state, scene_id) 列表；任一条失败
/// （state 非法 / 线索不存在）则整体报错，不部分落盘。
pub fn set_thread_knowledge_batch(
    paths: &ProjectPaths,
    items: &[(String, String, String, String)],
) -> Result<(), StudioError> {
    if items.is_empty() {
        return Err(StudioError::Config("records 不能为空".to_string()));
    }
    let threads_path = paths.threads_toml();
    let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;
    for (thread_id, observer, state, scene_id) in items {
        apply_thread_knowledge(&mut file, thread_id, observer, state, scene_id)?;
    }
    file.save(&threads_path)?;
    Ok(())
}

/// 删除线索的可见性记录。
///
/// - `observer`：原始字符串（`"reader"` / `"c_001"` / `"o_001"` 等）
/// - `scene_id`：`Some` 时只删该场景的时间线记录（删空后移除整条），
///   `None` 时删除该观察者的整条记录
///
/// 返回是否实际删除了内容（线索/观察者不存在或时间线无该场景时为 false）。
pub fn remove_thread_knowledge(
    paths: &ProjectPaths,
    thread_id: &str,
    observer: &str,
    scene_id: Option<&str>,
) -> Result<bool, StudioError> {
    let threads_path = paths.threads_toml();
    let mut file: ThreadsFile = ThreadsFile::load_or_default(&threads_path)?;

    let thread = file
        .threads
        .iter_mut()
        .find(|t| t.id == thread_id)
        .ok_or_else(|| StudioError::NotFound(format!("线索 '{thread_id}' 不存在")))?;

    let target = parse_observer(observer);
    let idx = thread
        .knowledge
        .iter()
        .position(|k| observer_matches(&k.observer, &target));
    let Some(idx) = idx else {
        return Ok(false);
    };

    let removed = match scene_id {
        None => {
            thread.knowledge.remove(idx);
            true
        }
        Some(scene) => {
            let timeline = &mut thread.knowledge[idx].state_timeline;
            let before = timeline.len();
            timeline.retain(|e| e.scene != scene);
            let removed = timeline.len() < before;
            if timeline.is_empty() {
                thread.knowledge.remove(idx);
            }
            removed
        }
    };

    if removed {
        file.save(&threads_path)?;
    }
    Ok(removed)
}

/// 在已加载的线索文件上记录一条可见性（校验 + 变更），不落盘。
fn apply_thread_knowledge(
    file: &mut ThreadsFile,
    thread_id: &str,
    observer: &str,
    state: &str,
    scene_id: &str,
) -> Result<(), StudioError> {
    use story_project_format::threads_file::{KnowledgeDef, StateTimelineEntry};

    // 校验 state 合法值
    if !matches!(state, "unknown" | "suspected" | "known") {
        return Err(StudioError::Config(format!(
            "非法的知晓程度 '{state}'，应为 unknown / suspected / known"
        )));
    }

    let target_observer = parse_observer(observer);

    let thread = file
        .threads
        .iter_mut()
        .find(|t| t.id == thread_id)
        .ok_or_else(|| StudioError::NotFound(format!("线索 '{thread_id}' 不存在")))?;

    // 查找已有的 knowledge 条目
    let entry_idx = thread
        .knowledge
        .iter()
        .position(|k| observer_matches(&k.observer, &target_observer));

    match entry_idx {
        Some(idx) => {
            // 已有条目：在同 scene 的记录上覆盖，否则追加
            let timeline = &mut thread.knowledge[idx].state_timeline;
            if let Some(existing) = timeline.iter_mut().find(|e| e.scene == scene_id) {
                existing.state = state.to_string();
            } else {
                timeline.push(StateTimelineEntry {
                    scene: scene_id.to_string(),
                    state: state.to_string(),
                });
            }
            // 按 scene 排序，保证时间线有序
            timeline.sort_by(|a, b| a.scene.cmp(&b.scene));
        }
        None => {
            // 新观察者：创建条目
            thread.knowledge.push(KnowledgeDef {
                observer: target_observer,
                state_timeline: vec![StateTimelineEntry {
                    scene: scene_id.to_string(),
                    state: state.to_string(),
                }],
            });
        }
    }

    Ok(())
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use story_project_format::init::init_project;

    /// 创建临时项目用于测试
    fn setup_test_project() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "test-novel").unwrap();
        tmp
    }

    #[test]
    fn create_and_delete_character() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 创建
        let id = create_entity(&paths, EntityKind::Character, "林风").unwrap();
        assert!(id.starts_with("c_"));
        let file_path = paths.characters_dir().join(format!("{id}.toml"));
        assert!(file_path.exists(), "角色文件应已创建");

        // 验证内容
        let content = std::fs::read_to_string(&file_path).unwrap();
        let entity = EntityFile::from_toml_str(&content).unwrap();
        assert_eq!(entity.display_name, "林风");
        assert!(entity.profile.is_some());

        // 删除
        delete_entity(&paths, &id).unwrap();
        assert!(!file_path.exists(), "角色文件应已删除");
    }

    #[test]
    fn delete_entity_cleans_relations_pointing_to_it() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 三个角色：A 删除，B/C 作为对端保留
        let a = create_entity(&paths, EntityKind::Character, "甲").unwrap();
        let b = create_entity(&paths, EntityKind::Character, "乙").unwrap();
        let c = create_entity(&paths, EntityKind::Character, "丙").unwrap();

        // A → B（A 作为 from）
        let r1 = add_relation(&paths, &a, &b, "mentor_of").unwrap();
        // C → A（A 作为 to）
        let r2 = add_relation(&paths, &c, &a, "rival_of").unwrap();
        // B → C（与 A 无关，应保留）
        let r3 = add_relation(&paths, &b, &c, "knows").unwrap();

        // 删除 A：以 A 为端点的两条边应被级联清理，B↔C 应保留
        delete_entity(&paths, &a).unwrap();

        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        let ids: Vec<&str> = file.relations.iter().map(|r| r.id.as_str()).collect();
        assert!(
            !ids.contains(&r1.as_str()),
            "以被删实体为 from 的关系应被清理"
        );
        assert!(
            !ids.contains(&r2.as_str()),
            "以被删实体为 to 的关系应被清理"
        );
        assert!(ids.contains(&r3.as_str()), "与被删实体无关的关系应保留");
    }

    // —— 时变关系（场景锚生效区间）与对称声明 ——
    #[test]
    fn add_relation_full_with_window_and_symmetric() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch, "场景二", None).unwrap();

        // 对称 + 生效区间：应产生成对边，各带窗口
        let ids = add_relation_full(
            &paths,
            &[RelationInput {
                from: "c_0001".into(),
                to: "c_0002".into(),
                relation: "rival_of".into(),
                valid_from_scene: Some(sc1.clone()),
                valid_until_scene: Some(sc2.clone()),
                symmetric: true,
            }],
        )
        .unwrap();
        assert_eq!(ids.len(), 2, "对称声明应创建成对边");

        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        let forward = file.relations.iter().find(|r| r.id == ids[0]).unwrap();
        let reverse = file.relations.iter().find(|r| r.id == ids[1]).unwrap();
        assert_eq!(forward.from, "c_0001");
        assert_eq!(reverse.from, "c_0002", "反向边方向应互换");
        for edge in [forward, reverse] {
            let valid = edge.valid.as_ref().expect("窗口应落盘");
            assert_eq!(
                valid.from.as_ref().unwrap().scene.as_deref(),
                Some(sc1.as_str())
            );
            assert_eq!(
                valid.until.as_ref().unwrap().scene.as_deref(),
                Some(sc2.as_str())
            );
        }

        // 孪生查找：正向边能找到反向边，反之亦然
        assert_eq!(
            find_symmetric_twin(&paths, &ids[0]).as_deref(),
            Some(ids[1].as_str())
        );
        assert_eq!(
            find_symmetric_twin(&paths, &ids[1]).as_deref(),
            Some(ids[0].as_str())
        );
    }

    #[test]
    fn add_relation_full_rejects_unknown_scene_anchor() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let result = add_relation_full(
            &paths,
            &[RelationInput {
                valid_from_scene: Some("sc_99_99".into()),
                ..RelationInput::simple("c_0001", "c_0002", "knows")
            }],
        );
        assert!(result.is_err(), "未知场景锚应整体拒绝");

        // 失败不落盘
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        assert!(file.relations.is_empty());
    }

    #[test]
    fn update_relation_valid_sets_and_clears_bounds() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch, "场景二", None).unwrap();

        let id = add_relation(&paths, "c_0001", "c_0002", "mentor_of").unwrap();

        // 设置起点
        update_relation_valid(&paths, &id, Some(Some(&sc1)), None).unwrap();
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        let edge = file.relations.iter().find(|r| r.id == id).unwrap();
        assert_eq!(
            edge.valid
                .as_ref()
                .unwrap()
                .from
                .as_ref()
                .unwrap()
                .scene
                .as_deref(),
            Some(sc1.as_str())
        );

        // 补终点
        update_relation_valid(&paths, &id, None, Some(Some(&sc2))).unwrap();
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        let edge = file.relations.iter().find(|r| r.id == id).unwrap();
        let valid = edge.valid.as_ref().unwrap();
        assert_eq!(
            valid.until.as_ref().unwrap().scene.as_deref(),
            Some(sc2.as_str())
        );

        // 清除终点 → 仅剩起点
        update_relation_valid(&paths, &id, None, Some(None)).unwrap();
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        let edge = file.relations.iter().find(|r| r.id == id).unwrap();
        let valid = edge.valid.as_ref().unwrap();
        assert!(valid.until.is_none());
        assert!(valid.from.is_some());

        // 两个边界都清空 → valid 整体移除（退回全时段）
        update_relation_valid(&paths, &id, Some(None), Some(None)).unwrap();
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        let edge = file.relations.iter().find(|r| r.id == id).unwrap();
        assert!(edge.valid.is_none(), "边界全清后 valid 应回到无窗口");
    }

    /// 回归：对称成对边只改一边时间窗，at_scene 过滤曾得到
    /// 「A 不再与 B 对峙、B 仍与 A 对峙」的破碎语义——现在应自动同步孪生边。
    #[test]
    fn update_relation_valid_syncs_symmetric_twin() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc2 = create_scene(&paths, &ch, "场景二", None).unwrap();

        let ids = add_relation_full(
            &paths,
            &[RelationInput {
                symmetric: true,
                ..RelationInput::simple("c_0001", "c_0002", "rival_of")
            }],
        )
        .unwrap();
        assert_eq!(ids.len(), 2, "对称声明应创建成对边");

        // 只对正向边设窗口：返回孪生 ID，且两边都落盘相同窗口
        let twin = update_relation_valid(&paths, &ids[0], None, Some(Some(&sc2))).unwrap();
        assert_eq!(
            twin.as_deref(),
            Some(ids[1].as_str()),
            "应返回同步的孪生边 ID"
        );
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        for id in &ids {
            let edge = file.relations.iter().find(|r| r.id == *id).unwrap();
            let valid = edge.valid.as_ref().expect("孪生边也应带窗口");
            assert_eq!(
                valid.until.as_ref().unwrap().scene.as_deref(),
                Some(sc2.as_str()),
                "边 {id} 的终点应同步"
            );
            assert!(valid.from.is_none());
        }

        // 清除窗口同样同步（成对退回全时段）
        let twin = update_relation_valid(&paths, &ids[1], None, Some(None)).unwrap();
        assert_eq!(twin.as_deref(), Some(ids[0].as_str()), "反向清除也应同步");
        let file: RelationsFile = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        for id in &ids {
            let edge = file.relations.iter().find(|r| r.id == *id).unwrap();
            assert!(edge.valid.is_none(), "边 {id} 应同步清除窗口");
        }
    }

    #[test]
    fn merge_entities_redirects_all_references() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 占位实体（凶手）与正式角色
        let placeholder = create_entity(&paths, EntityKind::Character, "九一真凶").unwrap();
        let real = create_entity(&paths, EntityKind::Character, "康明远").unwrap();
        let other = create_entity(&paths, EntityKind::Character, "沈屹").unwrap();

        // 片段锚点（placeholder appears + real mentioned → 合并后同实体去重保留 appears）
        let ch = create_chapter(&paths, "第一章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", Some(&real)).unwrap();
        let fid = create_fragment(&paths, &sc, "摆的人露出了马脚。康明远下令移交。").unwrap();
        set_fragment_anchor(&paths, &fid, &placeholder, "appears").unwrap();
        set_fragment_anchor(&paths, &fid, &real, "mentioned").unwrap();

        // 关系：other→placeholder、placeholder→real（合并后成自环应删除）
        add_relation(&paths, &other, &placeholder, "enemy_of").unwrap();
        add_relation(&paths, &placeholder, &real, "knows").unwrap();

        // 场景 POV 指向 placeholder
        let sc2 = create_scene(&paths, &ch, "场景二", Some(&placeholder)).unwrap();

        // 断言 subject（a_001）与 object 为实体引用的断言（a_002：other 持有 placeholder）
        let mut assertions = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        assertions.assertions.push(AssertionDef {
            id: "a_001".into(),
            subject: placeholder.clone(),
            predicate: "is".into(),
            object: toml::Value::String("真凶".into()),
            status: String::new(),
            extracted_by: String::new(),
            evidence: vec![],
            valid: None,
        });
        assertions.assertions.push(AssertionDef {
            id: "a_002".into(),
            subject: other.clone(),
            predicate: "holds".into(),
            object: toml::Value::String(placeholder.clone()),
            status: String::new(),
            extracted_by: String::new(),
            evidence: vec![],
            valid: None,
        });
        assertions.save(&paths.assertions_toml()).unwrap();

        // 线索：观察者为 placeholder
        let t_id = create_thread(&paths, "真凶线", "描述", "main", Some(&sc2), None, None).unwrap();
        let mut threads = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        threads.threads[0]
            .knowledge
            .push(story_project_format::threads_file::KnowledgeDef {
                observer: story_project_format::threads_file::ObserverDef::Character {
                    character: placeholder.clone(),
                },
                state_timeline: vec![],
            });
        threads.save(&paths.threads_toml()).unwrap();

        // 章节脉络 characters
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(ChapterOutlineDef {
            chapter_id: Some(ch.clone()),
            title: "第一章".into(),
            volume_order: 1,
            summary: None,
            goal: None,
            beats: vec![],
            characters: vec![placeholder.clone(), other.clone()],
            threads: vec![],
            scenes: vec![],
            hook: None,
            notes: None,
            status: "planned".into(),
        });
        save_chapters_file(&paths, &chapters).unwrap();

        // outline 弧线
        let mut outline = OutlineFile::load_or_default(&paths.outline_toml()).unwrap();
        outline
            .arcs
            .push(story_project_format::outline_file::ArcDef {
                character: placeholder.clone(),
                name: "真凶弧线".into(),
                stages: None,
                summary: None,
            });
        outline.save(&paths.outline_toml()).unwrap();

        // 未锚定指代台账 target
        let mut anchoring = AnchoringFile::load_or_default(&paths.anchoring_toml()).unwrap();
        anchoring.refs.push(UnresolvedRefDef {
            fragment_id: fid.clone(),
            quote: "摆的人".into(),
            hint: "疑似凶手".into(),
            status: "resolved".into(),
            target: Some(placeholder.clone()),
        });
        anchoring.save(&paths.anchoring_toml()).unwrap();

        // 执行合并
        let report = merge_entities(&paths, &placeholder, &real).unwrap();
        assert_eq!(report.anchors, 1);
        assert_eq!(report.relation_edges, 2);
        assert_eq!(report.self_loops_removed, 1);
        assert_eq!(report.assertions, 2);
        assert_eq!(report.povs, 1);
        assert_eq!(report.chapter_character_lists, 1);
        assert!(report.thread_refs >= 1);
        assert_eq!(report.outline_refs, 1);
        assert_eq!(report.unresolved_targets, 1);
        assert_eq!(report.aliases_absorbed, 1);

        // from 文件已删除；into 别名吸收了占位名
        assert!(!paths
            .characters_dir()
            .join(format!("{placeholder}.toml"))
            .exists());
        let real_content =
            std::fs::read_to_string(paths.characters_dir().join(format!("{real}.toml"))).unwrap();
        let real_entity = EntityFile::from_toml_str(&real_content).unwrap();
        assert!(real_entity.aliases.contains(&"九一真凶".to_string()));

        // 片段锚点：同实体去重且保留高优先级 role
        let frag =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{fid}.md"))).unwrap();
        assert!(frag.contains(&format!("entity: {real}")), "{frag}");
        assert!(frag.contains("role: appears"), "{frag}");
        assert!(!frag.contains(&placeholder), "{frag}");

        // 关系：other→real 保留；placeholder→real 合并后自环删除
        let relations = RelationsFile::load_or_default(&paths.relations_toml()).unwrap();
        assert_eq!(relations.relations.len(), 1);
        assert_eq!(relations.relations[0].from, other);
        assert_eq!(relations.relations[0].to, real);

        // POV / 断言 / 线索观察者 / 章节脉络 / outline / 台账全部改指
        let structure = load_structure(&paths).unwrap();
        assert_eq!(structure.scene[&sc2].pov.as_deref(), Some(real.as_str()));

        let assertions = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        assert_eq!(assertions.assertions[0].subject, real);
        let holds = assertions
            .assertions
            .iter()
            .find(|a| a.id == "a_002")
            .unwrap();
        assert_eq!(holds.object, toml::Value::String(real.clone()));

        let threads = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let t = threads.threads.iter().find(|t| t.id == t_id).unwrap();
        assert!(
            threads.threads.iter().all(|t| {
                t.knowledge.iter().all(|k| {
                    !matches!(
                        &k.observer,
                        story_project_format::threads_file::ObserverDef::Character { character }
                            if character == &placeholder
                    )
                })
            }),
            "observer 不应再引用被合并实体"
        );
        assert!(t.knowledge.len() >= 2);

        let chapters = load_chapters_file(&paths).unwrap();
        assert_eq!(chapters.chapters[0].characters, vec![other, real.clone()]);

        let outline = OutlineFile::load_or_default(&paths.outline_toml()).unwrap();
        assert_eq!(outline.arcs[0].character, real);

        let anchoring = AnchoringFile::load_or_default(&paths.anchoring_toml()).unwrap();
        assert_eq!(anchoring.refs[0].target.as_deref(), Some(real.as_str()));
    }

    /// 回归：merge 重定向断言后与目标既有 active 断言完全相同（subject+predicate+object），
    /// 曾成对生效——add 路径对完全相同断言自动跳过，merge 没走该逻辑。
    /// 现在去重：保留先出现者，后出现的置为 superseded，证据引用转移给保留者。
    #[test]
    fn merge_entities_dedupes_identical_assertions() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let from = create_entity(&paths, EntityKind::Character, "影子").unwrap();
        let into = create_entity(&paths, EntityKind::Character, "本尊").unwrap();
        create_chapter(&paths, "第一章").unwrap(); // 确保 structure.toml 存在（merge 会加载）

        let mut assertions = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        let mk = |id: &str, subject: &str, object: &str, evidence: Vec<&str>| AssertionDef {
            id: id.into(),
            subject: subject.into(),
            predicate: "located_at".into(),
            object: toml::Value::String(object.into()),
            status: String::new(),
            extracted_by: String::new(),
            evidence: evidence.into_iter().map(String::from).collect(),
            valid: None,
        };
        // 目标已有 located_at=l_0001；from 也有同款（带证据）→ 合并后只留一条 active
        assertions
            .assertions
            .push(mk("a_001", &into, "l_0001", vec![]));
        assertions
            .assertions
            .push(mk("a_002", &from, "l_0001", vec!["ev_0001"]));
        // 不重合的（object 不同）应保持 active
        assertions
            .assertions
            .push(mk("a_003", &from, "l_0002", vec![]));
        assertions.save(&paths.assertions_toml()).unwrap();

        let report = merge_entities(&paths, &from, &into).unwrap();
        assert_eq!(report.assertions_deduped, 1, "应去重 1 条完全相同的断言");

        let file = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        let get = |id: &str| file.assertions.iter().find(|a| a.id == id).unwrap();
        let a1 = get("a_001");
        assert_eq!(a1.status, "", "保留先出现的目标断言（ID 稳定）");
        assert_eq!(
            a1.evidence,
            vec!["ev_0001".to_string()],
            "重复项的证据应转移给保留者"
        );
        let a2 = get("a_002");
        assert_eq!(a2.status, "superseded", "重定向后的重复断言置为 superseded");
        assert_eq!(a2.subject, into, "重定向本身仍应完成");
        let a3 = get("a_003");
        assert_eq!(a3.status, "", "不重合的断言保持 active");
        assert_eq!(a3.subject, into);
    }

    #[test]
    fn merge_entities_rejects_same_or_cross_kind() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let a = create_entity(&paths, EntityKind::Character, "甲").unwrap();
        let b = create_entity(&paths, EntityKind::Character, "乙").unwrap();
        let loc = create_entity(&paths, EntityKind::Location, "某地").unwrap();

        assert!(merge_entities(&paths, &a, &a).is_err(), "相同实体不能合并");
        assert!(merge_entities(&paths, &a, &loc).is_err(), "跨类型不能合并");
        assert!(
            merge_entities(&paths, "c_9999", &b).is_err(),
            "不存在的实体应报错"
        );
    }

    #[test]
    fn resolve_create_with_profile_fields() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "第一章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let body = "摆的人沉默地放下了茶盏。";
        let fid = create_fragment(&paths, &sc_id, body).unwrap();
        sync_unresolved_refs(
            &paths,
            &fid,
            body,
            &[("摆的人".to_string(), "疑似新角色".to_string())],
        )
        .unwrap();

        let summary = resolve_unresolved_ref(
            &paths,
            &fid,
            "摆的人",
            "create",
            None,
            Some("九一真凶"),
            None,
            Some(&CharacterProfileInput {
                gender: Some("男".into()),
                occupation: Some("当铺朝奉".into()),
                background: Some("十年前欠下一笔命债".into()),
                ..Default::default()
            }),
        )
        .unwrap();
        assert!(summary.contains("档案字段已写入"), "{summary}");

        // 新档案一步带上了档案字段（初始项目无角色，目录里只有这一个文件）
        let mut files: Vec<_> = std::fs::read_dir(paths.characters_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
            .collect();
        assert_eq!(files.len(), 1, "应只建了一个角色");
        let content = std::fs::read_to_string(files.remove(0).path()).unwrap();
        let entity = EntityFile::from_toml_str(&content).unwrap();
        assert_eq!(entity.display_name, "九一真凶");
        let profile = entity.profile.unwrap();
        assert_eq!(profile.gender.as_deref(), Some("男"));
        assert_eq!(profile.occupation.as_deref(), Some("当铺朝奉"));
        assert_eq!(profile.background.as_deref(), Some("十年前欠下一笔命债"));
        assert!(profile.appearance.is_none(), "未提供的字段保持为空");
    }

    #[test]
    fn chapter_completion_hint_fires_when_all_scenes_written() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "第一章").unwrap();
        let sc1 = create_scene(&paths, &ch_id, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch_id, "场景二", None).unwrap();
        let f1 = create_fragment(&paths, &sc1, "第一场正文。").unwrap();

        // 场景二还没正文 → 不提示
        assert!(chapter_completion_hint(&paths, &f1).is_none());

        // 全部场景有正文、但章节脉络没有对应条目（无从标记）→ 不提示
        let f2 = create_fragment(&paths, &sc2, "第二场正文。").unwrap();
        assert!(chapter_completion_hint(&paths, &sc1).is_none());

        // 补上脉络条目 → 提示（含 index 与工具名）
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(ChapterOutlineDef {
            chapter_id: Some(ch_id.clone()),
            title: "第一章".into(),
            volume_order: 1,
            status: "planned".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &chapters).unwrap();
        let hint = chapter_completion_hint(&paths, &f2).expect("全部场景有正文且未完成时应提示");
        assert!(hint.contains("update_chapter_outline"), "{hint}");
        assert!(hint.contains("index=1"), "{hint}");

        // 已完成 → 不再提示
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters[0].status = "completed".into();
        save_chapters_file(&paths, &chapters).unwrap();
        assert!(chapter_completion_hint(&paths, &sc1).is_none());
    }

    #[test]
    fn chapter_completion_hint_suppressed_when_scenes_fewer_than_beats() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "第一章").unwrap();
        // 脉络带 3 个节拍，但作者逐场增建：目前只建了 1 个场景并写了正文。
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(ChapterOutlineDef {
            chapter_id: Some(ch_id.clone()),
            title: "第一章".into(),
            volume_order: 1,
            status: "planned".into(),
            beats: vec!["节拍一".into(), "节拍二".into(), "节拍三".into()],
            ..Default::default()
        });
        save_chapters_file(&paths, &chapters).unwrap();

        let sc1 = create_scene(&paths, &ch_id, "场景一", None).unwrap();
        let f1 = create_fragment(&paths, &sc1, "第一场正文。").unwrap();
        // 已有场景均有正文，但 1 < 3 节拍 → 不提示
        assert!(chapter_completion_hint(&paths, &f1).is_none());

        // 建齐 3 个场景且都有正文 → 提示
        let sc2 = create_scene(&paths, &ch_id, "场景二", None).unwrap();
        let sc3 = create_scene(&paths, &ch_id, "场景三", None).unwrap();
        assert!(chapter_completion_hint(&paths, &f1).is_none());
        create_fragment(&paths, &sc2, "第二场正文。").unwrap();
        create_fragment(&paths, &sc3, "第三场正文。").unwrap();
        assert!(chapter_completion_hint(&paths, &f1).is_some());
    }

    #[test]
    fn create_and_delete_location() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_entity(&paths, EntityKind::Location, "青江渡口").unwrap();
        assert!(id.starts_with("l_"));

        let content =
            std::fs::read_to_string(paths.locations_dir().join(format!("{id}.toml"))).unwrap();
        let entity = EntityFile::from_toml_str(&content).unwrap();
        assert_eq!(entity.display_name, "青江渡口");
        assert!(entity.geography.is_some());

        delete_entity(&paths, &id).unwrap();
    }

    #[test]
    fn create_and_delete_item() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_entity(&paths, EntityKind::Item, "寒霜剑").unwrap();
        assert!(id.starts_with("i_"));

        let content =
            std::fs::read_to_string(paths.items_dir().join(format!("{id}.toml"))).unwrap();
        let entity = EntityFile::from_toml_str(&content).unwrap();
        assert_eq!(entity.display_name, "寒霜剑");
        assert!(entity.item.is_some());

        delete_entity(&paths, &id).unwrap();
    }

    #[test]
    fn create_and_delete_organization() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_entity(&paths, EntityKind::Organization, "天机阁").unwrap();
        assert!(id.starts_with("o_"));

        let content =
            std::fs::read_to_string(paths.organizations_dir().join(format!("{id}.toml"))).unwrap();
        let entity = EntityFile::from_toml_str(&content).unwrap();
        assert_eq!(entity.display_name, "天机阁");
        assert!(entity.org.is_some());

        delete_entity(&paths, &id).unwrap();
    }

    #[test]
    fn delete_nonexistent_entity_fails() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let result = delete_entity(&paths, "c_9999");
        assert!(result.is_err());
    }

    #[test]
    fn create_chapter_and_verify_structure() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_chapter(&paths, "第一章 雨夜").unwrap();
        assert_eq!(id, "ch_01");

        let structure = load_structure(&paths).unwrap();
        assert!(structure.book.chapters.contains(&id));
        assert_eq!(structure.chapter[&id].title, "第一章 雨夜");
        assert!(structure.chapter[&id].scenes.is_empty());
    }

    #[test]
    fn rename_chapter_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_chapter(&paths, "旧标题").unwrap();
        rename_chapter(&paths, &id, "新标题").unwrap();

        let structure = load_structure(&paths).unwrap();
        assert_eq!(structure.chapter[&id].title, "新标题");
    }

    /// 回归：级联删除正文前必须留版本快照。
    ///
    /// 此前 scene / chapter 级联删除**完全不快照**（单个 `delete_fragment`
    /// 是快照的），一次误删章节就是不可逆的永久损失。同时锁定删除顺序：
    /// 先落盘结构、再删文件——反序在保存失败时会留下指向已删文件的悬空引用。
    #[test]
    fn cascade_delete_snapshots_fragments_before_removing() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "要被级联删掉的正文").unwrap();

        delete_scene(&paths, &sc_id).unwrap();

        // 文件已删、结构已摘引用
        assert!(!paths.fragments_dir().join(format!("{frag_id}.md")).exists());
        let structure = load_structure(&paths).unwrap();
        assert!(!structure.scene.contains_key(&sc_id));
        assert!(structure.chapter.contains_key(&ch_id), "章节本身不应被删");

        // 但正文可从版本历史找回：删除是可逆的
        let versions = crate::history::list_versions(&paths, &frag_id).unwrap();
        assert!(
            !versions.is_empty(),
            "级联删除前必须 force_snapshot，否则正文不可恢复"
        );
        let restored = crate::history::read_version(&paths, &frag_id, versions[0].timestamp)
            .expect("快照内容应可读回");
        assert!(
            restored.contains("要被级联删掉的正文"),
            "快照应包含被删正文，实得：{restored}"
        );
    }

    #[test]
    fn delete_chapter_cascades() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "片段正文").unwrap();

        // 确认文件存在
        assert!(paths.fragments_dir().join(format!("{frag_id}.md")).exists());

        // 删除章节应级联删除场景和片段
        delete_chapter(&paths, &ch_id).unwrap();

        let structure = load_structure(&paths).unwrap();
        assert!(!structure.book.chapters.contains(&ch_id));
        assert!(!structure.chapter.contains_key(&ch_id));
        assert!(!structure.scene.contains_key(&sc_id));
        assert!(
            !paths.fragments_dir().join(format!("{frag_id}.md")).exists(),
            "片段文件应被级联删除"
        );
    }

    #[test]
    fn delete_scene_clears_thread_anchors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let frag = create_fragment(&paths, &sc, "正文").unwrap();
        let keep_sc = create_scene(&paths, &ch, "保留场景", None).unwrap();

        // 两条线索：分别锚在被删场景与被删片段上；一条锚在保留场景（不动）
        let t1 = create_thread(&paths, "场景锚", "", "main", Some(&sc), None, None).unwrap();
        let t2 = create_thread(&paths, "片段锚", "", "minor", Some(&frag), None, None).unwrap();
        let t3 = create_thread(&paths, "保留锚", "", "minor", Some(&keep_sc), None, None).unwrap();

        let notes = delete_scene(&paths, &sc).unwrap();
        assert_eq!(notes.len(), 2, "场景锚与片段锚都应被清除: {notes:?}");
        assert!(notes
            .iter()
            .any(|n| n.contains("场景锚") && n.contains("埋设")));
        assert!(notes
            .iter()
            .any(|n| n.contains("片段锚") && n.contains("埋设")));

        let file = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let by_id = |id: &str| file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(by_id(&t1).planted_at, None);
        assert_eq!(by_id(&t2).planted_at, None);
        assert_eq!(by_id(&t3).planted_at.as_deref(), Some(keep_sc.as_str()));
    }

    #[test]
    fn delete_fragment_clears_thread_anchor() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let f1 = create_fragment(&paths, &sc, "片段一").unwrap();
        let f2 = create_fragment(&paths, &sc, "片段二").unwrap();

        let t1 = create_thread(&paths, "片段锚", "", "main", Some(&f1), None, None).unwrap();
        let t2 = create_thread(&paths, "不动锚", "", "minor", Some(&f2), None, None).unwrap();

        let notes = delete_fragment(&paths, &f1).unwrap();
        assert_eq!(notes.len(), 1, "只有指向被删片段的锚点应被清除: {notes:?}");
        assert!(notes[0].contains("片段锚"));

        let file = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let by_id = |id: &str| file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(by_id(&t1).planted_at, None);
        assert_eq!(by_id(&t2).planted_at.as_deref(), Some(f2.as_str()));
    }

    #[test]
    fn delete_chapter_clears_thread_anchors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let keep_ch = create_chapter(&paths, "保留章").unwrap();
        let keep_sc = create_scene(&paths, &keep_ch, "保留场景", None).unwrap();

        let t1 = create_thread(&paths, "被删锚", "", "main", Some(&sc), None, None).unwrap();
        let t2 = create_thread(&paths, "保留锚", "", "minor", Some(&keep_sc), None, None).unwrap();

        let outcome = delete_chapter(&paths, &ch).unwrap();
        assert_eq!(outcome.thread_notes.len(), 1);
        assert!(outcome.thread_notes[0].contains("被删锚"));

        let file = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let by_id = |id: &str| file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(by_id(&t1).planted_at, None);
        assert_eq!(by_id(&t2).planted_at.as_deref(), Some(keep_sc.as_str()));
    }

    #[test]
    fn create_scene_with_pov() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let char_id = create_entity(&paths, EntityKind::Character, "主角").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", Some(&char_id)).unwrap();

        let structure = load_structure(&paths).unwrap();
        let scene = &structure.scene[&sc_id];
        assert_eq!(scene.title.as_deref(), Some("场景"));
        assert_eq!(scene.pov.as_deref(), Some(char_id.as_str()));
    }

    #[test]
    fn delete_scene_cascades_fragments() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "内容").unwrap();

        assert!(paths.fragments_dir().join(format!("{frag_id}.md")).exists());

        delete_scene(&paths, &sc_id).unwrap();

        let structure = load_structure(&paths).unwrap();
        assert!(!structure.scene.contains_key(&sc_id));
        assert!(!structure.chapter[&ch_id].scenes.contains(&sc_id));
        assert!(
            !paths.fragments_dir().join(format!("{frag_id}.md")).exists(),
            "片段文件应被级联删除"
        );
    }

    #[test]
    fn create_and_delete_fragment() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "正文内容").unwrap();

        // 验证文件内容
        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{frag_id}.md"))).unwrap();
        assert!(content.contains("---\nid:"));
        assert!(content.contains("正文内容"));

        // 验证 structure 中关联
        let structure = load_structure(&paths).unwrap();
        assert!(structure.scene[&sc_id].fragments.contains(&frag_id));

        // 删除片段
        delete_fragment(&paths, &frag_id).unwrap();
        assert!(!paths.fragments_dir().join(format!("{frag_id}.md")).exists());

        // 验证 structure 中已移除
        let structure = load_structure(&paths).unwrap();
        assert!(!structure.scene[&sc_id].fragments.contains(&frag_id));
    }

    #[test]
    fn restore_deleted_fragment_reattaches_to_original_position() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "第一段").unwrap();
        let f2 = create_fragment(&paths, &sc_id, "第二段").unwrap();
        let f3 = create_fragment(&paths, &sc_id, "第三段").unwrap();

        // 删除中间片段：文件消失、引用移除、删除前强制留底 + tombstone
        delete_fragment(&paths, &f2).unwrap();
        let versions = crate::history::list_versions(&paths, &f2).unwrap();
        assert!(!versions.is_empty(), "删除前应强制留底版本快照");

        // 从版本历史恢复：文件重建，并挂回原场景原位置（bug 修复点：
        // 此前只重建文件，structure.toml 不含引用，成为阅读序外的孤儿）
        let outcome = crate::history::restore_version(&paths, &f2, versions[0].timestamp).unwrap();
        assert_eq!(outcome.body.trim(), "第二段");
        assert_eq!(
            outcome.reattach,
            crate::history::ReattachStatus::Reattached {
                scene_id: sc_id.clone(),
                position: 1
            }
        );
        assert!(paths.fragments_dir().join(format!("{f2}.md")).exists());
        let structure = load_structure(&paths).unwrap();
        assert_eq!(
            structure.scene[&sc_id].fragments,
            vec![f1.clone(), f2.clone(), f3.clone()],
            "应按删除前位置挂回，保持叙事顺序"
        );

        // tombstone 已清除：再次恢复同版本属于普通回滚，不重复插入
        let outcome = crate::history::restore_version(&paths, &f2, versions[0].timestamp).unwrap();
        assert_eq!(
            outcome.reattach,
            crate::history::ReattachStatus::AlreadyRegistered
        );
        let structure = load_structure(&paths).unwrap();
        assert_eq!(structure.scene[&sc_id].fragments.len(), 3);
    }

    #[test]
    fn restore_deleted_fragment_orphaned_when_scene_gone() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "正文").unwrap();

        delete_fragment(&paths, &f1).unwrap();
        delete_scene(&paths, &sc_id).unwrap(); // 原场景连同消失

        let versions = crate::history::list_versions(&paths, &f1).unwrap();
        let outcome = crate::history::restore_version(&paths, &f1, versions[0].timestamp).unwrap();
        assert_eq!(outcome.body.trim(), "正文");
        match outcome.reattach {
            crate::history::ReattachStatus::Orphaned { reason } => {
                assert!(reason.contains(&sc_id), "应说明原场景已不存在: {reason}");
            }
            other => panic!("原场景已删除时应为 Orphaned，实际 {other:?}"),
        }
        // 文件本身已恢复，不因挂不回去而失败
        assert!(paths.fragments_dir().join(format!("{f1}.md")).exists());
    }

    #[test]
    fn write_fragment_preserves_frontmatter() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "原始内容").unwrap();

        // 手动添加 frontmatter 扩展字段
        let frag_path = paths.fragments_dir().join(format!("{frag_id}.md"));
        let enhanced = format!(
            "---\nid: {frag_id}\nanchors:\n  - entity: c_0001\n    role: appears\n---\n\n原始内容\n"
        );
        std::fs::write(&frag_path, &enhanced).unwrap();

        // 覆盖正文
        write_fragment_text(&paths, &frag_id, "新正文").unwrap();

        let content = std::fs::read_to_string(&frag_path).unwrap();
        assert!(content.contains("anchors:"), "frontmatter 应被保留");
        assert!(content.contains("新正文"), "正文应已更新");
        assert!(!content.contains("原始内容"), "旧正文应已被替换");
    }

    #[test]
    fn append_fragment() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "第一段").unwrap();

        append_fragment_text(&paths, &frag_id, "第二段").unwrap();

        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{frag_id}.md"))).unwrap();
        assert!(content.contains("第一段"));
        assert!(content.contains("第二段"));
    }

    #[test]
    fn add_and_remove_evidence() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 先创建角色和片段（作为断言的 subject 和 evidence）
        let char_id = create_entity(&paths, EntityKind::Character, "角色").unwrap();
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "正文").unwrap();

        // 添加断言（带证据）——片段 ID 自动登记为 evidence.toml 条目
        let outcome = add_assertion(&paths, &char_id, "alive", "true", Some(&frag_id)).unwrap();
        let a_id = outcome.id;
        let ev_id = {
            let file: AssertionsFile =
                AssertionsFile::load_or_default(&paths.knowledge_dir().join("assertions.toml"))
                    .unwrap();
            file.assertions
                .iter()
                .find(|a| a.id == a_id)
                .unwrap()
                .evidence[0]
                .clone()
        };
        assert!(ev_id.starts_with("ev_"));

        // 验证：断言引用证据 ID（ev_XXXX），证据条目指向片段
        let path = paths.knowledge_dir().join("assertions.toml");
        let file: AssertionsFile = AssertionsFile::load_or_default(&path).unwrap();
        let a = file.assertions.iter().find(|a| a.id == a_id).unwrap();
        assert!(a.evidence.contains(&ev_id));
        assert!(!a.evidence.contains(&frag_id));
        let ev_file =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        assert!(ev_file
            .evidence
            .iter()
            .any(|e| e.id == ev_id && e.loc == frag_id));

        // 移除证据
        remove_evidence(&paths, &a_id, &frag_id).unwrap();

        let file: AssertionsFile = AssertionsFile::load_or_default(&path).unwrap();
        let a = file.assertions.iter().find(|a| a.id == a_id).unwrap();
        assert!(!a.evidence.contains(&ev_id));

        // 级联：证据条目不再被任何断言引用 → 一并删除，不留孤儿
        let ev_file =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        assert!(
            !ev_file.evidence.iter().any(|e| e.id == ev_id),
            "无主证据条目应级联删除"
        );
    }

    #[test]
    fn create_thread_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_thread(&paths, "伏笔", "测试描述", "main", None, None, None).unwrap();
        assert_eq!(id, "t_001");

        let path = paths.root().join("threads.toml");
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.title, "伏笔");
        assert_eq!(t.priority, "main");
    }

    #[test]
    fn update_thread_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_thread(&paths, "原标题", "原描述", "minor", None, None, None).unwrap();

        // 修改部分字段
        let changed = update_thread(
            &paths,
            &id,
            Some("新标题"),
            None,
            Some("击败反派"),
            Some("main"),
            Some(&["foreshadowing".into(), "identity".into()]),
            None,
            None,
        )
        .unwrap();
        assert_eq!(changed, vec!["title", "goal", "priority", "tags"]);

        let path = paths.threads_toml();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.title, "新标题");
        assert_eq!(t.description.as_deref(), Some("原描述")); // 未修改
        assert_eq!(t.goal.as_deref(), Some("击败反派"));
        assert_eq!(t.priority, "main");
        assert_eq!(t.tags, vec!["foreshadowing", "identity"]);

        // 非法 priority 被拒绝
        let err = update_thread(
            &paths,
            &id,
            None,
            None,
            None,
            Some("bogus"),
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));

        // 修改 description；goal 传空串 = 清除
        let changed = update_thread(
            &paths,
            &id,
            None,
            Some("  新描述  "),
            Some(""),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(changed, vec!["description", "goal"]);
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.description.as_deref(), Some("新描述"));
        assert_eq!(t.goal, None);

        // description 传空串 = 清除；title 空串被拒绝
        update_thread(&paths, &id, None, Some(""), None, None, None, None, None).unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(
            file.threads
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .description,
            None
        );
        let err =
            update_thread(&paths, &id, Some("  "), None, None, None, None, None, None).unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));

        // 不存在的线索
        let err = update_thread(
            &paths,
            "t_999",
            Some("x"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)));

        // due_volume 设置与清除
        update_thread(
            &paths,
            &id,
            None,
            None,
            None,
            None,
            None,
            Some(Some(2)),
            None,
        )
        .unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(
            file.threads.iter().find(|t| t.id == id).unwrap().due_volume,
            Some(2)
        );
        update_thread(&paths, &id, None, None, None, None, None, Some(None), None).unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(
            file.threads.iter().find(|t| t.id == id).unwrap().due_volume,
            None
        );

        // scope：pov = 暗线；reader/空串 = 恢复明线（字段清除）
        update_thread(&paths, &id, None, None, None, None, None, None, Some("pov")).unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(
            file.threads
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .scope
                .as_deref(),
            Some("pov")
        );
        update_thread(
            &paths,
            &id,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("reader"),
        )
        .unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(
            file.threads.iter().find(|t| t.id == id).unwrap().scope,
            None
        );
        // 非法值被拒绝
        let err = update_thread(
            &paths,
            &id,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("bogus"),
        )
        .unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));
    }

    #[test]
    fn advance_thread_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 创建时 planted_at = None（planned 状态）
        let id = create_thread(&paths, "伏笔", "测试", "main", None, None, None).unwrap();

        // planted → planted_at 被设置，保留之前的 None 不影响
        let s = advance_thread(&paths, &id, "planted", Some("sc_01_02")).unwrap();
        assert_eq!(s, "planted");

        // revealed → revealed_at 被设置，planted_at 保留
        let s = advance_thread(&paths, &id, "revealed", Some("sc_03_01")).unwrap();
        assert_eq!(s, "revealed");

        // resolved → resolved_at 被设置
        let s = advance_thread(&paths, &id, "resolved", Some("sc_05_03")).unwrap();
        assert_eq!(s, "resolved");

        let path = paths.threads_toml();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.planted_at.as_deref(), Some("sc_01_02"));
        assert_eq!(t.revealed_at.as_deref(), Some("sc_03_01"));
        assert_eq!(t.resolved_at.as_deref(), Some("sc_05_03"));

        // abandoned 独立标记（忽略 scene_id）
        let s = advance_thread(&paths, &id, "abandoned", None).unwrap();
        assert_eq!(s, "abandoned");
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert!(t.abandoned);
    }

    #[test]
    fn advance_thread_validates_status() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_thread(&paths, "伏笔", "测试", "minor", None, None, None).unwrap();

        // 非法 status
        let err = advance_thread(&paths, &id, "bogus", Some("sc_01")).unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));

        // 非 abandoned 缺少 scene_id
        let err = advance_thread(&paths, &id, "planted", None).unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));

        // 空 scene_id 也算缺失
        let err = advance_thread(&paths, &id, "resolved", Some("")).unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));

        // 不存在的线索
        let err = advance_thread(&paths, "t_999", "planted", Some("sc_01")).unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)));
    }

    #[test]
    fn advance_threads_and_knowledge_batch() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let t1 = create_thread(&paths, "真凶线", "描述", "main", None, None, None).unwrap();
        let t2 = create_thread(&paths, "旧案线", "描述", "minor", None, None, None).unwrap();

        // 批量推进：多条线索一次落盘
        let results = advance_threads(
            &paths,
            &[
                (t1.clone(), "revealed".into(), Some("sc_02_01".into())),
                (t2.clone(), "planted".into(), Some("sc_02_02".into())),
            ],
        )
        .unwrap();
        assert_eq!(results, vec!["revealed", "planted"]);

        let file: ThreadsFile = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let t = file.threads.iter().find(|t| t.id == t1).unwrap();
        assert_eq!(t.revealed_at.as_deref(), Some("sc_02_01"));
        // revealed 联动 reader 知情
        let reader = t
            .knowledge
            .iter()
            .find(|k| {
                matches!(
                    &k.observer,
                    story_project_format::threads_file::ObserverDef::Builtin(s) if s == "reader"
                )
            })
            .expect("revealed 应联动 reader 知情");
        assert!(reader
            .state_timeline
            .iter()
            .any(|e| e.scene == "sc_02_01" && e.state == "known"));

        // 批量可见性：多条记录一次落盘
        set_thread_knowledge_batch(
            &paths,
            &[
                (
                    t1.clone(),
                    "c_0001".into(),
                    "suspected".into(),
                    "sc_02_01".into(),
                ),
                (
                    t1.clone(),
                    "c_0002".into(),
                    "known".into(),
                    "sc_02_03".into(),
                ),
            ],
        )
        .unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let t = file.threads.iter().find(|t| t.id == t1).unwrap();
        assert_eq!(t.knowledge.len(), 3, "reader + c_0001 + c_0002");

        // 批量中任一条失败则整体不落盘
        let err = advance_threads(
            &paths,
            &[
                (t2.clone(), "revealed".into(), Some("sc_09_01".into())),
                ("t_999".into(), "planted".into(), Some("sc_09_02".into())),
            ],
        );
        assert!(err.is_err());
        let file: ThreadsFile = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let t2d = file.threads.iter().find(|t| t.id == t2).unwrap();
        assert!(t2d.revealed_at.is_none(), "批量失败时不应部分落盘");
    }

    #[test]
    fn delete_thread_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id1 = create_thread(&paths, "线索1", "描述", "main", None, None, None).unwrap();
        let id2 = create_thread(&paths, "线索2", "描述", "minor", None, None, None).unwrap();

        let path = paths.threads_toml();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(file.threads.len(), 2);

        // 删除 id1
        delete_thread(&paths, &id1).unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert_eq!(file.threads.len(), 1);
        assert!(file.threads.iter().all(|t| t.id != id1));

        // 删除不存在的
        let err = delete_thread(&paths, "t_999").unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)));

        // 删除剩余的，文件保留但为空列表
        delete_thread(&paths, &id2).unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        assert!(file.threads.is_empty());
    }

    #[test]
    fn set_thread_knowledge_works() {
        use story_project_format::threads_file::{ObserverDef, ThreadsFile};

        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = create_thread(&paths, "皇子身份", "秘密", "main", None, None, None).unwrap();
        let path = paths.threads_toml();

        // 1. 新观察者：reader 在 sc_01 开始怀疑
        set_thread_knowledge(&paths, &id, "reader", "suspected", "sc_01_02").unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.knowledge.len(), 1);
        assert!(matches!(&t.knowledge[0].observer, ObserverDef::Builtin(s) if s == "reader"));
        assert_eq!(t.knowledge[0].state_timeline.len(), 1);
        assert_eq!(t.knowledge[0].state_timeline[0].state, "suspected");

        // 2. 同观察者追加：reader 在 sc_05 变为 known
        set_thread_knowledge(&paths, &id, "reader", "known", "sc_05_03").unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.knowledge.len(), 1); // 仍只有 1 个观察者
        assert_eq!(t.knowledge[0].state_timeline.len(), 2); // 时间线有 2 条

        // 3. 覆盖同场景：reader 在 sc_01_02 改为 known
        set_thread_knowledge(&paths, &id, "reader", "known", "sc_01_02").unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.knowledge[0].state_timeline.len(), 2); // 不增加，覆盖
        let sc01 = t.knowledge[0]
            .state_timeline
            .iter()
            .find(|e| e.scene == "sc_01_02")
            .unwrap();
        assert_eq!(sc01.state, "known"); // 已更新

        // 4. 新观察者：角色 c_001 从一开始就知道
        set_thread_knowledge(&paths, &id, "c_001", "known", "sc_01_02").unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.knowledge.len(), 2); // 2 个观察者
        assert!(
            matches!(&t.knowledge[1].observer, ObserverDef::Character { character } if character == "c_001")
        );

        // 5. 非法 state 被拒绝
        let err = set_thread_knowledge(&paths, &id, "reader", "bogus", "sc_01").unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));

        // 6. 不存在的线索
        let err = set_thread_knowledge(&paths, "t_999", "reader", "known", "sc_01").unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)));

        // 7. 删除单点：reader 在 sc_01_02 的记录（时间线还剩 sc_05_03）
        let removed = remove_thread_knowledge(&paths, &id, "reader", Some("sc_01_02")).unwrap();
        assert!(removed);
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.knowledge.len(), 2);
        assert_eq!(t.knowledge[0].state_timeline.len(), 1);
        assert_eq!(t.knowledge[0].state_timeline[0].scene, "sc_05_03");

        // 8. 删空时间线后移除整条：reader 只剩一条，删掉后整条消失
        remove_thread_knowledge(&paths, &id, "reader", Some("sc_05_03")).unwrap();
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.knowledge.len(), 1); // 只剩 c_001

        // 9. 删除整条：不传 scene_id
        let removed = remove_thread_knowledge(&paths, &id, "c_001", None).unwrap();
        assert!(removed);
        let file: ThreadsFile = ThreadsFile::load_or_default(&path).unwrap();
        let t = file.threads.iter().find(|t| t.id == id).unwrap();
        assert!(t.knowledge.is_empty());

        // 10. 观察者/场景不存在 → false，不报错
        assert!(!remove_thread_knowledge(&paths, &id, "reader", None).unwrap());
        assert!(!remove_thread_knowledge(&paths, &id, "c_001", Some("sc_01")).unwrap());

        // 11. 不存在的线索
        let err = remove_thread_knowledge(&paths, "t_999", "reader", None).unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)));
    }

    #[test]
    fn entity_kind_from_id() {
        assert_eq!(
            EntityKind::from_id("c_0001").unwrap(),
            EntityKind::Character
        );
        assert_eq!(EntityKind::from_id("l_0001").unwrap(), EntityKind::Location);
        assert_eq!(EntityKind::from_id("i_0001").unwrap(), EntityKind::Item);
        assert_eq!(
            EntityKind::from_id("o_0001").unwrap(),
            EntityKind::Organization
        );
        assert!(EntityKind::from_id("x_0001").is_err());
    }

    #[test]
    fn entity_kind_roundtrip() {
        for kind in [
            EntityKind::Character,
            EntityKind::Location,
            EntityKind::Item,
            EntityKind::Organization,
        ] {
            assert_eq!(EntityKind::from_type_str(kind.type_str()).unwrap(), kind);
        }
    }

    #[test]
    fn sequential_entity_ids() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id1 = create_entity(&paths, EntityKind::Character, "A").unwrap();
        let id2 = create_entity(&paths, EntityKind::Character, "B").unwrap();

        assert_ne!(id1, id2, "连续创建的 ID 应不同");

        // 解析十六进制编号验证递增
        let n1 = u32::from_str_radix(&id1[2..], 16).unwrap();
        let n2 = u32::from_str_radix(&id2[2..], 16).unwrap();
        assert_eq!(n2, n1 + 1);
    }

    #[test]
    fn delete_assertion_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id1 = add_assertion(&paths, "c_0001", "alive", "true", None)
            .unwrap()
            .id;
        let id2 = add_assertion(&paths, "c_0001", "age", "25", None)
            .unwrap()
            .id;
        assert!(id1.starts_with("a_"));
        assert!(id2.starts_with("a_"));

        // 删除第一条
        delete_assertion(&paths, &id1).unwrap();

        // 验证只剩 id2
        let assertions_path = paths.knowledge_dir().join("assertions.toml");
        let file = AssertionsFile::load_or_default(&assertions_path).unwrap();
        assert_eq!(file.assertions.len(), 1);
        assert_eq!(file.assertions[0].id, id2);
    }

    /// 回归：删除断言应级联清理不再被引用的证据条目（曾留下孤儿 ev_XXXX，
    /// 编译器不报、repair 不清、无工具可删）；被其他断言共享的证据保留。
    #[test]
    fn delete_assertion_cascades_orphan_evidence() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 一个证据片段
        let ch = create_chapter(&paths, "第一章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc, "他坐在灯下数着铜币，一共九枚。").unwrap();
        let ev = register_evidence(&paths, &fid).unwrap();

        // 两条断言共享同一证据，第三条不带证据
        let a1 = add_assertion(&paths, "c_0001", "status", "在逃", Some(&fid))
            .unwrap()
            .id;
        let a2 = add_assertion(&paths, "c_0001", "holds", "i_0001", Some(&fid))
            .unwrap()
            .id;
        let a3 = add_assertion(&paths, "c_0001", "alive", "true", None)
            .unwrap()
            .id;
        let assertions = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        assert!(
            assertions
                .assertions
                .iter()
                .take(2)
                .all(|a| a.evidence == vec![ev.clone()]),
            "两条断言应共享同一证据条目（按片段登记复用）"
        );

        // 删第一条：证据仍被 a2 引用 → 不级联
        let cascaded = delete_assertion(&paths, &a1).unwrap();
        assert!(cascaded.is_empty(), "共享证据不应被级联删除");
        let evidence =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        assert!(
            evidence.evidence.iter().any(|e| e.id == ev),
            "共享证据应保留"
        );

        // 删 a2：证据不再被任何断言引用 → 级联删除
        let cascaded = delete_assertion(&paths, &a2).unwrap();
        assert_eq!(cascaded, vec![ev.clone()], "独占证据应一并删除");
        let evidence =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        assert!(evidence.evidence.is_empty(), "evidence.toml 不应留孤儿条目");

        // 无证据断言删除返回空
        assert!(delete_assertion(&paths, &a3).unwrap().is_empty());
    }

    /// repair_project 兜底：手工编辑等留下的孤儿证据（无断言引用）应被清理
    #[test]
    fn repair_project_removes_orphan_evidence() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch = create_chapter(&paths, "第一章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc, "他数着铜币，一共九枚。").unwrap();
        let ev_used = register_evidence(&paths, &fid).unwrap();
        add_assertion(&paths, "c_0001", "status", "在逃", Some(&fid)).unwrap();

        // 手工塞一条无主证据
        let evidence_path = paths.knowledge_dir().join("evidence.toml");
        let mut evidence = EvidenceFile::load_or_default(&evidence_path).unwrap();
        evidence.evidence.push(EvidenceDef {
            id: "ev_0999".into(),
            loc: fid.clone(),
            quote: "过时摘录".into(),
            quote_mid: None,
            quote_tail: None,
            source: "manual".into(),
        });
        evidence.save(&evidence_path).unwrap();

        let report = repair_project(paths.root()).unwrap();
        assert_eq!(report.evidence_orphans_removed, vec!["ev_0999".to_string()]);
        let evidence = EvidenceFile::load_or_default(&evidence_path).unwrap();
        assert!(
            evidence.evidence.iter().any(|e| e.id == ev_used),
            "被引用的证据保留"
        );
        assert!(
            !evidence.evidence.iter().any(|e| e.id == "ev_0999"),
            "孤儿证据清除"
        );
    }

    #[test]
    fn delete_nonexistent_assertion_fails() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let result = delete_assertion(&paths, "a_9999");
        assert!(result.is_err());
    }

    #[test]
    fn set_assertion_status_works() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = add_assertion(&paths, "c_0001", "alive", "true", None)
            .unwrap()
            .id;

        set_assertion_status(&paths, &id, "contradicted").unwrap();

        // 验证状态已更新
        let assertions_path = paths.knowledge_dir().join("assertions.toml");
        let file = AssertionsFile::load_or_default(&assertions_path).unwrap();
        let assertion = file.assertions.iter().find(|a| a.id == id).unwrap();
        assert_eq!(assertion.status, "contradicted");
    }

    #[test]
    fn set_assertion_status_rejects_invalid_status() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = add_assertion(&paths, "c_0001", "alive", "true", None)
            .unwrap()
            .id;

        let result = set_assertion_status(&paths, &id, "deleted");
        assert!(result.is_err());
    }

    // —— update_assertion（原地更新）——

    #[test]
    fn update_assertion_edits_in_place() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = add_assertion(&paths, "c_0001", "age", "25", None)
            .unwrap()
            .id;
        let outcome = update_assertion(&paths, &id, "c_0001", "age", "26", None).unwrap();

        assert_eq!(outcome.id, id, "原地更新不改 ID");
        assert!(!outcome.deduplicated);
        assert!(outcome.superseded.is_empty());

        let file = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        assert_eq!(file.assertions.len(), 1, "更新不应新增条目");
        let a = &file.assertions[0];
        assert_eq!(a.object, toml::Value::Integer(26), "age 仍按整数转换");
        assert_eq!(a.status, "active");
        assert_eq!(a.extracted_by, "manual");
    }

    /// 编辑 active 时变断言：同主体同谓词的其他 active 自动废弃；
    /// 编辑 superseded 历史条目则不影响任何 active 断言。
    #[test]
    fn update_assertion_supersede_semantics() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // a1 老宅 → 被 a2 集市取代；手动恢复 a1 制造两条 active 并存
        let a1 = add_assertion(&paths, "c_0001", "located_at", "l_0001", None)
            .unwrap()
            .id;
        let a2 = add_assertion(&paths, "c_0001", "located_at", "l_0002", None)
            .unwrap()
            .id;
        set_assertion_status(&paths, &a1, "active").unwrap();

        // 编辑 a1：a2（其他 active）应自动废弃
        let outcome =
            update_assertion(&paths, &a1, "c_0001", "located_at", "l_0003", None).unwrap();
        assert_eq!(outcome.superseded, vec![a2.clone()]);

        let file = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        let get = |id: &str| file.assertions.iter().find(|a| a.id == id).unwrap();
        assert_eq!(get(&a1).object, toml::Value::String("l_0003".into()));
        assert_eq!(get(&a2).status, "superseded");

        // 编辑 superseded 的 a2（历史纠错）：active 的 a1 不受影响
        let outcome =
            update_assertion(&paths, &a2, "c_0001", "located_at", "l_0009", None).unwrap();
        assert!(outcome.superseded.is_empty(), "编辑历史条目不应动 active");
        let file = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        let get = |id: &str| file.assertions.iter().find(|a| a.id == id).unwrap();
        assert_eq!(get(&a1).status, "active");
        assert_eq!(get(&a2).object, toml::Value::String("l_0009".into()));
    }

    /// 证据语义：不传保留原证据；传片段登记/复用并追加（去重）
    #[test]
    fn update_assertion_evidence_keep_and_append() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch = create_chapter(&paths, "第一章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let f1 = create_fragment(&paths, &sc, "他坐在灯下数着铜币，一共九枚。").unwrap();
        let f2 = create_fragment(&paths, &sc, "翌日他渡江南下，踪迹全无。").unwrap();

        let id = add_assertion(&paths, "c_0001", "status", "在逃", Some(&f1))
            .unwrap()
            .id;
        let ev1 = register_evidence(&paths, &f1).unwrap();

        // 不传证据：保留
        update_assertion(&paths, &id, "c_0001", "status", "潜逃", None).unwrap();
        let file = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        assert_eq!(
            file.assertions[0].evidence,
            vec![ev1.clone()],
            "None 不应清掉既有证据"
        );

        // 传另一片段：追加；传同片段：去重不重复
        update_assertion(&paths, &id, "c_0001", "status", "潜逃", Some(&f2)).unwrap();
        update_assertion(&paths, &id, "c_0001", "status", "潜逃", Some(&f1)).unwrap();
        let file = AssertionsFile::load_or_default(&paths.assertions_toml()).unwrap();
        assert_eq!(
            file.assertions[0].evidence.len(),
            2,
            "两条片段各一条，不重复"
        );
    }

    #[test]
    fn update_nonexistent_assertion_fails() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let result = update_assertion(&paths, "a_9999", "c_0001", "alive", "true", None);
        assert!(result.is_err());
    }

    // —— add_assertion 数据一致性（自动取代 / 查重 / 证据登记）——

    #[test]
    fn add_assertion_supersedes_stale_state() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let first = add_assertion(&paths, "c_0001", "located_at", "l_0001", None).unwrap();
        let second = add_assertion(&paths, "c_0001", "located_at", "l_0002", None).unwrap();

        assert!(!second.deduplicated);
        assert_eq!(second.superseded, vec![first.id.clone()]);

        let file = AssertionsFile::load_or_default(&paths.knowledge_dir().join("assertions.toml"))
            .unwrap();
        let old = file.assertions.iter().find(|a| a.id == first.id).unwrap();
        assert_eq!(old.status, "superseded");
        let new = file.assertions.iter().find(|a| a.id == second.id).unwrap();
        assert_eq!(new.status, "active");
        assert_eq!(new.object, toml::Value::String("l_0002".into()));
    }

    #[test]
    fn add_assertion_does_not_supersede_accumulating_predicates() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // holds 可多值共存：不应被取代
        let first = add_assertion(&paths, "c_0001", "holds", "i_0001", None).unwrap();
        let second = add_assertion(&paths, "c_0001", "holds", "i_0002", None).unwrap();

        assert!(second.superseded.is_empty());
        let file = AssertionsFile::load_or_default(&paths.knowledge_dir().join("assertions.toml"))
            .unwrap();
        let old = file.assertions.iter().find(|a| a.id == first.id).unwrap();
        assert_eq!(old.status, "active");
    }

    #[test]
    fn add_assertion_deduplicates_identical() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let first = add_assertion(&paths, "c_0001", "located_at", "l_0001", None).unwrap();
        let again = add_assertion(&paths, "c_0001", "located_at", "l_0001", None).unwrap();

        assert!(again.deduplicated);
        assert_eq!(again.id, first.id);

        let file = AssertionsFile::load_or_default(&paths.knowledge_dir().join("assertions.toml"))
            .unwrap();
        assert_eq!(
            file.assertions
                .iter()
                .filter(|a| a.subject == "c_0001" && a.predicate == "located_at")
                .count(),
            1
        );
    }

    #[test]
    fn add_assertion_rejects_missing_evidence_fragment() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let result = add_assertion(&paths, "c_0001", "alive", "true", Some("f_9999"));
        assert!(result.is_err());
    }

    #[test]
    fn add_assertion_windowed_persists_scene_bounds() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch, "场景二", None).unwrap();

        let outcome = add_assertion_windowed(
            &paths,
            "c_0001",
            "identity",
            "学徒",
            None,
            Some(&sc1),
            Some(&sc2),
        )
        .unwrap();
        assert!(!outcome.deduplicated);

        let file = AssertionsFile::load_or_default(&paths.knowledge_dir().join("assertions.toml"))
            .unwrap();
        let a = file.assertions.iter().find(|a| a.id == outcome.id).unwrap();
        let valid = a.valid.as_ref().expect("窗口应落盘");
        assert_eq!(
            valid.from.as_ref().unwrap().scene.as_deref(),
            Some(sc1.as_str())
        );
        assert_eq!(
            valid.until.as_ref().unwrap().scene.as_deref(),
            Some(sc2.as_str())
        );

        // 未知场景锚 → 整体拒绝
        assert!(add_assertion_windowed(
            &paths,
            "c_0001",
            "identity",
            "学徒",
            None,
            Some("sc_99_99"),
            None,
        )
        .is_err());
    }

    #[test]
    fn register_evidence_stores_quote_excerpt() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let fid =
            create_fragment(&paths, &sc, "林风推门而入，尘土簌簌落下。\n他环顾四周。").unwrap();

        add_assertion(&paths, "c_0001", "located_at", "l_0001", Some(&fid)).unwrap();

        let file =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        let ev = file.evidence.iter().find(|e| e.loc == fid).unwrap();
        assert!(
            ev.quote.starts_with("林风推门而入"),
            "登记证据应摘录正文开头，实际: '{}'",
            ev.quote
        );
        assert_eq!(ev.quote, "林风推门而入，尘土簌簌落下。 他环顾四周。");
    }

    /// 回归：长正文（>80 字）的摘录不得追加省略号——'…' 不会出现在正文里，
    /// 带上它会让漂移比对的 contains 恒 false，每个长片段登记证据后必误报。
    #[test]
    fn evidence_excerpt_of_long_body_has_no_ellipsis() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let long_body = "夜雨敲在瓦上".repeat(20); // 120 字
        let fid = create_fragment(&paths, &sc, &long_body).unwrap();

        add_assertion(&paths, "c_0001", "located_at", "l_0001", Some(&fid)).unwrap();

        let file =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        let ev = file.evidence.iter().find(|e| e.loc == fid).unwrap();
        assert!(!ev.quote.contains('…'), "摘录不得含省略号: '{}'", ev.quote);
        assert_eq!(ev.quote.chars().count(), 80, "摘录应为 80 字上限");
        // 摘录必须是正文的子串（去空白口径），否则漂移比对必失败
        let body_flat: String = long_body.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            body_flat.contains(&ev.quote.replace(' ', "")),
            "摘录应为正文前 80 字"
        );
    }

    #[test]
    fn refresh_evidence_reanchors_quote_after_edit() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc, "旧正文开头，即将被改写。").unwrap();
        add_assertion(&paths, "c_0001", "located_at", "l_0001", Some(&fid)).unwrap();

        // 正文被合理编辑
        write_fragment_text_source(
            &paths,
            &fid,
            "崭新的正文开头，事实依据未变。",
            crate::stats::WriteSource::Ai,
        )
        .unwrap();

        // 按 fragment_id 刷新：摘录基线应更新为新正文
        let refreshed = refresh_evidence(&paths, None, Some(&fid)).unwrap();
        assert_eq!(refreshed.len(), 1);
        let file =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        assert_eq!(file.evidence[0].quote, "崭新的正文开头，事实依据未变。");

        // 无参数 → 报错；不存在的 id → 报错
        assert!(refresh_evidence(&paths, None, None).is_err());
        assert!(refresh_evidence(&paths, Some("ev_9999"), None).is_err());
    }

    /// 回归：漂移检测三点采样。只靠开头摘录时，长片段尾段的改写完全无感
    /// （头段毫发无损、证据"名存实亡"无人知晓）——中/尾采样后必须拦下。
    #[test]
    fn evidence_drift_detects_tail_edits_on_long_fragments() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        // 长正文：头/中/尾三段采样互不重叠（>120 字）
        let head = "开头的雨下了整夜，青石巷的路灯在水洼里碎成一片昏黄。";
        let mid = "中段他提着灯走过长巷，伞骨上的水珠一颗一颗坠下来，巷口的猫竖起了耳朵。";
        let tail = "结尾他推开门，炉火还温着，桌上留着半盏凉透的茶与一张字条。";
        let body = format!("{head}{mid}{tail}");
        let fid = create_fragment(&paths, &sc, &body).unwrap();
        add_assertion(&paths, "c_0001", "located_at", "l_0001", Some(&fid)).unwrap();

        // 采样落盘核验：三段摘录互不相同且都非空
        let file =
            EvidenceFile::load_or_default(&paths.knowledge_dir().join("evidence.toml")).unwrap();
        let ev = &file.evidence[0];
        assert!(!ev.quote.is_empty());
        let m = ev.quote_mid.as_deref().unwrap();
        let t = ev.quote_tail.as_deref().unwrap();
        assert!(!m.is_empty() && !t.is_empty());
        assert_ne!(ev.quote, m);
        assert_ne!(m, t);

        // 只改尾段（头段完好）：漂移必须报（旧逻辑只看开头、漏检）
        write_fragment_text_source(
            &paths,
            &fid,
            &format!("{head}{mid}结尾门被撞开，一群官差举着火把冲了进来。"),
            crate::stats::WriteSource::Ai,
        )
        .unwrap();
        let note = evidence_usage_note(&paths, &fid, false);
        assert!(note.is_some(), "尾段改写应触发证据漂移提示");

        // 只改中段：同样必须报
        write_fragment_text_source(
            &paths,
            &fid,
            &format!("{head}中段巷子里空无一人，灯也灭了。{tail}"),
            crate::stats::WriteSource::Ai,
        )
        .unwrap();
        let note = evidence_usage_note(&paths, &fid, false);
        assert!(note.is_some(), "中段改写应触发证据漂移提示");

        // 刷新基线后恢复安静
        refresh_evidence(&paths, None, Some(&fid)).unwrap();
        let note = evidence_usage_note(&paths, &fid, false);
        assert!(note.is_none(), "刷新基线后不应再提示");
    }

    #[test]
    fn evidence_usage_note_reports_active_assertions_only() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc, "正文内容。").unwrap();
        let other = create_fragment(&paths, &sc, "无关片段。").unwrap();

        let a1 = add_assertion(&paths, "c_0001", "located_at", "l_0001", Some(&fid)).unwrap();
        let a2 = add_assertion(&paths, "c_0001", "alive", "true", Some(&fid)).unwrap();
        // a2 置为 superseded：不应出现在提示里
        set_assertion_status(&paths, &a2.id, "superseded").unwrap();

        // 摘录仍包含于正文（未改动）→ 润色级提示应静默
        assert!(
            evidence_usage_note(&paths, &fid, false).is_none(),
            "正文未变时不应提示"
        );

        // 正文改写、摘录不再包含 → 才提示
        write_fragment_text_source(
            &paths,
            &fid,
            "完全不同的新正文，旧事实不复存在。",
            crate::stats::WriteSource::Ai,
        )
        .unwrap();
        let note = evidence_usage_note(&paths, &fid, false).expect("摘录偏离后应有提示");
        assert!(note.contains(&a1.id), "提示应包含 active 断言 id: {note}");
        assert!(
            !note.contains(&a2.id),
            "提示不应包含 superseded 断言: {note}"
        );
        assert!(note.contains("偏离"), "应说明摘录已偏离: {note}");

        let removed_note = evidence_usage_note(&paths, &fid, true).expect("删除场景应有提示");
        assert!(
            removed_note.contains("悬空"),
            "删除提示应说明证据悬空: {removed_note}"
        );

        // 无关片段：无证据登记 → 无提示
        assert!(evidence_usage_note(&paths, &other, false).is_none());
    }

    // —— 写入路径剥离模型复读 frontmatter / repair_project ——

    #[test]
    fn create_fragment_strips_echoed_frontmatter() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();

        // 模型复读的 YAML 块（前带空行）
        let text = "\n---\nanchors:\n  - 沈砚之\n---\n\n他没有应声。";
        let fid = create_fragment(&paths, &sc_id, text).unwrap();

        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{fid}.md"))).unwrap();
        assert_eq!(
            content.matches("---").count(),
            2,
            "只应有一层 frontmatter: {content}"
        );
        assert!(!content.contains("沈砚之"), "复读块不应残留: {content}");
        assert!(content.contains("他没有应声。"));
    }

    #[test]
    fn repair_project_cleans_dirty_fragments_and_evidence() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let char_id = create_entity(&paths, EntityKind::Character, "角色").unwrap();
        let frag_id = create_fragment(&paths, &sc_id, "干净正文。").unwrap();

        // —— 构造脏片段：正文前叠残留 YAML 块 ——
        let frag_path = paths.fragments_dir().join(format!("{frag_id}.md"));
        let dirty =
            format!("---\nid: {frag_id}\n---\n\n---\nanchors:\n  - 沈砚之\n---\n\n干净正文。\n");
        std::fs::write(&frag_path, dirty).unwrap();

        // —— 构造旧格式断言：evidence 直接存片段 ID ——
        let assertions_path = paths.knowledge_dir().join("assertions.toml");
        std::fs::create_dir_all(paths.knowledge_dir()).unwrap();
        std::fs::write(
            &assertions_path,
            format!(
                "[[assertion]]\nid = \"a_0001\"\nsubject = \"{char_id}\"\npredicate = \"alive\"\nobject = true\nstatus = \"active\"\nextracted_by = \"manual\"\nevidence = [\"{frag_id}\"]\n"
            ),
        )
        .unwrap();

        // —— 修复 ——
        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(report.fragments_cleaned, vec![frag_id.clone()]);
        assert_eq!(report.assertions_fixed, 1);
        assert_eq!(report.evidence_skipped, 0);

        // 片段已清洗
        let content = std::fs::read_to_string(&frag_path).unwrap();
        assert_eq!(
            content.matches("---").count(),
            2,
            "清洗后只应有一层 frontmatter: {content}"
        );
        assert!(content.contains("干净正文。"));

        // 断言证据已重建为 ev_ ID
        let file = AssertionsFile::load_or_default(&assertions_path).unwrap();
        let ev = &file.assertions[0].evidence;
        assert_eq!(ev.len(), 1);
        assert!(ev[0].starts_with("ev_"), "应为证据 ID: {ev:?}");

        // 幂等：再跑一遍无变化
        let report2 = repair_project(tmp.path()).unwrap();
        assert!(report2.fragments_cleaned.is_empty());
        assert_eq!(report2.assertions_fixed, 0);
    }

    // —— create_thread 自动初始化可见性 ——

    #[test]
    fn create_thread_initializes_knowledge_timeline() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let char_id = create_entity(&paths, EntityKind::Character, "角色").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", Some(&char_id)).unwrap();
        let fid = create_fragment(&paths, &sc_id, "正文。").unwrap();

        // 场景 POV 即 char_id
        let t_id = create_thread(&paths, "伏笔", "描述", "main", Some(&sc_id), None, None).unwrap();

        let file = ThreadsFile::load_or_default(&paths.root().join("threads.toml")).unwrap();
        let thread = file.threads.iter().find(|t| t.id == t_id).unwrap();
        assert!(
            !thread.knowledge.is_empty(),
            "应自动初始化可见性时间线: {:?}",
            thread.knowledge
        );

        // POV 角色 known + reader suspected
        let has_pov = thread.knowledge.iter().any(|k| {
            matches!(
                &k.observer,
                story_project_format::threads_file::ObserverDef::Character { character }
                    if character == &char_id
            ) && k.state_timeline.iter().any(|e| e.state == "known")
        });
        assert!(has_pov, "POV 角色应初始化为 known: {:?}", thread.knowledge);
        let has_reader = thread.knowledge.iter().any(|k| {
            matches!(&k.observer, story_project_format::threads_file::ObserverDef::Builtin(b) if b == "reader")
        });
        assert!(has_reader, "reader 应初始化: {:?}", thread.knowledge);

        // 无 planted_at 时不应初始化
        let t2 = create_thread(&paths, "伏笔2", "描述", "minor", None, None, None).unwrap();
        let file = ThreadsFile::load_or_default(&paths.root().join("threads.toml")).unwrap();
        let thread2 = file.threads.iter().find(|t| t.id == t2).unwrap();
        assert!(thread2.knowledge.is_empty());
        let _ = fid;
    }

    // —— 本轮：repair 全文扫描 / ID 引用高水位 / 片段埋设点 ——

    #[test]
    fn repair_project_cleans_mid_body_residue() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc_id, "第一段。\n\n第二段。").unwrap();

        // 正文中部注入残块（显示名与实体 ID 两种形态）
        let frag_path = paths.fragments_dir().join(format!("{fid}.md"));
        let dirty = format!(
            "---\nid: {fid}\n---\n\n第一段。\n\n---\nanchors:\n  - 沈砚之\n---\n\n中段。\n\n---\nanchors:\n  - entity: c_0001\n    role: appears\n---\n\n第二段。\n"
        );
        std::fs::write(&frag_path, dirty).unwrap();

        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(report.fragments_cleaned, vec![fid.clone()]);

        let content = std::fs::read_to_string(&frag_path).unwrap();
        assert!(!content.contains("anchors:"), "中部残块应被清除: {content}");
        assert!(!content.contains("沈砚之"));
        assert!(content.contains("第一段。"));
        assert!(content.contains("中段。"));
        assert!(content.contains("第二段。"));
    }

    #[test]
    fn repair_project_normalizes_head_without_id() {
        // 头部块缺 id: 字段（非规范 frontmatter）→ 重渲染规范化
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc_id, "正文。").unwrap();

        let frag_path = paths.fragments_dir().join(format!("{fid}.md"));
        std::fs::write(&frag_path, "---\nanchors:\n  - 沈砚之\n---\n\n正文。\n").unwrap();

        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(report.fragments_cleaned, vec![fid.clone()]);
        let content = std::fs::read_to_string(&frag_path).unwrap();
        assert!(
            content.starts_with(&format!("---\nid: {fid}\n")),
            "应补 id: {content}"
        );
    }

    #[test]
    fn fragment_id_not_reused_when_referenced() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let char_id = create_entity(&paths, EntityKind::Character, "角色").unwrap();

        // 创建两个片段 + 断言引用第二个
        let _f1 = create_fragment(&paths, &sc_id, "一").unwrap();
        let f2 = create_fragment(&paths, &sc_id, "二").unwrap();
        let _a = add_assertion(&paths, &char_id, "holds", "i_0001", Some(&f2)).unwrap();

        // 删除被引用的片段文件（模拟外部引用残留）
        std::fs::remove_file(paths.fragments_dir().join(format!("{f2}.md"))).unwrap();

        // 新建片段：ID 不应复用被引用的（知识层引用高水位）
        let f3 = create_fragment(&paths, &sc_id, "三").unwrap();
        assert_ne!(f3, f2, "被引用过的 ID 不应回收复用");
    }

    #[test]
    fn create_thread_initializes_from_fragment_planted_at() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let char_id = create_entity(&paths, EntityKind::Character, "角色").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", Some(&char_id)).unwrap();
        let fid = create_fragment(&paths, &sc_id, "正文。").unwrap();

        // 埋设点传片段 ID（工具契约允许），应解析到所属场景并初始化
        let t_id = create_thread(&paths, "伏笔", "描述", "main", Some(&fid), None, None).unwrap();

        let file = ThreadsFile::load_or_default(&paths.root().join("threads.toml")).unwrap();
        let thread = file.threads.iter().find(|t| t.id == t_id).unwrap();
        assert!(
            !thread.knowledge.is_empty(),
            "片段埋设点也应初始化时间线: {:?}",
            thread.knowledge
        );
        // POV 角色在所属场景 known
        let has_pov = thread.knowledge.iter().any(|k| {
            matches!(
                &k.observer,
                story_project_format::threads_file::ObserverDef::Character { character }
                    if character == &char_id
            )
        });
        assert!(has_pov, "POV 应初始化: {:?}", thread.knowledge);
    }

    #[test]
    fn fragment_id_not_reused_even_without_references() {
        // 无引用的片段删除后，持久高水位仍阻止 ID 回收
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();

        let f1 = create_fragment(&paths, &sc_id, "一").unwrap();
        let f2 = create_fragment(&paths, &sc_id, "二").unwrap();
        assert_ne!(f1, f2);

        // 删除 f2（不走 delete_fragment，模拟外部直接删文件，无引用残留）
        std::fs::remove_file(paths.fragments_dir().join(format!("{f2}.md"))).unwrap();

        let f3 = create_fragment(&paths, &sc_id, "三").unwrap();
        assert_ne!(
            f3, f2,
            "持久高水位应阻止已分配 ID 的回收复用（即使无任何引用）"
        );
    }

    #[test]
    fn advance_thread_reveal_links_reader_knowledge() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let char_id = create_entity(&paths, EntityKind::Character, "角色").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", Some(&char_id)).unwrap();

        let t_id = create_thread(&paths, "伏笔", "描述", "main", Some(&sc_id), None, None).unwrap();

        // 推进到 revealed → reader 自动置为 known
        advance_thread(&paths, &t_id, "revealed", Some(&sc_id)).unwrap();

        let file = ThreadsFile::load_or_default(&paths.root().join("threads.toml")).unwrap();
        let thread = file.threads.iter().find(|t| t.id == t_id).unwrap();
        let reader_known = thread.knowledge.iter().any(|k| {
            matches!(&k.observer, story_project_format::threads_file::ObserverDef::Builtin(b) if b == "reader")
                && k.state_timeline.iter().any(|e| e.state == "known")
        });
        assert!(
            reader_known,
            "揭示后 reader 应自动 known: {:?}",
            thread.knowledge
        );
    }

    #[test]
    fn advance_thread_reveal_with_fragment_anchor_resolves_scene() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景", None).unwrap();
        let fid = create_fragment(&paths, &sc_id, "正文。").unwrap();

        let t_id = create_thread(&paths, "伏笔", "描述", "minor", None, None, None).unwrap();

        // 揭示锚点传片段 ID → 解析到所属场景记 reader
        advance_thread(&paths, &t_id, "resolved", Some(&fid)).unwrap();

        let file = ThreadsFile::load_or_default(&paths.root().join("threads.toml")).unwrap();
        let thread = file.threads.iter().find(|t| t.id == t_id).unwrap();
        let reader_known = thread.knowledge.iter().any(|k| {
            matches!(&k.observer, story_project_format::threads_file::ObserverDef::Builtin(b) if b == "reader")
                && k.state_timeline.iter().any(|e| e.state == "known")
        });
        assert!(
            reader_known,
            "片段锚点也应联动 reader: {:?}",
            thread.knowledge
        );
    }

    #[test]
    fn add_assertion_reports_coexisting_multi_valued() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // occupation 两条并存（多重职业合法），回执应带并存提示
        let first = add_assertion(&paths, "c_0001", "occupation", "画铺伙计", None).unwrap();
        assert!(first.coexisting.is_empty());
        let second = add_assertion(&paths, "c_0001", "occupation", "守坟人", None).unwrap();
        assert_eq!(second.coexisting, vec!["画铺伙计".to_string()]);
        assert!(second.superseded.is_empty(), "多值谓词不应自动覆盖");

        // 同值仍走查重
        let again = add_assertion(&paths, "c_0001", "occupation", "守坟人", None).unwrap();
        assert!(again.deduplicated);
    }

    #[test]
    fn advance_thread_rejects_regression() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch_id = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch_id, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch_id, "场景二", None).unwrap();

        let t_id = create_thread(&paths, "伏笔", "描述", "main", Some(&sc1), None, None).unwrap();
        advance_thread(&paths, &t_id, "revealed", Some(&sc2)).unwrap();

        // revealed → planted 回退：应报错且不改写 planted_at
        let err = advance_thread(&paths, &t_id, "planted", Some(&sc2)).unwrap_err();
        assert!(err.to_string().contains("单向推进"), "got: {err}");

        let file = ThreadsFile::load_or_default(&paths.root().join("threads.toml")).unwrap();
        let thread = file.threads.iter().find(|t| t.id == t_id).unwrap();
        assert_eq!(
            thread.planted_at.as_deref(),
            Some(sc1.as_str()),
            "planted_at 不应被改写"
        );
        assert_eq!(thread.revealed_at.as_deref(), Some(sc2.as_str()));

        // revealed → resolved 前进、abandoned 任意时刻均可
        advance_thread(&paths, &t_id, "resolved", Some(&sc2)).unwrap();
        advance_thread(&paths, &t_id, "abandoned", None).unwrap();
    }

    #[test]
    fn entity_id_not_reused_after_delete() {
        // 删除实体文件后（模拟外部删除），同类型新建不复用旧 ID
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let l1 = create_entity(&paths, EntityKind::Location, "山影城").unwrap();
        let l2 = create_entity(&paths, EntityKind::Location, "旧画铺").unwrap();
        assert_ne!(l1, l2);

        // 直接删文件（不走 delete_entity，无引用清理）
        std::fs::remove_file(paths.locations_dir().join(format!("{l2}.toml"))).unwrap();

        let l3 = create_entity(&paths, EntityKind::Location, "新城").unwrap();
        assert_ne!(l3, l2, "高水位应阻止已删实体 ID 复用");
        assert!(l3 > l2, "新 ID 应大于高水位: {l3} vs {l2}");
    }

    #[test]
    fn entity_id_respects_dangling_references() {
        // 断言仍引用已删实体 → 该 ID 不复用（防悬空引用改绑新实体）
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let c1 = create_entity(&paths, EntityKind::Character, "甲").unwrap();
        let _ = create_entity(&paths, EntityKind::Character, "乙").unwrap();
        let c3 = create_entity(&paths, EntityKind::Character, "丙").unwrap();

        // 旧格式断言直接引用 c3（不建证据条目，纯文本写入模拟历史数据）
        std::fs::create_dir_all(paths.knowledge_dir()).unwrap();
        std::fs::write(
            paths.knowledge_dir().join("assertions.toml"),
            format!(
                "[[assertion]]\nid = \"a_0001\"\nsubject = \"{c1}\"\npredicate = \"knows\"\nobject = \"{c3}\"\nstatus = \"active\"\n"
            ),
        )
        .unwrap();

        std::fs::remove_file(paths.characters_dir().join(format!("{c3}.toml"))).unwrap();

        let c4 = create_entity(&paths, EntityKind::Character, "丁").unwrap();
        assert_ne!(c4, c3, "被断言引用的已删 ID 不应复用");
    }

    // —— create_chapter 自动关联章节脉络 ——

    #[test]
    fn create_chapter_links_outline_by_title() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 预置脉络：带"第X章"前缀、无 chapter_id
        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: None,
            title: "第三章 上山".into(),
            volume_order: 0,
            summary: None,
            goal: None,
            beats: vec![],
            characters: vec![],
            threads: vec![],
            scenes: vec![],
            hook: None,
            notes: None,
            status: "planned".into(),
        });
        save_chapters_file(&paths, &outline).unwrap();

        // 创建同名章节（标题归一化后匹配，前缀可有可无）
        let ch_id = create_chapter(&paths, "上山").unwrap();

        let file = load_chapters_file(&paths).unwrap();
        assert_eq!(file.chapters[0].chapter_id.as_deref(), Some(ch_id.as_str()));
    }

    #[test]
    fn create_chapter_near_miss_title_reported() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 脉络标题与新建章标题是包含关系（非精确同名）：不应自动回填
        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            title: "第三章 上山寻药".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &outline).unwrap();

        let (ch_id, outcome) = create_chapter_linked(&paths, "上山").unwrap();
        match outcome {
            OutlineLinkOutcome::NearMiss(title) => assert_eq!(title, "第三章 上山寻药"),
            other => panic!("应为 NearMiss，实际 {other:?}"),
        }
        let file = load_chapters_file(&paths).unwrap();
        assert!(
            file.chapters[0].chapter_id.is_none(),
            "近似标题不应自动回填"
        );
        assert_ne!(file.chapters[0].chapter_id.as_deref(), Some(ch_id.as_str()));
    }

    #[test]
    fn delete_chapter_unlinks_outline_entry() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            title: "上山".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &outline).unwrap();

        let ch_id = create_chapter(&paths, "上山").unwrap();
        assert_eq!(
            load_chapters_file(&paths).unwrap().chapters[0].chapter_id,
            Some(ch_id.clone())
        );

        // 删除物理章节：脉络条目保留但退回虚拟态，返回被解除的标题
        let outcome = delete_chapter(&paths, &ch_id).unwrap();
        assert_eq!(
            outcome
                .unlinked
                .as_ref()
                .map(|(t, r)| (t.as_str(), r.clone())),
            Some(("上山", None))
        );
        let file = load_chapters_file(&paths).unwrap();
        assert_eq!(file.chapters.len(), 1, "设计记录应保留");
        assert!(file.chapters[0].chapter_id.is_none(), "chapter_id 应被清除");
    }

    #[test]
    fn delete_chapter_reverts_outline_status() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 脉络已关联物理章且进度 writing（首次写入正文时自动推进）
        let ch_id = create_chapter(&paths, "冲突章").unwrap();
        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: Some(ch_id.clone()),
            title: "冲突章".into(),
            status: "writing".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &outline).unwrap();

        let outcome = delete_chapter(&paths, &ch_id).unwrap();
        let (title, reverted) = outcome.unlinked.expect("已关联脉络应返回解除信息");
        assert_eq!(title, "冲突章");
        assert_eq!(reverted.as_deref(), Some("writing"), "应报告回退前状态");

        let file = load_chapters_file(&paths).unwrap();
        assert_eq!(
            file.chapters[0].status, "planned",
            "正文已删，进度应回退 planned"
        );
        assert!(file.chapters[0].chapter_id.is_none());
    }

    #[test]
    fn delete_chapter_reverts_completed_status_too() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "成章").unwrap();
        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: Some(ch_id.clone()),
            title: "成章".into(),
            status: "completed".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &outline).unwrap();

        delete_chapter(&paths, &ch_id).unwrap();
        let file = load_chapters_file(&paths).unwrap();
        assert_eq!(
            file.chapters[0].status, "planned",
            "正文随章节删除不复存在，completed 同样应回退，\
             否则「脉络进度 X/Y 完成」会对着不存在的正文计数"
        );
    }

    #[test]
    fn repair_project_clears_dangling_chapter_id() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 一条有效关联（ch_01 真实存在）+ 一条悬空关联（ch_09 不存在）
        let real = create_chapter(&paths, "实章").unwrap();
        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: Some(real.clone()),
            title: "有效脉络".into(),
            ..Default::default()
        });
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: Some("ch_09".into()),
            title: "悬空脉络".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &outline).unwrap();

        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(report.outline_links_cleared, vec!["悬空脉络".to_string()]);

        let file = load_chapters_file(&paths).unwrap();
        assert_eq!(
            file.chapters[0].chapter_id.as_deref(),
            Some(real.as_str()),
            "有效关联不应被误清"
        );
        assert!(file.chapters[1].chapter_id.is_none());
    }

    #[test]
    fn repair_project_reverts_orphan_writing_status() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 三种状态：有正文的 writing（不动）/ 空章的 writing（回退）/ 虚拟章的 completed（回退）
        let real = create_chapter(&paths, "有正文章").unwrap();
        let sc = create_scene(&paths, &real, "场景", None).unwrap();
        create_fragment(&paths, &sc, "正文").unwrap();
        let empty = create_chapter(&paths, "空章").unwrap();

        let mut outline = ChaptersFile::default();
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: Some(real.clone()),
            title: "有正文章".into(),
            status: "writing".into(),
            ..Default::default()
        });
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: Some(empty.clone()),
            title: "空章".into(),
            status: "writing".into(),
            ..Default::default()
        });
        outline.chapters.push(ChapterOutlineDef {
            chapter_id: None,
            title: "虚拟章".into(),
            status: "completed".into(),
            ..Default::default()
        });
        save_chapters_file(&paths, &outline).unwrap();

        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(
            report.outline_status_reverted,
            vec![
                "空章（writing → planned）".to_string(),
                "虚拟章（completed → planned）".to_string(),
            ],
            "孤儿进度应回退并报告"
        );

        let file = load_chapters_file(&paths).unwrap();
        assert_eq!(
            file.chapters[0].status, "writing",
            "有正文支撑的进度不应回退"
        );
        assert_eq!(file.chapters[1].status, "planned");
        assert_eq!(file.chapters[2].status, "planned");
    }

    #[test]
    fn repair_project_clears_dangling_thread_anchors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();

        // 悬空 / 有效 / 自由文本三种锚点
        let t1 =
            create_thread(&paths, "悬空锚点", "", "main", Some("sc_99_99"), None, None).unwrap();
        let t2 = create_thread(&paths, "有效锚点", "", "minor", Some(&sc), None, None).unwrap();
        let t3 = create_thread(
            &paths,
            "自由文本锚点",
            "",
            "minor",
            Some("第三卷末"),
            None,
            None,
        )
        .unwrap();

        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(
            report.thread_anchors_cleared,
            vec!["悬空锚点：埋设 sc_99_99".to_string(),],
            "只有指向不存在对象的 ID 形态锚点应被清除"
        );

        let file = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        let by_id = |id: &str| file.threads.iter().find(|t| t.id == id).unwrap();
        assert_eq!(by_id(&t1).planted_at, None, "悬空锚点应被清除");
        assert_eq!(by_id(&t2).planted_at.as_deref(), Some(sc.as_str()));
        assert_eq!(
            by_id(&t3).planted_at.as_deref(),
            Some("第三卷末"),
            "自由文本锚点不验证存在性，不应被清除"
        );
    }

    #[test]
    fn repair_project_backfills_revealed_for_resolved_threads() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 三条线索：缺揭示的已终态（应回填）、已有揭示（不动）、pov 暗线（豁免）
        // 锚点用真实场景（否则会被悬空锚点清理误伤）
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch, "场景二", None).unwrap();
        let sc3 = create_scene(&paths, &ch, "场景三", None).unwrap();
        let fixture = format!(
            r#"
[[thread]]
id = "t_001"
title = "明线已终态"
planted_at = "{sc1}"
resolved_at = "{sc3}"

[[thread]]
id = "t_002"
title = "已有揭示"
planted_at = "{sc1}"
revealed_at = "{sc2}"
resolved_at = "{sc3}"

[[thread]]
id = "t_003"
title = "暗线豁免"
planted_at = "{sc1}"
resolved_at = "{sc3}"
scope = "pov"
"#
        );
        let file = ThreadsFile::from_toml_str(&fixture).unwrap();
        file.save(&paths.threads_toml()).unwrap();

        let report = repair_project(tmp.path()).unwrap();
        assert_eq!(
            report.threads_revealed_backfilled,
            vec!["明线已终态".to_string()]
        );

        let file = ThreadsFile::load_or_default(&paths.threads_toml()).unwrap();
        assert_eq!(file.threads[0].revealed_at.as_deref(), Some(sc3.as_str()));
        assert_eq!(file.threads[1].revealed_at.as_deref(), Some(sc2.as_str()));
        assert!(file.threads[2].revealed_at.is_none(), "pov 暗线不应回填");
    }

    #[test]
    fn split_and_merge_scene_move_fragments() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "场景一", None).unwrap();
        create_scene(&paths, &ch, "场景二", None).unwrap(); // 场景顺序占位
        let f1 = create_fragment(&paths, &sc1, "片段一").unwrap();
        let f2 = create_fragment(&paths, &sc1, "片段二").unwrap();
        let f3 = create_fragment(&paths, &sc1, "片段三").unwrap();

        // 拆分：f2 起移入新场景，插在 sc1 之后（sc2 之前）
        let new_id = split_scene(&paths, &sc1, &f2, None).unwrap();
        let structure = load_structure(&paths).unwrap();
        assert_eq!(structure.scene[&sc1].fragments, vec![f1.clone()]);
        assert_eq!(
            structure.scene[&new_id].fragments,
            vec![f2.clone(), f3.clone()]
        );
        let order = &structure.chapter[&ch].scenes;
        let p1 = order.iter().position(|s| s == &sc1).unwrap();
        let pn = order.iter().position(|s| s == &new_id).unwrap();
        assert_eq!(pn, p1 + 1, "新场景应紧随原场景: {order:?}");

        // 合并：新场景并回 sc1（片段顺序保持），新场景移除
        merge_scenes(&paths, &sc1, &new_id).unwrap();
        let structure = load_structure(&paths).unwrap();
        assert_eq!(
            structure.scene[&sc1].fragments,
            vec![f1.clone(), f2.clone(), f3.clone()]
        );
        assert!(!structure.scene.contains_key(&new_id));
        assert!(!structure.chapter[&ch].scenes.contains(&new_id));

        // 跨章合并拒绝
        let ch2 = create_chapter(&paths, "另一章").unwrap();
        let sc3 = create_scene(&paths, &ch2, "场景三", None).unwrap();
        assert!(merge_scenes(&paths, &sc1, &sc3).is_err());
    }

    #[test]
    fn scene_metadata_gap_note_reports_missing_fields() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();

        // 无正文：不提示（还没到补元数据的时机）
        assert!(scene_metadata_gap_note(&paths, &sc).is_none());

        create_fragment(&paths, &sc, "正文内容。").unwrap();
        let note = scene_metadata_gap_note(&paths, &sc).expect("缺 summary+story_time 应提示");
        assert!(note.contains("summary"), "{note}");
        assert!(note.contains("story_time"), "{note}");

        // 补齐 summary 后只剩 story_time 缺失
        update_scene(
            &paths,
            &sc,
            &SceneUpdate {
                summary: Some(Some("摘要")),
                ..Default::default()
            },
        )
        .unwrap();
        let note = scene_metadata_gap_note(&paths, &sc).expect("仍缺 story_time 应提示");
        assert!(note.contains("story_time"), "{note}");
        assert!(!note.contains("summary"), "{note}");

        // 全部补齐 → 无提示
        update_scene(
            &paths,
            &sc,
            &SceneUpdate {
                story_time: Some(Some(story_project_format::structure_toml::StoryTimeDef {
                    year: Some(1086),
                    ..Default::default()
                })),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(scene_metadata_gap_note(&paths, &sc).is_none());
    }

    // —— inherited_story_time（「同上」哨兵）——

    #[test]
    fn inherited_story_time_clones_latest_anchor() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "场景一", None).unwrap();
        let sc2 = create_scene(&paths, &ch, "场景二", None).unwrap();
        let sc3 = create_scene(&paths, &ch, "场景三", None).unwrap();

        // 前面没有任何时间锚 → Err（无可继承源）
        let err = inherited_story_time(&paths, &sc3).unwrap_err();
        assert!(err.contains("无可继承"), "{err}");

        // sc1 设标签锚、sc2 不设 → sc3 的「同上」应跳过 sc2 继承 sc1
        update_scene(
            &paths,
            &sc1,
            &SceneUpdate {
                story_time: Some(Some(story_project_format::structure_toml::StoryTimeDef {
                    anchor: Some("翌日清晨".into()),
                    ..Default::default()
                })),
                ..Default::default()
            },
        )
        .unwrap();
        let st = inherited_story_time(&paths, &sc3).unwrap();
        assert_eq!(st.anchor.as_deref(), Some("翌日清晨"));
        // 紧随已设值场景的 sc2 同样直接继承 sc1
        let st2 = inherited_story_time(&paths, &sc2).unwrap();
        assert_eq!(st2.anchor.as_deref(), Some("翌日清晨"));

        // 哨兵识别：容空白，不误伤普通标签
        assert!(is_inherit_sentinel(" 同上 "));
        assert!(is_inherit_sentinel("继承"));
        assert!(!is_inherit_sentinel("同日正午"));
    }

    /// 测试辅助：直接写入场景的故事时间
    fn set_story_time(paths: &ProjectPaths, scene: &str, def: StoryTimeDef) {
        update_scene(
            paths,
            scene,
            &SceneUpdate {
                story_time: Some(Some(def)),
                ..Default::default()
            },
        )
        .unwrap();
    }

    // —— 故事时间的写入语义（update_scene 与 write_fragment_text 共用）——

    /// 「同上」只认带时间锚的表：只有间隔的表、空表都跳过，继续往前找；
    /// 找不到时明确报错。继承结果不带来源场景的间隔。
    #[test]
    fn inherited_story_time_skips_gap_only_and_empty_tables() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let mut scenes = Vec::new();
        for title in ["场景一", "场景二", "场景三", "场景四"] {
            scenes.push(create_scene(&paths, &ch, title, None).unwrap());
        }
        let set_time = |scene: &str, def: StoryTimeDef| {
            update_scene(
                &paths,
                scene,
                &SceneUpdate {
                    story_time: Some(Some(def)),
                    ..Default::default()
                },
            )
            .unwrap();
        };

        // 场景一只设了间隔：不是可继承的时间锚
        set_time(&scenes[0], StoryTimeDef::default());
        set_time(
            &scenes[0],
            StoryTimeDef {
                gap: Some("三天".into()),
                ..Default::default()
            },
        );
        let err = inherited_story_time(&paths, &scenes[1]).unwrap_err();
        assert!(err.contains("无可继承"), "只有间隔的表不该被继承: {err}");
        assert!(err.contains("时间锚"), "{err}");

        // 场景二带时间锚（也带间隔）：场景三的「同上」继承场景二的时间锚，
        // 且不带场景二的间隔
        set_time(
            &scenes[1],
            StoryTimeDef {
                anchor: Some("翌日清晨".into()),
                gap: Some("半月".into()),
                ..Default::default()
            },
        );
        let inherited = inherited_story_time(&paths, &scenes[2]).unwrap();
        assert_eq!(inherited.anchor.as_deref(), Some("翌日清晨"));
        assert_eq!(
            inherited.gap, None,
            "间隔是来源场景与它前一场的关系，不继承"
        );
        assert!(has_time_anchor(&inherited));
    }

    /// resolve_story_time：时间锚与间隔各自独立清除，都空了不留下空表
    #[test]
    fn resolve_story_time_clears_subfields_independently() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        let stored = || {
            load_structure(&paths).unwrap().scene[&sc]
                .story_time
                .clone()
        };

        // 两者都给：新表
        let def = resolve_story_time(&paths, &sc, Some("1023-9-15"), Some("三天")).unwrap();
        assert_eq!(
            (
                def.as_ref().unwrap().year,
                def.as_ref().unwrap().day,
                def.as_ref().unwrap().gap.as_deref()
            ),
            (Some(1023), Some(15), Some("三天"))
        );
        // 只算不写：结构未变
        assert_eq!(stored(), None);

        // 落盘后：story_time="" 只清时间锚，间隔留着（表还在）
        set_story_time(&paths, &sc, def.unwrap());
        let def = resolve_story_time(&paths, &sc, Some(""), None)
            .unwrap()
            .unwrap();
        assert!(def.year.is_none() && def.anchor.is_none(), "时间锚应被清除");
        assert_eq!(def.gap.as_deref(), Some("三天"), "清时间锚不得清掉间隔");
        assert!(!has_time_anchor(&def));

        // gap="" 只清间隔，时间锚留着
        let def = resolve_story_time(&paths, &sc, None, Some(""))
            .unwrap()
            .unwrap();
        assert_eq!((def.year, def.day), (Some(1023), Some(15)));
        assert_eq!(def.gap, None);

        // 两者都清：不留下空表
        assert_eq!(
            resolve_story_time(&paths, &sc, Some(""), Some("")).unwrap(),
            None
        );

        // 只给时间锚：保留本场景现值里的间隔
        let def = resolve_story_time(&paths, &sc, Some("灵历3217年"), None)
            .unwrap()
            .unwrap();
        assert_eq!(def.anchor.as_deref(), Some("灵历3217年"));
        assert_eq!(def.gap.as_deref(), Some("三天"));
        assert!(def.year.is_none(), "历法标签不该残留旧年份");
    }

    /// 「同上」在本场景合并时只换时间锚：保留本场景自己的间隔，不带来源场景的
    #[test]
    fn resolve_story_time_inherit_keeps_own_gap() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc1 = create_scene(&paths, &ch, "上一场", None).unwrap();
        let sc2 = create_scene(&paths, &ch, "这一场", None).unwrap();
        let set = |scene: &str, anchor: Option<&str>, gap: Option<&str>| {
            let def = resolve_story_time(&paths, scene, anchor, gap).unwrap();
            set_story_time(&paths, scene, def.unwrap());
        };

        set(&sc1, Some("1023-9-15"), Some("三天"));
        // 本场景已有一个间隔：继承后保留它，而不是来源场景的「三天」
        set(&sc2, None, Some("一个月"));
        let def = resolve_story_time(&paths, &sc2, Some("同上"), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            (def.year, def.month, def.day),
            (Some(1023), Some(9), Some(15))
        );
        assert_eq!(def.gap.as_deref(), Some("一个月"), "应保留本场景自己的间隔");
    }

    /// update_scene 不落空表：显式传入全空的 StoryTimeDef 等价于清除
    #[test]
    fn update_scene_never_writes_empty_story_time_table() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let ch = create_chapter(&paths, "章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        update_scene(
            &paths,
            &sc,
            &SceneUpdate {
                story_time: Some(Some(StoryTimeDef::default())),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(load_structure(&paths).unwrap().scene[&sc]
            .story_time
            .is_none());
        let content = std::fs::read_to_string(paths.structure_toml()).unwrap();
        assert!(
            !content.contains("story_time"),
            "不应写出空的 story_time 表: {content}"
        );
    }

    // —— delete_unresolved_refs（台账硬移除）——

    #[test]
    fn delete_unresolved_refs_removes_only_targeted() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let file = AnchoringFile {
            refs: vec![
                pref("f_0001", "摆的人", "疑似新角色"),
                pref("f_0001", "写的人", "疑似新角色"),
                pref("f_0002", "灰袍女人", "名册中无匹配"),
            ],
        };
        file.save(&paths.anchoring_toml()).unwrap();

        let summary = delete_unresolved_refs(
            &paths,
            &[
                ("f_0001".into(), "摆的人".into()),
                ("f_0002".into(), "灰袍女人".into()),
            ],
        )
        .unwrap();
        assert!(summary.contains("2 条"));

        let rest = AnchoringFile::load_or_default(&paths.anchoring_toml()).unwrap();
        assert_eq!(rest.refs.len(), 1);
        assert_eq!(rest.refs[0].quote, "写的人");
        assert!(paths.anchoring_toml().exists(), "仍有记录时台账文件保留");
    }

    #[test]
    fn delete_unresolved_refs_empties_removes_file() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());
        let file = AnchoringFile {
            refs: vec![pref("f_0001", "摆的人", "疑似新角色")],
        };
        file.save(&paths.anchoring_toml()).unwrap();

        delete_unresolved_refs(&paths, &[("f_0001".into(), "摆的人".into())]).unwrap();
        assert!(
            !paths.anchoring_toml().exists(),
            "台账清空应删除文件不留空文件"
        );
    }

    #[test]
    fn delete_unresolved_refs_single_missing_errs_multi_reports() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        // 台账不存在：单条直接 Err
        let err =
            delete_unresolved_refs(&paths, &[("f_0001".into(), "摆的人".into())]).unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)), "{err:?}");

        // 多条混合未命中：继续处理命中的，未命中记回执
        let file = AnchoringFile {
            refs: vec![pref("f_0001", "写的人", "疑似新角色")],
        };
        file.save(&paths.anchoring_toml()).unwrap();
        let summary = delete_unresolved_refs(
            &paths,
            &[
                ("f_0001".into(), "写的人".into()),
                ("f_0009".into(), "不存在".into()),
            ],
        )
        .unwrap();
        assert!(summary.contains("未找到 1 条"));
    }

    // —— cluster_pending_refs（处置建议聚类）——

    fn pref(fid: &str, quote: &str, hint: &str) -> UnresolvedRefDef {
        UnresolvedRefDef {
            fragment_id: fid.to_string(),
            quote: quote.to_string(),
            hint: hint.to_string(),
            status: "pending".to_string(),
            target: None,
        }
    }

    fn write_cluster_entity(dir: &std::path::Path, sub: &str, id: &str, name: &str) {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        std::fs::write(
            dir.join(format!("{sub}/{id}.toml")),
            format!("id = \"{id}\"\ndisplay_name = \"{name}\"\n"),
        )
        .unwrap();
    }

    /// 多条 hint 共同点名名册外人名 → 建档组；已知组织名/样板词不作线索；
    /// 单条提及类不回滚成组；无关单条留在平铺
    #[test]
    fn cluster_groups_shared_unknown_name() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        write_cluster_entity(dir, "entities/organizations", "o_0001", "太虚天宫");
        write_cluster_entity(dir, "entities/characters", "c_0001", "白芷凝");

        let refs = [
            pref(
                "f_000F",
                "中年道人",
                "王玄通，太虚天宫执法殿首座金丹长老，名册外角色",
            ),
            pref(
                "f_0010",
                "中年道人",
                "疑似新角色王玄通（太虚天宫执法殿长老）",
            ),
            pref("f_0012", "使者大人", "王玄通，疑似新角色"),
            pref("f_0017", "刘瘸子", "仅对话提及，山下欠酒债之人"),
        ];
        let pending: Vec<&UnresolvedRefDef> = refs.iter().collect();
        let clusters = cluster_pending_refs(&ProjectPaths::new(dir), &pending);

        assert_eq!(clusters.len(), 1, "{clusters:?}");
        let c = &clusters[0];
        assert_eq!(c.members.len(), 3);
        assert!(c.members.contains(&("f_0012".into(), "使者大人".into())));
        match &c.suggestion {
            RefClusterSuggestion::CreateNamed(clues) => {
                assert!(clues.contains(&"王玄通".to_string()), "{clues:?}");
                // 已知组织名与样板词不得成为线索
                assert!(!clues.iter().any(|x| x.contains("太虚天宫")), "{clues:?}");
            }
            other => panic!("应为建档组: {other:?}"),
        }
        // 无关单条（刘瘸子）不被拉进任何组
        assert!(!c.members.iter().any(|(f, _)| f == "f_0017"));
    }

    /// hint 点名名册内角色 → 归拢组；点名组织名只当隶属语境，不归拢到组织
    #[test]
    fn cluster_merges_into_known_character_not_org() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        write_cluster_entity(dir, "entities/organizations", "o_0001", "太虚天宫");
        write_cluster_entity(dir, "entities/characters", "c_0001", "白芷凝");

        let refs = [
            pref("f_01", "二师姐", "疑似指向白芷凝"),
            pref("f_02", "丹道长老", "白芷凝，名册内角色"),
            // 含组织名的隶属语境 + 新角色字样 → 不归拢到太虚天宫
            pref("f_03", "监察使", "疑似太虚天宫观天台下属新角色"),
            pref("f_04", "监察使", "疑似新角色，太虚天宫下属"),
        ];
        let pending: Vec<&UnresolvedRefDef> = refs.iter().collect();
        let clusters = cluster_pending_refs(&ProjectPaths::new(dir), &pending);

        // 归拢组（白芷凝）+ 同称呼组（监察使×2，跨片段）
        assert_eq!(clusters.len(), 2, "{clusters:?}");
        let merge = clusters
            .iter()
            .find(|c| matches!(c.suggestion, RefClusterSuggestion::MergeInto { .. }))
            .expect("应有归拢组");
        assert_eq!(merge.members.len(), 2);
        match &merge.suggestion {
            RefClusterSuggestion::MergeInto { entity_id, name } => {
                assert_eq!(entity_id, "c_0001");
                assert_eq!(name, "白芷凝");
            }
            other => panic!("{other:?}"),
        }
        // 组织绝不能成为归拢目标
        assert!(!format!("{:?}", clusters).contains("o_0001"));
    }

    /// 仅对话提及的龙套（≥2 条）→ 建议忽略组
    #[test]
    fn cluster_ignores_dialogue_mentions() {
        let tmp = setup_test_project();
        let refs = [
            pref("f_0017", "刘瘸子", "仅对话提及，山下欠酒债之人"),
            pref("f_0017", "王寡妇", "苏白提及的村头欠肉钱之人"),
        ];
        let pending: Vec<&UnresolvedRefDef> = refs.iter().collect();
        let clusters = cluster_pending_refs(&ProjectPaths::new(tmp.path()), &pending);
        assert_eq!(clusters.len(), 1, "{clusters:?}");
        assert_eq!(clusters[0].members.len(), 2);
        assert!(matches!(
            clusters[0].suggestion,
            RefClusterSuggestion::IgnoreMentioned
        ));
    }

    /// 同称呼跨片段、无身份线索 → 疑似同一对象组
    #[test]
    fn cluster_same_quote_across_fragments() {
        let tmp = setup_test_project();
        let refs = [
            pref("f_01", "黑衣斥候", "疑似新角色，先锋斥候"),
            pref("f_02", "黑衣斥候", "疑似新角色"),
        ];
        let pending: Vec<&UnresolvedRefDef> = refs.iter().collect();
        let clusters = cluster_pending_refs(&ProjectPaths::new(tmp.path()), &pending);
        // 「斥候」在 STOP 列表 → 不走建档组，落同称呼组
        assert_eq!(clusters.len(), 1, "{clusters:?}");
        assert!(matches!(
            clusters[0].suggestion,
            RefClusterSuggestion::SameQuote
        ));
    }

    /// 不足两条不聚组；单条返回空
    #[test]
    fn cluster_requires_two_members() {
        let tmp = setup_test_project();
        let refs = [pref("f_01", "高个子", "疑似新角色")];
        let pending: Vec<&UnresolvedRefDef> = refs.iter().collect();
        assert!(cluster_pending_refs(&ProjectPaths::new(tmp.path()), &pending).is_empty());
    }

    // —— insert_fragment_after / move_fragment / merge_fragments ——

    #[test]
    fn insert_fragment_after_places_new_after_target() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "片段一").unwrap();
        let f2 = create_fragment(&paths, &sc_id, "片段二").unwrap();
        // 当前顺序：[f1, f2]

        // 创建 f3 并插入到 f1 之后
        std::fs::write(
            paths.fragments_dir().join("f_9999.md"),
            "---\nid: f_9999\n---\n\n片段三\n",
        )
        .unwrap();
        insert_fragment_after(&paths, &sc_id, &f1, "f_9999").unwrap();

        let structure = load_structure(&paths).unwrap();
        let fragments = &structure.scene[&sc_id].fragments;
        // 顺序应为 [f1, f_9999, f2]
        assert_eq!(fragments, &vec![f1.clone(), "f_9999".to_string(), f2]);
    }

    #[test]
    fn insert_fragment_after_moves_existing_fragment() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "片段一").unwrap();
        let f2 = create_fragment(&paths, &sc_id, "片段二").unwrap();
        // create_fragment 把新片段推到末尾 → [f1, f2, f3]
        // （split_fragment 的真实调用序列就是这个形态）
        let f3 = create_fragment(&paths, &sc_id, "片段三").unwrap();

        insert_fragment_after(&paths, &sc_id, &f1, &f3).unwrap();

        let structure = load_structure(&paths).unwrap();
        let fragments = &structure.scene[&sc_id].fragments;
        // 应移动到 f1 之后 → [f1, f3, f2]，而非因"已存在"守卫留在末尾
        assert_eq!(fragments, &vec![f1.clone(), f3.clone(), f2.clone()]);
    }

    #[test]
    fn insert_fragment_after_unknown_target_errors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        create_fragment(&paths, &sc_id, "片段一").unwrap();

        let result = insert_fragment_after(&paths, &sc_id, "f_9999", "f_0002");
        assert!(result.is_err());
    }

    #[test]
    fn move_fragment_reorders_within_scene() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "片段一").unwrap();
        let f2 = create_fragment(&paths, &sc_id, "片段二").unwrap();
        let f3 = create_fragment(&paths, &sc_id, "片段三").unwrap();
        // 当前顺序：[f1, f2, f3]

        // 把 f1 移到位置 1（移除 f1 后 [f2,f3]，插到 index 1 → [f2, f1, f3]）
        move_fragment(&paths, &sc_id, &f1, 1).unwrap();

        let structure = load_structure(&paths).unwrap();
        let fragments = &structure.scene[&sc_id].fragments;
        assert_eq!(fragments, &vec![f2.clone(), f1, f3]);
    }

    #[test]
    fn move_fragment_out_of_range_errors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "片段一").unwrap();
        // [f1]，移除后 []，插入 index 5 越界
        let result = move_fragment(&paths, &sc_id, &f1, 5);
        assert!(result.is_err());
    }

    #[test]
    fn merge_fragments_combines_text_and_anchors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();

        // 创建 f1，手动加 anchors
        let f1 = create_fragment(&paths, &sc_id, "前半段。").unwrap();
        std::fs::write(
            paths.fragments_dir().join(format!("{f1}.md")),
            "---\nid: f_0001\nanchors:\n  - entity: c_0001\n    role: appears\n---\n\n前半段。\n",
        )
        .unwrap();

        // 创建 f2，带不同 anchor
        let f2 = create_fragment(&paths, &sc_id, "后半段。").unwrap();
        std::fs::write(
            paths.fragments_dir().join(format!("{f2}.md")),
            format!(
                "---\nid: {f2}\nanchors:\n  - entity: c_0002\n    role: mentioned\n---\n\n后半段。\n"
            ),
        )
        .unwrap();

        // 合并 f2 到 f1
        merge_fragments(&paths, &f1, &f2).unwrap();

        // f2 文件应被删除
        assert!(!paths.fragments_dir().join(format!("{f2}.md")).exists());

        // f1 正文应包含两段
        let f1_content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{f1}.md"))).unwrap();
        assert!(f1_content.contains("前半段。"));
        assert!(f1_content.contains("后半段。"));
        // 两个 anchors 都应保留
        assert!(f1_content.contains("c_0001"));
        assert!(f1_content.contains("c_0002"));

        // structure.toml 应不再包含 f2
        let structure = load_structure(&paths).unwrap();
        assert!(!structure.scene[&sc_id].fragments.contains(&f2));
    }

    #[test]
    fn merge_fragments_same_id_errors() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let ch_id = create_chapter(&paths, "测试章").unwrap();
        let sc_id = create_scene(&paths, &ch_id, "场景A", None).unwrap();
        let f1 = create_fragment(&paths, &sc_id, "片段一").unwrap();

        let result = merge_fragments(&paths, &f1, &f1);
        assert!(result.is_err());
    }

    // —— coerce_object_value（alive 布尔修复）——

    #[test]
    fn coerce_object_value_alive_true_variants() {
        // AI 常见误传：predicate 字面量 "alive" 作为值 → 应判为 true
        assert_eq!(
            coerce_object_value("alive", "alive"),
            toml::Value::Boolean(true)
        );
        assert_eq!(
            coerce_object_value("alive", "true"),
            toml::Value::Boolean(true)
        );
        assert_eq!(
            coerce_object_value("alive", "存活"),
            toml::Value::Boolean(true)
        );
        assert_eq!(
            coerce_object_value("alive", "活着"),
            toml::Value::Boolean(true)
        );
        // 大小写不敏感
        assert_eq!(
            coerce_object_value("alive", "TRUE"),
            toml::Value::Boolean(true)
        );
    }

    #[test]
    fn coerce_object_value_alive_false_variants() {
        assert_eq!(
            coerce_object_value("alive", "false"),
            toml::Value::Boolean(false)
        );
        assert_eq!(
            coerce_object_value("alive", "已故"),
            toml::Value::Boolean(false)
        );
        assert_eq!(
            coerce_object_value("alive", "死亡"),
            toml::Value::Boolean(false)
        );
        assert_eq!(
            coerce_object_value("alive", "dead"),
            toml::Value::Boolean(false)
        );
    }

    #[test]
    fn coerce_object_value_age_parses_integer() {
        assert_eq!(coerce_object_value("age", "17"), toml::Value::Integer(17));
        assert_eq!(coerce_object_value("age", "-5"), toml::Value::Integer(-5));
        // 非数字退回字符串
        assert_eq!(
            coerce_object_value("age", "不详"),
            toml::Value::String("不详".to_string())
        );
    }

    #[test]
    fn coerce_object_value_other_predicates_keep_string() {
        assert_eq!(
            coerce_object_value("holds", "i_0001"),
            toml::Value::String("i_0001".to_string())
        );
        assert_eq!(
            coerce_object_value("located_at", "l_0001"),
            toml::Value::String("l_0001".to_string())
        );
    }

    #[test]
    fn add_assertion_alive_writes_boolean_to_toml() {
        // 端到端：AI 传 "alive" 字符串，文件里应写入 object = true（布尔）
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let id = add_assertion(&paths, "c_0001", "alive", "alive", None)
            .unwrap()
            .id;
        assert_eq!(id, "a_0001");

        let content =
            std::fs::read_to_string(paths.knowledge_dir().join("assertions.toml")).unwrap();
        // TOML 布尔是小写 true，不是 "alive" 字符串
        assert!(content.contains("object = true"));
        assert!(!content.contains("object = \"alive\""));
    }

    #[test]
    fn chapter_outline_status_transitions() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(ChapterOutlineDef {
            title: "第一章".into(),
            ..ChapterOutlineDef::default()
        });
        save_chapters_file(&paths, &chapters).unwrap();

        assert_eq!(
            set_chapter_outline_status(&paths, 1, "writing").unwrap(),
            "writing"
        );
        assert_eq!(
            set_chapter_outline_status(&paths, 1, "completed").unwrap(),
            "completed"
        );
        // 回退被拒绝
        let err = set_chapter_outline_status(&paths, 1, "writing").unwrap_err();
        assert!(matches!(err, StudioError::Config(_)));
        // 非法值被拒绝
        assert!(set_chapter_outline_status(&paths, 1, "draft").is_err());
        // 越界
        assert!(set_chapter_outline_status(&paths, 9, "writing").is_err());
    }

    #[test]
    fn chapter_outline_backfill_and_beats() {
        let tmp = setup_test_project();
        let paths = ProjectPaths::new(tmp.path());

        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(ChapterOutlineDef {
            title: "第二章".into(),
            ..ChapterOutlineDef::default()
        });
        save_chapters_file(&paths, &chapters).unwrap();

        backfill_chapter_outline_id(&paths, 1, "ch_01").unwrap();
        update_chapter_outline_beats(&paths, 1, vec!["登场".into(), "冲突".into()]).unwrap();
        append_chapter_outline_scene(&paths, 1, "sc_01_01").unwrap();
        append_chapter_outline_scene(&paths, 1, "sc_01_01").unwrap(); // 幂等

        let reloaded = load_chapters_file(&paths).unwrap();
        let item = &reloaded.chapters[0];
        assert_eq!(item.chapter_id.as_deref(), Some("ch_01"));
        assert_eq!(item.beats, vec!["登场", "冲突"]);
        assert_eq!(item.scenes, vec!["sc_01_01"]);

        // 空串清除回填
        backfill_chapter_outline_id(&paths, 1, "").unwrap();
        let reloaded = load_chapters_file(&paths).unwrap();
        assert_eq!(reloaded.chapters[0].chapter_id, None);
    }
}

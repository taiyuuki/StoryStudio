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

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use regex::Regex;
use serde::{Deserialize, Serialize};
use story_project_format::{FragmentFile, ProjectPaths, StructureFile};

use crate::error::StudioError;
use crate::journal;
use crate::scene_index::load_volumes;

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
    // 进程内递增序号保证 `p-<毫秒>-<序号>` 在同进程内唯一（毫秒可能重复，
    // 序号不会）；登记由调用方（crate::replace）负责，这里只生成
    static PLAN_SEQ: AtomicU64 = AtomicU64::new(0);
    let now = journal::now_ms();
    let plan_id = format!("p-{now}-{}", PLAN_SEQ.fetch_add(1, Ordering::Relaxed));
    build_plan(root, options, scope, plan_id, now)
}

/// 计算计划但不登记（给定 `plan_id` 与时间；测试与事务层重算用）
pub fn plan_with_id(
    root: &Path,
    options: &MatchOptions,
    scope: &ReplaceScope,
    plan_id: &str,
    created_ms: u64,
) -> Result<ReplacePlan, StudioError> {
    build_plan(root, options, scope, plan_id.to_string(), created_ms)
}

// ============================================================================
// 实现
// ============================================================================

/// 预览的核心：条件编译 → 范围校验 → 按阅读序扫一遍 → 汇总。
/// `preview` / `plan_with_id` 是同一份实现，只差 `plan_id` / `created_ms` 的来源
fn build_plan(
    root: &Path,
    options: &MatchOptions,
    scope: &ReplaceScope,
    plan_id: String,
    created_ms: u64,
) -> Result<ReplacePlan, StudioError> {
    // 空白只用于判空（纯空白视为无效）：匹配表达式一律用未 trim 的原文。
    // 首尾空格是用户输入的一部分，` cat ` 必须带空格匹配——trim 后再编译会
    // 命中所有 cat，还会把替换后的正文写坏（空格错位）
    if options.query.trim().is_empty() {
        return Err(StudioError::Config("查找内容不能为空".into()));
    }

    // 两种模式都走 regex 引擎：`(?m)` 打开多行（^ $ 匹配每行边界），跨行由
    // 表达式自己用 (?s)；大小写不敏感加 `(?i)`——引擎内部做 Unicode 简单大小写
    // 折叠，定位在原文上，不会像 `to_lowercase` 那样因折叠改变字节长度而串位
    let mut pattern = String::from("(?m)");
    if !options.case_sensitive {
        pattern.push_str("(?i)");
    }
    if options.regex {
        pattern.push_str(&options.query);
    } else {
        // 普通文本按字面转义：用户输入里的 . * $ 等不解释
        pattern.push_str(&regex::escape(&options.query));
    }
    let re =
        Regex::new(&pattern).map_err(|e| StudioError::Config(format!("正则表达式无效：{e}")))?;

    let paths = ProjectPaths::new(root);
    let structure = load_structure_for_replace(&paths)?;
    // 卷归属与审稿工作台同口径（chapters.toml 的 volume_order + outline.toml 卷名）；
    // 卷数据损坏只影响卷号归零（同 build_scene_index 的宽容语义），预览不因此失败
    let mut volume_warnings = Vec::new();
    let (volumes, chapter_volumes) = load_volumes(&paths, &mut volume_warnings);
    validate_scope(&structure, &chapter_volumes, scope)?;

    let mut plan = ReplacePlan {
        plan_id,
        project_root: root.display().to_string(),
        book_id: structure.book.id.clone(),
        created_ms,
        options: options.clone(),
        scope: scope.clone(),
        summary: PlanSummary::default(),
        fragments: Vec::new(),
        matches: Vec::new(),
        unreadable: Vec::new(),
        plan_hash: String::new(),
    };

    // 严格按阅读序扫一遍：book.chapters → chapter.scenes → scene.fragments。
    // 章号 / 场景号只对结构表里存在的条目编号（同 review.rs），且不受范围影响
    // ——范围命中的片段仍要带上它在全书里的真实位置
    let mut seen: HashSet<&str> = HashSet::new();
    let mut chapter_no = 0usize;
    for ch_id in &structure.book.chapters {
        let Some(chapter) = structure.chapter.get(ch_id) else {
            continue;
        };
        chapter_no += 1;
        let volume_order = chapter_volumes.get(ch_id).copied().unwrap_or(0);
        if !scope_covers_chapter(scope, ch_id, volume_order) {
            continue;
        }
        let volume_name = volumes
            .iter()
            .find(|v| v.order == volume_order)
            .map(|v| v.name.clone());
        let mut scene_no = 0usize;
        for sc_id in &chapter.scenes {
            let Some(scene) = structure.scene.get(sc_id) else {
                continue;
            };
            scene_no += 1;
            if !scope_covers_scene(scope, sc_id) {
                continue;
            }
            for fid in &scene.fragments {
                // 同一片段挂在多个场景时只在首见处处理一次（执行也只写一次）
                if !seen.insert(fid.as_str()) {
                    continue;
                }
                scan_fragment(
                    &paths,
                    &re,
                    options,
                    fid,
                    sc_id,
                    scene.title.clone(),
                    scene_no,
                    ch_id,
                    &chapter.title,
                    chapter_no,
                    volume_order,
                    volume_name.clone(),
                    &mut plan,
                )?;
            }
        }
    }

    plan.summary = summarize(&plan.fragments, &plan.matches, &plan.unreadable);
    plan.plan_hash = compute_plan_hash(
        options,
        scope,
        &plan.fragments,
        &plan.matches,
        &plan.unreadable,
    );
    Ok(plan)
}

/// 读 structure.toml（必须存在且可解析）——两步失败都是 `Config`：
/// 预览是用户动作，缺结构应作为「配置不对」反馈，而不是 IO 故障
fn load_structure_for_replace(paths: &ProjectPaths) -> Result<StructureFile, StudioError> {
    let content = std::fs::read_to_string(paths.structure_toml())
        .map_err(|e| StudioError::Config(format!("读取 structure.toml 失败：{e}")))?;
    StructureFile::from_toml_str(&content)
        .map_err(|e| StudioError::Config(format!("structure.toml 解析失败：{e}")))
}

/// 范围校验：指向不存在的章 / 场景 / 卷立即报错，让用户改条件而不是拿到
/// 一份「扫了 0 个片段」的空计划（那更像是全书没有命中，容易误执行）
fn validate_scope(
    structure: &StructureFile,
    chapter_volumes: &BTreeMap<String, u32>,
    scope: &ReplaceScope,
) -> Result<(), StudioError> {
    match scope {
        ReplaceScope::All => Ok(()),
        ReplaceScope::Chapter { id } => {
            // 阅读序里有它且定义存在，才算「存在」（只登记没定义的章扫不出内容）
            let exists = structure.book.chapters.iter().any(|c| c == id)
                && structure.chapter.contains_key(id);
            if exists {
                Ok(())
            } else {
                Err(StudioError::Config(format!("章节不存在：{id}")))
            }
        }
        ReplaceScope::Scene { id } => {
            // 场景必须挂在阅读序的已定义章节下；孤悬（没挂进任何章）扫不到
            let exists = structure
                .book
                .chapters
                .iter()
                .filter_map(|ch_id| structure.chapter.get(ch_id))
                .any(|ch| {
                    ch.scenes
                        .iter()
                        .any(|sc| sc == id && structure.scene.contains_key(sc))
                });
            if exists {
                Ok(())
            } else {
                Err(StudioError::Config(format!("场景不存在：{id}")))
            }
        }
        ReplaceScope::Volume { order } => {
            let exists = structure.book.chapters.iter().any(|ch_id| {
                structure.chapter.contains_key(ch_id)
                    && chapter_volumes.get(ch_id).copied().unwrap_or(0) == *order
            });
            if exists {
                Ok(())
            } else if *order == 0 {
                Err(StudioError::Config("卷不存在：未分卷（order 0）".into()))
            } else {
                Err(StudioError::Config(format!("卷不存在：第 {order} 卷")))
            }
        }
    }
}

fn scope_covers_chapter(scope: &ReplaceScope, chapter_id: &str, volume_order: u32) -> bool {
    match scope {
        ReplaceScope::All => true,
        ReplaceScope::Volume { order } => volume_order == *order,
        ReplaceScope::Chapter { id } => id == chapter_id,
        ReplaceScope::Scene { .. } => true,
    }
}

fn scope_covers_scene(scope: &ReplaceScope, scene_id: &str) -> bool {
    match scope {
        ReplaceScope::Scene { id } => id == scene_id,
        _ => true,
    }
}

/// 扫一个片段：读文件 → 校验 → 在正文上找全部命中 → 算 `changes`。
/// 无法处理的片段进 `unreadable` 并附原因，绝不进 `fragments` / `matches`
#[allow(clippy::too_many_arguments)]
fn scan_fragment(
    paths: &ProjectPaths,
    re: &Regex,
    options: &MatchOptions,
    fragment_id: &str,
    scene_id: &str,
    scene_title: Option<String>,
    scene_no: usize,
    chapter_id: &str,
    chapter_title: &str,
    chapter_no: usize,
    volume_order: u32,
    volume_name: Option<String>,
    plan: &mut ReplacePlan,
) -> Result<(), StudioError> {
    let mut unreadable = |reason: String| {
        plan.unreadable.push(UnreadableFragment {
            fragment_id: fragment_id.to_string(),
            scene_id: scene_id.to_string(),
            chapter_id: chapter_id.to_string(),
            reason,
        })
    };

    // ID 前缀决定路径；推导不出路径的 ID 无法定位文件（结构里的脏数据）
    let Some(path) = paths.file_for_id(fragment_id) else {
        unreadable("无效的片段 ID".into());
        return Ok(());
    };
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            unreadable("片段文件不存在".into());
            return Ok(());
        }
        Err(e) => {
            unreadable(format!("读取片段文件失败：{e}"));
            return Ok(());
        }
    };
    // 解析只做校验（frontmatter 合法、id 与文件名一致）；正文口径用
    // `fragment_body`——它是文件内容的后缀切片，frontmatter 永不参与匹配，
    // 命中区间相对正文（即该切片）计算
    if let Err(e) = FragmentFile::parse_with_filename_check(&content, fragment_id) {
        unreadable(format!("片段文件解析失败：{e}"));
        return Ok(());
    }
    let body = crate::fragment::fragment_body(&content);

    // 只扫原文一遍；零长度命中立即失败（会让批量替换变成批量插入，必须挡在计划外）
    let mut plan_matches: Vec<PlanMatch> = Vec::new();
    for caps in re.captures_iter(body) {
        let Some(m) = caps.get(0) else {
            continue;
        };
        if m.start() == m.end() {
            return Err(StudioError::Config(
                "正则表达式能匹配空内容，请修改表达式（例如把 * 换成 +）".into(),
            ));
        }
        let replaced = if options.regex {
            // 正则模式展开 `$1` / `${name}` / `$$`（regex 库的替换语法）
            let mut expanded = String::new();
            caps.expand(&options.replacement, &mut expanded);
            expanded
        } else {
            // 普通文本按字面：替换内容里的 `$` 就是 `$`
            options.replacement.clone()
        };
        plan_matches.push(PlanMatch {
            id: format!("{fragment_id}#{}", plan_matches.len()),
            fragment_id: fragment_id.to_string(),
            ordinal: plan_matches.len(),
            start: m.start(),
            end: m.end(),
            matched: m.as_str().to_string(),
            replaced,
            context_before: context_before(body, m.start()),
            context_after: context_after(body, m.end()),
        });
    }
    if plan_matches.is_empty() {
        return Ok(());
    }

    // 应用全部命中后的正文（同一遍区间拼接，结果里再出现查找文本不会重替换）；
    // 与原正文完全相同 = 替换没有效果，不进入写入范围
    let refs: Vec<&PlanMatch> = plan_matches.iter().collect();
    let new_body = apply_matches(body, &refs)?;
    let changes = new_body != body;

    // 指纹覆盖整个片段文件（含 frontmatter）：执行前按它核对「内容没变过」
    let fingerprint = content_fingerprint(&content);
    let match_count = plan_matches.len();
    plan.fragments.push(PlanFragment {
        fragment_id: fragment_id.to_string(),
        scene_id: scene_id.to_string(),
        scene_title,
        scene_no,
        chapter_id: chapter_id.to_string(),
        chapter_title: chapter_title.to_string(),
        chapter_no,
        volume_order,
        volume_name,
        fingerprint,
        match_count,
        changes,
    });
    plan.matches.extend(plan_matches);
    Ok(())
}

/// 命中前至多 [`CONTEXT_CHARS`] 个**字符**（按字符数切，避免切坏多字节字符）
fn context_before(body: &str, start: usize) -> String {
    let prefix = &body[..start];
    // 倒数第 CONTEXT_CHARS 个字符的字节起点；不足时从头取
    let from = prefix
        .char_indices()
        .rev()
        .nth(CONTEXT_CHARS - 1)
        .map_or(0, |(i, _)| i);
    prefix[from..].to_string()
}

/// 命中后至多 [`CONTEXT_CHARS`] 个字符
fn context_after(body: &str, end: usize) -> String {
    let suffix = &body[end..];
    // 第 CONTEXT_CHARS + 1 个字符的字节起点即截断点；不足时取到结尾
    let len = suffix
        .char_indices()
        .nth(CONTEXT_CHARS)
        .map_or(suffix.len(), |(i, _)| i);
    suffix[..len].to_string()
}

/// 总览计数。涉及面（场景 / 章节 / 卷）按**有命中的片段**所属去重——
/// 没有命中的部分对替换计划没有意义
fn summarize(
    fragments: &[PlanFragment],
    matches: &[PlanMatch],
    unreadable: &[UnreadableFragment],
) -> PlanSummary {
    let scenes: HashSet<&str> = fragments.iter().map(|f| f.scene_id.as_str()).collect();
    let chapters: HashSet<&str> = fragments.iter().map(|f| f.chapter_id.as_str()).collect();
    // 卷按 volume_order 去重：order 0（未分卷）也算一个
    let volumes: HashSet<u32> = fragments.iter().map(|f| f.volume_order).collect();
    PlanSummary {
        total_matches: matches.len(),
        matched_fragments: fragments.len(),
        changed_fragments: fragments.iter().filter(|f| f.changes).count(),
        scenes: scenes.len(),
        chapters: chapters.len(),
        volumes: volumes.len(),
        unchanged_fragments: fragments.iter().filter(|f| !f.changes).count(),
        unreadable_fragments: unreadable.len(),
    }
}

/// 计划指纹的规范化输入：条件、范围、各片段指纹与命中区间、无法处理清单。
///
/// 覆盖「同一内容重算恒同、任何一处变化必不同」所需的全部字段——匹配原文与
/// 替换文本由（条件 + 指纹 + 区间）唯一决定，不必重复进摘要；片段正文变化会
/// 改变指纹，条件变化直接进摘要。行式拼接 + FNV-128（[`content_fingerprint`]）
/// 足够做「变没变」的判定，不作安全用途
fn compute_plan_hash(
    options: &MatchOptions,
    scope: &ReplaceScope,
    fragments: &[PlanFragment],
    matches: &[PlanMatch],
    unreadable: &[UnreadableFragment],
) -> String {
    let mut input = String::from("replace-plan/1\n");
    input.push_str(&format!("query={}\n", options.query));
    input.push_str(&format!("replacement={}\n", options.replacement));
    input.push_str(&format!("case_sensitive={}\n", options.case_sensitive));
    input.push_str(&format!("regex={}\n", options.regex));
    match scope {
        ReplaceScope::All => input.push_str("scope=all\n"),
        ReplaceScope::Volume { order } => input.push_str(&format!("scope=volume:{order}\n")),
        ReplaceScope::Chapter { id } => input.push_str(&format!("scope=chapter:{id}\n")),
        ReplaceScope::Scene { id } => input.push_str(&format!("scope=scene:{id}\n")),
    }
    for f in fragments {
        input.push_str(&format!(
            "fragment:{}:{}:{}\n",
            f.fragment_id, f.fingerprint, f.match_count
        ));
    }
    for m in matches {
        input.push_str(&format!(
            "match:{}:{}:{}:{}\n",
            m.fragment_id, m.ordinal, m.start, m.end
        ));
    }
    for u in unreadable {
        input.push_str(&format!("unreadable:{}\n", u.fragment_id));
    }
    content_fingerprint(&input)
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
/// 空切片返回原文。区间越界、落在字符边界之外、乱序或重叠，或命中原文与
/// 正文区间不一致 → `Config`（计划由引擎产出，正常不会触发；这是执行前的
/// 最后一道防线，命中原文对不上说明计划已过期，宁可拒绝也不写坏正文）。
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
        if &body[m.start..m.end] != m.matched.as_str() {
            return Err(StudioError::Config(format!(
                "片段 {} 第 {} 处命中的原文与正文不一致（{}..{}），计划已过期，请重新预览",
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

// ============================================================================
// Tests — apply_matches 是执行阶段改写正文的最后一道区间防线（单元测试钉住）
// ============================================================================

#[cfg(test)]
mod apply_matches_tests {
    use super::*;

    /// 造一条区间命中。`matched` 取正文对应切片：执行前要核对命中原文，
    /// 测试辅助也必须给真实值；区间本身非法时切不出内容（区间校验会先拦截），
    /// 此时置空——命中原文核对只对合法区间生效
    fn m(body: &str, start: usize, end: usize, replaced: &str) -> PlanMatch {
        PlanMatch {
            id: format!("f_0001#{start}"),
            fragment_id: "f_0001".into(),
            ordinal: 0,
            start,
            end,
            matched: body.get(start..end).unwrap_or_default().to_string(),
            replaced: replaced.into(),
            context_before: String::new(),
            context_after: String::new(),
        }
    }

    /// 空切片：原文返回（没有命中就一个字都不动）
    #[test]
    fn empty_matches_returns_body_unchanged() {
        let body = "林风推开门。\n";
        assert_eq!(apply_matches(body, &[]).unwrap(), body);
    }

    /// 多处命中按序拼接：区间之间的原文、替换文本、尾部都各就各位
    /// （汉字 3 字节：三处「林风」各占 6 字节）
    #[test]
    fn applies_matches_in_order() {
        let body = "林风走过来，林风坐下，林风笑了。";
        let m0 = m(body, 0, 6, "阿远");
        let m1 = m(body, 18, 24, "阿远");
        let m2 = m(body, 33, 39, "阿远");
        let out = apply_matches(body, &[&m0, &m1, &m2]).unwrap();
        assert_eq!(out, "阿远走过来，阿远坐下，阿远笑了。");
    }

    /// 替换文本包含原查找文本：单遍区间拼接，结果里再次出现的查找文本
    /// 不会被重复替换（否则「林风」→「林风少爷」会无限膨胀）
    #[test]
    fn replacement_containing_query_is_not_re_replaced() {
        let body = "林风来了";
        let m0 = m(body, 0, 6, "林风少爷");
        let out = apply_matches(body, &[&m0]).unwrap();
        assert_eq!(out, "林风少爷来了");
        assert_eq!(out.matches("林风少爷").count(), 1);
    }

    /// 命中原文核对：计划里的 `matched` 与正文区间不一致 → `Config`，文案
    /// 带片段 ID 与第几处，并说明计划已过期（正文与区间一致才会被应用）
    #[test]
    fn rejects_body_not_matching_matched_text() {
        let body = "林风走进客栈。";
        let mut m0 = m(body, 0, 6, "阿远");
        assert_eq!(m0.matched, "林风");
        // 区间仍合法，但计划里的命中原文过期（正文被改过、指纹核对被绕过时
        // 这是最后一道防线）
        m0.matched = "阿远".into();
        let err = apply_matches(body, &[&m0]).unwrap_err();
        match err {
            StudioError::Config(msg) => {
                assert!(msg.contains("f_0001"), "要带片段 ID：{msg}");
                assert!(msg.contains("计划已过期"), "要说明计划过期：{msg}");
            }
            other => panic!("期望 Config 错误，实际：{other:?}"),
        }
    }

    /// 区间越界（端点超出正文长度）报错而不是 panic
    #[test]
    fn rejects_out_of_range() {
        let body = "林风";
        let m0 = m(body, 3, 9, "x");
        assert!(apply_matches(body, &[&m0]).is_err());
        let m1 = m(body, 0, 7, "x");
        assert!(apply_matches(body, &[&m1]).is_err());
    }

    /// 非字符边界（落在多字节字符中间）报错——偏移必须是原文上的字符边界
    #[test]
    fn rejects_non_char_boundary() {
        let body = "林风"; // 「林」占 0..3 字节，1 是它的字节中间
        let m0 = m(body, 1, 3, "x");
        assert!(apply_matches(body, &[&m0]).is_err());
        let m1 = m(body, 0, 2, "x");
        assert!(apply_matches(body, &[&m1]).is_err());
    }

    /// 乱序（后一条起点落在已消费区间之前）与重叠都报错：
    /// 计划由引擎按正文顺序产出，这里只兜底防串改（用 ASCII 正文让字节
    /// 偏移一眼可核对，错误原因不会混入「非字符边界」）
    #[test]
    fn rejects_disorder_and_overlap() {
        let body = "abcde";
        let disordered = [m(body, 3, 4, "Y"), m(body, 0, 1, "X")];
        assert!(apply_matches(body, &disordered.iter().collect::<Vec<_>>()).is_err());
        let overlapped = [m(body, 0, 2, "X"), m(body, 1, 3, "Y")];
        assert!(apply_matches(body, &overlapped.iter().collect::<Vec<_>>()).is_err());
        let inside = [m(body, 0, 2, "X"), m(body, 1, 2, "Y")];
        assert!(apply_matches(body, &inside.iter().collect::<Vec<_>>()).is_err());
    }

    /// 相邻（不重叠）命中是合法的：前一条的 end == 后一条的 start
    #[test]
    fn accepts_adjacent_matches() {
        let body = "甲乙丙";
        let adjacent = [m(body, 0, 3, "X"), m(body, 3, 6, "Y")];
        let out = apply_matches(body, &adjacent.iter().collect::<Vec<_>>()).unwrap();
        assert_eq!(out, "XY丙");
    }

    /// 上下文窗按字符数截取，不切坏多字节字符
    #[test]
    fn context_windows_take_chars_not_bytes() {
        // 「林」3 字节：命中前的 40 字符窗取自整段前缀
        let body = format!("{}林风{}", "前".repeat(50), "后".repeat(50));
        let start = 50 * 3;
        let end = start + 6;
        let before = context_before(&body, start);
        let after = context_after(&body, end);
        assert_eq!(before.chars().count(), CONTEXT_CHARS);
        assert_eq!(after.chars().count(), CONTEXT_CHARS);
        assert_eq!(before, "前".repeat(CONTEXT_CHARS));
        assert_eq!(after, "后".repeat(CONTEXT_CHARS));

        // 不足 40 字符时取全部
        assert_eq!(context_before("短的", 6), "短的");
        assert_eq!(context_after("短的", 0), "短的");
    }
}

//! Query Tools — 查询与回顾类工具
//!
//! 集中实现"读取型"聚合查询工具，补齐知识库可查询化与正文可检索化能力：
//! - `get_story_recap`：全书/章节回顾（聚合 scene.summary + 按需 LLM 摘要）
//! - `get_relations`：关系图查询（按实体/类型过滤 SemanticGraph 边）
//! - `query_assertions`：断言查询（按 subject/predicate/object/status 过滤，object 支持反查）
//! - `find_mentions`：实体出场查询（复用 LocationIndex，含显式 anchors + 隐式 mentions）
//! - `search_text`：关键词全文检索（遍历 fragment 正文）
//!
//! 所有工具遵循 studio-lib/tools 的统一约定：
//! - 持有 `ToolContext`，通过 `ctx.paths()` 定位项目文件
//! - 读取型查询优先复用 `story_parser::parse_project` 的 IR + LocationIndex
//! - 返回纯文本多行报告（非 JSON），失败返回中文短语错误信息

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use story_ai_runtime::provider::{GenerateRequest, Message};
use story_ai_runtime::{AiProvider, Tool, ToolDef};
use story_exporter::collect_manuscript;
use story_ir::StableId;
use story_project_format::knowledge_file::AssertionDef;
use story_project_format::{
    AssertionsFile, ChaptersFile, ProjectPaths, RelationDef, RelationTimeDef, RelationsFile,
    ValidityDef,
};

use super::{format_brief, get_str, get_str_opt, no_args, object_schema, Page, Prop, ToolContext};
use crate::scene_index::{
    restrict_story_groups, GroupKind, TimeKind, TimeState, TimelineFilter, TimelineOverview,
};
use crate::timeline::{gap_label, same_time_phrase, shared_time_label, StepKind, TimeStep};

// ============================================================================
// get_story_recap
// ============================================================================

pub struct GetStoryRecapTool {
    ctx: ToolContext,
}
impl GetStoryRecapTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

/// 回顾的详细度
enum Detail {
    /// 每场景一行（标题 + 已有摘要首句或 fragment 截断）
    Brief,
    /// 每场景 2-3 句（默认）
    Normal,
    /// 每场景含关键出场实体与事件
    Detailed,
}

impl Detail {
    fn parse(s: Option<&str>) -> Detail {
        match s {
            Some("brief") => Detail::Brief,
            Some("detailed") => Detail::Detailed,
            _ => Detail::Normal,
        }
    }
}

/// 单次按需生成摘要的 fragment 正文 token 上限（防超长）
const SUMMARIZE_TEXT_MAX_CHARS: usize = 4000;
/// 超过此场景数时不再逐个生成摘要，仅返回结构骨架
const MAX_SCENES_FOR_LLM_SUMMARY: usize = 15;

impl Tool for GetStoryRecapTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "get_story_recap".into(),
            description:
                "回顾已有正文：按章节→场景顺序输出故事进展。优先使用场景已保存的 summary；\
            缺失时会现场生成摘要并自动落盘（下次回顾直接复用，需调用 AI 服务）。\
            用于快速了解前情，比逐个读片段省 token。"
                    .into(),
            parameters: object_schema(vec![
                (
                    "scope",
                    "string",
                    "范围：省略或 'all' 为全书回顾；'chapter:<id>' 限定单章（如 chapter:ch_01）",
                    false,
                )
                    .into(),
                Prop::enumerated(
                    "detail",
                    &["brief", "normal", "detailed"],
                    "详细度：brief=每场景一行 / normal=默认，2-3 句 / detailed=含出场实体",
                    false,
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let scope = get_str_opt(arguments, "scope").unwrap_or_else(|| "all".to_string());
        let detail = Detail::parse(get_str_opt(arguments, "detail").as_deref());

        let parse_output = self.ctx.parse()?;
        let ir = &parse_output.ir;

        // 解析 scope：all 或 chapter:<id>
        let target_chapter: Option<StableId> = if scope == "all" {
            None
        } else if let Some(ch_id) = scope.strip_prefix("chapter:") {
            let sid = StableId::new_unchecked(ch_id);
            if ir.document.get_chapter(&sid).is_none() {
                return Err(format!("章节 '{ch_id}' 不存在"));
            }
            Some(sid)
        } else {
            return Err(format!(
                "无效的 scope '{scope}'（支持 'all' 或 'chapter:<id>'）"
            ));
        };

        // 收集要回顾的章节
        let book_id = ir
            .document
            .all_nodes()
            .find_map(|(id, n)| matches!(n, story_ir::DocNode::Book(_)).then_some(id))
            .ok_or_else(|| "文档结构缺失 Book 根节点".to_string())?;
        let chapter_ids: Vec<StableId> = ir
            .document
            .children_of(book_id)
            .iter()
            .filter(|c| target_chapter.as_ref().is_none_or(|t| *t == **c))
            .cloned()
            .collect();

        if chapter_ids.is_empty() {
            return Ok("尚无章节内容，无法回顾。".to_string());
        }

        // 场景过多（长篇全书回顾）：降级为章节粒度，防止几千行输出撑爆上下文
        const RECAP_SCENE_COLLAPSE_THRESHOLD: usize = 200;
        let total_scenes: usize = chapter_ids
            .iter()
            .map(|ch| ir.document.scenes_of_chapter(ch).len())
            .sum();
        let degraded = total_scenes > RECAP_SCENE_COLLAPSE_THRESHOLD;

        // 第一遍：统计需要生成摘要的场景数（cost 控制），并记录明细防误读
        let mut pending_scenes: Vec<String> = Vec::new();
        for ch_id in &chapter_ids {
            for sc_id in ir.document.scenes_of_chapter(ch_id) {
                let scene = match ir.document.get_scene(sc_id) {
                    Some(s) => s,
                    None => continue,
                };
                if scene.summary.as_ref().is_none_or(|s| s.trim().is_empty()) {
                    let title = scene.title.as_deref().unwrap_or("无标题");
                    pending_scenes.push(format!("{sc_id} {title}"));
                }
            }
        }
        let scenes_needing_summary = pending_scenes.len();

        let llm_available = self.ctx.provider.is_some();
        let will_generate = scenes_needing_summary > 0 && llm_available;
        // 若需生成摘要的场景过多，拒绝逐个生成（避免高成本），降级为结构骨架
        let suppress_generation =
            will_generate && scenes_needing_summary > MAX_SCENES_FOR_LLM_SUMMARY;

        let mut out = String::new();
        out.push_str("故事回顾:\n");
        if target_chapter.is_some() {
            out.push_str(&format!("  范围: {scope}\n"));
        }
        out.push_str(&format!("  章节数: {}\n", chapter_ids.len()));
        if scenes_needing_summary > 0 {
            let shown: Vec<&str> = pending_scenes.iter().take(6).map(|s| s.as_str()).collect();
            let more = if pending_scenes.len() > 6 {
                format!(" 等 {}", pending_scenes.len())
            } else {
                String::new()
            };
            out.push_str(&format!(
                "  待摘要场景: {}（{}{more}）",
                scenes_needing_summary,
                shown.join("、")
            ));
            if !llm_available {
                out.push_str("（无 provider，使用正文截断代替）");
            } else if suppress_generation {
                out.push_str(&format!(
                    "（数量超过 {MAX_SCENES_FOR_LLM_SUMMARY}，跳过自动生成，建议按章节分批回顾）"
                ));
            }
            out.push('\n');
        }
        if degraded {
            out.push_str(&format!(
                "  （全书 {} 个场景，超过 {RECAP_SCENE_COLLAPSE_THRESHOLD}，已折叠为章节粒度；\
                 需要场景细节请用 scope=chapter:<id> 分章回顾）\n",
                total_scenes,
            ));
        }
        out.push('\n');

        let provider = self.ctx.provider.as_ref();
        let paths = self.ctx.paths();
        // LLM 真摘要自动落盘（下次回顾复用，不再重复生成）；
        // 降级的正文截断不落盘——写进 summary 字段会污染元数据
        let mut persisted_count = 0usize;
        let mut truncated_count = 0usize;

        for ch_id in &chapter_ids {
            let chapter = match ir.document.get_chapter(ch_id) {
                Some(c) => c,
                None => continue,
            };
            out.push_str(&format!("## {} {}\n", ch_id, chapter.title));

            let scene_ids = ir.document.scenes_of_chapter(ch_id);
            if scene_ids.is_empty() {
                out.push_str("  （本章无场景）\n\n");
                continue;
            }

            // 降级模式：本章一行（场景标题 + 已有摘要首句，整章截断），
            // 不再做 POV / 实体明细 / 现场生成摘要
            if degraded {
                let parts: Vec<String> = scene_ids
                    .iter()
                    .filter_map(|sc_id| {
                        let scene = ir.document.get_scene(sc_id)?;
                        let title = scene.title.as_deref().unwrap_or("无标题");
                        Some(
                            match scene.summary.as_ref().filter(|s| !s.trim().is_empty()) {
                                Some(s) => format!("{title}：{}", format_brief(s.trim(), 40)),
                                None => title.to_string(),
                            },
                        )
                    })
                    .collect();
                out.push_str(&format!("  {}\n\n", format_brief(&parts.join("；"), 300)));
                continue;
            }

            for sc_id in scene_ids {
                let scene = match ir.document.get_scene(sc_id) {
                    Some(s) => s,
                    None => continue,
                };
                let title = scene.title.as_deref().unwrap_or("无标题");
                // 时间线索（有则附注，供跨场景时序判断）
                let mut time_note = String::new();
                if let Some(cal) = &scene.story_time {
                    time_note = cal.year.to_string();
                }
                if let Some(anchor) = &scene.story_time_anchor {
                    if !time_note.is_empty() {
                        time_note.push('，');
                    }
                    time_note.push_str(anchor);
                }
                if let Some(gap) = &scene.story_time_gap {
                    if !time_note.is_empty() {
                        time_note.push('，');
                    }
                    time_note.push_str(&format!("距前 {gap}"));
                }
                if time_note.is_empty() {
                    out.push_str(&format!("- 场景 {sc_id}: {title}\n"));
                } else {
                    out.push_str(&format!("- 场景 {sc_id}: {title}（{time_note}）\n"));
                }

                // POV（detailed 时显示）
                if matches!(detail, Detail::Detailed) {
                    if let Some(pov) = &scene.pov {
                        let pov_name = ir
                            .semantic
                            .get(pov)
                            .map(|n| n.display_name().to_string())
                            .unwrap_or_else(|| pov.as_str().to_string());
                        out.push_str(&format!("  POV: {pov_name}\n"));
                    }
                }

                // 摘要：优先用已存的 summary
                let summary =
                    if let Some(s) = scene.summary.as_ref().filter(|s| !s.trim().is_empty()) {
                        Some(s.clone())
                    } else {
                        // 缺失 → 现场生成或降级
                        let fragments = ir.document.fragments_of_scene(sc_id);
                        match self.summarize_scene(
                            provider,
                            fragments,
                            &ir.document,
                            suppress_generation,
                        )? {
                            Some(gen) => {
                                if gen.from_llm
                                    && persist_scene_summary(&paths, sc_id.as_str(), &gen.text)
                                {
                                    persisted_count += 1;
                                }
                                if !gen.from_llm {
                                    truncated_count += 1;
                                }
                                Some(gen.text)
                            }
                            None => None,
                        }
                    };

                if let Some(s) = summary {
                    let trimmed = match detail {
                        Detail::Brief => format_brief(s.trim(), 80),
                        Detail::Normal => format_brief(s.trim(), 240),
                        Detail::Detailed => format_brief(s.trim(), 400),
                    };
                    out.push_str(&format!("  摘要: {trimmed}\n"));
                } else {
                    out.push_str("  摘要: （无正文，无法生成）\n");
                }

                // detailed：列出该场景出场的实体
                if matches!(detail, Detail::Detailed) {
                    let mut entities: Vec<String> = Vec::new();
                    for fid in ir.document.fragments_of_scene(sc_id) {
                        if let Some(frag) = ir.document.get_fragment(fid) {
                            for anchor in &frag.anchors {
                                let name = ir
                                    .semantic
                                    .get(&anchor.entity)
                                    .map(|n| n.display_name().to_string())
                                    .unwrap_or_else(|| anchor.entity.as_str().to_string());
                                let entry = format!("{name}({})", anchor.entity);
                                if !entities.contains(&entry) {
                                    entities.push(entry);
                                }
                            }
                        }
                    }
                    if !entities.is_empty() {
                        out.push_str(&format!("  出场: {}\n", entities.join(", ")));
                    }
                }
            }
            out.push('\n');
        }

        // 现场生成的摘要已自动落盘；降级截断的未落盘（等有 provider 后再回顾一次即可补齐）
        if persisted_count > 0 {
            out.push_str(&format!(
                "提示: 已为 {persisted_count} 个缺失摘要的场景现场生成摘要并自动落盘，下次回顾直接复用。\n"
            ));
        } else if truncated_count > 0 {
            out.push_str(
                "提示: 部分场景无摘要且未能生成（无 provider 或数量超限），本次以正文截断代替（未落盘）。\n",
            );
        }

        Ok(out)
    }
}

/// 现场生成的场景摘要。`from_llm` 区分 LLM 真摘要（值得落盘复用）与
/// 降级用的正文截断（落盘会污染 summary 字段，仅本次展示）。
struct GeneratedSummary {
    text: String,
    from_llm: bool,
}

/// 把现场生成的摘要落盘到 structure.toml（best-effort：失败仅记日志，
/// 不影响回顾输出——落盘是省重复生成的优化项，不属于主流程）。
fn persist_scene_summary(paths: &ProjectPaths, scene_id: &str, summary: &str) -> bool {
    let update = crate::mutations::SceneUpdate {
        title: None,
        pov: None,
        mood: None,
        function: None,
        summary: Some(Some(summary)),
        story_time: None,
    };
    match crate::mutations::update_scene(paths, scene_id, &update) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("[get_story_recap] 摘要落盘失败（scene {scene_id}）: {e}");
            false
        }
    }
}

impl GetStoryRecapTool {
    /// 对一个场景的 fragment 集合生成摘要。
    /// - `suppress=true`：不调 LLM，直接取正文截断（from_llm=false）
    /// - provider=None：取正文截断（from_llm=false）
    /// - 否则：调 LLM 生成（from_llm=true；LLM 失败/空返回时降级截断，from_llm=false）
    fn summarize_scene(
        &self,
        provider: Option<&Arc<dyn AiProvider>>,
        fragment_ids: &[StableId],
        document: &story_ir::DocumentGraph,
        suppress: bool,
    ) -> Result<Option<GeneratedSummary>, String> {
        // 拼接正文
        let mut text = String::new();
        for fid in fragment_ids {
            if let Some(frag) = document.get_fragment(fid) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&frag.text);
            }
        }
        let text = text.trim().to_string();
        if text.is_empty() {
            return Ok(None);
        }

        // 无 provider 或被抑制 → 正文截断
        let provider = match provider {
            Some(p) if !suppress => p,
            _ => {
                return Ok(Some(GeneratedSummary {
                    text: format_brief(&text, 120),
                    from_llm: false,
                }))
            }
        };

        // 调 LLM 生成摘要
        let truncated = format_brief(&text, SUMMARIZE_TEXT_MAX_CHARS);
        let system = crate::prompt_custom::resolve(
            &crate::prompt_custom::SCENE_SUMMARY,
            Some(self.ctx.project_dir.as_path()),
        );
        let user = format!("场景正文：\n\n{truncated}");
        let request = GenerateRequest {
            system,
            messages: vec![Message::user(user)],
            model: String::new(),
            temperature: 0.2,
            max_tokens: 256,
            tools: Vec::new(),
        };

        match super::retry_generate(provider, &request) {
            Ok(resp) => {
                // 剥思考链：部分端点把 reasoning 内联混入 content，会污染摘要
                let summary = crate::llm_json::strip_think(&resp.text).trim().to_string();
                if summary.is_empty() {
                    Ok(Some(GeneratedSummary {
                        text: format_brief(&text, 120),
                        from_llm: false,
                    }))
                } else {
                    Ok(Some(GeneratedSummary {
                        text: summary,
                        from_llm: true,
                    }))
                }
            }
            Err(e) => {
                // LLM 失败不致命，降级为正文截断
                eprintln!("[get_story_recap] 摘要生成失败，降级为正文截断: {e}");
                Ok(Some(GeneratedSummary {
                    text: format_brief(&text, 120),
                    from_llm: false,
                }))
            }
        }
    }
}

// ============================================================================
// get_relations
// ============================================================================

pub struct GetRelationsTool {
    ctx: ToolContext,
}
impl GetRelationsTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for GetRelationsTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "get_relations".into(),
            description: "查询实体之间的关系。可按实体 ID 或关系类型过滤，省略则列出全部（分页）。\
            带生效区间的时变关系会显示边界；传 at_scene（场景/片段 ID）只返回该叙事时点仍成立的关系——\
            查\"某场景时这两人的关系\"必用此参数，否则会混入尚未生效/已过期的关系。"
                .into(),
            parameters: object_schema(vec![
                (
                    "entity_id",
                    "string",
                    "实体 ID（如 c_0001）。提供时返回该实体参与的所有关系（from 或 to）",
                    false,
                ),
                (
                    "relation_type",
                    "string",
                    "关系类型过滤（如 mentor_of / enemy_of / family_of / knows）",
                    false,
                ),
                (
                    "at_scene",
                    "string",
                    "叙事时点过滤（场景/片段 ID）：只返回该位置仍成立的关系（按生效区间与阅读序比较）",
                    false,
                ),
                ("limit", "integer", "最多返回条数（默认 50）", false),
                ("offset", "integer", "跳过前多少条（分页，默认 0）", false),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let entity_filter = get_str_opt(arguments, "entity_id");
        let type_filter = get_str_opt(arguments, "relation_type");
        let at_scene = get_str_opt(arguments, "at_scene");

        let paths = self.ctx.paths();
        let relations_path = paths.relations_toml();
        // 文件不存在视为空（未记录任何关系）
        let file = match std::fs::read_to_string(&relations_path) {
            Ok(content) => RelationsFile::from_toml_str(&content)
                .map_err(|e| format!("解析 relations.toml 失败: {e}"))?,
            Err(_) => RelationsFile::default(),
        };

        // 可选：解析 IR 以便把实体 ID 翻译成名称 + 叙事时点的阅读序比较
        let parse_output = self.ctx.parse().ok();
        let display_name = |id: &str| -> String {
            parse_output
                .as_ref()
                .and_then(|po| po.ir.semantic.get(&StableId::new_unchecked(id)))
                .map(|n| n.display_name().to_string())
                .unwrap_or_else(|| id.to_string())
        };

        // at_scene：叙事坐标按阅读序（ordinal_in）比较；
        // 无窗口的边视为全时段成立
        let scene_ordinal = match (&at_scene, parse_output.as_ref()) {
            (Some(sc), Some(po)) => {
                let sid = StableId::new_unchecked(sc);
                let known = po.ir.document.get_scene(&sid).is_some()
                    || po.ir.document.get_fragment(&sid).is_some();
                if !known {
                    return Err(format!("场景/片段 '{sc}' 不存在，无法作为 at_scene 时点"));
                }
                Some((
                    story_ir::StoryTime::narrative(sid).ordinal_in(&po.ir.document),
                    &po.ir.document,
                ))
            }
            (Some(sc), None) => {
                return Err(format!("无法解析项目结构，不能校验 at_scene '{sc}'"));
            }
            _ => None,
        };

        let mut filtered: Vec<&RelationDef> = file
            .relations
            .iter()
            .filter(|r| {
                let entity_match = entity_filter
                    .as_ref()
                    .is_none_or(|e| e == &r.from || e == &r.to);
                let type_match = type_filter.as_ref().is_none_or(|t| t == &r.relation);
                let time_match = match (&r.valid, &scene_ordinal) {
                    (None, _) | (_, None) => true,
                    (Some(valid), Some((now, doc))) => {
                        let window = valid.to_validity_window();
                        let after_from = window
                            .from
                            .as_ref()
                            .is_none_or(|f| now >= &f.ordinal_in(doc));
                        let before_until = window
                            .until
                            .as_ref()
                            .is_none_or(|u| now < &u.ordinal_in(doc));
                        after_from && before_until
                    }
                };
                entity_match && type_match && time_match
            })
            .collect();

        // 按 id 排序保证输出稳定
        filtered.sort_by_key(|r| r.id.as_str());

        let mut out = String::new();
        let scope_note = if at_scene.is_some() {
            format!(" @ {}", at_scene.as_deref().unwrap_or_default())
        } else {
            String::new()
        };
        let total = filtered.len();
        let paging = Page::from_args(arguments, 50, 200);
        out.push_str(&format!("关系列表({total}){scope_note}:\n"));
        if paging.is_beyond(total) {
            out.push_str(&format!("  {}\n", paging.beyond_message(total, "条关系")));
            return Ok(out);
        }
        if filtered.is_empty() {
            if entity_filter.is_some() || type_filter.is_some() || at_scene.is_some() {
                out.push_str("  （无匹配关系）");
            } else {
                out.push_str("  （尚未记录任何关系，可用 add_relation 添加）");
            }
            return Ok(out);
        }

        // 分页：总数不变，只切出当前页
        let window = paging.window(total);
        let page: Vec<&RelationDef> = filtered
            .into_iter()
            .skip(window.start)
            .take(window.len())
            .collect();
        for r in &page {
            let from_name = display_name(&r.from);
            let to_name = display_name(&r.to);
            let evidence = if r.evidence.is_empty() {
                String::new()
            } else {
                format!(" (证据: {})", r.evidence.join(", "))
            };
            let valid_note = r
                .valid
                .as_ref()
                .map(format_validity_def)
                .unwrap_or_default();
            out.push_str(&format!(
                "  {}: {}({}) --{}--> {}({}){}{}\n",
                r.id, from_name, r.from, r.relation, to_name, r.to, valid_note, evidence
            ));
        }
        let note = paging.note(total);
        if !note.is_empty() {
            out.push_str(&note);
        }
        Ok(out)
    }
}

/// 渲染关系的生效区间（无界边界不显示）。
fn format_validity_def(v: &ValidityDef) -> String {
    let bound = |t: &RelationTimeDef| -> String {
        match &t.scene {
            Some(scene) => format!("场景 {scene}"),
            None => {
                let mut s = t
                    .year
                    .map(|y| y.to_string())
                    .unwrap_or_else(|| "?".to_string());
                if let Some(m) = t.month {
                    s.push_str(&format!("-{m:02}"));
                    if let Some(d) = t.day {
                        s.push_str(&format!("-{d:02}"));
                    }
                }
                s
            }
        }
    };
    let from = v.from.as_ref().map(|t| format!("自 {}", bound(t)));
    let until = v.until.as_ref().map(|t| format!("至 {} 前", bound(t)));
    let parts: Vec<&str> = [from.as_deref(), until.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" [{}]", parts.join(", "))
    }
}

// ============================================================================
// query_assertions
// ============================================================================

pub struct QueryAssertionsTool {
    ctx: ToolContext,
}
impl QueryAssertionsTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

/// object 过滤的宽松匹配：断言 object 是 toml::Value（add_assertion 会按谓词
/// 转类型：alive→布尔、age→整数、其余→字符串），过滤入参恒为字符串，
/// 按各自的自然形态比对（布尔忽略大小写、数字按数值比较）。
fn object_matches(value: &toml::Value, filter: &str) -> bool {
    match value {
        toml::Value::String(s) => s == filter,
        toml::Value::Boolean(b) => filter.eq_ignore_ascii_case(&b.to_string()),
        toml::Value::Integer(i) => filter.parse::<i64>().is_ok_and(|n| n == *i),
        toml::Value::Float(f) => filter.parse::<f64>().is_ok_and(|n| n == *f),
        other => other.to_string() == filter,
    }
}

impl Tool for QueryAssertionsTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "query_assertions".into(),
            description: "查询知识库断言，可按主体、谓词、宾语、状态过滤，默认只返回 active。\
            用于核对角色当前状态（年龄/存活/持有物/位置等）、检查事实一致性。\
            支持反查：predicate+object 组合（如 predicate=located_at + object=o_0004 查「谁在该地点」），\
            不必拉全量自行筛选。"
                .into(),
            parameters: object_schema(vec![
                (
                    "subject",
                    "string",
                    "断言主体（实体 ID，如 c_0001）。省略则不限主体",
                    false,
                ).into(),
                (
                    "predicate",
                    "string",
                    "谓词过滤（如 alive / age / holds / located_at）。省略则不限谓词",
                    false,
                ).into(),
                (
                    "object",
                    "string",
                    "宾语过滤（实体 ID 或值，如 o_0004 / true / 35）。与 predicate 组合可反查。省略则不限宾语",
                    false,
                ).into(),
                Prop::enumerated(
                    "status",
                    &["active", "superseded", "contradicted", "all"],
                    "状态过滤（默认 active）",
                    false,
                ),
                ("limit", "integer", "最多返回条数（默认 50）", false).into(),
                ("offset", "integer", "跳过前多少条（分页，默认 0）", false).into(),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let subject_filter = get_str_opt(arguments, "subject");
        let predicate_filter = get_str_opt(arguments, "predicate");
        let object_filter = get_str_opt(arguments, "object");
        let status_filter =
            get_str_opt(arguments, "status").unwrap_or_else(|| "active".to_string());

        let paths = self.ctx.paths();
        let assertions_path = paths.assertions_toml();
        // 文件不存在视为空
        let file = match std::fs::read_to_string(&assertions_path) {
            Ok(content) => AssertionsFile::from_toml_str(&content)
                .map_err(|e| format!("解析 assertions.toml 失败: {e}"))?,
            Err(_) => AssertionsFile::default(),
        };

        // 可选：解析 IR 以把主体 ID 翻译成名称
        let parse_output = self.ctx.parse().ok();
        let display_name = |id: &str| -> String {
            parse_output
                .as_ref()
                .and_then(|po| po.ir.semantic.get(&StableId::new_unchecked(id)))
                .map(|n| n.display_name().to_string())
                .unwrap_or_else(|| id.to_string())
        };

        let filtered: Vec<&AssertionDef> = file
            .assertions
            .iter()
            .filter(|a| {
                let subj_match = subject_filter.as_ref().is_none_or(|s| s == &a.subject);
                let pred_match = predicate_filter.as_ref().is_none_or(|p| p == &a.predicate);
                let obj_match = object_filter
                    .as_ref()
                    .is_none_or(|o| object_matches(&a.object, o));
                let status_match = status_filter == "all"
                    || status_filter == "active" && (a.status.is_empty() || a.status == "active")
                    || status_filter == a.status;
                subj_match && pred_match && obj_match && status_match
            })
            .collect();

        let mut out = String::new();
        let total = filtered.len();
        let paging = Page::from_args(arguments, 50, 200);
        out.push_str(&format!("断言列表({total}):\n"));
        if paging.is_beyond(total) {
            out.push_str(&format!("  {}\n", paging.beyond_message(total, "条断言")));
            return Ok(out);
        }
        if filtered.is_empty() {
            if subject_filter.is_some() || predicate_filter.is_some() || object_filter.is_some() {
                out.push_str("  （无匹配断言）");
            } else {
                out.push_str("  （知识库为空，可用 add_assertion 添加）");
            }
            return Ok(out);
        }

        // 分页：总数不变，只切出当前页
        let window = paging.window(total);
        let page: Vec<&AssertionDef> = filtered
            .into_iter()
            .skip(window.start)
            .take(window.len())
            .collect();
        for a in &page {
            let subj_name = display_name(&a.subject);
            let status_display = if a.status.is_empty() {
                "active"
            } else {
                a.status.as_str()
            };
            let evidence = if a.evidence.is_empty() {
                String::new()
            } else {
                format!(", 证据: {}", a.evidence.join(", "))
            };
            let valid = a
                .valid
                .as_ref()
                .map(format_assertion_validity)
                .unwrap_or_default();
            out.push_str(&format!(
                "  {}: {}({}).{} = {} ({}){}{}\n",
                a.id, subj_name, a.subject, a.predicate, a.object, status_display, valid, evidence
            ));
        }
        let note = paging.note(total);
        if !note.is_empty() {
            out.push_str(&note);
        }
        Ok(out)
    }
}

/// 渲染断言的生效区间（场景锚或绝对历法，无界边界不显示）。
fn format_assertion_validity(v: &story_project_format::knowledge_file::ValidityDef) -> String {
    let bound = |t: &story_project_format::knowledge_file::StoryTimeDef| -> String {
        match &t.scene {
            Some(scene) => format!("场景 {scene}"),
            None => {
                let mut s = t
                    .year
                    .map(|y| y.to_string())
                    .unwrap_or_else(|| "?".to_string());
                if let Some(m) = t.month {
                    s.push_str(&format!("-{m:02}"));
                    if let Some(d) = t.day {
                        s.push_str(&format!("-{d:02}"));
                    }
                }
                s
            }
        }
    };
    let from = v.from.as_ref().map(|t| format!(", 自 {}", bound(t)));
    let until = v.until.as_ref().map(|t| format!(", 至 {} 前", bound(t)));
    let parts: Vec<&str> = [from.as_deref(), until.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        parts.concat()
    }
}

// ============================================================================
// find_mentions
// ============================================================================

pub struct FindMentionsTool {
    ctx: ToolContext,
}
impl FindMentionsTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for FindMentionsTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "find_mentions".into(),
            description: "查找实体在正文中的出场记录（含显式锚点与隐式文本匹配）：\
            出场列表 + 类型（appears/mentioned/referenced）+ 所属场景 + 正文摘要。\
            可用 scope（chapter:<id> / scene:<id>）限定章节或场景，结果多时分页。\
            用于检查角色/道具的历史出场、核对一致性、避免重复描述。"
                .into(),
            parameters: object_schema(vec![
                ("entity_id", "string", "实体 ID（如 c_0001）", true),
                (
                    "scope",
                    "string",
                    "范围：省略为全书；'chapter:<id>' 限定章节；'scene:<id>' 限定场景",
                    false,
                ),
                ("limit", "integer", "最多列出的片段数（默认 50）", false),
                (
                    "offset",
                    "integer",
                    "跳过前多少个片段（分页，默认 0）",
                    false,
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let entity_id = get_str(arguments, "entity_id")?;
        let scope = get_str_opt(arguments, "scope");
        let parse_output = self.ctx.parse()?;
        let sid = StableId::new_unchecked(&entity_id);
        let document = &parse_output.ir.document;

        // 解析 scope（与 search_text 同语法）
        let scope_chapter: Option<StableId> = scope
            .as_deref()
            .and_then(|s| s.strip_prefix("chapter:"))
            .map(StableId::new_unchecked);
        let scope_scene: Option<StableId> = scope
            .as_deref()
            .and_then(|s| s.strip_prefix("scene:"))
            .map(StableId::new_unchecked);
        if let Some(ch) = &scope_chapter {
            if document.get_chapter(ch).is_none() {
                return Err(format!("章节 '{}' 不存在", ch));
            }
        }
        if let Some(sc) = &scope_scene {
            if document.get_scene(sc).is_none() {
                return Err(format!("场景 '{}' 不存在", sc));
            }
        }
        let in_scope = |fid: &StableId| -> bool {
            let owner = document.scene_of_fragment(fid);
            if let Some(sc) = &scope_scene {
                return owner.is_some_and(|s| s == sc);
            }
            if let Some(ch) = &scope_chapter {
                return owner
                    .and_then(|s| document.chapter_of_scene(s))
                    .is_some_and(|c| c == ch);
            }
            true
        };

        // 实体存在性校验
        if parse_output.ir.semantic.get(&sid).is_none() {
            // 退一步：检查磁盘文件是否存在（可能尚未编译进 IR）
            let paths = self.ctx.paths();
            if paths.file_for_id(&entity_id).is_none_or(|p| !p.exists()) {
                return Err(format!("实体 '{entity_id}' 不存在"));
            }
        }

        // 出场记录：优先用 LocationIndex（含显式 anchors + 隐式 mentions）；
        // 若为空则回退扫描 fragment 的显式 anchors（与 get_entity_detail 一致）。
        let mut appearances: Vec<(StableId, String)> = parse_output
            .location_index
            .appearances_of(&sid)
            .iter()
            .map(|a| (a.fragment.clone(), format!("{}", a.role)))
            .collect();

        if appearances.is_empty() {
            // 回退：直接扫描 fragment 的显式 anchors
            for (fid, fnode) in document.all_fragments() {
                if fnode.anchors.iter().any(|a| a.entity == sid) {
                    let role = fnode
                        .anchors
                        .iter()
                        .find(|a| a.entity == sid)
                        .map(|a| format!("{}", a.role))
                        .unwrap_or_else(|| "appears".to_string());
                    appearances.push((fid.clone(), role));
                }
            }
        }

        // scope 过滤
        appearances.retain(|(fid, _)| in_scope(fid));

        if appearances.is_empty() {
            return Ok(format!("实体 {entity_id} 无出场记录。"));
        }

        let entity_name = parse_output
            .ir
            .semantic
            .get(&sid)
            .map(|n| n.display_name().to_string())
            .unwrap_or_else(|| entity_id.clone());

        // 按片段去重：同一片段内多次出现合并为一条（×N 计数）
        let mut grouped: Vec<(StableId, String, usize)> = Vec::new();
        for (fid, role) in appearances {
            if let Some(entry) = grouped.iter_mut().find(|(f, _, _)| *f == fid) {
                entry.2 += 1;
            } else {
                grouped.push((fid, role, 1));
            }
        }
        let total_mentions: usize = grouped.iter().map(|(_, _, n)| n).sum();

        let mut out = String::new();
        out.push_str(&format!(
            "实体 {}({}) 出场记录({} 个片段，共 {} 次):\n",
            entity_name,
            entity_id,
            grouped.len(),
            total_mentions
        ));

        // 分页：高频实体全书几百条会撑爆上下文，默认只列前 50 个片段
        let total = grouped.len();
        let paging = Page::from_args(arguments, 50, 200);
        let window = paging.window(total);

        for (frag_id, role, count) in &grouped[window.clone()] {
            let scene_title = document
                .scene_of_fragment(frag_id)
                .and_then(|sid| document.get_scene(sid))
                .and_then(|s| s.title.clone())
                .unwrap_or_else(|| "无标题".to_string());
            let text = document
                .get_fragment(frag_id)
                .map(|f| format_brief(&f.text, 80))
                .unwrap_or_else(|| "（正文缺失）".to_string());
            let times = if *count > 1 {
                format!(" ×{}", count)
            } else {
                String::new()
            };
            out.push_str(&format!(
                "  {}[{}] [{}] 场景「{}」: \"{}\"\n",
                frag_id, times, role, scene_title, text
            ));
        }
        if paging.is_beyond(total) {
            out.push_str(&format!(
                "  ……{}。\n",
                paging.beyond_message(total, "个片段")
            ));
        } else if window.start > 0 || window.end < total {
            let end = window.end;
            let more = total - end;
            out.push_str(&format!(
                "  ……共 {total} 个片段，已列出第 {}–{end} 条（{} 条）。{}",
                window.start + 1,
                window.len(),
                if more > 0 {
                    format!("还有 {more} 个片段未列出：传 offset={end} 查看后续，或用 scope（chapter:<id> / scene:<id>）缩小范围。\n")
                } else {
                    "\n".to_string()
                }
            ));
        }
        Ok(out)
    }
}

// ============================================================================
// search_text
// ============================================================================

pub struct SearchTextTool {
    ctx: ToolContext,
}
impl SearchTextTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

/// 单页默认列出的命中片段数（结果多时分页）
const SEARCH_MAX_RESULTS: usize = 30;
/// 单条命中上下文窗口（前后各取的字符数）
const SEARCH_CONTEXT_CHARS: usize = 40;

impl Tool for SearchTextTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "search_text".into(),
            description: "在正文中全文检索关键词，返回匹配片段及上下文。\
            可限定范围（chapter:<id> 或 scene:<id>），默认全书。\
            用于查找物品/地点/角色的具体引用、核对前后描述一致性。"
                .into(),
            parameters: object_schema(vec![
                ("query", "string", "搜索关键词", true),
                (
                    "scope",
                    "string",
                    "范围：省略为全书；'chapter:<id>' 限定章节；'scene:<id>' 限定场景",
                    false,
                ),
                ("limit", "integer", "最多列出摘录的片段数（默认 30）", false),
                (
                    "offset",
                    "integer",
                    "跳过前多少个匹配片段（分页，默认 0）",
                    false,
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let query = get_str(arguments, "query")?;
        let scope = get_str_opt(arguments, "scope");
        let parse_output = self.ctx.parse()?;
        let document = &parse_output.ir.document;

        // 解析 scope
        let scope_chapter: Option<StableId> = scope
            .as_deref()
            .and_then(|s| s.strip_prefix("chapter:"))
            .map(StableId::new_unchecked);
        let scope_scene: Option<StableId> = scope
            .as_deref()
            .and_then(|s| s.strip_prefix("scene:"))
            .map(StableId::new_unchecked);
        if let Some(ch) = &scope_chapter {
            if document.get_chapter(ch).is_none() {
                return Err(format!("章节 '{}' 不存在", ch));
            }
        }
        if let Some(sc) = &scope_scene {
            if document.get_scene(sc).is_none() {
                return Err(format!("场景 '{}' 不存在", sc));
            }
        }

        let query_lower = query.to_lowercase();
        // 命中的片段（阅读序）与各自的出现次数：分页以「命中片段」为单位，
        // 表头的片段数是全部命中片段数，不是本页列出的条数
        let mut matched: Vec<(StableId, usize)> = Vec::new();
        let mut total_occurrences: usize = 0;
        let mut matched_fragments = 0;

        for (fid, frag) in document.all_fragments() {
            // scope 过滤
            if let Some(sc) = &scope_scene {
                let belongs = document.scene_of_fragment(fid).is_some_and(|s| s == sc);
                if !belongs {
                    continue;
                }
            } else if let Some(ch) = &scope_chapter {
                let belongs = document
                    .scene_of_fragment(fid)
                    .and_then(|s| document.chapter_of_scene(s))
                    .is_some_and(|c| c == ch);
                if !belongs {
                    continue;
                }
            }

            let count_in_fragment = frag.text.to_lowercase().match_indices(&query_lower).count();
            if count_in_fragment == 0 {
                continue;
            }
            total_occurrences += count_in_fragment;
            matched_fragments += 1;
            matched.push((fid.clone(), count_in_fragment));
        }

        let paging = Page::from_args(arguments, SEARCH_MAX_RESULTS, 200);
        let mut out = String::new();
        let scope_desc = scope.as_deref().unwrap_or("全书");
        out.push_str(&format!(
            "搜索 '{}' 结果：共 {} 次出现，分布在 {} 个片段 [范围: {}]\n",
            query, total_occurrences, matched_fragments, scope_desc
        ));
        if matched.is_empty() {
            out.push_str("  （无匹配）");
            return Ok(out);
        }
        if paging.is_beyond(matched_fragments) {
            out.push_str(&format!(
                "  {}\n",
                paging.beyond_message(matched_fragments, "个片段命中")
            ));
            return Ok(out);
        }

        let window = paging.window(matched_fragments);
        for (fid, cnt) in &matched[window.clone()] {
            let Some(frag) = document.get_fragment(fid) else {
                continue;
            };
            let scene_title = document
                .scene_of_fragment(fid)
                .and_then(|s| document.get_scene(s))
                .and_then(|s| s.title.clone())
                .unwrap_or_else(|| "无标题".to_string());
            // 取首个匹配位置构造摘录（最具代表性）。范围是原文字节；高亮的
            // 字符数按原文里实际命中的范围算（大小写折叠可能改变字节数与字符数）
            let hit = find_ci(&frag.text, &query_lower).unwrap_or(0..0);
            let hit_chars = frag.text.get(hit.clone()).map_or(0, |s| s.chars().count());
            let excerpt = build_excerpt(
                &frag.text,
                hit.start,
                hit_chars.max(1),
                SEARCH_CONTEXT_CHARS,
            );
            out.push_str(&format!(
                "  {} 场景「{}」 (×{}): \"{}\"\n",
                fid, scene_title, cnt, excerpt
            ));
        }
        let note = paging.note(matched_fragments);
        if !note.is_empty() {
            out.push_str(&format!("\n{note}"));
        }
        Ok(out)
    }
}

/// 在 `text` 里做大小写不敏感的查找，返回**原文**的字节范围。
///
/// 不能拿小写副本的字节偏移去切原文：[`str::to_lowercase`] 并不保长
/// （"İ" 小写成 "i̇"，2 字节变 3 字节），偏移错位后会切在字符中间而 panic，
/// 或者高亮到相邻的字符上。
///
/// 小写前后字节等长、且原文对应切片小写后确实是关键词时，偏移一一对应
/// （绝大多数文本走这条快路径）；否则把小写副本里的命中区间逐字符映射回
/// 原文——原文字符的小写形态与命中区间有交集，就算命中的一部分。
fn find_ci(text: &str, needle_lower: &str) -> Option<std::ops::Range<usize>> {
    if needle_lower.is_empty() {
        return None;
    }
    let lowered = text.to_lowercase();
    let hit = lowered.find(needle_lower)?;
    let hit_end = hit + needle_lower.len();
    if lowered.len() == text.len()
        && text
            .get(hit..hit_end)
            .is_some_and(|slice| slice.to_lowercase() == needle_lower)
    {
        return Some(hit..hit_end);
    }

    let low_len = |ch: char| ch.to_lowercase().map(char::len_utf8).sum::<usize>();
    let mut lowered_pos = 0usize;
    let mut start = None;
    let mut end = text.len();
    for (orig_start, ch) in text.char_indices() {
        if lowered_pos >= hit_end {
            // 这个字符已在命中区间之后：命中到此为止
            end = orig_start;
            break;
        }
        let width = low_len(ch);
        if start.is_none() && lowered_pos + width > hit {
            start = Some(orig_start);
        }
        lowered_pos += width;
    }
    Some(start?..end)
}
/// 构造带上下文窗的摘录，用【】标记命中片段
pub(crate) fn build_excerpt(
    text: &str,
    hit_byte_idx: usize,
    query_len: usize,
    context_chars: usize,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let hit_char_idx = text[..hit_byte_idx.min(text.len())].chars().count();
    let total = chars.len();

    let start = hit_char_idx.saturating_sub(context_chars);
    let end = (hit_char_idx + query_len + context_chars).min(total);

    let mut excerpt = String::new();
    if start > 0 {
        excerpt.push('…');
    }
    for (i, c) in chars[start..end].iter().enumerate() {
        let global = start + i;
        if global == hit_char_idx {
            excerpt.push('【');
        }
        excerpt.push(*c);
        if global + 1 == hit_char_idx + query_len {
            excerpt.push('】');
        }
    }
    if end < total {
        excerpt.push('…');
    }
    excerpt
}

// ============================================================================
// get_character_state
// ============================================================================

pub struct GetCharacterStateTool {
    ctx: ToolContext,
}
impl GetCharacterStateTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

/// 写作最前沿场景：阅读序中最后一个设置了 POV 的场景。
///
/// 供缺参工具（如 get_character_state 未传 entity_id）做默认回退——
/// 阅读序的末尾即写作进度的最前沿，其 POV 通常是此刻笔下的角色。
pub(crate) fn frontier_scene_with_pov(
    document: &story_ir::DocumentGraph,
) -> Option<&story_ir::SceneNode> {
    document
        .all_nodes()
        .filter_map(|(_, node)| match node {
            story_ir::DocNode::Scene(s) => Some(s),
            _ => None,
        })
        .filter(|s| s.pov.is_some())
        .max_by_key(|s| document.reading_index(&s.id).unwrap_or(0))
}

impl Tool for GetCharacterStateTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "get_character_state".into(),
            description: "获取角色的当前状态快照：active 断言（年龄/存活/持有物/位置/身份等）+ 关系网 + 最近出场。\
            写涉及该角色的场景前用它了解现状，避免描述前后矛盾。\
            省略 entity_id 时默认取写作最前沿场景的 POV 角色。"
                .into(),
            parameters: object_schema(vec![(
                "entity_id",
                "string",
                "角色或实体 ID（如 c_0001）；省略则取写作最前沿场景的 POV",
                false,
            )]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let parse_output = self.ctx.parse()?;

        // 缺参回退：写作最前沿场景（阅读序最后一个设了 POV 的场景）的 POV 角色
        let (entity_id, fallback_note) = match get_str_opt(arguments, "entity_id") {
            Some(id) => (id, String::new()),
            None => {
                let scene =
                    frontier_scene_with_pov(&parse_output.ir.document).ok_or_else(|| {
                        "缺少参数: entity_id（项目中也无线索场景可回退——\
                          请指定角色 ID，如 c_0001）"
                            .to_string()
                    })?;
                let pov = scene.pov.as_ref().unwrap();
                let pov_id = pov.as_str().to_string();
                let title = scene.title.clone().unwrap_or_else(|| pov_id.clone());
                let name = parse_output
                    .ir
                    .semantic
                    .get(pov)
                    .map(|n| n.display_name().to_string())
                    .unwrap_or_else(|| pov_id.clone());
                (
                    pov_id,
                    format!(
                        "（未指定 entity_id，默认取写作最前沿场景「{title}」的 POV：{name}）\n\n"
                    ),
                )
            }
        };
        let sid = StableId::new_unchecked(&entity_id);

        // 实体存在性校验
        let entity_name = parse_output
            .ir
            .semantic
            .get(&sid)
            .map(|n| n.display_name().to_string())
            .ok_or_else(|| format!("实体 '{entity_id}' 不存在"))?;

        let mut out = String::new();
        out.push_str(&fallback_note);
        out.push_str(&format!("角色状态快照: {}({})\n", entity_name, entity_id));

        // 档案摘要（写前保护）：即使角色从未出场（断言/关系/出场全空），
        // 快照也携带职业/种族等档案要点，让写作前置查询自足
        let paths = self.ctx.paths();
        if let Some(path) = paths.file_for_id(&entity_id) {
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Ok(entity) = story_project_format::EntityFile::from_toml_str(&content) {
                    let brief = super::entity_profile_brief(&entity_id, &entity);
                    // brief 形如 名称（id，职业，种族）——去掉与标题重复的名称和 ID
                    let inner = brief
                        .split_once('（')
                        .and_then(|(_, rest)| rest.strip_suffix('）'))
                        .unwrap_or("");
                    if !inner.is_empty() {
                        out.push_str(&format!("  档案: {inner}\n"));
                    }
                }
            }
        }
        out.push('\n');

        // —— 1. active 断言（从 assertions.toml 读取，过滤 active + subject 匹配）——
        let paths = self.ctx.paths();
        let assertions_file: AssertionsFile = match std::fs::read_to_string(paths.assertions_toml())
        {
            Ok(content) => AssertionsFile::from_toml_str(&content)
                .map_err(|e| format!("解析 assertions.toml 失败: {e}"))?,
            Err(_) => AssertionsFile::default(),
        };
        let assertions: Vec<&AssertionDef> = assertions_file
            .assertions
            .iter()
            .filter(|a| a.subject == entity_id && (a.status.is_empty() || a.status == "active"))
            .collect();

        out.push_str(&format!("当前断言({}):\n", assertions.len()));
        if assertions.is_empty() {
            out.push_str("  （无 active 断言）\n");
        } else {
            for a in &assertions {
                let obj = format_object(&a.object, &parse_output.ir);
                out.push_str(&format!("  {}.{} = {}\n", entity_name, a.predicate, obj));
            }
        }
        out.push('\n');

        // —— 2. 关系网（from 或 to 是该实体的所有边）——
        let relations: Vec<_> = parse_output
            .ir
            .semantic
            .all_edges()
            .filter(|(_, e)| e.from == sid || e.to == sid)
            .collect();
        out.push_str(&format!("关系({}):\n", relations.len()));
        if relations.is_empty() {
            out.push_str("  （无关系记录）\n");
        } else {
            for (_, edge) in &relations {
                let (direction, other_id) = if edge.from == sid {
                    ("→", &edge.to)
                } else {
                    ("←", &edge.from)
                };
                let other_name = parse_output
                    .ir
                    .semantic
                    .get(other_id)
                    .map(|n| n.display_name().to_string())
                    .unwrap_or_else(|| other_id.as_str().to_string());
                // 时变关系显示生效区间（无界边界不显示）
                let valid_note = edge.valid.as_ref().map(|v| {
                    let from = v.from.as_ref().map(|t| format!("自 {t}"));
                    let until = v.until.as_ref().map(|t| format!("至 {t} 前"));
                    let parts: Vec<&str> = [from.as_deref(), until.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect();
                    if parts.is_empty() {
                        String::new()
                    } else {
                        format!("（{}）", parts.join(", "))
                    }
                });
                out.push_str(&format!(
                    "  {} {} {}({}) [{}]{}\n",
                    entity_name,
                    direction,
                    other_name,
                    other_id,
                    edge.relation,
                    valid_note.unwrap_or_default()
                ));
            }
        }
        out.push('\n');

        // —— 3. 最近出场（LocationIndex + anchors 兜底，按片段去重，最多显示 5 个片段）——
        let mut appearances: Vec<StableId> = parse_output
            .location_index
            .appearances_of(&sid)
            .iter()
            .map(|a| a.fragment.clone())
            .collect();
        if appearances.is_empty() {
            for (fid, fnode) in parse_output.ir.document.all_fragments() {
                if fnode.anchors.iter().any(|a| a.entity == sid) {
                    appearances.push(fid.clone());
                }
            }
        }
        // 同一片段多次出现只记一个条目（×N 显示出现次数）
        let mut recent: Vec<(StableId, usize)> = Vec::new();
        for fid in appearances {
            if let Some(entry) = recent.iter_mut().find(|(f, _)| *f == fid) {
                entry.1 += 1;
            } else {
                recent.push((fid, 1));
            }
        }
        let total_mentions: usize = recent.iter().map(|(_, n)| n).sum();
        let recent_count = recent.len().min(5);
        out.push_str(&format!(
            "最近出场(共 {} 次 / {} 个片段，显示最近 {} 个):\n",
            total_mentions,
            recent.len(),
            recent_count
        ));
        if recent.is_empty() {
            out.push_str("  （无出场记录）\n");
        } else {
            for (fid, count) in recent.iter().rev().take(recent_count) {
                let scene_title = parse_output
                    .ir
                    .document
                    .scene_of_fragment(fid)
                    .and_then(|sid| parse_output.ir.document.get_scene(sid))
                    .and_then(|s| s.title.clone())
                    .unwrap_or_else(|| "无标题".to_string());
                let text = parse_output
                    .ir
                    .document
                    .get_fragment(fid)
                    .map(|f| format_brief(&f.text, 60))
                    .unwrap_or_else(|| "（正文缺失）".to_string());
                let times = if *count > 1 {
                    format!(" ×{}", count)
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    "  {}{} 场景「{}」: \"{}\"\n",
                    fid, times, scene_title, text
                ));
            }
        }

        Ok(out)
    }
}

/// 格式化 assertion 的 object 值为可读字符串。
/// toml::Value 的 String 变体会带引号，这里去掉；引用类 ID 尝试翻译成名称。
fn format_object(v: &toml::Value, ir: &story_ir::StoryIR) -> String {
    match v {
        toml::Value::String(s) => {
            // 若值像实体 ID（c_/l_/i_/o_ 前缀），尝试翻译成名称
            if let Some(name) = ir
                .semantic
                .get(&StableId::new_unchecked(s))
                .map(|n| n.display_name().to_string())
            {
                if name != s.as_str() {
                    return format!("{name}({s})",);
                }
            }
            s.clone()
        }
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        toml::Value::Float(f) => f.to_string(),
        other => other.to_string(),
    }
}

// ============================================================================
// get_project_stats
// ============================================================================

pub struct GetProjectStatsTool {
    ctx: ToolContext,
}
impl GetProjectStatsTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for GetProjectStatsTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "get_project_stats".into(),
            description: "获取项目整体统计：字数、章节/场景/片段数、实体/关系/断言数、线索状态分布、脉络进度。\
            用于了解项目规模、写作进度与设定密度。"
                .into(),
            parameters: no_args(),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        // 参数 schema 为空，但仍调用以保持约定（防止 LLM 传参时静默忽略）
        let _ = arguments;
        let parse_output = self.ctx.parse()?;
        let ir = &parse_output.ir;

        // —— 字数统计（用 exporter，已剥锚点注释，比手算准）——
        let manuscript = collect_manuscript(ir);
        let total_words: usize = manuscript.chapters.iter().map(|c| c.word_count).sum();

        // —— 结构计数 ——
        let mut chapter_count = 0usize;
        let mut scene_count = 0usize;
        let fragment_count = ir.document.all_fragments().count();
        // chapter/scene 从 book 出发遍历
        let book_id = ir
            .document
            .all_nodes()
            .find_map(|(id, n)| matches!(n, story_ir::DocNode::Book(_)).then_some(id));
        if let Some(book_id) = book_id {
            let chapters = ir.document.children_of(book_id);
            chapter_count = chapters.len();
            for ch_id in chapters {
                scene_count += ir.document.scenes_of_chapter(ch_id).len();
            }
        }

        // —— 知识库计数（实体/关系来自 IR，断言读文件）——
        let entity_count = ir.semantic.node_count();
        let relation_count = ir.semantic.edge_count();
        let paths = self.ctx.paths();
        let assertion_count = match std::fs::read_to_string(paths.assertions_toml()) {
            Ok(content) => AssertionsFile::from_toml_str(&content)
                .map(|f| f.assertions.len())
                .unwrap_or(0),
            Err(_) => 0,
        };

        // —— 线索状态分布 ——
        let mut thread_status: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for (_, thread) in parse_output.threads.all() {
            let status = format!("{:?}", thread.status()).to_lowercase();
            *thread_status.entry(status).or_insert(0) += 1;
        }
        let thread_total = thread_status.values().sum::<usize>();

        // —— 组装输出 ——
        let mut out = String::new();
        out.push_str("项目统计:\n");
        out.push_str(&format!("  总字数: {total_words}\n"));
        out.push_str(&format!("  章节: {chapter_count}\n"));
        out.push_str(&format!("  场景: {scene_count}\n"));
        out.push_str(&format!("  片段: {fragment_count}\n"));
        out.push_str(&format!("  实体: {entity_count}\n"));
        out.push_str(&format!("  关系: {relation_count}\n"));
        out.push_str(&format!("  断言: {assertion_count}\n"));
        out.push_str(&format!("  线索: {thread_total}"));
        if !thread_status.is_empty() {
            let dist: Vec<String> = thread_status
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            out.push_str(&format!(" ({})", dist.join(", ")));
        }
        out.push('\n');

        // —— 章节脉络进度（设计层，补足"写到第几章"）——
        if paths.chapters_toml().exists() {
            if let Ok(content) = std::fs::read_to_string(paths.chapters_toml()) {
                if let Ok(chapters_file) = ChaptersFile::from_toml_str(&content) {
                    let total = chapters_file.chapters.len();
                    if total > 0 {
                        let completed = chapters_file
                            .chapters
                            .iter()
                            .filter(|c| c.status == "completed")
                            .count();
                        let writing = chapters_file
                            .chapters
                            .iter()
                            .filter(|c| c.status == "writing")
                            .count();
                        let planned = total - completed - writing;
                        out.push_str(&format!(
                            "  脉络进度: {completed}/{total} 完成 (writing={writing}, planned={planned})\n"
                        ));
                        if let Some(next) = chapters_file
                            .chapters
                            .iter()
                            .find(|c| c.status == "planned" || c.status == "writing")
                        {
                            let phase = if next.status == "writing" {
                                "进行中"
                            } else {
                                "待写"
                            };
                            out.push_str(&format!("  {phase}章节: {}\n", next.title));
                        }
                    }
                }
            }
        }

        // —— 平均字数（辅助参考）——
        if chapter_count > 0 {
            if let Some(avg) = total_words.checked_div(chapter_count) {
                out.push_str(&format!("  章均字数: {avg}\n"));
            }
        }
        if scene_count > 0 {
            if let Some(avg) = total_words.checked_div(scene_count) {
                out.push_str(&format!("  场均字数: {avg}\n"));
            }
        }

        Ok(out)
    }
}

// ============================================================================
// get_story_timeline — 全书故事时间线（工具与 CLI `story-studio timeline` 共用）
// ============================================================================

/// 时间线输出的排列顺序
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineOrder {
    /// 故事时间：可比场景按时间分组升序，无法定位 / 未设置的殿后
    Story,
    /// 阅读顺序（章 → 场景），每场标注相对上一可比场景的时间步进
    Reading,
}

impl TimelineOrder {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("story") => Ok(Self::Story),
            Some("reading") => Ok(Self::Reading),
            Some(other) => Err(format!("无效的 order '{other}'（支持 story / reading）")),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Story => "story",
            Self::Reading => "reading",
        }
    }
}

/// 一条与故事时间相关的诊断（已按场景挂接；`scene` 为空串 = 定位不到场景的全书级问题）
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct TimelineIssue {
    pub scene: String,
    pub severity: String,
    pub code: String,
    pub message: String,
}

/// 从编译结果汇出时间相关问题（[`crate::timeline::is_time_diagnostic`] 过滤；
/// 一条诊断落到多个场景时按场景展开。规则关闭 / 单条忽略已在编译结果里生效，
/// 这里不再二次过滤）。
pub fn time_issues_of(result: &crate::CompileResult) -> Vec<TimelineIssue> {
    let mut out = Vec::new();
    for (diag, scenes) in result.diagnostics.0.iter().zip(&result.diag_scenes) {
        if !crate::timeline::is_time_diagnostic(diag.code.as_str()) {
            continue;
        }
        let make = |scene: String| TimelineIssue {
            scene,
            severity: diag.severity.as_str().to_string(),
            code: diag.code.as_str().to_string(),
            message: diag.message.clone(),
        };
        if scenes.is_empty() {
            out.push(make(String::new()));
        } else {
            out.extend(scenes.iter().cloned().map(make));
        }
    }
    out
}

/// 时间线在指定顺序下的展示序列（阅读序下标）：reading 按阅读序，story 按
/// 裁剪后的故事分组展开。工具输出与 CLI `--json` 的 `indices` 都用它对齐行序。
pub fn timeline_display_order(
    overview: &TimelineOverview,
    order: TimelineOrder,
    keep: &BTreeSet<usize>,
) -> Vec<usize> {
    match order {
        TimelineOrder::Reading => keep.iter().copied().collect(),
        TimelineOrder::Story => restrict_story_groups(&overview.story, keep)
            .iter()
            .flat_map(|group| group.scenes.iter().copied())
            .collect(),
    }
}

/// 诊断级别的中文名（与 CLI `cmd_compile` 的图标同一用途：给人读）
fn severity_cn(severity: &str) -> String {
    match severity {
        "error" => "错误".to_string(),
        "warning" => "警告".to_string(),
        "hint" => "提示".to_string(),
        "info" => "信息".to_string(),
        other => other.to_string(),
    }
}

/// 摘要首句：截到第一个句末标点（含）；没有标点时整体按字符预算截断
fn first_sentence(summary: &str) -> String {
    let s = summary.trim();
    let mut end = s.len();
    for (i, c) in s.char_indices() {
        if matches!(c, '。' | '！' | '？' | '；') {
            end = i + c.len_utf8();
            break;
        }
    }
    format_brief(&s[..end], 60)
}

/// 阅读序时间步的行内标注：跨度复用 [`crate::timeline::format_span`]，步进用
/// 核心层算好的 `reading[i]`（不在这里重算时间关系）。故事顺序下补「阅读序」
/// 前缀——分组按时间排列，行内的步进说的是阅读序上相对上一可比场景的关系。
/// 时间不可比的场景（unknown）不标注：它没有相对关系，落在哪个组已经说明了。
fn step_annotation(step: &TimeStep, in_story_order: bool) -> String {
    let prefix = if in_story_order { "阅读序" } else { "" };
    let prev = step.prev.as_deref().unwrap_or("?");
    // 间隔：精确值照实说；只能确定下限时说「至少」（文案在 timeline::gap_label）
    let span = step
        .days
        .map(|days| gap_label(days, step.exact))
        .unwrap_or_default();
    let mut text = match step.kind {
        StepKind::Unknown => return String::new(),
        StepKind::First => "时间起点".to_string(),
        // 同一时间 / 同月 / 同年看两者的共同精度；范围重叠但不知先后的说「先后未定」
        StepKind::Same => {
            format!("{prefix}与 {prev} {}", shared_time_label(step.precision))
        }
        StepKind::Undetermined => format!(
            "{prefix}与 {prev} {}，先后未定",
            shared_time_label(step.precision)
        ),
        StepKind::Forward => format!("{prefix}较 {prev} 前进 {span}"),
        StepKind::Backward => format!("{prefix}较 {prev} 回退 {span}"),
    };
    if step.large {
        text.push_str("，大跨度");
    }
    if step.narrative {
        text.push_str("，叙事倒叙");
    }
    text
}

/// 渲染时间线的可读文本（`get_story_timeline` 工具与 CLI 共用同一套排版）。
///
/// - `display`：[`timeline_display_order`] 给出的展示序列（阅读序下标）
/// - `window`：当前页在 `display` 里的范围（不分页时传 `0..display.len()`）
/// - `with_issues` / `issues` / `issue_note`：是否标注时间问题、问题列表与
///   编译不可用的说明（编译失败时 issues 为空、note 说明原因）
pub fn format_timeline_text(
    overview: &TimelineOverview,
    order: TimelineOrder,
    display: &[usize],
    window: std::ops::Range<usize>,
    with_issues: bool,
    issues: &[TimelineIssue],
    issue_note: Option<&str>,
) -> String {
    let stats = &overview.stats;
    let mut out = String::new();
    out.push_str(&format!(
        "故事时间线《{}》：{} 个场景 · {} 个时间可比 · {} 个无法定位 · {} 个未设置时间（order={}）",
        overview.book_title,
        stats.total,
        stats.dated,
        stats.unplaced,
        stats.unset,
        order.label(),
    ));
    if display.len() != stats.total {
        out.push_str(&format!("；筛选命中 {} 条", display.len()));
    }
    out.push('\n');
    if let Some(note) = issue_note {
        out.push_str(note);
        out.push('\n');
    }
    if stats.total == 0 {
        out.push_str("全书还没有场景。");
        return out;
    }
    if display.is_empty() {
        out.push_str("（无匹配场景）");
        return out;
    }
    let total = display.len();
    let page: &[usize] = display.get(window.start..window.end).unwrap_or(&[]);
    // 这一页一条都落不到（offset 越界）：按实际 offset 说明情况，问题列表照常给出
    let beyond = page.is_empty();
    if beyond {
        out.push_str(&format!(
            "共 {total} 条场景；offset={} 已超出范围（可用 0–{}），本页没有内容\n",
            window.start,
            total - 1
        ));
    }

    // 实体名录：ID → 显示名 / 类型；查不到名字时回退 ID（如未建档的 POV）
    let names: BTreeMap<&str, &str> = overview
        .entities
        .iter()
        .map(|e| (e.id.as_str(), e.display_name.as_str()))
        .collect();
    let kinds: BTreeMap<&str, &str> = overview
        .entities
        .iter()
        .map(|e| (e.id.as_str(), e.kind.as_str()))
        .collect();
    let name_of = |id: &str| -> String {
        names
            .get(id)
            .map(|name| (*name).to_string())
            .unwrap_or_else(|| id.to_string())
    };
    let list_or_dash = |items: Vec<String>| -> String {
        if items.is_empty() {
            "—".to_string()
        } else {
            items.join("、")
        }
    };

    let scene_line = |idx: usize| -> String {
        let entry = &overview.scenes[idx];
        let mut line = format!(
            "- {} 第{}章·第{}场「{}」",
            entry.id,
            entry.chapter_no,
            entry.scene_no,
            entry.title.as_deref().unwrap_or("无标题"),
        );
        let pov = match entry.pov.as_deref() {
            Some(p) => name_of(p),
            None => "—".to_string(),
        };
        let kind_of = |id: &str| kinds.get(id).copied();
        // 出场与地点都来自 appears 锚点，按实体类型分开列；提及单独一列
        let appears = list_or_dash(
            entry
                .appears
                .iter()
                .filter(|id| kind_of(id.as_str()) != Some("location"))
                .map(|id| name_of(id))
                .collect(),
        );
        let places = list_or_dash(
            entry
                .appears
                .iter()
                .filter(|id| kind_of(id.as_str()) == Some("location"))
                .map(|id| name_of(id))
                .collect(),
        );
        let mentioned = list_or_dash(entry.mentioned.iter().map(|id| name_of(id)).collect());
        line.push_str(&format!(
            "  POV {pov}  出场 {appears}  地点 {places}  提及 {mentioned}"
        ));
        if let Some(summary) = entry
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            line.push_str(&format!("  摘要 {}", first_sentence(summary)));
        }
        if let Some(step) = overview.reading.get(entry.reading_index) {
            let note = step_annotation(step, order == TimelineOrder::Story);
            if !note.is_empty() {
                line.push_str(&format!("（{note}）"));
            }
        }
        if entry.flashback {
            line.push_str(" (倒叙)");
        }
        // 落在无法定位 / 未设置组的场景，行内注明作者的原始标注
        match entry.time.kind {
            TimeKind::Fuzzy => line.push_str(&format!(" 标注「{}」", entry.time.label)),
            TimeKind::GapOnly => {
                if let Some(gap) = entry.time.gap.as_deref() {
                    line.push_str(&format!(" 间隔「{gap}」"));
                }
            }
            _ => {}
        }
        line
    };

    if !beyond {
        match order {
            TimelineOrder::Story => {
                // 裁剪分组复用核心层：组序与组内顺序不变，间隔按留下的相邻时间组重算
                let keep: BTreeSet<usize> = display.iter().copied().collect();
                let shown: BTreeSet<usize> = page.iter().copied().collect();
                for group in restrict_story_groups(&overview.story, &keep) {
                    let in_page: Vec<usize> = group
                        .scenes
                        .iter()
                        .filter(|idx| shown.contains(idx))
                        .copied()
                        .collect();
                    if in_page.is_empty() {
                        continue;
                    }
                    match group.kind {
                        GroupKind::Dated => {
                            let label = group
                                .time
                                .as_ref()
                                .map(|t| t.label.as_str())
                                .unwrap_or_default();
                            out.push_str(&format!("[{label}]"));
                            // 同一时间（只到月 / 年的组是同月 / 同年）成组；
                            // 跨页时组内只有一部分落在这一页，计数要分开说
                            let phrase = same_time_phrase(group.time.as_ref().map(|t| t.precision));
                            if in_page.len() == group.scenes.len() && group.scenes.len() > 1 {
                                out.push_str(&format!("  {} 个场景{}", group.scenes.len(), phrase));
                            } else if in_page.len() < group.scenes.len() {
                                out.push_str(&format!(
                                    "  共 {} 个场景{}（本页 {} 个）",
                                    group.scenes.len(),
                                    phrase,
                                    in_page.len()
                                ));
                            }
                            if let Some(gap) = group.gap_days {
                                out.push_str(&format!(
                                    "  距上一时间点{}",
                                    gap_label(gap, group.gap_exact)
                                ));
                            }
                            out.push('\n');
                        }
                        GroupKind::Unplaced => out.push_str("[时间无法定位]\n"),
                        GroupKind::Unset => out.push_str("[未设置时间]\n"),
                    }
                    for idx in in_page {
                        out.push_str(&scene_line(idx));
                        out.push('\n');
                    }
                }
            }
            TimelineOrder::Reading => {
                for idx in page {
                    out.push_str(&scene_line(*idx));
                    out.push('\n');
                }
            }
        }
    }

    if with_issues {
        if !issues.is_empty() {
            out.push_str(&format!("\n时间问题 {} 条：\n", issues.len()));
            // 问题行不受分页约束，封顶防止整条回执被长度闸截掉：超出部分提示缩小范围
            for issue in issues.iter().take(MAX_ISSUE_LINES) {
                let scene = if issue.scene.is_empty() {
                    "全书"
                } else {
                    &issue.scene
                };
                out.push_str(&format!(
                    "- {scene} {} {}：{}\n",
                    severity_cn(&issue.severity),
                    issue.code,
                    format_brief(&issue.message, 120),
                ));
            }
            if issues.len() > MAX_ISSUE_LINES {
                out.push_str(&format!(
                    "- ……另有 {} 条未列出（用 has_issues / chapter / character 缩小范围）\n",
                    issues.len() - MAX_ISSUE_LINES
                ));
            }
        } else if issue_note.is_none() {
            out.push_str("时间问题：无\n");
        }
        // 编译不可用已在头部注明（issue_note），不重复
    }

    if !beyond {
        out.push_str(&format!(
            "显示 {}–{} / 共 {} 条",
            window.start + 1,
            window.start + page.len(),
            total
        ));
        let end = window.start + page.len();
        if end < total {
            out.push_str(&format!(
                "；还有 {} 条未列出，下一页从 offset={end} 开始",
                total - end
            ));
        }
    }
    out
}

/// 时间线文本输出里最多列出的问题行数（其余给计数与缩小范围的提示）
const MAX_ISSUE_LINES: usize = 50;

/// 布尔参数：缺省 false；接受 true / false，也接受字符串 "true" / "false"
/// （模型偶尔把布尔写成字符串）。其它类型报错而不是静默当成 false——`has_issues`
/// 被吞掉时，「只看有问题的场景」会变成全书，模型却以为没有问题。
fn bool_arg(arguments: &serde_json::Value, key: &str) -> Result<bool, String> {
    let invalid =
        |got: std::fmt::Arguments<'_>| format!("参数 {key} 须为布尔值（true / false），收到 {got}");
    match arguments.get(key) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(value)) => Ok(*value),
        Some(serde_json::Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(invalid(format_args!("「{text}」"))),
        },
        Some(other) => Err(invalid(format_args!("{other}"))),
    }
}

/// 卷序号参数：缺省不限；须为 1 起的整数（字符串形式的整数同样接受）。
/// 解析不了就报错——静默当成「不限」会把筛选结果悄悄换成全书。
fn volume_arg(arguments: &serde_json::Value) -> Result<Option<u32>, String> {
    let invalid =
        |got: std::fmt::Arguments<'_>| format!("参数 volume 须为 1 起的卷序号，收到 {got}");
    match arguments.get("volume") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .filter(|value| (1..=u32::MAX as u64).contains(value))
            .map(|value| Some(value as u32))
            .ok_or_else(|| invalid(format_args!("{number}"))),
        Some(serde_json::Value::String(text)) => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|value| *value >= 1)
            .map(Some)
            .ok_or_else(|| invalid(format_args!("「{text}」"))),
        Some(other) => Err(invalid(format_args!("{other}"))),
    }
}

pub struct GetStoryTimelineTool {
    ctx: ToolContext,
}
impl GetStoryTimelineTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for GetStoryTimelineTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "get_story_timeline".into(),
            description:
                "全书故事时间线：按故事时间或阅读顺序查看场景排布，发现时间缺漏、倒叙与矛盾。\
            只读、不调 AI；要标注时间问题传 include_issues=true 或用 has_issues 过滤\
            （都会跑一次全书编译）。"
                    .into(),
            parameters: object_schema(vec![
                Prop::enumerated(
                    "order",
                    &["story", "reading"],
                    "story=故事时间（默认）；reading=阅读顺序（标注相对上一可比场景的时间步进）",
                    false,
                ),
                ("volume", "integer", "只看第 N 卷（1 起）", false).into(),
                ("chapter", "string", "只看指定章节（章节 ID）", false).into(),
                (
                    "character",
                    "string",
                    "实体 ID：POV/出场/提及/指代任一命中即列出该场景",
                    false,
                )
                    .into(),
                (
                    "character_confirmed_only",
                    "boolean",
                    "只认确认出场（appears 锚点），不算提及/指代/POV",
                    false,
                )
                    .into(),
                ("pov", "string", "只看该实体担任 POV 的场景", false).into(),
                Prop::enumerated(
                    "time_state",
                    &["dated", "unplaced", "unset"],
                    "dated=时间可比 / unplaced=无法定位 / unset=未设置",
                    false,
                ),
                (
                    "has_issues",
                    "boolean",
                    "只看带时间相关诊断的场景（跑一次全书编译）",
                    false,
                )
                    .into(),
                (
                    "keyword",
                    "string",
                    "标题/摘要/ID 关键词（不区分大小写）",
                    false,
                )
                    .into(),
                (
                    "include_issues",
                    "boolean",
                    "结果末尾列出时间问题（默认 false，跑一次全书编译）",
                    false,
                )
                    .into(),
                ("limit", "integer", "最多返回条数（默认 50）", false).into(),
                ("offset", "integer", "跳过前多少条（分页，默认 0）", false).into(),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let order = TimelineOrder::parse(get_str_opt(arguments, "order").as_deref())?;
        let time_state = match get_str_opt(arguments, "time_state").as_deref() {
            None => TimeState::Any,
            Some("dated") => TimeState::Dated,
            Some("unplaced") => TimeState::Unplaced,
            Some("unset") => TimeState::Unset,
            Some(other) => {
                return Err(format!(
                    "无效的 time_state '{other}'（支持 dated / unplaced / unset）"
                ))
            }
        };
        let include_issues = bool_arg(arguments, "include_issues")?;
        let has_issues = bool_arg(arguments, "has_issues")?;

        let paths = self.ctx.paths();
        let index = crate::scene_index::build_scene_index(&paths)
            .map_err(|e| format!("构建场景索引失败: {e}"))?;
        let overview = crate::scene_index::timeline_overview(&index);

        // 问题集合：标注或筛选时间问题都需要一次全书编译；编译失败不拖垮查询本身
        //（与 compile_check 同类：编译在只读闸门下执行，缓存落盘 best-effort）
        let (issues, issue_note) = if include_issues || has_issues {
            match crate::compile_project(&self.ctx.project_dir) {
                Ok(result) => (time_issues_of(&result), None),
                Err(e) => {
                    let mut note = format!("诊断不可用：{e}");
                    if has_issues {
                        note.push_str("（has_issues 按无问题处理）");
                    }
                    (Vec::new(), Some(note))
                }
            }
        } else {
            (Vec::new(), None)
        };
        let issue_scenes: BTreeSet<String> = issues
            .iter()
            .map(|issue| issue.scene.clone())
            .filter(|scene| !scene.is_empty())
            .collect();

        let filter = TimelineFilter {
            volume: volume_arg(arguments)?,
            chapter: get_str_opt(arguments, "chapter"),
            character: get_str_opt(arguments, "character"),
            character_confirmed_only: bool_arg(arguments, "character_confirmed_only")?,
            pov: get_str_opt(arguments, "pov"),
            time_state,
            keyword: get_str_opt(arguments, "keyword"),
            issues_only: has_issues,
        };
        let keep: BTreeSet<usize> = filter
            .matching_indices(&overview, &issue_scenes)
            .into_iter()
            .collect();
        let display = timeline_display_order(&overview, order, &keep);

        let paging = Page::from_args(arguments, 50, 200);
        let total = display.len();
        // 越界时窗口取在真实 offset 上的空页：回执据此报出实际的 offset，
        // 且问题列表照常带上（编译已经跑过，没有理由丢掉）
        let window = if paging.is_beyond(total) {
            paging.offset..paging.offset
        } else {
            paging.window(total)
        };
        Ok(format_timeline_text(
            &overview,
            order,
            &display,
            window,
            include_issues,
            &issues,
            issue_note.as_deref(),
        ))
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use story_ai_runtime::provider::{
        AiError, GenerateRequest, GenerateResponse, StopReason, TokenUsage,
    };
    use story_project_format::init::init_project;
    use tempfile::TempDir;

    fn setup_test_project() -> TempDir {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "test-novel").unwrap();
        tmp
    }

    #[test]
    fn find_mentions_caps_results_and_scope_filters() {
        let tmp = setup_test_project();
        let dir = tmp.path();

        // 2 章 × 30 片段，全部文本匹配"林风"（60 个片段 > 上限 50）
        let mut structure = String::from(
            "[book]\nid = \"b_root\"\ntitle = \"测试\"\nchapters = [\"ch_01\", \"ch_02\"]\n",
        );
        for ch in ["ch_01", "ch_02"] {
            structure.push_str(&format!(
                "\n[chapter.{ch}]\ntitle = \"章{ch}\"\nscenes = [\"sc_{ch}_01\"]\n"
            ));
        }
        for ch in ["ch_01", "ch_02"] {
            let fids: Vec<String> = (1..=30).map(|i| format!("f_{ch}_{i:02}")).collect();
            structure.push_str(&format!(
                "\n[scene.sc_{ch}_01]\ntitle = \"场景\"\nfragments = [{}]\n",
                fids.iter()
                    .map(|f| format!("\"{f}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        std::fs::write(dir.join("structure.toml"), structure).unwrap();
        for ch in ["ch_01", "ch_02"] {
            for i in 1..=30 {
                std::fs::write(
                    dir.join(format!("fragments/f_{ch}_{i:02}.md")),
                    format!("---\nid: f_{ch}_{i:02}\n---\n林风在场景里走动。\n"),
                )
                .unwrap();
            }
        }
        std::fs::create_dir_all(dir.join("entities/characters")).ok();
        std::fs::write(
            dir.join("entities/characters/c_0001.toml"),
            "id = \"c_0001\"\ndisplay_name = \"林风\"\naliases = []\n",
        )
        .unwrap();

        let ctx = ToolContext::new(dir.to_path_buf());
        let tool = FindMentionsTool::new(ctx);

        // 默认：截断到 50 条并提示缩小范围
        let out = tool
            .execute(&serde_json::json!({"entity_id": "c_0001"}))
            .unwrap();
        assert!(out.contains("60 个片段"), "{out}");
        assert!(out.contains("已列出第 1–50 条（50 条）"), "{out}");
        assert!(out.contains("还有 10 个片段未列出"), "{out}");
        assert!(out.contains("offset=50"), "{out}");
        assert!(out.contains("scope"), "{out}");

        // 翻页：offset=50 取到余下 10 个片段，不再提示还有更多
        let out = tool
            .execute(&serde_json::json!({"entity_id": "c_0001", "offset": 50}))
            .unwrap();
        assert!(out.contains("已列出第 51–60 条（10 条）"), "{out}");
        assert!(!out.contains("未列出"), "{out}");

        // scope 限定章节：该章 30 条全列，无截断提示、无他章条目
        let out = tool
            .execute(&serde_json::json!({"entity_id": "c_0001", "scope": "chapter:ch_01"}))
            .unwrap();
        assert!(out.contains("30 个片段"), "{out}");
        assert!(!out.contains("f_ch_02"), "{out}");
        assert!(!out.contains("已列出前"), "{out}");

        // scope 限定不存在章节：报错
        let err = tool
            .execute(&serde_json::json!({"entity_id": "c_0001", "scope": "chapter:ch_99"}))
            .unwrap_err();
        assert!(err.contains("不存在"), "{err}");
    }

    #[test]
    fn story_recap_degrades_to_chapter_granularity_for_huge_books() {
        let tmp = setup_test_project();
        let dir = tmp.path();

        // 1 章 205 个场景（> 阈值 200）
        let sids: Vec<String> = (1..=205).map(|i| format!("sc_big_{i:03}")).collect();
        let mut structure = String::from("[book]\nid = \"b_root\"\ntitle = \"测试\"\nchapters = [\"ch_01\"]\n\n[chapter.ch_01]\ntitle = \"第一章\"\nscenes = [");
        structure.push_str(
            &sids
                .iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", "),
        );
        structure.push_str("]\n");
        for (i, s) in sids.iter().enumerate() {
            structure.push_str(&format!(
                "\n[scene.{s}]\ntitle = \"场景{i}\"\nfragments = []\nsummary = \"概要{i}\"\n"
            ));
        }
        std::fs::write(dir.join("structure.toml"), structure).unwrap();

        let ctx = ToolContext::new(dir.to_path_buf());
        let out = GetStoryRecapTool::new(ctx)
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(out.contains("已折叠为章节粒度"), "{out}");
        assert!(!out.contains("- 场景"), "降级后不应逐场景列行: {out}");
        assert!(out.contains("场景0：概要0"), "章节行应含场景概要: {out}");
    }

    /// 写入一个带 summary 的场景 + 角色 + fragment fixture
    fn write_fixture_with_summary(dir: &std::path::Path) {
        // structure.toml：1 章 1 场景 1 片段，场景有 summary
        let structure = r#"[book]
id = "b_root"
title = "测试小说"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章 雨夜"
scenes = ["sc_01_01"]

[scene.sc_01_01]
title = "客栈投宿"
fragments = ["f_0001"]
mood = "阴郁"
summary = "林风冒雨推开客栈大门，与掌柜交涉住宿。"
"#;
        std::fs::write(dir.join("structure.toml"), structure).unwrap();

        // 一个 fragment（锚点 c_0001）
        let frag = "---\nid: f_0001\nanchors:\n  - entity: c_0001\n    role: appears\n---\n林风推开客栈大门，雨水顺着发梢滴落。掌柜抬头看了他一眼。\n";
        std::fs::write(dir.join("fragments/f_0001.md"), frag).unwrap();

        // 两个角色实体
        std::fs::create_dir_all(dir.join("entities/characters")).ok();
        std::fs::write(
            dir.join("entities/characters/c_0001.toml"),
            "id = \"c_0001\"\ndisplay_name = \"林风\"\naliases = []\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("entities/characters/c_0002.toml"),
            "id = \"c_0002\"\ndisplay_name = \"叶知秋\"\naliases = []\n",
        )
        .unwrap();
    }

    /// 写入 relations + assertions fixture
    fn write_knowledge_fixture(dir: &std::path::Path) {
        std::fs::create_dir_all(dir.join("knowledge")).ok();
        let relations = r#"[[relation]]
id = "se_0001"
from = "c_0001"
to = "c_0002"
relation = "mentor_of"
evidence = ["f_0001"]

[[relation]]
id = "se_0002"
from = "c_0002"
to = "c_0001"
relation = "enemy_of"
"#;
        std::fs::write(dir.join("relations.toml"), relations).unwrap();

        let assertions = r#"[[assertion]]
id = "a_001"
subject = "c_0001"
predicate = "age"
object = 17
status = "active"
extracted_by = "manual"

[[assertion]]
id = "a_002"
subject = "c_0001"
predicate = "alive"
object = true
status = "active"

[[assertion]]
id = "a_003"
subject = "c_0002"
predicate = "age"
object = 45
status = "superseded"
"#;
        std::fs::write(dir.join("knowledge/assertions.toml"), assertions).unwrap();
    }

    // —— get_story_recap ——

    #[test]
    fn get_story_recap_with_existing_summary() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetStoryRecapTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"scope": "all", "detail": "normal"}))
            .unwrap();
        assert!(result.contains("故事回顾"));
        assert!(result.contains("第一章 雨夜"));
        assert!(result.contains("客栈投宿"));
        // 已有 summary 应被直接使用
        assert!(result.contains("林风冒雨推开客栈"));
    }

    #[test]
    fn get_story_recap_chapter_scope_not_found() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetStoryRecapTool::new(ctx);
        let result = tool.execute(&serde_json::json!({"scope": "chapter:ch_99"}));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("不存在"));
    }

    #[test]
    fn get_story_recap_no_chapter() {
        let tmp = setup_test_project();
        // 空项目，无章节
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetStoryRecapTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();
        assert!(result.contains("尚无章节"));
    }

    // —— get_relations ——

    #[test]
    fn get_relations_all() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetRelationsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();
        assert!(result.contains("关系列表(2)"));
        assert!(result.contains("mentor_of"));
        assert!(result.contains("enemy_of"));
        // 实体 ID 应被翻译成名称
        assert!(result.contains("林风"));
        assert!(result.contains("叶知秋"));
    }

    #[test]
    fn get_relations_filter_by_entity() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetRelationsTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"entity_id": "c_0001"}))
            .unwrap();
        // c_0001 既是 se_0001.from 又是 se_0002.to
        assert!(result.contains("关系列表(2)"));
    }

    #[test]
    fn get_relations_filter_by_type() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetRelationsTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"relation_type": "mentor_of"}))
            .unwrap();
        assert!(result.contains("关系列表(1)"));
        assert!(result.contains("mentor_of"));
    }

    #[test]
    fn get_relations_empty() {
        let tmp = setup_test_project();
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetRelationsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();
        assert!(result.contains("关系列表(0)"));
    }

    // —— query_assertions ——

    #[test]
    fn query_assertions_default_active_only() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path()); // 提供实体名翻译
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = QueryAssertionsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();
        // a_001 active, a_002 active, a_003 superseded → 默认只返回 2 个
        assert!(result.contains("断言列表(2)"));
        assert!(result.contains("林风"));
        // superseded 的 45 不应出现
        assert!(!result.contains("= 45"));
    }

    #[test]
    fn query_assertions_all_status() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = QueryAssertionsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({"status": "all"})).unwrap();
        assert!(result.contains("断言列表(3)"));
    }

    #[test]
    fn query_assertions_filter_by_subject_and_predicate() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = QueryAssertionsTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"subject": "c_0001", "predicate": "age"}))
            .unwrap();
        assert!(result.contains("断言列表(1)"));
        assert!(result.contains(".age = 17"));
    }

    #[test]
    fn query_assertions_reverse_filter_by_object() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        // 追加两条 located_at 断言验证「谁在某地」反查
        let extra = r#"
[[assertion]]
id = "a_010"
subject = "c_0001"
predicate = "located_at"
object = "o_0004"

[[assertion]]
id = "a_011"
subject = "c_0002"
predicate = "located_at"
object = "o_0009"
"#;
        let path = tmp.path().join("knowledge/assertions.toml");
        let mut content = std::fs::read_to_string(&path).unwrap();
        content.push_str(extra);
        std::fs::write(&path, content).unwrap();

        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = QueryAssertionsTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"predicate": "located_at", "object": "o_0004"}))
            .unwrap();
        assert!(result.contains("断言列表(1)"), "{result}");
        assert!(result.contains("林风"), "主体应翻译为实体名: {result}");
        assert!(!result.contains("o_0009"));
    }

    #[test]
    fn query_assertions_object_matches_bool_and_int_string_form() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = QueryAssertionsTool::new(ctx);

        // object=true（布尔）用字符串 "true" 过滤
        let result = tool
            .execute(&serde_json::json!({"predicate": "alive", "object": "true"}))
            .unwrap();
        assert!(result.contains("断言列表(1)"), "{result}");

        // object=17（整数）用字符串 "17" 过滤
        let result = tool
            .execute(&serde_json::json!({"predicate": "age", "object": "17"}))
            .unwrap();
        assert!(result.contains("断言列表(1)"), "{result}");

        // 不匹配的值：18 查不到
        let result = tool
            .execute(&serde_json::json!({"predicate": "age", "object": "18"}))
            .unwrap();
        assert!(result.contains("断言列表(0)"), "{result}");
    }

    // —— find_mentions ——

    #[test]
    fn find_mentions_returns_appearances() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = FindMentionsTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"entity_id": "c_0001"}))
            .unwrap();
        // LocationIndex 合并显式 anchor + 隐式文本匹配，至少 1 条
        assert!(result.contains("出场记录("));
        assert!(result.contains("林风"));
        assert!(result.contains("f_0001"));
        assert!(result.contains("客栈投宿")); // 场景标题
    }

    #[test]
    fn find_mentions_nonexistent_entity() {
        let tmp = setup_test_project();
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = FindMentionsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({"entity_id": "c_9999"}));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("不存在"));
    }

    #[test]
    fn find_mentions_no_appearances() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        // c_0002 存在但无出场（fixture 已写入 c_0002）
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = FindMentionsTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"entity_id": "c_0002"}))
            .unwrap();
        assert!(result.contains("无出场记录"));
    }

    // —— search_text ——

    #[test]
    fn search_text_finds_keyword() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = SearchTextTool::new(ctx);
        let result = tool.execute(&serde_json::json!({"query": "客栈"})).unwrap();
        assert!(result.contains("分布在 1 个片段")); // 命中 1 个片段
        assert!(result.contains("f_0001"));
        assert!(result.contains("【客栈")); // 命中标记
    }

    #[test]
    fn search_text_no_match() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = SearchTextTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"query": "不存在的词"}))
            .unwrap();
        assert!(result.contains("共 0 次出现"));
        assert!(result.contains("（无匹配）"));
    }

    #[test]
    fn search_text_invalid_scope_scene() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = SearchTextTool::new(ctx);
        let result = tool.execute(&serde_json::json!({"query": "林风", "scope": "scene:sc_99_99"}));
        assert!(result.is_err());
    }

    #[test]
    fn build_excerpt_marks_hit() {
        let text = "林风推开客栈大门，雨水顺着发梢滴落。";
        let lower: String = text.chars().map(|c| c.to_ascii_lowercase()).collect();
        let idx = lower.find("客栈").unwrap();
        let excerpt = build_excerpt(text, idx, "客栈".chars().count(), 5);
        assert!(excerpt.contains("【客栈】"));
    }

    // —— get_story_recap with mock provider（无 summary 时触发现场生成）——

    /// Mock provider，返回固定摘要文本
    #[derive(Debug)]
    struct MockSummaryProvider {
        response: String,
    }

    impl AiProvider for MockSummaryProvider {
        fn id(&self) -> &str {
            "mock-summary"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            Ok(GenerateResponse {
                text: self.response.clone(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 20,
                },
                stop_reason: StopReason::EndTurn,
                tool_calls: Vec::new(),
            })
        }
    }

    /// 写入一个【无 summary】的场景 fixture
    fn write_fixture_without_summary(dir: &std::path::Path) {
        let structure = r#"[book]
id = "b_root"
title = "测试小说"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01"]

[scene.sc_01_01]
title = "开场"
fragments = ["f_0001"]
"#;
        std::fs::write(dir.join("structure.toml"), structure).unwrap();
        std::fs::write(
            dir.join("fragments/f_0001.md"),
            "---\nid: f_0001\n---\n林风走进山谷，看到一座古塔。\n",
        )
        .unwrap();
    }

    #[test]
    fn get_story_recap_generates_summary_via_provider() {
        let tmp = setup_test_project();
        write_fixture_without_summary(tmp.path());

        let provider = Arc::new(MockSummaryProvider {
            response: "LLM生成的场景摘要。".to_string(),
        }) as Arc<dyn AiProvider>;
        let ctx = ToolContext::with_provider(tmp.path().to_path_buf(), provider);
        let tool = GetStoryRecapTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();

        assert!(result.contains("LLM生成的场景摘要"));
        assert!(
            result.contains("自动落盘"),
            "应提示摘要已自动落盘: {result}"
        );

        // 摘要应已持久化到 structure.toml（下次回顾直接复用）
        let structure = std::fs::read_to_string(tmp.path().join("structure.toml")).unwrap();
        assert!(
            structure.contains("LLM生成的场景摘要"),
            "LLM 摘要应落盘到 structure.toml: {structure}"
        );
    }

    #[test]
    fn get_story_recap_fallback_without_provider() {
        let tmp = setup_test_project();
        write_fixture_without_summary(tmp.path());

        // 无 provider → 应回退为正文截断
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetStoryRecapTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();
        assert!(result.contains("林风走进山谷"));
        assert!(result.contains("无 provider")); // 降级提示
        assert!(result.contains("未落盘"), "截断不应落盘: {result}");

        // 降级截断不落盘：structure.toml 不应出现截断文本
        let structure = std::fs::read_to_string(tmp.path().join("structure.toml")).unwrap();
        assert!(
            !structure.contains("林风走进山谷"),
            "正文截断不应写进 summary: {structure}"
        );
    }

    // —— get_relations 时变过滤（at_scene 按阅读序比较生效区间）——

    /// 2 章 × 各 1 场景；关系：无窗口 / 第二章起生效 / 第二章前已失效
    fn write_time_variant_relations_fixture(dir: &std::path::Path) {
        let structure = r#"[book]
id = "b_root"
title = "测试"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_02_01"]

[scene.sc_01_01]
title = "起点"
fragments = []

[scene.sc_02_01]
title = "转折"
fragments = []
"#;
        std::fs::write(dir.join("structure.toml"), structure).unwrap();

        let relations = r#"
[[relation]]
id = "se_0001"
from = "c_0001"
to = "c_0002"
relation = "knows"

[[relation]]
id = "se_0002"
from = "c_0001"
to = "c_0002"
relation = "enemy_of"

[relation.valid]
from = { scene = "sc_02_01" }

[[relation]]
id = "se_0003"
from = "c_0003"
to = "c_0001"
relation = "rival_of"

[relation.valid]
until = { scene = "sc_02_01" }
"#;
        std::fs::write(dir.join("relations.toml"), relations).unwrap();
    }

    #[test]
    fn get_relations_filters_by_at_scene() {
        let tmp = setup_test_project();
        write_time_variant_relations_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetRelationsTool::new(ctx);

        // 第一章时点：knows（无窗口）+ rival_of（第二章前有效）；enemy_of 未生效
        let out = tool
            .execute(&serde_json::json!({"at_scene": "sc_01_01"}))
            .unwrap();
        assert!(out.contains("se_0001"), "{out}");
        assert!(out.contains("se_0003"), "{out}");
        assert!(!out.contains("se_0002"), "未生效关系不应出现: {out}");

        // 第二章时点：knows + enemy_of；rival_of 已失效
        let out = tool
            .execute(&serde_json::json!({"at_scene": "sc_02_01"}))
            .unwrap();
        assert!(out.contains("se_0001"), "{out}");
        assert!(out.contains("se_0002"), "{out}");
        assert!(!out.contains("se_0003"), "已失效关系不应出现: {out}");

        // 不过滤时全列出，且渲染生效区间
        let out = tool.execute(&serde_json::json!({})).unwrap();
        assert!(out.contains("自 场景 sc_02_01"), "应渲染生效起点: {out}");
        assert!(out.contains("至 场景 sc_02_01 前"), "应渲染失效终点: {out}");

        // 未知场景锚 → 报错
        let err = tool
            .execute(&serde_json::json!({"at_scene": "sc_99_99"}))
            .unwrap_err();
        assert!(err.contains("不存在"), "{err}");
    }

    // —— get_character_state ——

    #[test]
    fn get_character_state_aggregates_assertions_and_relations() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path()); // 提供 c_0001/c_0002 实体 + fragment
        write_knowledge_fixture(tmp.path()); // 提供 age/alive 断言 + mentor_of/enemy_of 关系
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetCharacterStateTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"entity_id": "c_0001"}))
            .unwrap();

        assert!(result.contains("角色状态快照"));
        assert!(result.contains("林风"));
        // active 断言：age=17, alive=true（superseded 的 a_003 是 c_0002，不在此）
        assert!(result.contains("age = 17"));
        assert!(result.contains("alive = true"));
        // 关系：c_0001 是 se_0001.from(mentor_of) 和 se_0002.to(enemy_of)
        assert!(result.contains("mentor_of"));
        assert!(result.contains("enemy_of"));
        assert!(result.contains("叶知秋")); // 关系对象名翻译
                                            // 最近出场：f_0001 锚定了 c_0001
        assert!(result.contains("f_0001"));
    }

    #[test]
    fn get_character_state_nonexistent_entity() {
        let tmp = setup_test_project();
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetCharacterStateTool::new(ctx);
        let result = tool.execute(&serde_json::json!({"entity_id": "c_9999"}));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("不存在"));
    }

    #[test]
    fn get_character_state_no_data() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path()); // c_0002 存在但无断言/关系/出场
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetCharacterStateTool::new(ctx);
        let result = tool
            .execute(&serde_json::json!({"entity_id": "c_0002"}))
            .unwrap();
        assert!(result.contains("叶知秋"));
        assert!(result.contains("无 active 断言"));
        assert!(result.contains("无关系记录"));
    }

    #[test]
    fn get_character_state_defaults_to_frontier_pov() {
        // 缺参回退：取阅读序最后一个设了 POV 的场景（写作最前沿）的 POV 角色
        let tmp = setup_test_project();
        let dir = tmp.path();

        let structure = r#"[book]
id = "b_root"
title = "测试小说"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_02_01"]

[scene.sc_01_01]
title = "开场"
pov = "c_0001"

[scene.sc_02_01]
title = "夜探"
pov = "c_0002"
"#;
        std::fs::write(dir.join("structure.toml"), structure).unwrap();
        std::fs::create_dir_all(dir.join("entities/characters")).ok();
        std::fs::write(
            dir.join("entities/characters/c_0001.toml"),
            "id = \"c_0001\"\ndisplay_name = \"林风\"\naliases = []\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("entities/characters/c_0002.toml"),
            "id = \"c_0002\"\ndisplay_name = \"叶知秋\"\naliases = []\n",
        )
        .unwrap();

        let ctx = ToolContext::new(dir.to_path_buf());
        let tool = GetCharacterStateTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();

        // 最前沿场景是 sc_02_01（第二章），POV 为叶知秋，而非第一章的林风
        assert!(result.contains("夜探"), "应注明回退来源场景: {result}");
        assert!(result.contains("叶知秋"), "got: {result}");
        assert!(!result.contains("林风"), "不应取第一章 POV: {result}");
    }

    #[test]
    fn get_character_state_no_pov_fallback_errors() {
        // 无任何场景设 POV 时，缺参仍报错且提示明确
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path()); // 场景无 pov
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetCharacterStateTool::new(ctx);
        let result = tool.execute(&serde_json::json!({}));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("缺少参数"));
    }

    // —— get_project_stats ——

    #[test]
    fn get_project_stats_basic() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path()); // 1 章 1 场景 1 片段 + 2 实体
        write_knowledge_fixture(tmp.path()); // 3 断言 + 2 关系
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetProjectStatsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();

        assert!(result.contains("项目统计"));
        assert!(result.contains("章节: 1"));
        assert!(result.contains("场景: 1"));
        assert!(result.contains("片段: 1"));
        assert!(result.contains("实体: 2"));
        assert!(result.contains("关系: 2"));
        assert!(result.contains("断言: 3"));
        // 字数应该是正数（fragment 有正文）
        assert!(result.contains("总字数:"));
        // 章均/场均字数
        assert!(result.contains("章均字数"));
    }

    #[test]
    fn get_project_stats_empty_project() {
        let tmp = setup_test_project();
        // 空项目，无章节
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let tool = GetProjectStatsTool::new(ctx);
        let result = tool.execute(&serde_json::json!({})).unwrap();
        assert!(result.contains("项目统计"));
        assert!(result.contains("章节: 0"));
        assert!(result.contains("总字数: 0"));
    }

    #[test]
    fn format_object_handles_types() {
        let ir = story_ir::StoryIR::default();
        assert_eq!(format_object(&toml::Value::Integer(17), &ir), "17");
        assert_eq!(format_object(&toml::Value::Boolean(true), &ir), "true");
        assert_eq!(
            format_object(&toml::Value::String("某文本".into()), &ir),
            "某文本"
        );
    }

    #[test]
    fn character_state_includes_profile_for_unseen_character() {
        let tmp = setup_test_project();
        let dir = tmp.path();

        let entity_toml = r#"id = "c_0009"
display_name = "陆判"
aliases = []

[profile]
occupation = "阴司判官"
race = "鬼修"
"#;
        std::fs::create_dir_all(dir.join("entities/characters")).unwrap();
        std::fs::write(dir.join("entities/characters/c_0009.toml"), entity_toml).unwrap();

        let ctx = crate::tools::ToolContext::new(dir.to_path_buf());
        let tool = GetCharacterStateTool::new(ctx);
        let out = tool
            .execute(&serde_json::json!({"entity_id": "c_0009"}))
            .unwrap();
        assert!(
            out.contains("档案: c_0009，阴司判官，鬼修"),
            "未出场角色也应有档案摘要行: {out}"
        );
    }

    /// 分页边界（回归）：`offset` 超出总量时 find_mentions / search_text 曾因
    /// `total - end` 的 usize 下溢 panic。现在各列表查询都明确回报「已超出
    /// 范围」，offset 恰好等于总量、远大于总量时都不出现倒序区间
    #[test]
    fn list_queries_report_offset_beyond_total() {
        let tmp = setup_test_project();
        write_fixture_with_summary(tmp.path());
        write_knowledge_fixture(tmp.path());
        let ctx = ToolContext::new(tmp.path().to_path_buf());
        let cases: Vec<(&str, Box<dyn Tool>, serde_json::Value)> = vec![
            (
                "find_mentions",
                Box::new(FindMentionsTool::new(ctx.clone())),
                serde_json::json!({ "entity_id": "c_0001" }),
            ),
            (
                "search_text",
                Box::new(SearchTextTool::new(ctx.clone())),
                serde_json::json!({ "query": "客栈" }),
            ),
            (
                "get_relations",
                Box::new(GetRelationsTool::new(ctx.clone())),
                serde_json::json!({}),
            ),
            (
                "query_assertions",
                Box::new(QueryAssertionsTool::new(ctx.clone())),
                serde_json::json!({}),
            ),
        ];
        for (name, tool, mut args) in cases {
            // 数据量小于缺省页大小：一页列全，没有尾注
            let full = tool.execute(&args).unwrap();
            assert!(!full.contains("超出范围"), "{name}: {full}");
            assert!(!full.contains("显示第"), "{name}: {full}");
            // 这些查询最多 2 条数据：offset=1 是合法的末页（或单条数据的空页）
            args["offset"] = serde_json::json!(1);
            let out = tool.execute(&args).unwrap();
            assert!(
                out.contains("已超出范围") || out.contains("显示第 2–2 条"),
                "{name} offset=1: {out}"
            );
            // offset ≥ 总量（含恰好等于、远大于、超出 i64 的极大值）：明确回报超出范围
            for offset in [2usize, 3, 99, usize::MAX] {
                args["offset"] = serde_json::json!(offset);
                let out = tool.execute(&args).unwrap();
                assert!(out.contains("已超出范围"), "{name} offset={offset}: {out}");
                assert!(!out.contains("显示第"), "{name} 不应出现倒序区间: {out}");
            }
        }
    }

    /// search_text 的表头统计全部命中片段数（不是本页列出的条数），分页以
    /// 命中片段为单位
    #[test]
    fn search_text_pages_by_matched_fragment_and_counts_all() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "渡口", None).unwrap();
        for i in 1..=5 {
            crate::mutations::create_fragment(&paths, &sc, &format!("第{i}次提及信物。")).unwrap();
        }
        let tool = SearchTextTool::new(ToolContext::new(dir.to_path_buf()));
        let rows = |out: &str| out.matches(" 场景「").count();

        let first = tool
            .execute(&serde_json::json!({ "query": "信物", "limit": 2 }))
            .unwrap();
        assert!(
            first.contains("分布在 5 个片段"),
            "表头应是总命中片段数: {first}"
        );
        assert!(
            first.contains("共 5 条，显示第 1–2 条；还有 3 条未列出，传 offset=2"),
            "{first}"
        );
        assert_eq!(rows(&first), 2, "本页只列 2 条: {first}");

        let last = tool
            .execute(&serde_json::json!({ "query": "信物", "offset": 2 }))
            .unwrap();
        assert!(last.contains("分布在 5 个片段"), "{last}");
        assert!(last.contains("显示第 3–5 条"), "{last}");
        assert!(!last.contains("未列出"), "{last}");
        assert_eq!(rows(&last), 3, "{last}");

        // offset 恰好等于 / 超出命中片段数：空页而非下溢
        for offset in [5usize, 6, 50] {
            let out = tool
                .execute(&serde_json::json!({ "query": "信物", "offset": offset }))
                .unwrap();
            assert!(
                out.contains(&format!("offset={offset} 已超出范围")),
                "{out}"
            );
            assert_eq!(rows(&out), 0, "{out}");
        }
        // limit 异常取值：0 / 负数按缺省，一页列全
        for limit in [0, -1] {
            let out = tool
                .execute(&serde_json::json!({ "query": "信物", "limit": limit }))
                .unwrap();
            assert_eq!(rows(&out), 5, "limit={limit}: {out}");
        }
    }

    /// 大小写不敏感查找返回的是原文字节范围。
    ///
    /// 回归：此前直接拿小写副本的字节偏移去切原文。"İ" 小写成 "i̇"（2 字节变
    /// 3 字节），偏移错位后切在字符中间直接 panic。
    #[test]
    fn find_ci_maps_hit_back_to_original_bytes() {
        // 字节等长：偏移一一对应
        assert_eq!(find_ci("AbC", "ab"), Some(0..2));
        assert_eq!(find_ci("xAbC", "bc"), Some(2..4));
        // "İ风声"：小写后是 "i̇风声"，风声 在小写副本里从第 3 字节开始，
        // 在原文里从第 2 字节开始
        assert_eq!(find_ci("İ风声", "风声"), Some(2..8));
        // 关键词落在某个原文字符的小写展开里：整个原文字符算作命中
        assert_eq!(find_ci("xİy", "i"), Some(1..3));
        // 总字节恰好相等但逐字符错位（ẞ 变短、İ 变长）：快路径的校验不通过，走逐字符映射
        assert_eq!(find_ci("ẞİ", "ßi"), Some(0..5));
        // 不命中 / 空关键词
        assert_eq!(find_ci("abc", "z"), None);
        assert_eq!(find_ci("abc", ""), None);
    }

    /// 回归：正文含 İ 时搜索不再 panic，摘录与高亮落在正确的字符上
    #[test]
    fn search_text_handles_length_changing_case_folding() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "渡口", None).unwrap();
        crate::mutations::create_fragment(&paths, &sc, "İ风声掠过檐角，船已离岸。").unwrap();
        let tool = SearchTextTool::new(ToolContext::new(dir.to_path_buf()));

        let out = tool
            .execute(&serde_json::json!({ "query": "风声" }))
            .unwrap();
        assert!(out.contains("分布在 1 个片段"), "{out}");
        assert!(
            out.contains("İ【风声】掠过檐角"),
            "高亮应落在原文的风声上: {out}"
        );

        // 关键词落在 İ 的小写展开里：整个 İ 被高亮，而不是切到半个字符
        let out = tool.execute(&serde_json::json!({ "query": "İ" })).unwrap();
        assert!(out.contains("【İ】风声"), "{out}");
    }

    // —— get_story_timeline ——

    /// 时间线夹具：三章八场（时间推进 / 同一时间 / 倒叙回退 / 未标注回退 /
    /// 未设置 / 模糊），与库层 tests/timeline.rs 的样例书同构，便于对照排布结果
    const TIMELINE_STRUCTURE: &str = r#"[book]
id = "b_root"
title = "雨夜行"
chapters = ["ch_01", "ch_02", "ch_03"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01", "sc_02", "sc_03"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_04", "sc_05"]

[chapter.ch_03]
title = "第三章"
scenes = ["sc_06", "sc_07", "sc_08"]

[scene.sc_01]
title = "渡口"
pov = "c_lin"
summary = "林川在渡口遇见沈青。"
story_time = { year = 1023, month = 3 }
fragments = ["f_01"]

[scene.sc_02]
title = "同一夜"
pov = "c_shen"
story_time = { year = 1023, month = 3 }
fragments = ["f_02"]

[scene.sc_03]
title = "回忆：十年前"
function = "倒叙"
story_time = { year = 1013 }
fragments = []

[scene.sc_04]
title = "密信"
story_time = { year = 1023, month = 4 }
fragments = []

[scene.sc_05]
title = "旧宅"
story_time = { year = 1022 }
fragments = []

[scene.sc_06]
title = "赴京"
fragments = []

[scene.sc_07]
title = "抵京"
story_time = { year = 1023, month = 5, day = 1 }
fragments = []

[scene.sc_08]
title = "入夜"
story_time = { anchor = "某个雨夜" }
fragments = []
"#;

    /// 写入时间线夹具：结构 + 实体档案 + 带出场锚点的片段
    fn write_timeline_fixture(dir: &std::path::Path) {
        let paths = ProjectPaths::new(dir);
        std::fs::write(paths.structure_toml(), TIMELINE_STRUCTURE).unwrap();
        std::fs::create_dir_all(paths.fragments_dir()).unwrap();
        std::fs::create_dir_all(paths.characters_dir()).unwrap();
        std::fs::create_dir_all(paths.locations_dir()).unwrap();
        for (id, name) in [("c_lin", "林川"), ("c_shen", "沈青"), ("c_ghost", "鬼影")] {
            std::fs::write(
                paths.characters_dir().join(format!("{id}.toml")),
                format!("id = \"{id}\"\ndisplay_name = \"{name}\"\n"),
            )
            .unwrap();
        }
        std::fs::write(
            paths.locations_dir().join("l_jiang.toml"),
            "id = \"l_jiang\"\ndisplay_name = \"江南\"\n",
        )
        .unwrap();
        // f_01：林川出场、江南出场、鬼影只被提及；f_02：沈青出场
        std::fs::write(
            paths.file_for_id("f_01").unwrap(),
            "---\nid: f_01\nanchors:\n  - entity: c_lin\n    role: appears\n  - entity: l_jiang\n    role: appears\n  - entity: c_ghost\n    role: mentioned\n---\n\n林川立在渡口。\n",
        )
        .unwrap();
        std::fs::write(
            paths.file_for_id("f_02").unwrap(),
            "---\nid: f_02\nanchors:\n  - entity: c_shen\n    role: appears\n---\n\n沈青拆开信。\n",
        )
        .unwrap();
    }

    #[test]
    fn story_timeline_story_order_groups_scenes_by_time() {
        let tmp = setup_test_project();
        write_timeline_fixture(tmp.path());
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));
        let out = tool.execute(&serde_json::json!({})).unwrap();

        assert!(out.contains("故事时间线《雨夜行》"), "{out}");
        assert!(
            out.contains("8 个场景 · 6 个时间可比 · 1 个无法定位 · 1 个未设置时间"),
            "{out}"
        );
        assert!(out.contains("（order=story）"), "{out}");
        // 组头：升序分组、同时间成组、模糊与未设置殿后
        for header in [
            "[1013 年]",
            "[1022 年]",
            "[1023 年 3 月]",
            "[1023 年 4 月]",
            "[1023 年 5 月 1 日]",
            "[时间无法定位]",
            "[未设置时间]",
        ] {
            assert!(out.contains(header), "缺少组头 {header}: {out}");
        }
        // 「1023 年 3 月」只到月：只能说发生在同月，不是同时发生
        assert!(out.contains("2 个场景发生在同月"), "{out}");
        assert!(!out.contains("同时发生"), "{out}");
        // 1013 年 → 1022 年：能确定的是 1022-01-01 − 1013-12-31（2923 天），只能说下限
        assert!(out.contains("距上一时间点至少 8 年"), "{out}");
        // 故事顺序：1013 回忆 → 1022 旧宅 → 1023-3 渡口
        let pos = |id: &str| out.find(id).unwrap();
        assert!(
            pos("sc_03") < pos("sc_05") && pos("sc_05") < pos("sc_01"),
            "{out}"
        );
        // 一页列全也标明范围
        assert!(out.contains("显示 1–8 / 共 8 条"), "{out}");
    }

    #[test]
    fn story_timeline_reading_order_annotates_steps() {
        let tmp = setup_test_project();
        write_timeline_fixture(tmp.path());
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));
        let out = tool
            .execute(&serde_json::json!({"order": "reading"}))
            .unwrap();

        assert!(out.contains("（order=reading）"), "{out}");
        // 阅读序列出：sc_01 → … → sc_08
        let pos = |id: &str| out.find(id).unwrap();
        let ids = [
            "sc_01", "sc_02", "sc_03", "sc_04", "sc_05", "sc_06", "sc_07", "sc_08",
        ];
        for pair in ids.windows(2) {
            assert!(
                pos(pair[0]) < pos(pair[1]),
                "{} 应在 {} 之前: {out}",
                pair[0],
                pair[1]
            );
        }
        // 步进标注：起点 / 同一时间 / 倒叙回退（叙事提示）/ 前进，跨度复用 format_span
        assert!(out.contains("（时间起点）"), "{out}");
        // 「1023 年 3 月」对「1023 年 3 月」：同月，不是同一时间
        assert!(out.contains("（与 sc_01 同月）"), "{out}");
        assert!(!out.contains("同一时间"), "{out}");
        // 回到只到年的 1013 年：至少 3347 天，说下限
        assert!(
            out.contains("（较 sc_02 回退 至少 9 年，大跨度，叙事倒叙）"),
            "{out}"
        );
        assert!(out.contains("（较 sc_03 前进 至少 9 年，大跨度）"), "{out}");
        // 退回 1022 年只隔 91 天（下限）：够不上大跨度
        assert!(out.contains("（较 sc_04 回退 至少 3 个月）"), "{out}");
        // 场景行信息：POV 名、出场（人物）与地点（地点类锚点）分开、提及、
        // 摘要首句、倒叙与模糊标注
        assert!(
            out.contains("POV 林川  出场 林川  地点 江南  提及 鬼影"),
            "{out}"
        );
        assert!(out.contains("摘要 林川在渡口遇见沈青。"), "{out}");
        assert!(out.contains("(倒叙)"), "{out}");
        assert!(out.contains("标注「某个雨夜」"), "{out}");
    }

    #[test]
    fn story_timeline_filters_by_character_time_state_and_keyword() {
        let tmp = setup_test_project();
        write_timeline_fixture(tmp.path());
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));

        // 鬼影只被提及：默认角色筛选命中 sc_01；只认确认出场则没有
        let out = tool
            .execute(&serde_json::json!({"character": "c_ghost"}))
            .unwrap();
        assert!(out.contains("筛选命中 1 条"), "{out}");
        assert!(out.contains("sc_01"), "{out}");
        let out = tool
            .execute(&serde_json::json!({
                "character": "c_ghost",
                "character_confirmed_only": true
            }))
            .unwrap();
        assert!(out.contains("（无匹配场景）"), "{out}");

        // 林川是 sc_01 的 POV + 出场：两种口径都命中
        let out = tool
            .execute(&serde_json::json!({
                "character": "c_lin",
                "character_confirmed_only": true
            }))
            .unwrap();
        assert!(out.contains("筛选命中 1 条"), "{out}");

        // 时间状态：模糊 / 未设置 / 可比各归其位
        let out = tool
            .execute(&serde_json::json!({"time_state": "unplaced"}))
            .unwrap();
        assert!(out.contains("sc_08") && !out.contains("sc_01"), "{out}");
        let out = tool
            .execute(&serde_json::json!({"time_state": "unset"}))
            .unwrap();
        assert!(out.contains("sc_06") && !out.contains("sc_08"), "{out}");
        let out = tool
            .execute(&serde_json::json!({"time_state": "dated"}))
            .unwrap();
        assert!(out.contains("筛选命中 6 条"), "{out}");

        // 关键词命中标题与摘要
        let out = tool
            .execute(&serde_json::json!({"keyword": "回忆"}))
            .unwrap();
        assert!(
            out.contains("sc_03") && out.contains("筛选命中 1 条"),
            "{out}"
        );
        let out = tool
            .execute(&serde_json::json!({"keyword": "渡口"}))
            .unwrap();
        assert!(out.contains("筛选命中 1 条"), "{out}");
    }

    #[test]
    fn story_timeline_paginates_like_other_list_tools() {
        let tmp = setup_test_project();
        write_timeline_fixture(tmp.path());
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));

        let out = tool.execute(&serde_json::json!({"limit": 2})).unwrap();
        assert!(out.contains("显示 1–2 / 共 8 条"), "{out}");
        assert!(out.contains("还有 6 条未列出"), "{out}");
        assert!(out.contains("offset=2"), "{out}");
        // 故事顺序前两条是 sc_03（1013）与 sc_05（1022）
        let pos = |id: &str| out.find(id).unwrap();
        assert!(pos("sc_03") < pos("sc_05"), "{out}");
        assert!(!out.contains("sc_01"), "本页只应列出前两条: {out}");

        let out = tool.execute(&serde_json::json!({"offset": 7})).unwrap();
        assert!(out.contains("显示 8–8 / 共 8 条"), "{out}");
        assert!(out.contains("sc_06"), "{out}");

        // 越界：报出调用方实际传的 offset，没有分页尾注
        let out = tool.execute(&serde_json::json!({"offset": 8})).unwrap();
        assert!(out.contains("offset=8 已超出范围"), "{out}");
        assert!(!out.contains("显示 "), "{out}");

        // 跨页时同一组的计数分开说：共 2 个、本页 1 个
        let out = tool
            .execute(&serde_json::json!({"offset": 2, "limit": 1}))
            .unwrap();
        assert!(out.contains("共 2 个场景发生在同月（本页 1 个）"), "{out}");
        let out = tool
            .execute(&serde_json::json!({"offset": 2, "limit": 2}))
            .unwrap();
        assert!(out.contains("  2 个场景发生在同月"), "{out}");
        assert!(!out.contains("本页"), "{out}");
    }

    /// 类型不对的参数报错，不再静默按缺省处理（`has_issues` 被吞掉会把「只看有
    /// 问题的场景」变成全书）；字符串形式的 true / false 与卷序号宽容接受
    #[test]
    fn story_timeline_rejects_malformed_args_instead_of_ignoring() {
        let tmp = setup_test_project();
        write_timeline_fixture(tmp.path());
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));

        let out = tool
            .execute(&serde_json::json!({"has_issues": "true"}))
            .unwrap();
        assert!(out.contains("筛选命中 1 条"), "{out}");
        assert!(out.contains("sc_05") && !out.contains("sc_03"), "{out}");
        let out = tool
            .execute(&serde_json::json!({"include_issues": "TRUE"}))
            .unwrap();
        assert!(out.contains("时间问题 1 条"), "{out}");
        let out = tool
            .execute(&serde_json::json!({"include_issues": "false"}))
            .unwrap();
        assert!(!out.contains("时间问题"), "{out}");

        for (args, key) in [
            (serde_json::json!({"has_issues": "yes"}), "has_issues"),
            (serde_json::json!({"include_issues": 1}), "include_issues"),
            (
                serde_json::json!({"character_confirmed_only": []}),
                "character_confirmed_only",
            ),
        ] {
            let err = tool.execute(&args).unwrap_err();
            assert!(err.contains(key) && err.contains("布尔"), "{args}: {err}");
        }

        for bad in [
            serde_json::json!(-1),
            serde_json::json!(0),
            serde_json::json!(1.5),
            serde_json::json!("abc"),
            serde_json::json!(true),
        ] {
            let err = tool
                .execute(&serde_json::json!({ "volume": bad }))
                .unwrap_err();
            assert!(err.contains("volume"), "{bad}: {err}");
        }
        // 夹具没有分卷：任何卷序号都筛不到场景，但参数本身合法
        let out = tool.execute(&serde_json::json!({"volume": "1"})).unwrap();
        assert!(out.contains("筛选命中 0 条"), "{out}");

        // 越界页照样带上问题列表（编译已经跑过，没有理由丢掉）
        let out = tool
            .execute(&serde_json::json!({"offset": 8, "include_issues": true}))
            .unwrap();
        assert!(out.contains("offset=8 已超出范围"), "{out}");
        assert!(out.contains("- sc_05 提示 scene_time_regression"), "{out}");
    }

    #[test]
    fn story_timeline_lists_time_issues_only_on_request() {
        let tmp = setup_test_project();
        write_timeline_fixture(tmp.path());
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));

        // 默认不跑编译、不列问题
        let out = tool.execute(&serde_json::json!({})).unwrap();
        assert!(!out.contains("时间问题"), "{out}");
        assert!(!out.contains("scene_time_regression"), "{out}");

        // include_issues=true：全书编译后列出 sc_05 的未标注回退提示
        let out = tool
            .execute(&serde_json::json!({"include_issues": true}))
            .unwrap();
        assert!(out.contains("时间问题 1 条"), "{out}");
        assert!(out.contains("- sc_05 提示 scene_time_regression"), "{out}");

        // has_issues=true：只列带问题的场景（sc_03 的回退已被倒叙标记豁免）
        let out = tool
            .execute(&serde_json::json!({"has_issues": true}))
            .unwrap();
        assert!(out.contains("筛选命中 1 条"), "{out}");
        assert!(out.contains("sc_05") && !out.contains("sc_03"), "{out}");
    }

    #[test]
    fn story_timeline_empty_book_reports_empty() {
        let tmp = setup_test_project();
        let tool = GetStoryTimelineTool::new(ToolContext::new(tmp.path().to_path_buf()));
        let out = tool.execute(&serde_json::json!({})).unwrap();
        assert!(out.contains("全书还没有场景"), "{out}");
        assert!(out.contains("0 个场景"), "{out}");
    }
}

//! 前端 DTO — 全部 camelCase 序列化，与前端 TS 类型一一对应

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use story_project_format::entity_file::{ItemSection, ProfileSection};
use story_project_format::fragment_file::AnchorEntry;
use story_project_format::relation_file::ValidityDef;
use story_project_format::structure_toml::StoryTimeDef;
use story_project_format::threads_file::{ObserverDef, ThreadDef};
use story_project_format::worldview_file::{ConceptDef, SystemDef};
use story_project_format::{
    ChapterDef, ChapterOutlineDef, ChaptersFile, ConceptsFile, EntityFile, FragmentFile,
    OutlineFile, RelationsFile, SystemsFile, ThreadsFile, TimelineFile, VolumeGroupDef,
};

// ============================================================================
// Workspace — 打开项目后的全量快照
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDto {
    pub root: String,
    pub name: String,
    pub author: Option<String>,
    pub language: Option<String>,
    pub book_id: String,
    pub book_title: String,
    pub chapters: Vec<ChapterDto>,
    pub entities: Vec<EntityDto>,
    pub relations: Vec<RelationDto>,
    pub threads: Vec<ThreadDto>,
    /// 未锚定指代台账（理解锚定产出 + 处置状态）
    pub unresolved_refs: Vec<UnresolvedRefDto>,
    pub total_words: u64,
}

/// 未锚定指代记录（anchoring.toml 单条 ref）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedRefDto {
    pub fragment_id: String,
    pub quote: String,
    pub hint: String,
    /// pending | ignored | resolved
    pub status: String,
    pub target: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterDto {
    pub id: String,
    pub title: String,
    /// 所属卷序号（1 起）；0 = 未分卷。与替换引擎同口径（chapters.toml 的
    /// volume_order，遗留卷副本按 outline.toml 统一；缺失 / 损坏按 0）
    pub volume_order: u32,
    pub scenes: Vec<SceneDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneDto {
    pub id: String,
    pub chapter_id: String,
    pub title: Option<String>,
    pub pov: Option<String>,
    pub mood: Option<String>,
    pub summary: Option<String>,
    pub fragment_count: usize,
    pub word_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityDto {
    pub id: String,
    /// character | location | item | organization
    pub kind: String,
    pub display_name: String,
    pub symbol: Option<String>,
    pub aliases: Vec<String>,
    /// 真名遮蔽中的预定真名（display_name 为正文代称）；null = 未遮蔽/已揭露。
    /// 只读展示用：save_entity_file 不回写此字段，UI 编辑不会误清遮蔽状态
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_name: Option<String>,
    /// 真名揭露记录（如「第 7 章」），仅展示用
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_revealed_in: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geography: Option<GeographyDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org: Option<OrgDto>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDto {
    pub race: Option<String>,
    pub gender: Option<String>,
    pub occupation: Option<String>,
    pub birth_year: Option<i32>,
    pub appearance: Option<String>,
    pub background: Option<String>,
    pub personality: Option<String>,
    pub habits: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GeographyDto {
    pub parent: Option<String>,
    pub kind: Option<String>,
    pub position: Option<String>,
    pub features: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OrgDto {
    pub kind: Option<String>,
    pub leader: Option<String>,
    pub territory: Option<String>,
    pub ideology: Option<String>,
    pub summary: Option<String>,
    pub location: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ItemDto {
    pub kind: Option<String>,
    pub grade: Option<String>,
    pub description: Option<String>,
    pub abilities: Option<String>,
    pub unique: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelationDto {
    pub id: String,
    pub from: String,
    pub to: String,
    pub relation: String,
    pub valid: Option<ValidityDef>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDto {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub goal: Option<String>,
    /// main | minor
    pub priority: String,
    /// 可见性范围：reader（默认，明线）| pov（暗线：回收不要求先揭示）
    pub scope: Option<String>,
    /// 计划埋设卷号（None = 全书长线）
    pub due_volume: Option<u32>,
    pub tags: Vec<String>,
    pub planted_at: Option<String>,
    pub revealed_at: Option<String>,
    pub resolved_at: Option<String>,
    pub abandoned: bool,
    /// 知识可见性（观察者 → 状态时间线）
    pub knowledge: Vec<ThreadKnowledgeDto>,
}

/// 线索可见性条目：一个观察者的知晓状态时间线
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadKnowledgeDto {
    /// reader | author | omniscient | character | organization
    pub observer_kind: String,
    /// character / organization 观察者的实体 ID（内置观察者为 None）
    pub observer_entity: Option<String>,
    /// 状态时间线（按场景 ID 排序存储，展示序由前端按阅读顺序重排）
    pub state_timeline: Vec<ThreadStateEntryDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStateEntryDto {
    pub scene: String,
    /// unknown | suspected | known
    pub state: String,
}

// ============================================================================
// Knowledge — 知识断言（上帝视角的事实真相）
// ============================================================================

/// 知识面板数据：断言列表 + 可作证据的片段清单
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeDto {
    pub assertions: Vec<AssertionDto>,
    /// 可作证据的片段（按阅读顺序，附「章节 · 场景」定位标签）
    pub fragments: Vec<FragmentRefDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionDto {
    pub id: String,
    /// 断言主体（实体 ID）
    pub subject: String,
    /// alive / age / holds / located_at / member_of / identity / status / 自定义
    pub predicate: String,
    /// 展示用值字符串（布尔/整数/文本统一转字符串）
    pub object: String,
    /// active | superseded | contradicted（空串视为 active）
    pub status: String,
    /// 来源：manual / ai:模型名 / 空
    pub extracted_by: String,
    pub evidence: Vec<EvidenceRefDto>,
    /// 有效期起止（"1023年9月" 样式，无则 None）
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRefDto {
    /// 证据 ID（ev_XXXX）
    pub id: String,
    /// 片段 ID（f_XXXX）
    pub fragment: String,
    /// 定位标签「章节 · 场景」
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FragmentRefDto {
    pub id: String,
    pub label: String,
}

/// add_assertion 的前端回执
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionOutcomeDto {
    pub id: String,
    /// 被自动废弃（status → superseded）的旧断言 ID
    pub superseded: Vec<String>,
    /// 与已有 active 断言完全相同，直接复用未新建
    pub deduplicated: bool,
    /// 同主体同谓词下仍处 active 的其他旧值（可多值谓词）
    pub coexisting: Vec<String>,
}

/// StoryTimeDef → "1023年9月15日" 或 "场景 sc_01_02" 样式（knowledge_file 的锚定义）
fn story_time_label(t: &story_project_format::knowledge_file::StoryTimeDef) -> String {
    if let Some(scene) = &t.scene {
        return format!("场景 {scene}");
    }
    let mut s = format!("{}年", t.year.unwrap_or(0));
    if let Some(m) = t.month {
        s.push_str(&format!("{m}月"));
        if let Some(d) = t.day {
            s.push_str(&format!("{d}日"));
        }
    }
    s
}

pub fn build_knowledge(root: &Path) -> Result<KnowledgeDto, String> {
    use story_project_format::knowledge_file::{AssertionsFile, EvidenceFile};

    let paths = story_project_format::ProjectPaths::new(root);

    // structure → 片段定位标签与阅读顺序清单
    let structure =
        story_project_format::StructureFile::from_toml_str(&read_file(&paths.structure_toml())?)
            .map_err(|e| format!("structure.toml 解析失败: {e}"))?;

    let mut frag_label: BTreeMap<String, String> = BTreeMap::new();
    let mut fragments = Vec::new();
    for cid in &structure.book.chapters {
        let Some(chapter) = structure.chapter.get(cid) else {
            continue;
        };
        for sid in &chapter.scenes {
            let Some(scene) = structure.scene.get(sid) else {
                continue;
            };
            let label = format!(
                "{} · {}",
                chapter.title,
                scene.title.as_deref().unwrap_or("")
            );
            for fid in &scene.fragments {
                if frag_label.insert(fid.clone(), label.clone()).is_none() {
                    fragments.push(FragmentRefDto {
                        id: fid.clone(),
                        label: label.clone(),
                    });
                }
            }
        }
    }

    // 证据登记表：ev_XXXX → 片段 ID
    let evidence_file: EvidenceFile = load_toml(&paths.knowledge_dir().join("evidence.toml"))?;
    let ev_fragment: BTreeMap<&str, &str> = evidence_file
        .evidence
        .iter()
        .map(|e| (e.id.as_str(), e.loc.as_str()))
        .collect();

    let assertions_file: AssertionsFile =
        load_toml(&paths.knowledge_dir().join("assertions.toml"))?;
    let assertions = assertions_file
        .assertions
        .iter()
        .map(|a| {
            let object = match &a.object {
                toml::Value::String(s) => s.clone(),
                toml::Value::Integer(i) => i.to_string(),
                toml::Value::Boolean(b) => b.to_string(),
                other => other.to_string(),
            };
            AssertionDto {
                id: a.id.clone(),
                subject: a.subject.clone(),
                predicate: a.predicate.clone(),
                object,
                status: if a.status.is_empty() {
                    "active".to_string()
                } else {
                    a.status.clone()
                },
                extracted_by: a.extracted_by.clone(),
                evidence: a
                    .evidence
                    .iter()
                    .filter_map(|ev_id| {
                        ev_fragment.get(ev_id.as_str()).map(|&fid| EvidenceRefDto {
                            id: ev_id.clone(),
                            fragment: fid.to_string(),
                            label: frag_label.get(fid).cloned().unwrap_or_default(),
                        })
                    })
                    .collect(),
                valid_from: a
                    .valid
                    .as_ref()
                    .and_then(|v| v.from.as_ref())
                    .map(story_time_label),
                valid_until: a
                    .valid
                    .as_ref()
                    .and_then(|v| v.until.as_ref())
                    .map(story_time_label),
            }
        })
        .collect();

    Ok(KnowledgeDto {
        assertions,
        fragments,
    })
}

// ============================================================================
// SceneDetail — 单个场景的编辑数据（含片段正文）
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneDetailDto {
    pub id: String,
    pub chapter_id: String,
    pub chapter_title: String,
    pub title: Option<String>,
    pub pov: Option<String>,
    pub mood: Option<String>,
    pub function: Option<String>,
    pub summary: Option<String>,
    pub story_time: Option<StoryTimeDef>,
    pub fragments: Vec<FragmentDto>,
    pub unreadable_fragments: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FragmentDto {
    pub id: String,
    pub text: String,
    pub anchors: Vec<AnchorDto>,
    pub word_count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorDto {
    pub entity: String,
    pub role: String,
}

// ============================================================================
// 整章阅读
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterSceneTextDto {
    pub scene_id: String,
    pub title: Option<String>,
    /// 该场景全部片段正文，空行连接
    pub text: String,
    pub word_count: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterReadDto {
    pub chapter_id: String,
    pub title: String,
    pub scenes: Vec<ChapterSceneTextDto>,
    pub word_count: u64,
}

// ============================================================================
// Compile — 诊断
// ============================================================================

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompileDto {
    /// false = 解析失败，面板显示 error 消息
    pub ok: bool,
    pub error: Option<String>,
    pub diagnostics: Vec<DiagDto>,
    /// 被项目级单条忽略吞掉的非 Error 诊断数（RFC-0005 §6）
    pub ignored_count: usize,
    pub stats: StatsDto,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StatsDto {
    pub fragment_count: usize,
    pub entity_count: usize,
    pub edge_count: usize,
    pub assertion_count: usize,
    pub evidence_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagDto {
    /// error | warning | hint | info
    pub severity: String,
    pub code: String,
    pub message: String,
    pub rule: Option<String>,
    pub entity: Option<String>,
    pub fragment: Option<String>,
    /// 稳定来源："parser" / "compiler:<rule_id>" / "validator:<name>"（忽略请求的键）
    pub source: String,
    pub structure: Option<String>,
    pub assertion: Option<String>,
    /// 是否可被单条忽略（非 Error、有具体目标、未修复）
    pub ignorable: bool,
    /// 不可忽略的原因（ignorable = false 时有值）
    pub ignore_blocker: Option<String>,
    /// 该诊断落到的场景 ID（去重、阅读序；与 result.diag_scenes 逐条对齐，
    /// 空即全书级问题）。时间线视图据此把问题挂到事件卡片上
    pub scenes: Vec<String>,
    /// 是否属于故事时间相关的问题（时间线视图只挂接这些码）
    pub time_related: bool,
}

// ============================================================================
// 场景属性补丁 — Option<Option<T>> 三态语义（None=不改 / null=清空 / 值=设置）
// ============================================================================

/// Tauri IPC（JSON）里 null 与字段缺失在 serde 默认 derive 下都会塌缩成 None，
/// 三态里的"清空"（Some(None)）无法表达——必须逐字段用本反序列化器区分。
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScenePatchDto {
    #[serde(default, deserialize_with = "double_option")]
    pub title: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub pov: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub mood: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub function: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub summary: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub story_time: Option<Option<StoryTimeDef>>,
}

// ============================================================================
// AI 配置 — camelCase 镜像（库类型为 snake_case）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AiConfigDto {
    pub profiles: Vec<AiProfileDto>,
    pub active_profile: Option<String>,
    /// 用途 → 档案 id 分配（write / agent / workflow…），
    /// 未列出的用途回退激活档案
    pub purpose_profiles: Option<std::collections::BTreeMap<String, String>>,
    /// 妙笔每轮对话的最大工具调用轮数（None = 默认 40，生效时 clamp 1–200）
    pub agent_max_tool_turns: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProfileDto {
    pub id: String,
    /// 来源预设 id（deepseek 等；空 = 手动配置）
    pub preset: Option<String>,
    pub name: String,
    /// anthropic | openai | gemini
    pub provider: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub api_url: Option<String>,
    pub api_url_full: Option<bool>,
    /// 思考深度：auto | off | low | medium | high
    /// auto = 不发送思考参数，跟随模型默认（适用于必须开启思考的模型）
    pub thinking: Option<String>,
    /// 单次生成请求超时（秒）；None = 默认 300
    pub timeout_secs: Option<u64>,
    /// 单次生成的输出 token 上限（含思考配额）；None = 各功能默认值
    pub max_tokens: Option<u64>,
    /// 模型是否支持 100 万 token 长上下文；None = 跟随默认预算
    pub long_context: Option<bool>,
    /// OpenAI 接口模式：chat（Chat Completions，兼容最广）| responses（OpenAI 原生，GPT-5/o 系列）
    /// 仅 provider="openai" 生效；anthropic / gemini 恒为 None
    pub api_mode: Option<String>,
    /// 私有参数（deep merge 进请求体，支持 provider 私有字段）
    pub extra_body: Option<serde_json::Value>,
    /// 自定义请求头（追加，不覆盖认证头）
    pub extra_headers: Option<std::collections::BTreeMap<String, String>>,
    /// 上次连接测试结果
    pub last_test: Option<story_studio_lib::ai::ProfileTestRecord>,
}

fn thinking_to_str(t: &story_ai_runtime::ThinkingConfig) -> String {
    use story_ai_runtime::ThinkingConfig;
    match t {
        ThinkingConfig::Auto => "auto",
        ThinkingConfig::Off => "off",
        ThinkingConfig::Low => "low",
        ThinkingConfig::Medium => "medium",
        ThinkingConfig::High => "high",
        ThinkingConfig::Budget(_) => "medium",
    }
    .to_string()
}

fn thinking_from_str(s: &str) -> Option<story_ai_runtime::ThinkingConfig> {
    use story_ai_runtime::ThinkingConfig;
    match s {
        "auto" => Some(ThinkingConfig::Auto),
        "off" => Some(ThinkingConfig::Off),
        "low" => Some(ThinkingConfig::Low),
        "medium" => Some(ThinkingConfig::Medium),
        "high" => Some(ThinkingConfig::High),
        _ => None,
    }
}

impl From<&story_studio_lib::ai::GlobalAiConfig> for AiConfigDto {
    fn from(c: &story_studio_lib::ai::GlobalAiConfig) -> Self {
        AiConfigDto {
            profiles: c
                .profiles
                .as_ref()
                .map(|ps| {
                    ps.iter()
                        .map(|p| AiProfileDto {
                            id: p.id.clone(),
                            preset: p.preset.clone(),
                            name: p.name.clone(),
                            provider: p.provider.clone(),
                            model: p.model.clone(),
                            api_key: p.api_key.clone(),
                            api_url: p.api_url.clone(),
                            api_url_full: p.api_url_full,
                            thinking: p.thinking.as_ref().map(thinking_to_str),
                            timeout_secs: p.timeout_secs,
                            max_tokens: p.max_tokens,
                            long_context: p.long_context,
                            api_mode: p.api_mode.as_ref().map(|m| match m {
                                story_ai_runtime::ApiMode::Responses => "responses".to_string(),
                                story_ai_runtime::ApiMode::Chat => "chat".to_string(),
                            }),
                            extra_body: p.extra_body.clone(),
                            extra_headers: p.extra_headers.as_ref().map(|hs| {
                                hs.iter()
                                    .cloned()
                                    .collect::<std::collections::BTreeMap<_, _>>()
                            }),
                            last_test: p.last_test.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            active_profile: c.active_profile.clone(),
            purpose_profiles: c.purpose_profiles.clone(),
            agent_max_tool_turns: c.agent_max_tool_turns,
        }
    }
}

impl From<&AiProfileDto> for story_studio_lib::ai::ProviderProfile {
    fn from(p: &AiProfileDto) -> Self {
        story_studio_lib::ai::ProviderProfile {
            id: p.id.clone(),
            preset: p.preset.clone(),
            last_test: p.last_test.clone(),
            name: p.name.clone(),
            provider: p.provider.clone(),
            model: p.model.clone(),
            api_key: p.api_key.clone(),
            api_url: p.api_url.clone(),
            api_url_full: p.api_url_full,
            extra_body: p.extra_body.clone(),
            extra_headers: p
                .extra_headers
                .as_ref()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
            thinking: p.thinking.as_deref().and_then(thinking_from_str),
            timeout_secs: p.timeout_secs,
            max_tokens: p.max_tokens,
            long_context: p.long_context,
            // 非 openai provider（anthropic / gemini）不使用该字段（恒 None）
            api_mode: if p.provider.as_deref() == Some("openai") {
                match p.api_mode.as_deref() {
                    Some("responses") => Some(story_ai_runtime::ApiMode::Responses),
                    _ => Some(story_ai_runtime::ApiMode::Chat),
                }
            } else {
                None
            },
        }
    }
}

impl From<&AiConfigDto> for story_studio_lib::ai::GlobalAiConfig {
    fn from(c: &AiConfigDto) -> Self {
        story_studio_lib::ai::GlobalAiConfig {
            profiles: Some(c.profiles.iter().map(Into::into).collect()),
            active_profile: c.active_profile.clone(),
            purpose_profiles: c.purpose_profiles.clone(),
            agent_max_tool_turns: c.agent_max_tool_turns,
            ..Default::default()
        }
    }
}

// ============================================================================
// 转换辅助 — 库类型 → DTO
// ============================================================================

/// 字数统计（全工作区统一口径：CJK 每字 1、ASCII 词 1、标点不计）
pub fn count_words(text: &str) -> u64 {
    story_studio_lib::workflow::count_words(text) as u64
}

pub fn to_entity_dto(kind: &str, ef: &EntityFile) -> EntityDto {
    EntityDto {
        id: ef.id.clone(),
        kind: kind.to_string(),
        display_name: ef.display_name.clone(),
        symbol: ef.symbol.clone(),
        aliases: ef.aliases.clone(),
        secret_name: ef.secret_name.clone(),
        name_revealed_in: ef.name_revealed_in.clone(),
        profile: ef.profile.as_ref().map(profile_to_dto),
        geography: ef.geography.as_ref().map(|g| GeographyDto {
            parent: g.parent.clone(),
            kind: g.kind.clone(),
            position: g.position.clone(),
            features: g.features.clone(),
            summary: g.summary.clone(),
        }),
        org: ef.org.as_ref().map(|o| OrgDto {
            kind: o.kind.clone(),
            leader: o.leader.clone(),
            territory: o.territory.clone(),
            ideology: o.ideology.clone(),
            summary: o.summary.clone(),
            location: o.location.clone(),
        }),
        item: ef.item.as_ref().map(|i| ItemDto {
            kind: i.kind.clone(),
            grade: i.grade.clone(),
            description: i.description.clone(),
            abilities: i.abilities.clone(),
            unique: i.unique,
        }),
        attributes: ef.attributes.clone(),
    }
}

fn profile_to_dto(p: &ProfileSection) -> ProfileDto {
    ProfileDto {
        race: p.race.clone(),
        gender: p.gender.clone(),
        occupation: p.occupation.clone(),
        birth_year: p.birth_year,
        appearance: p.appearance.clone(),
        background: p.background.clone(),
        personality: p.personality.clone(),
        habits: p.habits.clone(),
    }
}

fn profile_from_dto(p: &ProfileDto) -> ProfileSection {
    ProfileSection {
        race: p.race.clone(),
        gender: p.gender.clone(),
        occupation: p.occupation.clone(),
        birth_year: p.birth_year,
        appearance: p.appearance.clone(),
        background: p.background.clone(),
        personality: p.personality.clone(),
        habits: p.habits.clone(),
    }
}

pub fn item_from_dto(i: &ItemDto) -> ItemSection {
    ItemSection {
        kind: i.kind.clone(),
        grade: i.grade.clone(),
        description: i.description.clone(),
        abilities: i.abilities.clone(),
        unique: i.unique,
    }
}

pub fn to_thread_dto(t: &ThreadDef) -> ThreadDto {
    ThreadDto {
        id: t.id.clone(),
        title: t.title.clone(),
        description: t.description.clone(),
        goal: t.goal.clone(),
        priority: t.priority.clone(),
        scope: t.scope.clone(),
        due_volume: t.due_volume,
        tags: t.tags.clone(),
        planted_at: t.planted_at.clone(),
        revealed_at: t.revealed_at.clone(),
        resolved_at: t.resolved_at.clone(),
        abandoned: t.abandoned,
        knowledge: t
            .knowledge
            .iter()
            .map(|k| {
                let (kind, entity) = match &k.observer {
                    ObserverDef::Builtin(s) => (s.clone(), None),
                    ObserverDef::Character { character } => {
                        ("character".to_string(), Some(character.clone()))
                    }
                    ObserverDef::Organization { organization } => {
                        ("organization".to_string(), Some(organization.clone()))
                    }
                };
                ThreadKnowledgeDto {
                    observer_kind: kind,
                    observer_entity: entity,
                    state_timeline: k
                        .state_timeline
                        .iter()
                        .map(|e| ThreadStateEntryDto {
                            scene: e.scene.clone(),
                            state: e.state.clone(),
                        })
                        .collect(),
                }
            })
            .collect(),
    }
}

pub fn to_fragment_dto(file: &FragmentFile) -> FragmentDto {
    FragmentDto {
        id: file.frontmatter.id.clone(),
        text: file.text.clone(),
        anchors: file
            .frontmatter
            .anchors
            .iter()
            .map(|a: &AnchorEntry| AnchorDto {
                entity: a.entity.clone(),
                role: a.role.clone(),
            })
            .collect(),
        word_count: count_words(&file.text),
    }
}

pub fn to_relation_dto(r: &story_project_format::RelationDef) -> RelationDto {
    RelationDto {
        id: r.id.clone(),
        from: r.from.clone(),
        to: r.to.clone(),
        relation: r.relation.clone(),
        valid: r.valid.clone(),
    }
}

pub fn read_file(path: &std::path::Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))
}

/// 从 TOML 加载，不存在或为空则 Default（镜像 mutations.rs 的私有辅助）
pub fn load_toml<T>(path: &std::path::Path) -> Result<T, String>
where
    T: serde::de::DeserializeOwned + Default,
{
    if !path.exists() {
        return Ok(T::default());
    }
    let content = read_file(path)?;
    if content.trim().is_empty() {
        return Ok(T::default());
    }
    toml::from_str(&content).map_err(|e| format!("解析 {} 失败: {e}", path.display()))
}

/// 读取一个 fragment 文件
pub fn load_fragment_file(root: &Path, fragment_id: &str) -> Result<FragmentFile, String> {
    let paths = story_project_format::ProjectPaths::new(root);
    let path = paths
        .file_for_id(fragment_id)
        .ok_or_else(|| format!("无效的片段 ID: {fragment_id}"))?;
    if !path.exists() {
        return Err(format!("片段文件不存在: {}", path.display()));
    }
    let content = read_file(&path)?;
    FragmentFile::parse(&content).map_err(|e| format!("片段 {fragment_id} 解析失败: {e}"))
}

/// 保存实体文件（EntityFile ← DTO，id 决定路径）
pub fn save_entity_file(root: &Path, dto: &EntityDto) -> Result<(), String> {
    use story_studio_lib::mutations::EntityKind;

    let kind = EntityKind::from_id(&dto.id).map_err(|e| e.to_string())?;
    let mut ef = match story_project_format::ProjectPaths::new(root).file_for_id(&dto.id) {
        Some(path) if path.exists() => {
            let content = read_file(&path)?;
            EntityFile::from_toml_str(&content).map_err(|e| format!("解析实体失败: {e}"))?
        }
        _ => EntityFile::new_character(&dto.id, &dto.display_name),
    };

    ef.id = dto.id.clone();
    ef.display_name = dto.display_name.clone();
    ef.symbol = dto.symbol.clone().filter(|s| !s.is_empty());
    // 遮蔽状态随 DTO 回写（前端揭示/改名需要落盘）；空串视作清除
    ef.secret_name = dto.secret_name.clone().filter(|s| !s.trim().is_empty());
    ef.name_revealed_in = dto
        .name_revealed_in
        .clone()
        .filter(|s| !s.trim().is_empty());
    ef.aliases = dto
        .aliases
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if kind == EntityKind::Character {
        ef.profile = Some(profile_from_dto(
            dto.profile.as_ref().unwrap_or(&ProfileDto::default()),
        ));
    } else {
        ef.profile = None;
    }
    if kind == EntityKind::Location {
        ef.geography =
            dto.geography
                .clone()
                .map(|g| story_project_format::entity_file::GeographySection {
                    parent: g.parent,
                    kind: g.kind,
                    position: g.position,
                    features: g.features,
                    summary: g.summary,
                });
    } else {
        ef.geography = None;
    }
    if kind == EntityKind::Organization {
        ef.org = Some(match dto.org.clone() {
            Some(o) => story_project_format::entity_file::OrgSection {
                kind: o.kind,
                leader: o.leader,
                territory: o.territory,
                ideology: o.ideology,
                summary: o.summary,
                location: o.location,
            },
            None => Default::default(),
        });
    } else {
        ef.org = None;
    }
    if kind == EntityKind::Item {
        ef.item = Some(item_from_dto(
            dto.item.as_ref().unwrap_or(&ItemDto::default()),
        ));
    } else {
        ef.item = None;
    }

    let dir = kind.dir(&story_project_format::ProjectPaths::new(root));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let toml_content = ef
        .to_toml_string()
        .map_err(|e| format!("序列化实体失败: {e}"))?;
    std::fs::write(dir.join(format!("{}.toml", dto.id)), toml_content)
        .map_err(|e| format!("写入实体文件失败: {e}"))
}

// ============================================================================
// 世界观（设计层）：概念 / 体系 / 历法。地理与势力是实体，不在此列。
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorldviewDto {
    pub concepts: Vec<ConceptDto>,
    pub systems: Vec<SystemDto>,
    pub eras: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConceptDto {
    pub name: String,
    pub category: Option<String>,
    pub summary: Option<String>,
    pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemDto {
    pub name: String,
    pub kind: Option<String>,
    pub levels: Option<String>,
    pub rules: Option<String>,
    pub summary: Option<String>,
}

/// 读取世界观（worldview/ 目录，文件缺失按空处理）
pub fn build_worldview(root: &Path) -> Result<WorldviewDto, String> {
    let paths = story_project_format::ProjectPaths::new(root);
    let concepts: Vec<ConceptDto> = load_toml::<ConceptsFile>(&paths.worldview_concepts_toml())?
        .concepts
        .iter()
        .map(|c| ConceptDto {
            name: c.name.clone(),
            category: c.category.clone(),
            summary: c.summary.clone(),
            details: c.details.clone(),
        })
        .collect();
    let systems: Vec<SystemDto> = load_toml::<SystemsFile>(&paths.worldview_systems_toml())?
        .systems
        .iter()
        .map(|s| SystemDto {
            name: s.name.clone(),
            kind: s.kind.clone(),
            levels: s.levels.clone(),
            rules: s.rules.clone(),
            summary: s.summary.clone(),
        })
        .collect();
    let eras = load_toml::<TimelineFile>(&paths.worldview_timeline_toml())?.eras;
    Ok(WorldviewDto {
        concepts,
        systems,
        eras,
    })
}

/// 保存世界观（整体写回 worldview/ 目录三个文件）
pub fn save_worldview(root: &Path, dto: &WorldviewDto) -> Result<(), String> {
    use story_project_format::WorldviewSectionFile;

    let paths = story_project_format::ProjectPaths::new(root);
    std::fs::create_dir_all(paths.worldview_dir())
        .map_err(|e| format!("创建 worldview/ 目录失败: {e}"))?;

    let concepts = ConceptsFile {
        concepts: dto
            .concepts
            .iter()
            .filter(|c| !c.name.trim().is_empty())
            .map(|c| ConceptDef {
                name: c.name.trim().to_string(),
                category: c
                    .category
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                summary: c
                    .summary
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                details: c
                    .details
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            })
            .collect(),
    };
    let systems = SystemsFile {
        systems: dto
            .systems
            .iter()
            .filter(|s| !s.name.trim().is_empty())
            .map(|s| SystemDef {
                name: s.name.trim().to_string(),
                kind: s
                    .kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                levels: s
                    .levels
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                rules: s
                    .rules
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                summary: s
                    .summary
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            })
            .collect(),
    };
    let timeline = TimelineFile {
        eras: dto
            .eras
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    };

    let files: [(std::path::PathBuf, String); 3] = [
        (
            paths.worldview_concepts_toml(),
            concepts
                .to_toml_string()
                .map_err(|e| format!("序列化 concepts.toml 失败: {e}"))?,
        ),
        (
            paths.worldview_systems_toml(),
            systems
                .to_toml_string()
                .map_err(|e| format!("序列化 systems.toml 失败: {e}"))?,
        ),
        (
            paths.worldview_timeline_toml(),
            timeline
                .to_toml_string()
                .map_err(|e| format!("序列化 timeline.toml 失败: {e}"))?,
        ),
    ];
    for (path, content) in files {
        std::fs::write(&path, content).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    }
    Ok(())
}

// ============================================================================
// 章节脉络（chapters.toml：卷分组 + 逐章脉络）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChaptersOutlineDto {
    pub volumes: Vec<VolumeGroupDto>,
    pub chapters: Vec<ChapterOutlineItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VolumeGroupDto {
    pub name: String,
    pub order: u32,
    pub theme: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterOutlineItemDto {
    /// 对齐 structure.toml 的章节 ID；设计阶段（虚拟章）为 null
    pub chapter_id: Option<String>,
    pub title: String,
    /// 所属卷序号（1-based）；0 = 未分卷
    pub volume_order: u32,
    pub summary: Option<String>,
    pub goal: Option<String>,
    pub beats: Vec<String>,
    /// 涉及角色 ID
    pub characters: Vec<String>,
    /// 涉及线索 ID
    pub threads: Vec<String>,
    /// 场景规划（由流水线在落实场景时回填，前端只读透传）
    pub scenes: Vec<String>,
    pub hook: Option<String>,
    pub notes: Option<String>,
    /// planned / writing / completed
    pub status: String,
}

/// 读取章节脉络（chapters.toml 章节列表 + outline.toml 统一卷结构，
/// 读取时完成遗留卷副本的合并迁移；文件缺失按空处理）
pub fn build_chapters_outline(root: &Path) -> Result<ChaptersOutlineDto, String> {
    let paths = story_project_format::ProjectPaths::new(root);
    let (file, volumes) = story_project_format::load_chapters_unified(&paths);
    Ok(ChaptersOutlineDto {
        volumes: volumes
            .iter()
            .map(|v| VolumeGroupDto {
                name: v.name.clone(),
                order: v.order,
                theme: v.theme.clone(),
                summary: v.summary.clone(),
            })
            .collect(),
        chapters: file
            .chapters
            .iter()
            .map(|c| ChapterOutlineItemDto {
                chapter_id: c.chapter_id.clone(),
                title: c.title.clone(),
                volume_order: c.volume_order,
                summary: c.summary.clone(),
                goal: c.goal.clone(),
                beats: c.beats.clone(),
                characters: c.characters.clone(),
                threads: c.threads.clone(),
                scenes: c.scenes.clone(),
                hook: c.hook.clone(),
                notes: c.notes.clone(),
                status: c.status.clone(),
            })
            .collect(),
    })
}

/// 保存章节脉络（整体写回 chapters.toml，带防御清理）。
///
/// 清理规则：空名卷/空标题章丢弃、卷 order 冲突丢弃、章节引用不存在的卷时归入未分卷、
/// 非法 status 归为 planned、字符串去空白。chapter_id / scenes / threads 原样保留
///（scenes 由流水线回填，丢了会破坏逐章成书）。
pub fn save_chapters_outline(root: &Path, dto: &ChaptersOutlineDto) -> Result<(), String> {
    let clean = |s: &Option<String>| -> Option<String> {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let clean_list = |v: &[String]| -> Vec<String> {
        v.iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };

    let mut volumes: Vec<VolumeGroupDef> = Vec::new();
    for v in &dto.volumes {
        let name = v.name.trim();
        if name.is_empty() || volumes.iter().any(|x| x.order == v.order) {
            continue;
        }
        volumes.push(VolumeGroupDef {
            name: name.to_string(),
            order: v.order,
            theme: clean(&v.theme),
            summary: clean(&v.summary),
        });
    }
    // 统一卷序连续（数组序 1..n）：前端删除中间卷后 order 会跳跃，
    // 压缩重编的同时把章节的卷引用一并重映射，避免断链
    volumes.sort_by_key(|v| v.order);
    let order_remap: std::collections::HashMap<u32, u32> = volumes
        .iter()
        .enumerate()
        .map(|(i, v)| (v.order, (i + 1) as u32))
        .collect();
    for (i, v) in volumes.iter_mut().enumerate() {
        v.order = (i + 1) as u32;
    }

    let mut chapters: Vec<ChapterOutlineDef> = Vec::new();
    for c in &dto.chapters {
        let title = c.title.trim();
        if title.is_empty() {
            continue;
        }
        chapters.push(ChapterOutlineDef {
            chapter_id: clean(&c.chapter_id),
            title: title.to_string(),
            volume_order: order_remap.get(&c.volume_order).copied().unwrap_or(0),
            summary: clean(&c.summary),
            goal: clean(&c.goal),
            beats: clean_list(&c.beats),
            characters: clean_list(&c.characters),
            threads: clean_list(&c.threads),
            scenes: clean_list(&c.scenes),
            hook: clean(&c.hook),
            notes: clean(&c.notes),
            status: if story_project_format::is_valid_status(&c.status) {
                c.status.trim().to_string()
            } else {
                "planned".to_string()
            },
        });
    }

    // 卷结构写入唯一真相源 outline.toml；chapters.toml 只存章节（卷副本不再保留）
    let paths = story_project_format::ProjectPaths::new(root);
    story_project_format::save_outline_volumes(&paths, &volumes)
        .map_err(|e| format!("写入卷结构失败: {e}"))?;
    let file = ChaptersFile {
        volumes: Vec::new(),
        chapters,
    };
    let content = file
        .to_toml_string()
        .map_err(|e| format!("序列化 chapters.toml 失败: {e}"))?;
    let path = paths.chapters_toml();
    std::fs::write(&path, content).map_err(|e| format!("写入 chapters.toml 失败: {e}"))
}

/// 汇总项目全量工作区数据
pub fn build_workspace(
    root: &Path,
    info: &story_studio_lib::ProjectInfo,
) -> Result<WorkspaceDto, String> {
    let paths = story_project_format::ProjectPaths::new(root);

    let structure =
        story_project_format::StructureFile::from_toml_str(&read_file(&paths.structure_toml())?)
            .map_err(|e| format!("structure.toml 解析失败: {e}"))?;
    let chapters = load_chapter_dtos(root)?;

    // 实体：扫描四类目录
    let mut entities = Vec::new();
    for (kind, dir) in [
        ("character", paths.characters_dir()),
        ("location", paths.locations_dir()),
        ("item", paths.items_dir()),
        ("organization", paths.organizations_dir()),
    ] {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if let Ok(content) = read_file(&p) {
                if let Ok(ef) = EntityFile::from_toml_str(&content) {
                    entities.push(to_entity_dto(kind, &ef));
                }
            }
        }
    }
    entities.sort_by(|a, b| a.display_name.cmp(&b.display_name));

    // 关系
    let relations = load_toml::<RelationsFile>(&paths.relations_toml())?
        .relations
        .iter()
        .map(to_relation_dto)
        .collect();

    // 叙事线索
    let threads = load_toml::<ThreadsFile>(&paths.threads_toml())?
        .threads
        .iter()
        .map(to_thread_dto)
        .collect();

    // 未锚定指代台账（anchoring.toml，可缺省）
    let unresolved_refs =
        load_toml::<story_project_format::AnchoringFile>(&paths.anchoring_toml())?
            .refs
            .iter()
            .map(|r| UnresolvedRefDto {
                fragment_id: r.fragment_id.clone(),
                quote: r.quote.clone(),
                hint: r.hint.clone(),
                status: r.status.clone(),
                target: r.target.clone(),
            })
            .collect();

    let total_words = chapters
        .iter()
        .flat_map(|c| c.scenes.iter())
        .map(|s| s.word_count)
        .sum();

    Ok(WorkspaceDto {
        root: root.display().to_string(),
        name: info.name.clone(),
        author: info.author.clone(),
        language: info.language.clone(),
        book_id: structure.book.id.clone(),
        book_title: structure.book.title.clone(),
        chapters,
        entities,
        relations,
        threads,
        unresolved_refs,
        total_words,
    })
}

/// 章节 → 卷序号映射。与替换引擎（`replace_engine` 经 `scene_index::load_volumes`）
/// 同一口径：`chapters.toml` 的 `volume_order`，遗留卷副本按 `outline.toml` 在内存里
/// 统一（不落盘）；文件缺失 / 损坏按空处理（章节即 0 = 未分卷）。
/// 同一 chapter_id 出现多次（多行脉络绑到一章）时取首行。
/// （`load_volumes` 是 studio-lib 的 `pub(crate)`，这里镜像它的读取逻辑。）
fn load_chapter_volumes(paths: &story_project_format::ProjectPaths) -> BTreeMap<String, u32> {
    let mut chapters = std::fs::read_to_string(paths.chapters_toml())
        .ok()
        .and_then(|c| ChaptersFile::from_toml_str(&c).ok())
        .unwrap_or_default();
    let mut outline = std::fs::read_to_string(paths.outline_toml())
        .ok()
        .and_then(|c| OutlineFile::from_toml_str(&c).ok())
        .unwrap_or_default();
    let _remap = story_project_format::unify_volumes(&mut outline, &mut chapters);

    let mut by_chapter: BTreeMap<String, u32> = BTreeMap::new();
    for c in &chapters.chapters {
        if let Some(id) = &c.chapter_id {
            by_chapter.entry(id.clone()).or_insert(c.volume_order);
        }
    }
    by_chapter
}

/// 加载章节结构（Book → Chapter → Scene），计算每场景字数
pub fn load_chapter_dtos(root: &Path) -> Result<Vec<ChapterDto>, String> {
    let paths = story_project_format::ProjectPaths::new(root);
    let structure =
        story_project_format::StructureFile::from_toml_str(&read_file(&paths.structure_toml())?)
            .map_err(|e| format!("structure.toml 解析失败: {e}"))?;
    let volume_by_chapter = load_chapter_volumes(&paths);

    let mut chapters = Vec::new();
    for ch_id in &structure.book.chapters {
        let ch_def: &ChapterDef = structure.chapter.get(ch_id).ok_or_else(|| {
            format!("structure.toml 不一致: 章节 {ch_id} 在 book.chapters 中但缺少定义")
        })?;
        let mut scenes = Vec::new();
        for sc_id in &ch_def.scenes {
            let sc_def = structure.scene.get(sc_id).ok_or_else(|| {
                format!("structure.toml 不一致: 场景 {sc_id} 在章节 scenes 中但缺少定义")
            })?;
            let words: u64 = sc_def
                .fragments
                .iter()
                .filter_map(|f| load_fragment_file(root, f).ok())
                .map(|ff| count_words(&ff.text))
                .sum();
            scenes.push(SceneDto {
                id: sc_id.clone(),
                chapter_id: ch_id.clone(),
                title: sc_def.title.clone(),
                pov: sc_def.pov.clone(),
                mood: sc_def.mood.clone(),
                summary: sc_def.summary.clone(),
                fragment_count: sc_def.fragments.len(),
                word_count: words,
            });
        }
        chapters.push(ChapterDto {
            id: ch_id.clone(),
            title: ch_def.title.clone(),
            volume_order: volume_by_chapter.get(ch_id).copied().unwrap_or(0),
            scenes,
        });
    }
    Ok(chapters)
}

// ============================================================================
// 提示词自定义（项目级覆盖，prompts/{id}.md）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptDto {
    pub id: String,
    pub label: String,
    pub group: String,
    pub description: String,
    /// 必需占位符（保存时前后端都校验齐全）
    pub placeholders: Vec<String>,
    /// 内置提示词全文
    pub builtin: String,
    /// 项目覆盖内容（prompts/{id}.md 存在且非空时）
    pub custom: Option<String>,
}

impl From<story_studio_lib::prompt_custom::PromptEntry> for PromptDto {
    fn from(entry: story_studio_lib::prompt_custom::PromptEntry) -> Self {
        Self {
            id: entry.id,
            label: entry.label,
            group: entry.group,
            description: entry.description,
            placeholders: entry.placeholders,
            builtin: entry.builtin,
            custom: entry.custom,
        }
    }
}

// ============================================================================
// 书籍信息（outline.toml [story] 段；title/setting/time_span 由后端保留，不在此 DTO）
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BookMetaDto {
    pub genre: Option<String>,
    /// 一句话卖点（建书向导落盘，表单可改）
    pub tagline: Option<String>,
    /// 给读者看的简介
    pub blurb: Option<String>,
    pub premise: Option<String>,
    pub theme: Option<String>,
    pub audience: Option<String>,
    pub pov: Option<String>,
    pub style: Option<String>,
    pub target_words: Option<u64>,
    pub chapter_words: Option<u64>,
}

impl From<story_project_format::StoryMeta> for BookMetaDto {
    fn from(m: story_project_format::StoryMeta) -> Self {
        Self {
            genre: m.genre,
            tagline: m.tagline,
            blurb: m.blurb,
            premise: m.premise,
            theme: m.theme,
            audience: m.audience,
            pov: m.pov,
            style: m.style,
            target_words: m.target_words,
            chapter_words: m.chapter_words,
        }
    }
}

impl From<BookMetaDto> for story_project_format::StoryMeta {
    fn from(m: BookMetaDto) -> Self {
        Self {
            title: None,
            genre: m.genre,
            tagline: m.tagline,
            blurb: m.blurb,
            premise: m.premise,
            theme: m.theme,
            setting: None,
            time_span: None,
            audience: m.audience,
            target_words: m.target_words,
            chapter_words: m.chapter_words,
            pov: m.pov,
            style: m.style,
        }
    }
}

#[cfg(test)]
mod worldview_tests {
    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "worldview-dto-test-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn worldview_roundtrip() {
        let root = temp_root("roundtrip");
        let dto = WorldviewDto {
            concepts: vec![ConceptDto {
                name: "灵气".into(),
                category: Some("世界规则".into()),
                summary: Some("天地间的基础能量".into()),
                details: Some("  ".into()), // 纯空白应被清为 None
            }],
            systems: vec![SystemDto {
                name: "守灯术".into(),
                kind: Some("magic".into()),
                levels: Some("照夜→引星→续日".into()),
                rules: None,
                summary: Some("点灯折寿".into()),
            }],
            eras: vec!["创世".into(), "灯历".into()],
        };

        save_worldview(&root, &dto).unwrap();
        let loaded = build_worldview(&root).unwrap();

        assert_eq!(loaded.concepts.len(), 1);
        assert_eq!(loaded.concepts[0].name, "灵气");
        assert_eq!(loaded.concepts[0].details, None, "空白详情应被清理");
        assert_eq!(loaded.systems.len(), 1);
        assert_eq!(loaded.systems[0].levels.as_deref(), Some("照夜→引星→续日"));
        assert_eq!(loaded.eras, vec!["创世", "灯历"]);

        // 空概念名在保存时被过滤
        let mut with_empty = loaded.clone();
        with_empty.concepts.push(ConceptDto {
            name: "   ".into(),
            category: None,
            summary: None,
            details: None,
        });
        save_worldview(&root, &with_empty).unwrap();
        assert_eq!(build_worldview(&root).unwrap().concepts.len(), 1);
    }

    #[test]
    fn worldview_missing_files_yield_default() {
        let root = temp_root("missing");
        let loaded = build_worldview(&root).unwrap();
        assert!(loaded.concepts.is_empty());
        assert!(loaded.systems.is_empty());
        assert!(loaded.eras.is_empty());
    }
}

#[cfg(test)]
mod chapters_outline_tests {
    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "chapters-outline-test-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn chapters_outline_roundtrip_with_cleanup() {
        let root = temp_root("roundtrip");
        let dto = ChaptersOutlineDto {
            volumes: vec![
                VolumeGroupDto {
                    name: "第一卷 灯下".into(),
                    order: 1,
                    theme: Some("启程".into()),
                    summary: Some("离乡".into()),
                },
                VolumeGroupDto {
                    // order=1 重复 → 保存时丢弃
                    name: "重复卷".into(),
                    order: 1,
                    theme: None,
                    summary: None,
                },
            ],
            chapters: vec![
                ChapterOutlineItemDto {
                    chapter_id: Some("ch_01".into()),
                    title: "灯灭之夜".into(),
                    volume_order: 1,
                    summary: Some("山门最后一盏灯熄".into()),
                    goal: Some("引出主线".into()),
                    beats: vec!["灯灭".into(), "下山".into()],
                    characters: vec!["c_0001".into()],
                    threads: vec!["t_0001".into()],
                    scenes: vec!["sc_01_01".into()],
                    hook: Some("来客身份".into()),
                    notes: None,
                    status: "completed".into(),
                },
                ChapterOutlineItemDto {
                    chapter_id: None,
                    title: "   ".into(), // 空标题 → 丢弃
                    volume_order: 9,     // 引用不存在的卷 → 未分卷
                    summary: None,
                    goal: None,
                    beats: vec![],
                    characters: vec![],
                    threads: vec![],
                    scenes: vec![],
                    hook: None,
                    notes: None,
                    status: "bogus".into(), // 非法状态 → planned
                },
            ],
        };

        save_chapters_outline(&root, &dto).unwrap();
        let loaded = build_chapters_outline(&root).unwrap();

        // 空 order 重复卷被丢弃
        assert_eq!(loaded.volumes.len(), 1);
        assert_eq!(loaded.volumes[0].name, "第一卷 灯下");
        // 空标题章被丢弃
        assert_eq!(loaded.chapters.len(), 1);
        let ch = &loaded.chapters[0];
        assert_eq!(ch.chapter_id.as_deref(), Some("ch_01"));
        assert_eq!(ch.status, "completed");
        // scenes/threads 原样保留（流水线回填数据不能丢）
        assert_eq!(ch.scenes, vec!["sc_01_01"]);
        assert_eq!(ch.threads, vec!["t_0001"]);
    }

    #[test]
    fn chapters_outline_invalid_refs_sanitized() {
        let root = temp_root("sanitize");
        let dto = ChaptersOutlineDto {
            volumes: vec![],
            chapters: vec![ChapterOutlineItemDto {
                chapter_id: None,
                title: "孤章".into(),
                volume_order: 3, // 无卷可引用
                summary: None,
                goal: None,
                beats: vec![],
                characters: vec![],
                threads: vec![],
                scenes: vec![],
                hook: None,
                notes: None,
                status: "writing".into(),
            }],
        };
        save_chapters_outline(&root, &dto).unwrap();
        let loaded = build_chapters_outline(&root).unwrap();
        assert_eq!(loaded.chapters[0].volume_order, 0, "无效卷引用归入未分卷");
    }

    #[test]
    fn chapters_outline_missing_file_yields_default() {
        let root = temp_root("missing");
        let loaded = build_chapters_outline(&root).unwrap();
        assert!(loaded.volumes.is_empty());
        assert!(loaded.chapters.is_empty());
    }

    #[test]
    fn legacy_chapters_volumes_migrate_to_outline() {
        // 旧格式：卷副本存在 chapters.toml、outline.toml 为空
        let root = temp_root("legacy");
        std::fs::write(
            root.join("chapters.toml"),
            r#"
[[volumes]]
name = "第一卷 风起"
order = 1

[[volumes]]
name = "第二卷 潮生"
order = 2

[[chapters]]
title = "雨夜"
volume_order = 1

[[chapters]]
title = "渡河"
volume_order = 2
"#,
        )
        .unwrap();

        let loaded = build_chapters_outline(&root).unwrap();
        assert_eq!(loaded.volumes.len(), 2, "统一卷来自迁移结果");
        assert_eq!(loaded.volumes[1].name, "第二卷 潮生");
        assert_eq!(loaded.chapters[1].volume_order, 2);

        // 迁移已落盘：chapters.toml 副本清空，卷归 outline.toml
        let chapters_raw = std::fs::read_to_string(root.join("chapters.toml")).unwrap();
        assert!(!chapters_raw.contains("[[volumes]]"), "{chapters_raw}");
        let outline_raw = std::fs::read_to_string(root.join("outline.toml")).unwrap();
        assert!(outline_raw.contains("第一卷 风起"), "{outline_raw}");
        assert!(outline_raw.contains("第二卷 潮生"), "{outline_raw}");

        // 再读取：结果一致（幂等），卷结构仍完整
        let again = build_chapters_outline(&root).unwrap();
        assert_eq!(again.volumes.len(), 2);
        assert_eq!(again.chapters[1].volume_order, 2);
    }
}

#[cfg(test)]
mod knowledge_tests {
    use super::*;
    use story_studio_lib::mutations;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "knowledge-dto-test-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn build_knowledge_resolves_evidence_location() {
        let root = temp_root("evidence");
        story_project_format::init::init_project(&root, "断言测试").unwrap();
        let paths = story_project_format::ProjectPaths::new(&root);

        // 章节结构 + 片段 + 实体
        let cid = mutations::create_chapter(&paths, "第一章").unwrap();
        let sid = mutations::create_scene(&paths, &cid, "雨夜", None).unwrap();
        let fid = mutations::create_fragment(&paths, &sid, "他握紧了玉佩。").unwrap();
        let entity =
            mutations::create_entity(&paths, mutations::EntityKind::Character, "林风").unwrap();

        // 添加断言（带证据片段）
        let outcome =
            mutations::add_assertion(&paths, &entity, "holds", "i_0001", Some(&fid)).unwrap();
        assert!(!outcome.deduplicated);

        let k = build_knowledge(&root).unwrap();
        assert_eq!(k.assertions.len(), 1);
        let a = &k.assertions[0];
        assert_eq!(a.subject, entity);
        assert_eq!(a.predicate, "holds");
        assert_eq!(a.object, "i_0001");
        assert_eq!(a.status, "active"); // 空状态归一化为 active
        assert_eq!(a.extracted_by, "manual");
        assert_eq!(a.evidence.len(), 1);
        assert_eq!(a.evidence[0].fragment, fid);
        assert_eq!(a.evidence[0].label, "第一章 · 雨夜");
        assert_eq!(k.fragments.len(), 1);
        assert_eq!(k.fragments[0].id, fid);
        assert_eq!(k.fragments[0].label, "第一章 · 雨夜");

        // 状态流转反映到 DTO
        mutations::set_assertion_status(&paths, &a.id, "superseded").unwrap();
        let k2 = build_knowledge(&root).unwrap();
        assert_eq!(k2.assertions[0].status, "superseded");
    }

    #[test]
    fn build_knowledge_empty_project_is_empty() {
        let root = temp_root("empty");
        story_project_format::init::init_project(&root, "空项目").unwrap();

        let k = build_knowledge(&root).unwrap();
        assert!(k.assertions.is_empty());
        assert!(k.fragments.is_empty()); // 尚无片段
    }
}

/// ChapterDto 的卷归属与替换引擎同口径（chapters.toml volume_order，缺失 / 损坏 0），
/// 全书替换的范围下拉据此显示「所在卷」。
#[cfg(test)]
mod chapter_dto_tests {
    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "chapter-dto-test-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn chapter_dto_carries_volume_order_from_chapters_toml() {
        let root = temp_root("volumes");
        story_project_format::init::init_project(&root, "卷归属测试").unwrap();
        let paths = story_project_format::ProjectPaths::new(&root);
        let c1 = story_studio_lib::mutations::create_chapter(&paths, "第一章").unwrap();
        let c2 = story_studio_lib::mutations::create_chapter(&paths, "第二章").unwrap();
        std::fs::write(
            paths.chapters_toml(),
            format!(
                "[[chapters]]\nchapter_id = \"{c1}\"\ntitle = \"第一章\"\nvolume_order = 1\n\n\
                 [[chapters]]\nchapter_id = \"{c2}\"\ntitle = \"第二章\"\nvolume_order = 2\n"
            ),
        )
        .unwrap();

        let chapters = load_chapter_dtos(&root).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].id, c1);
        assert_eq!(chapters[0].volume_order, 1);
        assert_eq!(chapters[1].id, c2);
        assert_eq!(chapters[1].volume_order, 2);
    }

    #[test]
    fn chapter_dto_volume_order_defaults_to_zero_without_chapters_toml() {
        let root = temp_root("missing");
        story_project_format::init::init_project(&root, "无卷测试").unwrap();
        let paths = story_project_format::ProjectPaths::new(&root);
        story_studio_lib::mutations::create_chapter(&paths, "孤章").unwrap();

        let chapters = load_chapter_dtos(&root).unwrap();
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].volume_order, 0, "没有 chapters.toml 按未分卷");

        // 文件损坏同样按 0（镜像 load_volumes 的宽容语义）
        std::fs::write(paths.chapters_toml(), "[[chapters\n").unwrap();
        let chapters = load_chapter_dtos(&root).unwrap();
        assert_eq!(chapters[0].volume_order, 0, "chapters.toml 损坏按未分卷");
    }
}

/// 三态补丁的 JSON 侧语义：null（清空）与字段缺失（不改）必须可区分，
/// 否则前端清空 POV/情绪基调等操作会被静默丢弃。
/// （serde 默认 derive 下两者都塌缩成 None，因此需要 double_option。）
#[cfg(test)]
mod scene_patch_tests {
    use super::ScenePatchDto;

    #[test]
    fn tri_state_null_vs_missing_vs_value() {
        // 前端 SceneMetaPopover 始终携带全部字段，清空即发 null
        let p: ScenePatchDto =
            serde_json::from_str(r#"{"pov":null,"mood":null,"storyTime":null}"#).unwrap();
        assert_eq!(p.pov, Some(None), "JSON null = 清空");
        assert_eq!(p.mood, Some(None));
        assert_eq!(p.story_time, Some(None));

        let p: ScenePatchDto = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(p.pov, None, "字段缺失 = 不改");
        assert_eq!(p.story_time, None);

        let p: ScenePatchDto = serde_json::from_str(r#"{"pov":"ch_hero"}"#).unwrap();
        assert_eq!(p.pov, Some(Some("ch_hero".to_string())), "值 = 设置");
    }
}

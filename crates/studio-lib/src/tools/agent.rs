//! Agent 入口：工具注册表、会话存储、系统提示、会话化/非会话化运行入口。

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use story_ai_runtime::{
    current_chat, Agent, AgentConfig, AgentFactory, AgentStep, AgentTrace, AiProvider,
    DeltaCallback, SessionStore, StepCallback, Tool, ToolDef, ToolGroup, ToolRegistry,
};

use crate::error::StudioError;

// 引入所有子模块的 Tool 实现，供 create_tool_registry 注册。
use super::*;

// ============================================================================
// AskUserTool — 向用户提问，等待回答后继续
// ============================================================================

/// prompt_id 自增计数器（与时间戳拼接，保证同一会话内多次提问的唯一性）
static ASK_PROMPT_SEQ: AtomicU64 = AtomicU64::new(0);

/// 向用户提问的工具。
///
/// 工具自身无状态、不依赖项目文件，因此不需要 `ToolContext`。
/// 它在 `execute` 内通过 thread-local [`current_chat`] 取到当前 chat 上下文
/// （session_id、cancel_token、on_step），然后调用 [`SessionStore::request_input`]
/// 同步阻塞等待用户回答。回答（或超时/取消信息）作为 `ToolResult` 回传 LLM。
pub struct AskUserTool;

impl Tool for AskUserTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "ask_user".into(),
            description: "向用户提出一个问题并等待回答。用于关键创作方向决策、风格偏好、\
                重大剧情走向、用户意图不明确或风险操作前的澄清。\
                可在 options 中提供自拟选项（用户点选其一，也可忽略选项自行输入）。\
                切勿滥用：常规创作决策应自主完成。"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "question": {
                        "type": "string",
                        "description": "要问用户的问题。清晰、具体、一次只问一个核心问题。"
                    },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：你建议的候选答案。用户可任选其一，也可手动输入。无需选项时省略或留空数组。"
                    }
                },
                "required": ["question"]
            }),
        }
    }

    /// 等待用户回答期间阻塞，且依赖调用线程上的会话上下文——始终单独执行
    fn is_interactive(&self) -> bool {
        true
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let question = arguments
            .get("question")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "缺少参数: question".to_string())?;

        let options: Vec<String> = arguments
            .get("options")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        // 从 thread-local 取当前 chat 上下文
        let ctx = current_chat().ok_or_else(|| {
            "无法向用户提问：当前未在 Agent 会话上下文中执行（仅项目模式可用）".to_string()
        })?;

        // 生成唯一 prompt_id
        let seq = ASK_PROMPT_SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let prompt_id = format!("ask_{ts}_{seq}");

        let on_step = ctx
            .on_step
            .ok_or_else(|| "无法向用户提问：缺少 step 回调".to_string())?;

        let store = session_store();
        let session_id = ctx.session_id.clone();
        let result = store.request_input(
            &session_id,
            &prompt_id,
            &question,
            &options,
            &ctx.cancel_token,
            &on_step,
        );

        match result {
            Ok(answer) => {
                // 答案回传给 LLM
                Ok(format!("用户的回答：{answer}"))
            }
            Err(msg) => {
                // 取消/超时作为工具结果（非硬错误），让 LLM 知道用户没回答
                Ok(format!("（{msg}）"))
            }
        }
    }
}

// ============================================================================
// 工具并发闸门（读共享 / 写排他）
// ============================================================================

// 读 / 写分类的唯一真源是注册点：ToolRegistry::register（默认按会写处理）
// 与 ToolRegistry::register_readonly（不改动项目文档树）。此前这里维护一份
// 名字白名单，注册表新增或改了工具名时没有任何机制会发现，MCP 只读模式的
// 暴露表与工具闸门的读锁都会跟着失真。
//
// 判定口径是"是否改动项目文档树"，不是"是否有任何副作用"：
// - ai_check_* 会写 AI 台账（旁路日志，写入自身有原子性与回读校验），
//   但不碰稿件——仍算只读。否则一次整章审校要独占写锁数分钟，把所有读写
//   都堵住（代价仅是极端并发下可能丢一条台账记录）；
// - get_story_recap 会把现场生成的场景摘要写回 structure.toml，属于项目
//   SoT 的读-改-写，必须持写锁，因此不是只读；
// - ask_user 不改项目，但会阻塞等待用户回答，绝不能持写锁。

/// 带项目闸门的工具包装：查询类共享读锁，其余（默认）整体持写锁——
/// 扫描→分配→落盘因此原子，并发的 ID 分配竞态（多路 create_* 分到同一
/// ID 互相覆盖）与流水线乱序（改名跑在建档之前）都被闸住。
///
/// 闸门只覆盖工具执行本身；Agent 的 LLM 思考阶段不持锁，妙笔长对话
/// 不会把整个项目的写入口堵死。
///
/// 回执接力：execute 成功后把待送达的后台锚定结果 / 在途状态追加到
/// 回执尾部（见 `anchoring::AnchorDeliveryState`）。MCP 等请求-响应
/// 调用方没有服务端推送通道，这是超时转后台的锚定结果唯一的确定性
/// 送达路径——任何工具的下一次调用都会带回。
struct GatedTool {
    inner: Box<dyn Tool>,
    lock: crate::project_lock::ProjectLock,
    is_read: bool,
    anchor_delivery: Arc<std::sync::Mutex<crate::tools::anchoring::AnchorDeliveryState>>,
    receipt_notes: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Tool for GatedTool {
    fn definition(&self) -> ToolDef {
        self.inner.definition()
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let _read = if self.is_read {
            Some(self.lock.read())
        } else {
            None
        };
        let _write = if _read.is_none() {
            Some(self.lock.write())
        } else {
            None
        };
        let mut result = self.inner.execute(arguments);
        // 失败的回执不附送达段（保持错误聚焦；结果留到下一次成功调用）
        if let Ok(text) = &mut result {
            let note = crate::tools::anchoring::take_anchor_delivery_note(&self.anchor_delivery);
            if !note.is_empty() {
                text.push_str(&note);
            }
            for note in crate::tools::take_receipt_notes_from(&self.receipt_notes) {
                text.push_str(&note);
            }
        }
        result
    }
}

// ============================================================================
/// 构建完整工具注册表，并给每个工具套上项目闸门。
///
/// **每个工具必须在注册点声明读写分类**：改动项目文档树的用
/// [`ToolRegistry::register`]（默认），不碰稿件的用
/// [`ToolRegistry::register_readonly`]。这一处声明同时决定两件事——
/// 工具执行期间持读锁还是写锁，以及 MCP `--read-only` 模式是否暴露它。
/// 漏标的代价是"少一点并发"（默认按会写处理），不会反向出错。
pub fn create_tool_registry(dir: &Path, provider: Arc<dyn AiProvider>) -> ToolRegistry {
    create_tool_registry_with(dir, provider, true)
}

/// 桌面端妙笔 / CLI 交互 Agent 的工具注册表：长任务（理解锚定、
/// scene/chapter 级 AI 检测）同步执行、不转后台。
///
/// 同进程 Agent 直接消费工具结果，没有 MCP 那种 30~60 秒的客户端
/// 硬超时；转后台反而把结果拆到后续回执，平添一轮往返。MCP 路径
/// 继续用 [`create_tool_registry`]（转后台 + 回执接力）。
pub fn create_tool_registry_for_agent(dir: &Path, provider: Arc<dyn AiProvider>) -> ToolRegistry {
    create_tool_registry_with(dir, provider, false)
}

/// 注册辅助：按分组注册只读（不改动项目文档树）/ 写工具。
///
/// 读写分类与分组都只在注册点声明一次——执行闸门（读共享 / 写排他）、
/// MCP 只读模式的暴露表、Agent 的按需加载都从这里取。
type G = ToolGroup;

fn ro(registry: &mut ToolRegistry, groups: &[G], tool: impl Tool + 'static) {
    registry.register_readonly_with_groups(Box::new(tool), groups);
}

fn wr(registry: &mut ToolRegistry, groups: &[G], tool: impl Tool + 'static) {
    registry.register_with_groups(Box::new(tool), groups);
}

fn create_tool_registry_with(
    dir: &Path,
    provider: Arc<dyn AiProvider>,
    defer_long_tasks: bool,
) -> ToolRegistry {
    let mut ctx = ToolContext::with_provider(dir.to_path_buf(), provider);
    ctx.defer_long_tasks = defer_long_tasks;
    // GatedTool 回执接力与锚定 worker 共用同一送达队列（ctx 内 Arc）
    let anchor_delivery = ctx.anchor_delivery().clone();
    let receipt_notes = ctx.receipt_notes().clone();
    let mut registry = ToolRegistry::new();

    // 注册顺序即暴露顺序：常驻工具排最前，其后按分组归拢。
    // Agent 按分组加载时新工具只追加在尾部，已发送的定义前缀不挪位。
    let c = &mut registry;
    let ctx = &ctx;

    // —— core（常驻）：基础查询、用户交互、正文读取 ——
    ro(c, &[G::Core], AskUserTool);
    ro(c, &[G::Core], GetStructureTool::new(ctx.clone()));
    ro(c, &[G::Core], GetProjectStatsTool::new(ctx.clone()));
    ro(c, &[G::Core], SearchEntitiesTool::new(ctx.clone()));
    ro(c, &[G::Core], GetEntityDetailTool::new(ctx.clone()));
    ro(c, &[G::Core], SearchTextTool::new(ctx.clone()));
    ro(c, &[G::Core], ReadTextTool::new(ctx.clone()));
    ro(c, &[G::Core], CompileCheckTool::new(ctx.clone()));

    // —— writing：动笔准备、正文写作、续写 ——
    ro(c, &[G::Writing], PrepareWritingTool::new(ctx.clone()));
    ro(c, &[G::Writing], GetWritingGuideTool::new(ctx.clone()));
    // 会写回 structure.toml（现场生成的场景摘要落盘）——必须持写锁
    wr(c, &[G::Writing], GetStoryRecapTool::new(ctx.clone()));
    wr(c, &[G::Writing], WriteFragmentTextTool::new(ctx.clone()));
    wr(c, &[G::Writing], AppendFragmentTextTool::new(ctx.clone()));

    // —— editing：正文修改、改写 ——
    wr(c, &[G::Editing], EditFragmentTextTool::new(ctx.clone()));
    wr(c, &[G::Editing], RewriteFragmentTool::new(ctx.clone()));

    // —— structure：章节、场景、片段的结构管理 ——
    wr(c, &[G::Structure], CreateSceneTool::new(ctx.clone()));
    wr(c, &[G::Structure], CreateChapterTool::new(ctx.clone()));
    wr(c, &[G::Structure], UpdateChapterTool::new(ctx.clone()));
    wr(c, &[G::Structure], DeleteChapterTool::new(ctx.clone()));
    wr(c, &[G::Structure], UpdateSceneTool::new(ctx.clone()));
    // 兼容工具：合并前的批量保存摘要入口（不进列表，分组跟随 update_scene）
    c.register_legacy(
        Box::new(SaveSceneSummariesTool::new(ctx.clone())),
        false,
        "update_scene",
    );
    wr(c, &[G::Structure], DeleteSceneTool::new(ctx.clone()));
    wr(c, &[G::Structure], SplitContentTool::new(ctx.clone()));
    wr(c, &[G::Structure], MergeContentTool::new(ctx.clone()));
    wr(c, &[G::Structure], MoveFragmentTool::new(ctx.clone()));
    wr(c, &[G::Structure], DeleteFragmentTool::new(ctx.clone()));

    // —— entity：角色、地点、道具、组织 ——
    wr(c, &[G::Entity], CreateEntityTool::new(ctx.clone()));
    wr(c, &[G::Entity], UpdateEntityTool::new(ctx.clone()));
    wr(c, &[G::Entity], DeleteEntityTool::new(ctx.clone()));
    wr(c, &[G::Entity], MergeEntitiesTool::new(ctx.clone()));
    wr(c, &[G::Entity], RevealCharacterNameTool::new(ctx.clone()));
    // 档案一致性核对：既是实体核查也是交付前自检的一环
    ro(
        c,
        &[G::Entity, G::Check],
        ProfileCheckTool::new(ctx.clone()),
    );
    // 角色状态快照：断言 + 关系 + 出场
    ro(
        c,
        &[G::Entity, G::Knowledge],
        GetCharacterStateTool::new(ctx.clone()),
    );
    ro(c, &[G::Entity], FindMentionsTool::new(ctx.clone()));

    // —— knowledge：断言、关系、证据 ——
    wr(c, &[G::Knowledge], AddAssertionTool::new(ctx.clone()));
    wr(c, &[G::Knowledge], RetireAssertionTool::new(ctx.clone()));
    wr(c, &[G::Knowledge], RefreshEvidenceTool::new(ctx.clone()));
    wr(c, &[G::Knowledge], AddRelationTool::new(ctx.clone()));
    wr(c, &[G::Knowledge], RemoveRelationTool::new(ctx.clone()));
    wr(c, &[G::Knowledge], UpdateRelationTool::new(ctx.clone()));
    ro(c, &[G::Knowledge], GetRelationsTool::new(ctx.clone()));
    ro(c, &[G::Knowledge], QueryAssertionsTool::new(ctx.clone()));

    // —— thread：伏笔、线索、观察者认知 ——
    wr(c, &[G::Thread], CreateThreadTool::new(ctx.clone()));
    ro(c, &[G::Thread], GetThreadsTool::new(ctx.clone()));
    wr(c, &[G::Thread], UpdateThreadTool::new(ctx.clone()));
    wr(c, &[G::Thread], AdvanceThreadTool::new(ctx.clone()));
    wr(c, &[G::Thread], DeleteThreadTool::new(ctx.clone()));
    wr(c, &[G::Thread], SetThreadKnowledgeTool::new(ctx.clone()));

    // —— outline：故事大纲 ——
    ro(c, &[G::Outline], GetOutlineTool::new(ctx.clone()));
    wr(c, &[G::Outline], SetOutlineItemTool::new(ctx.clone()));
    wr(c, &[G::Outline], UpdateOutlineItemTool::new(ctx.clone()));
    wr(c, &[G::Outline], DeleteOutlineItemTool::new(ctx.clone()));

    // —— planning：章节脉络、节拍规划 ——
    wr(c, &[G::Planning], DesignChaptersTool::new(ctx.clone()));
    ro(c, &[G::Planning], GetChapterOutlineTool::new(ctx.clone()));
    wr(
        c,
        &[G::Planning],
        UpdateChapterOutlineTool::new(ctx.clone()),
    );
    wr(
        c,
        &[G::Planning],
        DeleteChapterOutlineTool::new(ctx.clone()),
    );
    wr(
        c,
        &[G::Planning],
        PopulateScenesFromBeatsTool::new(ctx.clone()),
    );

    // —— worldview：世界观、纪元历法 ——
    ro(c, &[G::Worldview], GetWorldviewTool::new(ctx.clone()));
    wr(c, &[G::Worldview], SetWorldviewItemTool::new(ctx.clone()));
    wr(c, &[G::Worldview], SetTimelineErasTool::new(ctx.clone()));
    wr(
        c,
        &[G::Worldview],
        UpdateWorldviewItemTool::new(ctx.clone()),
    );
    wr(
        c,
        &[G::Worldview],
        DeleteWorldviewItemTool::new(ctx.clone()),
    );
    // 全书故事时间线：按故事时间 / 阅读序查看场景排布与时间问题（只读）
    ro(c, &[G::Worldview], GetStoryTimelineTool::new(ctx.clone()));

    // —— anchor：实体锚定、未锚定指代处置 ——
    wr(c, &[G::Anchor], AnchorFragmentsTool::new(ctx.clone()));
    ro(c, &[G::Anchor], ListUnresolvedRefsTool::new(ctx.clone()));
    wr(c, &[G::Anchor], ResolveUnresolvedRefTool::new(ctx.clone()));
    wr(c, &[G::Anchor], SetFragmentAnchorTool::new(ctx.clone()));

    // —— check：AI 味、视角越权检测 ——
    ro(c, &[G::Check], AiCheckTool::new(ctx.clone()));

    // —— history：版本历史、恢复 ——
    ro(c, &[G::History], ListFragmentVersionsTool::new(ctx.clone()));
    wr(
        c,
        &[G::History],
        RestoreFragmentVersionTool::new(ctx.clone()),
    );

    // —— maintenance：项目修复、数据维护 ——
    wr(c, &[G::Maintenance], RepairProjectTool::new(ctx.clone()));

    register_legacy_aliases(&mut registry);
    set_preload_keywords(&mut registry);

    // 全部工具套项目闸门：桌面端妙笔、MCP（stdio / 内嵌 HTTP）、CLI
    // 的每一次工具调用都经同一把 ProjectLock（进程内 RwLock + 跨进程
    // 文件锁）排队。读写分类由注册点声明、经 map_tools 透传给闸门——
    // 闸门不再自己去翻白名单，分类不可能与注册表脱节
    let lock = crate::project_lock::ProjectLock::for_root(dir);
    registry.map_tools(move |t, is_read| {
        Box::new(GatedTool {
            inner: t,
            lock: lock.clone(),
            is_read,
            anchor_delivery: anchor_delivery.clone(),
            receipt_notes: receipt_notes.clone(),
        })
    })
}

/// 给旧参数补一个字段（别名参数映射用）
fn with_arg(args: &serde_json::Value, key: &str, value: &str) -> serde_json::Value {
    let mut mapped = args.clone();
    mapped[key] = serde_json::Value::String(value.to_string());
    mapped
}

/// 旧工具名的兼容别名。
///
/// 工具合并后旧入口按名调用照常执行：MCP 老客户端、用户自定义系统提示词
/// （`prompts/agent_project.md`）里写死的旧名都靠它继续工作。别名不进任何
/// 工具列表（不给模型制造选择歧义），读写分类跟随目标工具——写工具的旧名
/// 在 MCP 只读模式下同样被拒。
///
/// 这里登记的都是「参数换个形状、语义完全相同」的别名。语义与合并后工具
/// 不同的旧入口（`save_scene_summaries`：字段白名单 + 非空校验）不能映射，
/// 以兼容工具的形式保留独立执行体（[`ToolRegistry::register_legacy`]）。
fn register_legacy_aliases(registry: &mut ToolRegistry) {
    // read_fragment_text / read_scene_full_text → read_text(scope, id)
    registry.register_alias_mapped(
        "read_fragment_text",
        "read_text",
        |a| serde_json::json!({ "scope": "fragment", "id": a["fragment_id"] }),
    );
    registry.register_alias_mapped(
        "read_scene_full_text",
        "read_text",
        |a| serde_json::json!({ "scope": "scene", "id": a["scene_id"] }),
    );
    // get_thread_detail → get_threads(thread_id)
    registry.register_alias("get_thread_detail", "get_threads");
    // remove_fragment_anchor → set_fragment_anchor(op=remove)
    registry.register_alias_mapped("remove_fragment_anchor", "set_fragment_anchor", |a| {
        with_arg(a, "op", "remove")
    });
    // get_scene_context → prepare_writing(mode=brief)
    registry.register_alias_mapped("get_scene_context", "prepare_writing", |a| {
        with_arg(a, "mode", "brief")
    });
    // split_scene / split_fragment → split_content(scope, id, at)
    registry.register_alias_mapped("split_scene", "split_content", |a| {
        serde_json::json!({
            "scope": "scene",
            "id": a["scene_id"],
            "at": a["at_fragment_id"],
            "new_title": a["new_title"],
        })
    });
    registry.register_alias_mapped(
        "split_fragment",
        "split_content",
        |a| serde_json::json!({ "scope": "fragment", "id": a["fragment_id"], "at": a["split_at"] }),
    );
    // merge_scenes / merge_fragments → merge_content(scope, ...)
    registry.register_alias_mapped("merge_scenes", "merge_content", |a| {
        with_arg(a, "scope", "scene")
    });
    registry.register_alias_mapped("merge_fragments", "merge_content", |a| {
        with_arg(a, "scope", "fragment")
    });
    // ai_check_pov → ai_check(type=pov, scope=scene)
    registry.register_alias_mapped(
        "ai_check_pov",
        "ai_check",
        |a| serde_json::json!({ "type": "pov", "scope": "scene", "id": a["scene_id"] }),
    );
    // save_scene_summaries 不走参数映射：旧入口的校验口径（只写摘要、拒绝空摘要）
    // 映射表达不了，保留独立执行体，见 create_tool_registry_with 里的 register_legacy
}

/// 关键词预加载规则用的词表
const WRITE_WORDS: &[&str] = &[
    "续写",
    "接着写",
    "继续写",
    "往下写",
    "写一章",
    "写下一章",
    "写这章",
    "写第",
    "写正文",
    "写一段",
    "写一幕",
    "写个场景",
    "动笔",
    "开写",
    "新章节",
    "下一章",
    "扩写",
    "写作",
    "回顾",
];
const EDIT_WORDS: &[&str] = &[
    "润色",
    "改写",
    "修改正文",
    "改正文",
    "重写",
    "精简",
    "删减",
    "改稿",
    "修文",
    "改这段",
    "改一下",
    "换个写法",
];
const CHECK_WORDS: &[&str] = &[
    "检测",
    "自查",
    "ai味",
    "ai 味",
    "审校",
    "校对",
    "越权",
    "一致性",
    "矛盾",
];
const ANCHOR_WORDS: &[&str] = &["锚定", "指代", "占位", "匿名"];
const ENTITY_WORDS: &[&str] = &[
    "角色", "人物", "地点", "道具", "组织", "势力", "建档", "档案", "实体", "宗门", "门派", "设定",
];
const KNOWLEDGE_WORDS: &[&str] = &["断言", "关系", "事实", "证据"];
const THREAD_WORDS: &[&str] = &[
    "线索",
    "伏笔",
    "埋线",
    "填坑",
    "回收",
    "悬念",
    "知情",
    "认知",
    "信息流",
    "暗线",
];
const OUTLINE_WORDS: &[&str] = &[
    "大纲",
    "故事线",
    "弧线",
    "分卷",
    "卷结构",
    "梗概",
    "主线",
    "前提",
];
const PLANNING_WORDS: &[&str] = &[
    "脉络",
    "规划",
    "节拍",
    "章纲",
    "安排章节",
    "设计章节",
    "后续章节",
    "接下来的章",
];
const WORLDVIEW_WORDS: &[&str] = &[
    "世界观",
    "体系",
    "纪元",
    "历法",
    "背景设定",
    "世界设定",
    "设定集",
    "时间线",
];
const HISTORY_WORDS: &[&str] = &["版本", "历史", "回滚", "恢复", "撤销", "还原"];
const STRUCTURE_WORDS: &[&str] = &[
    "章节结构",
    "新建章节",
    "创建章节",
    "增加章节",
    "添加章节",
    "删除章节",
    "删掉第",
    "拆分",
    "合并",
    "新建场景",
    "创建场景",
    "添加场景",
    "删除场景",
    "调整场景",
    "重排",
    "调整顺序",
    "章节顺序",
];
const MAINTENANCE_WORDS: &[&str] = &["修复", "数据一致", "迁移", "清理数据"];

/// 关键词预加载规则：用户任务命中即随首条消息把对应分组一并带齐，省掉
/// 「先 load_tools 再干活」的一轮往返。
///
/// 本地子串匹配（不区分大小写），不额外调模型；只决定预加载、不限制后续
/// 能力（Agent 仍可随时 load_tools）。宁可多载不可漏载——多带一组的代价是
/// 几百字定义，漏载的代价是一整轮往返。写作与润色天然连带锚定和自检。
fn set_preload_keywords(registry: &mut ToolRegistry) {
    let [write, edit, mut check, mut anchor]: [Vec<&str>; 4] = [
        WRITE_WORDS.to_vec(),
        EDIT_WORDS.to_vec(),
        CHECK_WORDS.to_vec(),
        ANCHOR_WORDS.to_vec(),
    ];
    check.extend(edit.iter().copied());
    check.extend(write.iter().copied());
    anchor.extend(write.iter().copied());
    let rules: Vec<(G, Vec<&str>)> = vec![
        (G::Writing, write),
        (G::Editing, edit),
        (G::Check, check),
        (G::Anchor, anchor),
        (G::Entity, ENTITY_WORDS.to_vec()),
        (G::Knowledge, KNOWLEDGE_WORDS.to_vec()),
        (G::Thread, THREAD_WORDS.to_vec()),
        (G::Outline, [OUTLINE_WORDS, PLANNING_WORDS].concat()),
        (G::Planning, PLANNING_WORDS.to_vec()),
        (G::Worldview, WORLDVIEW_WORDS.to_vec()),
        (G::History, HISTORY_WORDS.to_vec()),
        (G::Structure, STRUCTURE_WORDS.to_vec()),
        (G::Maintenance, MAINTENANCE_WORDS.to_vec()),
    ];
    for (group, words) in rules {
        registry.set_group_keywords(group, &words);
    }
}

/// 签名专用占位 provider：[`unbound_tool_registry`] 只取工具定义不执行，
/// 该 provider 永不应被调用。
#[derive(Debug)]
struct DefinitionOnlyProvider;

impl AiProvider for DefinitionOnlyProvider {
    fn id(&self) -> &str {
        "definition-only"
    }

    fn generate(
        &self,
        _request: &story_ai_runtime::provider::GenerateRequest,
    ) -> Result<story_ai_runtime::provider::GenerateResponse, story_ai_runtime::provider::AiError>
    {
        Err(story_ai_runtime::provider::AiError::Unavailable(
            "unbound_tool_registry 只取工具定义，不会调用 provider".into(),
        ))
    }
}

/// 构建不绑定具体项目的"签名用"工具注册表。
///
/// 工具名、参数 schema 与读写分类都不随项目变化；需要 tools/list 描述符
/// 却没有项目可绑的场景（如 MCP 工作区模式启动时尚未绑定项目）用它。
/// 实现上在临时空项目上走一次 [`create_tool_registry`]：保证工具清单、
/// 分类与真实注册点永远同源，不会另养一份名单失真。注册表构造是纯
/// 内存操作（仅 ProjectLock 预备锁目录），不解析项目、不产生 LLM 调用；
/// 通过它 execute 没有意义（项目目录随临时目录一起销毁）。
pub fn unbound_tool_registry() -> Result<ToolRegistry, StudioError> {
    let tmp = tempfile::tempdir().map_err(|e| StudioError::Io(format!("创建临时目录失败：{e}")))?;
    story_project_format::init::init_project(tmp.path(), "definitions")
        .map_err(|e| StudioError::Io(format!("初始化临时项目失败：{e}")))?;
    Ok(create_tool_registry(
        tmp.path(),
        Arc::new(DefinitionOnlyProvider),
    ))
}

// ============================================================================
// SessionStore — 进程级会话存储（跨调用保持 Agent 状态）
// ============================================================================

/// 全局 SessionStore 实例（进程级，线程安全）
static SESSION_STORE: OnceLock<SessionStore> = OnceLock::new();

/// 获取全局 SessionStore
pub fn session_store() -> &'static SessionStore {
    SESSION_STORE.get_or_init(SessionStore::new)
}

/// Agent 工厂（项目模式）— 创建带项目工具的 Agent
fn project_agent_factory(dir: PathBuf, provider: Arc<dyn AiProvider>) -> AgentFactory {
    let tools = Arc::new(create_tool_registry_for_agent(&dir, provider.clone()));
    Box::new(move || {
        Agent::new(
            // 每轮重建都重新解析项目覆盖，改提示词对下一轮对话生效
            crate::prompt_custom::resolve(
                &crate::prompt_custom::AGENT_PROJECT,
                Some(dir.as_path()),
            ),
            default_agent_config(),
            provider.clone(),
            tools.clone(),
        )
    })
}

/// Agent 工厂（全局模式）— 创建无工具的 Agent
fn global_agent_factory(provider: Arc<dyn AiProvider>) -> AgentFactory {
    let tools = Arc::new(ToolRegistry::new());
    Box::new(move || {
        Agent::new(
            crate::prompts::AGENT_GLOBAL,
            global_agent_config(),
            provider.clone(),
            tools.clone(),
        )
    })
}

/// 妙笔每轮对话默认工具调用轮数上限（连续请求次数）
const DEFAULT_MAX_TOOL_TURNS: usize = 40;
/// 用户可调的硬边界：通读全书、批量改稿等长任务可调高，
/// 但过高意味着 token 消耗失控与纠偏困难
const MAX_TOOL_TURNS_LIMIT: u32 = 200;

/// 解析配置中的工具轮数上限：None → 默认 40；有值则 clamp 到 1–200。
fn resolve_max_tool_turns(configured: Option<u32>) -> usize {
    configured
        .map(|n| n.clamp(1, MAX_TOOL_TURNS_LIMIT) as usize)
        .unwrap_or(DEFAULT_MAX_TOOL_TURNS)
}

fn default_agent_config() -> AgentConfig {
    let max_tool_turns = resolve_max_tool_turns(
        crate::ai::read_global_ai_config()
            .ok()
            .and_then(|c| c.agent_max_tool_turns),
    );
    AgentConfig {
        model: String::new(),
        temperature: 0.7,
        // 思考型模型（GLM-5.2 / Claude with thinking）的 reasoning token
        // 计入 max_tokens，平均消耗 30k+。8192 连思考都装不下会导致空输出截断。
        // 65536 是 GLM-5.2 官方示例值，覆盖绝大多数思考场景。
        max_tokens: 65536,
        max_tool_turns,
        max_context_tokens: profile_context_budget(),
        ..AgentConfig::default()
    }
}

fn global_agent_config() -> AgentConfig {
    AgentConfig {
        model: String::new(),
        temperature: 0.7,
        max_tokens: 65536,
        max_tool_turns: 1,
        max_context_tokens: profile_context_budget(),
        ..AgentConfig::default()
    }
}

/// 按妙笔档案声明的「长上下文」调整上下文预算（压缩阈值 = 预算 × 0.7）：
/// - Some(true)：模型支持 100 万 token → 90 万，用满大窗口、减少过早压缩；
/// - Some(false)：明确不支持 → 12 万（128K 窗口模型的保守值，避免超出窗口报错）；
/// - None：未声明 → 同样按 12 万保守处理。多数模型窗口是 128K，未声明时
///   按大窗口（50 万）赌一把会在请求超窗时直接报错；大窗口模型请在档案里
///   勾选「长上下文」获得 90 万预算。
fn profile_context_budget() -> usize {
    const DEFAULT_BUDGET: usize = 120_000;
    let Ok(config) = crate::ai::read_global_ai_config() else {
        return DEFAULT_BUDGET;
    };
    match config
        .profile_for_purpose(crate::ai::purpose::AGENT)
        .and_then(|p| p.long_context)
    {
        Some(true) => 900_000,
        Some(false) | None => DEFAULT_BUDGET,
    }
}

// ============================================================================
// 会话化 Agent 入口（推荐）— 跨调用保持记忆
// ============================================================================

/// 会话化 Agent 对话（项目模式，流式）
///
/// 按 session_id 复用 Agent 实例，保持跨调用的对话历史与记忆。
/// 通过 `on_step` 回调实时推送每个步骤（含工具调用、推理等）。
pub fn agent_chat_streaming(
    dir: &Path,
    session_id: &str,
    provider: Arc<dyn AiProvider>,
    user_input: &str,
    on_step: StepCallback,
) -> Result<AgentTrace, StudioError> {
    let provider_id = provider.id().to_string();
    let provider_model = provider.model().to_string();
    let started = std::time::Instant::now();
    let store = session_store();
    let factory = project_agent_factory(dir.to_path_buf(), provider);
    let on_delta = on_step_to_delta(on_step.clone());
    let result = store
        .chat(
            session_id,
            factory,
            user_input,
            Some(on_step),
            Some(on_delta),
        )
        .map_err(|e| StudioError::Ai(e.to_string()));
    // AI 账本（best-effort，不影响对话结果）
    match &result {
        Ok(trace) => crate::ai_ledger::record(
            dir,
            "妙笔对话",
            &provider_id,
            &provider_model,
            trace.total_tokens as u64,
            started.elapsed().as_millis() as u64,
            true,
            None,
        ),
        Err(e) => crate::ai_ledger::record(
            dir,
            "妙笔对话",
            &provider_id,
            &provider_model,
            0,
            started.elapsed().as_millis() as u64,
            false,
            Some(&e.to_string()),
        ),
    }
    result
}

/// 会话化 Agent 对话（全局模式，流式）
///
/// 无项目上下文，纯对话模式，按 session_id 保持记忆。
pub fn agent_chat_global_streaming(
    session_id: &str,
    provider: Arc<dyn AiProvider>,
    user_input: &str,
    on_step: StepCallback,
) -> Result<AgentTrace, StudioError> {
    let factory = global_agent_factory(provider);
    let on_delta = on_step_to_delta(on_step.clone());
    session_store()
        .chat(
            session_id,
            factory,
            user_input,
            Some(on_step),
            Some(on_delta),
        )
        .map_err(|e| StudioError::Ai(e.to_string()))
}

/// 取消指定会话的当前 Agent 运行
pub fn cancel_agent(session_id: &str) -> bool {
    session_store().cancel(session_id)
}

/// 提交用户对当前提问的回答（唤醒阻塞的 ask_user 工具）
///
/// 返回 `true` 表示存在待回答的提问并已提交；`false` 表示当前无待回答的提问
/// （可能已超时、已取消或已回答）。
pub fn respond_agent(session_id: &str, answer: &str) -> bool {
    session_store().respond(session_id, answer.to_string())
}

/// 列出所有活跃会话 ID
pub fn list_sessions() -> Vec<String> {
    session_store().list_session_ids()
}

/// 删除指定会话（清理记忆）
pub fn drop_session(session_id: &str) {
    session_store().drop_session(session_id);
}

/// 将 step 回调适配为 delta 回调（AiText 增量透传）
fn on_step_to_delta(on_step: StepCallback) -> DeltaCallback {
    Arc::new(move |delta: String| {
        on_step(AgentStep::AiText { content: delta });
    })
}

// ============================================================================
// 向后兼容入口（非会话化，单次调用）
// ============================================================================

/// 运行 Agent（非流式，无会话记忆）
///
/// 向后兼容入口。推荐使用 `agent_chat_streaming` 以获得会话记忆。
pub fn run_agent(
    dir: &Path,
    provider: Arc<dyn AiProvider>,
    user_input: &str,
) -> Result<AgentTrace, StudioError> {
    let tools = Arc::new(create_tool_registry_for_agent(dir, provider.clone()));
    let config = default_agent_config();
    let mut agent = Agent::new(crate::prompts::AGENT_PROJECT, config, provider, tools);
    agent
        .chat(user_input, None, None)
        .map_err(|e| StudioError::Ai(e.to_string()))
}

/// 运行 Agent（流式，无会话记忆）
///
/// 向后兼容入口。推荐使用 `agent_chat_streaming` 以获得会话记忆。
pub fn run_agent_streaming(
    dir: &Path,
    provider: Arc<dyn AiProvider>,
    user_input: &str,
    on_step: &(dyn Fn(AgentStep) + Send + Sync),
) -> Result<AgentTrace, StudioError> {
    let tools = Arc::new(create_tool_registry_for_agent(dir, provider.clone()));
    let config = default_agent_config();
    let mut agent = Agent::new(crate::prompts::AGENT_PROJECT, config, provider, tools);

    let trace = agent
        .chat(user_input, None, None)
        .map_err(|e| StudioError::Ai(e.to_string()))?;

    // 发送完整步骤记录（含工具调用等）
    for step in &trace.steps {
        on_step(step.clone());
    }
    Ok(trace)
}

// ============================================================================
// 全局 Agent（无项目上下文）— 向后兼容入口
// ============================================================================

/// 运行全局 Agent（无项目，无工具，非流式）
pub fn run_agent_global(
    provider: Arc<dyn AiProvider>,
    user_input: &str,
) -> Result<AgentTrace, StudioError> {
    let tools = Arc::new(ToolRegistry::new());
    let config = global_agent_config();
    let mut agent = Agent::new(crate::prompts::AGENT_GLOBAL, config, provider, tools);
    agent
        .chat(user_input, None, None)
        .map_err(|e| StudioError::Ai(e.to_string()))
}

/// 运行全局 Agent（无项目，流式）
pub fn run_agent_global_streaming(
    provider: Arc<dyn AiProvider>,
    user_input: &str,
    on_step: &(dyn Fn(AgentStep) + Send + Sync),
) -> Result<AgentTrace, StudioError> {
    let tools = Arc::new(ToolRegistry::new());
    let config = global_agent_config();
    let mut agent = Agent::new(crate::prompts::AGENT_GLOBAL, config, provider, tools);

    let trace = agent
        .chat(user_input, None, None)
        .map_err(|e| StudioError::Ai(e.to_string()))?;
    for step in &trace.steps {
        on_step(step.clone());
    }
    Ok(trace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_max_tool_turns_defaults_and_clamps() {
        assert_eq!(resolve_max_tool_turns(None), 40, "未配置用默认值");
        assert_eq!(resolve_max_tool_turns(Some(80)), 80, "范围内原样生效");
        assert_eq!(resolve_max_tool_turns(Some(1)), 1, "下边界");
        assert_eq!(resolve_max_tool_turns(Some(200)), 200, "上边界");
        assert_eq!(resolve_max_tool_turns(Some(0)), 1, "0 拉回下边界");
        assert_eq!(resolve_max_tool_turns(Some(9999)), 200, "超上限拉回 200");
    }

    /// 回执接力：GatedTool 把待送达的后台锚定结果追加到成功回执尾部，
    /// 一次送达即清空；失败回执不带走结果，留到下一次成功调用
    #[test]
    fn gated_tool_relays_anchor_delivery_note() {
        struct EchoTool;
        impl story_ai_runtime::Tool for EchoTool {
            fn definition(&self) -> story_ai_runtime::ToolDef {
                story_ai_runtime::ToolDef {
                    name: "echo".into(),
                    description: "测试桩".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
                Ok("echo-ok".to_string())
            }
        }
        struct FailTool;
        impl story_ai_runtime::Tool for FailTool {
            fn definition(&self) -> story_ai_runtime::ToolDef {
                story_ai_runtime::ToolDef {
                    name: "fail".into(),
                    description: "测试桩".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
                Err("工具失败".to_string())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        story_project_format::init::init_project(tmp.path(), "relay-test").unwrap();
        let ctx = ToolContext::new(tmp.path().to_path_buf());

        // 塞一条待送达的后台锚定结果
        crate::tools::anchoring::finish_deferred_anchor(
            ctx.anchor_delivery(),
            "f_0001",
            &Ok(crate::tools::anchoring::AnchorOutcome {
                anchored: vec![(
                    "c_0001".to_string(),
                    "referenced".to_string(),
                    "他".to_string(),
                )],
                unresolved: vec![("灰袍女人".to_string(), "疑似新角色".to_string())],
            }),
        );

        let make_gated = |inner: Box<dyn story_ai_runtime::Tool>| GatedTool {
            inner,
            lock: crate::project_lock::ProjectLock::for_root(tmp.path()),
            is_read: true,
            anchor_delivery: ctx.anchor_delivery().clone(),
            receipt_notes: ctx.receipt_notes().clone(),
        };

        // 成功回执：尾部追加送达段（结果 + 处置引导）
        let out = make_gated(Box::new(EchoTool))
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(out.contains("echo-ok"), "{out}");
        assert!(out.contains("后台锚定完成"), "{out}");
        assert!(out.contains("f_0001"), "{out}");
        assert!(out.contains("c_0001"), "{out}");
        assert!(out.contains("处置："), "{out}");

        // 一次送达即清空
        let out2 = make_gated(Box::new(EchoTool))
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(!out2.contains("后台锚定完成"), "{out2}");

        // 失败回执不带走待送达结果（空结果不入队，此处给非空结果）
        crate::tools::anchoring::finish_deferred_anchor(
            ctx.anchor_delivery(),
            "f_0002",
            &Ok(crate::tools::anchoring::AnchorOutcome {
                anchored: vec![(
                    "c_0002".to_string(),
                    "appears".to_string(),
                    "那人".to_string(),
                )],
                unresolved: Vec::new(),
            }),
        );
        let err = make_gated(Box::new(FailTool))
            .execute(&serde_json::json!({}))
            .unwrap_err();
        assert_eq!(err, "工具失败");

        // 结果留到下一次成功调用送达
        let out3 = make_gated(Box::new(EchoTool))
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(out3.contains("f_0002"), "{out3}");
    }

    /// 回执接力（通用队列）：后台任务（如超时转后台的 AI 检测）的待送达
    /// 回执同样随成功回执送达、一次取空；失败回执不带走
    #[test]
    fn gated_tool_relays_receipt_notes() {
        struct EchoTool;
        impl story_ai_runtime::Tool for EchoTool {
            fn definition(&self) -> story_ai_runtime::ToolDef {
                story_ai_runtime::ToolDef {
                    name: "echo".into(),
                    description: "测试桩".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
                Ok("echo-ok".to_string())
            }
        }
        struct FailTool;
        impl story_ai_runtime::Tool for FailTool {
            fn definition(&self) -> story_ai_runtime::ToolDef {
                story_ai_runtime::ToolDef {
                    name: "fail".into(),
                    description: "测试桩".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
                Err("工具失败".to_string())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        story_project_format::init::init_project(tmp.path(), "relay-note-test").unwrap();
        let ctx = ToolContext::new(tmp.path().to_path_buf());

        let make_gated = |inner: Box<dyn story_ai_runtime::Tool>| GatedTool {
            inner,
            lock: crate::project_lock::ProjectLock::for_root(tmp.path()),
            is_read: true,
            anchor_delivery: ctx.anchor_delivery().clone(),
            receipt_notes: ctx.receipt_notes().clone(),
        };

        ctx.push_receipt_note(
            "\n📬 后台 AI 检测完成（此前超时转后台的检测，结果送达）：报告内容".to_string(),
        );

        // 成功回执：尾部追加送达段，一次送达即清空
        let out = make_gated(Box::new(EchoTool))
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(out.contains("echo-ok"), "{out}");
        assert!(out.contains("后台 AI 检测完成"), "{out}");
        let out2 = make_gated(Box::new(EchoTool))
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(!out2.contains("后台 AI 检测完成"), "{out2}");

        // 失败回执不带走待送达回执，留到下一次成功调用
        ctx.push_receipt_note("\n📬 后台任务结果".to_string());
        let err = make_gated(Box::new(FailTool))
            .execute(&serde_json::json!({}))
            .unwrap_err();
        assert_eq!(err, "工具失败");
        let out3 = make_gated(Box::new(EchoTool))
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(out3.contains("后台任务结果"), "{out3}");
    }
}

#[cfg(test)]
mod registry_contract {
    use std::collections::HashSet;

    use story_ai_runtime::provider::{GenerateRequest, GenerateResponse};
    use story_ai_runtime::{
        load_tools_definition, AiProvider, ToolDef, ToolGroup, ToolRegistry, LOAD_TOOLS_TOOL_NAME,
    };

    #[derive(Debug)]
    struct NullProvider;
    impl AiProvider for NullProvider {
        fn id(&self) -> &str {
            "null"
        }
        fn generate(
            &self,
            _req: &GenerateRequest,
        ) -> Result<GenerateResponse, story_ai_runtime::AiError> {
            Err(story_ai_runtime::AiError::Unavailable("null".into()))
        }
    }

    fn test_registry() -> ToolRegistry {
        super::unbound_tool_registry().unwrap()
    }

    fn tool_names(defs: Vec<ToolDef>) -> Vec<String> {
        defs.into_iter().map(|d| d.name).collect()
    }

    fn has(names: &[String], name: &str) -> bool {
        names.iter().any(|n| n == name)
    }

    fn chars_of(defs: &[ToolDef]) -> usize {
        serde_json::to_string(defs).unwrap().chars().count()
    }

    /// 用户输入命中预加载分组后，Agent 实际暴露给模型的工具定义
    fn exposure(registry: &ToolRegistry, input: &str) -> Vec<ToolDef> {
        let mut groups = vec![ToolGroup::Core];
        groups.extend(registry.preload_groups_for(input));
        registry.definitions_for(&groups)
    }

    /// 普通任务下模型实际看到的工具定义：预加载的分组工具 + Agent 原生的
    /// load_tools（注册表没有按需分组时 Agent 不挂它）
    fn exposed_with_load_tools(registry: &ToolRegistry, input: &str) -> Vec<ToolDef> {
        let mut defs = exposure(registry, input);
        if registry.has_lazy_groups() {
            defs.insert(0, load_tools_definition(registry));
        }
        defs
    }

    /// 预算守卫（全量）：正式工具数 ≤ 70，定义体积 ≤ 44,000 字符。
    ///
    /// 2026-12 工具集优化（77 → 69）后钉住：近重复入口会让模型在相似工具间
    /// 产生选择歧义；全量定义只在复杂任务（load_tools all）时随请求发送，
    /// 体积直接吃上下文。预算不是硬上限——确有充分理由时可上调，但必须是
    /// 有意识的决策，不允许工具集无感膨胀。兼容别名不计入正式工具数量。
    /// 42,000 → 44,000（69 → 70 个工具）：新增 get_story_timeline——时间线
    /// 契约要求 order/筛选/分页共 12 个可选参数，注册在 Worldview 按需分组，
    /// 不给常驻请求增加体积。
    #[test]
    fn registry_stays_within_tool_budget() {
        let registry = test_registry();
        let defs = registry.definitions();
        let chars = chars_of(&defs);
        assert!(
            defs.len() <= 70,
            "工具数 {} 超过预算 70：新增前先考虑并入现有入口（kind/scope/op 参数化）",
            defs.len()
        );
        assert!(
            chars <= 44_000,
            "工具定义体积 {} 字符超过预算 44000：精简描述或合并工具",
            chars
        );
    }

    /// 预算守卫（常驻）：常驻工具 ≤ 12 个（另加 Agent 原生的 load_tools），
    /// 且恰好是约定的基础集合。常驻集合是产品契约，调整须同步
    /// agent_project.md 的「工具分组」一节。
    #[test]
    fn resident_tools_within_budget() {
        let registry = test_registry();
        let resident = tool_names(registry.definitions_for(&[ToolGroup::Core]));
        assert!(
            resident.len() < 12,
            "常驻工具 {} 个（含 load_tools）超过预算 12：{resident:?}",
            resident.len() + 1
        );
        assert_eq!(
            resident,
            vec![
                "ask_user",
                "get_structure",
                "get_project_stats",
                "search_entities",
                "get_entity_detail",
                "search_text",
                "read_text",
                "compile_check",
            ]
        );
        // 常驻集合里不该有会改动项目的工具：每轮都带着它们只会诱导误调用
        for name in &resident {
            assert!(registry.is_read_only(name), "常驻工具 {name} 不应改动项目");
        }
    }

    /// 预算守卫（普通任务）：关键词预加载后暴露的工具 ≤ 25 个、
    /// 定义 ≤ 16,000 字符。
    #[test]
    fn typical_tasks_expose_few_tools() {
        let registry = test_registry();
        for input in [
            "帮我写下一章",
            "把第三章润色一下",
            "创建一个新角色",
            "设计大纲",
            "规划后续章节",
            "整理伏笔",
            "检查人物关系",
            "修改世界观",
            "恢复历史版本",
            "随便聊聊",
        ] {
            let defs = exposed_with_load_tools(&registry, input);
            let names = tool_names(defs.clone());
            assert!(
                defs.len() <= 25,
                "「{input}」暴露 {} 个工具（含 load_tools）超过预算 25：{names:?}",
                defs.len()
            );
            let chars = chars_of(&defs);
            assert!(
                chars <= 16_000,
                "「{input}」工具定义 {chars} 字符（含 load_tools）超过预算 16000：{names:?}"
            );
        }
    }

    /// 关键词预加载覆盖协作铁律里的常见意图：命中即带齐分组，且不同任务
    /// 之间互不串扰。
    #[test]
    fn preload_keywords_cover_common_intents() {
        let registry = test_registry();
        let groups = |input: &str| {
            let mut g = registry.preload_groups_for(input);
            g.sort();
            g
        };
        assert_eq!(
            groups("帮我写下一章"),
            vec![ToolGroup::Writing, ToolGroup::Anchor, ToolGroup::Check]
        );
        assert_eq!(
            groups("这一段润色一下"),
            vec![ToolGroup::Editing, ToolGroup::Check]
        );
        assert_eq!(groups("创建一个新角色"), vec![ToolGroup::Entity]);
        assert_eq!(groups("设计大纲"), vec![ToolGroup::Outline]);
        assert_eq!(
            groups("规划后续章节"),
            vec![ToolGroup::Outline, ToolGroup::Planning]
        );
        assert_eq!(groups("整理伏笔"), vec![ToolGroup::Thread]);
        assert_eq!(
            groups("检查人物关系"),
            vec![ToolGroup::Entity, ToolGroup::Knowledge]
        );
        assert_eq!(groups("整章交付前检查一下 AI 味"), vec![ToolGroup::Check]);
        assert_eq!(groups("修改世界观"), vec![ToolGroup::Worldview]);
        assert_eq!(groups("恢复历史版本"), vec![ToolGroup::History]);
        // 纯聊天 / 追问不预加载任何分组
        assert!(groups("今天天气不错").is_empty());
        assert!(groups("继续").is_empty());
    }

    /// 工具分组不会让关键写作流程缺工具：写作任务的预加载覆盖
    /// 「动笔 → 写入 → 处置未锚定指代 → 自检」闭环；全部分组加载后没有
    /// 落在分组之外的孤儿工具。
    #[test]
    fn writing_flow_keeps_its_tools_under_grouping() {
        let registry = test_registry();
        let names = tool_names(exposure(&registry, "帮我写下一章"));
        for required in [
            "prepare_writing",
            "write_fragment_text",
            "append_fragment_text",
            "read_text",
            "search_entities",
            "get_entity_detail",
            "resolve_unresolved_ref",
            "list_unresolved_refs",
            "ai_check",
            "profile_check",
            "compile_check",
        ] {
            assert!(
                has(&names, required),
                "写作流程缺少 {required}，实际暴露：{names:?}"
            );
        }

        let everything = tool_names(registry.definitions_for(ToolGroup::ALL));
        assert_eq!(everything.len(), registry.len(), "存在不属于任何分组的工具");
    }

    /// 工具名无重复；别名不与工具名撞车、目标均已注册；合并前的旧入口都以
    /// 别名或兼容工具保留
    #[test]
    fn tool_names_are_unique_and_legacy_aliases_resolve() {
        let registry = test_registry();
        let names = tool_names(registry.definitions());
        let unique: HashSet<String> = names.iter().cloned().collect();
        assert_eq!(unique.len(), names.len(), "工具名重复：{names:?}");

        let aliases = registry.alias_names();
        for alias in &aliases {
            assert!(!has(&names, alias), "别名 {alias} 与工具名冲突");
            let target = registry.alias_target(alias).unwrap_or("");
            assert!(has(&names, target), "别名 {alias} 的目标 {target} 未注册");
            // 旧名可调用：解析得到注册表里的工具（别名落到正式工具，兼容工具是自己）
            assert!(
                registry.resolve_name(alias).is_some(),
                "别名 {alias} 不可调用"
            );
        }
        for legacy in [
            "read_fragment_text",
            "read_scene_full_text",
            "get_thread_detail",
            "remove_fragment_anchor",
            "get_scene_context",
            "split_scene",
            "split_fragment",
            "merge_scenes",
            "merge_fragments",
            "ai_check_pov",
            "save_scene_summaries",
        ] {
            assert!(aliases.contains(&legacy), "缺少兼容别名 {legacy}");
        }
        assert!(registry.resolve_name("ghost_tool").is_none());
    }

    /// 所有工具都在注册点显式声明了分组；每个分组里的工具都能通过
    /// 「加载该分组」暴露出来，多分组归属的工具按名称去重
    #[test]
    fn every_tool_is_explicitly_grouped_and_reachable() {
        let registry = test_registry();
        assert!(
            !registry.has_undeclared_groups(),
            "存在未显式声明分组、回落为常驻的工具"
        );
        for (group, names) in registry.group_catalog() {
            let exposed = tool_names(registry.definitions_for(&[ToolGroup::Core, group]));
            for name in names {
                assert!(
                    has(&exposed, name),
                    "{group:?} 分组的工具 {name} 加载该分组后仍未暴露"
                );
            }
            let unique: HashSet<String> = exposed.iter().cloned().collect();
            assert_eq!(unique.len(), exposed.len(), "加载 {group:?} 后出现重复工具");
        }
        // 一个工具属于多个分组：任一分组加载后即可用，同时加载只出现一次
        let both = tool_names(registry.definitions_for(&[
            ToolGroup::Entity,
            ToolGroup::Check,
            ToolGroup::Knowledge,
        ]));
        let unique: HashSet<String> = both.iter().cloned().collect();
        assert_eq!(unique.len(), both.len());
        assert!(has(&both, "profile_check"));
        assert!(has(&both, "get_character_state"));
    }

    // —— 提示词 / 工具描述的一致性 ——

    /// 提示词里以反引号标出、但不是工具名的标识符（参数名 / 枚举值 / 状态名 / 名称前缀）
    const NON_TOOL_IDENTIFIERS: &[&str] = &[
        "planned",
        "planted",
        "revealed",
        "resolved",
        "abandoned",
        "ignore",
        "placeholder",
        "due_volume",
        "refs",
        "set_",
        "update_",
        "include_text",
    ];

    fn is_ident(s: &str) -> bool {
        !s.is_empty()
            && s.chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    }

    /// 文本里第一个 ASCII 标识符（反引号片段可能带中文注解）
    fn leading_ident(span: &str) -> &str {
        let end = span
            .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
            .unwrap_or(span.len());
        &span[..end]
    }

    /// 工具 schema 的参数名 → 枚举取值（无 enum 为空）
    fn properties(
        registry: &ToolRegistry,
        tool: &str,
    ) -> serde_json::Map<String, serde_json::Value> {
        if tool == LOAD_TOOLS_TOOL_NAME {
            return serde_json::json!({
                "groups": { "type": "array", "items": { "type": "string" } }
            })
            .as_object()
            .cloned()
            .unwrap();
        }
        registry
            .definitions()
            .into_iter()
            .find(|d| d.name == tool)
            .and_then(|d| {
                d.parameters
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .cloned()
            })
            .unwrap_or_default()
    }

    /// 检查一段面向模型的文本：其中引用的工具必须存在，`tool(param=value)` 形式的
    /// 参数名与枚举取值必须和工具 schema 一致。
    fn check_model_facing_text(registry: &ToolRegistry, text: &str, what: &str) {
        let all_params: HashSet<String> = registry
            .definitions()
            .iter()
            .filter_map(|d| d.parameters.get("properties").and_then(|p| p.as_object()))
            .flat_map(|props| props.keys().cloned())
            .collect();
        let known =
            |name: &str| registry.resolve_name(name).is_some() || name == LOAD_TOOLS_TOOL_NAME;

        // 反引号成对出现：奇数段在反引号内
        for span in text.split('`').skip(1).step_by(2) {
            // 一个片段里可能用 `/` 并列多个工具
            for part in span.split('/') {
                let part = part.trim();
                let (name, args) = match part.split_once('(') {
                    Some((name, args)) if is_ident(name.trim()) => (name.trim(), Some(args)),
                    _ => (leading_ident(part), None),
                };
                if name.is_empty() {
                    continue;
                }
                assert!(
                    known(name)
                        || NON_TOOL_IDENTIFIERS.contains(&name)
                        || all_params.contains(name),
                    "{what}引用了不存在的工具 `{name}`"
                );
                let Some(args) = args else { continue };
                let target = registry.resolve_name(name).unwrap_or(name);
                let props = properties(registry, target);
                for arg in args.trim_end_matches(')').split(',') {
                    let arg = arg.trim();
                    let (key, value) = match arg.split_once('=') {
                        Some((k, v)) => (k.trim(), v.trim()),
                        None => (arg, ""),
                    };
                    if !is_ident(key) {
                        continue;
                    }
                    let prop = props.get(key).unwrap_or_else(|| {
                        panic!(
                            "{what}的 `{name}` 引用了不存在的参数 `{key}`（现有参数：{:?}）",
                            props.keys().collect::<Vec<_>>()
                        )
                    });
                    // 取值是简单标识符时，schema 声明了 enum 就必须是其中之一
                    if is_ident(value) && !value.is_empty() {
                        if let Some(values) = prop.get("enum").and_then(|v| v.as_array()) {
                            let allowed: Vec<&str> =
                                values.iter().filter_map(|v| v.as_str()).collect();
                            assert!(
                                allowed.contains(&value),
                                "{what}的 `{name}({key}={value})` 取值不在枚举 {allowed:?} 中"
                            );
                        }
                    }
                }
            }
        }
        // 反引号之外的 `key=value`（如 `(传 chapter 脉络序号)`）：只核对反引号内的
    }

    /// 系统提示词里引用的工具、参数名与枚举取值必须与注册表一致——
    /// 工具改名或参数调整后，提示词不能悄悄失效
    #[test]
    fn system_prompt_matches_registered_tools() {
        let registry = test_registry();
        check_model_facing_text(&registry, crate::prompts::AGENT_PROJECT, "系统提示词");
        // 提示词不应再要求冷启动全量读取
        assert!(!crate::prompts::AGENT_PROJECT.contains("冷启动"));
    }

    /// 工具描述里引用的其它工具必须仍然存在：描述是模型的调用说明书，
    /// 指向已改名或已下线的工具会把模型引到「未知工具」上。
    #[test]
    fn tool_descriptions_reference_existing_tools() {
        let registry = test_registry();
        let params: HashSet<String> = registry
            .definitions()
            .iter()
            .filter_map(|d| d.parameters.get("properties").and_then(|p| p.as_object()))
            .flat_map(|props| props.keys().cloned())
            .collect();
        const TOOL_VERBS: &[&str] = &[
            "get_",
            "search_",
            "read_",
            "create_",
            "update_",
            "set_",
            "add_",
            "delete_",
            "remove_",
            "merge_",
            "split_",
            "write_",
            "append_",
            "edit_",
            "rewrite_",
            "move_",
            "advance_",
            "design_",
            "populate_",
            "save_",
            "restore_",
            "list_",
            "resolve_",
            "anchor_",
            "repair_",
            "compile_",
            "refresh_",
            "reveal_",
            "profile_",
            "prepare_",
            "ask_",
            "load_",
            "find_",
            "query_",
        ];
        for def in registry.definitions() {
            let mut rest = def.description.as_str();
            while !rest.is_empty() {
                let start = rest
                    .find(|c: char| c.is_ascii_lowercase() || c == '_')
                    .unwrap_or(rest.len());
                let tail = &rest[start..];
                let end = tail
                    .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
                    .unwrap_or(tail.len());
                let token = &tail[..end];
                rest = &tail[end..];
                let looks_like_tool = token.contains('_')
                    && TOOL_VERBS
                        .iter()
                        .any(|v| token.starts_with(v) && token.len() > v.len() + 1);
                if !looks_like_tool {
                    continue;
                }
                assert!(
                    registry.resolve_name(token).is_some()
                        || token == LOAD_TOOLS_TOOL_NAME
                        || params.contains(token),
                    "工具 {} 的描述引用了不存在的工具 `{token}`",
                    def.name
                );
            }
        }
    }

    // —— 旧工具名的兼容调用 ——

    fn run(registry: &ToolRegistry, name: &str, args: serde_json::Value) -> String {
        registry
            .execute(name, &args)
            .unwrap_or_else(|| panic!("{name} 应可调用"))
            .unwrap_or_else(|e| panic!("{name} 执行失败: {e}"))
    }

    /// 带一章两片段一线索的测试项目与绑定其上的注册表
    fn fixture() -> (tempfile::TempDir, ToolRegistry, String, String, String) {
        let tmp = tempfile::tempdir().unwrap();
        story_project_format::init::init_project(tmp.path(), "alias-test").unwrap();
        let paths = story_project_format::ProjectPaths::new(tmp.path());
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "雨夜", None).unwrap();
        let f1 =
            crate::mutations::create_fragment(&paths, &sc, "林风推门进来。他没有回头。").unwrap();
        crate::mutations::create_fragment(&paths, &sc, "雨声骤响。").unwrap();
        let t =
            crate::mutations::create_thread(&paths, "信物之谜", "描述", "main", None, None, None)
                .unwrap();
        let registry = super::create_tool_registry(tmp.path(), std::sync::Arc::new(NullProvider));
        (tmp, registry, sc, f1, t)
    }

    /// 旧工具名兼容调用：合并前的入口按名调用照常执行，结果与合并后的入口一致
    #[test]
    fn legacy_aliases_behave_like_merged_tools() {
        let (tmp, registry, sc, f1, t) = fixture();
        let paths = story_project_format::ProjectPaths::new(tmp.path());
        let f2 = crate::mutations::load_structure(&paths).unwrap().scene[&sc].fragments[1].clone();

        // read_fragment_text / read_scene_full_text → read_text(scope, id)
        assert_eq!(
            run(
                &registry,
                "read_fragment_text",
                serde_json::json!({ "fragment_id": f1 })
            ),
            run(
                &registry,
                "read_text",
                serde_json::json!({ "scope": "fragment", "id": f1 })
            )
        );
        assert_eq!(
            run(
                &registry,
                "read_scene_full_text",
                serde_json::json!({ "scene_id": sc })
            ),
            run(
                &registry,
                "read_text",
                serde_json::json!({ "scope": "scene", "id": sc })
            )
        );

        // get_thread_detail → get_threads(thread_id)
        assert_eq!(
            run(
                &registry,
                "get_thread_detail",
                serde_json::json!({ "thread_id": t })
            ),
            run(
                &registry,
                "get_threads",
                serde_json::json!({ "thread_id": t })
            )
        );

        // get_scene_context → prepare_writing(mode=brief)
        assert_eq!(
            run(
                &registry,
                "get_scene_context",
                serde_json::json!({ "scene_id": sc })
            ),
            run(
                &registry,
                "prepare_writing",
                serde_json::json!({ "scene_id": sc, "mode": "brief" })
            )
        );

        // save_scene_summaries（兼容工具）与 update_scene(updates) 都把摘要落盘；
        // 旧入口的字段白名单与非空校验见 save_scene_summaries_legacy_keeps_original_validation
        let legacy = run(
            &registry,
            "save_scene_summaries",
            serde_json::json!({ "summaries": [{ "scene_id": sc, "summary": "摘要A" }] }),
        );
        assert!(legacy.contains("已保存 1 条"), "{legacy}");
        let merged = run(
            &registry,
            "update_scene",
            serde_json::json!({ "updates": [{ "scene_id": sc, "summary": "摘要B" }] }),
        );
        assert!(merged.contains("已更新 1 个场景"), "{merged}");

        // split_scene（旧名）拆出后半，merge_content（新名）并回去：结构复原
        let split = run(
            &registry,
            "split_scene",
            serde_json::json!({
                "scene_id": sc, "at_fragment_id": f2
            }),
        );
        assert!(split.contains("场景已拆分"), "{split}");
        let new_scene = split
            .split("新场景 ")
            .nth(1)
            .and_then(|s| s.split(' ').next())
            .unwrap()
            .to_string();
        {
            let structure = crate::mutations::load_structure(&paths).unwrap();
            assert!(structure.scene[&new_scene].fragments.contains(&f2));
            assert!(!structure.scene[&sc].fragments.contains(&f2));
        }
        run(
            &registry,
            "merge_content",
            serde_json::json!({
                "scope": "scene", "primary_id": sc, "secondary_id": new_scene
            }),
        );
        let structure = crate::mutations::load_structure(&paths).unwrap();
        assert!(
            structure.scene[&sc].fragments.contains(&f2),
            "并场后片段应回到原场景"
        );
        assert_eq!(structure.scene[&sc].fragments.len(), 2);

        // split_content（新名，片段级）拆开 f1，merge_fragments（旧名）并回去
        let split = run(
            &registry,
            "split_content",
            serde_json::json!({
                "scope": "fragment", "id": f1, "at": "林风推门进来。"
            }),
        );
        assert!(split.contains("片段已拆分"), "{split}");
        // 新片段紧随原片段：场景的片段列表里排在 f1 之后
        let structure = crate::mutations::load_structure(&paths).unwrap();
        let frags = &structure.scene[&sc].fragments;
        let pos = frags.iter().position(|f| f == &f1).unwrap();
        let new_fragment = frags[pos + 1].clone();
        assert_ne!(new_fragment, f1);
        run(
            &registry,
            "merge_fragments",
            serde_json::json!({
                "primary_id": f1, "secondary_id": new_fragment
            }),
        );
        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{f1}.md"))).unwrap();
        assert!(
            content.contains("林风推门进来。") && content.contains("他没有回头。"),
            "{content}"
        );

        // remove_fragment_anchor → set_fragment_anchor(op=remove)
        run(
            &registry,
            "set_fragment_anchor",
            serde_json::json!({
                "fragment_id": f1, "entity_id": "c_0001"
            }),
        );
        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{f1}.md"))).unwrap();
        assert!(content.contains("entity: c_0001"), "{content}");
        let removed = run(
            &registry,
            "remove_fragment_anchor",
            serde_json::json!({
                "fragment_id": f1, "entity_id": "c_0001"
            }),
        );
        assert!(removed.contains("已移除锚点"), "{removed}");
        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("{f1}.md"))).unwrap();
        assert!(!content.contains("entity: c_0001"), "{content}");

        // ai_check_pov → ai_check(type=pov)：无 provider 时两条路径给出同样的错误
        let legacy = registry
            .execute("ai_check_pov", &serde_json::json!({ "scene_id": sc }))
            .unwrap();
        let merged = registry
            .execute(
                "ai_check",
                &serde_json::json!({ "type": "pov", "scope": "scene", "id": sc }),
            )
            .unwrap();
        assert_eq!(legacy, merged);
    }

    /// `save_scene_summaries` 保留原有校验口径：只写摘要（多余字段一律忽略，
    /// 不可能借旧名改标题 / POV / 故事时间）、拒绝空摘要、逐项报告落盘结果；
    /// 它是注册表里的兼容工具——不进任何列表，分组跟随 `update_scene`
    #[test]
    fn save_scene_summaries_legacy_keeps_original_validation() {
        let (tmp, registry, sc, _f1, _t) = fixture();
        let paths = story_project_format::ProjectPaths::new(tmp.path());
        let scene = || crate::mutations::load_structure(&paths).unwrap().scene[&sc].clone();

        // 初始：标题 / 氛围 / 故事时间都有值
        run(
            &registry,
            "update_scene",
            serde_json::json!({ "scene_id": sc, "mood": "平静", "story_time": "1023-9-15" }),
        );
        let before = scene();

        // 夹带摘要以外的字段：被忽略，只有摘要落盘
        let out = run(
            &registry,
            "save_scene_summaries",
            serde_json::json!({
                "summaries": [{
                    "scene_id": sc,
                    "summary": "旧入口写入的摘要",
                    "title": "被改掉的标题",
                    "mood": "被改掉的氛围",
                    "story_time": "9999-1-1",
                    "gap": "三年"
                }]
            }),
        );
        assert_eq!(out, format!("已保存 1 条场景摘要: {sc}"), "{out}");
        let after = scene();
        assert_eq!(after.summary.as_deref(), Some("旧入口写入的摘要"));
        assert_eq!(after.title, before.title, "旧入口不得修改标题");
        assert_eq!(after.mood, before.mood, "旧入口不得修改氛围");
        assert_eq!(
            after.story_time, before.story_time,
            "旧入口不得修改故事时间"
        );

        // 非空校验 + 逐项处理：空摘要 / 缺字段的项记入未保存，其余照常落盘
        let out = run(
            &registry,
            "save_scene_summaries",
            serde_json::json!({
                "summaries": [
                    { "scene_id": sc, "summary": "   " },
                    { "scene_id": sc, "summary": "" },
                    { "summary": "没有场景 ID" },
                    { "scene_id": "sc_99_99", "summary": "场景不存在" },
                    { "scene_id": sc, "summary": "第二条有效摘要" }
                ]
            }),
        );
        assert!(out.contains("已保存 1 条场景摘要"), "{out}");
        assert!(out.contains("未保存 4 条"), "{out}");
        assert!(out.contains(&format!("{sc}: 摘要为空")), "{out}");
        assert!(out.contains("缺少参数: summary"), "{out}");
        assert!(out.contains("缺少参数: scene_id"), "{out}");
        assert!(out.contains("sc_99_99"), "{out}");
        assert_eq!(scene().summary.as_deref(), Some("第二条有效摘要"));

        // 参数形态错误：整体报错、什么都没写
        let err = registry
            .execute(
                "save_scene_summaries",
                &serde_json::json!({ "summaries": "[]" }),
            )
            .unwrap();
        assert!(err.unwrap_err().contains("不能为空数组"));
        let err = registry
            .execute("save_scene_summaries", &serde_json::json!({}))
            .unwrap();
        assert!(err.unwrap_err().contains("缺少参数: summaries"));

        // 兼容工具不进任何列表，也不是可并发的只读工具；分类跟随注册点（写）
        let listed = tool_names(registry.definitions());
        assert!(
            !has(&listed, "save_scene_summaries"),
            "兼容工具不应出现在工具列表"
        );
        assert_eq!(registry.len(), listed.len(), "兼容工具不计入正式工具数量");
        assert!(!registry
            .group_catalog()
            .iter()
            .any(|(_, n)| n.contains(&"save_scene_summaries")));
        assert!(!registry.read_only_names().contains(&"save_scene_summaries"));
        assert!(
            !registry.is_read_only("save_scene_summaries"),
            "写工具：只读模式下必须被拒"
        );
        assert!(!registry.is_parallel_safe("save_scene_summaries"));
        assert!(registry.alias_names().contains(&"save_scene_summaries"));
        assert_eq!(
            registry.alias_target("save_scene_summaries"),
            Some("update_scene")
        );
        // 暴露跟随 update_scene 的分组：只加载常驻分组时不可用，加载 structure 后可用
        assert!(!registry.is_exposed("save_scene_summaries", &[ToolGroup::Core]));
        assert!(registry.is_exposed(
            "save_scene_summaries",
            &[ToolGroup::Core, ToolGroup::Structure]
        ));
        assert_eq!(
            registry.groups_of("save_scene_summaries"),
            registry.groups_of("update_scene")
        );
    }
}

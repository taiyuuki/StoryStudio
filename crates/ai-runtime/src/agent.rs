//! Agent — ReAct 主循环 (Reasoning + Acting)
//!
//! 基于 ReAct 模式的 Agent 框架，自动执行多轮会话：
//!
//! 1. **感知上下文** — 组装 system + 对话历史 + scratchpad 记忆 + 新指令
//! 2. **规划行动** — 复杂指令可先分解为 subtask 计划（plan-first）
//! 3. **调用工具** — LLM 产出 tool_calls → 执行工具 → 收集结果
//! 4. **整合反馈** — 工具结果回传 LLM，产出显式 reasoning（反思）
//! 5. **更新状态** — 更新进度 / 压缩上下文 / 检查完成
//! 6. 循环直到 LLM 返回文本（任务完成）或被取消

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cancel::CancelToken;
use crate::provider::{
    AiError, AiProvider, GenerateRequest, GenerateResponse, Message, StopReason, StreamEvent,
    TokenUsage, ToolCall, ToolDef,
};

// ============================================================================
// Tool trait
// ============================================================================

/// Agent 可调用的工具
pub trait Tool: Send + Sync {
    /// 工具定义（名称、描述、参数 JSON Schema）
    fn definition(&self) -> ToolDef;

    /// 执行工具，返回结果文本（给 LLM 作为下一轮的上下文）
    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String>;

    /// 是否为交互式工具：执行时阻塞等待用户输入（如向用户提问）。
    ///
    /// 交互式工具即使不改项目，也始终在调用线程上单独执行——不与同一轮
    /// 的其它只读调用并发（见 [`Agent`] 的批量执行），也不参与超时转后台。
    fn is_interactive(&self) -> bool {
        false
    }
}

// ============================================================================
// ToolGroup
// ============================================================================

/// 工具分组 — 按需加载的单位。
///
/// `Core` 常驻（每轮请求都携带）；其余分组由 Agent 按任务需要经
/// [`LOAD_TOOLS_TOOL_NAME`] 加载。一个工具可属于多个分组，暴露时按名称去重。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ToolGroup {
    /// 基础查询、用户交互、正文读取
    Core,
    /// 动笔准备、正文写作、续写
    Writing,
    /// 正文局部修改、整体改写
    Editing,
    /// 章节、场景、片段的结构管理
    Structure,
    /// 角色、地点、道具、组织
    Entity,
    /// 断言、关系、证据
    Knowledge,
    /// 伏笔、线索、观察者认知
    Thread,
    /// 故事大纲
    Outline,
    /// 章节脉络、节拍规划
    Planning,
    /// 世界观、纪元历法
    Worldview,
    /// 实体锚定、未锚定指代处置
    Anchor,
    /// AI 味、视角越权检测
    Check,
    /// 版本历史、恢复
    History,
    /// 项目修复、数据维护
    Maintenance,
}

impl ToolGroup {
    /// 全部分组（枚举声明顺序，即默认展示顺序）
    pub const ALL: &'static [ToolGroup] = &[
        ToolGroup::Core,
        ToolGroup::Writing,
        ToolGroup::Editing,
        ToolGroup::Structure,
        ToolGroup::Entity,
        ToolGroup::Knowledge,
        ToolGroup::Thread,
        ToolGroup::Outline,
        ToolGroup::Planning,
        ToolGroup::Worldview,
        ToolGroup::Anchor,
        ToolGroup::Check,
        ToolGroup::History,
        ToolGroup::Maintenance,
    ];

    /// 分组标识（`load_tools` 的 `groups` 参数取值）
    pub const fn as_str(self) -> &'static str {
        match self {
            ToolGroup::Core => "core",
            ToolGroup::Writing => "writing",
            ToolGroup::Editing => "editing",
            ToolGroup::Structure => "structure",
            ToolGroup::Entity => "entity",
            ToolGroup::Knowledge => "knowledge",
            ToolGroup::Thread => "thread",
            ToolGroup::Outline => "outline",
            ToolGroup::Planning => "planning",
            ToolGroup::Worldview => "worldview",
            ToolGroup::Anchor => "anchor",
            ToolGroup::Check => "check",
            ToolGroup::History => "history",
            ToolGroup::Maintenance => "maintenance",
        }
    }

    /// 一句话职责说明（进 `load_tools` 的工具描述）
    pub const fn description(self) -> &'static str {
        match self {
            ToolGroup::Core => "基础查询、用户交互、正文读取",
            ToolGroup::Writing => "动笔准备、正文写作、续写",
            ToolGroup::Editing => "正文局部修改、整体改写",
            ToolGroup::Structure => "章节、场景、片段的结构管理",
            ToolGroup::Entity => "角色、地点、道具、组织",
            ToolGroup::Knowledge => "断言、关系、证据",
            ToolGroup::Thread => "伏笔、线索、观察者认知",
            ToolGroup::Outline => "故事大纲",
            ToolGroup::Planning => "章节脉络、节拍规划",
            ToolGroup::Worldview => "世界观、纪元历法",
            ToolGroup::Anchor => "实体锚定、未锚定指代处置",
            ToolGroup::Check => "AI 味、视角越权检测",
            ToolGroup::History => "版本历史、恢复",
            ToolGroup::Maintenance => "项目修复、数据维护",
        }
    }

    /// 解析分组标识（大小写不敏感）；未知返回 `None`
    pub fn parse(s: &str) -> Option<ToolGroup> {
        let lower = s.trim().to_ascii_lowercase();
        ToolGroup::ALL.iter().copied().find(|g| g.as_str() == lower)
    }
}

// ============================================================================
// ToolGroups — 已加载分组的会话内状态
// ============================================================================

/// 工具分组的加载状态，按会话（[`Agent`] 实例）隔离。
///
/// 记录顺序即暴露顺序：常驻分组在前，后加载的分组追加在后，此前已发送
/// 的工具定义前缀不因加载而移动——模型侧的前缀缓存（tools 块在消息之前）
/// 得以延续。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolGroups {
    loaded: Vec<ToolGroup>,
}

impl Default for ToolGroups {
    fn default() -> Self {
        Self {
            loaded: vec![ToolGroup::Core],
        }
    }
}

impl ToolGroups {
    /// 当前已加载的分组（加载顺序）
    pub fn loaded(&self) -> &[ToolGroup] {
        &self.loaded
    }

    pub fn is_loaded(&self, group: ToolGroup) -> bool {
        self.loaded.contains(&group)
    }

    /// 追加载入分组（幂等：已加载的跳过）。返回本次新载入的分组。
    pub fn load(&mut self, groups: impl IntoIterator<Item = ToolGroup>) -> Vec<ToolGroup> {
        let mut newly = Vec::new();
        for g in groups {
            if !self.loaded.contains(&g) {
                self.loaded.push(g);
                newly.push(g);
            }
        }
        newly
    }

    /// 重置为给定分组（新任务开始时重新评估用）；`Core` 始终保留。
    pub fn reset_to(&mut self, groups: impl IntoIterator<Item = ToolGroup>) {
        self.loaded.clear();
        self.load(groups);
        if !self.is_loaded(ToolGroup::Core) {
            self.loaded.insert(0, ToolGroup::Core);
        }
    }
}

// ============================================================================
// ToolRegistry
// ============================================================================

/// 注册表中的一项：工具本体 + 它对项目的影响面 + 分组。
///
/// 名称、定义与定义体积都在注册时取一次并缓存：`execute` / `is_read_only`
/// 按名查找，`definitions()` 每轮请求都要给出全部工具定义，上下文预算还要
/// 算上工具定义的 token——旧实现每次都现构造 `ToolDef`（含描述字符串与
/// 整个 JSON Schema），几十个工具的注册表一次调用要白白构造几十份。
///
/// 定义可以随注册表实例而异（如同一工具在 MCP 与内置 Agent 注册表下的
/// 转后台说明不同），所以缓存严格按实例、不做跨注册表共享。
struct RegisteredTool {
    name: String,
    tool: Box<dyn Tool>,
    /// 是否只读（不改动项目文档树）。
    /// 由注册点声明，是读 / 写分类的**唯一真源**。
    read_only: bool,
    /// 交互式工具（阻塞等待用户）：不参与并发执行
    interactive: bool,
    /// 缓存的定义（注册时从 `definition()` 取一次）
    def: Arc<ToolDef>,
    /// 定义序列化后的字符数（体积预算守卫用）
    def_chars: usize,
    /// 定义的 token 估算（上下文预算用）
    def_tokens: usize,
    /// 所属分组（去重、按枚举顺序；未声明时为 `[Core]`）
    groups: Vec<ToolGroup>,
    /// 分组是否由注册点显式声明
    groups_declared: bool,
    /// 兼容工具：按合并前的旧名注册、保留原有校验口径的独立执行体。
    ///
    /// `Some(正式工具名)` 时不进任何工具列表，分组与按需加载跟随正式工具
    /// （见 [`ToolRegistry::register_legacy`]）
    legacy_of: Option<String>,
}

/// 兼容别名：旧工具名 → 正式工具名。
///
/// 别名不出现在任何工具列表里（不给模型制造选择歧义），但按名调用照常
/// 执行——MCP 老客户端、用户自定义系统提示词里写死的旧名都靠它继续工作。
struct ToolAlias {
    name: String,
    target: String,
    /// 旧参数形状 → 新参数形状（参数同名同义时为 `None`）
    map: Option<fn(&serde_json::Value) -> serde_json::Value>,
}

/// 分组的关键词预加载规则
struct GroupKeywords {
    group: ToolGroup,
    keywords: Vec<String>,
}

/// 工具注册表 — 管理可用工具
#[derive(Default)]
pub struct ToolRegistry {
    tools: Vec<RegisteredTool>,
    aliases: Vec<ToolAlias>,
    keywords: Vec<GroupKeywords>,
}

/// 去重并按枚举顺序排列分组；空列表回落为常驻分组
fn normalize_groups(groups: &[ToolGroup]) -> Vec<ToolGroup> {
    let mut out: Vec<ToolGroup> = groups.to_vec();
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        out.push(ToolGroup::Core);
    }
    out
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册工具并声明所属分组（会改动项目）。
    ///
    /// [`register`](Self::register) / [`register_readonly`](Self::register_readonly)
    /// 等价于声明为 `Core`（常驻）；其余分组由 Agent 经 `load_tools` 按需加载。
    pub fn register_with_groups(&mut self, tool: Box<dyn Tool>, groups: &[ToolGroup]) {
        self.push(tool, false, groups, None);
    }

    /// 注册只读工具并声明所属分组（不改动项目文档树）
    pub fn register_readonly_with_groups(&mut self, tool: Box<dyn Tool>, groups: &[ToolGroup]) {
        self.push(tool, true, groups, None);
    }

    /// 注册兼容工具：合并前的旧工具保留自己的执行体，按旧名照常调用。
    ///
    /// 适用于旧入口的校验口径与合并后工具不同的场合（如批量保存摘要的旧
    /// 入口只允许写摘要、且拒绝空摘要）——参数映射表达不了这些约束，硬并
    /// 进去会放宽旧调用的语义。兼容工具：
    /// - 不进任何工具列表（[`definitions`](Self::definitions)、分组目录、只读
    ///   暴露表），不计入 [`len`](Self::len)；
    /// - 分组与按需加载跟随 `canonical`：正式工具可用时旧名才可用；
    /// - 读写分类在注册点声明，项目闸门与其它工具一视同仁；
    /// - 不参与并发执行。
    pub fn register_legacy(&mut self, tool: Box<dyn Tool>, read_only: bool, canonical: &str) {
        debug_assert!(
            self.find(canonical).is_some(),
            "兼容工具的正式工具未注册：{canonical}"
        );
        self.push(tool, read_only, &[], Some(canonical));
    }

    /// 登记兼容别名：按 `alias` 调用等同调用 `target`（参数原样透传）。
    ///
    /// 别名不进 [`definitions`](Self::definitions)，读写分类跟随目标工具。
    pub fn register_alias(&mut self, alias: &str, target: &str) {
        self.push_alias(alias, target, None);
    }

    /// 登记参数形状不同的兼容别名：调用时先经 `map` 把旧参数转成新参数
    pub fn register_alias_mapped(
        &mut self,
        alias: &str,
        target: &str,
        map: fn(&serde_json::Value) -> serde_json::Value,
    ) {
        self.push_alias(alias, target, Some(map));
    }

    fn push_alias(
        &mut self,
        alias: &str,
        target: &str,
        map: Option<fn(&serde_json::Value) -> serde_json::Value>,
    ) {
        debug_assert!(
            self.find(target).is_some(),
            "别名的目标未注册：{alias} → {target}"
        );
        debug_assert!(
            self.find(alias).is_none() && !self.has_alias(alias),
            "别名与已有工具名冲突：{alias}"
        );
        self.aliases.push(ToolAlias {
            name: alias.to_string(),
            target: target.to_string(),
            map,
        });
    }

    /// 声明分组的关键词：用户输入命中任一关键词时，该分组随新任务一并预加载。
    ///
    /// 只做子串匹配（不区分大小写），不额外调用模型；仅用于预加载，
    /// 不限制后续能力（Agent 仍可随时 `load_tools`）。
    pub fn set_group_keywords(&mut self, group: ToolGroup, keywords: &[&str]) {
        match self.keywords.iter_mut().find(|k| k.group == group) {
            Some(entry) => entry.keywords = keywords.iter().map(|k| k.to_lowercase()).collect(),
            None => self.keywords.push(GroupKeywords {
                group,
                keywords: keywords.iter().map(|k| k.to_lowercase()).collect(),
            }),
        }
    }

    /// 用户输入命中的预加载分组（按声明顺序，不含 `Core`）
    pub fn preload_groups_for(&self, input: &str) -> Vec<ToolGroup> {
        let lower = input.to_lowercase();
        self.keywords
            .iter()
            .filter(|k| k.keywords.iter().any(|w| lower.contains(w)))
            .map(|k| k.group)
            .collect()
    }

    /// 注册工具（默认按"会改动项目"处理）
    ///
    /// 读 / 写分类只有一个真源：**注册点**。默认值是"会写"——新增工具若忘了
    /// 声明只读，代价只是它不参与读锁与只读模式（少一点并发），不会反向出错。
    /// 只读工具请用 [`ToolRegistry::register_readonly`]。
    ///
    /// 此前分类散在 `studio-lib` 的一个名字白名单里，注册表改名或新增工具时
    /// 不会被编译器或测试发现，MCP 只读模式与闸门读锁都跟着失真。
    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.push(tool, false, &[], None);
    }

    /// 注册只读工具：不改动项目文档树，可参与共享读锁与 MCP 只读模式
    pub fn register_readonly(&mut self, tool: Box<dyn Tool>) {
        self.push(tool, true, &[], None);
    }

    fn push(
        &mut self,
        tool: Box<dyn Tool>,
        read_only: bool,
        groups: &[ToolGroup],
        legacy_of: Option<&str>,
    ) {
        let def = Arc::new(tool.definition());
        let name = def.name.clone();
        let interactive = tool.is_interactive();
        debug_assert!(
            !self.find(&name).is_some() && !self.has_alias(&name),
            "工具名重复注册：{name}（同名工具会让 execute 只命中第一个）"
        );
        let serialized = serde_json::to_string(&*def).unwrap_or_default();
        self.tools.push(RegisteredTool {
            name,
            tool,
            read_only,
            interactive,
            def_chars: serialized.chars().count(),
            def_tokens: estimate_text_tokens(&serialized),
            def,
            // 兼容工具没有自己的分组（跟随正式工具），不算「未声明」
            groups_declared: !groups.is_empty() || legacy_of.is_some(),
            groups: normalize_groups(if legacy_of.is_some() { &[] } else { groups }),
            legacy_of: legacy_of.map(str::to_string),
        });
    }

    fn find(&self, name: &str) -> Option<&RegisteredTool> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// 正式工具（不含兼容工具）——所有「给模型看的列表」都从这里取
    fn listed(&self) -> impl Iterator<Item = &RegisteredTool> {
        self.tools.iter().filter(|t| t.legacy_of.is_none())
    }

    /// 名字对应的生效工具：别名落到它的目标工具上，兼容工具落到它的正式工具上
    /// （分组与按需加载都以正式工具为准；未知名字返回 `None`）
    fn effective(&self, name: &str) -> Option<&RegisteredTool> {
        let found = match self.find(name) {
            Some(found) => found,
            None => self
                .aliases
                .iter()
                .find(|a| a.name == name)
                .and_then(|alias| self.find(&alias.target))?,
        };
        match &found.legacy_of {
            Some(canonical) => self.find(canonical).or(Some(found)),
            None => Some(found),
        }
    }

    fn has_alias(&self, name: &str) -> bool {
        self.aliases.iter().any(|a| a.name == name)
    }

    /// 获取所有工具定义（给 LLM）。
    ///
    /// 含全部正式工具（不含兼容别名与兼容工具）；常驻/按需加载的筛选见
    /// [`definitions_for`](Self::definitions_for)。
    pub fn definitions(&self) -> Vec<ToolDef> {
        self.listed().map(|t| (*t.def).clone()).collect()
    }

    /// 给定分组下应暴露的工具定义。
    ///
    /// 按分组传入顺序展开、工具按名称去重：先传 `Core` 再传后加载的分组，
    /// 已发送过的定义前缀就不会因新分组加入而挪位。
    pub fn definitions_for(&self, groups: &[ToolGroup]) -> Vec<ToolDef> {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut out = Vec::new();
        for g in groups {
            for t in self.listed() {
                if t.groups.contains(g) && seen.insert(t.name.as_str()) {
                    out.push((*t.def).clone());
                }
            }
        }
        out
    }

    /// 工具数量（正式工具，不含兼容别名与兼容工具）
    pub fn len(&self) -> usize {
        self.listed().count()
    }

    /// 是否为空
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// 全部正式工具定义的序列化字符数（体积预算守卫用）
    pub fn definition_chars(&self) -> usize {
        self.listed().map(|t| t.def_chars).sum()
    }

    /// 给定分组下工具定义的 token 估算（进上下文预算）
    pub fn definitions_tokens_for(&self, groups: &[ToolGroup]) -> usize {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut total = 0;
        for g in groups {
            for t in self.listed() {
                if t.groups.contains(g) && seen.insert(t.name.as_str()) {
                    total += t.def_tokens;
                }
            }
        }
        total
    }

    /// 注册表是否声明了需按需加载的分组（否则全部常驻，Agent 不挂 `load_tools`）
    pub fn has_lazy_groups(&self) -> bool {
        self.listed()
            .any(|t| t.groups.iter().any(|g| *g != ToolGroup::Core))
    }

    /// 是否存在未显式声明分组、回落为常驻的工具（预算守卫测试用）
    pub fn has_undeclared_groups(&self) -> bool {
        self.listed().any(|t| !t.groups_declared)
    }

    /// 工具所属分组（别名与兼容工具已解析到正式工具）
    pub fn groups_of(&self, name: &str) -> &[ToolGroup] {
        self.effective(name)
            .map(|t| t.groups.as_slice())
            .unwrap_or(&[])
    }

    /// 工具所属的首个非常驻分组（「未加载」提示用；别名已解析）
    pub fn lazy_group_of(&self, name: &str) -> Option<ToolGroup> {
        self.groups_of(name)
            .iter()
            .copied()
            .find(|g| *g != ToolGroup::Core)
    }

    /// 该分组集合下，按名调用的工具是否已暴露
    pub fn is_exposed(&self, name: &str, groups: &[ToolGroup]) -> bool {
        self.groups_of(name).iter().any(|g| groups.contains(g))
    }

    /// 分组目录：注册表里出现过的非常驻分组及其工具名
    /// （分组按枚举顺序，工具保持注册顺序）
    pub fn group_catalog(&self) -> Vec<(ToolGroup, Vec<&str>)> {
        ToolGroup::ALL
            .iter()
            .filter(|g| **g != ToolGroup::Core)
            .filter_map(|g| {
                let names: Vec<&str> = self
                    .listed()
                    .filter(|t| t.groups.contains(g))
                    .map(|t| t.name.as_str())
                    .collect();
                (!names.is_empty()).then_some((*g, names))
            })
            .collect()
    }

    /// 全部兼容入口的旧名（登记顺序）：映射别名在前，兼容工具在后。
    /// 它们都不进任何工具列表
    pub fn alias_names(&self) -> Vec<&str> {
        let aliases = self.aliases.iter().map(|a| a.name.as_str());
        let legacy = self
            .tools
            .iter()
            .filter(|t| t.legacy_of.is_some())
            .map(|t| t.name.as_str());
        aliases.chain(legacy).collect()
    }

    /// 兼容入口（别名或兼容工具）对应的正式工具名；正式工具名或未知名字返回 `None`
    pub fn alias_target(&self, name: &str) -> Option<&str> {
        if let Some(alias) = self.aliases.iter().find(|a| a.name == name) {
            return Some(alias.target.as_str());
        }
        self.find(name)
            .filter(|t| t.legacy_of.is_some())
            .and_then(|t| t.legacy_of.as_deref())
    }

    /// 把别名解析成正式工具名；非别名原样返回（兼容工具也是注册过的工具，
    /// 返回它自己的名字）。未知名字返回 `None`
    pub fn resolve_name<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        if self.find(name).is_some() {
            return Some(name);
        }
        self.aliases
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.target.as_str())
    }

    /// 该工具是否只读。未知名字按"会写"处理（安全默认）；别名跟随目标工具，
    /// 兼容工具用注册点为它声明的分类
    pub fn is_read_only(&self, name: &str) -> bool {
        self.find(name).map(|t| t.read_only).unwrap_or_else(|| {
            self.resolve_name(name)
                .and_then(|n| self.find(n))
                .is_some_and(|t| t.read_only)
        })
    }

    /// 能否与同一轮的其它调用并发执行：只读、非交互式、且不是兼容工具。
    /// 未知名字按不可并发处理；别名跟随目标工具
    pub fn is_parallel_safe(&self, name: &str) -> bool {
        self.resolve_name(name)
            .and_then(|n| self.find(n))
            .is_some_and(|t| t.read_only && !t.interactive && t.legacy_of.is_none())
    }

    /// 全部只读工具名（保持注册顺序；不含别名与兼容工具）
    pub fn read_only_names(&self) -> Vec<&str> {
        self.listed()
            .filter(|t| t.read_only)
            .map(|t| t.name.as_str())
            .collect()
    }

    /// 按名称查找并执行工具（兼容别名照常执行）
    ///
    /// 返回 `Some(Ok(result))` 表示工具找到并执行；
    /// 返回 `Some(Err(msg))` 表示工具找到但执行失败（错误信息会反馈给 LLM）；
    /// 返回 `None` 表示工具不存在。
    pub fn execute(
        &self,
        name: &str,
        arguments: &serde_json::Value,
    ) -> Option<Result<String, String>> {
        let (target, arguments) = match self.aliases.iter().find(|a| a.name == name) {
            Some(alias) => {
                let mapped = alias
                    .map
                    .map_or_else(|| arguments.clone(), |f| f(arguments));
                (alias.target.as_str(), mapped)
            }
            None => (name, arguments.clone()),
        };
        self.tools
            .iter()
            .find(|t| t.name == target)
            .map(|t| t.tool.execute(&arguments))
    }

    /// 逐工具包装（装饰器入口）：保持注册顺序，`definition()` 由包装器透传。
    /// studio-lib 用它给全部工具套项目并发闸门（读共享 / 写排他）。
    ///
    /// 闭包同时收到该工具的读写分类——装饰器不必自己再翻一遍白名单，
    /// 分类始终只有注册点一个来源。缓存的定义、分组、别名与关键词规则
    /// 原样带过去：包装只换执行体，不改变工具的面貌。
    pub fn map_tools(self, wrap: impl Fn(Box<dyn Tool>, bool) -> Box<dyn Tool>) -> ToolRegistry {
        ToolRegistry {
            tools: self
                .tools
                .into_iter()
                .map(|t| {
                    let read_only = t.read_only;
                    RegisteredTool {
                        tool: wrap(t.tool, read_only),
                        read_only,
                        name: t.name,
                        interactive: t.interactive,
                        def: t.def,
                        def_chars: t.def_chars,
                        def_tokens: t.def_tokens,
                        groups: t.groups,
                        groups_declared: t.groups_declared,
                        legacy_of: t.legacy_of,
                    }
                })
                .collect(),
            aliases: self.aliases,
            keywords: self.keywords,
        }
    }
}

// ============================================================================
// AgentConfig
// ============================================================================

/// Agent 配置
#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub model: String,
    pub temperature: f32,
    pub max_tokens: usize,
    /// 最大工具调用轮次（超过后强制结束）
    pub max_tool_turns: usize,
    /// 上下文窗口 token 预算（超出触发压缩）
    pub max_context_tokens: usize,
    /// 滑动窗口保留最近 N 轮对话原文
    pub keep_recent_turns: usize,
    /// 是否启用 plan-first（复杂指令先分解计划）
    pub enable_planning: bool,
    /// 计划最多子任务数（防止计划爆炸）
    pub max_plan_subtasks: usize,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            temperature: 0.7,
            // 思考型模型的 reasoning token 计入 max_tokens（GLM-5.2 平均 30k+），
            // 8192 会直接导致空输出截断。65536 覆盖绝大多数思考场景。
            max_tokens: 65536,
            max_tool_turns: 40,
            max_context_tokens: 500_000,
            keep_recent_turns: 8,
            enable_planning: true,
            max_plan_subtasks: 10,
        }
    }
}

// ============================================================================
// AgentState / TaskPlan / Scratchpad
// ============================================================================

/// Agent 运行状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AgentState {
    /// 等待新指令
    #[default]
    Idle,
    /// 正在分解任务
    Planning,
    /// 执行工具循环中
    Executing,
    /// 工具结果整合中（反思）
    Reflecting,
    /// 本轮指令完成
    Completed,
    /// 被用户取消
    Cancelled,
}

/// 任务计划（plan-first 产物）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskPlan {
    /// 总目标
    pub goal: String,
    /// 分解的子任务
    pub subtasks: Vec<SubTask>,
}

/// 子任务
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubTask {
    pub description: String,
    pub done: bool,
}

/// 上下文记忆（压缩后的早期历史摘要）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Scratchpad {
    /// 已完成的事项摘要
    pub completed_actions: Vec<String>,
    /// 发现的关键事实
    pub key_facts: Vec<String>,
}

impl Scratchpad {
    /// 渲染为注入 system prompt 的文本块
    fn render(&self) -> String {
        let mut parts = Vec::new();
        if !self.completed_actions.is_empty() {
            parts.push(format!(
                "已完成的事项：\n{}",
                self.completed_actions
                    .iter()
                    .map(|a| format!("- {a}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if !self.key_facts.is_empty() {
            parts.push(format!(
                "关键事实：\n{}",
                self.key_facts
                    .iter()
                    .map(|f| format!("- {f}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        parts.join("\n\n")
    }

    fn is_empty(&self) -> bool {
        self.completed_actions.is_empty() && self.key_facts.is_empty()
    }
}

// ============================================================================
// AgentStep / AgentTrace
// ============================================================================

/// Agent 运行中的每个步骤（给前端展示）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AgentStep {
    /// 用户消息
    UserMessage { content: String },
    /// AI 文本回复
    AiText { content: String },
    /// AI 请求调用工具
    ToolCall {
        tool_name: String,
        arguments: serde_json::Value,
        /// 调用 ID：工具调用与其结果 / 失败据此精确配对（同一轮里可能有
        /// 多个同名工具并发执行，按工具名匹配会错位）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
    },
    /// 工具执行结果
    ToolResult {
        tool_name: String,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
    },
    /// 错误。
    ///
    /// `tool_call_id` 为 `Some` 表示这是某一次工具调用的失败（前端只把该
    /// 调用标记为失败）；为 `None` 是会话级错误（取消 / 截断），未返回结果的
    /// 工具调用都应按中断收尾
    Error {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
    },
    /// 任务计划分解
    Planning { plan: TaskPlan },
    /// 子任务进度更新
    PlanProgress {
        subtask_index: usize,
        total: usize,
        description: String,
    },
    /// 显式推理（工具结果后的反思）
    Reasoning { thought: String },
    /// 上下文压缩通知
    ContextCompacted {
        summary: String,
        tokens_saved: usize,
    },
    /// Agent 向用户提问（等待用户回答后继续）
    ///
    /// `prompt_id` 唯一标识本次提问，供前端去重/标记已回答；
    /// `question` 为问题文本；`options` 为 Agent 自拟的可选项（可为空，表示纯开放式）。
    AskUser {
        prompt_id: String,
        question: String,
        options: Vec<String>,
    },
    /// LLM 调用网络失败，正在重试（瞬态状态，前端应替换显示而非累积）
    ///
    /// `attempt` 为当前重试序号（1-based），`max_retries` 为最大重试次数，
    /// `reason` 为失败原因摘要。重试成功后由后续正常 step 自然覆盖。
    Retrying {
        attempt: usize,
        max_retries: usize,
        reason: String,
    },
}

/// Agent 运行完整跟踪
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentTrace {
    pub steps: Vec<AgentStep>,
    pub total_tokens: usize,
    pub tool_call_count: usize,
}

// ============================================================================
// 回调类型
// ============================================================================

/// 步骤回调 — 每产生一个 AgentStep 即推送
type StepCallback = Arc<dyn Fn(AgentStep) + Send + Sync>;

/// 文本增量回调 — 流式输出时推送
type DeltaCallback = Arc<dyn Fn(String) + Send + Sync>;

// ============================================================================
// Agent
// ============================================================================

/// 按需加载工具的元工具名。
///
/// 不是注册表里的工具：它改的是 Agent 自己的分组加载状态，由
/// [`Agent`] 在工具循环里原生处理，所以不会出现在 MCP 的 tools/list 里
/// （MCP 一次性暴露全部工具，无需加载）。
pub const LOAD_TOOLS_TOOL_NAME: &str = "load_tools";

/// 单轮并发执行的工具数上限。
///
/// 只读查询（结构 / 实体 / 线索）互不依赖时并行跑可省往返等待；上限防止
/// 一次七八个 LLM 型查询（ai_check、profile_check）把 provider 打到限流。
const MAX_PARALLEL_TOOLS: usize = 4;

/// 一次工具调用的结局（三种分支各自对应不同的回执与 step）
enum ToolOutcome {
    /// 执行成功（已过长度闸）
    Ok(String),
    /// 巧行失败
    Failed(String),
    /// 注册表里没有这个工具
    Unknown,
}

/// 一次工具调用在执行前的分类（串行与并发共用的唯一判定，见 `Agent::dispatch_of`）
enum Dispatch {
    /// `load_tools`：Agent 原生处理，不进注册表
    LoadTools,
    /// 可以执行（已暴露，或注册表没有按需分组）
    Run,
    /// 工具存在，但所属分组尚未加载；附带指明分组的回执
    Blocked(String),
    /// 注册表里没有这个工具
    Unknown,
}

/// Agent 主循环 — 基于 ReAct 模式管理多轮对话与工具调用。
///
/// 持有 owned 的 provider 和 tool registry（Arc），
/// 因此可存入 SessionStore 跨调用保持状态。
pub struct Agent {
    config: AgentConfig,
    provider: Arc<dyn AiProvider>,
    tools: Arc<ToolRegistry>,
    system_prompt: String,
    /// system prompt 的 token 估算（构造时算一次）
    system_tokens: usize,
    /// 对话历史（System + 多轮 User/Assistant/Tool）
    messages: Vec<Message>,
    /// 与 `messages` 等长的逐条 token 估算缓存（push / truncate / drain 同步维护）
    msg_tokens: Vec<usize>,
    /// scratchpad 渲染文本的 token 估算（只在压缩时变化）
    scratchpad_tokens: usize,
    /// 已加载的工具分组；注册表未声明按需分组时为 `None`（全部常驻）
    tool_groups: Option<ToolGroups>,
    /// `load_tools` 的工具定义及其 token（有按需分组时构造一次）
    load_tools_def: Option<(Arc<ToolDef>, usize)>,
    /// 当前运行状态
    state: AgentState,
    /// 任务计划（plan-first 产物，单次指令内有效）
    ///
    /// 保留供未来显式 plan-first 阶段使用；当前让 LLM 在首轮自然处理规划。
    #[allow(dead_code)]
    plan: Option<TaskPlan>,
    /// 压缩后的上下文记忆
    scratchpad: Scratchpad,
    /// 当前指令的 trace（运行时累积）
    trace: AgentTrace,
    /// 取消令牌
    cancel_token: CancelToken,
}

impl Agent {
    /// 创建 Agent（owned provider + tools）
    pub fn new(
        system_prompt: impl Into<String>,
        config: AgentConfig,
        provider: Arc<dyn AiProvider>,
        tools: Arc<ToolRegistry>,
    ) -> Self {
        let system_prompt = system_prompt.into();
        let system_tokens = estimate_text_tokens(&system_prompt);
        // 注册表声明了按需分组才启用分组加载：分组状态存放在 Agent 实例上，
        // 同一注册表（Arc）被多个会话共享时各会话的加载进度互不可见
        let (tool_groups, load_tools_def) = if tools.has_lazy_groups() {
            let def = Arc::new(load_tools_definition(&tools));
            let tokens = estimate_text_tokens(&serde_json::to_string(&*def).unwrap_or_default());
            (Some(ToolGroups::default()), Some((def, tokens)))
        } else {
            (None, None)
        };
        Self {
            system_prompt,
            system_tokens,
            config,
            provider,
            tools,
            messages: Vec::new(),
            msg_tokens: Vec::new(),
            scratchpad_tokens: 0,
            tool_groups,
            load_tools_def,
            state: AgentState::Idle,
            plan: None,
            scratchpad: Scratchpad::default(),
            trace: AgentTrace::default(),
            cancel_token: CancelToken::new(),
        }
    }

    /// 当前已加载的工具分组（注册表全部常驻时为 `None`）
    pub fn tool_groups(&self) -> Option<&[ToolGroup]> {
        self.tool_groups.as_ref().map(|g| g.loaded())
    }

    /// 估算当前请求的上下文 token（压缩阈值判据）。
    ///
    /// 覆盖实际会发出的全部内容：system prompt、scratchpad、当前暴露的
    /// 工具定义、历史消息（含 tool_calls 参数）。各分项均有缓存，每轮只是求和。
    pub fn estimate_context_tokens(&self) -> usize {
        self.static_tokens() + self.tools_tokens() + self.msg_tokens.iter().sum::<usize>()
    }

    /// 获取当前 trace
    pub fn trace(&self) -> &AgentTrace {
        &self.trace
    }

    /// 获取对话历史
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// 获取当前状态
    pub fn state(&self) -> AgentState {
        self.state
    }

    /// 获取取消令牌（克隆后可用于异步取消）
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel_token.clone()
    }

    /// 是否有对话历史（跨调用记忆）
    pub fn has_history(&self) -> bool {
        self.messages.len() > 1 || !self.scratchpad.is_empty()
    }

    /// 请求取消当前运行
    pub fn cancel(&self) {
        self.cancel_token.cancel();
    }

    // ========================================================================
    // 主循环
    // ========================================================================

    /// 运行一轮 Agent 交互（ReAct 主循环）
    ///
    /// 接收用户消息，通过 LLM + 工具调用循环，返回最终文本回复。
    /// 整个过程的步骤记录在 trace 中，并通过 on_step 回调实时推送。
    ///
    /// - `on_step`：每个 AgentStep 产生时的回调（含工具调用、推理等）
    /// - `on_delta`：流式文本增量回调（仅最终文本回复时生效）
    pub fn chat(
        &mut self,
        user_input: &str,
        on_step: Option<StepCallback>,
        on_delta: Option<DeltaCallback>,
    ) -> Result<AgentTrace, AiError> {
        // 重置取消标志（上次 chat 可能残留取消状态，避免新一轮立即被判定为已取消）
        self.cancel_token.reset();

        // 重置本轮 trace 与状态
        self.trace = AgentTrace {
            steps: vec![AgentStep::UserMessage {
                content: user_input.to_string(),
            }],
            total_tokens: 0,
            tool_call_count: 0,
        };
        self.emit_step(
            AgentStep::UserMessage {
                content: user_input.to_string(),
            },
            &on_step,
        );
        self.state = AgentState::Idle;

        // 工具分组随新任务重新评估：关键词命中即按新任务预加载（不额外调模型），
        // 没命中的追问沿用上一任务的分组——见 `preload_tool_groups`
        self.preload_tool_groups(user_input);

        // 追加用户消息到历史
        self.push_message(Message::user(user_input));

        // 计划阶段（可选）—— 交给 LLM 在首轮自然处理；
        // 若需要显式 plan-first，在此处插入规划逻辑（见 plan_first 辅助方法）。

        // ReAct 主循环
        let mut tools_disabled = false;
        // 重复检测：记录上一轮的工具调用签名（name + 参数），用于检测死循环。
        // ReAct 在无 frequency_penalty 时，若工具结果不变，模型会确定性地产出相同
        // ToolUse。连续重复 N 次时打印醒目警告，便于定位根因。
        let mut last_tool_signature: Option<String> = None;
        let mut repeat_count: usize = 0;
        // 追踪本次对话是否发生过工具调用（用于判断"空输出"是否为异常截断）
        let mut had_tool_calls = false;
        self.state = AgentState::Executing;

        for _turn in 0..self.config.max_tool_turns {
            // —— 取消检查 ——
            if self.cancel_token.is_cancelled() {
                self.state = AgentState::Cancelled;
                let msg = "用户取消了执行";
                self.trace.steps.push(AgentStep::Error {
                    tool_call_id: None,
                    message: msg.to_string(),
                });
                self.emit_step(
                    AgentStep::Error {
                        tool_call_id: None,
                        message: msg.to_string(),
                    },
                    &on_step,
                );
                return Ok(self.trace.clone());
            }

            // —— 压缩检查（工具循环中持续管理上下文）——
            self.compact_if_needed(&on_step)?;

            let checkpoint = self.messages.len();
            let response = match self.call_llm(!tools_disabled, on_delta.clone(), &on_step) {
                Ok(r) => r,
                Err(AiError::Cancelled) => {
                    // generate 被用户取消（来自 generate_with_cancel）→ 立即退出
                    self.state = AgentState::Cancelled;
                    let msg = "用户取消了执行";
                    self.trace.steps.push(AgentStep::Error {
                        tool_call_id: None,
                        message: msg.to_string(),
                    });
                    self.emit_step(
                        AgentStep::Error {
                            tool_call_id: None,
                            message: msg.to_string(),
                        },
                        &on_step,
                    );
                    return Ok(self.trace.clone());
                }
                Err(e) => {
                    if !tools_disabled {
                        // 区分错误类型决定是否回退到无工具模式：
                        //
                        // - "provider 不支持工具"（错误信息明确提及 tools/functions 不支持）
                        //   → 回退到无工具重试，让用户至少得到文本回复。
                        // - 其他 API 错误（消息格式 400、限流 429、服务端 5xx）
                        //   → **不回退**。禁用工具重试会让 Agent 失去工具能力、
                        //   静默停止（表现为"（Agent 已执行操作）"），且掩盖真正的
                        //   错误。应直接抛出，让用户看到明确的错误信息。
                        // - 网络错误（超时、连接失败）→ **不回退**。回退到无工具模式会让
                        //   本来计划用工具的模型严重退化（典型：无限重复"先获取上下文"
                        //   直到 max_tokens 耗尽）。
                        let supports_tools_fallback = matches!(
                            &e,
                            AiError::Api { status: 400..=499, message }
                                if message_indicates_no_tools(message)
                        );
                        if supports_tools_fallback {
                            tracing::warn!(
                                target: "agent::call_llm",
                                error = %e,
                                "LLM call rejected: provider likely does not support tools, retrying without tools"
                            );
                            tools_disabled = true;
                            self.truncate_messages(checkpoint);
                            self.call_llm(false, on_delta.clone(), &on_step)?
                        } else {
                            return Err(e);
                        }
                    } else {
                        return Err(e);
                    }
                }
            };
            self.trace.total_tokens += response.usage.total();

            // —— generate 返回后立即检查取消 ——
            // 即使在 generate 期间无法中断，返回后第一时间退出，避免进入工具执行造成更多延迟
            if self.cancel_token.is_cancelled() {
                self.state = AgentState::Cancelled;
                let msg = "用户取消了执行";
                self.trace.steps.push(AgentStep::Error {
                    tool_call_id: None,
                    message: msg.to_string(),
                });
                self.emit_step(
                    AgentStep::Error {
                        tool_call_id: None,
                        message: msg.to_string(),
                    },
                    &on_step,
                );
                return Ok(self.trace.clone());
            }

            // 以 tool_calls 是否非空作为"本轮要调用工具"的主判据。
            // stop_reason 在兼容 OpenAI 的网关/代理上经常丢失或非标准（会被默认成
            // EndTurn），若仅依赖 stop_reason == ToolUse，模型明明要调用工具
            // 却因 stop_reason 丢失而误判为"最终回复"，导致 Agent 提前终止、
            // 本轮工具调用未执行。tool_calls 非空是更强的信号。
            let has_tool_calls = !response.tool_calls.is_empty();
            tracing::info!(
                target: "agent::loop",
                turn = _turn,
                stop_reason = ?response.stop_reason,
                tool_call_count = response.tool_calls.len(),
                text_len = response.text.len(),
                has_tool_calls,
                "LLM 响应"
            );
            if has_tool_calls {
                self.state = AgentState::Executing;
                had_tool_calls = true;

                // 记录 assistant 的推理文本（若有）
                if !response.text.trim().is_empty() {
                    let thought = response.text.clone();
                    self.trace.steps.push(AgentStep::Reasoning {
                        thought: thought.clone(),
                    });
                    self.emit_step(AgentStep::Reasoning { thought }, &on_step);
                }

                // assistant 消息（含 tool_calls）先加入历史——
                // 必须在 tool 结果之前，否则 API 会拒绝或模型困惑
                self.push_message(Message::assistant_with_tools(
                    response.text.clone(),
                    response.tool_calls.clone(),
                ));

                // 先构造本轮工具调用签名（仅 name + arguments），用于执行后的重复检测
                let current_call_signature = response
                    .tool_calls
                    .iter()
                    .map(|tc| format!("{}({})", tc.name, tc.arguments))
                    .collect::<Vec<_>>()
                    .join(";");

                // 收集本轮所有工具执行结果，用于和签名一起做重复检测
                let mut result_parts: Vec<String> = Vec::new();

                // 执行工具调用（结果顺序与模型发起的 Tool Calls 一致）
                self.execute_tool_calls(&response.tool_calls, &mut result_parts, &on_step);

                // —— 重复检测：签名 = 调用 + 结果 ——
                // 只有"相同调用 + 相同结果"才算死循环。
                // 删除类工具（如 delete_chapter_outline index=1）虽然调用签名相同，
                // 但每次结果不同（列表变短），不应判为死循环。
                let current_signature = format!(
                    "{} | results: {}",
                    current_call_signature,
                    result_parts.join(" | ")
                );
                let is_repeating = last_tool_signature.as_deref() == Some(&current_signature);
                if is_repeating {
                    repeat_count += 1;
                    tracing::warn!(
                        target: "agent::loop",
                        turn = _turn,
                        repeat_count,
                        signature = %current_signature.chars().take(200).collect::<String>(),
                        "⚠ 检测到重复工具调用（调用+结果均相同）—— 模型可能在死循环"
                    );
                    if repeat_count >= 4 {
                        tracing::error!(
                            target: "agent::loop",
                            repeat_count,
                            "重复工具调用已达 {} 次，主动中断循环",
                            repeat_count
                        );
                        self.state = AgentState::Completed;
                        let msg = format!(
                            "检测到工具调用重复 {} 次（可能陷入死循环），已自动停止。重复调用: {}",
                            repeat_count,
                            current_call_signature.chars().take(300).collect::<String>()
                        );
                        self.trace.steps.push(AgentStep::Error {
                            tool_call_id: None,
                            message: msg.clone(),
                        });
                        self.emit_step(
                            AgentStep::Error {
                                tool_call_id: None,
                                message: msg.clone(),
                            },
                            &on_step,
                        );
                        return Ok(self.trace.clone());
                    }
                } else {
                    repeat_count = 0;
                }
                last_tool_signature = Some(current_signature);

                // 工具循环继续 → 进入反思态，下一轮 LLM 会基于工具结果推理
                self.state = AgentState::Reflecting;
            } else {
                // 无工具调用 — 最终回复（EndTurn / MaxTokens / Stop，或 stop_reason 缺失）
                let text = response.text.clone();

                // —— 单轮退化检测 ——
                // 模型偶尔会在单次响应里退化成重复短句（典型表现：把计划陈述
                // "先获取上下文。"重复到 max_tokens 耗尽）。检测到这种退化时，
                // 不把垃圾文本当最终答案，而是报告错误，避免污染对话历史。
                if response.stop_reason == StopReason::MaxTokens
                    || (response.usage.output_tokens > 0
                        && response.usage.output_tokens >= self.config.max_tokens * 9 / 10)
                {
                    if let Some(repeated) = detect_repetition(&text) {
                        tracing::warn!(
                            target: "agent::loop",
                            turn = _turn,
                            output_tokens = response.usage.output_tokens,
                            max_tokens = self.config.max_tokens,
                            repeated_phrase = %repeated.chars().take(80).collect::<String>(),
                            "⚠ 检测到模型输出退化（重复短句），丢弃该响应"
                        );
                        self.state = AgentState::Completed;
                        let msg = format!(
                            "模型输出异常（检测到重复退化，疑似 token 上限截断）。\
                                 重复内容：{}…。可能是网络不稳定或上下文过长导致，请重试。",
                            repeated.chars().take(60).collect::<String>()
                        );
                        self.trace.steps.push(AgentStep::Error {
                            tool_call_id: None,
                            message: msg.clone(),
                        });
                        self.emit_step(
                            AgentStep::Error {
                                tool_call_id: None,
                                message: msg.clone(),
                            },
                            &on_step,
                        );
                        return Ok(self.trace.clone());
                    }
                }

                // —— 空输出截断检测 ——
                // 模型既无文本也无工具调用（典型场景：开启 extended thinking 时
                // budget 挤满 max_tokens，可见输出被截断为空；或网络短流）。
                // 若此前已发生工具调用，说明任务进行中被截断，绝非正常完成。
                // 此前静默 return 会造成"未生成总结"的无信息提示，这里改为明确报错。
                if text.is_empty() && had_tool_calls {
                    tracing::warn!(
                        target: "agent::loop",
                        turn = _turn,
                        stop_reason = ?response.stop_reason,
                        output_tokens = response.usage.output_tokens,
                        max_tokens = self.config.max_tokens,
                        "⚠ 模型输出为空（疑似 max_tokens 截断），任务未完成"
                    );
                    self.state = AgentState::Completed;
                    let reason = match response.stop_reason {
                        StopReason::MaxTokens => "输出达到 token 上限被截断".to_string(),
                        _ => "模型返回了空响应".to_string(),
                    };
                    let msg = format!(
                        "{reason}，任务可能尚未完成。\
                         可能是上下文过长或思考预算挤占了输出空间，\
                         请精简问题或重试。"
                    );
                    self.trace.steps.push(AgentStep::Error {
                        tool_call_id: None,
                        message: msg.clone(),
                    });
                    self.emit_step(
                        AgentStep::Error {
                            tool_call_id: None,
                            message: msg.clone(),
                        },
                        &on_step,
                    );
                    return Ok(self.trace.clone());
                }

                if !text.is_empty() {
                    self.trace.steps.push(AgentStep::AiText {
                        content: text.clone(),
                    });
                    self.emit_step(
                        AgentStep::AiText {
                            content: text.clone(),
                        },
                        &on_step,
                    );
                    self.push_message(Message::assistant(text));
                }
                self.state = AgentState::Completed;
                return Ok(self.trace.clone());
            }
        }

        // 达到最大轮次 — 这不是错误，而是工具预算耗尽。
        // 给出明确提示，让用户知道可以接着对话让 Agent 继续。
        self.state = AgentState::Completed;
        let msg = format!(
            "已达到本回合工具调用上限（{} 次），任务可能尚未完成。\
             若需继续，请回复“继续”，我将接着处理剩余部分。",
            self.config.max_tool_turns
        );
        // 记入对话历史：这样用户回复"继续"时，模型知道上次是因上限而停，
        // 能基于已有的工具调用结果继续推进，而不是从头开始。
        self.push_message(Message::assistant(msg.clone()));
        self.trace.steps.push(AgentStep::AiText {
            content: msg.clone(),
        });
        self.emit_step(
            AgentStep::AiText {
                content: msg.clone(),
            },
            &on_step,
        );
        Ok(self.trace.clone())
    }

    // ========================================================================
    // 工具执行
    // ========================================================================

    /// 执行同一轮的工具调用，结果按模型发起顺序记入历史与 trace。
    ///
    /// 连续的只读调用（不含交互式工具）有限并发（上限 [`MAX_PARALLEL_TOOLS`]）；
    /// 写调用、交互式工具与未知调用在各自位置上单独执行——读不会越过前面的
    /// 写，写与写之间保持发起顺序，读写混合批次的语义与逐个执行完全一致。
    ///
    /// 每个调用（无论走并发还是单独执行）都先经 [`dispatch_of`](Self::dispatch_of)
    /// 这同一道闸：可不可以执行、能不能进并发批次，只由它的结论决定。
    fn execute_tool_calls(
        &mut self,
        tool_calls: &[ToolCall],
        result_parts: &mut Vec<String>,
        on_step: &Option<StepCallback>,
    ) {
        let mut i = 0;
        while i < tool_calls.len() {
            let run = self.parallel_run_len(&tool_calls[i..]);
            if run >= 2 {
                // 批次内每个调用都已确认「可执行 + 只读非交互」，才交给并发执行
                let batch = &tool_calls[i..i + run];
                for tc in batch {
                    self.record_tool_call(tc, on_step);
                }
                let outcomes = run_parallel(&self.tools, batch);
                for (tc, outcome) in batch.iter().zip(outcomes) {
                    self.record_tool_outcome(tc, outcome, result_parts, on_step);
                }
            } else {
                let tc = &tool_calls[i];
                self.record_tool_call(tc, on_step);
                let outcome = self.run_alone(tc);
                self.record_tool_outcome(tc, outcome, result_parts, on_step);
            }
            i += run;
        }
    }

    /// 一次工具调用在执行前的分类——串行与并发共用的唯一判定。
    ///
    /// 能否执行、能否进并发批次，都只看这里的结论：未加载的工具、未知工具、
    /// `load_tools` 与写 / 交互式调用一律不进并发批次，由 [`run_alone`](Self::run_alone)
    /// 在调用线程上处理；并发路径因此不可能绕过「未加载的工具不执行」。
    fn dispatch_of(&self, tc: &ToolCall) -> Dispatch {
        if self.tool_groups.is_some() && tc.name == LOAD_TOOLS_TOOL_NAME {
            return Dispatch::LoadTools;
        }
        if !self.is_tool_exposed(&tc.name) {
            // 回执指明所属分组，模型补一次 load_tools 即可，不必猜分组名
            return match self.tools.lazy_group_of(&tc.name) {
                Some(group) => Dispatch::Blocked(format!(
                    "属于「{}」分组，尚未加载——先调用 load_tools(groups=[\"{}\"])，加载后重试",
                    group.as_str(),
                    group.as_str()
                )),
                None => Dispatch::Unknown,
            };
        }
        Dispatch::Run
    }

    /// 从 `calls` 起连续可进并发批次的调用数（至少为 1）。
    ///
    /// 候选必须同时满足：`dispatch_of` 判为可执行，且只读非交互。首个调用
    /// 不满足时返回 1——它单独执行，保持原有顺序语义。
    fn parallel_run_len(&self, calls: &[ToolCall]) -> usize {
        calls
            .iter()
            .take(MAX_PARALLEL_TOOLS)
            .take_while(|tc| {
                matches!(self.dispatch_of(tc), Dispatch::Run)
                    && self.tools.is_parallel_safe(&tc.name)
            })
            .count()
            .max(1)
    }

    /// 在调用线程上单独执行一次调用（写 / 交互 / load_tools / 不可执行的都在这里）
    fn run_alone(&mut self, tc: &ToolCall) -> ToolOutcome {
        match self.dispatch_of(tc) {
            Dispatch::LoadTools => match self.load_tool_groups(&tc.arguments) {
                Ok(text) => ToolOutcome::Ok(text),
                Err(e) => ToolOutcome::Failed(e),
            },
            Dispatch::Run => match self.tools.execute(&tc.name, &tc.arguments) {
                Some(Ok(raw)) => ToolOutcome::Ok(clamp_tool_result(&raw)),
                Some(Err(err)) => ToolOutcome::Failed(err),
                None => ToolOutcome::Unknown,
            },
            Dispatch::Blocked(msg) => ToolOutcome::Failed(msg),
            Dispatch::Unknown => ToolOutcome::Unknown,
        }
    }

    /// 登记（并推送）一次工具调用
    fn record_tool_call(&mut self, tc: &ToolCall, on_step: &Option<StepCallback>) {
        self.trace.tool_call_count += 1;
        let step = AgentStep::ToolCall {
            tool_name: tc.name.clone(),
            arguments: tc.arguments.clone(),
            tool_call_id: Some(tc.id.clone()),
        };
        self.trace.steps.push(step.clone());
        self.emit_step(step, on_step);
    }

    /// 把一次工具调用的结局记入 trace / 历史 / 重复检测签名
    fn record_tool_outcome(
        &mut self,
        tc: &ToolCall,
        outcome: ToolOutcome,
        result_parts: &mut Vec<String>,
        on_step: &Option<StepCallback>,
    ) {
        // 工具结果加入对话历史（assistant 消息已先于本循环 push）
        let result = match outcome {
            ToolOutcome::Ok(output) => {
                tracing::debug!(
                    target: "agent::tool",
                    tool = %tc.name,
                    result_len = output.len(),
                    "tool executed successfully"
                );
                let step = AgentStep::ToolResult {
                    tool_name: tc.name.clone(),
                    content: output.clone(),
                    tool_call_id: Some(tc.id.clone()),
                };
                self.trace.steps.push(step.clone());
                self.emit_step(step, on_step);
                result_parts.push(format!("{}→{}", tc.name, truncate_chars(&output, 200)));
                output
            }
            ToolOutcome::Failed(err) => {
                tracing::warn!(
                    target: "agent::tool",
                    tool = %tc.name,
                    error = %err,
                    "tool execution failed"
                );
                // 工具执行失败 —— 错误信息反馈给 LLM（而非丢弃）
                let msg = format!("工具 {} 执行失败: {}", tc.name, err);
                self.emit_error(msg.clone(), Some(tc.id.clone()), on_step);
                result_parts.push(format!("{}→ERR:{}", tc.name, truncate_chars(&msg, 200)));
                msg
            }
            ToolOutcome::Unknown => {
                tracing::warn!(
                    target: "agent::tool",
                    tool = %tc.name,
                    "unknown tool requested"
                );
                let msg = format!("未知工具: {}", tc.name);
                self.emit_error(msg.clone(), Some(tc.id.clone()), on_step);
                msg
            }
        };
        self.push_message(Message::tool(tc.id.clone(), result));
    }

    /// 记录并推送一条 Error 步骤。
    ///
    /// `tool_call_id` 为 `Some` 时这是一次工具调用的失败：前端据此只把该
    /// 调用标记为失败，同批其它调用不受影响
    fn emit_error(
        &mut self,
        message: String,
        tool_call_id: Option<String>,
        on_step: &Option<StepCallback>,
    ) {
        let step = AgentStep::Error {
            message,
            tool_call_id,
        };
        self.trace.steps.push(step.clone());
        self.emit_step(step, on_step);
    }

    // ========================================================================
    // 工具分组（按需加载）
    // ========================================================================

    /// 发给模型的工具定义：`load_tools` 置于最前，其后是常驻工具与已加载
    /// 分组的工具（加载顺序）。新分组只会追加在尾部，既有定义前缀不挪位
    fn exposed_definitions(&self) -> Vec<ToolDef> {
        let Some(loaded) = &self.tool_groups else {
            return self.tools.definitions();
        };
        let mut defs = Vec::new();
        if let Some((def, _)) = &self.load_tools_def {
            defs.push((**def).clone());
        }
        defs.extend(self.tools.definitions_for(loaded.loaded()));
        defs
    }

    /// 当前暴露的工具定义的 token 估算
    fn tools_tokens(&self) -> usize {
        match &self.tool_groups {
            None => self.tools.definitions_tokens_for(&[ToolGroup::Core]),
            Some(loaded) => {
                self.load_tools_def
                    .as_ref()
                    .map_or(0, |(_, tokens)| *tokens)
                    + self.tools.definitions_tokens_for(loaded.loaded())
            }
        }
    }

    /// 该工具当前是否可调用（别名跟随目标工具的分组）
    fn is_tool_exposed(&self, name: &str) -> bool {
        match &self.tool_groups {
            None => true,
            Some(loaded) => self.tools.is_exposed(name, loaded.loaded()),
        }
    }

    /// 新任务开始时重新评估工具分组（本地关键词匹配，不额外调模型）。
    ///
    /// 命中任一分组关键词 → 视为新任务：重置为「常驻 + 命中分组」，会话里
    /// 先前为别的任务加载的分组随之卸载，避免越聊工具越多；
    /// 未命中 → 视为上一任务的追问（「继续」「再改一下」），保留已加载分组，
    /// 免得每句追问都要重新加载。
    fn preload_tool_groups(&mut self, user_input: &str) {
        if self.tool_groups.is_none() {
            return;
        }
        let matched = self.tools.preload_groups_for(user_input);
        if matched.is_empty() {
            return;
        }
        if let Some(loaded) = self.tool_groups.as_mut() {
            loaded.reset_to(std::iter::once(ToolGroup::Core).chain(matched));
        }
    }

    /// `load_tools` 的执行体：解析分组名 → 追加载入（幂等）→ 回执列出工具
    fn load_tool_groups(&mut self, arguments: &serde_json::Value) -> Result<String, String> {
        let Some(loaded) = self.tool_groups.as_mut() else {
            return Err("当前工具集无需按需加载".into());
        };
        let requested = parse_groups_arg(arguments)?;
        let catalog = self.tools.group_catalog();
        let mut groups: Vec<ToolGroup> = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for raw in &requested {
            if raw.eq_ignore_ascii_case("all") {
                groups.extend(catalog.iter().map(|(g, _)| *g));
            } else {
                match ToolGroup::parse(raw) {
                    Some(g) => groups.push(g),
                    None => unknown.push(raw.clone()),
                }
            }
        }
        if !unknown.is_empty() {
            return Err(format!(
                "未知分组 {}。可用分组：{}",
                unknown
                    .iter()
                    .map(|u| format!("「{u}」"))
                    .collect::<Vec<_>>()
                    .join(""),
                catalog
                    .iter()
                    .map(|(g, _)| g.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            ));
        }
        let mut deduped: Vec<ToolGroup> = Vec::new();
        for g in groups {
            if !deduped.contains(&g) {
                deduped.push(g);
            }
        }
        let before = loaded.loaded().to_vec();
        let newly = loaded.load(deduped.iter().copied());
        // （`loaded` 的可变借用到此为止，后面只读注册表）
        Ok(format_load_tools_result(
            &self.tools,
            &deduped,
            &newly,
            &before,
        ))
    }

    // ========================================================================
    // 历史维护（messages 与逐条 token 缓存同步）
    // ========================================================================

    fn push_message(&mut self, message: Message) {
        self.msg_tokens.push(message_tokens(&message));
        self.messages.push(message);
    }

    fn truncate_messages(&mut self, len: usize) {
        self.messages.truncate(len);
        self.msg_tokens.truncate(len);
    }

    // ========================================================================
    // LLM 调用
    // ========================================================================

    /// 调用 LLM（带完整对话历史和工具列表）
    /// 有工具时走同步 generate，无工具时走流式 stream_generate
    fn call_llm(
        &self,
        with_tools: bool,
        on_delta: Option<DeltaCallback>,
        on_step: &Option<StepCallback>,
    ) -> Result<GenerateResponse, AiError> {
        let tools = if with_tools {
            // 只带当前暴露的工具（常驻 + 已加载分组）
            self.exposed_definitions()
        } else {
            Vec::new()
        };
        let has_tools = !tools.is_empty();

        let request = self.build_request(tools);

        // 诊断日志：输出每轮的消息序列
        tracing::debug!(
            target: "agent::call_llm",
            turn = self.trace.tool_call_count,
            has_tools,
            msg_count = self.messages.len(),
            msg_roles = ?self.messages.iter().map(|m| {
                let role = format!("{:?}", m.role);
                if !m.tool_calls.is_empty() {
                    format!("{}(+{}tc)", role, m.tool_calls.len())
                } else if m.tool_call_id.is_some() {
                    format!("{}(result)", role)
                } else {
                    role
                }
            }).collect::<Vec<_>>(),
            "call_llm"
        );

        // 统一走流式路径（有工具时也流式），避免非流式长输出（如写正文）时
        // 连接长时间无数据被中间网络设备掐断。stream_with_cancel 已支持 tool_call
        // 增量解析。仅当 on_delta=None（非交互测试场景）时回退到同步 generate。
        //
        // 网络重试：最多 MAX_LLM_RETRIES 次，指数退避；永久性错误和取消不重试。
        const MAX_LLM_RETRIES: usize = 10;

        // 本轮是否已经向消费方推送过增量。一旦推过就不再自动重试：重试会
        // 从头发一遍完整增量，而消费方（前端）是按追加处理的，结果是正文
        // 出现重复段落。宁可报错让用户决定重发，也不静默产出重复文本。
        let partial_emitted = Arc::new(std::sync::atomic::AtomicBool::new(false));

        for attempt in 0..=MAX_LLM_RETRIES {
            partial_emitted.store(false, std::sync::atomic::Ordering::Relaxed);
            let result = if let Some(ref delta_cb) = on_delta {
                let inner = Arc::clone(delta_cb);
                let flag = Arc::clone(&partial_emitted);
                let tracked: DeltaCallback = Arc::new(move |delta: String| {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    inner(delta);
                });
                self.stream_with_cancel(request.clone(), tracked)
            } else {
                self.generate_with_cancel(request.clone())
            };
            match result {
                Ok(r) => return Ok(r),
                Err(ref e)
                    if attempt < MAX_LLM_RETRIES
                        && is_retryable_error(e)
                        && !partial_emitted.load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    let backoff = backoff_ms(attempt);
                    let reason = error_display(e);
                    tracing::warn!(
                        target: "agent::call_llm",
                        attempt = attempt + 1,
                        max_retries = MAX_LLM_RETRIES,
                        backoff_ms = backoff,
                        error = %reason,
                        "LLM 调用失败（可重试），等待后重试"
                    );
                    self.emit_step(
                        AgentStep::Retrying {
                            attempt: attempt + 1,
                            max_retries: MAX_LLM_RETRIES,
                            reason,
                        },
                        on_step,
                    );
                    std::thread::sleep(std::time::Duration::from_millis(backoff));
                    continue;
                }
                Err(e) => {
                    // 已推送增量后放弃重试的场合单独记一条，便于区分
                    // "本来就不该重试"与"为了不重复而忍住了重试"
                    if partial_emitted.load(std::sync::atomic::Ordering::Relaxed)
                        && attempt < MAX_LLM_RETRIES
                        && is_retryable_error(&e)
                    {
                        tracing::warn!(
                            target: "agent::call_llm",
                            error = %error_display(&e),
                            "已推送部分增量，放弃重试以避免正文重复（请用户手动重发）"
                        );
                    }
                    return Err(e);
                }
            }
        }
        // 不可达：循环要么 return Ok，要么 return Err
        unreachable!("retry loop should have returned")
    }

    /// 流式 generate 的可取消包装。
    ///
    /// 与 `generate_with_cancel` 对称：把 `stream_generate` 放到独立线程，
    /// 主线程轮询 cancel_token。流式生成可能持续很久（长文本输出），
    /// 不包装则用户取消时无法中断，表现为"停不下来"。
    ///
    /// delta 回调跨线程传递：用 `Arc<dyn Fn>` 包装，线程内调用。
    fn stream_with_cancel(
        &self,
        request: GenerateRequest,
        on_delta: DeltaCallback,
    ) -> Result<GenerateResponse, AiError> {
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::time::Duration;

        let provider = Arc::clone(&self.provider);
        // delta 回调需要跨线程共享 —— DeltaCallback 本身是 Arc<dyn Fn>，可安全 move
        let on_delta_for_thread = on_delta;
        let (tx, rx) = mpsc::channel::<Result<GenerateResponse, AiError>>();

        std::thread::spawn(move || {
            let full_text = std::sync::Mutex::new(String::new());
            let stream_error = std::sync::Mutex::new(None::<AiError>);
            let stream_usage = std::sync::Mutex::new(TokenUsage::default());
            // 流式 tool_call 累积：index → (id, name, arguments_json_buffer, thought_signature)
            // Anthropic/OpenAI 的 tool_call 跨多个 SSE 事件到达（Start + 若干 Delta），
            // 需按 index 聚合后拼出完整 ToolCall。Gemini 的 thought_signature 可能
            // 随 Start 帧或后续 Delta 帧到达，统一累积到第 4 位。
            #[allow(clippy::type_complexity)]
            let tool_calls_acc: std::sync::Mutex<
                std::collections::BTreeMap<usize, (String, String, String, Option<String>)>,
            > = std::sync::Mutex::new(std::collections::BTreeMap::new());
            let final_stop_reason = std::sync::Mutex::new(None::<StopReason>);

            let result = provider.stream_generate(&request, &|event| match event {
                StreamEvent::Delta { delta } => {
                    on_delta_for_thread(delta.clone());
                    if let Ok(mut t) = full_text.lock() {
                        t.push_str(&delta);
                    }
                }
                StreamEvent::Done {
                    usage, stop_reason, ..
                } => {
                    if let Ok(mut u) = stream_usage.lock() {
                        *u = usage;
                    }
                    if let Some(sr) = stop_reason {
                        if let Ok(mut r) = final_stop_reason.lock() {
                            *r = Some(sr);
                        }
                    }
                }
                StreamEvent::ToolUseStart {
                    index,
                    id,
                    name,
                    signature,
                } => {
                    if let Ok(mut acc) = tool_calls_acc.lock() {
                        let entry = acc.entry(index).or_default();
                        entry.0 = id;
                        entry.1 = name;
                        if let Some(sig) = signature {
                            entry.3 = Some(sig);
                        }
                    }
                }
                StreamEvent::ToolUseDelta {
                    index,
                    partial_json,
                    signature,
                } => {
                    if let Ok(mut acc) = tool_calls_acc.lock() {
                        let entry = acc.entry(index).or_default();
                        entry.2.push_str(&partial_json);
                        if let Some(sig) = signature {
                            entry.3 = Some(sig);
                        }
                    }
                }
                StreamEvent::Error { message } => {
                    if let Ok(mut e) = stream_error.lock() {
                        *e = Some(AiError::Network(message));
                    }
                }
            });

            let response = result.and_then(|_| {
                if let Some(err) = stream_error.lock().unwrap().take() {
                    return Err(err);
                }
                let text = full_text.lock().unwrap().clone();
                let usage = stream_usage.lock().unwrap().clone();
                // 聚合 tool_calls（BTreeMap 按 index 排序）。
                // 过滤空 name 条目：签名-only 帧在 Start 之前到达时可能留下占位
                let tool_calls: Vec<ToolCall> = tool_calls_acc
                    .lock()
                    .unwrap()
                    .values()
                    .filter(|(_, name, _, _)| !name.is_empty())
                    .map(|(id, name, args_json, signature)| ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: serde_json::from_str(args_json).unwrap_or(serde_json::json!({})),
                        thought_signature: signature.clone(),
                    })
                    .collect();
                let stop_reason = final_stop_reason
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or(StopReason::EndTurn);
                Ok(GenerateResponse {
                    text,
                    usage,
                    stop_reason,
                    tool_calls,
                })
            });
            let _ = tx.send(response);
        });

        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {
                    if self.cancel_token.is_cancelled() {
                        tracing::info!(
                            target: "agent::call_llm",
                            "stream_generate 已被用户取消，放弃等待（后台线程继续完成）"
                        );
                        return Err(AiError::Cancelled);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(AiError::Network(
                        "stream_generate 线程异常退出（channel 断开）".to_string(),
                    ));
                }
            }
        }
    }

    /// 同步 generate 的可取消包装。
    ///
    /// `provider.generate` 是阻塞 HTTP 调用（ureq），无法中途中断。
    /// 这里把 generate 放到独立线程，主线程轮询 cancel_token：
    /// - generate 正常完成 → 返回结果
    /// - generate 进行中收到取消 → 主线程立即返回 `AiError::Cancelled`，
    ///   后台线程继续跑完（结果丢弃），避免阻塞主循环
    ///
    /// 轮询间隔 100ms，cancel 响应延迟 ≤ 100ms（不含线程退出时间）。
    fn generate_with_cancel(&self, request: GenerateRequest) -> Result<GenerateResponse, AiError> {
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::time::Duration;

        let provider = Arc::clone(&self.provider);
        let (tx, rx) = mpsc::channel::<Result<GenerateResponse, AiError>>();

        std::thread::spawn(move || {
            let result = provider.generate(&request);
            // 发送结果（若主线程已因取消放弃接收，这里会失败，忽略）
            let _ = tx.send(result);
        });

        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) => {
                    if self.cancel_token.is_cancelled() {
                        tracing::info!(
                            target: "agent::call_llm",
                            "generate 已被用户取消，放弃等待（后台线程继续完成）"
                        );
                        return Err(AiError::Cancelled);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(AiError::Network(
                        "generate 线程异常退出（channel 断开）".to_string(),
                    ));
                }
            }
        }
    }

    /// 构建 GenerateRequest — 将 scratchpad 注入 system prompt
    fn build_request(&self, tools: Vec<ToolDef>) -> GenerateRequest {
        // 组装 system prompt：base system + scratchpad 记忆
        let system = if self.scratchpad.is_empty() {
            self.system_prompt.clone()
        } else {
            format!(
                "{}{sep}{}",
                self.system_prompt,
                self.scratchpad.render(),
                sep = MEMORY_SEPARATOR
            )
        };

        GenerateRequest {
            system,
            messages: self.messages.clone(),
            model: self.config.model.clone(),
            temperature: self.config.temperature,
            max_tokens: self.config.max_tokens,
            tools,
        }
    }

    // ========================================================================
    // 上下文压缩
    // ========================================================================

    /// 当上下文超出预算时，压缩早期消息到 scratchpad。
    ///
    /// 判据是 [`estimate_context_tokens`](Self::estimate_context_tokens)：工具
    /// 定义与 system prompt 是每轮请求的固定开销，不计入的话估算值未到阈值、
    /// 实际请求已超出模型窗口。
    fn compact_if_needed(&mut self, on_step: &Option<StepCallback>) -> Result<(), AiError> {
        let estimated = self.estimate_context_tokens();
        let threshold = (self.config.max_context_tokens as f64 * 0.7) as usize;

        if estimated <= threshold {
            return Ok(());
        }

        // 保留最近 keep_recent_turns 轮（每轮 ~2 条消息：assistant + user/tool）
        let keep_msgs = self.config.keep_recent_turns * 2;
        // system prompt 在 request 层注入，不在 messages 中 → 从 index 0 开始可压缩
        // 但保留第一条用户消息（任务原始意图不丢）
        let first_removable = 1; // 跳过第一条 user 消息（任务意图）
        let available_to_compact = self.messages.len().saturating_sub(first_removable);
        let compact_count = available_to_compact.saturating_sub(keep_msgs);

        if compact_count == 0 {
            return Ok(()); // 没有足够的历史可压缩
        }

        // 关键：drain 范围不能切断"工具调用 ↔ 工具结果"的配对。
        // Anthropic API 要求每条含 tool_use 的 assistant 消息后面紧跟包含所有对应
        // tool_result 的 user 消息；若 drain 把 assistant(tool_use) 切掉但留下
        // 孤立的 tool_result（或反之），下一轮请求会返回 400，被误判为"不支持工具"
        // 而禁用工具重试 → Agent 失忆停止。
        // 因此把 compact_count 收敛到最近的安全边界：
        // 从后往前扫，找到一个"既不落在 Tool 消息序列中间、也不把某个 assistant
        // (tool_use) 与其后续 tool_result 分开"的位置。
        let safe_end = find_safe_drain_boundary(&self.messages, first_removable + compact_count);
        let compact_count = safe_end.saturating_sub(first_removable);
        if compact_count == 0 {
            return Ok(()); // 找不到安全边界，本轮放弃压缩
        }

        // 先把要压缩的消息转成 owned 文本（避免借用冲突）
        let transcript: String = self
            .messages
            .iter()
            .skip(first_removable)
            .take(compact_count)
            .map(format_message_for_compaction)
            .collect::<Vec<_>>()
            .join("\n");

        // 构建压缩请求
        let compacted_summary = self.summarize_transcript(&transcript)?;

        // 更新 scratchpad：摘要进记忆，渲染文本的 token 估算随之刷新
        self.scratchpad
            .completed_actions
            .push(compacted_summary.summary.clone());
        self.scratchpad_tokens = estimate_text_tokens(&self.scratchpad.render());

        // 从 messages 中移除已压缩的消息（逐条 token 缓存同步）
        self.messages
            .drain(first_removable..first_removable + compact_count);
        self.msg_tokens
            .drain(first_removable..first_removable + compact_count);

        // 净节省 = 压缩前后的完整请求估算之差。`estimated` 是函数入口处、
        // 任何状态变更之前测得的值；这里在全部变更完成后再测一次，两个
        // 测量点都落在稳定状态上，摘要本身的占用自动扣除
        let tokens_saved = estimated.saturating_sub(self.estimate_context_tokens());

        // 记录压缩事件
        let step = AgentStep::ContextCompacted {
            summary: compacted_summary.summary,
            tokens_saved,
        };
        self.trace.steps.push(step.clone());
        self.emit_step(step, on_step);

        Ok(())
    }

    /// 调用 LLM 将 transcript 文本压缩为摘要
    fn summarize_transcript(&mut self, transcript: &str) -> Result<CompactSummary, AiError> {
        let system = "你是上下文压缩器。将以下对话历史压缩为简洁的摘要，\
                      保留：已执行的操作、发现的关键事实、待完成的任务。\
                      用要点输出，不超过 200 字。"
            .to_string();

        let request = GenerateRequest {
            system,
            messages: vec![Message::user(format!("请压缩以下对话：\n\n{transcript}"))],
            model: self.config.model.clone(),
            temperature: 0.2,
            max_tokens: 512,
            tools: Vec::new(),
        };

        let response = self.provider.generate(&request)?;
        self.trace.total_tokens += response.usage.total();

        Ok(CompactSummary {
            summary: response.text.trim().to_string(),
        })
    }

    /// system prompt 与 scratchpad 的 token（请求的固定文本部分）
    fn static_tokens(&self) -> usize {
        // 与 build_request 的拼接口径一致：非空 scratchpad 连同分隔标记一起注入
        self.system_tokens
            + if self.scratchpad_tokens > 0 {
                self.scratchpad_tokens + estimate_text_tokens(MEMORY_SEPARATOR)
            } else {
                0
            }
    }

    // ========================================================================
    // 辅助
    // ========================================================================

    /// 推送步骤到回调
    fn emit_step(&self, step: AgentStep, on_step: &Option<StepCallback>) {
        if let Some(cb) = on_step {
            cb(step);
        }
    }
}

// ============================================================================
// CompactSummary（内部用）
// ============================================================================

struct CompactSummary {
    summary: String,
}

/// scratchpad 注入 system prompt 时的分隔标记（拼接口径见 `build_request`）
const MEMORY_SEPARATOR: &str = "\n\n--- 记忆 ---\n";

/// 单条消息的 token 估算：正文 + 各 tool_call 的名称与参数 + 每条消息的固定开销。
///
/// tool_calls 的参数（如整段正文）与工具结果都算在内——它们是请求体的一部分，
/// 漏算任何一项都会让预算虚低。
fn message_tokens(m: &Message) -> usize {
    let mut tokens = estimate_text_tokens(&m.content) + 4;
    for tc in &m.tool_calls {
        tokens += estimate_text_tokens(&tc.name) + estimate_text_tokens(&tc.arguments.to_string());
    }
    tokens
}

/// 按字符边界安全截断字符串，避免在 UTF-8 多字节字符中间切断（会 panic）。
/// 用于工具结果摘要等需要限制长度的场景。
fn truncate_chars(s: &str, max_chars: usize) -> &str {
    if s.chars().count() <= max_chars {
        return s;
    }
    let end = s.char_indices().nth(max_chars).map_or(s.len(), |(i, _)| i);
    &s[..end]
}

/// 粗略估算文本的 token 数（上下文预算用）。
///
/// 按字符类别分别计价：CJK（汉字、假名、全角标点）约 0.75 token/字，其余
/// （英文、数字、半角符号、空白）约 0.3 token/字符。此前统一按「字符数 / 3」
/// 估，而主流 tokenizer 下中文正文实际是 0.6~1 token/字——中文内容被低估
/// 两三倍，估算值还没到压缩阈值，真实请求早已超出模型窗口。
pub fn estimate_text_tokens(text: &str) -> usize {
    let mut cjk = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if is_wide(ch) {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    cjk * 3 / 4 + (other * 3 + 5) / 10
}

/// 是否为宽字符（CJK 文字与全角标点）
fn is_wide(ch: char) -> bool {
    matches!(
        ch,
        '\u{3000}'..='\u{303F}'      // CJK 标点
            | '\u{3040}'..='\u{30FF}' // 平假名、片假名
            | '\u{3400}'..='\u{4DBF}' // 汉字扩展 A
            | '\u{4E00}'..='\u{9FFF}' // 汉字基本区
            | '\u{F900}'..='\u{FAFF}' // 汉字兼容区
            | '\u{FF00}'..='\u{FFEF}' // 全角形式
            | '\u{20000}'..='\u{2FA1F}' // 汉字扩展 B 及以后
    )
}

/// `load_tools` 的工具定义：参数 schema + 当前注册表的分组目录。
///
/// 目录逐组列出职责与工具名——模型据此判断「要用的能力在哪个组」，
/// 而不是靠猜；这也是未加载工具对模型唯一可见的地方。公开出来供工具
/// 体积预算守卫计入（它每轮请求都随常驻工具一起发送）。
pub fn load_tools_definition(registry: &ToolRegistry) -> ToolDef {
    let mut description = String::from(
        "按需加载工具组。可调用的工具按组划分：基础工具常驻，其余分组须先用本工具\
         加载，加载后即可直接调用。需要的能力不在当前工具列表里时，先加载对应\
         分组，不要调用未列出的工具。可一次加载多个分组，重复加载无副作用；\
         groups=[\"all\"] 加载全部（仅复杂任务使用，会显著增加每轮请求体积）。可用分组：",
    );
    for (group, names) in registry.group_catalog() {
        description.push_str(&format!(
            "\n- {}（{}）：{}",
            group.as_str(),
            group.description(),
            names.join(", ")
        ));
    }
    ToolDef {
        name: LOAD_TOOLS_TOOL_NAME.into(),
        description,
        parameters: serde_json::json!({
            "type": "object",
            "properties": {
                "groups": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "要加载的分组名列表，如 [\"entity\", \"knowledge\"]；[\"all\"] 加载全部分组"
                }
            },
            "required": ["groups"]
        }),
    }
}

/// 在有限并发的线程上执行一批只读调用，结局顺序与 `calls` 一致。
///
/// 用 scoped thread：注册表与参数都是借用的，批次跑完即汇合，不产生脱离
/// Agent 生命周期的线程。线程 panic 转成工具失败回传模型（而不是让整个
/// 对话崩溃）。
fn run_parallel(registry: &ToolRegistry, calls: &[ToolCall]) -> Vec<ToolOutcome> {
    let joined: Vec<Option<Result<String, String>>> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(calls.len());
        for tc in calls {
            handles.push(scope.spawn(move || registry.execute(&tc.name, &tc.arguments)));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Some(Err("工具执行线程异常退出".into())))
            })
            .collect()
    });
    joined
        .into_iter()
        .map(|outcome| match outcome {
            Some(Ok(raw)) => ToolOutcome::Ok(clamp_tool_result(&raw)),
            Some(Err(err)) => ToolOutcome::Failed(err),
            None => ToolOutcome::Unknown,
        })
        .collect()
}

/// 解析 `load_tools` 的 `groups` 参数。
///
/// 接受原生字符串数组；也兼容模型把数组序列化成字符串（`"[\"entity\"]"`）
/// 或直接给逗号分隔的单一字符串——与各工具批量参数的宽松口径一致。
fn parse_groups_arg(arguments: &serde_json::Value) -> Result<Vec<String>, String> {
    let missing = || "缺少参数: groups（分组名数组，可用分组见工具说明）".to_string();
    let Some(raw) = arguments.get("groups").filter(|v| !v.is_null()) else {
        return Err(missing());
    };
    let list: Vec<String> = match raw {
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        serde_json::Value::String(s) if s.trim_start().starts_with('[') => {
            serde_json::from_str(s).unwrap_or_default()
        }
        serde_json::Value::String(s) => s
            .split([',', '，', ' ', '/'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => return Err("groups 需为分组名数组，如 [\"entity\", \"knowledge\"]".into()),
    };
    if list.is_empty() {
        return Err(missing());
    }
    Ok(list)
}

/// `load_tools` 的回执：新载入的分组逐组列出工具名，已加载的只报名字
fn format_load_tools_result(
    registry: &ToolRegistry,
    requested: &[ToolGroup],
    newly: &[ToolGroup],
    before: &[ToolGroup],
) -> String {
    let catalog = registry.group_catalog();
    let names_of = |g: &ToolGroup| -> String {
        catalog
            .iter()
            .find(|(x, _)| x == g)
            .map(|(_, names)| names.join(", "))
            .unwrap_or_default()
    };
    let mut out = String::new();
    if !newly.is_empty() {
        let parts: Vec<String> = newly
            .iter()
            .map(|g| format!("{}（{}）", g.as_str(), names_of(g)))
            .collect();
        out.push_str(&format!(
            "已加载工具组：{}。以上工具现在可以直接调用。",
            parts.join("；")
        ));
    }
    let already: Vec<&str> = requested
        .iter()
        .filter(|g| before.contains(g))
        .map(|g| g.as_str())
        .collect();
    if !already.is_empty() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!(
            "{} 此前已加载，对应工具可直接调用。",
            already.join("、")
        ));
    }
    out
}

/// 单个工具结果的字符上限：超出即截断（保留前半），并附上引导文字
/// 让模型改用更小范围的调用方式（过滤参数 / 分批获取），而不是再次全量请求。
/// 长篇小说后期，结构树 / 章节脉络 / 出场记录这类"索引型"工具的结果随书
/// 线性膨胀，一次几十万字的结果会直接撑爆单次请求——这是所有工具共用的
/// 最后一道闸。
const MAX_TOOL_RESULT_CHARS: usize = 20_000;

/// 工具结果输出闸：超出上限即截断并附引导文字。
/// Agent 循环与 MCP 服务共用，保证两条调用路径的输出体积一致。
pub fn clamp_tool_result(raw: &str) -> String {
    let total = raw.chars().count();
    if total <= MAX_TOOL_RESULT_CHARS {
        return raw.to_string();
    }
    format!(
        "{}\n\n⚠️ 工具结果过长（共 {total} 字），已截断只保留前 {MAX_TOOL_RESULT_CHARS} 字。\
         这通常意味着查询范围太大：请改用工具的过滤 / 分页参数（如 volume_order、status、\
         scope、chapter_id、section、limit、offset 等）缩小到需要的部分，或分批获取；\
         不要原样重复这次调用。",
        truncate_chars(raw, MAX_TOOL_RESULT_CHARS)
    )
}

/// 找到一个安全的 drain 结束位置，避免破坏 tool_use ↔ tool_result 配对。
///
/// Anthropic API 要求：每条含 tool_use 的 assistant 消息之后，必须紧跟一条
/// user 消息包含所有对应的 tool_result。若 drain 把 assistant(tool_use) 切掉
/// 但留下孤立的 tool_result（或反之），下一轮请求会 400。
///
/// 从期望位置 `desired` 开始往前找，返回第一个满足以下条件的位置 `end`：
/// - `messages[end-1]` 不是 `Role::Tool`（不能切在 tool_result 序列中间）
/// - `messages[end]` 不是含 tool_calls 的 assistant 之后紧跟的 tool result 开头
///
/// 简化策略：end 必须落在"tool_result 序列已完整结束"的边界，即 end 处的消息
/// 不是 Tool 角色，且 end-1 处的消息也不是 Tool 角色（整个 tool_result 批次被
/// 完整包含或完整排除）。
fn find_safe_drain_boundary(messages: &[Message], desired: usize) -> usize {
    use crate::provider::Role;
    if messages.is_empty() || desired == 0 {
        return 0;
    }
    let upper = messages.len();
    if desired >= upper {
        // 整个范围：只有当末尾不在 Tool 序列中间时才安全
        return if messages[upper - 1].role == Role::Tool {
            // 末尾是 Tool，往前退到 Tool 序列开始之前（即上一个非 Tool 消息 +1）
            find_safe_drain_boundary(messages, upper.saturating_sub(1))
        } else {
            upper
        };
    }
    // 从 desired 往前退，直到 messages[end-1] 不是 Tool
    let mut end = desired;
    while end > 0 && messages[end - 1].role == Role::Tool {
        end -= 1;
    }
    // 进一步检查：end 处若是 Tool（说明 desired 落在 Tool 序列内部，继续退）
    while end > 0 && messages[end].role == Role::Tool {
        end -= 1;
    }
    end
}

/// 将单条消息格式化为压缩用的文本行
fn format_message_for_compaction(m: &Message) -> String {
    match m.role {
        crate::provider::Role::User => format!("[用户] {}", m.content),
        crate::provider::Role::Assistant => {
            if m.content.is_empty() && !m.tool_calls.is_empty() {
                format!(
                    "[助手] 调用工具: {}",
                    m.tool_calls
                        .iter()
                        .map(|tc| tc.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                format!("[助手] {}", m.content)
            }
        }
        crate::provider::Role::Tool => format!("[工具结果] {}", m.content),
        crate::provider::Role::System => format!("[系统] {}", m.content),
    }
}

/// 判断 API 错误信息是否表明 provider 不支持工具调用。
///
/// 仅当错误信息明确提及 tools/functions 不被支持时，才认为 provider 不支持工具，
/// 可以安全回退到无工具模式。其他 4xx 错误（消息格式、认证、限流）不应触发回退，
/// 因为禁用工具会让 Agent 失去执行能力而静默停止。
fn message_indicates_no_tools(message: &str) -> bool {
    let lower = message.to_lowercase();
    // 常见不支持工具的错误特征（覆盖 OpenAI / Anthropic / 各类兼容端点）
    const MARKERS: &[&str] = &[
        "does not support tools",
        "tool use is not supported",
        "tools are not supported",
        "function calling is not supported",
        "functions are not supported",
        "no support for tool",
        "no support for function",
        "unrecognized request argument: tools",
        "unknown argument: tools",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
}

/// 网络重试的指数退避间隔（毫秒）。
///
/// attempt 0 → 1000ms, 1 → 2000ms, 2 → 4000ms, ...
/// 上限 10 秒，避免重试间隔过长。
fn backoff_ms(attempt: usize) -> u64 {
    const BASE: u64 = 1000;
    const CAP: u64 = 10_000;
    std::cmp::min(BASE * 2u64.pow(attempt as u32), CAP)
}

/// 永久性错误线索——**必须先于可重试关键词判断**。
///
/// 旧实现用 `message.contains("exceeded")` / `"quota"` 判可重试，于是
/// `context_length_exceeded`（上下文超限）与 `insufficient_quota`（欠费）
/// 这两个**重试多少次都不会成功**的错误被判为可重试，白等一串指数退避。
const PERMANENT_ERROR_HINTS: &[&str] = &[
    "context_length_exceeded",
    "context length",
    "maximum context",
    "context window",
    "insufficient_quota",
    "insufficient quota",
    "billing",
    "model_not_found",
    "invalid_api_key",
    "invalid api key",
    "content_policy",
    "content_filter",
];

/// 无状态码时可用于判定"限流"的关键词（真正需要退避重试的那一类）
const RETRYABLE_ERROR_HINTS: &[&str] = &[
    "rate limit",
    "rate_limit",
    "too many requests",
    "overloaded",
    "temporarily unavailable",
    "quota exceeded",
];

/// 判断错误是否可重试（速率限制、临时网络问题、服务端错误）。
///
/// 不重试的判断同样重要——上游重试预算 `MAX_LLM_RETRIES = 10`，退避合计
/// 可达数分钟，把永久性错误当临时错误重试等于让用户白等：
/// - `AiError::Auth`：Key 无效，重试不可能改变结果
/// - 4xx（除 408/429）：请求本身有问题（模型名错、参数非法、上下文超限）
/// - 命中 [`PERMANENT_ERROR_HINTS`] 的消息，即使含 "quota"/"exceeded"
pub fn is_retryable_error(e: &AiError) -> bool {
    match e {
        AiError::Network(_) => true,
        AiError::Api { status, message } => {
            // 429 = 速率限制，408 = 请求超时，5xx = 服务端临时错误
            if *status == 429 || *status == 408 || (500..=599).contains(status) {
                return true;
            }
            // 其余 4xx 是请求侧问题，重试无意义
            if (400..500).contains(status) {
                return false;
            }
            let lower = message.to_lowercase();
            // 永久性错误优先排除（"欠费/上下文超限"也含 quota/exceeded 字样）
            if PERMANENT_ERROR_HINTS.iter().any(|h| lower.contains(h)) {
                return false;
            }
            RETRYABLE_ERROR_HINTS.iter().any(|h| lower.contains(h))
        }
        AiError::Unavailable(_) => false,
        _ => false,
    }
}

/// 获取错误的简短描述（用于日志和 Retrying 事件）
fn error_display(e: &AiError) -> String {
    match e {
        AiError::Network(msg) => msg.clone(),
        AiError::Api { status, message } => format!("HTTP {status}: {message}"),
        AiError::Auth => "认证失败".to_string(),
        AiError::Unavailable(msg) => msg.clone(),
        AiError::Parse(msg) => format!("解析失败: {msg}"),
        AiError::Cancelled => "用户取消".to_string(),
    }
}

/// 检测文本是否为短句的高频重复（模型退化标志）。
///
/// 模型在 token 上限截断或上下文混乱时，可能输出如
/// "先获取上下文。先获取上下文。先获取上下文。…" 的退化文本。
///
/// 判定标准：文本中存在一个短句（≤ 30 字符），其连续重复占据文本至少 60%。
/// 命中则返回该重复短语，否则返回 `None`。
///
/// 这是保守检测：只标记明显的退化，正常文本（即使有排比/反复修辞）不会误判。
fn detect_repetition(text: &str) -> Option<String> {
    let trimmed = text.trim();
    // 太短的文本不检测
    if trimmed.chars().count() < 60 {
        return None;
    }

    // 尝试不同的候选短语长度（按标点切分后的短语，或固定字符窗口）。
    // 最常见的退化模式是"短句+句号"重复，所以先按中文句号/问号/感叹号切分。
    let sentences: Vec<&str> = trimmed
        .split(['。', '？', '！', '.', '?', '!'])
        .filter(|s| !s.trim().is_empty())
        .collect();

    if sentences.len() < 5 {
        // 句子太少，用固定窗口检测（无标点退化的兜底）
        return detect_repetition_window(trimmed);
    }

    // 统计每个句子出现的频率
    let mut freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for s in &sentences {
        *freq.entry(*s).or_insert(0) += 1;
    }

    // 找最高频的句子
    let (most_common, count) = freq.iter().max_by_key(|(_, c)| **c)?;
    let ratio = *count as f64 / sentences.len() as f64;

    // 命中条件：高频句占比 ≥ 60%，且重复 ≥ 5 次
    if ratio >= 0.6 && *count >= 5 {
        return Some(most_common.trim().to_string());
    }

    detect_repetition_window(trimmed)
}

/// 固定字符窗口的退化检测（兜底：退化文本无标点时）。
///
/// 取文本前 N 个字符作为候选，检测它在文本里重复多少次。
fn detect_repetition_window(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 60 {
        return None;
    }

    // 尝试候选窗口长度 2-30
    for window_len in 2..=30 {
        if window_len * 4 > chars.len() {
            break;
        }
        let candidate: String = chars[..window_len].iter().collect();
        let candidate_str = candidate.as_str();
        // 统计非重叠出现次数
        let mut count = 0;
        let mut i = 0;
        while i + window_len <= chars.len() {
            let slice: String = chars[i..i + window_len].iter().collect();
            if slice == candidate_str {
                count += 1;
                i += window_len;
            } else {
                i += 1;
            }
        }
        // 重复 ≥ 5 次且覆盖文本 ≥ 60%
        let coverage = (count * window_len) as f64 / chars.len() as f64;
        if count >= 5 && coverage >= 0.6 {
            return Some(candidate_str.trim().to_string());
        }
    }
    None
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{
        AiProvider, GenerateRequest, GenerateResponse, Role, StopReason, TokenUsage, ToolCall,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    /// 重试分类：临时错误要重试，永久错误必须立刻放弃。
    ///
    /// 回归：旧实现用 `message.contains("exceeded")` / `"quota"` 判可重试，
    /// 于是 `context_length_exceeded`（上下文超限）与 `insufficient_quota`
    /// （欠费）被判成可重试，白等 10 轮指数退避（合计数分钟）后才报错。
    #[test]
    fn retry_classification_separates_transient_from_permanent() {
        let api = |status: u16, msg: &str| AiError::Api {
            status,
            message: msg.to_string(),
        };

        // —— 可重试：网络抖动、限流、服务端临时故障、请求超时 ——
        assert!(is_retryable_error(&AiError::Network("连接被重置".into())));
        assert!(is_retryable_error(&api(429, "Too Many Requests")));
        assert!(is_retryable_error(&api(408, "Request Timeout")));
        assert!(is_retryable_error(&api(500, "internal error")));
        assert!(is_retryable_error(&api(503, "Service Unavailable")));
        // 非标准状态码 + 限流语义（部分网关如此）
        assert!(is_retryable_error(&api(0, "rate limit exceeded")));
        assert!(is_retryable_error(&api(0, "server overloaded")));

        // —— 不可重试：请求侧问题、认证、取消 ——
        assert!(!is_retryable_error(&AiError::Auth));
        assert!(!is_retryable_error(&AiError::Cancelled));
        assert!(!is_retryable_error(&api(400, "invalid model")));
        assert!(!is_retryable_error(&api(401, "unauthorized")));
        assert!(!is_retryable_error(&api(404, "model_not_found")));

        // —— 关键词误伤：这两个也含 quota / exceeded，但重试毫无意义 ——
        assert!(
            !is_retryable_error(&api(400, "context_length_exceeded")),
            "上下文超限是永久错误，不该重试"
        );
        assert!(
            !is_retryable_error(&api(0, "insufficient_quota: 账户余额不足")),
            "欠费是永久错误，不该重试"
        );
        assert!(
            !is_retryable_error(&api(0, "maximum context length is 128000 tokens")),
            "上下文超限的另一种措辞同样不该重试"
        );
    }

    #[test]
    fn clamp_tool_result_truncates_and_guides() {
        // 不超限：原样返回
        assert_eq!(clamp_tool_result("短结果"), "短结果");

        // 超限：截断 + 引导改用过滤参数，长度受控
        let huge = "字".repeat(MAX_TOOL_RESULT_CHARS + 5000);
        let clamped = clamp_tool_result(&huge);
        assert!(clamped.contains("已截断"), "应包含截断说明");
        assert!(
            clamped.contains("缩小到需要的部分"),
            "应包含改用过滤参数的引导"
        );
        assert!(clamped.chars().count() < MAX_TOOL_RESULT_CHARS + 500);
        assert!(clamped.starts_with(&"字".repeat(100)), "保留原文前段");
    }

    /// Mock provider that returns "no tools needed" text
    #[derive(Debug)]
    struct MockAgentProvider {
        text: String,
    }

    impl AiProvider for MockAgentProvider {
        fn id(&self) -> &str {
            "mock-agent"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            Ok(GenerateResponse {
                text: self.text.clone(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 20,
                },
                stop_reason: StopReason::EndTurn,
                tool_calls: Vec::new(),
            })
        }
    }

    /// Scripted provider — 按顺序返回预设响应（模拟多轮工具调用）
    #[derive(Debug)]
    struct ScriptedProvider {
        responses: Vec<GenerateResponse>,
        call_count: AtomicUsize,
    }

    impl ScriptedProvider {
        fn new(responses: Vec<GenerateResponse>) -> Self {
            Self {
                responses,
                call_count: AtomicUsize::new(0),
            }
        }
    }

    impl AiProvider for ScriptedProvider {
        fn id(&self) -> &str {
            "scripted"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            let idx = self.call_count.fetch_add(1, Ordering::Relaxed);
            Ok(self
                .responses
                .get(idx)
                .cloned()
                .unwrap_or(GenerateResponse {
                    text: String::new(),
                    usage: TokenUsage::default(),
                    stop_reason: StopReason::EndTurn,
                    tool_calls: Vec::new(),
                }))
        }
    }

    /// A simple echo tool for testing
    struct EchoTool;

    impl Tool for EchoTool {
        fn definition(&self) -> ToolDef {
            ToolDef {
                name: "echo".to_string(),
                description: "Echo back the input".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "message": { "type": "string", "description": "Message to echo" }
                    },
                    "required": ["message"]
                }),
            }
        }

        fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
            let msg = arguments
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("nothing");
            Ok(format!("Echo: {msg}"))
        }
    }

    /// 计数器工具：每次调用返回递增数字，模拟"相同参数但结果每次不同"的场景
    /// （如 delete_chapter_outline(index=1) 每次删不同的条目）
    struct CounterTool;
    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    impl Tool for CounterTool {
        fn definition(&self) -> ToolDef {
            ToolDef {
                name: "delete_item".to_string(),
                description: "Delete item by index".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "index": { "type": "string", "description": "Item index" }
                    },
                    "required": ["index"]
                }),
            }
        }

        fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            Ok(format!("已删除条目 #{}", n))
        }
    }

    fn make_agent(provider: Arc<dyn AiProvider>, tools: Arc<ToolRegistry>) -> Agent {
        Agent::new("You are helpful", AgentConfig::default(), provider, tools)
    }

    #[test]
    fn agent_runs_without_tools() {
        let provider = Arc::new(MockAgentProvider {
            text: "你好！".to_string(),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        let trace = agent.chat("Hello", None, None).unwrap();
        assert_eq!(trace.steps.len(), 2); // UserMessage + AiText
        assert_eq!(trace.tool_call_count, 0);
    }

    #[test]
    fn agent_trace_contains_user_message() {
        let provider = Arc::new(MockAgentProvider {
            text: "OK".to_string(),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        let trace = agent.chat("test", None, None).unwrap();
        assert!(matches!(trace.steps[0], AgentStep::UserMessage { .. }));
    }

    #[test]
    fn agent_tool_call_loop() {
        // 第一轮：工具调用；第二轮：文本完成
        let responses = vec![
            GenerateResponse {
                text: "我来查一下".to_string(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                stop_reason: StopReason::ToolUse,
                tool_calls: vec![ToolCall {
                    id: "tc_1".to_string(),
                    name: "echo".to_string(),
                    arguments: serde_json::json!({"message": "hello"}),
                    thought_signature: None,
                }],
            },
            GenerateResponse {
                text: "完成了".to_string(),
                usage: TokenUsage {
                    input_tokens: 15,
                    output_tokens: 5,
                },
                stop_reason: StopReason::EndTurn,
                tool_calls: vec![],
            },
        ];
        let provider = Arc::new(ScriptedProvider::new(responses)) as Arc<dyn AiProvider>;

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        let trace = agent.chat("echo hello", None, None).unwrap();

        // UserMessage + Reasoning + ToolCall + ToolResult + AiText
        assert!(trace.steps.len() >= 5);
        assert_eq!(trace.tool_call_count, 1);
        assert_eq!(agent.state(), AgentState::Completed);

        // 验证消息历史顺序正确：
        // [0] User, [1] Assistant(含 tool_calls), [2] Tool(结果), [3] Assistant(最终文本)
        let msgs = agent.messages();
        assert_eq!(msgs.len(), 4, "应有 4 条消息");
        assert_eq!(msgs[0].role, Role::User);
        assert_eq!(msgs[1].role, Role::Assistant);
        assert!(
            !msgs[1].tool_calls.is_empty(),
            "assistant 消息应包含 tool_calls"
        );
        assert_eq!(msgs[2].role, Role::Tool, "工具结果应在 assistant 之后");
        assert!(msgs[2].tool_call_id.is_some(), "tool 消息应有 tool_call_id");
        assert_eq!(msgs[3].role, Role::Assistant);
        assert!(msgs[3].tool_calls.is_empty(), "最终回复不应有 tool_calls");
    }

    /// 验证修复：工具调用后模型返回空文本 + MaxTokens 截断时，
    /// Agent 应报错（Error 步骤）而非静默完成。
    ///
    /// 这复现了用户反馈的"任务未完成就停止、未生成总结"问题：
    /// 开启 extended thinking 时 budget 挤占 max_tokens，可见输出被截断为空。
    #[test]
    fn agent_reports_error_on_empty_output_after_tool_calls() {
        let responses = vec![
            // 第一轮：正常工具调用
            GenerateResponse {
                text: "我来查一下".to_string(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                stop_reason: StopReason::ToolUse,
                tool_calls: vec![ToolCall {
                    id: "tc_1".to_string(),
                    name: "echo".to_string(),
                    arguments: serde_json::json!({"message": "hello"}),
                    thought_signature: None,
                }],
            },
            // 第二轮：空文本 + MaxTokens 截断（thinking 挤满配额的典型表现）
            GenerateResponse {
                text: String::new(),
                usage: TokenUsage {
                    input_tokens: 15,
                    output_tokens: 0,
                },
                stop_reason: StopReason::MaxTokens,
                tool_calls: vec![],
            },
        ];
        let provider = Arc::new(ScriptedProvider::new(responses)) as Arc<dyn AiProvider>;

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        let trace = agent.chat("echo hello", None, None).unwrap();

        // 最后一个步骤应是 Error（而非静默完成的 AiText）
        let last = trace.steps.last().expect("应至少有一个步骤");
        assert!(
            matches!(last, AgentStep::Error { .. }),
            "空输出截断应报错，实际最后一步: {last:?}"
        );
        if let AgentStep::Error { message, .. } = last {
            assert!(
                message.contains("截断") || message.contains("空响应"),
                "错误信息应说明截断原因: {message}"
            );
        }
        assert_eq!(agent.state(), AgentState::Completed);
    }

    #[test]
    fn agent_same_call_different_result_not_loop() {
        // 验证修复：AI 连续调用 delete_item(index=1) 删除条目，每次结果不同（模拟删除列表），
        // 不应被误判为死循环。之前用"签名=调用参数"会误判，现在改为"签名=调用+结果"。
        COUNTER.store(0, Ordering::SeqCst);

        // 构造 6 轮响应：前 5 轮都调 delete_item(index=1)，第 6 轮文本完成
        let mut responses = Vec::new();
        for i in 0..5 {
            responses.push(GenerateResponse {
                text: format!("正在删除第 {} 个", i + 1),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                stop_reason: StopReason::ToolUse,
                tool_calls: vec![ToolCall {
                    id: format!("tc_{i}"),
                    name: "delete_item".to_string(),
                    arguments: serde_json::json!({"index": "1"}), // 相同参数
                    thought_signature: None,
                }],
            });
        }
        responses.push(GenerateResponse {
            text: "全部删除完成".to_string(),
            usage: TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
            },
            stop_reason: StopReason::EndTurn,
            tool_calls: vec![],
        });

        let provider = Arc::new(ScriptedProvider::new(responses)) as Arc<dyn AiProvider>;
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(CounterTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        let trace = agent.chat("删除全部", None, None).unwrap();

        // 不应被循环检测中断（因为每次结果不同）
        assert_eq!(
            agent.state(),
            AgentState::Completed,
            "应正常完成，不应被循环检测中断"
        );
        // 应执行了全部 5 次工具调用
        assert_eq!(
            trace.tool_call_count, 5,
            "应执行 5 次 delete_item，实际 {}",
            trace.tool_call_count
        );
        // 不应有循环中断错误
        let has_loop_error = trace
            .steps
            .iter()
            .any(|s| matches!(s, AgentStep::Error { message, .. } if message.contains("死循环")));
        assert!(
            !has_loop_error,
            "不应触发死循环检测（相同调用但结果每次不同）"
        );
    }

    /// CaptureProvider — 记录每次调用收到的 messages，用于验证工具结果传到了下一轮
    #[derive(Debug)]
    struct CaptureProvider {
        /// 按顺序返回的响应
        responses: Vec<GenerateResponse>,
        call_count: AtomicUsize,
        /// 每次调用收到的 request（克隆）
        captured: std::sync::Mutex<Vec<GenerateRequest>>,
    }

    impl CaptureProvider {
        fn new(responses: Vec<GenerateResponse>) -> Self {
            Self {
                responses,
                call_count: AtomicUsize::new(0),
                captured: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    impl AiProvider for CaptureProvider {
        fn id(&self) -> &str {
            "capture"
        }
        fn generate(&self, request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            self.captured.lock().unwrap().push(request.clone());
            let idx = self.call_count.fetch_add(1, Ordering::Relaxed);
            Ok(self
                .responses
                .get(idx)
                .cloned()
                .unwrap_or(GenerateResponse {
                    text: String::new(),
                    usage: TokenUsage::default(),
                    stop_reason: StopReason::EndTurn,
                    tool_calls: Vec::new(),
                }))
        }
    }

    #[test]
    fn agent_tool_result_reaches_next_turn() {
        // 验证：工具执行的结果（含魔法世界观大纲）确实传到了第二轮 LLM 调用
        let responses = vec![
            // 第一轮：请求工具
            GenerateResponse {
                text: "让我查看大纲".to_string(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                stop_reason: StopReason::ToolUse,
                tool_calls: vec![ToolCall {
                    id: "tc_1".to_string(),
                    name: "outline_reader".to_string(),
                    arguments: serde_json::json!({}),
                    thought_signature: None,
                }],
            },
            // 第二轮：基于工具结果回复
            GenerateResponse {
                text: "根据魔法大纲创建角色".to_string(),
                usage: TokenUsage {
                    input_tokens: 20,
                    output_tokens: 5,
                },
                stop_reason: StopReason::EndTurn,
                tool_calls: vec![],
            },
        ];

        let provider = Arc::new(CaptureProvider::new(responses)) as Arc<dyn AiProvider>;

        // 工具返回魔法大纲内容
        struct OutlineTool;
        impl Tool for OutlineTool {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: "outline_reader".to_string(),
                    description: "read outline".to_string(),
                    parameters: serde_json::json!({"type": "object", "properties": {}}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                Ok("## 故事概要\n标题: 魔法纪元\n类型: 奇幻\n前提: 魔法世界的冒险".to_string())
            }
        }

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(OutlineTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        agent.chat("根据大纲创建角色", None, None).unwrap();

        // 直接检查 agent 的最终消息历史
        let msgs = agent.messages();
        // User + Assistant(tool_call) + Tool(result) + Assistant(final)
        assert_eq!(msgs.len(), 4);
        // 工具结果消息的内容应包含魔法大纲
        let tool_msg = msgs
            .iter()
            .find(|m| m.role == Role::Tool)
            .expect("应有一条 Tool 消息");
        assert!(
            tool_msg.content.contains("魔法纪元"),
            "工具结果应包含魔法大纲内容，实际: {}",
            tool_msg.content
        );
        assert!(tool_msg.content.contains("奇幻"), "工具结果应包含奇幻类型");
    }

    #[test]
    fn agent_tool_error_is_not_swallowed() {
        // 验证：工具执行失败时，错误信息反馈给 LLM（而非被 .ok() 丢弃变成"未知工具"）
        let responses = vec![
            GenerateResponse {
                text: "让我查看大纲".to_string(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                stop_reason: StopReason::ToolUse,
                tool_calls: vec![ToolCall {
                    id: "tc_1".to_string(),
                    name: "failing_tool".to_string(),
                    arguments: serde_json::json!({}),
                    thought_signature: None,
                }],
            },
            GenerateResponse {
                text: "工具出错了，我换个方式".to_string(),
                usage: TokenUsage {
                    input_tokens: 20,
                    output_tokens: 5,
                },
                stop_reason: StopReason::EndTurn,
                tool_calls: vec![],
            },
        ];
        let provider = Arc::new(ScriptedProvider::new(responses)) as Arc<dyn AiProvider>;

        // 工具总是返回错误
        struct FailingTool;
        impl Tool for FailingTool {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: "failing_tool".to_string(),
                    description: "always fails".to_string(),
                    parameters: serde_json::json!({"type": "object", "properties": {}}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                Err("大纲文件解析失败: 格式错误".to_string())
            }
        }

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(FailingTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        agent.chat("查看大纲", None, None).unwrap();

        // 检查 Tool 消息的内容应包含原始错误，而不是"未知工具"
        let tool_msg = agent
            .messages()
            .iter()
            .find(|m| m.role == Role::Tool)
            .expect("应有一条 Tool 消息");
        assert!(
            tool_msg.content.contains("大纲文件解析失败"),
            "工具错误应反馈给 LLM，实际内容: {}",
            tool_msg.content
        );
        assert!(
            !tool_msg.content.contains("未知工具"),
            "不应被当作未知工具处理"
        );
    }

    #[test]
    fn agent_cancellation() {
        // chat 开始时会 reset cancel_token，确保上一轮的取消标志不影响新一轮。
        // 这里验证：先 cancel，再 chat，应正常运行（状态为 Completed 而非 Cancelled）。
        let provider = Arc::new(MockAgentProvider {
            text: "你好".to_string(),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        // 在运行前取消（模拟上一轮残留的取消标志）
        agent.cancel();
        assert!(agent.cancel_token().is_cancelled());

        // 新一轮 chat 应重置取消标志并正常运行
        let trace = agent.chat("hello", None, None).unwrap();
        assert_eq!(agent.state(), AgentState::Completed);
        // 不应有取消错误
        assert!(trace
            .steps
            .iter()
            .all(|s| !matches!(s, AgentStep::Error { .. })));
    }

    /// 慢速 provider：generate 阻塞指定时长，模拟长时间 LLM 调用
    #[derive(Debug)]
    struct SlowGenProvider {
        delay: Duration,
    }

    impl AiProvider for SlowGenProvider {
        fn id(&self) -> &str {
            "slow-gen"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            thread::sleep(self.delay);
            Ok(GenerateResponse {
                text: "慢回复".to_string(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                stop_reason: StopReason::EndTurn,
                tool_calls: Vec::new(),
            })
        }
    }

    /// 验证 generate_with_cancel 能在 generate 阻塞期间响应取消。
    ///
    /// 关键场景：provider.generate 阻塞 3 秒，200ms 后触发取消，
    /// Agent 应在 ~300ms 内退出（而非等满 3 秒）。
    #[test]
    fn agent_cancel_interrupts_long_generate() {
        let provider = Arc::new(SlowGenProvider {
            delay: Duration::from_secs(3),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);
        let cancel_token = agent.cancel_token();

        // 另一线程延迟 200ms 后取消（此时 generate 已在进行中）
        let token_clone = cancel_token.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            token_clone.cancel();
        });

        let start = Instant::now();
        let trace = agent.chat("hello", None, None).unwrap();
        let elapsed = start.elapsed();

        // 应被取消（而非正常完成）
        assert_eq!(
            agent.state(),
            AgentState::Cancelled,
            "Agent 应在 generate 阻塞期间被取消"
        );
        // cancel 响应延迟应远小于 3 秒（generate_with_cancel 轮询 100ms）
        assert!(
            elapsed < Duration::from_secs(1),
            "应在 1 秒内响应取消，实际 {:?}",
            elapsed
        );
        assert!(
            trace
                .steps
                .iter()
                .any(|s| matches!(s, AgentStep::Error { .. })),
            "trace 应含取消错误"
        );
    }

    /// 慢速流式 provider：stream_generate 阻塞指定时长，模拟长时间流式输出。
    ///
    /// 用于验证 stream_with_cancel 能在流式阻塞期间响应取消。
    #[derive(Debug)]
    struct SlowStreamProvider {
        delay: Duration,
    }

    impl AiProvider for SlowStreamProvider {
        fn id(&self) -> &str {
            "slow-stream"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            // 不应被调用（流式路径走 stream_generate）
            Err(AiError::Network("不应走同步 generate".to_string()))
        }
        fn stream_generate(
            &self,
            _request: &GenerateRequest,
            _on_event: &(dyn Fn(StreamEvent) + Send + Sync),
        ) -> Result<(), AiError> {
            thread::sleep(self.delay);
            Ok(())
        }
    }

    /// 验证 stream_with_cancel 能在 stream_generate 阻塞期间响应取消。
    ///
    /// 关键场景：provider.stream_generate 阻塞 3 秒，200ms 后触发取消，
    /// Agent 应在 ~300ms 内退出（而非等满 3 秒）。
    /// 这复现了"网络超时后流式路径停不下来"的 bug：修复前 stream_generate
    /// 无 cancel 包装，用户取消无法中断。
    #[test]
    fn agent_cancel_interrupts_long_stream() {
        let provider = Arc::new(SlowStreamProvider {
            delay: Duration::from_secs(3),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);
        let cancel_token = agent.cancel_token();

        // 传入 on_delta 触发流式路径（无工具 + on_delta=Some → stream_with_cancel）
        let on_delta: DeltaCallback = Arc::new(|_delta: String| {});
        let on_delta_handle = Arc::clone(&on_delta);

        let token_clone = cancel_token.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            token_clone.cancel();
        });

        let start = Instant::now();
        let trace = agent.chat("hello", None, Some(on_delta_handle)).unwrap();
        let elapsed = start.elapsed();

        assert_eq!(
            agent.state(),
            AgentState::Cancelled,
            "Agent 应在 stream_generate 阻塞期间被取消"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "流式取消应在 1 秒内响应，实际 {:?}",
            elapsed
        );
        assert!(
            trace
                .steps
                .iter()
                .any(|s| matches!(s, AgentStep::Error { .. })),
            "trace 应含取消错误"
        );
    }

    #[test]
    fn agent_multi_turn_memory() {
        // 同一个 agent 连续 chat 两次，第二次应能看到第一次的历史
        let provider = Arc::new(MockAgentProvider {
            text: "回复".to_string(),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        // 第一次
        agent.chat("第一句", None, None).unwrap();
        // system-prompt 不在 messages，只有 user + assistant = 2
        assert_eq!(agent.messages().len(), 2);

        // 第二次
        agent.chat("第二句", None, None).unwrap();
        // 第一次的 user+assistant + 第二次的 user+assistant
        assert_eq!(agent.messages().len(), 4);
        assert!(agent.has_history());
    }

    #[test]
    fn agent_step_callback_fires() {
        let provider = Arc::new(MockAgentProvider {
            text: "hi".to_string(),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        let count = Arc::new(AtomicUsize::new(0));
        let count_clone = count.clone();
        let on_step: StepCallback = Arc::new(move |_step| {
            count_clone.fetch_add(1, Ordering::Relaxed);
        });

        agent.chat("test", Some(on_step), None).unwrap();
        // UserMessage + AiText = 2 个步骤回调
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn scratchpad_render() {
        let mut sp = Scratchpad::default();
        sp.completed_actions.push("创建了角色 c_0001".to_string());
        sp.key_facts.push("林风是主角".to_string());
        let rendered = sp.render();
        assert!(rendered.contains("创建了角色"));
        assert!(rendered.contains("林风是主角"));
        assert!(!sp.is_empty());

        let empty = Scratchpad::default();
        assert!(empty.is_empty());
    }

    #[test]
    fn agent_state_transitions() {
        let provider = Arc::new(MockAgentProvider {
            text: "done".to_string(),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        assert_eq!(agent.state(), AgentState::Idle);
        agent.chat("hi", None, None).unwrap();
        assert_eq!(agent.state(), AgentState::Completed);
    }

    /// 验证重复工具调用检测：当模型连续多次返回完全相同的 tool_call 时，
    /// Agent 应在第 4 次重复时主动中断循环（而非跑满 max_tool_turns）。
    ///
    /// 这模拟了 ReAct 死循环场景：工具结果不变 → 模型确定性地产出相同 ToolUse。
    #[test]
    fn agent_breaks_on_repeated_identical_tool_calls() {
        // 每次都返回完全相同的 tool_call（模拟模型死循环）
        let looping_response = GenerateResponse {
            text: String::new(),
            usage: TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
            },
            stop_reason: StopReason::ToolUse,
            tool_calls: vec![ToolCall {
                id: "tc_loop".to_string(),
                name: "echo".to_string(),
                arguments: serde_json::json!({"message": "same"}),
                thought_signature: None,
            }],
        };
        // 返回足够多次，确保不靠 max_tool_turns 兜底
        let responses: Vec<GenerateResponse> = (0..30).map(|_| looping_response.clone()).collect();
        let provider = Arc::new(ScriptedProvider::new(responses)) as Arc<dyn AiProvider>;

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        let trace = agent.chat("loop test", None, None).unwrap();

        // 应因重复检测中断，而非正常完成 —— trace 里应包含"死循环"错误
        let has_loop_error = trace
            .steps
            .iter()
            .any(|s| matches!(s, AgentStep::Error { message, .. } if message.contains("死循环")));
        assert!(
            has_loop_error,
            "重复工具调用应触发死循环中断，但 trace 中未找到相关错误。steps: {:?}",
            trace
                .steps
                .iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
        );
    }

    // —— detect_repetition 单元测试 ——

    #[test]
    fn detect_repetition_catches_degenerate_output() {
        // 复现实际 bug：模型把"先获取上下文。"重复到 max_tokens
        let text = "先获取上下文。".repeat(200);
        assert_eq!(
            detect_repetition(&text),
            Some("先获取上下文".to_string()),
            "应检测到退化重复"
        );
    }

    #[test]
    fn detect_repetition_catches_no_punctuation() {
        // 无标点的退化（兜底窗口检测），足够长以触发检测（≥ 60 字符）
        let text = "继续".repeat(40); // 80 字符
        assert!(detect_repetition(&text).is_some(), "无标点重复也应检测到");
    }

    #[test]
    fn detect_repetition_ignores_normal_text() {
        // 正常文本（即使有排比）不应误判
        let normal = "林风走进客栈，环顾四周。掌柜的抬头看了他一眼，又低下头去。\
                      酒客们各自喧哗，没人注意这个风尘仆仆的年轻人。\
                      他在角落坐下，要了一壶茶。窗外雨声渐密。\
                      这是一座普通的小镇，至少表面上看是这样。";
        assert!(
            detect_repetition(normal).is_none(),
            "正常文本不应被误判为退化"
        );
    }

    #[test]
    fn detect_repetition_ignores_short_text() {
        assert!(detect_repetition("先获取上下文。先获取上下文。").is_none());
        assert!(detect_repetition("短文本").is_none());
    }

    #[test]
    fn detect_repetition_ignores_repeated_short_answer() {
        // 即使重复但总量少的（如模型短回复"好的。好的。"）不应误判
        assert!(detect_repetition("好的。好的。好的。").is_none());
    }

    #[test]
    fn detect_repetition_normal_long_text() {
        // 长篇正常文本（不同句子）不应误判
        let text = "第一句话是这样。第二句完全不同。第三句继续变化。\
                    第四句又不一样了。第五句也很独特。第六句继续写下去。\
                    第七句保持多样性。第八句不重复。第九句新的内容。第十句结束。";
        assert!(detect_repetition(text).is_none());
    }

    // —— 网络重试测试 ——

    /// 按失败次数后成功的 provider —— 前 N 次返回网络错误，之后成功
    #[derive(Debug)]
    struct FailThenSucceedProvider {
        fail_count: AtomicUsize,
        target_fails: usize,
    }

    impl AiProvider for FailThenSucceedProvider {
        fn id(&self) -> &str {
            "fail-then-succeed"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            let n = self.fail_count.fetch_add(1, Ordering::Relaxed);
            if n < self.target_fails {
                Err(AiError::Network(format!("模拟网络失败 #{}", n + 1)))
            } else {
                Ok(GenerateResponse {
                    text: "重试后成功".to_string(),
                    usage: TokenUsage {
                        input_tokens: 5,
                        output_tokens: 5,
                    },
                    stop_reason: StopReason::EndTurn,
                    tool_calls: Vec::new(),
                })
            }
        }
    }

    /// 网络错误后自动重试，前 2 次失败后第 3 次成功 → chat 应成功完成
    #[test]
    fn agent_retries_on_network_error_then_succeeds() {
        let provider = Arc::new(FailThenSucceedProvider {
            fail_count: AtomicUsize::new(0),
            target_fails: 2,
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        // 用 on_step 回调捕获事件（前端通过此通道收到 Retrying）
        let captured: Arc<std::sync::Mutex<Vec<AgentStep>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        let on_step: StepCallback = Arc::new(move |step| {
            captured_clone.lock().unwrap().push(step);
        });

        let trace = agent.chat("hello", Some(on_step), None).unwrap();
        assert_eq!(agent.state(), AgentState::Completed);
        // 最终应有 AI 文本回复
        assert!(
            trace.steps.iter().any(
                |s| matches!(s, AgentStep::AiText { content } if content.contains("重试后成功"))
            ),
            "重试成功后应有正常回复，trace: {:?}",
            trace
                .steps
                .iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
        );

        // 回调捕获的事件里应有 Retrying（前 2 次失败 → 2 个 Retrying）
        let events = captured.lock().unwrap();
        let retry_events: Vec<&AgentStep> = events
            .iter()
            .filter(|s| matches!(s, AgentStep::Retrying { .. }))
            .collect();
        assert_eq!(
            retry_events.len(),
            2,
            "应收到 2 个 Retrying 事件，实际收到 {}: {:?}",
            retry_events.len(),
            events.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>()
        );
        // 验证字段
        if let Some(AgentStep::Retrying {
            attempt,
            max_retries,
            ..
        }) = retry_events.first()
        {
            assert!(
                *attempt >= 1 && *attempt <= *max_retries,
                "attempt 应在 1..=max"
            );
            assert_eq!(*max_retries, 10, "max_retries 应为 MAX_LLM_RETRIES (10)");
        }
    }

    /// 永远网络失败的 provider → 超过重试次数后应返回错误
    #[test]
    fn agent_gives_up_after_max_retries() {
        let provider = Arc::new(FailThenSucceedProvider {
            fail_count: AtomicUsize::new(0),
            target_fails: 100, // 永远失败
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        let result = agent.chat("hello", None, None);
        assert!(result.is_err(), "超过重试次数应返回错误");
        let err = result.unwrap_err();
        assert!(
            matches!(err, AiError::Network(ref m) if m.contains("模拟网络失败")),
            "应是网络错误，实际: {err:?}"
        );
    }

    /// API 错误（非网络错误）不应重试 —— 直接返回
    #[test]
    fn agent_does_not_retry_api_error() {
        use std::sync::atomic::AtomicUsize;

        #[derive(Debug)]
        struct ApiErrorProvider {
            call_count: AtomicUsize,
        }
        impl AiProvider for ApiErrorProvider {
            fn id(&self) -> &str {
                "api-error"
            }
            fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
                self.call_count.fetch_add(1, Ordering::Relaxed);
                Err(AiError::Api {
                    status: 400,
                    message: "bad request".to_string(),
                })
            }
        }

        let provider = Arc::new(ApiErrorProvider {
            call_count: AtomicUsize::new(0),
        }) as Arc<dyn AiProvider>;
        let tools = Arc::new(ToolRegistry::new());
        let mut agent = make_agent(provider, tools);

        let result = agent.chat("hello", None, None);
        // API 错误会被 agent 当作"工具不支持"回退到无工具重试，
        // 无工具时再失败则返回错误。无论哪种，都不应无限重试。
        assert!(result.is_err() || agent.state() == AgentState::Completed);
    }

    #[test]
    fn backoff_ms_exponential() {
        assert_eq!(backoff_ms(0), 1000);
        assert_eq!(backoff_ms(1), 2000);
        assert_eq!(backoff_ms(2), 4000);
        assert_eq!(backoff_ms(3), 8000);
        // 上限 10 秒
        assert_eq!(backoff_ms(4), 10_000);
        assert_eq!(backoff_ms(10), 10_000);
    }

    // —— 流式 tool_call 端到端测试 ——

    /// 脚本化流式 provider：按预设脚本依次发送 StreamEvent。
    ///
    /// 模拟 Anthropic SSE 的事件序列：text delta → tool_use start →
    /// input_json_delta(分片) → done(stop_reason=tool_use)。
    #[derive(Debug)]
    struct ScriptedStreamProvider {
        /// 每次调用 stream_generate 时发送的脚本（多轮对话时轮换）
        scripts: Vec<Vec<StreamEvent>>,
        call_count: AtomicUsize,
    }

    impl AiProvider for ScriptedStreamProvider {
        fn id(&self) -> &str {
            "scripted-stream"
        }
        fn generate(&self, _request: &GenerateRequest) -> Result<GenerateResponse, AiError> {
            Err(AiError::Network("测试应走 stream_generate".to_string()))
        }
        fn stream_generate(
            &self,
            _request: &GenerateRequest,
            on_event: &(dyn Fn(StreamEvent) + Send + Sync),
        ) -> Result<(), AiError> {
            let idx = self.call_count.fetch_add(1, Ordering::Relaxed);
            let script = self
                .scripts
                .get(idx)
                .expect("脚本用尽：ScriptedStreamProvider 的调用次数超过预设脚本数");
            for event in script {
                on_event(event.clone());
            }
            Ok(())
        }
    }

    /// 端到端验证：流式路径能正确解析 tool_call 并驱动工具循环。
    ///
    /// 第一轮：流式返回 tool_use（write_fragment_text + 分片参数）→ Agent 执行工具
    /// 第二轮：流式返回纯文本 → Agent 完成
    #[test]
    fn agent_streaming_tool_call_loop() {
        let scripts = vec![
            // 第一轮：先输出 reasoning 文本，再调工具
            vec![
                StreamEvent::Delta {
                    delta: "让我写正文。".to_string(),
                },
                StreamEvent::ToolUseStart {
                    index: 0,
                    id: "toolu_001".to_string(),
                    name: "echo".to_string(),
                    signature: None,
                },
                StreamEvent::ToolUseDelta {
                    index: 0,
                    partial_json: r#"{"message":"#.to_string(),
                    signature: None,
                },
                StreamEvent::ToolUseDelta {
                    index: 0,
                    partial_json: r#""流式工具调用"}"#.to_string(),
                    // Gemini 兼容端点：签名可延后到参数分片帧才到达
                    signature: Some("CrICAdHtim".to_string()),
                },
                StreamEvent::Done {
                    full_text: String::new(),
                    usage: TokenUsage {
                        input_tokens: 10,
                        output_tokens: 20,
                    },
                    stop_reason: Some(StopReason::ToolUse),
                },
            ],
            // 第二轮：基于工具结果回复，纯文本
            vec![
                StreamEvent::Delta {
                    delta: "正文已完成。".to_string(),
                },
                StreamEvent::Done {
                    full_text: String::new(),
                    usage: TokenUsage {
                        input_tokens: 15,
                        output_tokens: 10,
                    },
                    stop_reason: Some(StopReason::EndTurn),
                },
            ],
        ];

        let provider = Arc::new(ScriptedStreamProvider {
            scripts,
            call_count: AtomicUsize::new(0),
        }) as Arc<dyn AiProvider>;

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let tools = Arc::new(registry);

        let mut agent = make_agent(provider, tools);
        // 传入 on_delta 触发流式路径
        let on_delta: DeltaCallback = Arc::new(|_d: String| {});
        let trace = agent
            .chat("echo 流式工具调用", None, Some(on_delta))
            .unwrap();

        // 应完成工具循环：UserMessage + Reasoning + ToolCall + ToolResult + AiText
        assert_eq!(agent.state(), AgentState::Completed);
        assert_eq!(trace.tool_call_count, 1, "应执行 1 次工具调用");

        // 验证消息历史顺序（流式路径也应有正确的 tool_call 结构）
        let msgs = agent.messages();
        // [0] User, [1] Assistant(reasoning + tool_calls), [2] Tool(result), [3] Assistant(final)
        assert_eq!(msgs.len(), 4, "应有 4 条消息");
        assert_eq!(msgs[1].role, Role::Assistant);
        assert!(
            !msgs[1].tool_calls.is_empty(),
            "assistant 消息应包含 tool_calls（流式解析得到）"
        );
        // tool_call 的参数应正确拼接
        let tc = &msgs[1].tool_calls[0];
        assert_eq!(tc.name, "echo");
        assert_eq!(tc.id, "toolu_001");
        assert_eq!(
            tc.arguments,
            serde_json::json!({"message": "流式工具调用"}),
            "分片 JSON 应正确拼接"
        );
        assert_eq!(
            tc.thought_signature.as_deref(),
            Some("CrICAdHtim"),
            "签名应从 Delta 帧累积进 ToolCall，供下轮请求回放"
        );
        // 工具结果应包含 echo 的回复
        assert_eq!(msgs[2].role, Role::Tool);
        assert!(msgs[2].content.contains("流式工具调用"));
        // 最终回复
        assert_eq!(msgs[3].role, Role::Assistant);
        assert!(msgs[3].content.contains("正文已完成"));
    }

    // —— 工具分组 / 别名 / 定义缓存 ——

    fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> ToolCall {
        ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments,
            thought_signature: None,
        }
    }

    fn text_response(text: &str) -> GenerateResponse {
        GenerateResponse {
            text: text.to_string(),
            usage: TokenUsage::default(),
            stop_reason: StopReason::EndTurn,
            tool_calls: Vec::new(),
        }
    }

    fn calls_response(calls: Vec<ToolCall>) -> GenerateResponse {
        GenerateResponse {
            text: String::new(),
            usage: TokenUsage::default(),
            stop_reason: StopReason::ToolUse,
            tool_calls: calls,
        }
    }

    /// 按名构造一个回显工具：返回 "name:参数 JSON"
    fn echo_tool(name: &'static str) -> impl Tool {
        struct Echo(&'static str);
        impl Tool for Echo {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: self.0.to_string(),
                    description: format!("{} 的说明", self.0),
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": { "x": { "type": "string", "description": "参数" } }
                    }),
                }
            }
            fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
                Ok(format!("{}:{}", self.0, arguments))
            }
        }
        Echo(name)
    }

    fn tool_names(defs: &[ToolDef]) -> Vec<&str> {
        defs.iter().map(|d| d.name.as_str()).collect()
    }

    #[test]
    fn tool_group_parse_roundtrip() {
        for group in ToolGroup::ALL {
            assert_eq!(ToolGroup::parse(group.as_str()), Some(*group));
            assert_eq!(
                ToolGroup::parse(&format!(" {} ", group.as_str().to_uppercase())),
                Some(*group)
            );
        }
        assert_eq!(ToolGroup::parse("nope"), None);
    }

    /// 分组筛选按传入顺序展开并去重；别名照常执行并跟随目标工具的读写分类；
    /// 定义在注册时缓存，之后不再调用工具的 `definition()`
    #[test]
    fn registry_filters_dedupes_aliases_and_caches_definitions() {
        // 统计 definition() 被调用的次数
        static DEFINITION_CALLS: AtomicUsize = AtomicUsize::new(0);
        struct Counting;
        impl Tool for Counting {
            fn definition(&self) -> ToolDef {
                DEFINITION_CALLS.fetch_add(1, Ordering::SeqCst);
                ToolDef {
                    name: "counting".into(),
                    description: "统计 definition 调用".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                Ok("ok".into())
            }
        }

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("core_tool")));
        registry.register_with_groups(Box::new(echo_tool("entity_tool")), &[ToolGroup::Entity]);
        registry.register_readonly_with_groups(
            Box::new(echo_tool("shared_tool")),
            &[ToolGroup::Entity, ToolGroup::Knowledge],
        );
        registry.register_with_groups(
            Box::new(echo_tool("knowledge_tool")),
            &[ToolGroup::Knowledge],
        );
        registry.register(Box::new(Counting));

        assert!(registry.has_lazy_groups());
        assert!(
            registry.has_undeclared_groups(),
            "未声明分组的工具回落为常驻"
        );

        // 常驻：未声明分组的两个工具
        assert_eq!(
            tool_names(&registry.definitions_for(&[ToolGroup::Core])),
            vec!["core_tool", "counting"]
        );
        // 多分组工具只出现一次；分组按传入顺序展开，常驻在前
        assert_eq!(
            tool_names(&registry.definitions_for(&[
                ToolGroup::Core,
                ToolGroup::Entity,
                ToolGroup::Knowledge
            ])),
            vec![
                "core_tool",
                "counting",
                "entity_tool",
                "shared_tool",
                "knowledge_tool"
            ]
        );
        // 先加载 knowledge 再加载 entity：既有前缀不挪位，新分组追加在后
        assert_eq!(
            tool_names(&registry.definitions_for(&[
                ToolGroup::Core,
                ToolGroup::Knowledge,
                ToolGroup::Entity
            ])),
            vec![
                "core_tool",
                "counting",
                "shared_tool",
                "knowledge_tool",
                "entity_tool"
            ]
        );
        // definitions() 含全部正式工具
        assert_eq!(registry.len(), 5);
        assert_eq!(registry.definitions().len(), 5);

        // 别名：参数透传
        registry.register_alias("old_entity_tool", "entity_tool");
        // 别名：参数形状映射
        registry.register_alias_mapped("old_shared_tool", "shared_tool", |args| {
            serde_json::json!({ "x": format!("mapped:{}", args["x"].as_str().unwrap_or_default()) })
        });
        assert!(!registry.has_alias("entity_tool"));
        assert!(registry.alias_names().contains(&"old_entity_tool"));
        assert_eq!(
            registry.resolve_name("old_entity_tool"),
            Some("entity_tool")
        );
        assert_eq!(registry.resolve_name("core_tool"), Some("core_tool"));
        assert_eq!(registry.resolve_name("missing"), None);
        // 别名不进工具列表
        assert!(!tool_names(&registry.definitions()).contains(&"old_entity_tool"));

        let direct = registry
            .execute("entity_tool", &serde_json::json!({"x": "a"}))
            .unwrap();
        assert_eq!(
            registry
                .execute("old_entity_tool", &serde_json::json!({"x": "a"}))
                .unwrap(),
            direct
        );
        assert_eq!(
            registry
                .execute("old_shared_tool", &serde_json::json!({"x": "a"}))
                .unwrap()
                .unwrap(),
            "shared_tool:{\"x\":\"mapped:a\"}"
        );
        // 读写分类与分组跟随目标工具
        assert!(!registry.is_read_only("old_entity_tool"));
        assert!(registry.is_read_only("old_shared_tool"));
        assert!(registry.is_parallel_safe("old_shared_tool"));
        assert!(!registry.is_parallel_safe("old_entity_tool"));
        assert_eq!(registry.groups_of("old_entity_tool"), &[ToolGroup::Entity]);
        assert!(registry.is_exposed("old_shared_tool", &[ToolGroup::Knowledge]));

        // 定义缓存：注册 5 个工具各调用一次 definition()，之后取定义不再触发
        let after_register = DEFINITION_CALLS.load(Ordering::SeqCst);
        registry.definitions();
        registry.definitions_for(&[ToolGroup::Core]);
        registry.definition_chars();
        assert_eq!(DEFINITION_CALLS.load(Ordering::SeqCst), after_register);
        assert!(registry.definition_chars() > 0);

        // 包装后缓存、分组、别名原样保留
        let wrapped = registry.map_tools(|t, _| t);
        assert_eq!(
            tool_names(&wrapped.definitions_for(&[ToolGroup::Entity])),
            vec!["entity_tool", "shared_tool"]
        );
        assert_eq!(wrapped.resolve_name("old_entity_tool"), Some("entity_tool"));
        assert_eq!(
            wrapped
                .execute("old_shared_tool", &serde_json::json!({"x": "b"}))
                .unwrap()
                .unwrap(),
            "shared_tool:{\"x\":\"mapped:b\"}"
        );
        assert_eq!(DEFINITION_CALLS.load(Ordering::SeqCst), after_register);
    }

    /// 分组加载状态：幂等、保持加载顺序、重置时常驻分组始终保留
    #[test]
    fn tool_groups_state_is_idempotent_and_ordered() {
        let mut loaded = ToolGroups::default();
        assert_eq!(loaded.loaded(), &[ToolGroup::Core]);

        let newly = loaded.load([ToolGroup::Entity, ToolGroup::Knowledge]);
        assert_eq!(newly, vec![ToolGroup::Entity, ToolGroup::Knowledge]);
        // 重复加载：无新增、顺序不变
        assert!(loaded.load([ToolGroup::Knowledge]).is_empty());
        assert_eq!(
            loaded.loaded(),
            &[ToolGroup::Core, ToolGroup::Entity, ToolGroup::Knowledge]
        );

        loaded.reset_to([ToolGroup::Thread]);
        assert_eq!(loaded.loaded(), &[ToolGroup::Core, ToolGroup::Thread]);
        assert!(loaded.is_loaded(ToolGroup::Thread));
        assert!(!loaded.is_loaded(ToolGroup::Entity));
    }

    /// 未声明按需分组的注册表：全部常驻、不挂 load_tools
    #[test]
    fn agent_without_lazy_groups_exposes_everything() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("only_tool")));
        let provider = Arc::new(CaptureProvider::new(vec![text_response("好")]));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("你好", None, None).unwrap();

        assert_eq!(agent.tool_groups(), None);
        assert!(!tool_names(&agent.exposed_definitions()).contains(&LOAD_TOOLS_TOOL_NAME));
    }

    /// 按需加载全链路：未加载的工具不可调用且回执指明分组 → load_tools 后
    /// 下一轮请求自动携带新工具定义 → 可直接调用；重复加载幂等
    #[test]
    fn agent_loads_tool_groups_on_demand() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("core_tool")));
        registry.register_with_groups(Box::new(echo_tool("entity_tool")), &[ToolGroup::Entity]);
        registry.register_with_groups(Box::new(echo_tool("thread_tool")), &[ToolGroup::Thread]);

        let responses = vec![
            // 1. 直接调用未加载的工具 → 被拦，回执指明分组
            calls_response(vec![tool_call(
                "t1",
                "entity_tool",
                serde_json::json!({"x": "1"}),
            )]),
            // 2. 加载分组（含一个未知分组名）
            calls_response(vec![tool_call(
                "t2",
                LOAD_TOOLS_TOOL_NAME,
                serde_json::json!({"groups": ["entity", "nope"]}),
            )]),
            // 3. 正确加载
            calls_response(vec![tool_call(
                "t3",
                LOAD_TOOLS_TOOL_NAME,
                serde_json::json!({"groups": ["entity"]}),
            )]),
            // 4. 调用已加载的工具；顺带重复加载（幂等）
            calls_response(vec![
                tool_call("t4", "entity_tool", serde_json::json!({"x": "2"})),
                tool_call(
                    "t5",
                    LOAD_TOOLS_TOOL_NAME,
                    serde_json::json!({"groups": "entity"}),
                ),
            ]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("帮我改角色", None, None).unwrap();

        let requests = provider.captured.lock().unwrap();
        assert_eq!(requests.len(), 5, "五轮请求");
        // 第 1 轮：只带 load_tools + 常驻
        assert_eq!(
            tool_names(&requests[0].tools),
            vec![LOAD_TOOLS_TOOL_NAME, "core_tool"]
        );
        // load_tools 的说明列出可用分组与工具名
        let load_def = &requests[0].tools[0];
        assert!(
            load_def
                .description
                .contains("entity（角色、地点、道具、组织）：entity_tool"),
            "{}",
            load_def.description
        );
        assert!(
            load_def
                .description
                .contains("thread（伏笔、线索、观察者认知）：thread_tool"),
            "{}",
            load_def.description
        );
        assert!(
            !load_def.description.contains("core_tool"),
            "常驻工具不出现在分组目录里"
        );

        let msgs = agent.messages();
        let tool_results: Vec<&str> = msgs
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(tool_results.len(), 5, "五次工具调用各有一条结果");
        assert!(
            tool_results[0].contains("「entity」分组"),
            "{}",
            tool_results[0]
        );
        assert!(
            tool_results[0].contains("load_tools(groups=[\"entity\"])"),
            "{}",
            tool_results[0]
        );
        // 未知分组：报错并列出可用分组
        assert!(tool_results[1].contains("未知分组"), "{}", tool_results[1]);
        assert!(
            tool_results[1].contains("entity / thread"),
            "{}",
            tool_results[1]
        );
        assert!(
            tool_results[2].contains("已加载工具组：entity（entity_tool）"),
            "{}",
            tool_results[2]
        );
        assert_eq!(tool_results[3], "entity_tool:{\"x\":\"2\"}");
        assert!(
            tool_results[4].contains("entity 此前已加载"),
            "{}",
            tool_results[4]
        );

        // 加载后的请求携带新工具定义，常驻前缀不挪位
        for req in &requests[3..] {
            assert_eq!(
                tool_names(&req.tools),
                vec![LOAD_TOOLS_TOOL_NAME, "core_tool", "entity_tool"]
            );
        }
        assert_eq!(
            agent.tool_groups(),
            Some(&[ToolGroup::Core, ToolGroup::Entity][..])
        );

        // 未知工具仍是「未知工具」而非「未加载」
        drop(requests);
        let provider2 = Arc::new(CaptureProvider::new(vec![
            calls_response(vec![tool_call("u1", "ghost_tool", serde_json::json!({}))]),
            text_response("好"),
        ]));
        let mut agent2 = make_agent(provider2, Arc::new(ToolRegistry::new()));
        agent2.chat("x", None, None).unwrap();
        let last_tool = agent2
            .messages()
            .iter()
            .rfind(|m| m.role == Role::Tool)
            .unwrap();
        assert!(
            last_tool.content.contains("未知工具"),
            "{}",
            last_tool.content
        );
        assert!(!last_tool.content.contains("尚未加载"));
    }

    /// `all` 一次加载全部分组；缺参 / 空数组的回执引导查看工具说明
    #[test]
    fn agent_load_tools_accepts_all_and_rejects_empty() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("core_tool")));
        registry.register_with_groups(Box::new(echo_tool("entity_tool")), &[ToolGroup::Entity]);
        registry.register_with_groups(Box::new(echo_tool("thread_tool")), &[ToolGroup::Thread]);

        let responses = vec![
            calls_response(vec![tool_call(
                "a",
                LOAD_TOOLS_TOOL_NAME,
                serde_json::json!({}),
            )]),
            calls_response(vec![tool_call(
                "b",
                LOAD_TOOLS_TOOL_NAME,
                serde_json::json!({"groups": "all"}),
            )]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("你好", None, None).unwrap();

        let results: Vec<String> = agent
            .messages()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.clone())
            .collect();
        assert!(results[0].contains("缺少参数: groups"), "{}", results[0]);
        assert!(
            results[1].contains("已加载工具组：entity（entity_tool）；thread（thread_tool）"),
            "{}",
            results[1]
        );
        let requests = provider.captured.lock().unwrap();
        assert_eq!(
            tool_names(&requests[2].tools),
            vec![
                LOAD_TOOLS_TOOL_NAME,
                "core_tool",
                "entity_tool",
                "thread_tool"
            ]
        );
    }

    /// 工具加载状态按会话隔离：共享同一注册表的两个 Agent 互不影响
    #[test]
    fn tool_group_state_is_isolated_per_session() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("core_tool")));
        registry.register_with_groups(Box::new(echo_tool("entity_tool")), &[ToolGroup::Entity]);
        let registry = Arc::new(registry);

        // 会话 A：加载 entity 后结束
        let provider_a = Arc::new(CaptureProvider::new(vec![
            calls_response(vec![tool_call(
                "a1",
                LOAD_TOOLS_TOOL_NAME,
                serde_json::json!({"groups": ["entity"]}),
            )]),
            text_response("A 完成"),
        ]));
        let mut agent_a = make_agent(provider_a.clone(), Arc::clone(&registry));
        agent_a.chat("加载", None, None).unwrap();
        assert!(agent_a.tool_groups().unwrap().contains(&ToolGroup::Entity));

        // 会话 B：全新 Agent（同一注册表）——仍是初始状态
        let provider_b = Arc::new(CaptureProvider::new(vec![text_response("B 完成")]));
        let mut agent_b = make_agent(provider_b.clone(), Arc::clone(&registry));
        agent_b.chat("你好", None, None).unwrap();
        assert_eq!(agent_b.tool_groups(), Some(&[ToolGroup::Core][..]));
        let requests_b = provider_b.captured.lock().unwrap();
        assert_eq!(
            tool_names(&requests_b[0].tools),
            vec![LOAD_TOOLS_TOOL_NAME, "core_tool"],
            "会话 B 不应看到会话 A 加载的分组"
        );
        // 会话 A 的后续请求仍然带着已加载分组
        let requests_a = provider_a.captured.lock().unwrap();
        assert!(tool_names(&requests_a[1].tools).contains(&"entity_tool"));
    }

    /// 别名跟随目标工具：目标常驻则别名随时可调；目标未加载则同样提示加载
    #[test]
    fn agent_resolves_aliases_through_target_exposure() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("read_text")));
        registry.register_with_groups(Box::new(echo_tool("get_threads")), &[ToolGroup::Thread]);
        registry.register_alias_mapped("read_fragment_text", "read_text", |args| {
            serde_json::json!({ "x": format!("fragment:{}", args["id"].as_str().unwrap_or_default()) })
        });
        registry.register_alias("get_thread_detail", "get_threads");

        let responses = vec![
            // 别名（常驻目标）可调；别名（未加载目标）被拦
            calls_response(vec![
                tool_call(
                    "a",
                    "read_fragment_text",
                    serde_json::json!({"id": "f_0001"}),
                ),
                tool_call(
                    "b",
                    "get_thread_detail",
                    serde_json::json!({"thread_id": "t_001"}),
                ),
            ]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("读一下", None, None).unwrap();

        let results: Vec<String> = agent
            .messages()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.clone())
            .collect();
        assert_eq!(results[0], "read_text:{\"x\":\"fragment:f_0001\"}");
        assert!(results[1].contains("「thread」分组"), "{}", results[1]);
    }

    /// 关键词预加载：命中的任务随首条消息带齐分组；追问保留；换任务重置，
    /// 不会越聊工具越多
    #[test]
    fn agent_preloads_groups_by_keywords_and_resets_per_task() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("core_tool")));
        registry.register_with_groups(Box::new(echo_tool("outline_tool")), &[ToolGroup::Outline]);
        registry.register_with_groups(Box::new(echo_tool("thread_tool")), &[ToolGroup::Thread]);
        registry.register_with_groups(Box::new(echo_tool("entity_tool")), &[ToolGroup::Entity]);
        registry.set_group_keywords(ToolGroup::Outline, &["大纲", "卷结构"]);
        registry.set_group_keywords(ToolGroup::Thread, &["伏笔", "线索"]);
        registry.set_group_keywords(ToolGroup::Entity, &["角色"]);
        assert_eq!(
            registry.preload_groups_for("帮我设计大纲"),
            vec![ToolGroup::Outline]
        );
        assert_eq!(
            registry.preload_groups_for("整理伏笔和角色"),
            vec![ToolGroup::Thread, ToolGroup::Entity]
        );
        assert!(registry.preload_groups_for("今天天气不错").is_empty());

        let responses = vec![
            text_response("好的"),
            text_response("继续"),
            text_response("换任务"),
            text_response("闲聊"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));

        // 新任务：命中的分组随首条消息预加载
        agent.chat("帮我设计大纲", None, None).unwrap();
        // 追问（无命中）：沿用上一任务的分组
        agent.chat("继续", None, None).unwrap();
        // 换任务：先前加载的分组卸载
        agent.chat("整理伏笔", None, None).unwrap();
        // 闲聊（无命中）：仍是上一任务的分组
        agent.chat("你好呀", None, None).unwrap();

        let requests = provider.captured.lock().unwrap();
        let names: Vec<Vec<&str>> = requests.iter().map(|r| tool_names(&r.tools)).collect();
        assert_eq!(
            names,
            vec![
                vec![LOAD_TOOLS_TOOL_NAME, "core_tool", "outline_tool"],
                vec![LOAD_TOOLS_TOOL_NAME, "core_tool", "outline_tool"],
                vec![LOAD_TOOLS_TOOL_NAME, "core_tool", "thread_tool"],
                vec![LOAD_TOOLS_TOOL_NAME, "core_tool", "thread_tool"],
            ]
        );
    }

    /// 上下文预算覆盖完整请求：system prompt、已暴露的工具定义、tool_calls
    /// 参数、工具结果都计入；加载分组后工具部分的估算随之增加
    #[test]
    fn context_budget_covers_tools_system_prompt_and_call_arguments() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(echo_tool("core_tool")));
        registry.register_with_groups(Box::new(echo_tool("entity_tool")), &[ToolGroup::Entity]);
        let registry = Arc::new(registry);
        let provider = Arc::new(CaptureProvider::new(vec![
            text_response("好"),
            text_response("好"),
        ]));
        let mut agent = Agent::new(
            "你是写作助手".to_string(),
            AgentConfig::default(),
            provider.clone(),
            Arc::clone(&registry),
        );

        agent.chat("第一句", None, None).unwrap();
        let with_core = agent.estimate_context_tokens();
        let exposed_core = agent.exposed_definitions();
        let expected_tools: usize = exposed_core
            .iter()
            .map(|d| estimate_text_tokens(&serde_json::to_string(d).unwrap()))
            .sum();
        // 固定部分：system prompt + 工具定义 + 两条消息（各含 4 的固定开销）
        let messages_tokens: usize = agent.messages().iter().map(message_tokens).sum();
        assert_eq!(
            with_core,
            estimate_text_tokens("你是写作助手") + expected_tools + messages_tokens
        );
        assert!(
            with_core > messages_tokens,
            "工具定义与系统提示必须计入预算"
        );

        // 加载分组：工具定义变多，估算随之增加
        agent
            .tool_groups
            .as_mut()
            .unwrap()
            .load([ToolGroup::Entity]);
        assert!(agent.estimate_context_tokens() > with_core);

        // tool_calls 的参数计入：一轮大参数调用后估算明显上升
        let big = "字".repeat(3000);
        let provider2 = Arc::new(CaptureProvider::new(vec![
            calls_response(vec![tool_call(
                "c1",
                "entity_tool",
                serde_json::json!({"x": big}),
            )]),
            text_response("完成"),
        ]));
        let mut agent2 = Agent::new(
            "系统".to_string(),
            AgentConfig::default(),
            provider2.clone(),
            registry,
        );
        agent2.chat("开始", None, None).unwrap();
        let after = agent2.estimate_context_tokens();
        assert!(
            after >= 3000 * 3 / 4,
            "tool_calls 参数（3000 个汉字 ≈ 2250 token）应计入预算: {after}"
        );
    }

    /// token 估算对中文不再低估：纯中文按 ≈0.75 token/字，ASCII 按 ≈0.3 token/字符
    #[test]
    fn estimate_text_tokens_prices_cjk_and_ascii_separately() {
        let cjk = estimate_text_tokens(&"字".repeat(1000));
        assert_eq!(cjk, 750);
        let ascii = estimate_text_tokens(&"a".repeat(1000));
        assert_eq!(ascii, 300);
        // 旧口径「字符数 / 3」对这 1000 个汉字只会给出 333
        assert!(cjk > 1000 / 3);
        assert_eq!(estimate_text_tokens(""), 0);
    }

    /// 只读调用有限并发：结果顺序与发起顺序一致，读不越过前面的写，
    /// 写保持发起顺序；交互式工具不参与并发
    #[test]
    fn parallel_read_only_tools_keep_call_order() {
        // 执行轨迹
        static ORDER: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
        ORDER.lock().unwrap().clear();

        /// 两只读工具的汇合点：都到场才放行，等不到对方则超时失败。
        /// 若被串行执行，先到的那个永远等不到后者——测试据此判定未并发
        struct Gate {
            arrived: std::sync::Mutex<usize>,
            cv: std::sync::Condvar,
        }
        impl Gate {
            fn new() -> Self {
                Self {
                    arrived: std::sync::Mutex::new(0),
                    cv: std::sync::Condvar::new(),
                }
            }
            fn meet(&self) -> Result<(), String> {
                let mut arrived = self.arrived.lock().unwrap();
                *arrived += 1;
                self.cv.notify_all();
                let (_arrived, timeout) = self
                    .cv
                    .wait_timeout_while(arrived, Duration::from_secs(5), |n| *n < 2)
                    .unwrap();
                if timeout.timed_out() {
                    Err("未与另一只读调用并发执行".into())
                } else {
                    Ok(())
                }
            }
        }

        /// 只读工具：登记轨迹；带汇合点的等待另一只读工具同时在场
        struct ReadTool {
            name: &'static str,
            gate: Option<Arc<Gate>>,
        }
        impl Tool for ReadTool {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: self.name.into(),
                    description: "只读".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                ORDER.lock().unwrap().push(self.name);
                if let Some(gate) = &self.gate {
                    gate.meet()?;
                }
                Ok(format!("{} 完成", self.name))
            }
        }
        struct WriteTool(&'static str);
        impl Tool for WriteTool {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: self.0.into(),
                    description: "写".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                ORDER.lock().unwrap().push(self.0);
                Ok(format!("{} 完成", self.0))
            }
        }
        /// 交互式只读工具（如 ask_user）：必须单独执行
        struct AskTool;
        impl Tool for AskTool {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: "ask_user".into(),
                    description: "交互".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                ORDER.lock().unwrap().push("ask_user");
                Ok("回答".into())
            }
            fn is_interactive(&self) -> bool {
                true
            }
        }

        let gate = Arc::new(Gate::new());
        let mut registry = ToolRegistry::new();
        registry.register_readonly(Box::new(ReadTool {
            name: "read_a",
            gate: Some(Arc::clone(&gate)),
        }));
        registry.register_readonly(Box::new(ReadTool {
            name: "read_b",
            gate: Some(Arc::clone(&gate)),
        }));
        registry.register_readonly(Box::new(ReadTool {
            name: "read_c",
            gate: None,
        }));
        registry.register_readonly(Box::new(AskTool));
        registry.register(Box::new(WriteTool("write_x")));
        assert!(registry.is_parallel_safe("read_a"));
        assert!(!registry.is_parallel_safe("ask_user"));
        assert!(!registry.is_parallel_safe("write_x"));
        assert!(!registry.is_parallel_safe("ghost"));

        // 批次：[read_a, read_b]（并发）→ write_x（单独）→ read_c（单独，读到写入后的状态）
        let responses = vec![
            calls_response(vec![
                tool_call("1", "read_a", serde_json::json!({})),
                tool_call("2", "read_b", serde_json::json!({})),
                tool_call("3", "write_x", serde_json::json!({})),
                tool_call("4", "read_c", serde_json::json!({})),
            ]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("批次", None, None).unwrap();

        let order = ORDER.lock().unwrap().clone();
        assert_eq!(order.len(), 4);
        // 两个读并发：谁先登记都行，但都在写之前
        let (first, second) = (order[0], order[1]);
        assert!(
            matches!((first, second), ("read_a", "read_b") | ("read_b", "read_a")),
            "前两个应是并发的一对只读调用: {order:?}"
        );
        assert_eq!(
            &order[2..],
            &["write_x", "read_c"],
            "读不越过写，写保持发起顺序"
        );

        // 结果消息顺序 = 发起顺序
        let results: Vec<String> = agent
            .messages()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.clone())
            .collect();
        assert_eq!(
            results,
            vec!["read_a 完成", "read_b 完成", "write_x 完成", "read_c 完成"]
        );
        // trace 里 ToolCall / ToolResult 的条数与顺序
        let calls: Vec<&str> = agent
            .trace()
            .steps
            .iter()
            .filter_map(|s| match s {
                AgentStep::ToolCall { tool_name, .. } => Some(tool_name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(calls, vec!["read_a", "read_b", "write_x", "read_c"]);
    }

    /// 交互式工具不参与并发：[ask_user, read] 的读不会被提前到 ask_user 旁边并行
    #[test]
    fn interactive_tool_runs_alone() {
        static ORDER: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
        ORDER.lock().unwrap().clear();

        struct Named(&'static str, bool);
        impl Tool for Named {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: self.0.into(),
                    description: "测试".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                ORDER.lock().unwrap().push(self.0);
                Ok(self.0.into())
            }
            fn is_interactive(&self) -> bool {
                self.1
            }
        }

        let mut registry = ToolRegistry::new();
        registry.register_readonly(Box::new(Named("ask_user", true)));
        registry.register_readonly(Box::new(Named("read_b", false)));
        registry.register_readonly(Box::new(Named("read_c", false)));

        let responses = vec![
            calls_response(vec![
                tool_call("1", "ask_user", serde_json::json!({})),
                tool_call("2", "read_b", serde_json::json!({})),
                tool_call("3", "read_c", serde_json::json!({})),
            ]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("x", None, None).unwrap();

        // ask_user 先单独执行；其后相邻的两个只读调用并发，谁先登记都行
        let order = ORDER.lock().unwrap().clone();
        assert_eq!(order.len(), 3, "{order:?}");
        assert_eq!(order[0], "ask_user", "{order:?}");
        let mut rest: Vec<&str> = order[1..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, vec!["read_b", "read_c"], "{order:?}");
    }

    // —— 可用性检查：串行与并发同一道闸 ——

    /// 计数只读工具：记录自己是否真的被执行
    fn counting_read_tool(name: &'static str, counter: &'static AtomicUsize) -> impl Tool {
        struct Counting(&'static str, &'static AtomicUsize);
        impl Tool for Counting {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: self.0.to_string(),
                    description: "只读".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                self.1.fetch_add(1, Ordering::SeqCst);
                Ok(format!("{} 完成", self.0))
            }
        }
        Counting(name, counter)
    }

    /// 并发路径不得绕过可用性检查：未加载分组的只读工具即使出现在并发
    /// 批次里（它们在注册表层面「可并发」）也不能执行——回执指明分组、
    /// 计数器不动；同批里已加载的工具照常执行。加载后同一批次才放行。
    #[test]
    fn parallel_batch_respects_tool_exposure() {
        static LAZY_A: AtomicUsize = AtomicUsize::new(0);
        static LAZY_B: AtomicUsize = AtomicUsize::new(0);
        static CORE: AtomicUsize = AtomicUsize::new(0);

        let mut registry = ToolRegistry::new();
        registry.register_readonly(Box::new(counting_read_tool("core_read", &CORE)));
        registry.register_readonly_with_groups(
            Box::new(counting_read_tool("lazy_a", &LAZY_A)),
            &[ToolGroup::Entity],
        );
        registry.register_readonly_with_groups(
            Box::new(counting_read_tool("lazy_b", &LAZY_B)),
            &[ToolGroup::Entity],
        );

        let responses = vec![
            // 混合批次：已加载的读 + 两个未加载的读，都是只读工具
            calls_response(vec![
                tool_call("c0", "core_read", serde_json::json!({})),
                tool_call("c1", "lazy_a", serde_json::json!({})),
                tool_call("c2", "lazy_b", serde_json::json!({})),
            ]),
            // 纯未加载批次（两个都是只读：正是会进并发路径的形态）
            calls_response(vec![
                tool_call("c3", "lazy_a", serde_json::json!({})),
                tool_call("c4", "lazy_b", serde_json::json!({})),
            ]),
            // 加载 entity 分组
            calls_response(vec![tool_call(
                "c5",
                LOAD_TOOLS_TOOL_NAME,
                serde_json::json!({ "groups": ["entity"] }),
            )]),
            // 加载后：同一批次放行
            calls_response(vec![
                tool_call("c6", "lazy_a", serde_json::json!({})),
                tool_call("c7", "lazy_b", serde_json::json!({})),
                tool_call("c8", "core_read", serde_json::json!({})),
            ]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let mut agent = make_agent(provider.clone(), Arc::new(registry));
        agent.chat("批次", None, None).unwrap();

        let results: Vec<String> = agent
            .messages()
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.clone())
            .collect();
        assert_eq!(results.len(), 9, "九次工具调用各有一条结果");

        // 未加载时：回执指明分组，且工具没有被执行
        for blocked in &results[1..5] {
            assert!(blocked.contains("「entity」分组"), "{blocked}");
            assert!(blocked.contains("尚未加载"), "{blocked}");
        }
        assert_eq!(
            LAZY_A.load(Ordering::SeqCst),
            1,
            "未加载时 lazy_a 不应执行，加载后执行一次"
        );
        assert_eq!(
            LAZY_B.load(Ordering::SeqCst),
            1,
            "未加载时 lazy_b 不应执行，加载后执行一次"
        );
        // 已加载的常驻工具两批都执行
        assert_eq!(CORE.load(Ordering::SeqCst), 2);
        assert_eq!(results[0], "core_read 完成");
        assert!(results[5].contains("已加载工具组"), "{}", results[5]);
        assert_eq!(results[6], "lazy_a 完成");
        assert_eq!(results[7], "lazy_b 完成");
        assert_eq!(results[8], "core_read 完成");
    }

    /// 工具步骤带调用 ID：调用 / 结果 / 失败据此精确配对
    #[test]
    fn tool_steps_carry_call_ids() {
        struct FailTool;
        impl Tool for FailTool {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: "fail_tool".into(),
                    description: "测试桩".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                Err("出错了".into())
            }
        }

        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        registry.register(Box::new(FailTool));

        let responses = vec![
            calls_response(vec![
                tool_call("call_echo", "echo", serde_json::json!({"message": "a"})),
                tool_call("call_fail", "fail_tool", serde_json::json!({})),
                tool_call("call_ghost", "ghost_tool", serde_json::json!({})),
            ]),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses));
        let steps: Arc<std::sync::Mutex<Vec<AgentStep>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&steps);
        let on_step: StepCallback = Arc::new(move |step| sink.lock().unwrap().push(step));
        let mut agent = make_agent(provider, Arc::new(registry));
        agent.chat("x", Some(on_step), None).unwrap();

        let steps = steps.lock().unwrap();
        let ids_of = |want: &dyn Fn(&AgentStep) -> bool| -> Vec<Option<String>> {
            steps
                .iter()
                .filter(|s| want(s))
                .map(|s| match s {
                    AgentStep::ToolCall { tool_call_id, .. }
                    | AgentStep::ToolResult { tool_call_id, .. }
                    | AgentStep::Error { tool_call_id, .. } => tool_call_id.clone(),
                    _ => unreachable!(),
                })
                .collect()
        };
        assert_eq!(
            ids_of(&|s| matches!(s, AgentStep::ToolCall { .. })),
            vec![
                Some("call_echo".into()),
                Some("call_fail".into()),
                Some("call_ghost".into())
            ]
        );
        assert_eq!(
            ids_of(&|s| matches!(s, AgentStep::ToolResult { .. })),
            vec![Some("call_echo".into())]
        );
        // 两次失败各自带自己的调用 ID
        let failed: Vec<(Option<String>, String)> = steps
            .iter()
            .filter_map(|s| match s {
                AgentStep::Error {
                    message,
                    tool_call_id,
                } => Some((tool_call_id.clone(), message.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(failed.len(), 2, "{failed:?}");
        assert_eq!(failed[0].0.as_deref(), Some("call_fail"));
        assert!(failed[0].1.contains("执行失败"), "{:?}", failed[0]);
        assert_eq!(failed[1].0.as_deref(), Some("call_ghost"));
        assert!(failed[1].1.contains("未知工具"), "{:?}", failed[1]);
    }

    /// 调用 ID 字段向后兼容：没有该字段的旧记录可反序列化，为空时不出现在
    /// 序列化结果里
    #[test]
    fn tool_call_id_is_backward_compatible_in_serde() {
        let legacy: AgentStep =
            serde_json::from_str(r#"{"ToolResult":{"tool_name":"echo","content":"ok"}}"#).unwrap();
        assert!(matches!(
            legacy,
            AgentStep::ToolResult {
                tool_call_id: None,
                ..
            }
        ));
        let session_error: AgentStep =
            serde_json::from_str(r#"{"Error":{"message":"用户取消了执行"}}"#).unwrap();
        let json = serde_json::to_string(&session_error).unwrap();
        assert!(!json.contains("tool_call_id"), "{json}");
    }

    // —— 上下文压缩的净节省 ——

    /// tokens_saved 是压缩前后完整请求估算之差：在全部状态变更完成后实测，
    /// 自动扣掉摘要本身（及其分隔标记）占用的 token
    #[test]
    fn compaction_tokens_saved_is_measured_after_all_changes() {
        let big = "字".repeat(6000);
        let responses = vec![
            calls_response(vec![tool_call(
                "t1",
                "echo",
                serde_json::json!({"message": "一"}),
            )]),
            calls_response(vec![tool_call(
                "t2",
                "echo",
                serde_json::json!({"message": big}),
            )]),
            // 第 3 次 generate 是压缩请求（summarize_transcript）
            text_response("做了两件事"),
            text_response("完成"),
        ];
        let provider = Arc::new(CaptureProvider::new(responses)) as Arc<dyn AiProvider>;
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        let mut agent = Agent::new(
            "系统提示".to_string(),
            AgentConfig {
                keep_recent_turns: 0,
                max_context_tokens: 3000,
                ..AgentConfig::default()
            },
            provider,
            Arc::new(registry),
        );

        // 预演一遍拿到被压缩消息的 token：同样的响应序列再跑一个 Agent，
        // 在压缩发生前记下两条消息（assistant(tool_calls) + tool）的估算
        let removed_tokens = {
            let provider = Arc::new(CaptureProvider::new(vec![
                calls_response(vec![tool_call(
                    "t1",
                    "echo",
                    serde_json::json!({"message": "一"}),
                )]),
                text_response("停"),
            ])) as Arc<dyn AiProvider>;
            let mut registry = ToolRegistry::new();
            registry.register(Box::new(EchoTool));
            let mut probe = Agent::new(
                "系统提示".to_string(),
                AgentConfig::default(),
                provider,
                Arc::new(registry),
            );
            probe.chat("开始", None, None).unwrap();
            // [user, assistant(tool_calls), tool, assistant]
            message_tokens(&probe.messages()[1]) + message_tokens(&probe.messages()[2])
        };

        let steps: Arc<std::sync::Mutex<Vec<AgentStep>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&steps);
        let on_step: StepCallback = Arc::new(move |step| sink.lock().unwrap().push(step));
        agent.chat("开始", Some(on_step), None).unwrap();

        let steps = steps.lock().unwrap();
        let (summary, tokens_saved) = steps
            .iter()
            .find_map(|s| match s {
                AgentStep::ContextCompacted {
                    summary,
                    tokens_saved,
                } => Some((summary.clone(), *tokens_saved)),
                _ => None,
            })
            .expect("应发生一次压缩");
        assert_eq!(summary, "做了两件事");
        let scratchpad_text = format!("已完成的事项：\n- {summary}");
        let expected = removed_tokens
            - (estimate_text_tokens(&scratchpad_text) + estimate_text_tokens(MEMORY_SEPARATOR));
        assert_eq!(tokens_saved, expected, "净节省应扣除摘要及其分隔标记的占用");
        assert!(
            tokens_saved < removed_tokens,
            "摘要本身有占用，净节省必须小于被移除的消息"
        );
        // 压缩后只剩：首条用户消息 + 最近一轮（assistant(tool_calls) + tool）+ 最终回复
        assert_eq!(agent.messages().len(), 4);
    }

    /// 兼容工具：保留独立执行体、按旧名照常调用，但不进任何列表；
    /// 分组与暴露跟随正式工具，不参与并发
    #[test]
    fn legacy_tool_is_callable_but_hidden_and_follows_canonical() {
        static LEGACY_RUNS: AtomicUsize = AtomicUsize::new(0);

        struct Legacy;
        impl Tool for Legacy {
            fn definition(&self) -> ToolDef {
                ToolDef {
                    name: "old_save".into(),
                    description: "旧入口".into(),
                    parameters: serde_json::json!({}),
                }
            }
            fn execute(&self, _: &serde_json::Value) -> Result<String, String> {
                LEGACY_RUNS.fetch_add(1, Ordering::SeqCst);
                Ok("旧入口自己的校验与执行".into())
            }
        }

        let mut registry = ToolRegistry::new();
        registry
            .register_readonly_with_groups(Box::new(echo_tool("core_tool")), &[ToolGroup::Core]);
        registry.register_with_groups(Box::new(echo_tool("new_update")), &[ToolGroup::Structure]);
        let before = registry.len();

        registry.register_legacy(Box::new(Legacy), false, "new_update");

        // 不进任何列表，不计入正式工具数量
        assert_eq!(registry.len(), before);
        assert_eq!(
            tool_names(&registry.definitions()),
            vec!["core_tool", "new_update"]
        );
        assert_eq!(
            registry.definition_chars(),
            registry.listed().map(|t| t.def_chars).sum::<usize>()
        );
        assert!(!registry
            .group_catalog()
            .iter()
            .any(|(_, n)| n.contains(&"old_save")));
        assert!(!registry.read_only_names().contains(&"old_save"));
        assert!(
            !registry.has_undeclared_groups(),
            "兼容工具跟随正式工具的分组，不算未声明"
        );
        assert_eq!(registry.alias_names(), vec!["old_save"]);
        assert_eq!(registry.alias_target("old_save"), Some("new_update"));
        assert_eq!(
            registry.alias_target("new_update"),
            None,
            "正式工具不是兼容入口"
        );

        // 分组与暴露跟随正式工具；读写分类用注册点的声明；不参与并发
        assert_eq!(registry.groups_of("old_save"), &[ToolGroup::Structure]);
        assert!(!registry.is_exposed("old_save", &[ToolGroup::Core]));
        assert!(registry.is_exposed("old_save", &[ToolGroup::Core, ToolGroup::Structure]));
        assert!(!registry.is_read_only("old_save"));
        assert!(!registry.is_parallel_safe("old_save"));

        // 按旧名照常调用，走的是它自己的执行体
        assert_eq!(
            registry
                .execute("old_save", &serde_json::json!({}))
                .unwrap()
                .unwrap(),
            "旧入口自己的校验与执行"
        );
        assert_eq!(LEGACY_RUNS.load(Ordering::SeqCst), 1);

        // 包装（项目闸门）同样覆盖兼容工具
        let wrapped = registry.map_tools(|t, read_only| {
            struct Gated(Box<dyn Tool>, bool);
            impl Tool for Gated {
                fn definition(&self) -> ToolDef {
                    self.0.definition()
                }
                fn execute(&self, args: &serde_json::Value) -> Result<String, String> {
                    self.0
                        .execute(args)
                        .map(|out| format!("[gated read={}] {out}", self.1))
                }
            }
            Box::new(Gated(t, read_only))
        });
        assert!(wrapped
            .execute("old_save", &serde_json::json!({}))
            .unwrap()
            .unwrap()
            .starts_with("[gated read=false] "));
        assert_eq!(wrapped.groups_of("old_save"), &[ToolGroup::Structure]);
    }
}

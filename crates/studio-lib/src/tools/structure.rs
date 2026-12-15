//! 文档结构工具：编译检查、结构概览、章节/场景的增删改。

use story_ai_runtime::{Tool, ToolDef};
use story_ir::StableId;

use super::{
    get_json_array_opt, get_str, get_str_opt, no_args, normalize_object_items, object_schema, Page,
    Prop, ToolContext,
};

// ============================================================================
// compile_check
// ============================================================================

pub struct CompileCheckTool {
    ctx: ToolContext,
}
impl CompileCheckTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for CompileCheckTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "compile_check".into(),
            description: "运行编译器，返回诊断结果（错误/警告/提示），并附加时间线连续性校验：\
            按阅读序比较各场景的 story_time，时间倒流会报 timeline_regression 警告。\
            一轮修改后调用，核对改动的一致性。"
                .into(),
            parameters: no_args(),
        }
    }

    fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
        let result = crate::compile::compile_project(&self.ctx.project_dir)
            .map_err(|e| format!("编译失败: {e}"))?;
        let diagnostics = result.diagnostics;
        // 时间线倒流校验（依赖纪元表，附在编译器之后一并报告）
        let timeline = crate::timeline::continuity_warnings(&self.ctx.paths());
        if diagnostics.is_empty() && timeline.is_empty() {
            return Ok("编译通过，无诊断问题。".to_string());
        }

        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == story_compiler::Severity::Error)
            .collect();
        let warnings: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == story_compiler::Severity::Warning)
            .collect();
        let hints: Vec<_> = diagnostics
            .iter()
            .filter(|d| {
                matches!(
                    d.severity,
                    story_compiler::Severity::Hint | story_compiler::Severity::Info
                )
            })
            .collect();

        let mut report = format!(
            "编译结果: {} 错误, {} 警告, {} 提示\n",
            errors.len(),
            warnings.len(),
            hints.len()
        );
        for e in &errors {
            report.push_str(&format!("  ❌ ERROR [{}]: {}\n", e.code, e.message));
        }
        for w in &warnings {
            report.push_str(&format!("  ⚠️ WARNING [{}]: {}\n", w.code, w.message));
        }
        for h in &hints {
            report.push_str(&format!("  💡 HINT [{}]: {}\n", h.code, h.message));
        }
        if !timeline.is_empty() {
            report.push_str(&format!("时间线连续性: {} 处疑似倒流\n", timeline.len()));
            for w in &timeline {
                report.push_str(&format!("  ⚠️ WARNING [timeline_regression]: {w}\n"));
            }
        }
        Ok(report)
    }
}

// ============================================================================
// get_structure
// ============================================================================

pub struct GetStructureTool {
    ctx: ToolContext,
}
impl GetStructureTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for GetStructureTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "get_structure".into(),
            description: "获取项目文档结构概览：书籍 → 章节两级，每章附场景数。\
            传 chapter_id 可列出该章的场景明细（各场景标题与片段数）。\
            章节很多时概览分页返回（limit / offset）。"
                .into(),
            parameters: object_schema(vec![
                (
                    "chapter_id",
                    "string",
                    "可选：只展开该章节的场景列表（如 ch_0001）",
                    false,
                ),
                (
                    "limit",
                    "integer",
                    "概览模式每页的章节数（默认 100）",
                    false,
                ),
                (
                    "offset",
                    "integer",
                    "概览模式跳过前多少章（分页，默认 0）",
                    false,
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let parse_output = self.ctx.parse()?;
        let doc = &parse_output.ir.document;

        let (book_id, book_title) = doc
            .all_nodes()
            .find_map(|(id, n)| {
                if let story_ir::DocNode::Book(b) = n {
                    Some((id.clone(), b.title.clone()))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| (StableId::new_unchecked("b_0001"), "未命名".to_string()));

        let chapter_ids = doc.children_of(&book_id);

        // 下钻模式：只展开指定章节的场景
        if let Some(ch_id) = get_str_opt(arguments, "chapter_id") {
            let sid = StableId::new_unchecked(&ch_id);
            if doc.get_chapter(&sid).is_none() {
                return Err(format!("章节 '{ch_id}' 不存在"));
            }
            let ch_title = doc
                .get_chapter(&sid)
                .map(|c| c.title.clone())
                .unwrap_or_default();
            let mut result = format!("章节: {ch_title} ({ch_id})\n");
            for sc_id in doc.children_of(&sid) {
                let sc_title = doc
                    .get_scene(sc_id)
                    .and_then(|s| s.title.as_deref())
                    .unwrap_or("无标题");
                let frag_count = doc.children_of(sc_id).len();
                result.push_str(&format!(
                    "  场景: {sc_title} ({sc_id}) [{frag_count} 片段]\n"
                ));
            }
            if doc.children_of(&sid).is_empty() {
                result.push_str("  （无场景）\n");
            }
            return Ok(result);
        }

        // 概览模式：场景折叠为计数，长篇几百章时按页返回，输出保持有界
        let total = chapter_ids.len();
        let paging = Page::from_args(arguments, 100, 500);
        if paging.is_beyond(total) {
            return Ok(paging.beyond_message(total, "章"));
        }
        let window = paging.window(total);
        let page: Vec<&StableId> = chapter_ids[window.clone()].iter().collect();

        let mut result = format!("书籍: {book_title} ({book_id})\n");
        for ch_id in &page {
            let ch_title = doc
                .get_chapter(ch_id)
                .map(|c| c.title.as_str())
                .unwrap_or("?");
            result.push_str(&format!(
                "  章节: {ch_title} ({ch_id}) [{} 场景]\n",
                doc.children_of(ch_id).len()
            ));
        }
        if total == 0 {
            result.push_str("  （无章节）\n");
        } else {
            let range = if window.end < total {
                format!(
                    "，本次显示第 {}–{} 章，传 offset={} 查看后续",
                    window.start + 1,
                    window.end,
                    window.end
                )
            } else if window.start > 0 {
                format!("，显示第 {}–{} 章", window.start + 1, window.end)
            } else {
                String::new()
            };
            result.push_str(&format!(
                "\n（共 {total} 章{range}；要看某章的场景明细，传 chapter_id 下钻）\n"
            ));
        }
        Ok(result)
    }
}

// ============================================================================
// create_scene
// ============================================================================

pub struct CreateSceneTool {
    ctx: ToolContext,
}
impl CreateSceneTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for CreateSceneTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "create_scene".into(),
            description: "在指定章节下创建新场景。可选传入 initial_text 直接写入首个片段，\
            建场与开笔一次完成。"
                .into(),
            parameters: object_schema(vec![
                ("chapter_id", "string", "所属章节 ID（如 ch_01）", true),
                ("title", "string", "场景标题", true),
                ("pov_character_id", "string", "POV 角色 ID", false),
                (
                    "initial_text",
                    "string",
                    "首个片段正文（可选；高速写作时建场即开笔，正文较长也可后续再写）",
                    false,
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let chapter_id = get_str(arguments, "chapter_id")?;
        let title = get_str(arguments, "title")?;
        let pov = get_str_opt(arguments, "pov_character_id");
        let initial_text = get_str_opt(arguments, "initial_text");

        let paths = self.ctx.paths();
        let (new_id, fragment_id) = crate::mutations::create_scene_with_fragment(
            &paths,
            &chapter_id,
            &title,
            pov.as_deref(),
            initial_text.as_deref(),
            crate::stats::WriteSource::Ai,
        )
        .map_err(|e| e.to_string())?;

        let fragment_note = match &fragment_id {
            Some(fid) => format!(
                "，首个片段已写入: {fid}（续写用 write_fragment_text / append_fragment_text）"
            ),
            None => String::new(),
        };
        Ok(format!(
            "场景已创建: id={new_id}, title={title}, chapter={chapter_id}, pov={}{}",
            pov.as_deref().unwrap_or("未设置"),
            fragment_note
        ))
    }
}

// ============================================================================
// create_chapter
// ============================================================================

pub struct CreateChapterTool {
    ctx: ToolContext,
}
impl CreateChapterTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for CreateChapterTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "create_chapter".into(),
            description:
                "创建新章节。若章节脉络里存在标题相同的待写虚拟章，会自动回填 chapter_id 关联；\
            标题只是相近时不自动关联，回执会提示手动确认。"
                    .into(),
            parameters: object_schema(vec![(
                "title",
                "string",
                "章节标题（如：第一章 雨夜）",
                true,
            )]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let title = get_str(arguments, "title")?;
        let paths = self.ctx.paths();
        let (new_id, link) =
            crate::mutations::create_chapter_linked(&paths, &title).map_err(|e| e.to_string())?;
        let mut msg = format!("章节已创建: id={new_id}, title={title}");
        match link {
            crate::mutations::OutlineLinkOutcome::Linked(outline_title) => {
                msg.push_str(&format!(
                    "\n✅ 已自动关联脉络「{outline_title}」并回填 chapter_id"
                ));
            }
            crate::mutations::OutlineLinkOutcome::NearMiss(outline_title) => {
                msg.push_str(&format!(
                    "\n⚠️ 脉络「{outline_title}」标题与本章相近但未精确同名，未自动关联；\
                    若是同一章，请用 update_chapter_outline 手动回填 chapter_id={new_id}"
                ));
            }
            crate::mutations::OutlineLinkOutcome::NoCandidate => {}
        }
        Ok(msg)
    }
}

// ============================================================================
// update_chapter
// ============================================================================

pub struct UpdateChapterTool {
    ctx: ToolContext,
}
impl UpdateChapterTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for UpdateChapterTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "update_chapter".into(),
            description: "修改章节的标题或 symbol，只更新提供的字段。".into(),
            parameters: object_schema(vec![
                ("chapter_id", "string", "章节 ID（如 ch_01）", true),
                ("title", "string", "新标题", false),
                ("symbol", "string", "新 symbol（传空字符串清除）", false),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let chapter_id = get_str(arguments, "chapter_id")?;
        let title = get_str_opt(arguments, "title");
        let symbol = get_str_opt(arguments, "symbol");

        if title.is_none() && symbol.is_none() {
            return Err("至少提供一个要修改的字段（title 或 symbol）".into());
        }

        let paths = self.ctx.paths();
        let changes = crate::mutations::update_chapter(
            &paths,
            &chapter_id,
            title.as_deref(),
            symbol.as_deref(),
        )
        .map_err(|e| e.to_string())?;

        Ok(format!("章节 {chapter_id} 已更新: {}", changes.join(", ")))
    }
}

// ============================================================================
// delete_chapter
// ============================================================================

pub struct DeleteChapterTool {
    ctx: ToolContext,
}
impl DeleteChapterTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for DeleteChapterTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "delete_chapter".into(),
            description: "删除章节及其下所有场景和片段（级联删除，不可恢复）。\
            已关联的章节脉络自动解除关联（退回虚拟章），进度 writing/completed 随正文删除回退 planned。\
            属难以撤销的操作，执行前先用 ask_user 向用户复核。".into(),
            parameters: object_schema(vec![(
                "chapter_id",
                "string",
                "要删除的章节 ID（如 ch_01）",
                true,
            )]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let chapter_id = get_str(arguments, "chapter_id")?;
        let paths = self.ctx.paths();
        let outcome =
            crate::mutations::delete_chapter(&paths, &chapter_id).map_err(|e| e.to_string())?;
        let mut msg = format!("章节 {chapter_id} 及其下所有场景、片段已删除");
        if let Some((outline_title, reverted)) = outcome.unlinked {
            msg.push_str(&format!(
                "；已解除脉络「{outline_title}」的关联（设计记录保留，退回虚拟章）"
            ));
            if let Some(prev) = reverted {
                msg.push_str(&format!(
                    "，进度 {prev} → planned（正文已删，进度随正文回退；重新动笔时会再次自动推进）"
                ));
            }
        }
        for note in outcome.thread_notes {
            msg.push_str(&format!("\n{note}"));
        }
        Ok(msg)
    }
}

// ============================================================================
// split_content / merge_content — 场景级与片段级的拆分、合并
// ============================================================================

/// 拆分：场景级（按片段边界切成两个场景）与片段级（按正文标记切成两个片段）。
///
/// 两种粒度的拆分点含义不同（片段 ID / 正文原文），由 `at` 按 `scope` 解释；
/// 片段级的执行体在 [`super::knowledge::split_fragment`]。
pub struct SplitContentTool {
    ctx: ToolContext,
}
impl SplitContentTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for SplitContentTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "split_content".into(),
            description: "拆分。scope=scene：把场景拆成两个——拆分点片段及其之后的片段移入新场景，新场景插到原场景之后，\
            片段文件与锚点不动（单章容量超标时用）。scope=fragment：把片段拆成两个——在标记文本之后切开，\
            后半成为紧随其后的新片段（原片段锚点保留在前半，后半自动重跑指代锚定）。\
            拆分前先 read_text 确认拆分点。"
                .into(),
            parameters: object_schema(vec![
                Prop::enumerated(
                    "scope",
                    &["scene", "fragment"],
                    "拆分粒度：scene=场景 / fragment=片段",
                    true,
                ),
                (
                    "id",
                    "string",
                    "目标 ID（与 scope 对应）：场景如 sc_01_01，片段如 f_0001",
                    true,
                ).into(),
                (
                    "at",
                    "string",
                    "拆分点：scope=scene 填片段 ID（该片段及其之后移入新场景，不能是第一个片段）；\
                    scope=fragment 填正文中的一句原文（如\"林风转身离开。\"，在该文本之后拆分）",
                    true,
                ).into(),
                (
                    "new_title",
                    "string",
                    "（scope=scene）新场景标题（省略为「原标题（下）」）",
                    false,
                ).into(),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        match get_str(arguments, "scope")?.as_str() {
            "scene" => {
                let scene_id = get_str(arguments, "id")?;
                let at = get_str(arguments, "at")?;
                let new_title = get_str_opt(arguments, "new_title");
                let new_id = crate::mutations::split_scene(
                    &self.ctx.paths(),
                    &scene_id,
                    &at,
                    new_title.as_deref(),
                )
                .map_err(|e| e.to_string())?;
                Ok(format!(
                    "场景已拆分：{scene_id} 保留前半，新场景 {new_id} 承接拆分点之后的片段（已插到其后）"
                ))
            }
            "fragment" => super::knowledge::split_fragment(
                &self.ctx,
                &get_str(arguments, "id")?,
                &get_str(arguments, "at")?,
            ),
            other => Err(format!("scope 需为 scene / fragment，收到: {other}")),
        }
    }
}

/// 合并：场景级（同章两个场景并场）与片段级（两个片段并段）。
///
/// 片段级的执行体在 [`super::knowledge::merge_fragments`]。
pub struct MergeContentTool {
    ctx: ToolContext,
}
impl MergeContentTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for MergeContentTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "merge_content".into(),
            description: "合并：把 secondary 并入 primary 后删除 secondary。scope=scene：合并同章两个场景——secondary 的片段\
            按序追加到 primary 末尾（节奏拖沓、需并场删减时用）；scope=fragment：合并两个片段——正文与锚点合并，锚点去重。\
            建议只合并相邻对象（非相邻合并可能影响叙事顺序），合并前先 read_text 确认内容。"
                .into(),
            parameters: object_schema(vec![
                Prop::enumerated(
                    "scope",
                    &["scene", "fragment"],
                    "合并粒度：scene=场景 / fragment=片段",
                    true,
                ),
                (
                    "primary_id",
                    "string",
                    "合并目标 ID（与 scope 对应；保留此对象，内容追加到其后）",
                    true,
                ).into(),
                (
                    "secondary_id",
                    "string",
                    "被合并的 ID（内容并入 primary 后删除）",
                    true,
                ).into(),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let primary = get_str(arguments, "primary_id")?;
        let secondary = get_str(arguments, "secondary_id")?;
        match get_str(arguments, "scope")?.as_str() {
            "scene" => {
                crate::mutations::merge_scenes(&self.ctx.paths(), &primary, &secondary)
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "场景已合并：{secondary} 的片段已按序并入 {primary}，{secondary} 已移除"
                ))
            }
            "fragment" => super::knowledge::merge_fragments(&self.ctx, &primary, &secondary),
            other => Err(format!("scope 需为 scene / fragment，收到: {other}")),
        }
    }
}

// ============================================================================
// update_scene
// ============================================================================

/// 修改场景属性：单条（scene_id + 字段）或批量（updates 数组）。
///
/// 批量形态承接了原 save_scene_summaries 的职责——通读正文后统一落盘多个
/// 场景的摘要，一次调用替代多次往返。
pub struct UpdateSceneTool {
    ctx: ToolContext,
}
impl UpdateSceneTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for UpdateSceneTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "update_scene".into(),
            description: "修改场景的属性，只更新提供的字段（字符串字段传空字符串表示清除）。\
            story_time 与 gap 是故事时间的两组子字段，互不影响：只传其一时另一项保留现值。\
            修改多个场景用 updates 批量传入（如通读正文后统一保存各场景摘要）；\
            批量时逐项落盘，回执分别列出已更新与未更新的场景及原因。"
                .into(),
            parameters: object_schema(vec![
                ("scene_id", "string", "场景 ID（如 sc_01_02）；单条修改时必填", false).into(),
                ("title", "string", "新标题", false).into(),
                ("pov_character_id", "string", "POV 角色 ID", false).into(),
                ("mood", "string", "情绪基调（如：紧张、温馨、悲壮）", false).into(),
                ("function", "string", "叙事功能（如：铺垫、高潮、转折）", false).into(),
                ("summary", "string", "场景摘要（一句话或一段话概括）", false).into(),
                (
                    "story_time",
                    "string",
                    "故事时间锚：数字（1023-9-15）、历法/相对标签（灵历3217年，非数字按标签原样保存），\
                    或「同上」沿用上一场景",
                    false,
                ).into(),
                (
                    "gap",
                    "string",
                    "与上一场景的时间间隔（如 3天、十年、同一夜；模糊描述合法）",
                    false,
                ).into(),
                Prop::object_array(
                    "updates",
                    "批量修改（与单条参数二选一）：对象数组，每项含 scene_id 及要修改的字段（可选，含义同上）",
                    false,
                    &[
                        ("scene_id", "string", "", true),
                        ("title", "string", "", false),
                        ("pov_character_id", "string", "", false),
                        ("mood", "string", "", false),
                        ("function", "string", "", false),
                        ("summary", "string", "", false),
                        ("story_time", "string", "", false),
                        ("gap", "string", "", false),
                    ],
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let paths = self.ctx.paths();

        // 批量：updates 数组（兼容字符串与原生数组形态）。
        //
        // 整个参数不是对象数组属于调用格式错误，此时什么都没写，直接报错；
        // 数组成立之后逐项处理——任何一项失败（缺 scene_id、场景不存在、没有
        // 可更新的字段）都只记入回执，不中断其余项：中途退出会让已落盘的
        // 前几项无从得知，回执与磁盘对不上。
        if let Some(items) = get_json_array_opt(arguments, "updates")? {
            if items.is_empty() {
                return Err("updates 不能为空数组".into());
            }
            let items = normalize_object_items(items, "updates")?;
            let mut updated: Vec<String> = Vec::new();
            let mut failed: Vec<String> = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let Some(scene_id) = get_str_opt(item, "scene_id") else {
                    failed.push(format!("第 {} 项（缺少参数: scene_id）", i + 1));
                    continue;
                };
                match apply_scene_fields(&paths, &scene_id, item) {
                    Ok(changes) if changes.is_empty() => {
                        failed.push(format!("{scene_id}（字段值与现值相同，未发生变化）"))
                    }
                    Ok(changes) => updated.push(format!("{scene_id}（{}）", changes.join(", "))),
                    Err(e) => failed.push(format!("{scene_id}（{e}）")),
                }
            }
            // 回执按实际落盘结果分列：已写入的 / 未写入的及原因
            if updated.is_empty() {
                return Ok(format!("未更新任何场景: {}", failed.join("；")));
            }
            let mut out = format!("已更新 {} 个场景: {}", updated.len(), updated.join("；"));
            if !failed.is_empty() {
                out.push_str(&format!(
                    "；未更新 {} 个: {}",
                    failed.len(),
                    failed.join("；")
                ));
            }
            return Ok(out);
        }

        let scene_id = get_str(arguments, "scene_id")?;
        match apply_scene_fields(&paths, &scene_id, arguments) {
            Ok(changes) if changes.is_empty() => {
                Ok(format!("场景 {scene_id} 的字段与现值相同，未发生变化。"))
            }
            Ok(changes) => Ok(format!("场景 {scene_id} 已更新: {}", changes.join(", "))),
            Err(e) => Err(e),
        }
    }
}

/// 把一组场景字段应用到指定场景，返回实际变更的字段名（空 = 值未变）。
///
/// 单条形态传工具参数本身；批量形态传 `updates` 的一项。一个字段都没提供时
/// 返回 Err。
fn apply_scene_fields(
    paths: &story_project_format::ProjectPaths,
    scene_id: &str,
    arguments: &serde_json::Value,
) -> Result<Vec<&'static str>, String> {
    let title = get_str_opt(arguments, "title");
    let pov_raw = arguments.get("pov_character_id").and_then(|v| v.as_str());
    let mood_raw = arguments.get("mood").and_then(|v| v.as_str());
    let function_raw = arguments.get("function").and_then(|v| v.as_str());
    let summary_raw = arguments.get("summary").and_then(|v| v.as_str());
    let story_time_raw = arguments.get("story_time").and_then(|v| v.as_str());
    let gap_raw = arguments.get("gap").and_then(|v| v.as_str());

    if title.is_none()
        && pov_raw.is_none()
        && mood_raw.is_none()
        && function_raw.is_none()
        && summary_raw.is_none()
        && story_time_raw.is_none()
        && gap_raw.is_none()
    {
        return Err("至少提供一个要修改的字段".into());
    }

    // story_time 与 gap 是故事时间的两组子字段，合并语义与 write_fragment_text 的
    // scene_time 共用 mutations::resolve_story_time：只提供其一时另一项保留现值，
    // 显式传空串才是清除，全空不落表
    let story_time = if story_time_raw.is_none() && gap_raw.is_none() {
        None // 两组都没提供 = 不修改
    } else {
        Some(crate::mutations::resolve_story_time(
            paths,
            scene_id,
            story_time_raw,
            gap_raw,
        )?)
    };

    let update = crate::mutations::SceneUpdate {
        title: title.as_deref(),
        pov: pov_raw.map(|s| if s.is_empty() { None } else { Some(s) }),
        mood: mood_raw.map(|s| if s.is_empty() { None } else { Some(s) }),
        function: function_raw.map(|s| if s.is_empty() { None } else { Some(s) }),
        summary: summary_raw.map(|s| if s.is_empty() { None } else { Some(s) }),
        story_time,
    };

    // 落盘前后各取一次场景快照：回执只列真正发生变化的字段（传了字段但值
    // 与现值相同，不算更新）
    let before = current_scene(paths, scene_id);
    let changes =
        crate::mutations::update_scene(paths, scene_id, &update).map_err(|e| e.to_string())?;
    match (before, current_scene(paths, scene_id)) {
        (Some(before), Some(after)) => Ok(changes
            .into_iter()
            .filter(|field| scene_field_changed(field, &before, &after))
            .collect()),
        _ => Ok(changes),
    }
}

/// 场景当前的字段快照（场景不存在或结构读取失败时为 `None`）
fn current_scene(
    paths: &story_project_format::ProjectPaths,
    scene_id: &str,
) -> Option<story_project_format::structure_toml::SceneDef> {
    crate::mutations::load_structure(paths)
        .ok()?
        .scene
        .get(scene_id)
        .cloned()
}

/// 某字段在落盘前后是否真的变了
fn scene_field_changed(
    field: &str,
    before: &story_project_format::structure_toml::SceneDef,
    after: &story_project_format::structure_toml::SceneDef,
) -> bool {
    match field {
        "title" => before.title != after.title,
        "pov" => before.pov != after.pov,
        "mood" => before.mood != after.mood,
        "function" => before.function != after.function,
        "summary" => before.summary != after.summary,
        "story_time" => before.story_time != after.story_time,
        _ => true,
    }
}

// ============================================================================
// delete_scene
// ============================================================================

pub struct DeleteSceneTool {
    ctx: ToolContext,
}
impl DeleteSceneTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for DeleteSceneTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "delete_scene".into(),
            description: "删除场景及其下所有片段（级联删除，不可恢复）。\
            指向被删场景/片段的线索叙事锚点会一并清除（线索状态自动回退，回执会列出）。\
            属难以撤销的操作，执行前先用 ask_user 向用户复核。"
                .into(),
            parameters: object_schema(vec![(
                "scene_id",
                "string",
                "要删除的场景 ID（如 sc_01_02）",
                true,
            )]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let scene_id = get_str(arguments, "scene_id")?;
        let paths = self.ctx.paths();
        let notes = crate::mutations::delete_scene(&paths, &scene_id).map_err(|e| e.to_string())?;
        let mut msg = format!("场景 {scene_id} 及其下所有片段已删除");
        for note in notes {
            msg.push_str(&format!("\n{note}"));
        }
        Ok(msg)
    }
}

// ============================================================================
// save_scene_summaries — 兼容入口（不进工具列表，仅按旧名调用时执行）
// ============================================================================

/// 批量保存场景摘要的旧入口。
///
/// 职责已并入 `update_scene` 的 `updates` 批量形态，但旧调用的校验口径更严：
/// 只认 `scene_id` 与 `summary` 两个字段（多余字段一律忽略，不可能借它改动
/// 标题 / POV 等其它属性），且拒绝空摘要。这些约束用参数映射表达不了，
/// 所以保留独立执行体，经 [`ToolRegistry::register_legacy`] 注册：不进任何
/// 工具列表，分组与按需加载跟随 `update_scene`，写锁与其它工具一视同仁。
pub struct SaveSceneSummariesTool {
    ctx: ToolContext,
}
impl SaveSceneSummariesTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for SaveSceneSummariesTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "save_scene_summaries".into(),
            description: "（兼容入口）批量保存场景摘要。".into(),
            parameters: object_schema(vec![Prop::object_array(
                "summaries",
                "对象数组，每项含 scene_id 与 summary",
                true,
                &[
                    ("scene_id", "string", "场景 ID", true),
                    ("summary", "string", "一句话摘要", true),
                ],
            )]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        // summaries 兼容字符串与原生数组两种形态（模型常无视 schema 声明）
        let items = match get_json_array_opt(arguments, "summaries")? {
            Some(items) if !items.is_empty() => normalize_object_items(items, "summaries")?,
            Some(_) => return Err("summaries 不能为空数组".into()),
            None => return Err("缺少参数: summaries".into()),
        };

        let paths = self.ctx.paths();
        let mut saved = Vec::new();
        let mut errors = Vec::new();

        for (i, item) in items.iter().enumerate() {
            // 字段白名单：只取 scene_id 与 summary（get_str 同时拒绝缺省与空串）
            let (scene_id, summary) = match (get_str(item, "scene_id"), get_str(item, "summary")) {
                (Ok(scene_id), Ok(summary)) => (scene_id, summary),
                (Err(e), _) | (_, Err(e)) => {
                    errors.push(format!("第 {} 项: {e}", i + 1));
                    continue;
                }
            };
            if summary.trim().is_empty() {
                errors.push(format!("{scene_id}: 摘要为空"));
                continue;
            }
            // 只写摘要：其余属性一律不带
            let update = crate::mutations::SceneUpdate {
                title: None,
                pov: None,
                mood: None,
                function: None,
                summary: Some(Some(summary.as_str())),
                story_time: None,
            };
            match crate::mutations::update_scene(&paths, &scene_id, &update) {
                Ok(_) => saved.push(scene_id),
                Err(e) => errors.push(format!("{scene_id}: {e}")),
            }
        }

        let mut out = format!("已保存 {} 条场景摘要: {}", saved.len(), saved.join(", "));
        if !errors.is_empty() {
            out.push_str(&format!(
                "；未保存 {} 条（{}）",
                errors.len(),
                errors.join("；")
            ));
        }
        Ok(out)
    }
}

// ============================================================================
// repair_project — 数据一致性修复
// ============================================================================

pub struct RepairProjectTool {
    ctx: ToolContext,
}
impl RepairProjectTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for RepairProjectTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "repair_project".into(),
            description: "一次性修复历史数据的一致性问题（幂等，可重复执行）：\
            清除片段正文里残留的 YAML 块；把断言证据里的片段 ID 重建为证据登记条目；\
            清除章节脉络里指向已不存在物理章节的 chapter_id（条目退回虚拟章）；\
            为已 resolved 但缺 revealed_at 的明线线索回填揭示锚。\
            项目迁移或编译出现大量数据类告警时使用。"
                .into(),
            parameters: no_args(),
        }
    }

    fn execute(&self, _arguments: &serde_json::Value) -> Result<String, String> {
        let report =
            crate::mutations::repair_project(&self.ctx.project_dir).map_err(|e| e.to_string())?;

        if report.fragments_cleaned.is_empty()
            && report.assertions_fixed == 0
            && report.evidence_skipped == 0
            && report.outline_links_cleared.is_empty()
            && report.outline_status_reverted.is_empty()
            && report.thread_anchors_cleared.is_empty()
            && report.threads_revealed_backfilled.is_empty()
            && report.evidence_orphans_removed.is_empty()
        {
            return Ok("检查完成：数据一致，无需修复。".to_string());
        }

        let mut out = String::from("修复完成：\n");
        if !report.fragments_cleaned.is_empty() {
            out.push_str(&format!(
                "  清除正文残留 YAML 块的片段 {} 个: {}\n",
                report.fragments_cleaned.len(),
                report.fragments_cleaned.join(", ")
            ));
        }
        if report.assertions_fixed > 0 {
            out.push_str(&format!(
                "  重建证据引用的断言 {} 条（片段 ID → 证据条目）\n",
                report.assertions_fixed
            ));
        }
        if report.evidence_skipped > 0 {
            out.push_str(&format!(
                "  {} 条证据指向不存在的片段，已保留待人工处理\n",
                report.evidence_skipped
            ));
        }
        if !report.evidence_orphans_removed.is_empty() {
            out.push_str(&format!(
                "  删除孤儿证据条目 {} 个（不再被任何断言引用）: {}\n",
                report.evidence_orphans_removed.len(),
                report.evidence_orphans_removed.join("、")
            ));
        }
        if !report.outline_links_cleared.is_empty() {
            out.push_str(&format!(
                "  清除悬空 chapter_id 的脉络 {} 条（退回虚拟章）: {}\n",
                report.outline_links_cleared.len(),
                report.outline_links_cleared.join("、")
            ));
        }
        if !report.outline_status_reverted.is_empty() {
            out.push_str(&format!(
                "  回退孤儿进度 {} 条（正文已不存在，状态随正文回退；重新动笔时会再次自动推进）: {}\n",
                report.outline_status_reverted.len(),
                report.outline_status_reverted.join("、")
            ));
        }
        if !report.thread_anchors_cleared.is_empty() {
            out.push_str(&format!(
                "  清除悬空叙事锚点 {} 处（指向已删除的场景/片段，状态自动回退；如仍需要请重新 advance_thread 锚定）: {}\n",
                report.thread_anchors_cleared.len(),
                report.thread_anchors_cleared.join("、")
            ));
        }
        if !report.threads_revealed_backfilled.is_empty() {
            out.push_str(&format!(
                "  回填 revealed_at 的已终态线索 {} 条（= resolved_at）: {}\n",
                report.threads_revealed_backfilled.len(),
                report.threads_revealed_backfilled.join("、")
            ));
        }
        Ok(out)
    }
}

// ============================================================================
// set_fragment_anchor — 显式锚点的设置与移除（op=set / remove）
// ============================================================================

pub struct SetFragmentAnchorTool {
    ctx: ToolContext,
}
impl SetFragmentAnchorTool {
    pub fn new(ctx: ToolContext) -> Self {
        Self { ctx }
    }
}

impl Tool for SetFragmentAnchorTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "set_fragment_anchor".into(),
            description: "管理片段的显式锚点（不依赖正文文字匹配的出场登记）。\
            适用：以代词/身份称谓出场而文字匹配不到的角色（如「佣兵」「那人」），或需要精确登记\
            道具/地点的出场。op=set（默认）为片段锚定实体，同一实体重复设置会更新角色而非重复添加，\
            一次锚定多个实体用 entity_ids 批量传入；op=remove 移除某实体在片段上的锚点。"
                .into(),
            parameters: object_schema(vec![
                ("fragment_id", "string", "片段 ID（如 f_0003）", true).into(),
                Prop::enumerated("op", &["set", "remove"], "set=锚定（默认）/ remove=移除锚点", false),
                ("entity_id", "string", "实体 ID（如 c_0008 / l_0002 / i_0001）；单条操作时必填", false).into(),
                (
                    "entity_ids",
                    "array",
                    "（op=set）批量锚定：数组，每项为实体 ID 字符串或 {\"entity_id\": \"...\", \"role\": \"...\"}。与 entity_id 二选一",
                    false,
                ).into(),
                Prop::enumerated(
                    "role",
                    &["appears", "mentioned", "referenced"],
                    "锚点角色：appears=出场 / mentioned=提及 / referenced=指代。默认 appears",
                    false,
                ),
            ]),
        }
    }

    fn execute(&self, arguments: &serde_json::Value) -> Result<String, String> {
        let fragment_id = get_str(arguments, "fragment_id")?;
        match get_str_opt(arguments, "op").as_deref() {
            None | Some("set") => self.set(arguments, &fragment_id),
            Some("remove") => {
                let entity_id = get_str(arguments, "entity_id")?;
                crate::mutations::remove_fragment_anchor(
                    &self.ctx.paths(),
                    &fragment_id,
                    &entity_id,
                )
                .map_err(|e| e.to_string())?;
                Ok(format!("已移除锚点：片段 {fragment_id} × 实体 {entity_id}"))
            }
            Some(other) => Err(format!("op 需为 set / remove，收到: {other}")),
        }
    }
}

impl SetFragmentAnchorTool {
    /// op=set：单条（entity_id + role）或批量（entity_ids）
    fn set(&self, arguments: &serde_json::Value, fragment_id: &str) -> Result<String, String> {
        let role = get_str_opt(arguments, "role").unwrap_or_else(|| "appears".to_string());

        // 批量：entity_ids 数组（ID 字符串或 {entity_id, role} 对象）
        if let Some(items) = get_json_array_opt(arguments, "entity_ids")? {
            if items.is_empty() {
                return Err("entity_ids 不能为空数组".into());
            }
            // 以 { 开头的字符串项是被序列化的对象（模型无视 items 声明的常见
            // 形态），解析回对象；否则视为实体 ID 字符串
            let items = items
                .into_iter()
                .map(|v| match v {
                    serde_json::Value::String(s) if s.trim_start().starts_with('{') => {
                        crate::llm_json::parse_value(&s)
                            .map_err(|e| format!("entity_ids 项是字符串，但{e}"))
                    }
                    other => Ok(other),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut anchors: Vec<(String, String)> = Vec::with_capacity(items.len());
            for item in &items {
                let pair = if let Some(id) = item.as_str() {
                    (id.to_string(), role.clone())
                } else {
                    (
                        get_str(item, "entity_id")?,
                        get_str_opt(item, "role").unwrap_or_else(|| role.clone()),
                    )
                };
                anchors.push(pair);
            }
            crate::mutations::set_fragment_anchors(&self.ctx.paths(), fragment_id, &anchors)
                .map_err(|e| e.to_string())?;
            let list = anchors
                .iter()
                .map(|(id, r)| format!("{id}（{r}）"))
                .collect::<Vec<_>>()
                .join("、");
            return Ok(format!(
                "已锚定 {} 个实体到片段 {fragment_id}：{list}",
                anchors.len()
            ));
        }

        let entity_id = get_str(arguments, "entity_id")?;
        crate::mutations::set_fragment_anchor(&self.ctx.paths(), fragment_id, &entity_id, &role)
            .map_err(|e| e.to_string())?;
        Ok(format!(
            "已锚定：片段 {fragment_id} ← 实体 {entity_id}（{role}）"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use story_ai_runtime::Tool;
    use story_project_format::init::init_project;

    fn setup_test_project() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "test-novel").unwrap();
        tmp
    }

    /// updates 每项被模型序列化成字符串时应宽松解析，而非报「缺少参数: scene_id」
    #[test]
    fn update_scene_batch_accepts_string_items() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "渡口", None).unwrap();

        let out = UpdateSceneTool::new(ToolContext::new(dir.to_path_buf()))
            .execute(&serde_json::json!({
                "updates": [
                    "{\"scene_id\": \"SC\", \"summary\": \"假 ID 应报未保存而非崩溃\"}".replace("SC", &sc),
                    {"scene_id": "sc_99_99", "summary": "不存在的场景"}
                ]
            }))
            .unwrap();
        // 第一条落盘成功、第二条报未更新（宽松解析后正常走业务校验）
        assert!(out.contains("已更新 1 个场景"), "{out}");
        assert!(out.contains("未更新 1 个"), "{out}");
    }

    /// entity_ids 混合形态：实体 ID 字符串、原生对象、被序列化成字符串的对象
    #[test]
    fn set_fragment_anchor_accepts_mixed_item_forms() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = crate::mutations::create_fragment(&paths, &sc, "正文。").unwrap();

        let out = SetFragmentAnchorTool::new(ToolContext::new(dir.to_path_buf()))
            .execute(&serde_json::json!({
                "fragment_id": fid,
                "entity_ids": [
                    "c_0001",
                    {"entity_id": "c_0002", "role": "mentioned"},
                    "{\"entity_id\": \"c_0003\", \"role\": \"referenced\"}"
                ]
            }))
            .unwrap();
        assert!(out.contains("已锚定 3 个实体"), "{out}");
        assert!(out.contains("c_0001（appears）"), "{out}");
        assert!(out.contains("c_0002（mentioned）"), "{out}");
        assert!(out.contains("c_0003（referenced）"), "{out}");

        let content = std::fs::read_to_string(dir.join(format!("fragments/{fid}.md"))).unwrap();
        assert!(content.contains("c_0003"), "{content}");
    }

    #[test]
    fn structure_overview_collapses_scenes_and_drill_down() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let ctx = ToolContext::new(dir.to_path_buf());

        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "渡口", None).unwrap();
        crate::mutations::create_fragment(&paths, &sc, "雾没散。").unwrap();

        // 概览：场景折叠为计数，不列场景行
        let out = GetStructureTool::new(ctx.clone())
            .execute(&serde_json::json!({}))
            .unwrap();
        assert!(out.contains("[1 场景]"), "应显示场景计数: {out}");
        assert!(!out.contains("场景: 渡口"), "概览不应列出场景明细: {out}");
        assert!(out.contains("chapter_id 下钻"), "{out}");

        // 下钻：展开该章的场景
        let out = GetStructureTool::new(ctx.clone())
            .execute(&serde_json::json!({ "chapter_id": ch }))
            .unwrap();
        assert!(out.contains("场景: 渡口"), "下钻应列出场景: {out}");
        assert!(out.contains("[1 片段]"), "{out}");

        // 下钻不存在的章节
        let err = GetStructureTool::new(ctx)
            .execute(&serde_json::json!({ "chapter_id": "ch_9999" }))
            .unwrap_err();
        assert!(err.contains("不存在"), "{err}");
    }

    #[test]
    fn create_scene_with_initial_text() {
        // 建场即开笔：initial_text 直接落成首个片段，省一次工具往返
        let tmp = setup_test_project();
        let dir = tmp.path();
        let ctx = ToolContext::new(dir.to_path_buf());
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();

        let out = CreateSceneTool::new(ctx.clone())
            .execute(&serde_json::json!({
                "chapter_id": ch,
                "title": "试讲课",
                "pov_character_id": "c_0001",
                "initial_text": "粉笔落在石板上，苏格画下第一个圆。"
            }))
            .unwrap();
        assert!(out.contains("首个片段已写入"), "{out}");

        // 片段文件落盘且关联到场景
        let fragment_id = out
            .split("首个片段已写入: ")
            .nth(1)
            .unwrap()
            .split('（')
            .next()
            .unwrap()
            .trim()
            .to_string();
        let content =
            std::fs::read_to_string(dir.join("fragments").join(format!("{fragment_id}.md")))
                .unwrap();
        assert!(content.contains("粉笔落在石板上"), "{content}");
        let structure = story_project_format::StructureFile::from_toml_str(
            &std::fs::read_to_string(dir.join("structure.toml")).unwrap(),
        )
        .unwrap();
        let scene = structure
            .scene
            .iter()
            .find(|(_, s)| s.title.as_deref() == Some("试讲课"))
            .unwrap();
        assert!(
            scene.1.fragments.iter().any(|f| f == &fragment_id),
            "片段应关联到场景: {:?}",
            scene.1.fragments
        );

        // 不传 initial_text：行为与旧版一致，无片段
        let out2 = CreateSceneTool::new(ctx)
            .execute(&serde_json::json!({ "chapter_id": ch, "title": "空场景" }))
            .unwrap();
        assert!(!out2.contains("首个片段"), "{out2}");
        let structure = story_project_format::StructureFile::from_toml_str(
            &std::fs::read_to_string(dir.join("structure.toml")).unwrap(),
        )
        .unwrap();
        let empty_scene = structure
            .scene
            .iter()
            .find(|(_, s)| s.title.as_deref() == Some("空场景"))
            .unwrap();
        assert!(empty_scene.1.fragments.is_empty());
    }

    #[test]
    fn update_scene_accepts_era_label_and_gap() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let ctx = ToolContext::new(dir.to_path_buf());

        // 建章节/场景
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "场景", None).unwrap();

        // 历法标签 + 间隔（自由文本，历法未配置也合法）
        let tool = UpdateSceneTool::new(ctx);
        let res = tool
            .execute(&serde_json::json!({
                "scene_id": sc,
                "story_time": "灵历3217年秋",
                "gap": "3天"
            }))
            .unwrap();
        assert!(res.contains("已更新"), "{res}");

        // 落盘验证：anchor/gap 进 story_time 表
        let content = std::fs::read_to_string(dir.join("structure.toml")).unwrap();
        let anchor_line = content
            .lines()
            .find(|l| l.contains("anchor"))
            .unwrap_or(&content);
        assert!(anchor_line.contains("灵历3217年秋"), "{content}");
        assert!(content.contains("gap = \"3天\""), "{content}");

        // 数值锚仍走原路径
        tool.execute(&serde_json::json!({
            "scene_id": sc,
            "story_time": "1023-9-15"
        }))
        .unwrap();
        let content = std::fs::read_to_string(dir.join("structure.toml")).unwrap();
        assert!(content.contains("year = 1023"), "{content}");
        assert!(content.contains("month = 9"), "{content}");
        assert!(content.contains("day = 15"), "{content}");

        // 「同上」继承：新场景沿用上一场景现值（此时为数值锚 1023-9-15）
        let sc2 = crate::mutations::create_scene(&paths, &ch, "场景二", None).unwrap();
        tool.execute(&serde_json::json!({
            "scene_id": sc2,
            "story_time": "同上"
        }))
        .unwrap();
        let content = std::fs::read_to_string(dir.join("structure.toml")).unwrap();
        assert_eq!(
            content.matches("year = 1023").count(),
            2,
            "继承后两个场景应各有一份数值锚: {content}"
        );
    }

    #[test]
    fn update_scene_rejects_inherit_without_source() {
        // 全书首个场景之前没有任何时间锚：「同上」无从继承，应报错
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "场景", None).unwrap();

        let tool = UpdateSceneTool::new(ToolContext::new(dir.to_path_buf()));
        let err = tool
            .execute(&serde_json::json!({ "scene_id": sc, "story_time": "同上" }))
            .unwrap_err();
        assert!(err.contains("无可继承"), "{err}");
    }

    /// 批量锚定：一次调用为片段锚定多个实体（混合 ID 字符串与 {entity_id, role}），
    /// 重复实体更新 role 而非重复添加。
    #[test]
    fn set_fragment_anchor_batch_entity_ids() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = crate::mutations::create_fragment(&paths, &sc, "两人在雾里对峙。").unwrap();

        let tool = SetFragmentAnchorTool::new(ToolContext::new(dir.to_path_buf()));
        let out = tool
            .execute(&serde_json::json!({
                "fragment_id": fid,
                "entity_ids": "[{\"entity_id\": \"c_0001\", \"role\": \"appears\"}, \"l_0002\", {\"entity_id\": \"i_0003\", \"role\": \"mentioned\"}]"
            }))
            .unwrap();
        assert!(out.contains("已锚定 3 个实体"), "{out}");

        let content = std::fs::read_to_string(dir.join(format!("fragments/{fid}.md"))).unwrap();
        assert!(content.contains("entity: c_0001"), "{content}");
        assert!(content.contains("entity: l_0002"), "{content}");
        // 纯 ID 项走 role 默认值 appears
        assert!(content.contains("entity: i_0003"), "{content}");
        assert!(content.contains("role: mentioned"), "{content}");

        // 再次批量同一实体：更新 role，不重复添加，其他锚点保留
        let out = tool
            .execute(&serde_json::json!({
                "fragment_id": fid,
                "entity_ids": "[{\"entity_id\": \"c_0001\", \"role\": \"referenced\"}]"
            }))
            .unwrap();
        assert!(out.contains("已锚定 1 个实体"), "{out}");
        let content = std::fs::read_to_string(dir.join(format!("fragments/{fid}.md"))).unwrap();
        assert_eq!(
            content.matches("entity: c_0001").count(),
            1,
            "重复实体不应产生第二个锚点: {content}"
        );
        assert!(content.contains("role: referenced"), "{content}");
        assert!(content.contains("entity: i_0003"), "{content}");

        // 非法 role 整体报错，不部分落盘
        let err = tool
            .execute(&serde_json::json!({
                "fragment_id": fid,
                "entity_ids": "[\"c_0001\", {\"entity_id\": \"c_0004\", \"role\": \"主角\"}]"
            }))
            .unwrap_err();
        assert!(err.contains("锚点角色"), "{err}");
    }

    #[test]
    fn update_scene_batch_accepts_string_and_native_array() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "渡口", None).unwrap();

        let tool = UpdateSceneTool::new(ToolContext::new(dir.to_path_buf()));

        // 字符串形式的 JSON 数组（模型常把数组序列化成字符串）
        let out = tool
            .execute(&serde_json::json!({
                "updates": format!(
                    "[{{\"scene_id\": \"{sc}\", \"summary\": \"主角抵达渡口\"}}]"
                )
            }))
            .unwrap();
        assert!(out.contains("已更新 1 个场景"), "{out}");
        assert!(out.contains("summary"), "回执应列出变更字段: {out}");

        // 原生数组（schema 声明的形态），同样落盘
        let out = tool
            .execute(&serde_json::json!({
                "updates": [
                    { "scene_id": sc, "summary": "渡口雾夜初逢" },
                ]
            }))
            .unwrap();
        assert!(out.contains("已更新 1 个场景"), "{out}");
        let structure = std::fs::read_to_string(dir.join("structure.toml")).unwrap();
        assert!(structure.contains("渡口雾夜初逢"), "{structure}");

        // 缺参数与空数组分别给出明确错误
        let err = tool.execute(&serde_json::json!({})).unwrap_err();
        assert!(err.contains("缺少参数"), "{err}");
        let err = tool
            .execute(&serde_json::json!({ "updates": "[]" }))
            .unwrap_err();
        assert!(err.contains("不能为空数组"), "{err}");
    }

    /// split_content / merge_content：场景级与片段级共用一个入口，由 scope 区分
    #[test]
    fn split_and_merge_content_by_scope() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "上半场", None).unwrap();
        let f1 = crate::mutations::create_fragment(&paths, &sc, "第一段。").unwrap();
        let f2 = crate::mutations::create_fragment(&paths, &sc, "第二段。另起一句。").unwrap();
        let ctx = ToolContext::new(dir.to_path_buf());
        let fragments = |scene: &str| {
            crate::mutations::load_structure(&paths).unwrap().scene[scene]
                .fragments
                .clone()
        };

        // 片段级拆分：在标记之后切开，新片段紧随 f2
        let out = SplitContentTool::new(ctx.clone())
            .execute(&serde_json::json!({ "scope": "fragment", "id": f2, "at": "第二段。" }))
            .unwrap();
        assert!(out.contains("片段已拆分"), "{out}");
        assert_eq!(
            fragments(&sc),
            vec![f1.clone(), f2.clone(), "f_0003".to_string()]
        );
        // 片段级合并：并回去
        let out = MergeContentTool::new(ctx.clone())
            .execute(&serde_json::json!({ "scope": "fragment", "primary_id": f2, "secondary_id": "f_0003" }))
            .unwrap();
        assert!(out.contains("已合并"), "{out}");
        assert_eq!(fragments(&sc), vec![f1.clone(), f2.clone()]);

        // 场景级拆分：f2 及其后移入新场景，新场景排在原场景之后
        let out = SplitContentTool::new(ctx.clone())
            .execute(
                &serde_json::json!({ "scope": "scene", "id": sc, "at": f2, "new_title": "下半场" }),
            )
            .unwrap();
        assert!(out.contains("场景已拆分"), "{out}");
        let structure = crate::mutations::load_structure(&paths).unwrap();
        assert_eq!(structure.scene[&sc].fragments, vec![f1.clone()]);
        let new_scene = structure.chapter[&ch].scenes[1].clone();
        assert_ne!(new_scene, sc);
        assert_eq!(structure.scene[&new_scene].fragments, vec![f2.clone()]);
        assert_eq!(structure.scene[&new_scene].title.as_deref(), Some("下半场"));
        // 场景级合并：并回去
        let out = MergeContentTool::new(ctx.clone())
            .execute(&serde_json::json!({ "scope": "scene", "primary_id": sc, "secondary_id": new_scene }))
            .unwrap();
        assert!(out.contains("场景已合并"), "{out}");
        let structure = crate::mutations::load_structure(&paths).unwrap();
        assert_eq!(structure.chapter[&ch].scenes.len(), 1);
        assert_eq!(structure.scene[&sc].fragments, vec![f1.clone(), f2.clone()]);

        // 非法 scope
        let err = SplitContentTool::new(ctx.clone())
            .execute(&serde_json::json!({ "scope": "book", "id": sc, "at": f2 }))
            .unwrap_err();
        assert!(err.contains("scope 需为"), "{err}");
        let err = MergeContentTool::new(ctx)
            .execute(&serde_json::json!({ "scope": "book", "primary_id": sc, "secondary_id": sc }))
            .unwrap_err();
        assert!(err.contains("scope 需为"), "{err}");
    }

    /// update_scene：单条形态行为不变；批量形态逐项落盘，失败项不影响其余
    #[test]
    fn update_scene_single_and_batch_forms() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc1 = crate::mutations::create_scene(&paths, &ch, "渡口", None).unwrap();
        let sc2 = crate::mutations::create_scene(&paths, &ch, "客栈", None).unwrap();
        let tool = UpdateSceneTool::new(ToolContext::new(dir.to_path_buf()));

        // 单条：只改提供的字段
        let out = tool
            .execute(&serde_json::json!({ "scene_id": sc1, "mood": "紧张" }))
            .unwrap();
        assert_eq!(out, format!("场景 {sc1} 已更新: mood"));
        let err = tool
            .execute(&serde_json::json!({ "mood": "x" }))
            .unwrap_err();
        assert!(err.contains("缺少参数: scene_id"), "{err}");

        // 批量：一成一败，成功项已落盘
        let out = tool
            .execute(&serde_json::json!({
                "updates": [
                    { "scene_id": sc1, "summary": "摘要A" },
                    { "scene_id": "sc_99_99", "summary": "不存在的场景" },
                    { "scene_id": sc2 }
                ]
            }))
            .unwrap();
        assert!(out.contains("已更新 1 个场景"), "{out}");
        assert!(out.contains("未更新 2 个"), "{out}");
        assert!(out.contains("sc_99_99"), "{out}");
        assert!(out.contains("至少提供一个要修改的字段"), "{out}");
        let structure = std::fs::read_to_string(paths.structure_toml()).unwrap();
        assert!(structure.contains("摘要A"), "{structure}");

        // 全部无效：没有任何场景被写入，回执逐项说明原因
        let out = tool
            .execute(&serde_json::json!({ "updates": [{ "summary": "x" }] }))
            .unwrap();
        assert!(out.contains("未更新任何场景"), "{out}");
        assert!(out.contains("第 1 项（缺少参数: scene_id）"), "{out}");

        // 缺 scene_id 的项夹在中间（回归：此前整批中途退出，前面已落盘的
        // 场景不出现在任何回执里）：其余项照常处理，回执与磁盘一致
        let out = tool
            .execute(&serde_json::json!({
                "updates": [
                    { "scene_id": sc1, "summary": "前一项" },
                    { "summary": "缺场景 ID" },
                    { "scene_id": sc2, "title": "改名后的客栈" }
                ]
            }))
            .unwrap();
        assert!(out.contains("已更新 2 个场景"), "{out}");
        assert!(out.contains(&format!("{sc1}（summary）")), "{out}");
        assert!(out.contains(&format!("{sc2}（title）")), "{out}");
        assert!(
            out.contains("未更新 1 个: 第 2 项（缺少参数: scene_id）"),
            "{out}"
        );
        let structure = crate::mutations::load_structure(&paths).unwrap();
        assert_eq!(
            structure.scene[&sc1].summary.as_deref(),
            Some("前一项"),
            "前一项应已落盘"
        );
        assert_eq!(
            structure.scene[&sc2].title.as_deref(),
            Some("改名后的客栈"),
            "后一项应已落盘"
        );

        // 字段值与现值相同：不算失败，但如实说明没有写入
        let out = tool
            .execute(&serde_json::json!({
                "updates": [{ "scene_id": sc2, "title": "改名后的客栈" }]
            }))
            .unwrap();
        assert!(out.contains("未更新任何场景"), "{out}");
        assert!(out.contains("字段值与现值相同，未发生变化"), "{out}");
    }

    /// set_fragment_anchor op=remove：移除锚点与设置走同一入口
    #[test]
    fn set_fragment_anchor_remove_op() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc = crate::mutations::create_scene(&paths, &ch, "场景", None).unwrap();
        let fid = crate::mutations::create_fragment(&paths, &sc, "正文。").unwrap();
        let tool = SetFragmentAnchorTool::new(ToolContext::new(dir.to_path_buf()));
        let read = || std::fs::read_to_string(dir.join(format!("fragments/{fid}.md"))).unwrap();

        tool.execute(&serde_json::json!({ "fragment_id": fid, "entity_id": "c_0001" }))
            .unwrap();
        assert!(read().contains("entity: c_0001"));

        let out = tool
            .execute(
                &serde_json::json!({ "fragment_id": fid, "entity_id": "c_0001", "op": "remove" }),
            )
            .unwrap();
        assert!(out.contains("已移除锚点"), "{out}");
        assert!(!read().contains("entity: c_0001"));

        let err = tool
            .execute(
                &serde_json::json!({ "fragment_id": fid, "entity_id": "c_0001", "op": "detach" }),
            )
            .unwrap_err();
        assert!(err.contains("op 需为 set / remove"), "{err}");
    }

    /// get_structure 概览分页：尾注说明范围；offset 超出章节数时明确回报
    #[test]
    fn get_structure_pages_chapters_and_reports_beyond() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        for i in 1..=3 {
            crate::mutations::create_chapter(&paths, &format!("第{i}章")).unwrap();
        }
        let tool = GetStructureTool::new(ToolContext::new(dir.to_path_buf()));
        let rows = |out: &str| out.matches("  章节: ").count();

        let full = tool.execute(&serde_json::json!({})).unwrap();
        assert!(
            full.contains("（共 3 章；要看某章的场景明细"),
            "一页列全时无分页说明: {full}"
        );
        let page = tool.execute(&serde_json::json!({ "limit": 2 })).unwrap();
        assert!(
            page.contains("本次显示第 1–2 章，传 offset=2 查看后续"),
            "{page}"
        );
        assert_eq!(rows(&page), 2);
        let last = tool
            .execute(&serde_json::json!({ "limit": 2, "offset": 2 }))
            .unwrap();
        assert!(last.contains("显示第 3–3 章"), "{last}");
        assert_eq!(rows(&last), 1);
        for offset in [3usize, 1000] {
            let out = tool
                .execute(&serde_json::json!({ "offset": offset }))
                .unwrap();
            assert!(
                out.contains(&format!("offset={offset} 已超出范围")),
                "{out}"
            );
            assert_eq!(rows(&out), 0, "{out}");
        }
    }

    /// 只改间隔（gap）不得清掉已有年月日，只改时间锚不得清掉间隔；
    /// 「同上」只继承时间锚；显式传空字符串才是清除。单条与批量同一口径。
    #[test]
    fn update_scene_keeps_unprovided_story_time_subfields() {
        let tmp = setup_test_project();
        let dir = tmp.path();
        let paths = story_project_format::ProjectPaths::new(dir);
        let ch = crate::mutations::create_chapter(&paths, "第一章").unwrap();
        let sc1 = crate::mutations::create_scene(&paths, &ch, "上一场", None).unwrap();
        let sc2 = crate::mutations::create_scene(&paths, &ch, "下一场", None).unwrap();
        let tool = UpdateSceneTool::new(ToolContext::new(dir.to_path_buf()));
        let story_time = |scene: &str| {
            crate::mutations::load_structure(&paths).unwrap().scene[scene]
                .story_time
                .clone()
                .unwrap_or_default()
        };
        let apply = |args: serde_json::Value| {
            tool.execute(&args).unwrap();
        };

        apply(serde_json::json!({ "scene_id": sc1, "story_time": "1023-9-15", "gap": "三天" }));
        let st = story_time(&sc1);
        assert_eq!((st.year, st.month, st.day), (Some(1023), Some(9), Some(15)));
        assert_eq!(st.gap.as_deref(), Some("三天"));

        // 回归：只改间隔曾把年月日清成空表
        apply(serde_json::json!({ "scene_id": sc1, "gap": "十年" }));
        let st = story_time(&sc1);
        assert_eq!(
            (st.year, st.month, st.day),
            (Some(1023), Some(9), Some(15)),
            "只改间隔不得清掉年月日"
        );
        assert_eq!(st.gap.as_deref(), Some("十年"));

        // 只改时间锚：间隔保留
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "灵历3217年" }));
        let st = story_time(&sc1);
        assert_eq!(st.anchor.as_deref(), Some("灵历3217年"));
        assert!(st.year.is_none(), "新时间锚是历法标签，不该残留旧年份数字");
        assert_eq!(st.gap.as_deref(), Some("十年"), "只改时间锚不得清掉间隔");

        // 「同上」：继承上一场景的时间锚，间隔仍是本场景自己的
        apply(serde_json::json!({ "scene_id": sc2, "story_time": "同上" }));
        let st = story_time(&sc2);
        assert_eq!(st.anchor.as_deref(), Some("灵历3217年"));
        assert_eq!(st.gap, None, "「同上」不该把上一场景的间隔带过来");

        // 显式清除：story_time="" 只清时间锚（间隔留着，表还在）；gap="" 只清间隔；
        // 两组都清空后不留下空表
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "1023-9-15", "gap": "三天" }));
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "" }));
        let st = story_time(&sc1);
        assert!(
            st.year.is_none() && st.anchor.is_none(),
            "story_time=\"\" 只清时间锚"
        );
        assert_eq!(st.gap.as_deref(), Some("三天"), "清时间锚不得清掉间隔");
        assert!(
            crate::mutations::load_structure(&paths).unwrap().scene[&sc1]
                .story_time
                .is_some(),
            "只剩间隔的表仍是合法数据，不删表"
        );
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "1023-9-15" }));
        apply(serde_json::json!({ "scene_id": sc1, "gap": "" }));
        let st = story_time(&sc1);
        assert_eq!(
            (st.year, st.month, st.day),
            (Some(1023), Some(9), Some(15)),
            "清间隔不得清掉年月日"
        );
        assert_eq!(st.gap, None);
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "" }));
        assert!(
            crate::mutations::load_structure(&paths).unwrap().scene[&sc1]
                .story_time
                .is_none(),
            "全部清空后不留空表"
        );

        // 「同上」越过只设了间隔的场景：sc2 清掉时间锚后只剩间隔，
        // sc3 的「同上」继承的是 sc1 的时间锚
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "1023-9-15" }));
        apply(serde_json::json!({ "scene_id": sc2, "story_time": "" }));
        apply(serde_json::json!({ "scene_id": sc2, "gap": "五日" }));
        let sc3 = crate::mutations::create_scene(&paths, &ch, "再下一场", None).unwrap();
        apply(serde_json::json!({ "scene_id": sc3, "story_time": "同上" }));
        let st = story_time(&sc3);
        assert_eq!(
            st.year,
            Some(1023),
            "应越过只设了间隔的 sc2 继承 sc1 的时间锚"
        );
        assert_eq!(st.gap, None, "「同上」不带来源场景的间隔");

        // 批量形态：同一口径
        apply(serde_json::json!({ "scene_id": sc1, "story_time": "1023-9-15", "gap": "三天" }));
        apply(serde_json::json!({
            "updates": [
                { "scene_id": sc1, "gap": "一月" },
                { "scene_id": sc2, "story_time": "2000-1-1" }
            ]
        }));
        let st = story_time(&sc1);
        assert_eq!(
            (st.year, st.month, st.day),
            (Some(1023), Some(9), Some(15)),
            "批量只改间隔不得清掉年月日"
        );
        assert_eq!(st.gap.as_deref(), Some("一月"));
        let st = story_time(&sc2);
        assert_eq!((st.year, st.month, st.day), (Some(2000), Some(1), Some(1)));
    }
}

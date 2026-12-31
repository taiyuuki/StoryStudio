//! Tauri 命令 — story-studio-lib 的薄封装
//!
//! 约定：
//! - 所有命令第一个参数是项目根目录 `root`（前端持有，无服务端会话状态）
//! - 错误统一 `Result<T, String>`（StudioError 的中文 Display 消息）

use std::path::Path;

use story_project_format::structure_toml::StoryTimeDef;
use story_project_format::ProjectPaths;
use story_studio_lib as lib;
use story_studio_lib::mutations::{self, EntityKind, SceneUpdate};

use crate::dto::*;
use crate::watch;

type R<T> = Result<T, String>;

fn paths(root: &str) -> ProjectPaths {
    ProjectPaths::new(root)
}

fn e<T: std::fmt::Display>(err: T) -> String {
    err.to_string()
}

/// 写入口并发闸门：与外部 Agent（MCP）及妙笔工具的写操作在同一把项目锁
/// 上排队（进程内 RwLock + 跨进程 `.novelstudio/tool-gate.lock`，详见
/// `story_studio_lib::project_lock`）。守卫存活到命令返回——变更整体
/// 持锁，扫描→分配→落盘因此原子。
///
/// 读命令不加闸：外部 Agent 持锁期间 UI 读取不应被长时间阻塞，且写入
/// 已是原子替换，读到的永远是完整一代数据。
fn write_gate(root: &str) -> lib::project_lock::ProjectWriteGuard {
    lib::project_lock::ProjectLock::for_root(Path::new(root)).write()
}

/// 读入口闸门（与 [`write_gate`] 同构，取共享读锁）。全书查找替换的预览要
/// 扫全书正文、历史与详情要读批次目录：走同一把项目锁获得一致的快照，
/// 不与写命令（含外部 Agent）的写入交错。守卫一样在阻塞线程里取、随
/// 闭包存活。
fn read_gate(root: &str) -> lib::project_lock::ProjectReadGuard {
    lib::project_lock::ProjectLock::for_root(Path::new(root)).read()
}

// ============================================================================
// 项目
// ============================================================================

#[tauri::command]
pub fn create_project(parent_dir: String, book_name: String) -> R<String> {
    let name = book_name.trim();
    if name.is_empty() {
        return Err("书名不能为空".into());
    }
    lib::create_project(Path::new(&parent_dir), name)
        .map(|p| p.display().to_string())
        .map_err(e)
}

#[tauri::command]
pub fn open_project(root: String) -> R<WorkspaceDto> {
    let info = lib::project_info(Path::new(&root)).map_err(e)?;
    build_workspace(std::path::Path::new(&root), &info)
}

#[tauri::command]
pub fn refresh_workspace(root: String) -> R<WorkspaceDto> {
    open_project(root)
}

/// 首页书案：批量轻量窥视最近项目（扫片段文件，走线程池避免阻塞主线程）
#[tauri::command]
pub async fn peek_projects(roots: Vec<String>) -> R<Vec<lib::PeekEntry>> {
    tauri::async_runtime::spawn_blocking(move || lib::peek_projects(&roots))
        .await
        .map_err(|err| err.to_string())
}

// ============================================================================
// 结构：Chapter / Scene
// ============================================================================

#[tauri::command]
pub fn create_chapter(root: String, title: String) -> R<ChapterDto> {
    let _gate = write_gate(&root);
    let id = mutations::create_chapter(&paths(&root), title.trim()).map_err(e)?;
    refresh_chapter(&root, &id)
}

#[tauri::command]
pub fn rename_chapter(root: String, chapter_id: String, title: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::rename_chapter(&paths(&root), &chapter_id, title.trim()).map_err(e)
}

#[tauri::command]
pub fn delete_chapter(root: String, chapter_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::delete_chapter(&paths(&root), &chapter_id)
        .map(|_| ())
        .map_err(e)
}

#[tauri::command]
pub fn create_scene(
    root: String,
    chapter_id: String,
    title: String,
    pov: Option<String>,
) -> R<SceneDetailDto> {
    let _gate = write_gate(&root);
    let id = mutations::create_scene(&paths(&root), &chapter_id, title.trim(), pov.as_deref())
        .map_err(e)?;
    get_scene(root, id)
}

#[tauri::command]
pub fn rename_scene(root: String, scene_id: String, title: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::rename_scene(&paths(&root), &scene_id, title.trim()).map_err(e)
}

#[tauri::command]
pub fn delete_scene(root: String, scene_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::delete_scene(&paths(&root), &scene_id)
        .map(|_| ())
        .map_err(e)
}

/// 场景属性补丁（三态语义：缺省=不改 / null=清空 / 值=设置）
#[tauri::command]
pub fn update_scene(root: String, scene_id: String, patch: ScenePatchDto) -> R<Vec<String>> {
    let _gate = write_gate(&root);
    let title = patch.title.flatten();
    let update = SceneUpdate {
        title: title.as_deref(),
        pov: patch.pov.as_ref().map(|v| v.as_deref()),
        mood: patch.mood.as_ref().map(|v| v.as_deref()),
        function: patch.function.as_ref().map(|v| v.as_deref()),
        summary: patch.summary.as_ref().map(|v| v.as_deref()),
        story_time: patch.story_time.clone(),
    };
    mutations::update_scene(&paths(&root), &scene_id, &update)
        .map_err(e)
        .map(|v| v.iter().map(|s| s.to_string()).collect())
}

/// 全书故事时间线总览（只读）。读命令不加写闸——与既有约定一致：写入是
/// 原子替换，读到的永远是完整一代数据。构建索引只读片段 frontmatter、不读正文，
/// 但要逐个打开片段文件（长篇数千个）：放进线程池，不占主线程（同 `peek_projects`）。
#[tauri::command]
pub async fn timeline_overview(root: String) -> R<lib::scene_index::TimelineOverview> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::scene_index::TimelineOverview> {
        let index = lib::build_scene_index(&paths(&root)).map_err(e)?;
        Ok(lib::timeline_overview(&index))
    })
    .await
    .map_err(|err| format!("时间线索引任务异常结束：{err}"))?
}

/// 设置场景的故事时间（写闸内）：解析 / 合并 / 校验 /「同上」继承与 Agent 的
/// update_scene 工具走同一条路径（mutations::set_scene_story_time）。只改该
/// 场景的 story_time，不动章节顺序与正文。三态语义靠 Option<String>：
/// 字段缺失或 null → None（不改）；"" → 清除。
#[tauri::command]
pub fn set_scene_story_time(
    root: String,
    scene_id: String,
    anchor: Option<String>,
    gap: Option<String>,
) -> R<Option<StoryTimeDef>> {
    let _gate = write_gate(&root);
    mutations::set_scene_story_time(&paths(&root), &scene_id, anchor.as_deref(), gap.as_deref())
        .map_err(e)
}

// ============================================================================
// 结构：Fragment
// ============================================================================

#[tauri::command]
pub fn get_scene(root: String, scene_id: String) -> R<SceneDetailDto> {
    let p = paths(&root);
    let structure =
        story_project_format::StructureFile::from_toml_str(&read_file(&p.structure_toml())?)
            .map_err(|err| format!("structure.toml 解析失败: {err}"))?;

    let (chapter_id, chapter_title, scene_def) = structure
        .chapter
        .iter()
        .find(|(_, ch_def)| ch_def.scenes.iter().any(|s| s == &scene_id))
        .and_then(|(ch_id, ch_def)| {
            structure
                .scene
                .get(&scene_id)
                .map(|sd| (ch_id.clone(), ch_def.title.clone(), sd.clone()))
        })
        .ok_or_else(|| format!("场景 '{scene_id}' 不存在"))?;

    let mut fragments = Vec::new();
    let mut unreadable_fragments = Vec::new();
    for fid in &scene_def.fragments {
        match load_fragment_file(Path::new(&root), fid) {
            Ok(ff) if ff.frontmatter.id == *fid => fragments.push(to_fragment_dto(&ff)),
            // 只有明确不存在才按删除处理；其余失败不妨碍同场其他片段。
            Err(_)
                if p.file_for_id(fid)
                    .is_some_and(|path| matches!(path.try_exists(), Ok(false))) => {}
            _ => unreadable_fragments.push(fid.clone()),
        }
    }

    Ok(SceneDetailDto {
        id: scene_id.clone(),
        chapter_id,
        chapter_title,
        title: scene_def.title,
        pov: scene_def.pov,
        mood: scene_def.mood,
        function: scene_def.function,
        summary: scene_def.summary,
        story_time: scene_def.story_time,
        fragments,
        unreadable_fragments,
    })
}

/// 整章连读：章内全部场景的正文合并（阅读视图用，只读）
#[tauri::command]
pub fn read_chapter(root: String, chapter_id: String) -> R<ChapterReadDto> {
    let p = paths(&root);
    let structure =
        story_project_format::StructureFile::from_toml_str(&read_file(&p.structure_toml())?)
            .map_err(|err| format!("structure.toml 解析失败: {err}"))?;

    let ch = structure
        .chapter
        .get(&chapter_id)
        .ok_or_else(|| format!("章节 '{chapter_id}' 不存在"))?;

    let mut scenes = Vec::new();
    let mut word_count = 0u64;
    for sc_id in &ch.scenes {
        let Some(sc) = structure.scene.get(sc_id) else {
            continue;
        };
        let mut texts: Vec<String> = Vec::new();
        let mut scene_words = 0u64;
        for fid in &sc.fragments {
            if let Ok(ff) = load_fragment_file(std::path::Path::new(&root), fid) {
                scene_words += count_words(&ff.text);
                texts.push(ff.text);
            }
        }
        word_count += scene_words;
        scenes.push(ChapterSceneTextDto {
            scene_id: sc_id.clone(),
            title: sc.title.clone(),
            text: texts.join("\n\n"),
            word_count: scene_words,
        });
    }

    Ok(ChapterReadDto {
        chapter_id: chapter_id.clone(),
        title: ch.title.clone(),
        scenes,
        word_count,
    })
}

/// 在指定片段后插入新片段（场景末尾追加时 after_id 为 None）
#[tauri::command]
pub fn insert_fragment(
    root: String,
    scene_id: String,
    after_id: Option<String>,
    text: String,
) -> R<FragmentDto> {
    let _gate = write_gate(&root);
    let p = paths(&root);
    let new_id = mutations::create_fragment(&p, &scene_id, &text).map_err(e)?;

    // create_fragment 追加到末尾；若指定了 after_id 则移动到其后
    if let Some(after) = after_id {
        // 计算 after 在移除 new_id 后的目标位置
        let structure =
            story_project_format::StructureFile::from_toml_str(&read_file(&p.structure_toml())?)
                .map_err(|err| format!("structure.toml 解析失败: {err}"))?;
        let scene = structure
            .scene
            .get(&scene_id)
            .ok_or_else(|| format!("场景 '{scene_id}' 不存在"))?;
        let mut ids = scene.fragments.clone();
        ids.retain(|f| f != &new_id);
        let target = ids
            .iter()
            .position(|f| f == &after)
            .map(|pos| pos + 1)
            .unwrap_or(ids.len());
        mutations::move_fragment(&p, &scene_id, &new_id, target).map_err(e)?;
    }

    let ff = load_fragment_file(std::path::Path::new(&root), &new_id)?;
    Ok(to_fragment_dto(&ff))
}

#[tauri::command]
pub fn write_fragment(
    root: String,
    fragment_id: String,
    text: String,
    expected: String,
) -> R<mutations::FragmentWrite> {
    let _gate = write_gate(&root);
    mutations::write_fragment_text_checked(&paths(&root), &fragment_id, &text, &expected).map_err(e)
}

/// 解决保存冲突（桌面编辑器专用）。`expected_disk` 是用户在对话框里看到的
/// 磁盘正文（None = 已删除）；写闸内再次核对，不一致则重回冲突。
/// choice: keep_local | take_disk | merge
#[tauri::command]
pub fn resolve_fragment_conflict(
    root: String,
    fragment_id: String,
    scene_id: Option<String>,
    choice: String,
    text: String,
    expected_disk: Option<String>,
    original_local: Option<String>,
) -> R<mutations::FragmentResolve> {
    let _gate = write_gate(&root);
    let choice = match choice.as_str() {
        "keep_local" => mutations::ConflictChoice::KeepLocal,
        "take_disk" => mutations::ConflictChoice::TakeDisk,
        "merge" => mutations::ConflictChoice::Merge,
        other => return Err(format!("无效的冲突处理方式: {other}")),
    };
    mutations::resolve_fragment_conflict_with_original(
        &paths(&root),
        &fragment_id,
        scene_id.as_deref(),
        choice,
        &text,
        expected_disk.as_deref(),
        original_local.as_deref(),
    )
    .map_err(e)
}

#[tauri::command]
pub fn delete_fragment(root: String, scene_id: String, fragment_id: String) -> R<()> {
    let _gate = write_gate(&root);
    let _ = scene_id;
    mutations::delete_fragment(&paths(&root), &fragment_id)
        .map(|_| ())
        .map_err(e)
}

#[tauri::command]
pub fn move_fragment(
    root: String,
    scene_id: String,
    fragment_id: String,
    new_index: usize,
) -> R<()> {
    let _gate = write_gate(&root);
    mutations::move_fragment(&paths(&root), &scene_id, &fragment_id, new_index).map_err(e)
}

// ── 片段锚点（手动编辑：对齐 AI 的 set/remove_fragment_anchor 工具）──

/// 读回落盘后的权威锚点集（只回 anchors，不碰 text——避免前端误替换
/// 编辑器中未保存的正文）
fn read_fragment_anchors(root: &str, fragment_id: &str) -> R<Vec<AnchorDto>> {
    Ok(to_fragment_dto(&load_fragment_file(Path::new(root), fragment_id)?).anchors)
}

/// 为片段设置/更新显式锚点（同一实体重复设置会更新 role）
#[tauri::command]
pub fn set_fragment_anchor(
    root: String,
    fragment_id: String,
    entity_id: String,
    role: String,
) -> R<Vec<AnchorDto>> {
    let _gate = write_gate(&root);
    mutations::set_fragment_anchor(&paths(&root), &fragment_id, &entity_id, &role).map_err(e)?;
    read_fragment_anchors(&root, &fragment_id)
}

/// 移除片段上某实体的显式锚点
#[tauri::command]
pub fn remove_fragment_anchor(
    root: String,
    fragment_id: String,
    entity_id: String,
) -> R<Vec<AnchorDto>> {
    let _gate = write_gate(&root);
    mutations::remove_fragment_anchor(&paths(&root), &fragment_id, &entity_id).map_err(e)?;
    read_fragment_anchors(&root, &fragment_id)
}

// ── 片段版本历史 ─────────────────────────────────────────

/// 列出片段的本地版本（节流快照，存 .novelstudio/history/）
#[tauri::command]
pub fn fragment_versions(
    root: String,
    fragment_id: String,
) -> R<Vec<lib::history::FragmentVersion>> {
    lib::history::list_versions(&paths(&root), &fragment_id).map_err(e)
}

/// 读取指定版本的完整内容（预览用）
#[tauri::command]
pub fn fragment_version_read(root: String, fragment_id: String, timestamp: u64) -> R<String> {
    lib::history::read_version(&paths(&root), &fragment_id, timestamp).map_err(e)
}

/// 恢复指定版本（恢复前自动快照当前内容，恢复动作本身可撤销）
#[tauri::command]
pub fn fragment_restore_version(
    root: String,
    fragment_id: String,
    timestamp: u64,
) -> R<FragmentDto> {
    let _gate = write_gate(&root);
    let p = paths(&root);
    lib::history::restore_version(&p, &fragment_id, timestamp).map_err(e)?;
    let ff = load_fragment_file(std::path::Path::new(&root), &fragment_id)?;
    Ok(to_fragment_dto(&ff))
}

/// 列出可找回的已删片段（tombstone 归属 + 版本历史），恢复入口用
#[tauri::command]
pub fn deleted_fragments(root: String) -> R<Vec<lib::history::DeletedFragment>> {
    Ok(lib::history::list_deleted(&paths(&root)))
}

/// 比较两个版本的正文差异；old_ts/new_ts 传 null 表示当前磁盘内容
#[tauri::command]
pub fn fragment_version_diff(
    root: String,
    fragment_id: String,
    old_ts: Option<u64>,
    new_ts: Option<u64>,
) -> R<Vec<lib::history::DiffLine>> {
    lib::history::diff_versions(&paths(&root), &fragment_id, old_ts, new_ts).map_err(e)
}

/// 线索认知矩阵：行=观察者（读者/角色/组织）、列=线索、格=最新认知
#[tauri::command]
pub fn thread_knowledge_matrix(root: String) -> R<lib::tools::KnowledgeMatrixDto> {
    lib::tools::knowledge_matrix(&paths(&root)).map_err(e)
}

/// 伏笔追踪看板：参照位置（当前场景优先，其次章）+ 阅读序章节 + 全部线索的
/// 活动状态一次带回。只读，不进写闸；构建索引要逐个打开片段文件（长篇数千个），
/// 放进线程池，不占主线程（同 timeline_overview）。
#[tauri::command]
pub async fn thread_board_overview(
    root: String,
    reference_scene: Option<String>,
    reference_chapter: Option<String>,
) -> R<lib::thread_activity::ThreadBoardOverview> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::thread_activity::ThreadBoardOverview> {
        let p = paths(&root);
        lib::thread_board_overview(&p, reference_scene.as_deref(), reference_chapter.as_deref())
            .map_err(e)
    })
    .await
    .map_err(|err| format!("伏笔看板索引任务异常结束：{err}"))?
}

// ── 码字统计 / AI 账本 ───────────────────────────────────

#[tauri::command]
pub fn stats_summary(root: String) -> R<lib::stats::WordStatsSummary> {
    Ok(lib::stats::summary(Path::new(&root), 7))
}

#[tauri::command]
pub fn stats_set_goal(root: String, goal: u32) -> R<()> {
    lib::stats::set_daily_goal(Path::new(&root), goal);
    Ok(())
}

/// 同步本地时区偏移（分钟，JS getTimezoneOffset 同号约定），打开项目时调用
#[tauri::command]
pub fn stats_sync_clock(root: String, tz_offset_min: i32) -> R<()> {
    lib::stats::sync_tz(Path::new(&root), tz_offset_min);
    Ok(())
}

#[tauri::command]
pub fn ai_ledger_summary(root: String) -> R<lib::ai_ledger::AiLedgerSummary> {
    Ok(lib::ai_ledger::summary(
        Path::new(&root),
        lib::ai_ledger::MAX_ENTRIES,
    ))
}

// ============================================================================
// 实体 / 关系
// ============================================================================

#[tauri::command]
pub fn create_entity(root: String, kind: String, name: String) -> R<EntityDto> {
    let _gate = write_gate(&root);
    let k = EntityKind::from_type_str(&kind).map_err(e)?;
    let id = mutations::create_entity(&paths(&root), k, name.trim()).map_err(e)?;
    let p = paths(&root);
    let path = p.file_for_id(&id).ok_or("无效 ID")?;
    let content = read_file(&path)?;
    let ef = story_project_format::EntityFile::from_toml_str(&content)
        .map_err(|err| format!("解析实体失败: {err}"))?;
    // kind 原样回传（前端用单数形式；from_type_str 两种都接受）
    Ok(to_entity_dto(&kind, &ef))
}

#[tauri::command]
pub fn delete_entity(root: String, entity_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::delete_entity(&paths(&root), &entity_id).map_err(e)
}

#[tauri::command]
pub fn save_entity(root: String, entity: EntityDto) -> R<EntityDto> {
    let _gate = write_gate(&root);
    save_entity_file(std::path::Path::new(&root), &entity)?;
    Ok(entity)
}

#[tauri::command]
pub fn add_relation(root: String, from: String, to: String, relation: String) -> R<RelationDto> {
    let _gate = write_gate(&root);
    let id = mutations::add_relation(&paths(&root), &from, &to, &relation).map_err(e)?;
    let p = paths(&root);
    let file = load_toml::<story_project_format::RelationsFile>(&p.relations_toml())?;
    let def = file
        .relations
        .iter()
        .find(|r| r.id == id)
        .ok_or("关系创建后未找到")?;
    Ok(to_relation_dto(def))
}

#[tauri::command]
pub fn remove_relation(root: String, relation_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::remove_relation(&paths(&root), &relation_id).map_err(e)
}

/// 更新关系的生效区间（时变窗口）。
///
/// 两个边界整体提交：None / 空串 = 清除为无界，Some(场景ID) = 设置场景锚。
/// 返回更新后的 RelationDto（含 valid）。
#[tauri::command]
pub fn update_relation(
    root: String,
    relation_id: String,
    valid_from_scene: Option<String>,
    valid_until_scene: Option<String>,
) -> R<RelationDto> {
    let _gate = write_gate(&root);
    let from = valid_from_scene
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let until = valid_until_scene
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    mutations::update_relation_valid(
        &paths(&root),
        &relation_id,
        Some(from.as_deref()),
        Some(until.as_deref()),
    )
    .map_err(e)?;

    let p = paths(&root);
    let file = load_toml::<story_project_format::RelationsFile>(&p.relations_toml())?;
    let def = file
        .relations
        .iter()
        .find(|r| r.id == relation_id)
        .ok_or("关系更新后未找到")?;
    Ok(to_relation_dto(def))
}

#[tauri::command]
pub fn merge_entities(root: String, from_entity_id: String, into_entity_id: String) -> R<String> {
    let _gate = write_gate(&root);
    let report =
        mutations::merge_entities(&paths(&root), &from_entity_id, &into_entity_id).map_err(e)?;
    Ok(report.summary(&from_entity_id, &into_entity_id))
}

#[tauri::command]
pub fn resolve_unresolved(
    root: String,
    fragment_id: String,
    quote: String,
    action: String,
    target_entity_id: Option<String>,
    name: Option<String>,
    kind: Option<String>,
) -> R<String> {
    let _gate = write_gate(&root);
    mutations::resolve_unresolved_ref(
        &paths(&root),
        &fragment_id,
        &quote,
        &action,
        target_entity_id.as_deref(),
        name.as_deref(),
        kind.as_deref(),
        None,
    )
    .map_err(e)
}

/// 批量忽略未锚定指代（一次性背景人物等低价值代称）
#[tauri::command]
pub fn ignore_unresolved_refs(root: String, refs: Vec<(String, String)>) -> R<String> {
    let _gate = write_gate(&root);
    mutations::resolve_unresolved_refs(&paths(&root), &refs, "ignore", None, None, None, None)
        .map_err(e)
}

/// 批量删除未锚定指代记录（仅清台账；正文仍含该 quote 时下次锚定会重新出现）
#[tauri::command]
pub fn delete_unresolved_refs(root: String, refs: Vec<(String, String)>) -> R<String> {
    let _gate = write_gate(&root);
    mutations::delete_unresolved_refs(&paths(&root), &refs).map_err(e)
}

// ============================================================================
// 叙事线索
// ============================================================================

#[tauri::command]
pub fn create_thread(
    root: String,
    title: String,
    description: String,
    priority: String,
    due_volume: Option<u32>,
    scope: Option<String>,
) -> R<ThreadDto> {
    let _gate = write_gate(&root);
    let id = mutations::create_thread(
        &paths(&root),
        title.trim(),
        &description,
        &priority,
        None,
        due_volume,
        scope.as_deref(),
    )
    .map_err(e)?;
    load_thread(&root, &id)
}

// 参数形状由 Tauri IPC 前端调用约定决定
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn update_thread(
    root: String,
    thread_id: String,
    title: Option<String>,
    description: Option<String>,
    goal: Option<String>,
    priority: Option<String>,
    scope: Option<String>,
    // 计划埋设卷号：不传 = 不变；0 = 清除（恢复全书长线）；n = 设为第 n 卷
    due_volume: Option<u32>,
) -> R<()> {
    let _gate = write_gate(&root);
    // Tauri IPC 的 JSON null 与缺省不可区分，用 0 表示清除
    let due: Option<Option<u32>> = match due_volume {
        None => None,
        Some(0) => Some(None),
        Some(n) => Some(Some(n)),
    };
    mutations::update_thread(
        &paths(&root),
        &thread_id,
        title.as_deref(),
        description.as_deref(),
        goal.as_deref(),
        priority.as_deref(),
        None,
        due,
        scope.as_deref(),
    )
    .map_err(e)
    .map(|_| ())
}

#[tauri::command]
pub fn delete_thread(root: String, thread_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::delete_thread(&paths(&root), &thread_id).map_err(e)
}

/// 手动记录线索可见性：observer 为 "reader"/"author"/"omniscient" 或实体 ID（c_xx/o_xx）
#[tauri::command]
pub fn set_thread_knowledge(
    root: String,
    thread_id: String,
    observer: String,
    state: String,
    scene_id: String,
) -> R<()> {
    let _gate = write_gate(&root);
    mutations::set_thread_knowledge(&paths(&root), &thread_id, &observer, &state, &scene_id)
        .map_err(e)
}

/// 删除线索可见性记录：scene_id 传 None 删整条观察者记录，Some 只删该场景的时间线点
#[tauri::command]
pub fn remove_thread_knowledge(
    root: String,
    thread_id: String,
    observer: String,
    scene_id: Option<String>,
) -> R<()> {
    let _gate = write_gate(&root);
    mutations::remove_thread_knowledge(&paths(&root), &thread_id, &observer, scene_id.as_deref())
        .map_err(e)
        .map(|_| ())
}

/// 推进线索叙事状态（伏笔记账，对齐 AI 的 advance_thread 工具）
///
/// status：planted(埋下)/revealed(揭示)/resolved(回收)/abandoned(放弃)；
/// 前三者需 scene_id 锚点（场景或片段 ID）；单向不可回退。
/// 揭示/回收时读者知情在后端自动补记。
#[tauri::command]
pub fn advance_thread(
    root: String,
    thread_id: String,
    status: String,
    scene_id: Option<String>,
) -> R<ThreadDto> {
    let _gate = write_gate(&root);
    mutations::advance_thread(&paths(&root), &thread_id, &status, scene_id.as_deref())
        .map_err(e)?;
    load_thread(&root, &thread_id)
}

// ============================================================================
// 知识断言
// ============================================================================

#[tauri::command]
pub fn list_knowledge(root: String) -> R<KnowledgeDto> {
    crate::dto::build_knowledge(Path::new(&root))
}

/// 手动添加断言；evidence_fragment 传片段 ID 时自动登记证据条目
#[tauri::command]
pub fn add_assertion(
    root: String,
    subject: String,
    predicate: String,
    object: String,
    evidence_fragment: Option<String>,
) -> R<AssertionOutcomeDto> {
    let _gate = write_gate(&root);
    mutations::add_assertion(
        &paths(&root),
        &subject,
        &predicate,
        &object,
        evidence_fragment.as_deref(),
    )
    .map_err(e)
    .map(|o| AssertionOutcomeDto {
        id: o.id,
        superseded: o.superseded,
        deduplicated: o.deduplicated,
        coexisting: o.coexisting,
    })
}

/// 原地更新断言（保留 ID / 状态 / 来源 / 有效期）；
/// evidence_fragment 传片段 ID 时登记并追加证据，不传则保留现有证据
#[tauri::command]
pub fn update_assertion(
    root: String,
    assertion_id: String,
    subject: String,
    predicate: String,
    object: String,
    evidence_fragment: Option<String>,
) -> R<AssertionOutcomeDto> {
    let _gate = write_gate(&root);
    mutations::update_assertion(
        &paths(&root),
        &assertion_id,
        &subject,
        &predicate,
        &object,
        evidence_fragment.as_deref(),
    )
    .map_err(e)
    .map(|o| AssertionOutcomeDto {
        id: o.id,
        superseded: o.superseded,
        deduplicated: o.deduplicated,
        coexisting: o.coexisting,
    })
}

/// 移除断言上的证据引用（按片段 ID 或证据 ID）；
/// 证据条目不再被任何断言引用时级联删除
#[tauri::command]
pub fn remove_assertion_evidence(root: String, assertion_id: String, fragment_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::remove_evidence(&paths(&root), &assertion_id, &fragment_id).map_err(e)
}

/// 修改断言状态：active / superseded / contradicted
#[tauri::command]
pub fn set_assertion_status(root: String, assertion_id: String, status: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::set_assertion_status(&paths(&root), &assertion_id, &status).map_err(e)
}

#[tauri::command]
pub fn delete_assertion(root: String, assertion_id: String) -> R<()> {
    let _gate = write_gate(&root);
    mutations::delete_assertion(&paths(&root), &assertion_id)
        .map_err(e)
        .map(|_| ())
}

fn load_thread(root: &str, thread_id: &str) -> R<ThreadDto> {
    let file = load_toml::<story_project_format::ThreadsFile>(&paths(root).threads_toml())?;
    file.threads
        .iter()
        .find(|t| t.id == thread_id)
        .map(to_thread_dto)
        .ok_or_else(|| format!("线索 '{thread_id}' 不存在"))
}

// ============================================================================
// 世界观（概念 / 体系 / 历法）
// ============================================================================

#[tauri::command]
pub fn get_worldview(root: String) -> R<WorldviewDto> {
    build_worldview(Path::new(&root))
}

#[tauri::command]
pub fn save_worldview(root: String, worldview: WorldviewDto) -> R<()> {
    let _gate = write_gate(&root);
    crate::dto::save_worldview(Path::new(&root), &worldview)
}

// ============================================================================
// 书籍信息（outline.toml [story] 段）
// ============================================================================

/// 读取书籍信息（手动项目无 outline.toml 时返回空值）
#[tauri::command]
pub fn get_book_meta(root: String) -> R<BookMetaDto> {
    lib::get_book_meta(Path::new(&root))
        .map(BookMetaDto::from)
        .map_err(e)
}

/// 保存书籍信息（仅替换表单字段，title/setting/time_span 与其它段保留）
#[tauri::command]
pub fn save_book_meta(root: String, meta: BookMetaDto) -> R<()> {
    let _gate = write_gate(&root);
    lib::save_book_meta(Path::new(&root), &meta.into()).map_err(e)
}

// ============================================================================
// 提示词自定义（项目级覆盖，prompts/{id}.md）
// ============================================================================

/// 列出全部可自定义提示词（meta + 内置全文 + 当前覆盖）
#[tauri::command]
pub fn list_prompts(root: String) -> R<Vec<PromptDto>> {
    Ok(lib::prompt_custom::list(Path::new(&root))
        .into_iter()
        .map(PromptDto::from)
        .collect())
}

/// 保存项目覆盖（校验 id 在册、内容非空、必需占位符齐全）
#[tauri::command]
pub fn save_prompt(root: String, id: String, content: String) -> R<()> {
    let _gate = write_gate(&root);
    lib::prompt_custom::save(Path::new(&root), &id, &content).map_err(e)
}

/// 删除项目覆盖恢复内置；返回覆盖文件是否原本存在
#[tauri::command]
pub fn reset_prompt(root: String, id: String) -> R<bool> {
    let _gate = write_gate(&root);
    lib::prompt_custom::reset(Path::new(&root), &id).map_err(e)
}

// ============================================================================
// 章节脉络（chapters.toml：卷分组 + 逐章脉络）
// ============================================================================

#[tauri::command]
pub fn get_chapter_outline(root: String) -> R<ChaptersOutlineDto> {
    build_chapters_outline(Path::new(&root))
}

#[tauri::command]
pub fn save_chapter_outline(root: String, outline: ChaptersOutlineDto) -> R<()> {
    let _gate = write_gate(&root);
    crate::dto::save_chapters_outline(Path::new(&root), &outline)
}

// ============================================================================
// 编译诊断 / 导出
// ============================================================================

/// 诊断规则管理：列出全部可配规则的真实生效状态（读命令，不加写闸）
#[tauri::command]
pub fn compiler_rules(root: String) -> R<Vec<lib::compiler_config::RuleStatus>> {
    lib::compiler_config::list_rules(Path::new(&root)).map_err(e)
}

/// 诊断规则管理：关闭/恢复一条规则（写闸内读改写 + 原子落盘，失败返回
/// 中文错误给前端）。返回落盘后的最新规则列表。
#[tauri::command]
pub fn set_compiler_rule(
    root: String,
    rule_id: String,
    enabled: bool,
) -> R<Vec<lib::compiler_config::RuleStatus>> {
    let _gate = write_gate(&root);
    lib::compiler_config::set_rule_enabled(Path::new(&root), &rule_id, enabled).map_err(e)?;
    lib::compiler_config::list_rules(Path::new(&root)).map_err(e)
}

/// 单条诊断忽略：列出全部例外及当前状态（读命令，不加写闸）
#[tauri::command]
pub fn list_ignored_diagnostics(root: String) -> R<lib::diagnostic_ignore::IgnoreList> {
    lib::diagnostic_ignore::list_ignores(Path::new(&root)).map_err(e)
}

/// 单条诊断忽略：按稳定键忽略一条非 Error 诊断（写闸内校验当前问题、
/// 非空原因、级别后落盘）。失败返回中文错误；成功返回最新列表。
#[tauri::command]
pub fn ignore_diagnostic(
    root: String,
    request: lib::diagnostic_ignore::IgnoreRequest,
) -> R<lib::diagnostic_ignore::IgnoreList> {
    let _gate = write_gate(&root);
    lib::diagnostic_ignore::ignore_diagnostic(Path::new(&root), &request).map_err(e)
}

/// 单条诊断忽略：撤销一条例外（写闸内），返回最新列表
#[tauri::command]
pub fn restore_ignored_diagnostic(
    root: String,
    id: String,
) -> R<lib::diagnostic_ignore::IgnoreList> {
    let _gate = write_gate(&root);
    lib::diagnostic_ignore::restore_ignore(Path::new(&root), &id).map_err(e)
}

#[tauri::command]
pub fn compile_project(root: String) -> R<CompileDto> {
    match lib::compile_project(Path::new(&root)) {
        Ok(result) => {
            let diagnostics = result
                .diagnostics
                .0
                .iter()
                // diag_scenes 由核心保证与诊断列表逐条对齐；zip 逐条搬运
                .zip(&result.diag_scenes)
                .map(|(d, diag_scenes)| DiagDto {
                    severity: d.severity.as_str().to_string(),
                    code: d.code.as_str().to_string(),
                    message: d.message.clone(),
                    rule: match &d.source {
                        story_compiler::DiagnosticSource::Compiler { rule_id } => {
                            Some(rule_id.clone())
                        }
                        _ => None,
                    },
                    entity: d.loc.entity.as_ref().map(|id| id.as_str().to_string()),
                    fragment: d.loc.fragment.as_ref().map(|id| id.as_str().to_string()),
                    source: lib::diagnostic_ignore::source_key(&d.source),
                    structure: d.loc.structure.as_ref().map(|id| id.as_str().to_string()),
                    assertion: d.loc.assertion.as_ref().map(|id| id.as_str().to_string()),
                    ignorable: lib::diagnostic_ignore::ignorable_reason(d).is_none(),
                    ignore_blocker: lib::diagnostic_ignore::ignorable_reason(d),
                    scenes: diag_scenes.clone(),
                    time_related: lib::timeline::is_time_diagnostic(d.code.as_str()),
                })
                .collect();
            Ok(CompileDto {
                ok: true,
                error: None,
                diagnostics,
                ignored_count: result.ignored_count,
                stats: StatsDto {
                    fragment_count: result.stats.fragment_count,
                    entity_count: result.stats.entity_count,
                    edge_count: result.stats.edge_count,
                    assertion_count: result.stats.assertion_count,
                    evidence_count: result.stats.evidence_count,
                },
            })
        }
        Err(err) => Ok(CompileDto {
            ok: false,
            error: Some(e(err)),
            diagnostics: Vec::new(),
            ignored_count: 0,
            stats: StatsDto::default(),
        }),
    }
}

#[tauri::command]
pub fn export_markdown(
    root: String,
    include_appendix: bool,
    scene_titles: bool,
    chapter_numbering: bool,
) -> R<story_exporter_types::ExportOutputDto> {
    let output = lib::export_markdown(
        Path::new(&root),
        include_appendix,
        scene_titles,
        chapter_numbering,
    )
    .map_err(e)?;
    Ok(story_exporter_types::ExportOutputDto {
        content: output.content,
        filename: output.filename,
    })
}

#[tauri::command]
pub fn export_chapters(
    root: String,
    include_appendix: bool,
    scene_titles: bool,
    chapter_numbering: bool,
) -> R<Vec<story_exporter_types::ChapterFileDto>> {
    let files = lib::export_chapters_markdown(
        Path::new(&root),
        include_appendix,
        scene_titles,
        chapter_numbering,
    )
    .map_err(e)?;
    Ok(files
        .into_iter()
        .map(|f| story_exporter_types::ChapterFileDto {
            filename: f.filename,
            content: f.content,
        })
        .collect())
}

#[tauri::command]
pub fn export_txt(
    root: String,
    include_appendix: bool,
    scene_titles: bool,
    chapter_numbering: bool,
    paragraph_indent: bool,
) -> R<story_exporter_types::ExportOutputDto> {
    let output = lib::export_txt(
        Path::new(&root),
        include_appendix,
        scene_titles,
        chapter_numbering,
        paragraph_indent,
    )
    .map_err(e)?;
    Ok(story_exporter_types::ExportOutputDto {
        content: output.content,
        filename: output.filename,
    })
}

#[tauri::command]
pub fn export_chapters_txt(
    root: String,
    include_appendix: bool,
    scene_titles: bool,
    chapter_numbering: bool,
    paragraph_indent: bool,
) -> R<Vec<story_exporter_types::ChapterFileDto>> {
    let files = lib::export_chapters_txt(
        Path::new(&root),
        include_appendix,
        scene_titles,
        chapter_numbering,
        paragraph_indent,
    )
    .map_err(e)?;
    Ok(files
        .into_iter()
        .map(|f| story_exporter_types::ChapterFileDto {
            filename: f.filename,
            content: f.content,
        })
        .collect())
}

/// 导出为 HTML（单个可离线阅读的文件）；渲染委托给 story_exporter::HtmlExporter
#[tauri::command]
pub fn export_html(
    root: String,
    include_appendix: bool,
    scene_titles: bool,
    chapter_numbering: bool,
) -> R<story_exporter_types::ExportOutputDto> {
    let output = lib::export_html(
        Path::new(&root),
        include_appendix,
        scene_titles,
        chapter_numbering,
    )
    .map_err(e)?;
    Ok(story_exporter_types::ExportOutputDto {
        content: output.content,
        filename: output.filename,
    })
}

/// 把导出内容写入用户选择的路径
#[tauri::command]
pub fn write_text_file(path: String, content: String) -> R<()> {
    std::fs::write(&path, content).map_err(|err| format!("写入 {} 失败: {err}", path))
}

/// 全书审稿总览：编译项目 + 场景索引 → 统计 / 卷章分布 / 问题清单（只读，不加写闸）
#[tauri::command]
pub fn review_overview(root: String) -> R<lib::review::ReviewOverview> {
    lib::review::review_overview(Path::new(&root)).map_err(e)
}

/// 审稿报告（Markdown）：issue_keys 为 None = 全书报告；Some = 只列这些稳定键的问题
#[tauri::command]
pub fn review_report(
    root: String,
    issue_keys: Option<Vec<String>>,
) -> R<story_exporter_types::ExportOutputDto> {
    let selection = issue_keys.map(|keys| lib::review_report::ReportSelection { issue_keys: keys });
    let report =
        lib::review_report::review_report(Path::new(&root), selection.as_ref()).map_err(e)?;
    Ok(story_exporter_types::ExportOutputDto {
        content: report.content,
        filename: report.filename,
    })
}

// ============================================================================
// AI
// ============================================================================

#[tauri::command]
pub fn get_ai_config() -> R<AiConfigDto> {
    let config = lib::read_global_ai_config().map_err(e)?;
    Ok(AiConfigDto::from(&config))
}

#[tauri::command]
pub fn set_ai_config(config: AiConfigDto) -> R<()> {
    lib::write_global_ai_config(&(&config).into()).map_err(e)
}

/// 内置 Provider 预设（常见服务商模板）
#[tauri::command]
pub fn provider_presets() -> Vec<lib::ProviderPreset> {
    lib::provider_presets()
}

/// 测试档案连通性（先试零消耗的模型列表，失败退最小生成调用）
#[tauri::command]
pub fn ai_test_profile(profile: AiProfileDto) -> lib::ProfileTestRecord {
    lib::test_profile(&(&profile).into())
}

/// 拉取模型列表（用编辑中的档案参数，不必先保存）
#[tauri::command]
pub fn ai_list_models(
    provider: String,
    api_url: Option<String>,
    api_url_full: Option<bool>,
    api_key: Option<String>,
) -> R<Vec<String>> {
    lib::list_models(
        &provider,
        api_url.as_deref(),
        api_url_full.unwrap_or(false),
        api_key.as_deref(),
    )
    .map_err(e)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiWriteResultDto {
    pub fragment_ids: Vec<String>,
    pub tokens_used: usize,
}

/// 从全局配置构建指定用途的 Provider
///
/// 用途 → 档案：有分配用分配（档案删除后悬空自动回退默认），
/// 未分配的用途走激活档案；一个档案都没有时退回旧字段 / 环境变量。
fn active_provider(
    purpose: &str,
) -> Result<std::sync::Arc<dyn story_ai_runtime::AiProvider>, String> {
    let provider = lib::create_provider_for_purpose(purpose, "anthropic", None).map_err(e)?;
    Ok(std::sync::Arc::from(provider))
}

// ── 流式续写 ──────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteStreamMsg {
    /// "delta" — text 为增量文本；"done" — text 为新段落 ID（逗号分隔，可能为空）
    pub kind: String,
    pub text: String,
}

/// AI 流式续写当前场景（增量经 Channel 推送，结束后自动保存为新段落）
///
/// 整体超时 5 分钟 — AI 服务长时间无响应时返回错误，避免前端永远等待。
#[tauri::command]
pub async fn ai_write_scene(
    root: String,
    scene_id: String,
    instruction: Option<String>,
    on_event: tauri::ipc::Channel<WriteStreamMsg>,
) -> R<AiWriteResultDto> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        let provider = active_provider(lib::purpose::WRITE)?;

        let result = lib::write_fragment_streaming(
            Path::new(&root),
            &scene_id,
            provider.as_ref(),
            instruction.as_deref(),
            &|ev| {
                if let story_ai_runtime::StreamEvent::Delta { delta } = ev {
                    let _ = on_event.send(WriteStreamMsg {
                        kind: "delta".into(),
                        text: delta,
                    });
                }
            },
        )
        .map_err(e)?;

        // 落盘进项目锁（LLM 流式阶段不持锁，只有写入瞬间排队）
        let _gate = write_gate(&root);
        let ids = lib::save_write_result(Path::new(&root), &scene_id, &result).map_err(e)?;

        // 完成信号走 Channel（带结果），命令返回值作兜底——两条通路谁先到都生效
        let _ = on_event.send(WriteStreamMsg {
            kind: "done".into(),
            text: ids.join(","),
        });

        Ok(AiWriteResultDto {
            fragment_ids: ids,
            tokens_used: result.tokens_used,
        })
    });

    match tokio::time::timeout(std::time::Duration::from_secs(300), task).await {
        Ok(res) => res.map_err(|err| format!("任务执行失败: {err}"))?,
        Err(_) => Err("AI 服务长时间没有响应，请稍后重试或检查网络与 AI 设置".to_string()),
    }
}

// ── 行内补全（幽灵补全）──────────────────────────────────

/// 行内补全的取消槽：同一时刻只保留最新一次补全，新请求自动顶掉旧请求
static COMPLETE_CANCEL: std::sync::Mutex<Option<story_ai_runtime::CancelToken>> =
    std::sync::Mutex::new(None);

/// 占用补全槽位：取消旧令牌，登记并返回新令牌
fn begin_complete_slot() -> story_ai_runtime::CancelToken {
    let mut guard = COMPLETE_CANCEL.lock().unwrap();
    if let Some(old) = guard.take() {
        old.cancel();
    }
    let token = story_ai_runtime::CancelToken::new();
    *guard = Some(token.clone());
    token
}

/// 主动取消当前补全（无补全在跑时是空操作）
fn cancel_complete_slot() {
    if let Some(token) = COMPLETE_CANCEL.lock().unwrap().take() {
        token.cancel();
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCompleteResultDto {
    pub text: String,
    pub tokens_used: usize,
}

/// AI 行内补全（编辑器幽灵补全，流式）
///
/// 增量经 Channel 推送（kind="delta"），结束发 kind="done"（text 为完整补全），
/// 返回值作兜底。补全讲究快：超时 90 秒；新请求 / 取消命令会终止旧请求。
#[tauri::command]
pub async fn ai_complete_fragment(
    root: String,
    fragment_id: String,
    before: String,
    after: Option<String>,
    on_event: tauri::ipc::Channel<WriteStreamMsg>,
) -> R<AiCompleteResultDto> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        // 快慢权衡在 complete_with_fallback 里：先按档案配置（缺省关思考）
        // 小配额快跑，遇到强制思考模型（拒收参数 / 配额被吃空）自动
        // 以 Auto + 大配额重试一次
        let token = begin_complete_slot();

        let done_channel = on_event.clone();
        let on_delta: std::sync::Arc<dyn Fn(&str) + Send + Sync> =
            std::sync::Arc::new(move |delta: &str| {
                let _ = on_event.send(WriteStreamMsg {
                    kind: "delta".into(),
                    text: delta.to_string(),
                });
            });

        let result = lib::complete_with_fallback(
            Path::new(&root),
            &fragment_id,
            &before,
            after.as_deref(),
            &token,
            &on_delta,
        )
        .map_err(e)?;

        let _ = done_channel.send(WriteStreamMsg {
            kind: "done".into(),
            text: result.text.clone(),
        });

        Ok(AiCompleteResultDto {
            text: result.text,
            tokens_used: result.tokens_used,
        })
    });

    match tokio::time::timeout(std::time::Duration::from_secs(90), task).await {
        Ok(res) => res.map_err(|err| format!("任务执行失败: {err}"))?,
        Err(_) => {
            cancel_complete_slot();
            Err("行内补全超时，请稍候再试".to_string())
        }
    }
}

/// 取消进行中的行内补全（编辑器里继续打字 / 关闭幽灵时调用）
#[tauri::command]
pub fn ai_complete_cancel() -> bool {
    let had = COMPLETE_CANCEL.lock().unwrap().is_some();
    cancel_complete_slot();
    had
}

// ── AI 味检测（手动触发，结果交妙笔改进） ─────────────────

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCheckItemDto {
    /// 命中处原文引用
    pub quote: String,
    /// 特征编号（如 "A"、"14"）
    pub feature_id: String,
    /// 特征名称
    pub feature_name: String,
    /// Strong | Medium | Weak
    pub severity: String,
    /// 一两句话说明问题
    pub explanation: String,
    /// 命中所在片段（fragment 范围检测时回填为被检片段）
    pub fragment_id: Option<String>,
    /// 片段归属是否为推测（引文未能匹配回原文，归到块内首片段时 true）
    pub fragment_uncertain: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCheckResultDto {
    /// "fragment" | "scene" | "chapter"
    pub scope: String,
    pub scope_id: String,
    /// 一两句话概括最突出的问题
    pub summary: String,
    pub tokens_used: usize,
    pub items: Vec<AiCheckItemDto>,
}

/// AI 味检测（单片段 / 整场景 / 整章）
///
/// 前端手动触发：结果回传格式化后填入妙笔输入框，让 Agent 逐条改进。
#[tauri::command]
pub async fn ai_check(root: String, scope: String, id: String) -> R<AiCheckResultDto> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        let provider = active_provider(lib::purpose::CHECK)?;

        let map_items = |items: &[lib::AiCheckItem], fallback_fid: Option<&str>| {
            items
                .iter()
                .map(|it| AiCheckItemDto {
                    quote: it.quote.clone(),
                    feature_id: it.feature_id.clone(),
                    feature_name: it.feature_name.clone(),
                    severity: format!("{:?}", it.severity),
                    explanation: it.explanation.clone(),
                    fragment_id: it
                        .fragment_id
                        .clone()
                        .or_else(|| fallback_fid.map(str::to_string)),
                    fragment_uncertain: it.fragment_uncertain,
                })
                .collect()
        };

        match scope.as_str() {
            "fragment" => {
                let r = lib::check_fragment(Path::new(&root), &id, &provider).map_err(e)?;
                let items = map_items(&r.items, Some(&id));
                Ok(AiCheckResultDto {
                    scope,
                    scope_id: id,
                    summary: r.summary,
                    tokens_used: r.tokens_used,
                    items,
                })
            }
            "scene" | "chapter" => {
                let cs = if scope == "scene" {
                    lib::CheckScope::Scene
                } else {
                    lib::CheckScope::Chapter
                };
                let r = lib::check_scope(Path::new(&root), cs, &id, &provider).map_err(e)?;
                Ok(AiCheckResultDto {
                    scope: r.scope,
                    scope_id: r.scope_id,
                    summary: r.summary,
                    tokens_used: r.tokens_used,
                    items: map_items(&r.items, None),
                })
            }
            other => Err(format!(
                "未知检测范围: {other}（支持 fragment / scene / chapter）"
            )),
        }
    });

    match tokio::time::timeout(std::time::Duration::from_secs(300), task).await {
        Ok(res) => res.map_err(|err| format!("任务执行失败: {err}"))?,
        Err(_) => Err("AI 检测长时间没有响应，请稍后重试".to_string()),
    }
}

/// AI 锚定单片段的回执：落盘后的权威锚点集 + 仍待处置的指代
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorApplyDto {
    /// 本次 LLM 判定并入的锚点数（不含既有的手动锚点）
    pub applied: usize,
    pub anchors: Vec<AnchorDto>,
    /// (指代原文, 模型提示)，已汇入 anchoring.toml 台账（右栏锚定待审面板）
    pub unresolved: Vec<(String, String)>,
}

/// AI 理解锚定单片段（指代消解补锚，合并语义：保留已有手动锚点）
///
/// 前端手动触发（改稿后按新正文一键补锚）；复用妙笔 agent 的模型档案。
#[tauri::command]
pub async fn ai_anchor_fragment(root: String, fragment_id: String) -> R<AnchorApplyDto> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        // 写入口：锚定会改写片段文件，与外部 Agent / 妙笔的写操作同闸排队
        let _gate = write_gate(&root);
        let provider = active_provider(lib::purpose::AGENT)?;
        let ctx = lib::tools::ToolContext::new(std::path::PathBuf::from(&root));
        let outcome = lib::tools::anchor_fragment_merge(&ctx, &provider, &fragment_id)?;
        let anchors = read_fragment_anchors(&root, &fragment_id)?;
        Ok(AnchorApplyDto {
            applied: outcome.anchored.len(),
            anchors,
            unresolved: outcome.unresolved,
        })
    });

    match tokio::time::timeout(std::time::Duration::from_secs(300), task).await {
        Ok(res) => res.map_err(|err| format!("任务执行失败: {err}"))?,
        Err(_) => Err("AI 锚定长时间没有响应，请稍后重试".to_string()),
    }
}

/// 定位片段所属场景（审校报告精确跳转用）
#[tauri::command]
pub fn scene_of_fragment(root: String, fragment_id: String) -> R<String> {
    lib::scene_of_fragment(&paths(&root), &fragment_id).map_err(e)
}

/// 全书正文关键词检索（按阅读顺序返回命中片段与上下文摘录，对齐 AI 的 search_text 工具）
#[tauri::command]
pub fn search_text(root: String, query: String) -> R<Vec<lib::search::SearchHit>> {
    lib::search::search_text(Path::new(&root), &query, 200).map_err(e)
}

// ============================================================================
// 全书查找替换（RFC-0020）
// ============================================================================
//
// 命令名与前端 `api.replace*` 一一对应；类型直接透传 studio-lib 的
// replace_engine / replace_batch（serde camelCase，前端 DTO 与之逐字段对应）。
// 计划由后端计算并保管，执行只回传 planId 与勾选的匹配项 ID。
//
// 预览可能扫百万字、执行要做整段事务：全部放线程池（不卡主线程），
// 读 / 写守卫在阻塞线程里取、随闭包存活——整个操作持锁，与 MCP、CLI 的
// 读写同一把项目锁排队。

/// 预览（只读，不改正文）：完整匹配集合、上下文与影响范围。计划登记在
/// 进程内计划表，执行只回传计划 ID。
#[tauri::command]
pub async fn replace_preview(
    root: String,
    options: lib::MatchOptions,
    scope: lib::ReplaceScope,
) -> R<lib::ReplacePlan> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::ReplacePlan> {
        let _gate = read_gate(&root);
        lib::replace_preview(Path::new(&root), &options, &scope).map_err(e)
    })
    .await
    .map_err(|err| format!("替换预览任务异常结束：{err}"))?
}

/// 执行批量替换（写守卫）。`match_ids` None = 全部匹配项；Some(空数组) 原样
/// 传给库层，由库层报「没有选中任何匹配项」。
#[tauri::command]
pub async fn replace_execute(
    root: String,
    plan_id: String,
    match_ids: Option<Vec<String>>,
) -> R<lib::ExecuteOutcome> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::ExecuteOutcome> {
        let _gate = write_gate(&root);
        let selection = match match_ids {
            None => lib::Selection::All,
            Some(ids) => lib::Selection::Matches { ids },
        };
        lib::replace_execute(Path::new(&root), &plan_id, &selection).map_err(e)
    })
    .await
    .map_err(|err| format!("替换执行任务异常结束：{err}"))?
}

/// 撤销一笔已完成的替换（写守卫；全有或全无，内容已变则 conflict）
#[tauri::command]
pub async fn replace_undo(root: String, batch_id: String) -> R<lib::UndoOutcome> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::UndoOutcome> {
        let _gate = write_gate(&root);
        lib::replace_undo(Path::new(&root), &batch_id).map_err(e)
    })
    .await
    .map_err(|err| format!("替换撤销任务异常结束：{err}"))?
}

/// 批量替换历史（按创建时间倒序，含未完成批次）
#[tauri::command]
pub async fn replace_batches(root: String) -> R<Vec<lib::BatchSummary>> {
    tauri::async_runtime::spawn_blocking(move || -> R<Vec<lib::BatchSummary>> {
        let _gate = read_gate(&root);
        lib::replace_list_batches(Path::new(&root)).map_err(e)
    })
    .await
    .map_err(|err| format!("替换历史任务异常结束：{err}"))?
}

/// 单笔批次详情（逐片段状态按盘面现状给出）
#[tauri::command]
pub async fn replace_batch_detail(root: String, batch_id: String) -> R<lib::BatchDetail> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::BatchDetail> {
        let _gate = read_gate(&root);
        lib::replace_batch_detail(Path::new(&root), &batch_id).map_err(e)
    })
    .await
    .map_err(|err| format!("替换详情任务异常结束：{err}"))?
}

/// 恢复未完成批次（Applying / FailedPartial）：续做（complete）或回退（rollback），
/// 写守卫内按盘面现状逐片段核对，遇冲突即停
#[tauri::command]
pub async fn replace_recover(
    root: String,
    batch_id: String,
    action: String,
) -> R<lib::RecoverOutcome> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::RecoverOutcome> {
        let action = match action.as_str() {
            "complete" => lib::RecoverAction::Complete,
            "rollback" => lib::RecoverAction::Rollback,
            other => return Err(format!("无效的恢复方式: {other}")),
        };
        let _gate = write_gate(&root);
        lib::replace_recover(Path::new(&root), &batch_id, action).map_err(e)
    })
    .await
    .map_err(|err| format!("替换恢复任务异常结束：{err}"))?
}

// ── Git 版本档案 ─────────────────────────────────────────

/// 仓库状态检测（git 可用性 / 已初始化 / 嵌套 / 未存档变更）
#[tauri::command]
pub fn git_status(root: String) -> R<lib::GitStatusDto> {
    Ok(lib::git_status(Path::new(&root)))
}

/// 初始化版本仓库（幂等；嵌套仓库拒绝接管）
#[tauri::command]
pub fn git_init(root: String) -> R<lib::GitStatusDto> {
    lib::git_init(Path::new(&root)).map_err(e)
}

/// 存档当前状态（无变更自动跳过）
#[tauri::command]
pub fn git_commit(root: String, message: Option<String>) -> R<lib::GitCommitResult> {
    let msg = message
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "手动存档".to_string());
    lib::git_commit(Path::new(&root), &msg).map_err(e)
}

/// 存档历史（新 → 旧）
#[tauri::command]
pub fn git_log(root: String, limit: Option<u32>) -> R<Vec<lib::GitCommitDto>> {
    lib::git_log(Path::new(&root), limit.unwrap_or(50)).map_err(e)
}

/// 恢复到指定存档（先自动备份当前状态，历史全程保留）
#[tauri::command]
pub fn git_restore(root: String, commit_id: String) -> R<lib::GitCommitResult> {
    lib::git_restore(Path::new(&root), &commit_id).map_err(e)
}

/// 文件级改动统计：from → to（to 省略为工作区）
#[tauri::command]
pub fn git_diff_summary(
    root: String,
    from: String,
    to: Option<String>,
) -> R<Vec<lib::GitDiffFileDto>> {
    lib::git_diff_summary(Path::new(&root), &from, to.as_deref()).map_err(e)
}

/// 单文件 diff 明细（hunk + 增删行）
#[tauri::command]
pub fn git_diff_file(
    root: String,
    from: String,
    to: Option<String>,
    path: String,
) -> R<lib::GitDiffDetailDto> {
    lib::git_diff_file(Path::new(&root), &from, to.as_deref(), &path).map_err(e)
}

// ── Agent 对话（妙笔） ───────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventDto {
    /// ai | toolCall | toolResult | error | plan | planProgress | reasoning
    /// | compacted | ask | retrying
    pub kind: String,
    /// 主文本（AI 增量 / 问题 / 思考 / 错误 / 摘要）
    pub text: String,
    pub tool: Option<String>,
    /// 工具调用的 ID：toolCall / toolResult / 工具失败的 error 事件都带同一个值，
    /// 前端据此把调用与结果精确配对（同一轮可能有多个同名工具并发执行）
    pub tool_call_id: Option<String>,
    /// 工具参数 / 工具结果 / 计划明细
    pub detail: Option<String>,
    /// ask 的预设选项
    pub options: Vec<String>,
    pub prompt_id: Option<String>,
    pub extra: Option<serde_json::Value>,
}

impl From<&story_ai_runtime::AgentStep> for AgentEventDto {
    fn from(step: &story_ai_runtime::AgentStep) -> Self {
        use story_ai_runtime::AgentStep as S;
        let base = || AgentEventDto {
            kind: String::new(),
            text: String::new(),
            tool: None,
            tool_call_id: None,
            detail: None,
            options: vec![],
            prompt_id: None,
            extra: None,
        };
        match step {
            S::UserMessage { content } => AgentEventDto {
                kind: "user".into(),
                text: content.clone(),
                ..base()
            },
            S::AiText { content } => AgentEventDto {
                kind: "ai".into(),
                text: content.clone(),
                ..base()
            },
            S::ToolCall {
                tool_name,
                arguments,
                tool_call_id,
            } => AgentEventDto {
                kind: "toolCall".into(),
                tool: Some(tool_name.clone()),
                tool_call_id: tool_call_id.clone(),
                detail: Some(arguments.to_string()),
                ..base()
            },
            S::ToolResult {
                tool_name,
                content,
                tool_call_id,
            } => AgentEventDto {
                kind: "toolResult".into(),
                tool: Some(tool_name.clone()),
                tool_call_id: tool_call_id.clone(),
                detail: Some(content.clone()),
                ..base()
            },
            S::Error {
                message,
                tool_call_id,
            } => AgentEventDto {
                kind: "error".into(),
                text: message.clone(),
                tool_call_id: tool_call_id.clone(),
                ..base()
            },
            S::Planning { plan } => AgentEventDto {
                kind: "plan".into(),
                extra: serde_json::to_value(plan).ok(),
                ..base()
            },
            S::PlanProgress {
                subtask_index,
                total,
                description,
            } => AgentEventDto {
                kind: "planProgress".into(),
                text: description.clone(),
                extra: Some(serde_json::json!({ "current": subtask_index + 1, "total": total })),
                ..base()
            },
            S::Reasoning { thought } => AgentEventDto {
                kind: "reasoning".into(),
                text: thought.clone(),
                ..base()
            },
            S::ContextCompacted {
                summary,
                tokens_saved,
            } => AgentEventDto {
                kind: "compacted".into(),
                text: summary.clone(),
                extra: Some(serde_json::json!({ "tokensSaved": tokens_saved })),
                ..base()
            },
            S::AskUser {
                prompt_id,
                question,
                options,
            } => AgentEventDto {
                kind: "ask".into(),
                text: question.clone(),
                options: options.clone(),
                prompt_id: Some(prompt_id.clone()),
                ..base()
            },
            S::Retrying {
                attempt,
                max_retries,
                reason,
            } => AgentEventDto {
                kind: "retrying".into(),
                text: reason.clone(),
                extra: Some(serde_json::json!({ "attempt": attempt, "max": max_retries })),
                ..base()
            },
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTraceDto {
    pub total_tokens: usize,
    pub tool_call_count: usize,
}

/// Agent 对话（项目模式，按 session 保持记忆）
///
/// 运行中步骤经 Channel 推送；遇 AskUser 时命令会阻塞在内层，
/// 前端调用 `agent_respond` 提交回答后继续。
#[tauri::command]
pub async fn agent_chat(
    root: String,
    session_id: String,
    message: String,
    on_event: tauri::ipc::Channel<AgentEventDto>,
) -> R<AgentTraceDto> {
    tauri::async_runtime::spawn_blocking(move || {
        let provider = active_provider(lib::purpose::AGENT)?;
        let on_step: story_ai_runtime::StepCallback =
            std::sync::Arc::new(move |step: story_ai_runtime::AgentStep| {
                let _ = on_event.send(AgentEventDto::from(&step));
            });
        let trace =
            lib::agent_chat_streaming(Path::new(&root), &session_id, provider, &message, on_step)
                .map_err(e)?;
        Ok(AgentTraceDto {
            total_tokens: trace.total_tokens,
            tool_call_count: trace.tool_call_count,
        })
    })
    .await
    .map_err(|err| format!("任务执行失败: {err}"))?
}

/// 回答 Agent 的提问（唤醒阻塞中的对话）
#[tauri::command]
pub fn agent_respond(session_id: String, answer: String) -> bool {
    lib::tools::respond_agent(&session_id, &answer)
}

/// 停止当前 Agent 运行
#[tauri::command]
pub fn agent_cancel(session_id: String) -> bool {
    lib::tools::cancel_agent(&session_id)
}

/// 结束会话并清理记忆
#[tauri::command]
pub fn agent_drop_session(session_id: String) {
    lib::tools::drop_session(&session_id)
}

// ── 妙笔会话历史（存于项目目录 .novelstudio/chats/，随项目走） ──

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMetaDto {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatFileDto {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    /// 时间线条目（前端自有结构，原样存取）
    pub items: Vec<serde_json::Value>,
}

fn chats_dir(root: &str) -> std::path::PathBuf {
    Path::new(root).join(".novelstudio").join("chats")
}

fn read_chat(path: &Path) -> Result<ChatFileDto, String> {
    let content = read_file(path)?;
    serde_json::from_str(&content).map_err(|e| format!("会话文件解析失败: {e}"))
}

#[tauri::command]
pub fn chat_list(root: String) -> R<Vec<ChatMetaDto>> {
    let dir = chats_dir(&root);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return Ok(Vec::new()),
    };
    let mut list = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(chat) = read_chat(&path) {
            list.push(ChatMetaDto {
                id: chat.id,
                title: chat.title,
                updated_at: chat.updated_at,
            });
        }
    }
    list.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
    Ok(list)
}

#[tauri::command]
pub fn chat_load(root: String, id: String) -> R<ChatFileDto> {
    let path = chats_dir(&root).join(format!("{id}.json"));
    if !path.exists() {
        return Err("会话不存在".into());
    }
    read_chat(&path)
}

#[tauri::command]
pub fn chat_save(root: String, chat: ChatFileDto) -> R<()> {
    let dir = chats_dir(&root);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建会话目录失败: {e}"))?;
    let path = dir.join(format!("{}.json", chat.id));
    let content =
        serde_json::to_string_pretty(&chat).map_err(|e| format!("序列化会话失败: {e}"))?;
    std::fs::write(path, content).map_err(|e| format!("写入会话失败: {e}"))
}

#[tauri::command]
pub fn chat_delete(root: String, id: String) -> R<()> {
    let path = chats_dir(&root).join(format!("{id}.json"));
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("删除会话失败: {e}"))?;
    }
    Ok(())
}

// ── AI 建书（分步向导：构思候选 → 开书 → 设定 → 大纲批次）──

/// 第 1 步：生成构思候选（3 个方向，纯 LLM 无落盘）
#[tauri::command]
pub async fn ai_book_concepts(options: lib::BookCreationOptions) -> R<Vec<lib::BookConcept>> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        let provider = active_provider(lib::purpose::DESIGN)?;
        lib::ai_book_concepts(&options, provider).map_err(e)
    });
    one_call_timeout(task).await
}

/// 第 2 步：用确认后的概念建项目（返回项目根目录）
#[tauri::command]
pub fn create_book_project(
    parent_dir: String,
    concept: lib::BookConcept,
    options: lib::BookCreationOptions,
) -> R<String> {
    lib::create_book_project(Path::new(&parent_dir), &concept, &options).map_err(e)
}

/// 第 3 步：生成设定草稿（世界观/角色/关系/线索；草稿不落盘，调用记账到项目账本）
#[tauri::command]
pub async fn ai_book_world(
    root: String,
    concept: lib::BookConcept,
    options: lib::BookCreationOptions,
) -> R<lib::WorldDraft> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        let provider = active_provider(lib::purpose::DESIGN)?;
        lib::ai_book_world(Path::new(&root), &concept, &options, provider).map_err(e)
    });
    one_call_timeout(task).await
}

/// 第 3 步确认：保存设定草稿（确定性落盘）
#[tauri::command]
pub fn save_book_world(root: String, draft: lib::WorldDraft) -> R<lib::WorldSaveReport> {
    let _gate = write_gate(&root);
    lib::save_book_world(Path::new(&root), &draft).map_err(e)
}

/// 第 4 步 / 续排：生成下一批章节脉络草稿（含已完成章节上下文）
#[tauri::command]
pub async fn ai_book_outline_batch(root: String, count: u32) -> R<lib::OutlineBatchDraft> {
    let task = tauri::async_runtime::spawn_blocking(move || {
        let provider = active_provider(lib::purpose::DESIGN)?;
        lib::ai_book_outline_batch(Path::new(&root), count, provider).map_err(e)
    });
    one_call_timeout(task).await
}

/// 第 4 步确认 / 续排保存：追加章节脉络到 chapters.toml
#[tauri::command]
pub fn save_book_outline_batch(root: String, draft: lib::OutlineBatchDraft) -> R<usize> {
    let _gate = write_gate(&root);
    lib::save_book_outline_batch(Path::new(&root), &draft).map_err(e)
}

/// 取消进行中的建书阶段调用
#[tauri::command]
pub fn ai_book_cancel() -> bool {
    lib::cancel_book_creation()
}

/// 单次 LLM 阶段调用的统一超时（每次只生成一个阶段，5 分钟足够）
async fn one_call_timeout<T>(
    task: tauri::async_runtime::JoinHandle<Result<T, String>>,
) -> Result<T, String> {
    match tokio::time::timeout(std::time::Duration::from_secs(300), task).await {
        Ok(res) => res.map_err(|err| format!("任务执行失败: {err}"))?,
        Err(_) => Err(
            "这一步等得太久了，已停止等待。可以重试，或在设置里给「AI 建书」换一个更快的档案"
                .to_string(),
        ),
    }
}

// ── 逐章成书流水线 ────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowIssueDto {
    /// word_count / truncated / dup_paragraph / compile_error / compile_warning
    pub code: String,
    /// 硬伤（需要停下来等你决定）
    pub hard: bool,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowEventDto {
    /// runStarted | chapterStarted | beats | materialized | delta
    /// | committed | qualityCheck | chapterCompleted | paused
    /// | cancelled | finished
    pub kind: String,
    pub index: Option<usize>,
    pub title: Option<String>,
    /// delta 为正文增量；qualityCheck/paused 之外的文本信息
    pub text: Option<String>,
    pub beats: Vec<String>,
    pub words: Option<u32>,
    pub passed: Option<bool>,
    pub issues: Vec<WorkflowIssueDto>,
    pub pending: Option<usize>,
    pub resume: Option<bool>,
    pub completed_this_run: Option<usize>,
    pub remaining: Option<usize>,
}

impl From<&lib::WorkflowEvent> for WorkflowEventDto {
    fn from(ev: &lib::WorkflowEvent) -> Self {
        use lib::WorkflowEvent as E;
        fn to_issues(v: &[lib::QualityIssue]) -> Vec<WorkflowIssueDto> {
            v.iter()
                .map(|i| WorkflowIssueDto {
                    code: i.code.clone(),
                    hard: i.hard,
                    message: i.message.clone(),
                })
                .collect()
        }
        let mut dto = WorkflowEventDto {
            kind: String::new(),
            index: None,
            title: None,
            text: None,
            beats: Vec::new(),
            words: None,
            passed: None,
            issues: Vec::new(),
            pending: None,
            resume: None,
            completed_this_run: None,
            remaining: None,
        };
        match ev {
            E::RunStarted { pending, resume } => {
                dto.kind = "runStarted".into();
                dto.pending = Some(*pending);
                dto.resume = Some(*resume);
            }
            E::ChapterStarted { index, title } => {
                dto.kind = "chapterStarted".into();
                dto.index = Some(*index);
                dto.title = Some(title.clone());
            }
            E::BeatsGenerated { index, beats } => {
                dto.kind = "beats".into();
                dto.index = Some(*index);
                dto.beats = beats.clone();
            }
            E::ChapterMaterialized { index, .. } => {
                dto.kind = "materialized".into();
                dto.index = Some(*index);
            }
            E::Delta { index, delta } => {
                dto.kind = "delta".into();
                dto.index = Some(*index);
                dto.text = Some(delta.clone());
            }
            E::ChapterCommitted { index, words, .. } => {
                dto.kind = "committed".into();
                dto.index = Some(*index);
                dto.words = Some(*words);
            }
            E::QualityCheck {
                index,
                passed,
                issues,
            } => {
                dto.kind = "qualityCheck".into();
                dto.index = Some(*index);
                dto.passed = Some(*passed);
                dto.issues = to_issues(issues);
            }
            E::ChapterCompleted { index } => {
                dto.kind = "chapterCompleted".into();
                dto.index = Some(*index);
            }
            E::Paused {
                index,
                title,
                issues,
            } => {
                dto.kind = "paused".into();
                dto.index = Some(*index);
                dto.title = Some(title.clone());
                dto.issues = to_issues(issues);
            }
            E::Cancelled => dto.kind = "cancelled".into(),
            E::Finished {
                outcome,
                completed_this_run,
                remaining,
            } => {
                dto.kind = "finished".into();
                dto.text = Some(outcome.clone());
                dto.completed_this_run = Some(*completed_this_run);
                dto.remaining = Some(*remaining);
            }
        }
        dto
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowReportDto {
    /// done | paused | cancelled | batch_limit
    pub outcome: String,
    pub completed_this_run: usize,
    pub remaining: usize,
    pub paused_index: Option<usize>,
    pub paused_title: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStateDto {
    /// idle | paused | done
    pub phase: String,
    pub paused_index: Option<usize>,
    pub paused_title: Option<String>,
    pub paused_issues: Vec<WorkflowIssueDto>,
    pub target_words: u32,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterProgressDto {
    pub index: usize,
    pub title: String,
    /// planned | writing | completed
    pub status: String,
}

/// 运行逐章成书流水线（事件经 Channel 推送，命令返回值为兜底结果）。
///
/// `action`：run（开始/续写）| approve（接受暂停的章节）| rewrite（重写）| skip（跳过）
#[tauri::command]
pub async fn workflow_run(
    root: String,
    action: String,
    target_words: Option<u32>,
    max_chapters: Option<u32>,
    on_event: tauri::ipc::Channel<WorkflowEventDto>,
) -> R<WorkflowReportDto> {
    let action = match action.as_str() {
        "run" => lib::WorkflowAction::Run,
        "approve" => lib::WorkflowAction::Approve,
        "rewrite" => lib::WorkflowAction::Rewrite,
        "skip" => lib::WorkflowAction::Skip,
        other => return Err(format!("未知的流水线操作: {other}")),
    };

    let task = tauri::async_runtime::spawn_blocking(move || {
        // Approve/Skip 决策后流水线会继续写下一章，统一用真实 Provider
        let provider = active_provider(lib::purpose::WORKFLOW)?;

        let cfg = lib::WorkflowConfig {
            target_words: target_words.unwrap_or(2000),
            min_ratio: 0.6,
            max_rewrites: 2,
            max_chapters,
        };

        let report = lib::run_workflow(
            Path::new(&root),
            provider,
            action,
            Some(cfg),
            std::sync::Arc::new(move |ev: lib::WorkflowEvent| {
                let _ = on_event.send(WorkflowEventDto::from(&ev));
            }),
            &story_ai_runtime::CancelToken::new(),
        )
        .map_err(e)?;

        Ok(WorkflowReportDto {
            outcome: report.outcome,
            completed_this_run: report.completed_this_run,
            remaining: report.remaining,
            paused_index: report.paused.as_ref().map(|p| p.index),
            paused_title: report.paused.as_ref().map(|p| p.title.clone()),
        })
    });

    // 多章长任务：上限 2 小时（正常应远小于此；停止按钮走 workflow_cancel）
    match tokio::time::timeout(std::time::Duration::from_secs(7200), task).await {
        Ok(res) => res.map_err(|err| format!("任务执行失败: {err}"))?,
        Err(_) => Err("成书流水线运行时间过长，已停止等待（进度已保存，可随时继续）".to_string()),
    }
}

/// 停止正在运行的流水线（进度保留，下次继续）
#[tauri::command]
pub fn workflow_cancel() -> bool {
    lib::workflow_cancel()
}

/// 流水线状态（冷启动恢复界面）
#[tauri::command]
pub fn workflow_status(root: String) -> R<WorkflowStateDto> {
    let state = lib::workflow_status(Path::new(&root)).map_err(e)?;
    Ok(WorkflowStateDto {
        phase: state.phase,
        paused_index: state.paused.as_ref().map(|p| p.index),
        paused_title: state.paused.as_ref().map(|p| p.title.clone()),
        paused_issues: state
            .paused
            .map(|p| {
                p.issues
                    .iter()
                    .map(|i| WorkflowIssueDto {
                        code: i.code.clone(),
                        hard: i.hard,
                        message: i.message.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        target_words: state.config.target_words,
    })
}

/// 章节进度列表（来自章节脉络）
#[tauri::command]
pub fn chapter_progress(root: String) -> R<Vec<ChapterProgressDto>> {
    lib::chapter_progress(Path::new(&root)).map_err(e).map(|v| {
        v.into_iter()
            .map(|c| ChapterProgressDto {
                index: c.index,
                title: c.title,
                status: c.status,
            })
            .collect()
    })
}

/// 写作进度看板整份快照：计划（chapters.toml）与正文（structure.toml + 片段）按
/// chapterId 关联，一次带回全书字数、卷汇总、逐章行与提示。只读，不进写闸、
/// 不迁移、不写盘；要逐个打开片段文件（长篇数千个），放进线程池，不占主线程
/// （同 timeline_overview）。
#[tauri::command]
pub async fn progress_overview(root: String) -> R<lib::progress::ProgressOverview> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::progress::ProgressOverview> {
        let p = paths(&root);
        lib::progress::progress_overview(&p).map_err(e)
    })
    .await
    .map_err(|err| format!("写作进度快照任务异常结束：{err}"))?
}

/// 一批片段变更后重算所属场景的最新字数（只读受影响场景的全部片段，不扫全书）。
/// 只读，不进写闸、不写盘；放线程池，不占主线程（同 progress_overview）。
#[tauri::command]
pub async fn scene_words_for_fragments(
    root: String,
    fragment_ids: Vec<String>,
) -> R<lib::progress::SceneWordsReport> {
    tauri::async_runtime::spawn_blocking(move || -> R<lib::progress::SceneWordsReport> {
        let p = paths(&root);
        lib::progress::scene_words_for_fragments(&p, &fragment_ids).map_err(e)
    })
    .await
    .map_err(|err| format!("场景字数重算任务异常结束：{err}"))?
}

// ============================================================================
// MCP 服务（外部 Agent 接入）— Streamable HTTP 传输
// ============================================================================

/// 进程内至多一个 MCP HTTP 服务实例
static MCP_HTTP_SLOT: std::sync::OnceLock<std::sync::Mutex<Option<story_mcp::McpHttpHandle>>> =
    std::sync::OnceLock::new();

fn mcp_slot() -> &'static std::sync::Mutex<Option<story_mcp::McpHttpHandle>> {
    MCP_HTTP_SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatusDto {
    pub running: bool,
    pub url: String,
    pub port: u16,
    /// 本次启动随机生成的 Bearer Token（外部客户端接入凭据）
    pub token: String,
    pub read_only: bool,
    pub project_dir: String,
    pub tool_count: usize,
}

fn mcp_status_from(handle: Option<&story_mcp::McpHttpHandle>) -> McpServerStatusDto {
    match handle {
        Some(h) => McpServerStatusDto {
            running: true,
            url: h.url(),
            port: h.port(),
            token: h.token().to_string(),
            read_only: h.read_only(),
            project_dir: h
                .project_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            tool_count: h.tool_count(),
        },
        None => McpServerStatusDto {
            running: false,
            url: String::new(),
            port: 0,
            token: String::new(),
            read_only: false,
            project_dir: String::new(),
            tool_count: 0,
        },
    }
}

/// 启动 MCP HTTP 服务。
///
/// 幂等：项目与参数一致时直接返回现状；项目或参数变化时自动重启
/// （切换项目后由前端重新调用，工具注册表随之指向新书）。
#[tauri::command]
pub fn mcp_server_start(root: String, port: u16, read_only: bool) -> R<McpServerStatusDto> {
    let root_path = std::path::PathBuf::from(&root);
    let mut slot = mcp_slot().lock().unwrap();
    if let Some(h) = slot.as_ref() {
        if h.project_dir() == Some(root_path.as_path())
            && h.port() == port
            && h.read_only() == read_only
        {
            return Ok(mcp_status_from(slot.as_ref()));
        }
        if let Some(old) = slot.take() {
            old.stop();
        }
    }
    let handle = story_mcp::start_server_http(
        story_mcp::McpServerOptions {
            project_dir: Some(root_path),
            workspace: None,
            read_only,
        },
        story_mcp::HttpServerOptions {
            port,
            ..Default::default()
        },
    )
    .map_err(e)?;
    let dto = mcp_status_from(Some(&handle));
    *slot = Some(handle);
    Ok(dto)
}

/// 停止 MCP HTTP 服务（未运行时为空操作）
#[tauri::command]
pub fn mcp_server_stop() -> R<()> {
    let mut slot = mcp_slot().lock().unwrap();
    if let Some(old) = slot.take() {
        old.stop();
    }
    Ok(())
}

/// 查询 MCP HTTP 服务状态
#[tauri::command]
pub fn mcp_server_status() -> R<McpServerStatusDto> {
    let slot = mcp_slot().lock().unwrap();
    Ok(mcp_status_from(slot.as_ref()))
}

// ============================================================================
// 文件监听（RFC-0019）— 磁盘 → 前端实时同步
// ============================================================================

/// 进程内至多一个项目监听实例（对偶 MCP_HTTP_SLOT）
static WATCH_SLOT: std::sync::OnceLock<std::sync::Mutex<Option<watch::WatcherHandle>>> =
    std::sync::OnceLock::new();

fn watch_slot() -> &'static std::sync::Mutex<Option<watch::WatcherHandle>> {
    WATCH_SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

/// 启动项目文件监听（RFC-0019 §6.3）。
///
/// 幂等：项目一致时直接返回现状；项目变化时先停旧再启新（切书由前端
/// 重调覆盖）。变更批次与状态迁移分别经 `project-fs-changed` /
/// `project-watch-state` 事件推送（watch.rs）。
#[tauri::command]
pub fn watch_start(app: tauri::AppHandle, root: String) -> R<watch::WatchStatusDto> {
    let root_path = std::path::PathBuf::from(&root);
    // 句柄持有规范化路径，比较口径对齐（项目锁注册表同款处理）
    let canonical = std::fs::canonicalize(&root_path).unwrap_or_else(|_| root_path.clone());
    let mut slot = watch_slot().lock().unwrap();
    if let Some(h) = slot.as_ref() {
        if h.root() == canonical.as_path() {
            return Ok(h.status_dto());
        }
        slot.as_mut().unwrap().stop();
        *slot = None;
    }
    let handle = watch::WatcherHandle::spawn(app, &root_path);
    let dto = handle.status_dto();
    *slot = Some(handle);
    Ok(dto)
}

/// 停止项目文件监听（未运行时为空操作）
#[tauri::command]
pub fn watch_stop() -> R<()> {
    let mut slot = watch_slot().lock().unwrap();
    if let Some(mut h) = slot.take() {
        h.stop();
    }
    Ok(())
}

/// 查询文件监听状态（§6.4：前端角标与手动重启依据）
#[tauri::command]
pub fn watch_status() -> R<watch::WatchStatusDto> {
    let slot = watch_slot().lock().unwrap();
    Ok(slot
        .as_ref()
        .map(|h| h.status_dto())
        .unwrap_or_else(watch::WatchStatusDto::idle))
}

// ============================================================================
// 应用生命周期
// ============================================================================

/// 重启应用（更新安装后由前端调用）。
///
/// macOS 上 Tauri 自带的重启是绕过 LaunchServices 直接 spawn 二进制，
/// 更新刚替换完 .app bundle 后经常起不来，且失败只写日志完全静默
/// （tauri-apps/tauri#11392、#13923）。这里改为 `open -n <bundle>` 走
/// LaunchServices 拉起新实例，图标 / 激活状态 / Finder 注册都正常；
/// 裸二进制（tauri dev）与其他平台回退到 Tauri 默认重启。
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    if let Some(bundle) = app_bundle_path() {
        let _ = std::process::Command::new("open")
            .args(["-n", "-a"])
            .arg(&bundle)
            .status();
        app.exit(0);
        return;
    }
    app.restart();
}

/// 从当前可执行文件上溯定位 .app bundle 根；裸二进制返回 None（仅 macOS）
#[cfg(target_os = "macos")]
fn app_bundle_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(std::path::Path::to_path_buf)
}

// ============================================================================
// 内部辅助
// ============================================================================

fn refresh_chapter(root: &str, chapter_id: &str) -> R<ChapterDto> {
    let chapters = load_chapter_dtos(std::path::Path::new(root))?;
    chapters
        .into_iter()
        .find(|c| c.id == chapter_id)
        .ok_or_else(|| format!("章节 '{chapter_id}' 不存在"))
}

/// 导出 DTO（story_exporter 类型的 camelCase 镜像）
pub mod story_exporter_types {
    use serde::Serialize;

    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ExportOutputDto {
        pub content: String,
        pub filename: String,
    }

    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ChapterFileDto {
        pub filename: String,
        pub content: String,
    }
}

#[cfg(test)]
mod fragment_save {
    use super::*;

    fn project() -> (tempfile::TempDir, String, String, String) {
        let dir = tempfile::tempdir().unwrap();
        story_project_format::init_project(dir.path(), "写入测试").unwrap();
        let p = ProjectPaths::new(dir.path());
        let chapter = mutations::create_chapter(&p, "第一章").unwrap();
        let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
        let id = mutations::create_fragment(&p, &scene, "A").unwrap();
        let root = dir.path().display().to_string();
        (dir, root, scene, id)
    }

    #[test]
    fn autosave_before_watch_must_keep_external_edit() {
        let (_dir, root, scene, id) = project();
        let loaded = get_scene(root.clone(), scene.clone()).unwrap();
        assert_eq!(loaded.fragments[0].text, "A\n");
        let draft = "B";
        mutations::write_fragment_text(&paths(&root), &id, "C").unwrap();

        // 在 watcher 送达前触发自动保存。
        let reply = write_fragment(
            root.clone(),
            id,
            draft.into(),
            loaded.fragments[0].text.clone(),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(reply).unwrap(),
            serde_json::json!({"status":"conflict","disk":"C\n"})
        );
        let after = get_scene(root, scene).unwrap();
        assert_eq!(after.fragments[0].text, "C\n");
    }

    #[test]
    fn only_missing_files_are_deletions() {
        let (_dir, root, scene, id) = project();
        let path = paths(&root).file_for_id(&id).unwrap();
        let save = || write_fragment(root.clone(), id.clone(), "B".into(), "A\n".into());
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            save().unwrap(),
            mutations::FragmentWrite::Conflict { disk: None }
        ));
        assert!(!path.exists());
        assert!(get_scene(root.clone(), scene.clone())
            .unwrap()
            .fragments
            .is_empty());

        std::fs::write(&path, "损坏").unwrap();
        assert!(save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "损坏");
        let read = get_scene(root, scene).unwrap();
        assert_eq!(
            serde_json::to_value(read).unwrap()["unreadableFragments"],
            serde_json::json!([id])
        );
    }

    // ── 冲突解决 ──────────────────────────────────────────

    fn external_write(root: &str, id: &str, body: &str) {
        std::fs::write(
            paths(root).file_for_id(id).unwrap(),
            format!("---\nid: {id}\n---\n\n{body}"),
        )
        .unwrap();
    }

    fn bodies(paths: &ProjectPaths, id: &str) -> Vec<String> {
        let mut out: Vec<String> = lib::history::list_versions(paths, id)
            .unwrap()
            .into_iter()
            .map(|v| {
                let c = lib::history::read_version(paths, id, v.timestamp).unwrap();
                story_project_format::FragmentFile::parse(&c).unwrap().text
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn keep_local_snapshots_both_sides_then_writes_once() {
        let (_dir, root, scene, id) = project();
        let p = paths(&root);
        external_write(&root, &id, "C\n");
        let reply = resolve_fragment_conflict(
            root.clone(),
            id.clone(),
            Some(scene.clone()),
            "keep_local".into(),
            "B".into(),
            Some("C\n".into()),
            None,
        )
        .unwrap();
        assert_eq!(serde_json::to_value(&reply).unwrap()["status"], "resolved");
        let after = get_scene(root.clone(), scene).unwrap();
        assert_eq!(after.fragments[0].text, "B\n");
        // 本地与磁盘两稿都可恢复，同毫秒也不互相覆盖
        assert_eq!(bodies(&p, &id), vec!["B\n", "C\n"]);
        // 只记一次账：建段 1 字，C→B 净减不新增
        assert_eq!(lib::stats::summary(p.root(), 7).today.manual, 1);
    }

    #[test]
    fn take_disk_writes_nothing_and_records_no_words() {
        let (_dir, root, scene, id) = project();
        let p = paths(&root);
        external_write(&root, &id, "外部\n");
        let before = std::fs::read_to_string(p.file_for_id(&id).unwrap()).unwrap();
        let reply = resolve_fragment_conflict(
            root.clone(),
            id.clone(),
            Some(scene),
            "take_disk".into(),
            String::new(),
            Some("外部\n".into()),
            None,
        )
        .unwrap();
        let mutations::FragmentResolve::Resolved { body } = reply else {
            panic!()
        };
        assert_eq!(body.as_deref(), Some("外部\n"));
        assert_eq!(
            std::fs::read_to_string(p.file_for_id(&id).unwrap()).unwrap(),
            before
        );
        assert_eq!(bodies(&p, &id), vec!["", "外部\n"], "本地稿留底");
        assert_eq!(
            lib::stats::summary(p.root(), 7).today.manual,
            1,
            "只有建段时的记账"
        );
    }

    #[test]
    fn second_external_change_returns_conflict_without_writing() {
        let (_dir, root, _scene, id) = project();
        let p = paths(&root);
        external_write(&root, &id, "D\n");
        let reply = resolve_fragment_conflict(
            root.clone(),
            id.clone(),
            None,
            "merge".into(),
            "合并".into(),
            Some("C\n".into()),
            None,
        )
        .unwrap();
        assert!(
            matches!(reply, mutations::FragmentResolve::Conflict { disk } if disk == Some("D\n".into()))
        );
        assert_eq!(
            story_project_format::FragmentFile::parse(
                &std::fs::read_to_string(p.file_for_id(&id).unwrap()).unwrap()
            )
            .unwrap()
            .text,
            "D\n"
        );
        assert!(
            lib::history::list_versions(&p, &id).unwrap().is_empty(),
            "未决策不留底"
        );
    }

    #[test]
    fn deleted_outside_can_be_kept_or_accepted() {
        let (_dir, root, scene, id) = project();
        let p = paths(&root);
        let frag = p.file_for_id(&id).unwrap();
        std::fs::remove_file(&frag).unwrap();
        let reply = resolve_fragment_conflict(
            root.clone(),
            id.clone(),
            Some(scene.clone()),
            "keep_local".into(),
            "我的稿".into(),
            None,
            None,
        )
        .unwrap();
        let mutations::FragmentResolve::Resolved { body: Some(body) } = reply else {
            panic!()
        };
        assert_eq!(body, "我的稿\n");
        assert_eq!(
            get_scene(root.clone(), scene.clone()).unwrap().fragments[0].text,
            "我的稿\n"
        );

        // 再次被删，接受删除：不重建孤儿，本地稿在历史里
        std::fs::remove_file(&frag).unwrap();
        let reply = resolve_fragment_conflict(
            root.clone(),
            id.clone(),
            None,
            "take_disk".into(),
            String::new(),
            None,
            None,
        )
        .unwrap();
        assert!(matches!(
            reply,
            mutations::FragmentResolve::Resolved { body: None }
        ));
        assert!(!frag.exists());
        assert!(get_scene(root.clone(), scene).unwrap().fragments.is_empty());
        assert!(bodies(&p, &id).contains(&"我的稿\n".to_string()));
    }

    #[test]
    fn snapshot_failure_keeps_everything() {
        let (_dir, root, scene, id) = project();
        let p = paths(&root);
        external_write(&root, &id, "C\n");
        // 历史目录被同名文件占住 → 快照失败
        std::fs::create_dir_all(p.root().join(".novelstudio")).unwrap();
        std::fs::write(p.root().join(".novelstudio").join("history"), "x").unwrap();
        let reply = resolve_fragment_conflict(
            root.clone(),
            id.clone(),
            Some(scene.clone()),
            "keep_local".into(),
            "B".into(),
            Some("C\n".into()),
            None,
        );
        assert!(reply.is_err());
        let after = get_scene(root, scene).unwrap();
        assert_eq!(after.fragments[0].text, "C\n", "磁盘原样");
    }

    #[test]
    fn checked_save_keeps_new_metadata_and_returns_next_base() {
        let (_dir, root, scene, id) = project();
        let p = paths(&root);
        let path = p.file_for_id(&id).unwrap();
        let base = get_scene(root.clone(), scene.clone())
            .unwrap()
            .fragments
            .remove(0)
            .text;
        let header = format!("---\nid: {id}\n# 保留 --- 批注\nanchors:\n  - entity: c_0001\n    role: appears\n---\n\n");
        std::fs::write(&path, format!("{header}A\n")).unwrap();
        let reply = write_fragment(root.clone(), id.clone(), "夜雨".repeat(150), base).unwrap();
        let mutations::FragmentWrite::Saved { text } = reply else {
            panic!()
        };
        assert!(text.ends_with("夜雨\n"));
        assert_eq!(lib::stats::summary(p.root(), 7).today.manual, 300);
        write_fragment(root.clone(), id.clone(), "灯".into(), text).unwrap();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            format!("{header}灯\n")
        );
        // 首次覆盖 A 和随后超过 200 字的变化各留一版。
        assert_eq!(lib::history::list_versions(&p, &id).unwrap().len(), 2);
        assert_eq!(
            get_scene(root, scene).unwrap().fragments[0].anchors[0].role,
            "appears"
        );
    }
}

// ── 伏笔追踪看板（只读命令） ──────────────────────────────

#[cfg(test)]
mod thread_board {
    use super::*;

    fn project() -> (tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        story_project_format::init_project(dir.path(), "看板测试").unwrap();
        let p = ProjectPaths::new(dir.path());
        let chapter = mutations::create_chapter(&p, "第一章").unwrap();
        let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
        let root = dir.path().display().to_string();
        (dir, root, scene)
    }

    #[test]
    fn reference_follows_scene_then_chapter_and_threads_carry_anchors() {
        let (_dir, root, scene) = project();
        let p = paths(&root);

        // 没有线索、以场景为参照：参照落在场景所在章（阅读序第 1 章），线索表为空
        let ov = tauri::async_runtime::block_on(thread_board_overview(
            root.clone(),
            Some(scene.clone()),
            None,
        ))
        .unwrap();
        assert_eq!(
            ov.reference.source,
            lib::thread_activity::BoardReferenceSource::Scene
        );
        assert_eq!(ov.reference.scene_id.as_deref(), Some(scene.as_str()));
        assert_eq!(ov.reference.chapter_no, Some(1));
        assert_eq!(ov.reference.total_chapters, 1);
        assert!(ov.threads.is_empty());
        assert!(ov.warnings.is_empty());

        // 两条线索：一条埋设在当前场景，一条只构想；推进第一条到「揭示」
        let t1 =
            mutations::create_thread(&p, "血书", "", "main", Some(&scene), None, None).unwrap();
        let _t2 = mutations::create_thread(&p, "旧约", "", "minor", None, None, None).unwrap();
        mutations::advance_thread(&p, &t1, "revealed", Some(&scene)).unwrap();

        let ov = tauri::async_runtime::block_on(thread_board_overview(
            root.clone(),
            Some(scene.clone()),
            None,
        ))
        .unwrap();
        assert_eq!(ov.threads.len(), 2);
        // 待关注的排前面：已揭示 / 已埋设在前，构想在后
        assert_eq!(ov.threads[0].id, t1);
        assert_eq!(ov.threads[0].status, "revealed");
        assert!(ov.threads[0].anchors.iter().all(|a| a.located));
        assert_eq!(ov.threads[0].latest.as_ref().unwrap().chapter_no, 1);
        assert_eq!(ov.threads[1].status, "planned");
        assert!(ov.threads[1].latest.is_none());
        assert_eq!(ov.thresholds.main, 10);

        // 手动选章：以章为参照（source = chapter，scene_id 为空）
        let chapter_id = ov.chapters[0].id.clone();
        let ov = tauri::async_runtime::block_on(thread_board_overview(
            root.clone(),
            None,
            Some(chapter_id.clone()),
        ))
        .unwrap();
        assert_eq!(
            ov.reference.source,
            lib::thread_activity::BoardReferenceSource::Chapter
        );
        assert_eq!(ov.reference.scene_id, None);
        assert_eq!(
            ov.reference.chapter_id.as_deref(),
            Some(chapter_id.as_str())
        );

        // 两者都无效 = 没有参照
        let ov = tauri::async_runtime::block_on(thread_board_overview(
            root.clone(),
            Some("sc_missing".into()),
            Some("ch_missing".into()),
        ))
        .unwrap();
        assert_eq!(
            ov.reference.source,
            lib::thread_activity::BoardReferenceSource::None
        );
        assert_eq!(ov.reference.chapter_no, None);
    }
}

// ── HTML 导出命令 ──────────────────────────────────────────

#[cfg(test)]
mod export_html {
    use super::*;

    fn project() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        story_project_format::init_project(dir.path(), "导出测试").unwrap();
        let p = ProjectPaths::new(dir.path());
        let chapter = mutations::create_chapter(&p, "第一章 风起").unwrap();
        let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
        mutations::create_fragment(&p, &scene, "林风推开门，雨水顺着屋檐滴落。").unwrap();
        let root = dir.path().display().to_string();
        (dir, root)
    }

    /// 正常导出：DTO 形状（content + filename = manuscript.html）
    #[test]
    fn export_html_returns_dto_with_html_filename() {
        let (_dir, root) = project();
        let dto = export_html(root, false, false, false).unwrap();
        assert_eq!(dto.filename, "manuscript.html");
        assert!(dto.content.starts_with("<!DOCTYPE html>"));
        assert!(dto.content.contains("导出测试"), "应含书名");
        assert!(dto.content.contains("第一章 风起"), "应含章节标题");
        assert!(dto.content.contains("林风推开门"), "应含正文");
    }

    /// 项目不存在 → Err(String)
    #[test]
    fn export_html_missing_project_is_err_string() {
        let err = export_html(
            "/nonexistent/html-bridge-project".into(),
            false,
            false,
            false,
        )
        .unwrap_err();
        assert!(!err.is_empty());
    }
}

// ── 全书审稿命令 ──────────────────────────────────────────

#[cfg(test)]
mod review {
    use super::*;

    fn project() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        story_project_format::init_project(dir.path(), "审稿测试").unwrap();
        let p = ProjectPaths::new(dir.path());
        let chapter = mutations::create_chapter(&p, "第一章 风起").unwrap();
        let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
        mutations::create_fragment(&p, &scene, "林风推开门，雨水顺着屋檐滴落。").unwrap();
        let root = dir.path().display().to_string();
        (dir, root)
    }

    /// 正常总览：一章一书 → 统计章数与章节清单各为 1
    #[test]
    fn review_overview_returns_stats_and_chapters() {
        let (_dir, root) = project();
        let ov = review_overview(root).unwrap();
        assert_eq!(ov.stats.chapter_count, 1);
        assert_eq!(ov.chapters.len(), 1);
    }

    /// 全书报告（issue_keys = None）：Markdown 文件名 + 非空内容
    #[test]
    fn review_report_full_book_returns_markdown() {
        let (_dir, root) = project();
        let dto = review_report(root, None).unwrap();
        assert!(dto.filename.ends_with(".md"));
        assert!(!dto.content.is_empty());
    }

    /// 项目不存在 → Err(String)
    #[test]
    fn review_overview_missing_project_is_err_string() {
        let err = review_overview("/nonexistent/review-bridge-project".into()).unwrap_err();
        assert!(!err.is_empty());
    }

    /// 项目不存在 → Err(String)
    #[test]
    fn review_report_missing_project_is_err_string() {
        let err = review_report("/nonexistent/review-bridge-report".into(), None).unwrap_err();
        assert!(!err.is_empty());
    }
}

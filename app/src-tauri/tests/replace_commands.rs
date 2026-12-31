//! 全书查找替换 — Tauri 命令层端到端测试（RFC-0020）。
//!
//! 走**真实命令函数**（`story_studio_app_lib::commands::replace_*`，经
//! `tauri::async_runtime::block_on` 驱动）：命令 → `spawn_blocking` 线程池 →
//! 读 / 写项目锁 → 真实预览引擎 → 真实批量事务落盘。全部用 `tempfile` +
//! `init_project` 造临时项目，绝不碰用户稿件。
//!
//! 唯一的例外是崩溃注入：故障钩子（`replace_batch::test_hooks`）是**线程
//! 局部**的，而命令把事务放到 tokio 阻塞线程池上跑，测试线程上的
//! `set_fault` 对它不可见。崩溃用例在 `std::thread::scope` 起的专用线程里
//! `set_fault` 后直接调库层 `story_studio_lib::replace_execute`——这正是
//! 命令闭包里做的那一步（写闸之外的执行入口），其返回值即「命令层拿到的
//! 回执」；随后的历史 / 详情 / 恢复断言仍走真实命令函数。
//!
//! 计划表是进程全局的（`MAX_PLANS = 8`）：并行测试会互相淘汰对方的计划，
//! 全部用例先取全局锁串行执行（也顺便给规模用例一个安静的计时环境）。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use story_project_format::init::init_project;
use story_project_format::{ChapterDef, ProjectPaths, SceneDef, StructureFile};
use story_studio_app_lib::commands;
use story_studio_lib as lib;
use story_studio_lib::mutations;
use story_studio_lib::replace_batch::test_hooks;
use story_studio_lib::replace_batch::{FragmentBatchStatus, FragmentConflict};
use story_studio_lib::{
    BatchKind, BatchState, BatchSummary, ExecuteOutcome, MatchOptions, RecoverAction,
    RecoverOutcome, ReplaceScope, Selection, UndoOutcome,
};

// ============================================================================
// 驱动与串行
// ============================================================================

/// 驱动一个 async 命令到完成（tauri::async_runtime 首次使用时自建全局 runtime）
fn block<T>(f: impl Future<Output = T>) -> T {
    tauri::async_runtime::block_on(f)
}

/// 全部用例串行：进程内计划表只保留最近 8 份计划，并行测试互相淘汰会让
/// 别人的 execute 撞上「预览已失效」；锁毒化不做级联（取内层守卫继续）
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

// ============================================================================
// 夹具
// ============================================================================

/// 普通文本条件（不区分大小写）
fn opts(query: &str, replacement: &str) -> MatchOptions {
    MatchOptions {
        query: query.into(),
        replacement: replacement.into(),
        case_sensitive: false,
        regex: false,
    }
}

fn setup(name: &str) -> (tempfile::TempDir, ProjectPaths, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), name).unwrap();
    let paths = ProjectPaths::new(tmp.path());
    let root = tmp.path().to_path_buf();
    (tmp, paths, root)
}

/// 一章一场的项目：`bodies` 逐个建片段（阅读序），返回片段 ID 列表
fn make_fragments(paths: &ProjectPaths, bodies: &[&str]) -> Vec<String> {
    let ch = mutations::create_chapter(paths, "第一章").unwrap();
    let sc = mutations::create_scene(paths, &ch, "渡口", None).unwrap();
    bodies
        .iter()
        .map(|b| mutations::create_fragment(paths, &sc, b).unwrap())
        .collect()
}

fn read_frag(paths: &ProjectPaths, id: &str) -> String {
    std::fs::read_to_string(paths.file_for_id(id).unwrap()).unwrap()
}

fn write_frag(paths: &ProjectPaths, id: &str, content: &str) {
    std::fs::write(paths.file_for_id(id).unwrap(), content).unwrap();
}

/// 片段文件的「内容 + mtime」快照：预览不落盘的断言用
fn frag_state(paths: &ProjectPaths, ids: &[String]) -> Vec<(String, String, SystemTime)> {
    ids.iter()
        .map(|id| {
            let path = paths.file_for_id(id).unwrap();
            let content = std::fs::read_to_string(&path).unwrap();
            let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
            (id.clone(), content, mtime)
        })
        .collect()
}

fn journal_log(root: &Path) -> String {
    std::fs::read_to_string(root.join(".novelstudio/logs/write-journal.log")).unwrap()
}

/// 执行并拆出 Applied 回执
fn expect_applied(outcome: ExecuteOutcome) -> (BatchSummary, Vec<String>) {
    match outcome {
        ExecuteOutcome::Applied {
            batch,
            changed_fragment_ids,
        } => (batch, changed_fragment_ids),
        other => panic!("期望 Applied，实际：{other:?}"),
    }
}

/// 拆出 Stale 的片段清单
fn expect_stale(outcome: ExecuteOutcome) -> Vec<String> {
    match outcome {
        ExecuteOutcome::Stale {
            changed_fragment_ids,
        } => changed_fragment_ids,
        other => panic!("期望 Stale，实际：{other:?}"),
    }
}

/// 拆出 Failed（必须附带批次状态）：(批次, 说明, 本次净改动)
fn expect_failed(outcome: ExecuteOutcome) -> (BatchSummary, String, Vec<String>) {
    match outcome {
        ExecuteOutcome::Failed {
            batch: Some(summary),
            message,
            changed_fragment_ids,
        } => (summary, message, changed_fragment_ids),
        other => panic!("期望 Failed（附批次状态），实际：{other:?}"),
    }
}

/// 拆出撤销成功回执
fn expect_undone(outcome: UndoOutcome) -> (BatchSummary, String, Vec<String>) {
    match outcome {
        UndoOutcome::Undone {
            batch,
            undo_batch_id,
            changed_fragment_ids,
        } => (batch, undo_batch_id, changed_fragment_ids),
        other => panic!("期望 Undone，实际：{other:?}"),
    }
}

/// 拆出撤销冲突回执
fn expect_conflict(outcome: UndoOutcome) -> (Vec<FragmentConflict>, String) {
    match outcome {
        UndoOutcome::Conflict {
            conflicts, message, ..
        } => (conflicts, message),
        other => panic!("期望 Conflict，实际：{other:?}"),
    }
}

/// 拆出恢复成功回执
fn expect_recovered(outcome: RecoverOutcome) -> (BatchSummary, Vec<String>) {
    match outcome {
        RecoverOutcome::Recovered {
            batch,
            changed_fragment_ids,
        } => (batch, changed_fragment_ids),
        other => panic!("期望 Recovered，实际：{other:?}"),
    }
}

// ============================================================================
// 1. 预览 → 执行 → 撤销完整链路（3 片段 6 命中，含 anchors frontmatter）
// ============================================================================

/// 完整链路的共享现场：f1 一处命中、f2 三处、f3 两处（frontmatter 带
/// anchors）；替换「林风 → 阿远行远」每处净增 2 个汉字（stats 记账断言用）
struct ChainFixture {
    _dir: tempfile::TempDir,
    paths: ProjectPaths,
    root: PathBuf,
    ids: Vec<String>,
    befores: Vec<String>,
    /// 第一次预览之前的片段状态（预览不落盘的比对基准）
    untouched: Vec<(String, String, SystemTime)>,
    plan: lib::ReplacePlan,
    stats_baseline: u32,
}

fn chain_project() -> ChainFixture {
    let (dir, paths, root) = setup("替换链路测试");
    let ids = make_fragments(
        &paths,
        &[
            "林风推开柴门，雨声漫过屋脊。",                               // 1 处
            "林风不曾回头。灯下，林风把信折了三折。信上没有林风的名字。", // 3 处
            "渡口的林风没有说话。他说，林风还会回来。",                   // 2 处
        ],
    );
    // 第 3 个片段补上 anchors frontmatter（直写文件，不走 AI 记账入口，
    // 保持「AI 字数为 0」断言的干净）
    let anchored = format!(
        "---\nid: {}\nanchors:\n  - entity: c_0001\n    role: appears\n---\n\n渡口的林风没有说话。他说，林风还会回来。\n",
        ids[2]
    );
    write_frag(&paths, &ids[2], &anchored);

    let befores: Vec<String> = ids.iter().map(|id| read_frag(&paths, id)).collect();
    let untouched = frag_state(&paths, &ids);
    let plan = block(commands::replace_preview(
        root.display().to_string(),
        opts("林风", "阿远行远"),
        ReplaceScope::All,
    ))
    .expect("预览失败");
    let stats_baseline = commands::stats_summary(root.display().to_string())
        .unwrap()
        .today
        .manual;

    ChainFixture {
        _dir: dir,
        paths,
        root,
        ids,
        befores,
        untouched,
        plan,
        stats_baseline,
    }
}

#[test]
fn preview_execute_undo_full_chain() {
    let _serial = lock();
    let fx = chain_project();

    // —— 预览：6 处命中、3 个片段全可写，且一个字节都没落盘 ——
    assert_eq!(fx.plan.summary.total_matches, 6);
    assert_eq!(fx.plan.summary.matched_fragments, 3);
    assert_eq!(fx.plan.summary.changed_fragments, 3);
    assert_eq!(fx.plan.summary.unchanged_fragments, 0);
    assert_eq!(fx.plan.summary.unreadable_fragments, 0);
    let plan2 = block(commands::replace_preview(
        fx.root.display().to_string(),
        opts("林风", "阿远行远"),
        ReplaceScope::All,
    ))
    .unwrap();
    assert_eq!(
        frag_state(&fx.paths, &fx.ids),
        fx.untouched,
        "预览不得写盘（内容 / mtime 逐片段不变）"
    );
    assert_eq!(plan2.summary.total_matches, 6);

    // —— 执行：盘面逐处已改，frontmatter 字节级不变 ——
    let plan_id = fx.plan.plan_id.clone();
    let outcome = block(commands::replace_execute(
        fx.root.display().to_string(),
        plan_id,
        None,
    ))
    .expect("执行失败");
    let (batch, changed) = expect_applied(outcome);
    assert_eq!(changed, fx.ids, "changedFragmentIds 按阅读序列出全部片段");
    assert_eq!(batch.total_matches, 6);
    assert_eq!(batch.total_fragments, 3);
    assert_eq!(batch.written_fragments, 3);
    assert_eq!(batch.chapters, 1);
    for (i, id) in fx.ids.iter().enumerate() {
        let after = read_frag(&fx.paths, id);
        assert_eq!(
            after,
            fx.befores[i].replace("林风", "阿远行远"),
            "片段 {id} 盘面不符"
        );
        let (fm_before, _) = fx.befores[i].split_once("\n---").unwrap();
        let (fm_after, _) = after.split_once("\n---").unwrap();
        assert_eq!(
            fm_before, fm_after,
            "片段 {id} 的 frontmatter 必须字节级不变（含 anchors）"
        );
    }

    // —— 副作用：版本历史快照、取证日志、码字统计 ——
    for id in &fx.ids {
        let dir = fx.root.join(".novelstudio/history").join(id);
        assert!(dir.is_dir(), "片段 {id} 应有版本历史目录");
        assert!(
            std::fs::read_dir(&dir).unwrap().count() >= 1,
            "片段 {id} 应留有替换前快照"
        );
    }
    let log = journal_log(&fx.root);
    assert_eq!(
        log.lines()
            .filter(|l| l.contains("\treplace_write\t"))
            .count(),
        3,
        "取证日志应恰好 3 条 replace_write 记录"
    );
    let stats = commands::stats_summary(fx.root.display().to_string()).unwrap();
    assert_eq!(
        stats.today.manual,
        fx.stats_baseline + 12,
        "手写当日字数按净增记账：6 处命中 × 每处净增 2 字"
    );
    assert_eq!(stats.today.ai, 0, "替换记账来源是手写，AI 字数必须为 0");

    // —— 历史 / 详情 ——
    let batches = block(commands::replace_batches(fx.root.display().to_string())).unwrap();
    let listed = batches
        .iter()
        .find(|b| b.id == batch.id)
        .expect("历史里应有该批次");
    assert_eq!(listed.kind, BatchKind::Replace);
    assert_eq!(listed.state, BatchState::Applied);
    assert_eq!(listed.total_matches, 6);
    assert_eq!(listed.written_fragments, 3);

    let detail = block(commands::replace_batch_detail(
        fx.root.display().to_string(),
        batch.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.summary.id, batch.id);
    let counts = [1usize, 3, 2];
    for (i, f) in detail.fragments.iter().enumerate() {
        assert_eq!(f.fragment_id, fx.ids[i]);
        assert_eq!(f.match_count, counts[i], "片段 {} 命中数", f.fragment_id);
        assert_eq!(f.status, FragmentBatchStatus::Written);
    }

    // —— 撤销：盘面全部恢复，原批次 Undone，撤销批次 Applied ——
    let undone = block(commands::replace_undo(
        fx.root.display().to_string(),
        batch.id.clone(),
    ))
    .expect("撤销失败");
    let (undo_batch, undo_batch_id, undo_changed) = expect_undone(undone);
    assert_eq!(undo_batch.kind, BatchKind::Undo);
    assert_eq!(undo_batch.state, BatchState::Applied);
    assert_eq!(undo_batch.undoes.as_deref(), Some(batch.id.as_str()));
    assert_eq!(undo_changed, fx.ids);
    for (i, id) in fx.ids.iter().enumerate() {
        assert_eq!(
            read_frag(&fx.paths, id),
            fx.befores[i],
            "片段 {id} 撤销后应回到替换前"
        );
    }

    let batches = block(commands::replace_batches(fx.root.display().to_string())).unwrap();
    let original = batches.iter().find(|b| b.id == batch.id).unwrap();
    assert_eq!(original.state, BatchState::Undone);
    assert_eq!(original.undone_by.as_deref(), Some(undo_batch_id.as_str()));
    let undo_listed = batches.iter().find(|b| b.id == undo_batch_id).unwrap();
    assert_eq!(undo_listed.kind, BatchKind::Undo);
    assert_eq!(undo_listed.state, BatchState::Applied);
}

// ============================================================================
// 2. 部分选择：Some([id]) 只改选中命中；None 全部
// ============================================================================

#[test]
fn partial_selection_replaces_only_selected_matches() {
    let _serial = lock();
    let (_dir, paths, root) = setup("部分选择测试");
    let ids = make_fragments(&paths, &["甲旧名乙旧名。", "旧名在别处。"]); // 2 处、1 处
    let before = [read_frag(&paths, &ids[0]), read_frag(&paths, &ids[1])];
    let root_str = root.display().to_string();

    let plan = block(commands::replace_preview(
        root_str.clone(),
        opts("旧名", "新名"),
        ReplaceScope::All,
    ))
    .unwrap();
    assert_eq!(plan.summary.total_matches, 3);

    // 只选 f1 的第一处
    let outcome = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id.clone(),
        Some(vec![format!("{}#0", ids[0])]),
    ))
    .unwrap();
    let (batch, changed) = expect_applied(outcome);
    assert_eq!(changed, vec![ids[0].clone()]);
    assert_eq!(batch.total_matches, 1);
    assert_eq!(batch.total_fragments, 1);
    assert_eq!(
        read_frag(&paths, &ids[0]),
        before[0].replacen("旧名", "新名", 1),
        "只改第一处命中"
    );
    assert_eq!(read_frag(&paths, &ids[1]), before[1], "未选片段分毫不动");

    let detail = block(commands::replace_batch_detail(root_str.clone(), batch.id)).unwrap();
    assert_eq!(detail.fragments[0].match_count, 1);

    // None = 全部：剩余命中（f1 第二处 + f2）在新一次预览后整体执行
    let plan2 = block(commands::replace_preview(
        root_str.clone(),
        opts("旧名", "新名"),
        ReplaceScope::All,
    ))
    .unwrap();
    assert_eq!(plan2.summary.total_matches, 2);
    let outcome = block(commands::replace_execute(
        root_str.clone(),
        plan2.plan_id,
        None,
    ))
    .unwrap();
    let (_, changed) = expect_applied(outcome);
    assert_eq!(changed, ids);
    assert_eq!(
        read_frag(&paths, &ids[0]),
        before[0].replace("旧名", "新名")
    );
    assert_eq!(
        read_frag(&paths, &ids[1]),
        before[1].replace("旧名", "新名")
    );
}

// ============================================================================
// 3. 过期：选中的片段变了 → Stale 一处不写；未选中的片段变了 → 照常执行
// ============================================================================

#[test]
fn selected_fragment_changed_is_stale_and_writes_nothing() {
    let _serial = lock();
    let (_dir, paths, root) = setup("过期测试");
    let ids = make_fragments(&paths, &["林中旧约。", "旧约另记。"]);
    let before = [read_frag(&paths, &ids[0]), read_frag(&paths, &ids[1])];
    let root_str = root.display().to_string();

    let plan = block(commands::replace_preview(
        root_str.clone(),
        opts("旧约", "新约"),
        ReplaceScope::All,
    ))
    .unwrap();
    // 预览后外部改掉「被选中」的片段
    let tampered = format!("{}（外部改动）", before[0].trim_end());
    write_frag(&paths, &ids[0], &tampered);
    let outcome = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id,
        None,
    ))
    .unwrap();
    let stale_ids = expect_stale(outcome);
    assert_eq!(stale_ids, vec![ids[0].clone()], "列出的正是被改的片段");
    assert_eq!(read_frag(&paths, &ids[0]), tampered, "过期后一处不写");
    assert_eq!(read_frag(&paths, &ids[1]), before[1], "其余片段同样不动");

    let batches_dir = root.join(".novelstudio/replace/batches");
    let batch_count = std::fs::read_dir(&batches_dir)
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(batch_count, 0, "Stale 不得产生批次记录");
}

#[test]
fn unselected_fragment_changed_still_executes() {
    let _serial = lock();
    let (_dir, paths, root) = setup("未选片段过期测试");
    let ids = make_fragments(&paths, &["林中旧约。", "旧约另记。"]);
    let before = [read_frag(&paths, &ids[0]), read_frag(&paths, &ids[1])];
    let root_str = root.display().to_string();

    let plan = block(commands::replace_preview(
        root_str.clone(),
        opts("旧约", "新约"),
        ReplaceScope::All,
    ))
    .unwrap();
    // 选区只含 f1#0：外部改掉选区外的 f2 不构成过期
    let tampered = format!("{}（外部改动）", before[1].trim_end());
    write_frag(&paths, &ids[1], &tampered);
    let outcome = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id,
        Some(vec![format!("{}#0", ids[0])]),
    ))
    .unwrap();
    let (batch, changed) = expect_applied(outcome);
    assert_eq!(changed, vec![ids[0].clone()]);
    assert_eq!(batch.total_fragments, 1);
    assert_eq!(
        read_frag(&paths, &ids[0]),
        before[0].replace("旧约", "新约"),
        "选中片段照常写入"
    );
    assert_eq!(
        read_frag(&paths, &ids[1]),
        tampered,
        "外部改动不得被批次覆盖"
    );
}

// ============================================================================
// 4. 入口校验：空选择 / 未知匹配项 / 计划失效 / 无效恢复方式
// ============================================================================

#[test]
fn entry_validations_are_reported_as_errors() {
    let _serial = lock();
    let (_dir, paths, root) = setup("校验测试");
    let ids = make_fragments(&paths, &["旧约一。"]);
    let root_str = root.display().to_string();

    let plan = block(commands::replace_preview(
        root_str.clone(),
        opts("旧约", "新约"),
        ReplaceScope::All,
    ))
    .unwrap();

    // 空选择
    let err = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id.clone(),
        Some(vec![]),
    ))
    .unwrap_err();
    assert!(
        err.contains("没有选中任何匹配项"),
        "空选择报错，实际：{err}"
    );

    // 未知匹配项 ID
    let err = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id.clone(),
        Some(vec![format!("{}#0", ids[0]), "f_0042#0".into()]),
    ))
    .unwrap_err();
    assert!(err.contains("未知匹配项"), "未知 ID 报错，实际：{err}");

    // 不存在的计划
    let err = block(commands::replace_execute(
        root_str.clone(),
        "p-0-0".into(),
        None,
    ))
    .unwrap_err();
    assert!(err.contains("预览已失效"), "计划失效报错，实际：{err}");

    // 无效恢复方式（命令层先校验 action 再进写闸；无需真实批次）
    let err = block(commands::replace_recover(
        root_str,
        "b-1-1".into(),
        "undo".into(),
    ))
    .unwrap_err();
    assert!(
        err.contains("无效的恢复方式"),
        "非法 action 报错，实际：{err}"
    );
}

// ============================================================================
// 5. 撤销冲突：一个片段被改 → Conflict，所有片段一处不动
// ============================================================================

#[test]
fn undo_conflict_touches_nothing() {
    let _serial = lock();
    let (_dir, paths, root) = setup("撤销冲突测试");
    let ids = make_fragments(&paths, &["旧名一。", "旧名二。"]);
    let root_str = root.display().to_string();

    let plan = block(commands::replace_preview(
        root_str.clone(),
        opts("旧名", "新名"),
        ReplaceScope::All,
    ))
    .unwrap();
    let outcome = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id,
        None,
    ))
    .unwrap();
    let (batch, _) = expect_applied(outcome);
    let afters: Vec<String> = ids.iter().map(|id| read_frag(&paths, id)).collect();

    // 撤销前外部改掉 f2
    let tampered = "旧名二被人改过。";
    write_frag(&paths, &ids[1], tampered);

    let undone = block(commands::replace_undo(root_str.clone(), batch.id)).unwrap();
    let (conflicts, message) = expect_conflict(undone);
    assert!(
        conflicts.iter().any(|c| c.fragment_id == ids[1]),
        "冲突片段应列出 f2，实际：{conflicts:?}"
    );
    assert!(message.contains("未做任何改动"));
    assert_eq!(
        read_frag(&paths, &ids[0]),
        afters[0],
        "冲突时全部片段一处不动（f1 保持替换后）"
    );
    assert_eq!(read_frag(&paths, &ids[1]), tampered, "f2 保持被改后的内容");
}

// ============================================================================
// 6. 连续两批：先撤旧的 → Conflict；按新到旧撤 → 盘面回到最初
// ============================================================================

#[test]
fn two_batches_undo_newest_first() {
    let _serial = lock();
    let (_dir, paths, root) = setup("两批撤销测试");
    let ids = make_fragments(&paths, &["旧名一。", "旧名二。"]);
    let originals: Vec<String> = ids.iter().map(|id| read_frag(&paths, id)).collect();
    let root_str = root.display().to_string();

    // 第一批：旧名 → 新名；第二批在同一盘面上再替换：新名 → 改名
    let plan1 = block(commands::replace_preview(
        root_str.clone(),
        opts("旧名", "新名"),
        ReplaceScope::All,
    ))
    .unwrap();
    let (batch1, _) = expect_applied(
        block(commands::replace_execute(
            root_str.clone(),
            plan1.plan_id,
            None,
        ))
        .unwrap(),
    );
    let plan2 = block(commands::replace_preview(
        root_str.clone(),
        opts("新名", "改名"),
        ReplaceScope::All,
    ))
    .unwrap();
    let (batch2, _) = expect_applied(
        block(commands::replace_execute(
            root_str.clone(),
            plan2.plan_id,
            None,
        ))
        .unwrap(),
    );
    let after_batch2: Vec<String> = ids.iter().map(|id| read_frag(&paths, id)).collect();
    for content in &after_batch2 {
        assert!(
            content.contains("改名"),
            "两批之后盘面应为「改名」：{content}"
        );
        assert!(!content.contains("新名") && !content.contains("旧名"));
    }

    // 先撤旧的第一批 → Conflict（盘面已是第二批的结果）
    let undone = block(commands::replace_undo(root_str.clone(), batch1.id.clone())).unwrap();
    let (conflicts, _) = expect_conflict(undone);
    assert_eq!(conflicts.len(), ids.len(), "两个片段都与第一批结果不一致");

    // 按新到旧撤：第二批 → 第一批 → 盘面回到最初
    let undone2 = block(commands::replace_undo(root_str.clone(), batch2.id.clone())).unwrap();
    expect_undone(undone2);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(
            read_frag(&paths, id),
            originals[i].replace("旧名", "新名"),
            "撤第二批后应回到第一批结果"
        );
    }
    let undone1 = block(commands::replace_undo(root_str, batch1.id)).unwrap();
    expect_undone(undone1);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(
            read_frag(&paths, id),
            originals[i],
            "全部撤完应回到最初盘面"
        );
    }
}

// ============================================================================
// 7. 崩溃恢复走命令层（故障注入线程局部 → 专用线程直调库层执行入口）
// ============================================================================

/// 3 片段现场 + 预览登记。故障钩子是线程局部的，崩溃执行要在专用线程里
/// 做（见模块文档），其余断言全部走真实命令函数
fn crash_project(
    name: &str,
) -> (
    tempfile::TempDir,
    ProjectPaths,
    PathBuf,
    Vec<String>,
    Vec<String>,
    String,
) {
    let (dir, paths, root) = setup(name);
    let ids = make_fragments(&paths, &["旧名一。", "旧名二。", "旧名三。"]);
    let befores: Vec<String> = ids.iter().map(|id| read_frag(&paths, id)).collect();
    let plan = block(commands::replace_preview(
        root.display().to_string(),
        opts("旧名", "新名"),
        ReplaceScope::All,
    ))
    .unwrap();
    (dir, paths, root, ids, befores, plan.plan_id)
}

/// 在同一线程里 set_fault 后执行（即命令闭包里写闸之后的那一步），
/// 返回命令层会拿到的回执
fn execute_with_fault(root: PathBuf, plan_id: String, fault: test_hooks::Fault) -> ExecuteOutcome {
    std::thread::scope(|s| {
        s.spawn(move || {
            test_hooks::set_fault(Some(fault));
            let outcome =
                lib::replace_execute(&root, &plan_id, &Selection::All).expect("库层执行失败");
            test_hooks::set_fault(None);
            outcome
        })
        .join()
        .unwrap()
    })
}

#[test]
fn crash_mid_batch_is_recoverable_via_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("崩溃续做测试");
    let root_str = root.display().to_string();
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();

    // 写完第 2 个片段后「崩溃」：不回滚、不更新 manifest
    let outcome = execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 2 },
    );
    let (summary, message, _) = expect_failed(outcome);
    assert_eq!(summary.state, BatchState::Applying);
    assert_eq!(
        summary.written_fragments, 1,
        "清单只记到第 1 个片段：第 2 个的清单更新随崩溃丢失"
    );
    assert!(message.contains("第 2 个片段"));

    // 盘面真相：第 1、2 个已写入，第 3 个未动
    assert_eq!(read_frag(&paths, &ids[0]), afters[0]);
    assert_eq!(read_frag(&paths, &ids[1]), afters[1]);
    assert_eq!(read_frag(&paths, &ids[2]), befores[2]);

    // 历史显示未完成：消息含「未完成」，进度按盘面重算（1、2 都已落盘 → 2）
    let batches = block(commands::replace_batches(root_str.clone())).unwrap();
    let crashed = batches
        .iter()
        .find(|b| b.id == summary.id)
        .expect("历史里应有未完成批次");
    assert_eq!(crashed.state, BatchState::Applying);
    assert!(crashed
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("未完成"));
    assert_eq!(
        crashed.written_fragments, 2,
        "list_batches 按盘面现状给出进度：第 2 个片段的内容已在盘上"
    );

    // 详情：逐片段状态按盘面给出
    let detail = block(commands::replace_batch_detail(
        root_str.clone(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Written);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Written);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);

    // 恢复 · 续做：把没写的第 3 个写完 → 全部 == 预期，批次 Applied
    let recovered = block(commands::replace_recover(
        root_str.clone(),
        summary.id.clone(),
        "complete".into(),
    ))
    .expect("续做失败");
    let (batch, changed_fragment_ids) = expect_recovered(recovered);
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(batch.written_fragments, 3);
    assert_eq!(
        changed_fragment_ids,
        vec![ids[2].clone()],
        "只有第 3 个片段需要补写"
    );
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(
            read_frag(&paths, id),
            afters[i],
            "续做后全部片段应为替换后内容"
        );
    }
}

#[test]
fn crash_mid_batch_can_rollback_via_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("崩溃回退测试");
    let root_str = root.display().to_string();
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();

    let outcome = execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    );
    let (summary, _, _) = expect_failed(outcome);
    assert_eq!(summary.state, BatchState::Applying);
    assert_eq!(read_frag(&paths, &ids[0]), afters[0], "第 1 个片段已写入");
    assert_eq!(read_frag(&paths, &ids[1]), befores[1], "其余未动");

    // 恢复 · 回退：把已写的恢复成替换前 → 全部 == 原文，批次 RolledBack
    let recovered = block(commands::replace_recover(
        root_str.clone(),
        summary.id.clone(),
        "rollback".into(),
    ))
    .expect("回退失败");
    let (batch, changed_fragment_ids) = expect_recovered(recovered);
    assert_eq!(batch.state, BatchState::RolledBack);
    assert_eq!(
        changed_fragment_ids,
        vec![ids[0].clone()],
        "只有第 1 个片段需要回退"
    );
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(
            read_frag(&paths, id),
            befores[i],
            "回退后全部片段应回到原文"
        );
    }
}

// ============================================================================
// 8. 规模：100 章 × 每章 10 片段 × 每片段 10 处命中（全书 1 万命中），
//    经命令层预览 / 执行 / 撤销各一次并记录耗时
// ============================================================================

const CHAPTERS: usize = 100;
const FRAGMENTS_PER_CHAPTER: usize = 10;
const HITS_PER_FRAGMENT: usize = 10;
const QUERY: &str = "青石巷";
const REPLACEMENT: &str = "梧桐巷";

/// 每片段正文：10 段各含 1 处命中，约 1200 汉字（同库层性能测试口径，
/// 全书约 120 万字）
fn scale_body() -> String {
    let filler = "巷子深处灯火明灭，雨雾把旧年的青瓦洇成一片淡墨。".repeat(4);
    let mut body = String::new();
    for i in 0..HITS_PER_FRAGMENT {
        body.push_str(&format!(
            "第{i}段，他撑着伞慢慢走过{QUERY}，雨点敲打着油纸伞面。"
        ));
        body.push_str(&filler);
    }
    body
}

#[test]
fn scale_preview_execute_undo_through_commands() {
    let _serial = lock();
    let (_dir, paths, root) = setup("规模压测");
    let root_str = root.display().to_string();

    // —— 搭建（直写 structure.toml 与片段文件；建库开销不计入被测耗时）——
    let mut structure = StructureFile::new("规模压测");
    let mut all_ids = Vec::new();
    for c in 1..=CHAPTERS {
        let ch_id = format!("ch_{c:03}");
        let sc_id = format!("sc_{c:03}_01");
        structure.book.chapters.push(ch_id.clone());
        let fragments: Vec<String> = ((c - 1) * FRAGMENTS_PER_CHAPTER + 1
            ..=c * FRAGMENTS_PER_CHAPTER)
            .map(|k| format!("f_{k:04}"))
            .collect();
        all_ids.extend(fragments.iter().cloned());
        structure.chapter.insert(
            ch_id.clone(),
            ChapterDef {
                title: format!("第{c}章"),
                symbol: None,
                scenes: vec![sc_id.clone()],
            },
        );
        structure.scene.insert(
            sc_id,
            SceneDef {
                title: Some(format!("第{c}章场景")),
                fragments,
                ..SceneDef::default()
            },
        );
    }
    std::fs::write(paths.structure_toml(), structure.to_toml_string().unwrap()).unwrap();
    std::fs::create_dir_all(paths.fragments_dir()).unwrap();
    let body = scale_body();
    for id in &all_ids {
        std::fs::write(
            paths.fragments_dir().join(format!("{id}.md")),
            format!("---\nid: {id}\n---\n\n{body}"),
        )
        .unwrap();
    }
    assert_eq!(all_ids.len(), CHAPTERS * FRAGMENTS_PER_CHAPTER);

    // —— 预览（预算 10s，debug）：记录耗时与 summary ——
    let t0 = Instant::now();
    let plan = block(commands::replace_preview(
        root_str.clone(),
        opts(QUERY, REPLACEMENT),
        ReplaceScope::All,
    ))
    .expect("规模预览失败");
    let preview_elapsed = t0.elapsed();
    eprintln!(
        "[scale] 预览：{preview_elapsed:?}（{} 片段 / {} 字 / {} 命中，预算 10s）",
        plan.summary.matched_fragments,
        CHAPTERS * FRAGMENTS_PER_CHAPTER * 1200,
        plan.summary.total_matches
    );
    assert_eq!(
        plan.summary.total_matches,
        CHAPTERS * FRAGMENTS_PER_CHAPTER * HITS_PER_FRAGMENT
    );
    assert_eq!(
        plan.summary.matched_fragments,
        CHAPTERS * FRAGMENTS_PER_CHAPTER
    );
    assert_eq!(
        plan.summary.changed_fragments,
        CHAPTERS * FRAGMENTS_PER_CHAPTER
    );
    assert!(
        preview_elapsed < Duration::from_secs(10),
        "预览超出预算 10 秒：{preview_elapsed:?}"
    );

    // —— 执行（预算 90s，debug）——
    let t1 = Instant::now();
    let outcome = block(commands::replace_execute(
        root_str.clone(),
        plan.plan_id,
        None,
    ))
    .expect("规模执行失败");
    let execute_elapsed = t1.elapsed();
    let (batch, changed) = expect_applied(outcome);
    eprintln!(
        "[scale] 执行：{execute_elapsed:?}（{} 片段，预算 90s）",
        changed.len()
    );
    assert_eq!(changed.len(), all_ids.len());
    assert_eq!(batch.total_matches, all_ids.len() * HITS_PER_FRAGMENT);
    assert_eq!(batch.written_fragments, all_ids.len());
    assert!(
        execute_elapsed < Duration::from_secs(90),
        "执行超出预算 90 秒：{execute_elapsed:?}"
    );

    // 抽查盘面（首 / 中 / 尾）：正文已替换、frontmatter 未动
    for idx in [0usize, all_ids.len() / 2, all_ids.len() - 1] {
        let id = &all_ids[idx];
        let content = read_frag(&paths, id);
        assert!(content.contains(REPLACEMENT), "片段 {id} 应已替换");
        assert!(!content.contains(QUERY), "片段 {id} 不应再含查找文本");
        assert!(content.starts_with(&format!("---\nid: {id}\n---\n\n")));
    }

    // —— 撤销（预算 90s，debug）——
    let t2 = Instant::now();
    let undone = block(commands::replace_undo(root_str.clone(), batch.id)).expect("规模撤销失败");
    let undo_elapsed = t2.elapsed();
    let UndoOutcome::Undone {
        batch: undo_batch, ..
    } = undone
    else {
        panic!("期望 Undone，实际：{undone:?}");
    };
    eprintln!("[scale] 撤销：{undo_elapsed:?}（预算 90s）");
    assert_eq!(undo_batch.state, BatchState::Applied);
    assert!(
        undo_elapsed < Duration::from_secs(90),
        "撤销超出预算 90 秒：{undo_elapsed:?}"
    );
    for idx in [0usize, all_ids.len() / 2, all_ids.len() - 1] {
        let content = read_frag(&paths, &all_ids[idx]);
        assert!(content.contains(QUERY), "撤销后片段应回到原文");
        assert!(!content.contains(REPLACEMENT));
    }
}

// ============================================================================
// 8. 校验与写入之间的外部换稿（返修 P0-1 / P0-2）：入口预检通过之后、事务构造
//    读取之前，以及恢复分类之后、写入之前——不守锁的外部写者换入新稿。
//    换稿用确定性钩子在专用线程里注入，其余断言全部走真实命令函数
// ============================================================================

/// 在同一线程里 set_fault 后恢复（即命令闭包里写闸之后的那一步）
fn recover_with_fault(
    root: PathBuf,
    batch_id: String,
    action: RecoverAction,
    fault: test_hooks::Fault,
) -> RecoverOutcome {
    std::thread::scope(|s| {
        s.spawn(move || {
            test_hooks::set_fault(Some(fault));
            let outcome = lib::replace_recover(&root, &batch_id, action).expect("库层恢复失败");
            test_hooks::set_fault(None);
            outcome
        })
        .join()
        .unwrap()
    })
}

/// 预检之后、事务构造之前第 1 个片段被换成**同长度**新稿（没有命中）：
/// 整批 Stale，新稿一字不动，其余片段原样，不建批次、不留版本历史
#[test]
fn external_swap_after_precheck_is_stale_and_writes_nothing_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("预检后换稿");
    let draft = befores[0].replace("旧名一。", "新稿来。");
    assert_eq!(draft.len(), befores[0].len(), "测试前提：同长度换稿");

    let outcome = execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::SwapBeforePrepare {
            nth: 1,
            content: draft.clone(),
        },
    );
    assert_eq!(expect_stale(outcome), vec![ids[0].clone()]);

    assert_eq!(read_frag(&paths, &ids[0]), draft, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, &ids[1]), befores[1]);
    assert_eq!(read_frag(&paths, &ids[2]), befores[2]);

    let batches = block(commands::replace_batches(root.display().to_string())).unwrap();
    assert!(batches.is_empty(), "Stale 不建批次记录");
    for id in &ids {
        assert!(
            lib::history::list_versions(&paths, id).unwrap().is_empty(),
            "片段 {id} 不应留版本历史快照"
        );
    }
}

/// 续做期间：第 2 个片段已补写，轮到第 3 个前它被换成新稿 → 立即停止并报冲突，
/// 新稿不覆盖、不留快照；已写的如实记录；批次仍未完成，历史 / 详情按盘面给出
#[test]
fn recover_complete_stops_on_external_swap_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("恢复期间换稿·续做");
    let root_str = root.display().to_string();
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();

    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    ));
    let draft = befores[2].replace("旧名三。", "新稿来。");
    let outcome = recover_with_fault(
        root.clone(),
        summary.id.clone(),
        RecoverAction::Complete,
        test_hooks::Fault::SwapBeforeRecoverWrite {
            nth: 2,
            content: draft.clone(),
        },
    );
    let RecoverOutcome::Conflict {
        conflicts,
        message,
        changed_fragment_ids: _,
    } = outcome
    else {
        panic!("期望 Conflict，实际：{outcome:?}")
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, ids[2]);
    assert!(message.contains("已续做 1 个片段后停止"), "{message}");

    assert_eq!(read_frag(&paths, &ids[0]), afters[0]);
    assert_eq!(read_frag(&paths, &ids[1]), afters[1], "第 2 个已补写");
    assert_eq!(read_frag(&paths, &ids[2]), draft, "新稿不覆盖");
    assert!(
        lib::history::list_versions(&paths, &ids[2])
            .unwrap()
            .is_empty(),
        "被换稿的片段不留快照"
    );

    let detail = block(commands::replace_batch_detail(
        root_str.clone(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(
        detail.summary.state,
        BatchState::Applying,
        "不得报告整批成功"
    );
    assert_eq!(detail.summary.written_fragments, 2);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Written);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Written);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Conflict);

    // 再次续做：分类阶段就撞上冲突，一处不写；把新稿改回替换前内容后可续做完成
    let again = block(commands::replace_recover(
        root_str.clone(),
        summary.id.clone(),
        "complete".into(),
    ))
    .unwrap();
    assert!(matches!(again, RecoverOutcome::Conflict { .. }));
    assert_eq!(read_frag(&paths, &ids[2]), draft);
    std::fs::write(paths.file_for_id(&ids[2]).unwrap(), &befores[2]).unwrap();
    let done = block(commands::replace_recover(
        root_str.clone(),
        summary.id.clone(),
        "complete".into(),
    ))
    .unwrap();
    let (batch, changed) = expect_recovered(done);
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(changed, vec![ids[2].clone()]);
    assert_eq!(read_frag(&paths, &ids[2]), afters[2]);
}

/// 回退期间：前 2 个已回退，轮到第 3 个前它被换成新稿 → 停止并报冲突，
/// 新稿不覆盖；批次仍未完成
#[test]
fn recover_rollback_stops_on_external_swap_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("恢复期间换稿·回退");
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();

    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 3 },
    ));
    let draft = befores[2].replace("旧名三。", "新稿来。");
    let outcome = recover_with_fault(
        root.clone(),
        summary.id.clone(),
        RecoverAction::Rollback,
        test_hooks::Fault::SwapBeforeRecoverWrite {
            nth: 3,
            content: draft.clone(),
        },
    );
    let RecoverOutcome::Conflict {
        conflicts,
        message,
        changed_fragment_ids: _,
    } = outcome
    else {
        panic!("期望 Conflict，实际：{outcome:?}")
    };
    assert_eq!(conflicts[0].fragment_id, ids[2]);
    assert!(message.contains("已回退 2 个片段后停止"), "{message}");

    assert_eq!(read_frag(&paths, &ids[0]), befores[0]);
    assert_eq!(read_frag(&paths, &ids[1]), befores[1]);
    assert_eq!(read_frag(&paths, &ids[2]), draft, "新稿不覆盖");
    let _ = afters;

    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(
        detail.summary.state,
        BatchState::Applying,
        "不得报告整批成功"
    );
    // 已回退到替换前内容的片段在 Applying 批次里按盘面推导为「未写入」（与从未写过
    // 不可区分，对续做 / 回退的判定也等价）；被换稿的那一个如实标为冲突
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Conflict);
}

// ============================================================================
// 9. 提交窗口的竞写（第二轮返修 P0）与后端权威集合（P1）走真实命令函数。
//    提交前钩子是线程局部的，装钩子的那一步在专用线程里直调库层入口
//    （即命令闭包里写闸之后的那一步），其余断言全部走真实命令函数
// ============================================================================

use story_studio_lib::journal::test_hooks::{set_before_commit, Stage};

fn execute_with_commit_hook(
    root: PathBuf,
    plan_id: String,
    hook: impl FnMut(&Path, Stage) + Send + 'static,
) -> ExecuteOutcome {
    std::thread::scope(|s| {
        s.spawn(move || {
            set_before_commit(Some(Box::new(hook)));
            let outcome =
                lib::replace_execute(&root, &plan_id, &Selection::All).expect("库层执行失败");
            set_before_commit(None);
            outcome
        })
        .join()
        .unwrap()
    })
}

fn recover_with_commit_hook(
    root: PathBuf,
    batch_id: String,
    action: RecoverAction,
    hook: impl FnMut(&Path, Stage) + Send + 'static,
) -> RecoverOutcome {
    std::thread::scope(|s| {
        s.spawn(move || {
            set_before_commit(Some(Box::new(hook)));
            let outcome = lib::replace_recover(&root, &batch_id, action).expect("库层恢复失败");
            set_before_commit(None);
            outcome
        })
        .join()
        .unwrap()
    })
}

/// 正向写入第 2 个片段：核对目标之后、原子交换之前外部编辑器保存 → 交换把外部
/// 版本换回目标、我们的内容不落盘；中止并回滚第 1 个；回执 Failed 写明未覆盖
#[test]
fn commit_window_race_on_execute_reports_conflict_and_preserves_external() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("提交窗口·执行");
    let external = befores[1].replace("旧名二。", "李明月在屋内。");
    let target = paths.file_for_id(&ids[1]).unwrap();
    let hook_target = target.clone();
    let hook_content = external.clone();
    let outcome = execute_with_commit_hook(root.clone(), plan_id, move |path, stage| {
        if stage == Stage::BeforeSwap && path == hook_target {
            std::fs::write(&hook_target, &hook_content).unwrap();
        }
    });
    let (summary, message, changed) = expect_failed(outcome);
    assert!(message.contains("未覆盖"), "{message}");
    assert!(message.contains("第 2 个片段"), "{message}");
    assert_eq!(summary.state, BatchState::RolledBack);
    assert!(changed.is_empty(), "全部回滚，净改动为空：{changed:?}");

    assert_eq!(read_frag(&paths, &ids[0]), befores[0], "第 1 个已回滚");
    assert_eq!(read_frag(&paths, &ids[1]), external, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, &ids[2]), befores[2]);
    let history_dir = root.join(".novelstudio").join("history").join(&ids[1]);
    for entry in std::fs::read_dir(&history_dir).unwrap().flatten() {
        let content = std::fs::read_to_string(entry.path()).unwrap_or_default();
        assert!(
            !content.contains("李明月"),
            "版本历史快照不是外部新稿：{content:?}"
        );
    }

    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::RolledBack);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);
    assert!(detail.action_targets.complete.is_empty());
    assert!(detail.action_targets.rollback.is_empty());
}

/// 6 片段现场 + 预览登记（恢复路径的用例需要多个待写片段）
fn crash_project_six(
    name: &str,
) -> (
    tempfile::TempDir,
    ProjectPaths,
    PathBuf,
    Vec<String>,
    Vec<String>,
    String,
) {
    let (dir, paths, root) = setup(name);
    let numerals = ["一", "二", "三", "四", "五", "六"];
    let bodies: Vec<String> = numerals.iter().map(|n| format!("旧名{n}。")).collect();
    let refs: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let ids = make_fragments(&paths, &refs);
    let befores = ids.iter().map(|id| read_frag(&paths, id)).collect();
    let plan = block(commands::replace_preview(
        root.display().to_string(),
        opts("旧名", "新名"),
        ReplaceScope::All,
    ))
    .unwrap();
    (dir, paths, root, ids, befores, plan.plan_id)
}

/// 崩溃后续做第 6 个片段：暂存回读校验之后外部编辑器保存 → 未覆盖、报冲突；
/// 回执的净改动恰为本次补写的 4 个；批次仍未完成，回退目标是已写入的 5 个
#[test]
fn commit_window_race_on_recover_complete_reports_conflict_and_changed_ids() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project_six("提交窗口·续做");
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();
    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    ));
    let external = befores[5].replace("旧名六。", "李明月在屋内。");
    assert_ne!(external, befores[5], "测试前提：新稿确实不同于原文");
    let hook_target = paths.file_for_id(&ids[5]).unwrap();
    let hook_content = external.clone();
    let outcome = recover_with_commit_hook(
        root.clone(),
        summary.id.clone(),
        RecoverAction::Complete,
        move |path, stage| {
            if stage == Stage::AfterStagedVerify && path == hook_target {
                std::fs::write(&hook_target, &hook_content).unwrap();
            }
        },
    );
    let RecoverOutcome::Conflict {
        conflicts,
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Conflict，实际：{outcome:?}")
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, ids[5]);
    assert!(message.contains("已续做 4 个片段后停止"), "{message}");
    assert_eq!(changed_fragment_ids, ids[1..5], "净改动恰为本次补写的片段");
    assert_eq!(read_frag(&paths, &ids[0]), afters[0]);
    for i in 1..5 {
        assert_eq!(
            read_frag(&paths, &ids[i]),
            afters[i],
            "片段 {} 已补写",
            i + 1
        );
    }
    assert_eq!(read_frag(&paths, &ids[5]), external, "外部新稿一字不动");

    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    assert_eq!(detail.fragments[5].status, FragmentBatchStatus::Conflict);
    assert!(detail.action_targets.complete.is_empty());
    assert_eq!(detail.action_targets.rollback, ids[0..5]);
}

/// 部分回滚后（rolledBack / written / pending）：详情给出权威目标——续做含已回滚的
/// 片段；真实续做的净改动与之吻合
#[test]
fn mixed_batch_targets_and_changed_ids_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("部分回滚·权威目标");
    let root_str = root.display().to_string();
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();
    // 故障钩子是线程局部的，命令把事务放到阻塞线程池上：在专用线程里直调库层执行入口
    let root_for_thread = root.clone();
    let outcome = std::thread::scope(|s| {
        s.spawn(move || {
            test_hooks::set_faults(vec![
                test_hooks::Fault::FragmentWrite { nth: 3 },
                test_hooks::Fault::RollbackWrite { nth: 2 },
            ]);
            let outcome =
                lib::replace_execute(&root_for_thread, &plan_id, &Selection::All).unwrap();
            test_hooks::set_faults(Vec::new());
            outcome
        })
        .join()
        .unwrap()
    });
    let (summary, _, changed) = expect_failed(outcome);
    assert_eq!(summary.state, BatchState::FailedPartial);
    assert_eq!(changed, ids[1..2], "只有第 2 个仍是替换后内容");

    let detail = block(commands::replace_batch_detail(
        root_str.clone(),
        summary.id.clone(),
    ))
    .unwrap();
    let statuses: Vec<FragmentBatchStatus> = detail.fragments.iter().map(|f| f.status).collect();
    assert_eq!(
        statuses,
        vec![
            FragmentBatchStatus::RolledBack,
            FragmentBatchStatus::Written,
            FragmentBatchStatus::Pending
        ]
    );
    assert_eq!(
        detail.action_targets.complete,
        vec![ids[0].clone(), ids[2].clone()],
        "续做目标含已回滚的第 1 个"
    );
    assert_eq!(detail.action_targets.rollback, ids[1..2]);
    assert!(detail.action_targets.undo.is_empty());

    let done = block(commands::replace_recover(
        root_str.clone(),
        summary.id.clone(),
        "complete".into(),
    ))
    .unwrap();
    let (batch, changed) = expect_recovered(done);
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(
        changed,
        vec![ids[0].clone(), ids[2].clone()],
        "真实续做改写的正是权威目标"
    );
    for i in 0..3 {
        assert_eq!(read_frag(&paths, &ids[i]), afters[i]);
    }
    let after = block(commands::replace_batch_detail(root_str, summary.id.clone())).unwrap();
    assert!(after.action_targets.complete.is_empty());
    assert!(after.action_targets.rollback.is_empty());
    assert_eq!(
        after.action_targets.undo, ids,
        "已替换批次的撤销目标是全部片段"
    );
}

/// 崩溃后回退：第 1 个已回写、第 2 个被外部换稿 → 冲突回执的净改动恰为 [f_0001]，
/// 详情按盘面给出 pending / conflict / written，续做目标为已回写的那个
#[test]
fn rollback_mid_conflict_changed_ids_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("回退中途冲突");
    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 3 },
    ));
    let external = befores[1].replace("旧名二。", "李明月在屋内。");
    let outcome = recover_with_fault(
        root.clone(),
        summary.id.clone(),
        RecoverAction::Rollback,
        test_hooks::Fault::SwapBeforeRecoverWrite {
            nth: 2,
            content: external.clone(),
        },
    );
    let RecoverOutcome::Conflict {
        conflicts,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("期望 Conflict，实际：{outcome:?}")
    };
    assert_eq!(conflicts[0].fragment_id, ids[1]);
    assert_eq!(
        changed_fragment_ids,
        ids[0..1],
        "净改动恰为本次回写的第 1 个"
    );
    assert_eq!(read_frag(&paths, &ids[0]), befores[0]);
    assert_eq!(read_frag(&paths, &ids[1]), external);
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    let statuses: Vec<FragmentBatchStatus> = detail.fragments.iter().map(|f| f.status).collect();
    assert_eq!(
        statuses,
        vec![
            FragmentBatchStatus::Pending,
            FragmentBatchStatus::Conflict,
            FragmentBatchStatus::Written
        ]
    );
    assert_eq!(detail.action_targets.complete, ids[0..1]);
    assert!(detail.action_targets.rollback.iter().eq(ids[2..].iter()));
}

// ============================================================================
// 10. 第三轮返修：换回失败不丢外部新稿（P0）、进度日志失败不漏报（P1）走真实命令函数
// ============================================================================

/// 正向写入：首次交换前外部保存；准备换回时另一进程把目标改名移走 → 换回失败 →
/// 外部版本被放回目标路径（hard_link，不覆盖任何已存在文件）；回执 Failed 且
/// message 写明「外部内容已保留」，批次 RolledBack，盘面没有我们的内容
#[test]
fn restore_failure_with_target_moved_keeps_external_draft_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("换回失败·目标被移走");
    let external = befores[0].replace("旧名一。", "李明月在屋内。");
    let target = paths.file_for_id(&ids[0]).unwrap();
    let hook_target = target.clone();
    let hook_external = external.clone();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook_hits = hits.clone();
    let outcome = execute_with_commit_hook(root.clone(), plan_id, move |path, stage| {
        if path != hook_target || stage != Stage::BeforeSwap {
            return;
        }
        let n = hook_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        if n == 1 {
            let tmp = hook_target.with_extension("external-new");
            std::fs::write(&tmp, &hook_external).unwrap();
            std::fs::rename(&tmp, &hook_target).unwrap();
        } else if n == 2 {
            // 另一进程把目标（此刻是我们的内容）改名移走：目标路径不复存在
            std::fs::rename(&hook_target, hook_target.with_extension("moved")).unwrap();
        }
    });
    let (summary, message, changed) = expect_failed(outcome);
    assert!(
        hits.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "环境没有进入换回路径"
    );
    assert!(message.contains("未覆盖"), "{message}");
    assert!(message.contains("外部内容已保留"), "{message}");
    assert!(changed.is_empty());
    assert_eq!(summary.state, BatchState::RolledBack);

    // 外部新稿回到目标位置；项目里没有丢失它，也没有留下我们的内容
    assert_eq!(read_frag(&paths, &ids[0]), external);
    assert_eq!(read_frag(&paths, &ids[1]), befores[1]);
    let batches = block(commands::replace_batches(root.display().to_string())).unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].state, BatchState::RolledBack);
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert!(detail.action_targets.complete.is_empty());
}

/// 崩溃后续做：第 2 个片段的进度日志路径被目录占位 → 正文已提交、日志失败 →
/// 回执 Failed 且 changedFragmentIds 恰为已改写的片段；重读详情与盘面一致
#[test]
fn recover_progress_log_failure_reports_changed_ids_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("进度日志失败");
    let afters: Vec<String> = befores.iter().map(|b| b.replace("旧名", "新名")).collect();
    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    ));
    let log = root
        .join(".novelstudio/replace/batches")
        .join(&summary.id)
        .join("progress.log");
    std::fs::rename(&log, log.with_extension("orig")).unwrap();
    std::fs::create_dir(&log).unwrap();

    let outcome = block(commands::replace_recover(
        root.display().to_string(),
        summary.id.clone(),
        "complete".into(),
    ))
    .unwrap();
    let RecoverOutcome::Failed {
        message,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("进度日志不可写时应明确报告失败，实际：{outcome:?}")
    };
    assert!(message.contains("进度记录失败"), "{message}");
    assert_eq!(changed_fragment_ids, ids[1..2], "净改动恰为已提交的片段");
    assert_eq!(read_frag(&paths, &ids[1]), afters[1]);
    assert_eq!(
        read_frag(&paths, &ids[2]),
        befores[2],
        "日志失败后不再继续写"
    );
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Written);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.action_targets.complete, ids[2..3]);
}

/// 崩溃后续做：第 2 个片段在换回时目录只读 → 换回失败 → 外部版本保全到 raced 目录，
/// 回执 Failed 且 message 含保全路径与「需人工处理」；批次仍未完成；重开仍可找回
#[cfg(unix)]
#[test]
fn recover_restore_failure_reports_manual_with_preserved_path_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("换回失败·恢复");
    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    ));
    let external = befores[1].replace("旧名二。", "李明月在屋内。");
    let target = paths.file_for_id(&ids[1]).unwrap();
    let frags = paths.fragments_dir();
    let hook_target = target.clone();
    let hook_external = external.clone();
    let hook_frags = frags.clone();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook_hits = hits.clone();
    let outcome = recover_with_commit_hook(
        root.clone(),
        summary.id.clone(),
        RecoverAction::Complete,
        move |path, stage| {
            if path != hook_target || stage != Stage::BeforeSwap {
                return;
            }
            let n = hook_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if n == 1 {
                let tmp = hook_target.with_extension("external-new");
                std::fs::write(&tmp, &hook_external).unwrap();
                std::fs::rename(&tmp, &hook_target).unwrap();
            } else if n == 2 {
                set_dir_readonly(&hook_frags);
            }
        },
    );
    set_dir_writable(&frags);
    let RecoverOutcome::Failed {
        message,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("换回失败必须明确报告失败，实际：{outcome:?}")
    };
    assert!(message.contains("需人工处理"), "{message}");
    assert!(message.contains("raced"), "message 应含保全路径：{message}");
    // 换回失败时我们的内容已落位（盘面 == 目标内容）：如实计入净改动
    assert_eq!(changed_fragment_ids, ids[1..2]);
    let raced_dir = root.join(".novelstudio").join("replace").join("raced");
    let copies: Vec<String> = std::fs::read_dir(&raced_dir)
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert_eq!(copies, vec![external.clone()], "外部新稿恰好保全一份");
    assert!(
        message.contains(&raced_dir.display().to_string()),
        "message 应含 raced 目录路径：{message}"
    );
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying, "批次仍未完成");
    // 盘面上该片段是我们的内容（换回失败未能把外部版本放回），详情按盘面给出 Written
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Written);
    assert_eq!(
        read_frag(&paths, &ids[1]),
        befores[1].replace("旧名二。", "新名二。")
    );
    // 重开（重新读取批次列表）仍能看到这笔未完成批次
    let batches = block(commands::replace_batches(root.display().to_string())).unwrap();
    assert!(batches.iter().any(|b| b.id == summary.id));
}

#[cfg(unix)]
fn set_dir_readonly(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(dir).unwrap().permissions();
    perms.set_mode(0o555);
    let _ = std::fs::set_permissions(dir, perms);
}

#[cfg(unix)]
fn set_dir_writable(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(dir).unwrap().permissions();
    perms.set_mode(0o755);
    let _ = std::fs::set_permissions(dir, perms);
}

/// 保全副本随批次记录持久（命令层）：崩溃后续做遇换回失败 → 回执的 batch、
/// `replace_batches` 行、`replace_batch_detail` 三处带同一份副本记录；`path`
/// 是相对项目根的路径（拼上 root 直接读到副本内容）、`absolutePath` 指向同一
/// 文件、note 含人工核对提示；反复重读（进度重算）不覆盖；不自动写回
#[cfg(unix)]
#[test]
fn preserved_copy_recorded_in_receipt_list_and_detail_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("保全副本·命令层");
    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    ));
    let external = befores[1].replace("旧名二。", "李明月在屋内。");
    let target = paths.file_for_id(&ids[1]).unwrap();
    let frags = paths.fragments_dir();
    let hook_target = target.clone();
    let hook_external = external.clone();
    let hook_frags = frags.clone();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook_hits = hits.clone();
    let outcome = recover_with_commit_hook(
        root.clone(),
        summary.id.clone(),
        RecoverAction::Complete,
        move |path, stage| {
            if path != hook_target || stage != Stage::BeforeSwap {
                return;
            }
            let n = hook_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if n == 1 {
                let tmp = hook_target.with_extension("external-new");
                std::fs::write(&tmp, &hook_external).unwrap();
                std::fs::rename(&tmp, &hook_target).unwrap();
            } else if n == 2 {
                set_dir_readonly(&hook_frags);
            }
        },
    );
    set_dir_writable(&frags);
    let RecoverOutcome::Failed {
        batch: Some(receipt),
        message,
        ..
    } = outcome
    else {
        panic!("换回失败必须明确报告失败并带批次，实际：{outcome:?}")
    };
    assert!(message.contains("需人工处理"), "{message}");

    // 回执里的批次：恰一份副本，对应第 2 个片段
    assert_eq!(receipt.preserved_copies.len(), 1, "{receipt:?}");
    let copy = receipt.preserved_copies[0].clone();
    assert_eq!(copy.fragment_id, ids[1]);
    assert!(
        !copy.path.starts_with('/'),
        "项目内的副本记相对路径：{}",
        copy.path
    );
    assert!(
        copy.path.starts_with(".novelstudio/replace/raced/"),
        "副本落在正常保全目录：{}",
        copy.path
    );
    assert!(copy.note.contains("人工核对"), "{}", copy.note);
    // 相对路径拼上项目根 == 绝对路径，且文件内容就是外部新稿（未被改动）
    let by_rel = root.join(&copy.path);
    assert_eq!(by_rel.display().to_string(), copy.absolute_path);
    assert_eq!(std::fs::read_to_string(&by_rel).unwrap(), external);
    // 盘面：片段是我们的内容（换回失败），外部稿只存在于副本 —— 未自动写回
    assert_eq!(
        read_frag(&paths, &ids[1]),
        befores[1].replace("旧名二。", "新名二。")
    );

    // 列表行与详情：与回执一致；反复重读（每次都走进度重算）不被覆盖
    for _ in 0..3 {
        let batches = block(commands::replace_batches(root.display().to_string())).unwrap();
        let row = batches
            .iter()
            .find(|b| b.id == receipt.id)
            .expect("列表里有本批次");
        assert_eq!(row.preserved_copies, receipt.preserved_copies);
        let detail = block(commands::replace_batch_detail(
            root.display().to_string(),
            receipt.id.clone(),
        ))
        .unwrap();
        assert_eq!(detail.summary.preserved_copies, receipt.preserved_copies);
        assert_eq!(detail.summary.state, BatchState::Applying, "批次仍未完成");
    }
    // 清单 JSON 里确实落了盘（不是只在内存里）
    let manifest = std::fs::read_to_string(
        root.join(".novelstudio/replace/batches")
            .join(&receipt.id)
            .join("manifest.json"),
    )
    .unwrap();
    assert!(manifest.contains("\"preservedCopies\""), "{manifest}");
    assert!(manifest.contains(&copy.path), "{manifest}");
}

/// 多份副本（命令层）：同一未完成批次两次续做各遇一次换回失败 → 两份副本
/// 追加进同一批次记录（按产生顺序 f2、f3），各自路径都能读到对应的外部稿
#[cfg(unix)]
#[test]
fn two_preserved_copies_accumulate_in_one_batch_through_commands() {
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("保全副本·多份");
    let (summary, _, _) = expect_failed(execute_with_fault(
        root.clone(),
        plan_id,
        test_hooks::Fault::CrashAfterWrites { nth: 1 },
    ));
    let frags = paths.fragments_dir();
    let externals: Vec<String> = vec![
        befores[1].replace("旧名二。", "李明月在屋内。"),
        befores[2].replace("旧名三。", "柳如烟在廊下。"),
    ];
    let targets: Vec<PathBuf> = ids[1..3]
        .iter()
        .map(|id| paths.file_for_id(id).unwrap())
        .collect();
    // 两次续做：第 k 次在第 k+1 个片段上先外部保存，再在换回时把目录设为只读
    for k in 0..2 {
        let hook_target = targets[k].clone();
        let hook_external = externals[k].clone();
        let hook_frags = frags.clone();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hook_hits = hits.clone();
        let outcome = recover_with_commit_hook(
            root.clone(),
            summary.id.clone(),
            RecoverAction::Complete,
            move |path, stage| {
                if path != hook_target || stage != Stage::BeforeSwap {
                    return;
                }
                let n = hook_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                if n == 1 {
                    let tmp = hook_target.with_extension("external-new");
                    std::fs::write(&tmp, &hook_external).unwrap();
                    std::fs::rename(&tmp, &hook_target).unwrap();
                } else if n == 2 {
                    set_dir_readonly(&hook_frags);
                }
            },
        );
        set_dir_writable(&frags);
        let RecoverOutcome::Failed {
            changed_fragment_ids,
            ..
        } = outcome
        else {
            panic!("第 {} 次续做应报换回失败，实际：{outcome:?}", k + 1)
        };
        assert_eq!(
            changed_fragment_ids,
            ids[k + 1..k + 2],
            "第 {} 次只改写了一个片段",
            k + 1
        );
    }
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    let copies = &detail.summary.preserved_copies;
    assert_eq!(copies.len(), 2, "{copies:?}");
    assert_eq!(copies[0].fragment_id, ids[1]);
    assert_eq!(copies[1].fragment_id, ids[2]);
    for (copy, external) in copies.iter().zip(&externals) {
        assert_eq!(
            std::fs::read_to_string(root.join(&copy.path)).unwrap(),
            *external
        );
    }
    assert_ne!(copies[0].path, copies[1].path, "两份副本各有自己的路径");
    let batches = block(commands::replace_batches(root.display().to_string())).unwrap();
    let row = batches
        .iter()
        .find(|b| b.id == summary.id)
        .expect("列表里有本批次");
    assert_eq!(row.preserved_copies.len(), 2);
}

// ============================================================================
// 10. 副本记录写不进盘上清单（第五轮返修）：回执如实报告，不承诺可在修改记录找回
// ============================================================================

/// 双重竞写 + 批次目录只读（独立验收时序）：外部稿保全到 raced/，但即时记录
/// 与收尾清单都写不进批次目录 → 回执 Failed 且 `recordSaved == false`、message
/// 当场给出副本的绝对路径与人工核对提示（不含「见修改记录」）；随后
/// `replace_batches` / `replace_batch_detail` 正常返回、不报错，副本列表如实
/// 为空。装钩子的那一步在专用线程里直调库层入口（见第 9 节说明），其余断言
/// 全部走真实命令函数
#[cfg(unix)]
#[test]
fn readonly_batch_dir_receipt_reports_unsaved_record_through_commands() {
    use std::os::unix::fs::PermissionsExt;
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project("副本未落盘·命令层");
    let target = paths.file_for_id(&ids[1]).unwrap();
    let external_a = befores[1].replace("旧名二。", "李明月在屋内。");
    let external_b = befores[1].replace("旧名二。", "柳如烟在廊下。");
    let batches = root.join(".novelstudio").join("replace").join("batches");
    let hook_batches = batches.clone();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook_hits = hits.clone();
    let hook_target = target.clone();
    let hook_a = external_a.clone();
    let hook_b = external_b.clone();
    let outcome = execute_with_commit_hook(root.clone(), plan_id, move |path, stage| {
        if path != hook_target || stage != Stage::BeforeSwap {
            return;
        }
        let n = hook_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let save = |value: &str| {
            let tmp = hook_target.with_extension("ext");
            std::fs::write(&tmp, value).unwrap();
            std::fs::rename(&tmp, &hook_target).unwrap();
        };
        if n == 1 {
            save(&hook_a);
        } else if n == 2 {
            // 第 2 次回调时批次目录已建好：整个目录设为只读（保全目录仍可写）
            let batch_dir = std::fs::read_dir(&hook_batches)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            std::fs::set_permissions(&batch_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            save(&hook_b);
        }
    });
    assert!(
        hits.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "环境没有进入换回路径"
    );

    // 回执的线上形态（命令层回传给前端的 JSON）：batch.recordSaved 为 false
    let wire = serde_json::to_value(&outcome).unwrap();
    assert_eq!(wire["status"], "failed");
    assert_eq!(
        wire["batch"]["recordSaved"],
        serde_json::json!(false),
        "{wire}"
    );
    let (summary, message, changed) = expect_failed(outcome);
    assert_eq!(summary.state, BatchState::RolledBack, "第 1 个片段已回滚");
    assert!(changed.is_empty(), "全部回滚，净改动为空：{changed:?}");
    assert!(!summary.record_saved, "副本记录写不进盘上清单");
    assert_eq!(summary.preserved_copies.len(), 1, "{summary:?}");
    let copy = &summary.preserved_copies[0];
    assert_eq!(copy.fragment_id, ids[1]);
    assert!(copy.note.contains("人工核对"), "{}", copy.note);
    assert!(message.contains("历史记录保存失败"), "{message}");
    assert!(message.contains("请立即按下面的位置人工核对"), "{message}");
    assert!(
        message.contains(&format!("片段 {}：{}", ids[1], copy.absolute_path)),
        "回执必须当场写出副本的完整路径：{message}"
    );
    assert!(
        !message.contains("见修改记录"),
        "不得承诺可在修改记录找回：{message}"
    );
    // 盘面：第 1 个已回滚；第 2 个原位置是外部稿甲；回执给出的位置上是外部稿乙
    assert_eq!(read_frag(&paths, &ids[0]), befores[0]);
    assert_eq!(read_frag(&paths, &ids[1]), external_a);
    assert_eq!(read_frag(&paths, &ids[2]), befores[2]);
    assert_eq!(
        std::fs::read_to_string(&copy.absolute_path).unwrap(),
        external_b
    );

    // 恢复权限后走真实命令：列表与详情正常返回、不报错；副本列表如实为空、
    // recordSaved 从盘读恒为 true（不输出键）
    let batch_dir = batches.join(&summary.id);
    std::fs::set_permissions(&batch_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = std::fs::read_to_string(batch_dir.join("manifest.json")).unwrap();
    assert!(
        !manifest.contains("raced/"),
        "目录只读期间清单不应被改写：{manifest}"
    );
    let batches = block(commands::replace_batches(root.display().to_string())).unwrap();
    let row = batches
        .iter()
        .find(|b| b.id == summary.id)
        .expect("列表里有本批次");
    assert!(row.preserved_copies.is_empty(), "盘上确实没记上：{row:?}");
    assert!(row.record_saved);
    assert!(serde_json::to_value(row)
        .unwrap()
        .get("recordSaved")
        .is_none());
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert!(detail.summary.preserved_copies.is_empty());
    assert!(detail.summary.record_saved);
}

/// 精确口径（命令层）：副本记录已经写进盘上清单，只是随后的收尾写失败
/// （回滚第 1 个片段时批次目录才变只读）→ 回执如实报「历史记录保存失败」
/// 吗？不——记录里的副本找得到，`recordSaved` 保持 true，message 不得说
/// 「修改记录里看不到这些副本」；随后列表与详情仍能按记录找到那份副本
#[cfg(unix)]
#[test]
fn copies_already_saved_final_write_failure_does_not_claim_copies_missing_through_commands() {
    use std::os::unix::fs::PermissionsExt;
    let _serial = lock();
    let (_dir, paths, root, ids, befores, plan_id) = crash_project_six("副本已落盘·收尾失败");
    let external_a = befores[1].replace("旧名二。", "李明月在屋内。");
    let external_b = befores[1].replace("旧名二。", "柳如烟在廊下。");
    let batches = root.join(".novelstudio").join("replace").join("batches");
    let race_target = paths.file_for_id(&ids[1]).unwrap();
    let rollback_target = paths.file_for_id(&ids[0]).unwrap();
    let hook_batches = batches.clone();
    let hook_race = race_target.clone();
    let hook_a = external_a.clone();
    let hook_b = external_b.clone();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook_hits = hits.clone();
    // 第 1 个片段的提交前回调来两次：第一次是正向写入，第二次才是回滚
    let rollbacks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook_rollbacks = rollbacks.clone();
    let outcome = execute_with_commit_hook(root.clone(), plan_id, move |path, stage| {
        if stage != Stage::BeforeSwap {
            return;
        }
        // 第 2 个片段：连续两次外部保存（目录可写）→ 第二份进 raced/、记录落盘
        if path == hook_race {
            let n = hook_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let save = |value: &str| {
                let tmp = hook_race.with_extension("ext");
                std::fs::write(&tmp, value).unwrap();
                std::fs::rename(&tmp, &hook_race).unwrap();
            };
            if n == 1 {
                save(&hook_a);
            } else if n == 2 {
                save(&hook_b);
            }
            return;
        }
        // 回滚第 1 个片段：此刻副本记录已落盘；把批次目录设为只读 → 收尾写失败
        if path == rollback_target
            && hook_rollbacks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1
        {
            let batch_dir = std::fs::read_dir(&hook_batches)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            let manifest = std::fs::read_to_string(batch_dir.join("manifest.json")).unwrap();
            assert!(
                manifest.contains("raced/"),
                "前提：副本记录此刻已在盘上清单里：{manifest}"
            );
            std::fs::set_permissions(&batch_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
    });
    assert!(
        rollbacks.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "环境没有进入回滚路径"
    );
    let (summary, message, changed) = expect_failed(outcome);
    let batch_dir = batches.join(&summary.id);
    std::fs::set_permissions(&batch_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    // 盘面：全部回滚；第 2 个原位置是外部稿甲；外部稿乙在回执给出的位置上
    assert_eq!(summary.state, BatchState::RolledBack);
    assert!(changed.is_empty(), "{changed:?}");
    assert_eq!(read_frag(&paths, &ids[0]), befores[0]);
    assert_eq!(read_frag(&paths, &ids[1]), external_a);
    assert_eq!(summary.preserved_copies.len(), 1, "{summary:?}");
    let copy = &summary.preserved_copies[0];
    assert_eq!(
        std::fs::read_to_string(&copy.absolute_path).unwrap(),
        external_b
    );

    // 记录里的副本确已落盘 → 不得说「看不到」；recordSaved 保持 true（不输出键）
    assert!(
        !message.contains("看不到这些副本"),
        "副本早已落盘：不得说修改记录里看不到：{message}"
    );
    assert!(summary.record_saved, "{summary:?}");
    assert!(
        serde_json::to_value(&summary)
            .unwrap()
            .get("recordSaved")
            .is_none(),
        "已落盘时不输出键"
    );
    // 盘上清单带着这份副本（收尾写失败，清单停在上一次成功写入——已含副本）
    let detail = block(commands::replace_batch_detail(
        root.display().to_string(),
        summary.id.clone(),
    ))
    .unwrap();
    assert_eq!(detail.summary.preserved_copies.len(), 1, "{detail:?}");
    assert_eq!(
        std::fs::read_to_string(root.join(&copy.path)).unwrap(),
        external_b
    );
}

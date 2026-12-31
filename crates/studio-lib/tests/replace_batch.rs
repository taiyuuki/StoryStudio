//! 全书查找替换 — 批量事务与恢复的验收测试。
//!
//! 覆盖：正常执行、部分选择、未变更片段、写入失败回滚、回滚失败需人工恢复、
//! 备份失败零写入、版本留底失败零写入、崩溃识别与恢复、恢复遇冲突、撤销
//! （重启后 / 冲突 / 顺序 / 拒绝 / 失败）、保留策略、记录损坏容忍、入口校验、
//! 预检之后换稿（整批 Stale 零写入）、恢复期间换稿（停在冲突不覆盖）、
//! 所选命中替换后无变化不写入。
//!
//! 引擎（replace_engine）由并行任务实现：测试自行按当前盘面构造
//! [`ReplacePlan`]，入口层用 `replace::register_plan` 登记后走真实入口。
//! 全部用临时项目，绝不触碰用户真实稿件。

use std::cell::Cell;
use std::collections::HashSet;
use std::path::Path;

use story_project_format::{init_project, ProjectPaths, StructureFile};
use story_studio_lib::journal::test_hooks as journal_hooks;
use story_studio_lib::replace_batch::{
    self, test_hooks, BatchKind, BatchState, ExecuteOutcome, FragmentBatchStatus, RecoverAction,
    RecoverOutcome, Selection, UndoOutcome,
};
use story_studio_lib::{history, journal, mutations, replace, replace_engine, stats};

// ============================================================================
// 项目搭建
// ============================================================================

fn setup_project() -> (tempfile::TempDir, ProjectPaths) {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path(), "replace-test").unwrap();
    let paths = ProjectPaths::new(dir.path());
    (dir, paths)
}

/// 造 1 章 1 场景，返回 (chapter_id, scene_id)
fn make_scene(paths: &ProjectPaths, title: &str) -> (String, String) {
    let chapter = mutations::create_chapter(paths, title).unwrap();
    let scene = mutations::create_scene(paths, &chapter, title, None).unwrap();
    (chapter, scene)
}

fn make_fragment(paths: &ProjectPaths, scene_id: &str, text: &str) -> String {
    mutations::create_fragment(paths, scene_id, text).unwrap()
}

fn frag_path(paths: &ProjectPaths, id: &str) -> std::path::PathBuf {
    paths.fragments_dir().join(format!("{id}.md"))
}

fn read_frag(paths: &ProjectPaths, id: &str) -> String {
    std::fs::read_to_string(frag_path(paths, id)).unwrap()
}

fn read_structure(paths: &ProjectPaths) -> StructureFile {
    StructureFile::from_toml_str(&std::fs::read_to_string(paths.structure_toml()).unwrap()).unwrap()
}

fn save_structure(paths: &ProjectPaths, structure: &StructureFile) {
    std::fs::write(paths.structure_toml(), structure.to_toml_string().unwrap()).unwrap();
}

/// 把片段从当前场景移出（跨场景移动 / 从结构里删除共用）
fn detach_fragment(paths: &ProjectPaths, fragment_id: &str) {
    let mut structure = read_structure(paths);
    for scene in structure.scene.values_mut() {
        scene.fragments.retain(|f| f != fragment_id);
    }
    save_structure(paths, &structure);
}

fn attach_fragment(paths: &ProjectPaths, fragment_id: &str, scene_id: &str) {
    let mut structure = read_structure(paths);
    structure
        .scene
        .get_mut(scene_id)
        .unwrap()
        .fragments
        .push(fragment_id.to_string());
    save_structure(paths, &structure);
}

// ============================================================================
// 计划构造（引擎并行实现中；按当前盘面算字面匹配）
// ============================================================================

/// 剥 frontmatter（与 `fragment::fragment_body` 同逻辑；该函数是 pub(crate)，
/// 集成测试拿不到，这里按同一约定复刻）
fn body_of(content: &str) -> &str {
    let Some(rest) = content.strip_prefix("---") else {
        return content;
    };
    let Some(end) = rest.find("\n---") else {
        return content;
    };
    let after = &rest[end + 4..];
    after.trim_start_matches(['\r', '\n'])
}

fn context_of(text: &str, start: usize, end: usize, before: bool) -> String {
    if before {
        let chars: Vec<char> = text[..start].chars().collect();
        let take = chars.len().min(replace_engine::CONTEXT_CHARS);
        chars[chars.len() - take..].iter().collect()
    } else {
        text[end..]
            .chars()
            .take(replace_engine::CONTEXT_CHARS)
            .collect()
    }
}

/// 按当前盘面构造替换计划：阅读序遍历结构，字面查找 `query`
fn build_plan(
    paths: &ProjectPaths,
    root: &std::path::Path,
    plan_id: &str,
    query: &str,
    replacement: &str,
) -> replace_engine::ReplacePlan {
    let structure = read_structure(paths);
    let mut fragments = Vec::new();
    let mut matches = Vec::new();
    let mut scene_no = 0usize;
    let mut matched_fragments = 0usize;
    let mut changed_fragments = 0usize;
    let mut unchanged_fragments = 0usize;
    let mut chapters = HashSet::new();
    let mut scenes = HashSet::new();
    for (chapter_idx, ch_id) in structure.book.chapters.iter().enumerate() {
        let ch = &structure.chapter[ch_id];
        for sc_id in &ch.scenes {
            scene_no += 1;
            let sc = &structure.scene[sc_id];
            for frag_id in &sc.fragments {
                let content = read_frag(paths, frag_id);
                let body = body_of(&content);
                let mut ordinal = 0usize;
                let mut cursor = 0usize;
                let mut frag_matches = Vec::new();
                while let Some(pos) = body[cursor..].find(query) {
                    let start = cursor + pos;
                    let end = start + query.len();
                    frag_matches.push(replace_engine::PlanMatch {
                        id: format!("{frag_id}#{ordinal}"),
                        fragment_id: frag_id.clone(),
                        ordinal,
                        start,
                        end,
                        matched: query.to_string(),
                        replaced: replacement.to_string(),
                        context_before: context_of(body, start, end, true),
                        context_after: context_of(body, start, end, false),
                    });
                    ordinal += 1;
                    cursor = end;
                }
                let refs: Vec<_> = frag_matches.iter().collect();
                let after_body = replace_engine::apply_matches(body, &refs).unwrap();
                let changes = !frag_matches.is_empty() && after_body != body;
                if frag_matches.is_empty() {
                    continue;
                }
                matched_fragments += 1;
                chapters.insert(ch_id.clone());
                scenes.insert(sc_id.clone());
                if changes {
                    changed_fragments += 1;
                } else {
                    unchanged_fragments += 1;
                }
                fragments.push(replace_engine::PlanFragment {
                    fragment_id: frag_id.clone(),
                    scene_id: sc_id.clone(),
                    scene_title: sc.title.clone(),
                    scene_no,
                    chapter_id: ch_id.clone(),
                    chapter_title: ch.title.clone(),
                    chapter_no: chapter_idx + 1,
                    volume_order: 0,
                    volume_name: None,
                    fingerprint: replace_engine::content_fingerprint(&content),
                    match_count: frag_matches.len(),
                    changes,
                });
                matches.extend(frag_matches);
            }
        }
    }
    replace_engine::ReplacePlan {
        plan_id: plan_id.to_string(),
        project_root: root.to_string_lossy().to_string(),
        book_id: structure.book.id.clone(),
        created_ms: journal::now_ms(),
        options: replace_engine::MatchOptions {
            query: query.to_string(),
            replacement: replacement.to_string(),
            case_sensitive: true,
            regex: false,
        },
        scope: replace_engine::ReplaceScope::All,
        summary: replace_engine::PlanSummary {
            total_matches: matches.len(),
            matched_fragments,
            changed_fragments,
            scenes: scenes.len(),
            chapters: chapters.len(),
            volumes: 0,
            unchanged_fragments,
            unreadable_fragments: 0,
        },
        fragments,
        matches,
        unreadable: Vec::new(),
        plan_hash: "test-plan-hash".to_string(),
    }
}

/// 计划里某片段的预期新内容（写入前调用）
fn expected_after(paths: &ProjectPaths, id: &str, plan: &replace_engine::ReplacePlan) -> String {
    let before = read_frag(paths, id);
    let body = body_of(&before);
    let offset = before.len() - body.len();
    let refs: Vec<_> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == id)
        .collect();
    let after_body = replace_engine::apply_matches(body, &refs).unwrap();
    format!("{}{}", &before[..offset], after_body)
}

// ============================================================================
// 批次记录读取辅助
// ============================================================================

fn batches_root(root: &std::path::Path) -> std::path::PathBuf {
    root.join(".novelstudio").join("replace").join("batches")
}

fn progress_lines(root: &std::path::Path, batch_id: &str) -> Vec<String> {
    let path = batches_root(root).join(batch_id).join("progress.log");
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn record_files_exist(root: &std::path::Path, batch_id: &str) -> bool {
    let dir = batches_root(root).join(batch_id);
    ["manifest.json", "snapshots.json", "progress.log"]
        .iter()
        .all(|f| dir.join(f).exists())
}

/// 故障守卫：测试结束（含 panic）自动卸载
struct FaultGuard;

impl FaultGuard {
    fn single(fault: test_hooks::Fault) -> Self {
        test_hooks::set_fault(Some(fault));
        FaultGuard
    }

    fn many(faults: Vec<test_hooks::Fault>) -> Self {
        test_hooks::set_faults(faults);
        FaultGuard
    }
}

impl Drop for FaultGuard {
    fn drop(&mut self) {
        test_hooks::set_faults(Vec::new());
    }
}

// ============================================================================
// 提交窗口（P0）：外部编辑器在事务写入期间保存
// ============================================================================

/// 提交窗口用例里外部编辑器换入的新稿（既不是 before 也不是 after）
const EXTERNAL_DRAFT: &str = "外部编辑器在提交窗口里保存的新稿。\n";

/// 提交前钩子守卫：测试结束（含 panic）自动卸载
struct HookGuard;

impl HookGuard {
    fn install(hook: journal_hooks::BeforeCommitHook) -> Self {
        journal_hooks::set_before_commit(Some(hook));
        HookGuard
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        journal_hooks::set_before_commit(None);
    }
}

/// 构造钩子：对 `path` 第 `call_no` 次（1 起，只数 `stage` 这一档）回调时，
/// 把该文件整体换成 `content`（模拟外部编辑器保存）
fn nth_call_swaps(
    path: &Path,
    stage: journal_hooks::Stage,
    call_no: usize,
    content: &str,
) -> journal_hooks::BeforeCommitHook {
    let path = path.to_path_buf();
    let content = content.to_string();
    let seen = Cell::new(0usize);
    Box::new(move |t, s| {
        if *t == path && s == stage {
            let n = seen.get() + 1;
            seen.set(n);
            if n == call_no {
                let _ = std::fs::write(&path, &content);
            }
        }
    })
}

/// 构造钩子：对 `path` 的每一次 `stage` 回调都把该文件整体换成 `content`
/// （模拟外部写者与提交 / 恢复过程反复竞写）
fn every_call_swaps(
    path: &Path,
    stage: journal_hooks::Stage,
    content: &str,
) -> journal_hooks::BeforeCommitHook {
    let path = path.to_path_buf();
    let content = content.to_string();
    Box::new(move |t, s| {
        if *t == path && s == stage {
            let _ = std::fs::write(&path, &content);
        }
    })
}

/// 探测当前文件系统是否支持交换原语（renamex_np(RENAME_SWAP) /
/// renameat2(RENAME_EXCHANGE)）；不支持时交换窗口用例须跳过「换回」断言
fn exchange_supported() -> bool {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "甲").unwrap();
    std::fs::write(&b, "乙").unwrap();
    matches!(story_project_format::atomic::exchange(&a, &b), Ok(true))
}

// ============================================================================
// 事务核心
// ============================================================================

/// 用例 1：正常执行——盘面、记录、版本历史、统计全部正确
#[test]
fn execute_applies_all_matches_and_leaves_full_records() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名住在旧名的巷子里。");
    let f2 = make_fragment(&paths, &sc, "旧名走了。");
    let f3 = make_fragment(&paths, &sc, "雨落旧名。旧名无语。");

    // 写入前快照各片段内容（frontmatter + 正文）
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p1", "旧名", "林中旧友");
    let afters: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), expected_after(&paths, id, &plan)))
        .collect();
    // 造稿（create_fragment）本身已按手写记账：先取基线，再核对替换带来的净增
    let manual_before = stats::summary(&root, 1).today.manual;

    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际: {outcome:?}");
    };
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(
        changed_fragment_ids,
        vec![f1.clone(), f2.clone(), f3.clone()]
    );
    assert_eq!(batch.total_fragments, 3);
    assert_eq!(batch.total_matches, 5, "3 个片段共 5 处命中");
    assert_eq!(batch.written_fragments, 3);
    assert_eq!(batch.kind, BatchKind::Replace);
    assert_eq!(batch.chapters, 1);

    // 盘面每个片段 == 预期 after，frontmatter 字节级不变
    for (id, expected) in &afters {
        let actual = read_frag(&paths, id);
        assert_eq!(actual, *expected, "片段 {id} 内容不符");
        let (_, before) = befores.iter().find(|(i, _)| i == id).unwrap();
        let offset = before.len() - body_of(before).len();
        assert!(
            actual.starts_with(&before[..offset]),
            "片段 {id} 的 frontmatter 必须字节级不变"
        );
    }

    // progress.log 行数 == 3，全部 written
    let lines = progress_lines(&root, &batch.id);
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|l| l.contains("written")));

    // 批次目录三件套齐全；详情逐片段 Written
    assert!(record_files_exist(&root, &batch.id));
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
    assert_eq!(detail.fragments.len(), 3);
    assert!(detail
        .fragments
        .iter()
        .all(|f| f.status == FragmentBatchStatus::Written));

    // 版本历史：每个片段多了一份 == before 的快照
    for (id, before) in &befores {
        let versions = history::list_versions(&paths, id).unwrap();
        assert_eq!(versions.len(), 1, "片段 {id} 应恰好新增一份快照");
        let latest = history::read_version(&paths, id, versions[0].timestamp).unwrap();
        assert_eq!(latest, *before, "快照应是替换前的完整内容");
    }

    // stats：当日 manual 按净增记账
    let expected_words: u32 = befores
        .iter()
        .map(|(id, before)| {
            let after = read_frag(&paths, id);
            let delta = story_ir::count_words(body_of(&after)) as i64
                - story_ir::count_words(body_of(before)) as i64;
            delta.max(0) as u32
        })
        .sum();
    assert!(expected_words > 0, "替换应带来净增字数");
    let summary = stats::summary(&root, 1);
    assert_eq!(
        summary.today.manual,
        manual_before + expected_words,
        "stats 当日 manual 应按替换的净增字数记账"
    );
}

/// 用例 2：部分选择——只改选中的命中，其余一字不动
#[test]
fn partial_selection_only_writes_selected_matches() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let fa = make_fragment(&paths, &sc, "灯亮了。灯灭了。灯又亮了。");
    let fb = make_fragment(&paths, &sc, "灯还亮着。");
    let fb_before = read_frag(&paths, &fb);

    let plan = build_plan(&paths, &root, "p2", "灯", "门");
    let selection = Selection::Matches {
        ids: vec![format!("{fa}#0"), format!("{fa}#2")],
    };
    let outcome = replace_batch::execute(&root, &plan, &selection).unwrap();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![fa.clone()]);
    assert_eq!(batch.total_fragments, 1);
    assert_eq!(batch.total_matches, 2, "只统计被选中的命中");

    // 第 1、3 处被替换，第 2 处原样（正文含尾随换行）
    assert_eq!(
        body_of(&read_frag(&paths, &fa)),
        "门亮了。灯灭了。门又亮了。\n"
    );
    // 未选中命中所在的片段一字不动
    assert_eq!(read_frag(&paths, &fb), fb_before);
    // progress 只有一行（fa）
    let lines = progress_lines(&root, &batch.id);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains(&fa));
}

/// 用例 3：changes == false 的片段全选也不写
#[test]
fn unchanged_fragment_is_never_written() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let fa = make_fragment(&paths, &sc, "雨夜旧名出现。");
    let fb = make_fragment(&paths, &sc, "旧名静坐。");
    let fb_before = read_frag(&paths, &fb);
    let fb_mtime = std::fs::metadata(frag_path(&paths, &fb))
        .unwrap()
        .modified()
        .unwrap();

    // 把 fb 的命中改写为「替换等于原文」→ 该片段 changes == false
    let mut plan = build_plan(&paths, &root, "p3", "旧名", "新名");
    for m in &mut plan.matches {
        if m.fragment_id == fb {
            m.replaced = m.matched.clone();
        }
    }
    for f in &mut plan.fragments {
        if f.fragment_id == fb {
            f.changes = false;
        }
    }
    plan.summary.changed_fragments = 1;
    plan.summary.unchanged_fragments = 1;

    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![fa.clone()]);

    // fb 内容与修改时间都没变（write_verified 会重写文件并碰 mtime，
    // mtime 相等即是「没写过」的证据）
    assert_eq!(read_frag(&paths, &fb), fb_before);
    assert_eq!(
        std::fs::metadata(frag_path(&paths, &fb))
            .unwrap()
            .modified()
            .unwrap(),
        fb_mtime,
        "changes == false 的片段不应被写入"
    );
    // fa 正常替换；progress 只有 fa 一行
    assert!(body_of(&read_frag(&paths, &fa)).contains("新名"));
    let lines = progress_lines(&root, &batch.id);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains(&fa));
}

/// 用例 4：第 2 个片段写入失败——前面已写的被回滚，盘面全部 == before
#[test]
fn fragment_write_failure_rolls_back_everything() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p4", "旧名", "新名");
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("写入失败必须附带批次状态");
    assert_eq!(batch.state, BatchState::RolledBack, "全部回滚，盘面未变");
    assert!(message.contains("回滚"), "消息应说明已回滚: {message}");

    // 盘面三片段全部 == before
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before, "片段 {id} 应保持原样");
    }

    // progress 记录了 written 与 rolledback
    let lines = progress_lines(&root, &batch.id);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("written") && lines[0].contains(&f1));
    assert!(lines[1].contains("rolledback") && lines[1].contains(&f1));

    // 详情：f1 RolledBack，f2/f3 从未写入（Pending），批次终态 RolledBack
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    let statuses: Vec<_> = detail
        .fragments
        .iter()
        .map(|f| (f.fragment_id.clone(), f.status))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (f1.clone(), FragmentBatchStatus::RolledBack),
            (f2.clone(), FragmentBatchStatus::Pending),
            (f3.clone(), FragmentBatchStatus::Pending),
        ]
    );
}

/// 用例 5：回滚也失败 → FailedPartial；随后 recover(Rollback) 回退干净
#[test]
fn failed_rollback_is_recoverable() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p5", "旧名", "新名");
    // 第 2 个片段写入失败，且回滚第 1 个片段也失败
    let _guard = FaultGuard::many(vec![
        test_hooks::Fault::FragmentWrite { nth: 2 },
        test_hooks::Fault::RollbackWrite { nth: 1 },
    ]);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("失败必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert!(
        message.contains("人工恢复"),
        "消息应说明需人工恢复: {message}"
    );

    // 盘面：f1 停在替换后，f2/f3 保持 before
    assert!(body_of(&read_frag(&paths, &f1)).contains("新名"));
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);

    // 详情逐片段如实：f1 Written，f2/f3 Pending；列表消息说明未完成
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Written);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.summary.written_fragments, 1);
    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(list.len(), 1);
    let msg = list[0].message.as_deref().unwrap();
    assert!(
        msg.contains("未完成") && msg.contains("已写入 1 / 3"),
        "{msg}"
    );

    // recover(Rollback) 把它回退干净
    let recovered = replace_batch::recover(&root, &batch.id, RecoverAction::Rollback).unwrap();
    let RecoverOutcome::Recovered {
        batch: recovered_batch,
        changed_fragment_ids,
    } = recovered
    else {
        panic!("期望 Recovered，实际: {recovered:?}");
    };
    assert_eq!(recovered_batch.state, BatchState::RolledBack);
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before, "片段 {id} 应已回退");
    }
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert!(detail
        .fragments
        .iter()
        .all(|f| f.status == FragmentBatchStatus::RolledBack));
}

/// 用例 6：备份失败——零写入、不留批次目录
#[test]
fn snapshot_failure_writes_nothing_and_leaves_no_record() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p6", "旧名", "新名");
    let _guard = FaultGuard::single(test_hooks::Fault::SnapshotWrite);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    assert!(batch.is_none(), "备份失败不应产生批次记录");
    assert!(message.contains("未改动任何片段"), "{message}");
    // 零写入
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before);
    }
    // 不留批次目录
    assert!(
        !batches_root(&root).exists()
            || std::fs::read_dir(batches_root(&root))
                .unwrap()
                .next()
                .is_none(),
        "不应留下半成品批次目录"
    );
}

/// 用例 7：版本历史留底失败——零写入，批次 RolledBack（不留 Applying 残留）
#[test]
fn history_snapshot_failure_writes_nothing() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p7", "旧名", "新名");
    let _guard = FaultGuard::single(test_hooks::Fault::HistorySnapshot { nth: 1 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("留底失败发生在记录建立之后，应附带批次");
    assert_eq!(batch.state, BatchState::RolledBack, "备份未成功不开始写入");
    assert!(message.contains("留底"), "{message}");
    // 零写入
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before);
    }
    // 无任何 written 进度行（Applying 残留不可能：批次已是 RolledBack）
    assert!(progress_lines(&root, &batch.id).is_empty());
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
}

/// 用例 8（场境一）：崩溃被识别，recover(Complete) 续做完成
#[test]
fn crash_is_recognized_and_recover_completes() {
    let CrashFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id,
        befores,
        afters,
    } = crash_project("p8a");
    let [f1, f2, f3] = &frags;

    // 盘面：1、2 == after，3 == before
    assert_eq!(read_frag(&paths, f1), afters[0].1);
    assert_eq!(read_frag(&paths, f2), afters[1].1);
    assert_eq!(read_frag(&paths, f3), befores[2].1);

    // 列表识别为未完成：writtenFragments == 2，消息含「未完成」
    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].state, BatchState::Applying);
    assert_eq!(list[0].written_fragments, 2);
    let msg = list[0].message.as_deref().unwrap();
    assert!(
        msg.contains("未完成") && msg.contains("已写入 2 / 3"),
        "{msg}"
    );

    // 详情逐片段 Written / Written / Pending
    let detail = replace_batch::batch_detail(&root, &batch_id).unwrap();
    let statuses: Vec<_> = detail.fragments.iter().map(|f| f.status).collect();
    assert_eq!(
        statuses,
        vec![
            FragmentBatchStatus::Written,
            FragmentBatchStatus::Written,
            FragmentBatchStatus::Pending,
        ]
    );

    // 续做 → 全部 == after，Applied；本次实际改动只有第 3 个片段
    let recovered = replace_batch::recover(&root, &batch_id, RecoverAction::Complete).unwrap();
    let RecoverOutcome::Recovered {
        batch,
        changed_fragment_ids,
    } = recovered
    else {
        panic!("期望 Recovered，实际: {recovered:?}");
    };
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(changed_fragment_ids, vec![f3.clone()]);
    for (id, after) in &afters {
        assert_eq!(read_frag(&paths, id), *after);
    }
    let detail = replace_batch::batch_detail(&root, &batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
}

/// 用例 8（场境二）：崩溃后 recover(Rollback) 全部回退
#[test]
fn crash_is_recognized_and_recover_rolls_back() {
    let CrashFixture {
        _dir,
        paths,
        root,
        batch_id,
        befores,
        ..
    } = crash_project("p8b");
    let recovered = replace_batch::recover(&root, &batch_id, RecoverAction::Rollback).unwrap();
    let RecoverOutcome::Recovered { batch, .. } = recovered else {
        panic!("期望 Recovered，实际: {recovered:?}");
    };
    assert_eq!(batch.state, BatchState::RolledBack);
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before, "片段 {id} 应回到替换前");
    }
    let detail = replace_batch::batch_detail(&root, &batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
}

/// 用例 9：恢复遇冲突——一处不写，盘面保持原样
#[test]
fn recover_stops_on_conflict_without_writing() {
    let CrashFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id,
        afters,
        ..
    } = crash_project("p9");
    let [f1, f2, f3] = &frags;

    // 手工把第 3 个片段改成别的内容
    mutations::write_fragment_text(&paths, f3, "手改的内容").unwrap();
    let manual = read_frag(&paths, f3);

    let recovered = replace_batch::recover(&root, &batch_id, RecoverAction::Complete).unwrap();
    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("期望 Conflict，实际: {recovered:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, *f3);
    assert!(message.contains("未做任何改动"), "{message}");

    // 盘面一处不变：1、2 仍 == after，3 仍是手改内容
    assert_eq!(read_frag(&paths, f1), afters[0].1);
    assert_eq!(read_frag(&paths, f2), afters[1].1);
    assert_eq!(read_frag(&paths, f3), manual);
}

/// 用例 10：进程重启后撤销——不依赖任何内存状态，全部回到替换前
#[test]
fn undo_restores_everything_after_restart() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p10", "旧名", "新名");
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    let ExecuteOutcome::Applied { batch, .. } = outcome else {
        panic!("期望 Applied");
    };

    // 模拟重启：重新调用入口（不保留任何 execute 的返回值以外的内存状态）
    let undo = replace_batch::undo(&root, &batch.id).unwrap();
    let UndoOutcome::Undone {
        batch: undo_batch,
        undo_batch_id,
        changed_fragment_ids,
    } = undo
    else {
        panic!("期望 Undone，实际: {undo:?}");
    };
    assert_eq!(undo_batch.kind, BatchKind::Undo);
    assert_eq!(undo_batch.state, BatchState::Applied);
    assert_eq!(undo_batch.undoes, Some(batch.id.clone()));
    assert_eq!(changed_fragment_ids, vec![f1.clone(), f2.clone()]);

    // 全部片段 == before
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before);
    }

    // 原批次 Undone + undoneBy；撤销批次 Applied + undoes
    let original = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(original.summary.state, BatchState::Undone);
    assert_eq!(original.summary.undone_by, Some(undo_batch_id.clone()));
    let undo_detail = replace_batch::batch_detail(&root, &undo_batch_id).unwrap();
    assert_eq!(undo_detail.summary.kind, BatchKind::Undo);
    assert_eq!(undo_detail.summary.state, BatchState::Applied);
    assert_eq!(undo_detail.summary.undoes, Some(batch.id.clone()));

    // 历史列表里两笔都在
    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(list.len(), 2);
}

/// 用例 11：替换后继续编辑其中一个片段再撤销 → Conflict，所有片段一处不动
#[test]
fn undo_conflicts_when_fragments_were_edited() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");

    let plan = build_plan(&paths, &root, "p11", "旧名", "新名");
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    let ExecuteOutcome::Applied { batch, .. } = outcome else {
        panic!("期望 Applied");
    };
    let afters: Vec<String> = [&f1, &f2, &f3]
        .iter()
        .map(|id| read_frag(&paths, id))
        .collect();

    // 继续编辑 f2
    mutations::write_fragment_text(&paths, &f2, "旧名被作者改写了。").unwrap();
    let edited = read_frag(&paths, &f2);

    let undo = replace_batch::undo(&root, &batch.id).unwrap();
    let UndoOutcome::Conflict {
        conflicts,
        message,
        changed_fragment_ids,
    } = undo
    else {
        panic!("期望 Conflict，实际: {undo:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, f2);
    assert_eq!(
        conflicts[0].reason, "已继续编辑，与替换结果不一致",
        "冲突原因按契约固定"
    );
    assert!(message.contains("未做任何改动"), "{message}");
    assert!(
        changed_fragment_ids.is_empty(),
        "撤销冲突一处未写，净改动必须为空（前端据此决定刷新与撤销栈重置范围）：{changed_fragment_ids:?}"
    );

    // 所有片段一处不动（包括没被编辑的）
    assert_eq!(read_frag(&paths, &f1), afters[0]);
    assert_eq!(read_frag(&paths, &f2), edited);
    assert_eq!(read_frag(&paths, &f3), afters[2]);
    // 原批次仍是 Applied
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
}

/// 用例 12：两批次的撤销顺序——必须先撤销更晚的；不相交片段可直接撤销较早的
#[test]
fn undo_ordering_between_batches() {
    // 场境 A：批次 2 改了批次 1 的同一片段
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch, sc) = make_scene(&paths, "第一章");
        let fa = make_fragment(&paths, &sc, "旧名在此。");
        let original = read_frag(&paths, &fa);

        let plan1 = build_plan(&paths, &root, "p12a-1", "旧名", "新名");
        let ExecuteOutcome::Applied { batch: b1, .. } =
            replace_batch::execute(&root, &plan1, &Selection::All).unwrap()
        else {
            panic!("期望 Applied");
        };
        // 批次 2 在批次 1 之后构造（指纹对准批次 1 之后的盘面）
        let plan2 = build_plan(&paths, &root, "p12a-2", "新名", "终名");
        let ExecuteOutcome::Applied { batch: b2, .. } =
            replace_batch::execute(&root, &plan2, &Selection::All).unwrap()
        else {
            panic!("期望 Applied");
        };

        // 先撤销批次 1 → Conflict，消息说明先撤销更晚的批次
        let undo = replace_batch::undo(&root, &b1.id).unwrap();
        let UndoOutcome::Conflict { message, .. } = undo else {
            panic!("期望 Conflict，实际: {undo:?}");
        };
        assert!(message.contains("更晚的批次"), "{message}");

        // 先撤销批次 2 再撤销批次 1 → 都成功，盘面回到最初
        let UndoOutcome::Undone { .. } = replace_batch::undo(&root, &b2.id).unwrap() else {
            panic!("撤销批次 2 应成功");
        };
        assert!(body_of(&read_frag(&paths, &fa)).contains("新名"));
        let UndoOutcome::Undone { .. } = replace_batch::undo(&root, &b1.id).unwrap() else {
            panic!("撤销批次 1 应成功");
        };
        assert_eq!(read_frag(&paths, &fa), original, "盘面应回到最初");
    }

    // 场境 B：两批次改的是不相交片段，直接撤销较早的批次可以成功
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch, sc) = make_scene(&paths, "第一章");
        let fa = make_fragment(&paths, &sc, "旧名在此。");
        let fb = make_fragment(&paths, &sc, "灯光熄灭。");

        let plan1 = build_plan(&paths, &root, "p12b-1", "旧名", "新名");
        let ExecuteOutcome::Applied { batch: b1, .. } =
            replace_batch::execute(&root, &plan1, &Selection::All).unwrap()
        else {
            panic!("期望 Applied");
        };
        let plan2 = build_plan(&paths, &root, "p12b-2", "灯光", "烛火");
        let ExecuteOutcome::Applied { batch: _b2, .. } =
            replace_batch::execute(&root, &plan2, &Selection::All).unwrap()
        else {
            panic!("期望 Applied");
        };

        // 直接撤销较早的批次 1：片段内容仍与其 after 一致 → 成功
        let UndoOutcome::Undone { .. } = replace_batch::undo(&root, &b1.id).unwrap() else {
            panic!("不相交片段的直接撤销应成功");
        };
        assert!(body_of(&read_frag(&paths, &fa)).contains("旧名"));
        // 批次 2 的片段不受影响
        assert!(body_of(&read_frag(&paths, &fb)).contains("烛火"));
    }
}

/// 用例 13：撤销批次不能再撤销；RolledBack / Undone 批次不可撤销
#[test]
fn undo_rejects_non_undoable_batches() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    make_fragment(&paths, &sc, "旧名一。");
    make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p13", "旧名", "新名");
    let ExecuteOutcome::Applied { batch, .. } =
        replace_batch::execute(&root, &plan, &Selection::All).unwrap()
    else {
        panic!("期望 Applied");
    };

    // 撤销成功后：撤销批次不可再撤销
    let UndoOutcome::Undone { undo_batch_id, .. } = replace_batch::undo(&root, &batch.id).unwrap()
    else {
        panic!("期望 Undone");
    };
    let err = replace_batch::undo(&root, &undo_batch_id).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("重新执行") || m.contains("重新预览")),
        "撤销批次再撤销应给出指引: {err}"
    );

    // 已撤销（Undone）的批次再撤销 → Config
    let err = replace_batch::undo(&root, &batch.id).unwrap_err();
    assert!(matches!(
        err,
        story_studio_lib::error::StudioError::Config(_)
    ));

    // RolledBack 批次撤销 → Config
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 1 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed {
        batch: Some(rb), ..
    } = outcome
    else {
        panic!("期望 Failed(RolledBack)");
    };
    assert_eq!(rb.state, BatchState::RolledBack);
    let err = replace_batch::undo(&root, &rb.id).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("状态")),
        "{err}"
    );
}

/// 用例 14：撤销写入中途失败 → 撤销批次回滚，盘面全部 == 原 after，原批次仍 Applied
#[test]
fn undo_write_failure_keeps_original_applied() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p14", "旧名", "新名");
    let ExecuteOutcome::Applied { batch, .. } =
        replace_batch::execute(&root, &plan, &Selection::All).unwrap()
    else {
        panic!("期望 Applied");
    };
    let afters: Vec<String> = [&f1, &f2].iter().map(|id| read_frag(&paths, id)).collect();

    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let undo = replace_batch::undo(&root, &batch.id).unwrap();
    drop(_guard);

    let UndoOutcome::Failed {
        batch: undo_batch,
        message,
        ..
    } = undo
    else {
        panic!("期望 Failed，实际: {undo:?}");
    };
    let undo_batch = undo_batch.expect("撤销失败应附带撤销批次状态");
    assert_eq!(undo_batch.state, BatchState::RolledBack);
    assert_eq!(undo_batch.kind, BatchKind::Undo);
    assert!(message.contains("回滚"), "{message}");

    // 盘面全部 == 原 after
    for (id, after) in [&f1, &f2].iter().zip(afters.iter()) {
        assert_eq!(read_frag(&paths, id), *after);
    }

    // 原批次仍 Applied，无 undoneBy
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
    assert_eq!(detail.summary.undone_by, None);
}

/// 用例 15：保留策略——52 笔终态批次只剩 50 笔；Applying 永不清理
#[test]
fn retention_keeps_50_terminal_and_never_prunes_unfinished() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    make_fragment(&paths, &sc, "雨夜一。");
    make_fragment(&paths, &sc, "雨夜二。");

    // 交替替换 雨↔雪，造 52 笔真实终态批次（每笔都会真的改盘面）
    let mut applied_ids = Vec::new();
    for i in 0..52 {
        let (query, replacement) = if i % 2 == 0 {
            ("雨", "雪")
        } else {
            ("雪", "雨")
        };
        let plan = build_plan(&paths, &root, &format!("p15-{i}"), query, replacement);
        let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
        let ExecuteOutcome::Applied { batch, .. } = outcome else {
            panic!("第 {i} 笔期望 Applied，实际: {outcome:?}");
        };
        applied_ids.push(batch.id);
    }
    let list = replace_batch::list_batches(&root).unwrap();
    let applied: Vec<_> = list
        .iter()
        .filter(|s| s.state == BatchState::Applied)
        .collect();
    assert_eq!(applied.len(), 50, "终态批次只保留最近 50 笔");
    // 淘汰的是最旧的两笔
    assert!(!list.iter().any(|s| s.id == applied_ids[0]));
    assert!(!list.iter().any(|s| s.id == applied_ids[1]));
    assert!(list.iter().any(|s| s.id == applied_ids[51]));

    // 再造一笔 Applying（崩溃注入）：不会被清理（i=51 已把内容换回「雨」）
    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth: 1 });
    let plan = build_plan(&paths, &root, "p15-crash", "雨", "雪");
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("期望 Failed");
    };
    assert_eq!(batch.as_ref().unwrap().state, BatchState::Applying);

    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(
        list.iter()
            .filter(|s| s.state == BatchState::Applied)
            .count(),
        50,
        "Applying 的批次不占用也不触发终态清理"
    );
    assert_eq!(
        list.iter()
            .filter(|s| s.state == BatchState::Applying)
            .count(),
        1,
        "Applying 批次必须保留（它是可恢复状态）"
    );
    let crashed_id = batch.map(|b| b.id);
    assert!(list.iter().any(|s| Some(&s.id) == crashed_id.as_ref()));
}

/// 复审缺口 3：把未完成（Applying）批次做成最旧的一笔再触发清理——
/// 它必须还在（若清理把 Applying 也算进可淘汰集合，最旧的它会被最先删掉）
#[test]
fn retention_never_prunes_oldest_unfinished_batch() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    make_fragment(&paths, &sc, "旧名一。"); // 供最旧的崩溃批次
    make_fragment(&paths, &sc, "雨夜一。"); // 供后续交替批次

    // 最旧的一笔：Applying（崩溃注入）
    let crash_plan = build_plan(&paths, &root, "p-ret-crash", "旧名", "新名");
    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth: 1 });
    let outcome = replace_batch::execute(&root, &crash_plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed {
        batch: Some(crashed),
        ..
    } = outcome
    else {
        panic!("期望 Failed");
    };
    assert_eq!(crashed.state, BatchState::Applying);

    // 再造 52 笔终态批次（交替 雨↔雪，触发清理）
    for i in 0..52 {
        let (query, replacement) = if i % 2 == 0 {
            ("雨", "雪")
        } else {
            ("雪", "雨")
        };
        let plan = build_plan(&paths, &root, &format!("p-ret-{i}"), query, replacement);
        let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
        assert!(matches!(outcome, ExecuteOutcome::Applied { .. }));
    }

    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(
        list.iter()
            .filter(|s| s.state == BatchState::Applied)
            .count(),
        50
    );
    // 最旧的 Applying 仍在列表里，且确实比所有留存批次都老
    let crashed_summary = list
        .iter()
        .find(|s| s.id == crashed.id)
        .expect("最旧的 Applying 批次不得被清理");
    assert_eq!(crashed_summary.state, BatchState::Applying);
    assert!(list
        .iter()
        .all(|s| s.created_ms >= crashed_summary.created_ms));
}

/// 列表对损坏记录的容忍：跳过并在消息里说明
#[test]
fn list_batches_skips_corrupt_records_with_note() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    make_fragment(&paths, &sc, "旧名一。");

    let plan = build_plan(&paths, &root, "p-corrupt", "旧名", "新名");
    let ExecuteOutcome::Applied { batch, .. } =
        replace_batch::execute(&root, &plan, &Selection::All).unwrap()
    else {
        panic!("期望 Applied");
    };

    // 造一个损坏的批次记录
    let bad = batches_root(&root).join("b-9999999999999-999");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("manifest.json"), "不是 JSON").unwrap();

    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(list.len(), 1, "损坏记录被跳过，不整体失败");
    let msg = list[0].message.as_deref().unwrap_or("");
    assert!(msg.contains("损坏"), "消息应说明跳过了损坏记录: {msg}");
    assert_eq!(list[0].id, batch.id);
}

/// ID 形态校验与不存在的批次
#[test]
fn batch_detail_and_undo_reject_invalid_ids() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    make_fragment(&paths, &sc, "旧名一。");

    // 防目录穿越：非 b- 前缀 / 含字母的形态一律 Config
    for bad in ["../evil", "b-", "b-abc", "b-../../x", "not-a-batch"] {
        let err = replace_batch::batch_detail(&root, bad).unwrap_err();
        assert!(
            matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("无效")),
            "batch_detail('{bad}') 应拒绝: {err}"
        );
        let err = replace_batch::undo(&root, bad).unwrap_err();
        assert!(matches!(
            err,
            story_studio_lib::error::StudioError::Config(_)
        ));
        let err = replace_batch::recover(&root, bad, RecoverAction::Complete).unwrap_err();
        assert!(matches!(
            err,
            story_studio_lib::error::StudioError::Config(_)
        ));
    }

    // 形态合法但不存在 → NotFound
    let err = replace_batch::batch_detail(&root, "b-9999999999999-777").unwrap_err();
    assert!(matches!(
        err,
        story_studio_lib::error::StudioError::NotFound(_)
    ));
    let err = replace_batch::undo(&root, "b-9999999999999-777").unwrap_err();
    assert!(matches!(
        err,
        story_studio_lib::error::StudioError::NotFound(_)
    ));
    // 终态批次无需恢复
    let plan = build_plan(&paths, &root, "p-terminal", "旧名", "新名");
    let ExecuteOutcome::Applied { batch, .. } =
        replace_batch::execute(&root, &plan, &Selection::All).unwrap()
    else {
        panic!("期望 Applied");
    };
    let err = replace_batch::recover(&root, &batch.id, RecoverAction::Complete).unwrap_err();
    assert!(matches!(
        err,
        story_studio_lib::error::StudioError::Config(_)
    ));
}

// ============================================================================
// 对外入口（计划表 + 四步校验）
// ============================================================================

/// 用例 16：计划表——登记、MAX_PLANS 淘汰、取不到 → Config。
/// 计划表是进程内全局状态：所有用到它的检查必须在一个测试里顺序执行，
/// 否则并行的 #[test] 会互相把对方的计划淘汰掉
fn plan_table_checks() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    make_fragment(&paths, &sc, "旧名一。");

    // 登记 9 笔计划（MAX_PLANS == 8），最早登记的 pt-0 被淘汰
    let plans: Vec<_> = (0..(replace::MAX_PLANS + 1))
        .map(|i| build_plan(&paths, &root, &format!("pt-{i}"), "旧名", "新名"))
        .collect();
    for plan in &plans {
        replace::register_plan(plan.clone());
    }

    let err = replace::execute(&root, "pt-0", &Selection::All).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("重新预览")),
        "被淘汰的计划应报「预览已失效」: {err}"
    );
    let err = replace::execute(&root, "no-such-plan", &Selection::All).unwrap_err();
    assert!(matches!(
        err,
        story_studio_lib::error::StudioError::Config(_)
    ));

    // 最新登记的仍在表里，执行成功
    let outcome = replace::execute(&root, "pt-8", &Selection::All).unwrap();
    assert!(matches!(outcome, ExecuteOutcome::Applied { .. }));
}

/// 用例 17：入口校验——root / book_id / 选择 / 过期（与用例 16 同跑在一个
/// 测试里，见 [`plan_table_checks`] 的说明）
fn entry_validation_checks() {
    // (a) root 不一致 / (b) book_id 不一致 / (c) 未知匹配项 / (d) 空选择
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch, sc) = make_scene(&paths, "第一章");
        make_fragment(&paths, &sc, "旧名一。");

        let mut plan = build_plan(&paths, &root, "pe-a", "旧名", "新名");
        plan.project_root = "/somewhere/else".to_string();
        replace::register_plan(plan.clone());
        let err = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap_err();
        assert!(
            matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("其它项目")),
            "{err}"
        );

        let mut plan = build_plan(&paths, &root, "pe-b", "旧名", "新名");
        plan.book_id = "b_other".to_string();
        replace::register_plan(plan.clone());
        let err = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap_err();
        assert!(
            matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("书目")),
            "{err}"
        );

        let plan = build_plan(&paths, &root, "pe-c", "旧名", "新名");
        replace::register_plan(plan.clone());
        let err = replace::execute(
            &root,
            &plan.plan_id,
            &Selection::Matches {
                ids: vec!["no-such-match".to_string()],
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("未知匹配项")),
            "{err}"
        );
        let err = replace::execute(
            &root,
            &plan.plan_id,
            &Selection::Matches { ids: Vec::new() },
        )
        .unwrap_err();
        assert!(
            matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("没有选中")),
            "{err}"
        );
    }

    // (e) 预览后改了被选中片段的正文 → Stale，一处不写
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch, sc) = make_scene(&paths, "第一章");
        let f1 = make_fragment(&paths, &sc, "旧名一。");
        let f2 = make_fragment(&paths, &sc, "旧名二。");
        let plan = build_plan(&paths, &root, "pe-e", "旧名", "新名");
        replace::register_plan(plan.clone());

        mutations::write_fragment_text(&paths, &f1, "旧名已经变了。").unwrap();
        let edited = read_frag(&paths, &f1);

        let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
        let ExecuteOutcome::Stale {
            changed_fragment_ids,
        } = outcome
        else {
            panic!("期望 Stale，实际: {outcome:?}");
        };
        assert_eq!(changed_fragment_ids, vec![f1.clone()]);
        // 一处不写
        assert_eq!(read_frag(&paths, &f1), edited);
        assert!(
            body_of(&read_frag(&paths, &f2)).contains("旧名"),
            "f2 不应被写入"
        );
    }

    // (f) 改了未被选中的片段 → 不算过期，正常执行
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch, sc) = make_scene(&paths, "第一章");
        let fa = make_fragment(&paths, &sc, "旧名在此。");
        let fb = make_fragment(&paths, &sc, "无关片段，随便改。");
        let plan = build_plan(&paths, &root, "pe-f", "旧名", "新名");
        replace::register_plan(plan.clone());

        mutations::write_fragment_text(&paths, &fb, "无关片段被改了。").unwrap();
        let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
        let ExecuteOutcome::Applied {
            changed_fragment_ids,
            ..
        } = outcome
        else {
            panic!("改无关片段不应导致过期，实际: {outcome:?}");
        };
        assert_eq!(changed_fragment_ids, vec![fa.clone()]);
        assert!(body_of(&read_frag(&paths, &fa)).contains("新名"));
    }

    // (g) 片段被移到别的场景 / (h) 从结构里删掉 → Stale
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch1, sc1) = make_scene(&paths, "第一章");
        let (_ch2, sc2) = make_scene(&paths, "第二章");
        let f1 = make_fragment(&paths, &sc1, "旧名一。");
        let plan = build_plan(&paths, &root, "pe-g", "旧名", "新名");
        replace::register_plan(plan.clone());

        // 移到别的章节的场景
        detach_fragment(&paths, &f1);
        attach_fragment(&paths, &f1, &sc2);
        let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
        let ExecuteOutcome::Stale {
            changed_fragment_ids,
        } = outcome
        else {
            panic!("移动后应过期，实际: {outcome:?}");
        };
        assert_eq!(changed_fragment_ids, vec![f1.clone()]);
        assert!(
            body_of(&read_frag(&paths, &f1)).contains("旧名"),
            "一处不写"
        );

        // 从结构里删掉
        detach_fragment(&paths, &f1);
        let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
        let ExecuteOutcome::Stale {
            changed_fragment_ids,
        } = outcome
        else {
            panic!("删除后应过期，实际: {outcome:?}");
        };
        assert_eq!(changed_fragment_ids, vec![f1.clone()]);
        assert!(
            body_of(&read_frag(&paths, &f1)).contains("旧名"),
            "一处不写"
        );
    }

    // (i) 复审缺口 4：未知匹配项是请求合法性错误，必须在盘面状态校验（过期）
    //     之前拒绝。选择用「合法 ID + 未知 ID」混合、且合法片段已被改动：
    //     入口检查被删时该场景会退化成 Stale（batch::execute 里的同款检查
    //     在 staleness 之后才轮到，纯未知 ID 的场景区分不出两层检查）
    {
        let (dir, paths) = setup_project();
        let root = dir.path().to_path_buf();
        let (_ch, sc) = make_scene(&paths, "第一章");
        let fa = make_fragment(&paths, &sc, "旧名一。");
        let fb = make_fragment(&paths, &sc, "旧名二。");
        let fb_before = read_frag(&paths, &fb);
        let plan = build_plan(&paths, &root, "pe-i", "旧名", "新名");
        replace::register_plan(plan.clone());

        mutations::write_fragment_text(&paths, &fa, "旧名被作者改了。").unwrap();
        let fa_edited = read_frag(&paths, &fa);

        let err = replace::execute(
            &root,
            &plan.plan_id,
            &Selection::Matches {
                ids: vec![format!("{fa}#0"), "ghost#9".to_string()],
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("未知匹配项")),
            "未知匹配项必须先于过期检查被拒: {err}"
        );
        // 一处不写
        assert_eq!(read_frag(&paths, &fa), fa_edited);
        assert_eq!(read_frag(&paths, &fb), fb_before);
    }
}

/// 崩溃现场：3 个片段各 1 处命中，第 2 个写完后进程「崩溃」（盘面停在 Applying）
struct CrashFixture {
    /// 保留临时目录的所有权：解构时丢弃它等于删掉整个测试项目
    _dir: tempfile::TempDir,
    paths: ProjectPaths,
    root: std::path::PathBuf,
    frags: [String; 3],
    batch_id: String,
    befores: Vec<(String, String)>,
    afters: Vec<(String, String)>,
}

fn crash_project(plan_tag: &str) -> CrashFixture {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, plan_tag, "旧名", "新名");
    let afters: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), expected_after(&paths, id, &plan)))
        .collect();
    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("崩溃必须附带批次状态");
    assert_eq!(batch.state, BatchState::Applying);
    CrashFixture {
        _dir: dir,
        paths,
        root,
        frags: [f1, f2, f3],
        batch_id: batch.id,
        befores,
        afters,
    }
}

/// 用例 16 + 17 的入口：计划表检查与入口校验共用进程内计划表，
/// 必须顺序执行（见 [`plan_table_checks`] 的说明）
#[test]
fn entry_plan_table_and_validations() {
    plan_table_checks();
    entry_validation_checks();
}

// ============================================================================
// 复审 P1：撤销闭环的读时推导 + 写时自愈
// ============================================================================

/// 已完成的替换批次现场：2 个片段各 1 处命中，全部替换成功
struct AppliedFixture {
    /// 保留临时目录的所有权：解构时丢弃它等于删掉整个测试项目
    _dir: tempfile::TempDir,
    paths: ProjectPaths,
    root: std::path::PathBuf,
    frags: [String; 2],
    befores: Vec<(String, String)>,
    batch_id: String,
}

fn applied_replace_project(plan_tag: &str) -> AppliedFixture {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, plan_tag, "旧名", "新名");
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    let ExecuteOutcome::Applied { batch, .. } = outcome else {
        panic!("期望 Applied，实际: {outcome:?}");
    };
    AppliedFixture {
        _dir: dir,
        paths,
        root,
        frags: [f1, f2],
        befores,
        batch_id: batch.id,
    }
}

/// P1 (a1)：撤销中途崩溃 → 列表如实反映「撤销未完成」、再次撤销被拒；
/// recover(Complete) 续做后撤销批次闭环，原批次清单在盘上自愈
#[test]
fn undo_crash_reports_unfinished_and_recover_completes_the_original() {
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        befores,
        batch_id: x_id,
    } = applied_replace_project("p-u1");
    let [f1, f2] = &frags;
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    // 撤销第 1 个片段后崩溃：盘面半回退（f1 已回退，f2 仍是替换后）
    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth: 1 });
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);
    let UndoOutcome::Failed { batch: Some(u), .. } = undo else {
        panic!("期望 Failed，实际: {undo:?}");
    };
    assert_eq!(u.state, BatchState::Applying);
    assert_eq!(u.kind, BatchKind::Undo);
    assert_eq!(read_frag(&paths, f1), befores[0].1);
    assert_eq!(read_frag(&paths, f2), afters[1].1);

    // 列表如实反映：X 提示「撤销未完成」，U 处于 Applying
    let list = replace_batch::list_batches(&root).unwrap();
    assert_eq!(list.len(), 2);
    let x = list.iter().find(|s| s.id == x_id).unwrap();
    assert_eq!(x.state, BatchState::Applied);
    let x_msg = x.message.as_deref().unwrap();
    assert!(x_msg.contains("撤销未完成"), "{x_msg}");
    assert_eq!(
        list.iter().find(|s| s.id == u.id).unwrap().state,
        BatchState::Applying
    );

    // 再次撤销被拒：撤销尚未完成，不能对半回退的盘面再发起撤销
    let err = replace_batch::undo(&root, &x_id).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("撤销尚未完成")),
        "{err}"
    );
    // 拒绝路径不改盘面
    assert_eq!(read_frag(&paths, f1), befores[0].1);
    assert_eq!(read_frag(&paths, f2), afters[1].1);

    // recover(Complete)：撤销批次闭环，盘面全部回到替换前，X 清单在盘上自愈
    let recovered = replace_batch::recover(&root, &u.id, RecoverAction::Complete).unwrap();
    let RecoverOutcome::Recovered { batch: done_u, .. } = recovered else {
        panic!("期望 Recovered，实际: {recovered:?}");
    };
    assert_eq!(done_u.state, BatchState::Applied);
    assert_eq!(read_frag(&paths, f1), befores[0].1);
    assert_eq!(read_frag(&paths, f2), befores[1].1);

    // 盘上清单（不只是读时推导）已闭环
    let raw =
        std::fs::read_to_string(batches_root(&root).join(&x_id).join("manifest.json")).unwrap();
    assert!(
        raw.contains("\"state\":\"undone\""),
        "X 清单应自愈为 Undone: {raw}"
    );
    assert!(
        raw.contains(&format!("\"undoneBy\":\"{}\"", done_u.id)),
        "X 清单应记录 undoneBy: {raw}"
    );
    let x_detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(x_detail.summary.state, BatchState::Undone);
    assert_eq!(x_detail.summary.undone_by, Some(done_u.id.clone()));
}

/// P1 (a2)：撤销中途崩溃后 recover(Rollback)——撤销批次回退、原批次仍
/// Applied，且可以再次撤销成功
#[test]
fn undo_crash_recover_rollback_keeps_original_undoable() {
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        befores,
        batch_id: x_id,
    } = applied_replace_project("p-u2");
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth: 1 });
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);
    let UndoOutcome::Failed { batch: Some(u), .. } = undo else {
        panic!("期望 Failed，实际: {undo:?}");
    };

    // recover(Rollback)：把撤销批次回退掉 = 盘面回到替换后的完整状态
    let recovered = replace_batch::recover(&root, &u.id, RecoverAction::Rollback).unwrap();
    let RecoverOutcome::Recovered {
        batch: rolled_u, ..
    } = recovered
    else {
        panic!("期望 Recovered，实际: {recovered:?}");
    };
    assert_eq!(rolled_u.state, BatchState::RolledBack);
    for (id, after) in &afters {
        assert_eq!(
            read_frag(&paths, id),
            *after,
            "回退撤销批次后应回到替换后内容"
        );
    }

    // X 仍 Applied（没有生效的撤销批次指向它），且可再次撤销成功
    let x_detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(x_detail.summary.state, BatchState::Applied);
    assert_eq!(x_detail.summary.undone_by, None);
    let UndoOutcome::Undone { undo_batch_id, .. } = replace_batch::undo(&root, &x_id).unwrap()
    else {
        panic!("X 应可再次撤销");
    };
    assert_ne!(undo_batch_id, rolled_u.id);
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before);
    }
}

/// P1 (b)：撤销收尾清单写失败（手工把 X 清单改回 Applied）→ 读时推导仍
/// 显示 Undone（读路径不写盘）；再次 undo(X) 报「已被撤销」并把清单自愈
#[test]
fn stale_undo_link_is_derived_on_read_and_healed_on_undo() {
    let AppliedFixture {
        _dir,
        paths,
        root,
        befores,
        batch_id: x_id,
        ..
    } = applied_replace_project("p-u3");

    // 一次成功撤销：X 清单 Undone + undoneBy，撤销批次 U Applied
    let UndoOutcome::Undone {
        undo_batch_id: u_id,
        ..
    } = replace_batch::undo(&root, &x_id).unwrap()
    else {
        panic!("期望 Undone");
    };
    // 盘面已回到替换前
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before);
    }

    // 模拟收尾写失败 / 记录回退：手工把 X 的 manifest 改回 Applied
    let manifest_path = batches_root(&root).join(&x_id).join("manifest.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    v["summary"]["state"] = serde_json::json!("applied");
    v["summary"]["undoneBy"] = serde_json::Value::Null;
    std::fs::write(&manifest_path, serde_json::to_string(&v).unwrap()).unwrap();

    // 读路径推导：list_batches 仍把 X 显示为 Undone（且未写盘——盘上清单仍是 applied）
    let list = replace_batch::list_batches(&root).unwrap();
    let x = list.iter().find(|s| s.id == x_id).unwrap();
    assert_eq!(
        x.state,
        BatchState::Undone,
        "Applied 的撤销批次指向 X，应推导为 Undone"
    );
    assert_eq!(x.undone_by, Some(u_id.clone()));
    let raw_before = std::fs::read_to_string(&manifest_path).unwrap();
    assert!(
        raw_before.contains("\"state\":\"applied\""),
        "读路径不应写盘"
    );

    // 再次 undo(X)：Config「该批次已被撤销」，且清单在写闸内自愈
    let err = replace_batch::undo(&root, &x_id).unwrap_err();
    assert!(
        matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("该批次已被撤销")),
        "{err}"
    );
    let raw_after = std::fs::read_to_string(&manifest_path).unwrap();
    assert!(
        raw_after.contains("\"state\":\"undone\""),
        "清单应自愈: {raw_after}"
    );
    assert!(raw_after.contains(&format!("\"undoneBy\":\"{u_id}\"")));
    let x_detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(x_detail.summary.state, BatchState::Undone);
    assert_eq!(x_detail.summary.undone_by, Some(u_id));
}

// ============================================================================
// 复审测试缺口：事务内写前复核 / 回滚不覆盖别处改动
// ============================================================================

/// 缺口 1：事务内写前复核——绕过入口指纹校验直接调 batch::execute，
/// 第 1 个片段在写入前被外部写者改掉 → 中止、零替换写入
/// （变异：删掉 run_transaction 写前 `盘面 == before` 的核对，此测试失败）
#[test]
fn transaction_rechecks_disk_before_each_write() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, "p-recheck", "旧名", "新名");
    let afters: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), expected_after(&paths, id, &plan)))
        .collect();

    let _guard = FaultGuard::single(test_hooks::Fault::TamperBeforeWrite { nth: 1 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("写前盘面被改必须中止，实际: {outcome:?}");
    };
    let batch = batch.expect("中止必须附带批次状态");
    assert_eq!(batch.state, BatchState::RolledBack, "事务没有任何成功写入");
    assert!(message.contains("盘面与计划不一致"), "{message}");

    // 零替换写入：两个片段都不含替换文本；片段 1 保留外部改动（内容以 before 开头
    // 但被追加过，不等于 before 也不等于 after）
    assert!(!body_of(&read_frag(&paths, &f1)).contains("新名"));
    assert!(!body_of(&read_frag(&paths, &f2)).contains("新名"));
    let tampered = read_frag(&paths, &f1);
    assert!(tampered.starts_with(&befores[0].1), "外部改动应保留");
    assert_ne!(tampered, befores[0].1);
    assert_ne!(tampered, afters[0].1);
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
}

/// 缺口 2：回滚不覆盖别处改动——第 1 个片段写入后被外部写者改掉、
/// 第 2 个片段写入失败 → 回滚必须跳过被改过的片段（保留外部改动），
/// 批次 FailedPartial，详情里该片段是 Conflict
/// （变异：删掉回滚前 `盘面 == after` 的核对，此测试失败）
#[test]
fn rollback_skips_externally_tampered_fragment() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-tamper", "旧名", "新名");
    let afters: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), expected_after(&paths, id, &plan)))
        .collect();
    let _guard = FaultGuard::many(vec![
        test_hooks::Fault::TamperAfterWrite { nth: 1 },
        test_hooks::Fault::FragmentWrite { nth: 2 },
    ]);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed {
        batch: Some(batch), ..
    } = outcome
    else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    assert_eq!(batch.state, BatchState::FailedPartial);

    // 被外部改过的片段保持「改后的内容」（不是 before 也不是 after），绝不被回滚覆盖
    let tampered = read_frag(&paths, &f1);
    assert!(
        tampered.starts_with(&afters[0].1),
        "片段 1 应保留写入结果 + 外部改动"
    );
    assert_ne!(tampered, afters[0].1);
    assert_ne!(tampered, befores[0].1);
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);

    // 详情逐片段如实：被外部改过的片段是 Conflict（盘面既非 before 也非 after）
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);
}

// ============================================================================
// P0 复核：入口预检之后换稿 / 恢复期间换稿 / 所选命中无变化
// （全链路 replace::preview → replace::execute，让入口预检真的跑过）
// ============================================================================

/// 全链路计划：真实 preview 计算并登记计划表；执行用 `replace::execute`
/// 走完整入口校验。注意 preview 在返回前的最后一步才登记计划，与紧随其
/// 后的 execute 之间只有纳秒级窗口
fn preview_all(
    root: &std::path::Path,
    query: &str,
    replacement: &str,
) -> replace_engine::ReplacePlan {
    let options = replace_engine::MatchOptions {
        query: query.to_string(),
        replacement: replacement.to_string(),
        case_sensitive: true,
        regex: false,
    };
    replace::preview(root, &options, &replace_engine::ReplaceScope::All).unwrap()
}

/// 没有任何批次记录目录（或目录为空）
fn assert_no_batches(root: &std::path::Path) {
    assert!(
        !batches_root(root).exists()
            || std::fs::read_dir(batches_root(root))
                .unwrap()
                .next()
                .is_none(),
        "不应留下批次记录目录"
    );
}

/// P0-1：入口预检通过之后、事务构造读取之前，第 1 个片段被**同长度**新稿
/// 整体换掉 → 整批 Stale；零写入、无批次记录、无版本历史
#[test]
fn external_swap_after_validation_same_length_is_stale_and_writes_nothing() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "沈清秋在门外。");
    let f2 = make_fragment(&paths, &sc, "屋里也有沈清秋的伞。");
    let f2_before = read_frag(&paths, &f2);

    let plan = preview_all(&root, "沈清秋", "李明月");

    // 同长度新稿（正文 7 字换 7 字）：经典的「肉眼看不出变了」换稿
    let new_draft = "李明月在屋内。";
    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforePrepare {
        nth: 1,
        content: new_draft.to_string(),
    });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);

    // 磁盘逐字节：f1 == 外部新稿（一字节未被覆盖），f2 == 原文
    assert_eq!(read_frag(&paths, &f1), new_draft);
    assert_eq!(read_frag(&paths, &f2), f2_before);
    // 不建批次记录；两片段版本历史都无新增快照
    assert_no_batches(&root);
    assert!(history::list_versions(&paths, &f1).unwrap().is_empty());
    assert!(history::list_versions(&paths, &f2).unwrap().is_empty());
}

/// P0-1：换稿内容长度不同 → 同样整批 Stale、零写入
#[test]
fn external_swap_after_validation_different_length_is_stale() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "沈清秋在门外。");
    let f2 = make_fragment(&paths, &sc, "屋里也有沈清秋的伞。");
    let f1_before = read_frag(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);

    let plan = preview_all(&root, "沈清秋", "李明月");

    let new_draft = "外部写者换进来的新稿，比原稿长得多。";
    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforePrepare {
        nth: 1,
        content: new_draft.to_string(),
    });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    assert_ne!(new_draft, f1_before);
    assert_eq!(read_frag(&paths, &f1), new_draft);
    assert_eq!(read_frag(&paths, &f2), f2_before);
    assert_no_batches(&root);
    assert!(history::list_versions(&paths, &f1).unwrap().is_empty());
    assert!(history::list_versions(&paths, &f2).unwrap().is_empty());
}

/// P0-1：换稿只改 frontmatter（正文分毫不动）也必须整批 Stale；
/// 磁盘保留新 frontmatter，正文未被碰过
#[test]
fn external_swap_after_validation_frontmatter_change_is_stale() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "沈清秋在门外。");
    let f2 = make_fragment(&paths, &sc, "屋里也有沈清秋的伞。");
    let f1_before = read_frag(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);

    let plan = preview_all(&root, "沈清秋", "李明月");

    // 新稿 = 原 frontmatter 里加一行注释，正文部分分毫不动
    let end = f1_before
        .find("\n---")
        .expect("片段应有 frontmatter 结束标记");
    let mut swapped = String::with_capacity(f1_before.len() + 32);
    swapped.push_str(&f1_before[..end]);
    swapped.push_str("\n# 外部写者在预检后改了 frontmatter");
    swapped.push_str(&f1_before[end..]);
    assert_eq!(body_of(&swapped), body_of(&f1_before), "测试前提：正文不变");

    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforePrepare {
        nth: 1,
        content: swapped.clone(),
    });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    // 磁盘保留新 frontmatter（没有被覆盖回旧稿），正文未被碰过
    assert_eq!(read_frag(&paths, &f1), swapped);
    assert_eq!(body_of(&read_frag(&paths, &f1)), body_of(&f1_before));
    assert_eq!(read_frag(&paths, &f2), f2_before);
    assert_no_batches(&root);
    assert!(history::list_versions(&paths, &f1).unwrap().is_empty());
}

/// P0-1：换稿发生在第 2 个片段 → Stale，且第 1 个片段仍是原文
/// （证明 Stale 判定之前零写入）
#[test]
fn external_swap_on_second_fragment_leaves_first_untouched() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "沈清秋在门外。");
    let f2 = make_fragment(&paths, &sc, "屋里也有沈清秋的伞。");
    let f1_before = read_frag(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);

    let plan = preview_all(&root, "沈清秋", "李明月");
    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforePrepare {
        nth: 2,
        content: "另一份新稿。".to_string(),
    });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![f2.clone()]);
    // 第 1 个片段在 Stale 判定之前零写入，仍是原文
    assert_eq!(read_frag(&paths, &f1), f1_before);
    assert_ne!(f2_before, "另一份新稿。");
    assert_eq!(read_frag(&paths, &f2), "另一份新稿。");
    assert_no_batches(&root);
    assert!(history::list_versions(&paths, &f1).unwrap().is_empty());
    assert!(history::list_versions(&paths, &f2).unwrap().is_empty());
}

/// P0-1 补充：入口预检通过之后、事务构造读取之前，第 1 个片段被删掉
/// → 整批 Stale（读不到的片段不得静默跳过）；零写入、无批次记录、无版本历史
#[test]
fn external_removal_after_validation_is_stale_and_writes_nothing() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "沈清秋在门外。");
    let f2 = make_fragment(&paths, &sc, "屋里也有沈清秋的伞。");
    let f1_path = frag_path(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);

    let plan = preview_all(&root, "沈清秋", "李明月");
    let _guard = FaultGuard::single(test_hooks::Fault::RemoveBeforePrepare { nth: 1 });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    // f1 仍不存在（没有任何内容被写回去）；f2 逐字节不变
    assert!(!f1_path.exists(), "f1 应保持不存在");
    assert_eq!(read_frag(&paths, &f2), f2_before);
    assert_no_batches(&root);
    assert!(history::list_versions(&paths, &f1).unwrap().is_empty());
    assert!(history::list_versions(&paths, &f2).unwrap().is_empty());
}

/// P0-1 补充：删第 2 个片段的变体 → Stale，且第 1 个片段不被写
#[test]
fn external_removal_on_second_fragment_leaves_first_untouched() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "沈清秋在门外。");
    let f2 = make_fragment(&paths, &sc, "屋里也有沈清秋的伞。");
    let f1_before = read_frag(&paths, &f1);
    let f2_path = frag_path(&paths, &f2);

    let plan = preview_all(&root, "沈清秋", "李明月");
    let _guard = FaultGuard::single(test_hooks::Fault::RemoveBeforePrepare { nth: 2 });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![f2.clone()]);
    // Stale 判定之前零写入：第 1 个片段仍是原文；第 2 个保持不存在
    assert_eq!(read_frag(&paths, &f1), f1_before);
    assert!(!f2_path.exists(), "f2 应保持不存在");
    assert_no_batches(&root);
    assert!(history::list_versions(&paths, &f1).unwrap().is_empty());
    assert!(history::list_versions(&paths, &f2).unwrap().is_empty());
}

/// 恢复测试现场（全链路）：6 个片段各 1 处命中，execute 在写完第
/// `crash_nth` 个片段后「崩溃」——盘面停在 Applying，记录停在最后一次重写
struct RecoverFixture {
    /// 保留临时目录的所有权：解构时丢弃它等于删掉整个测试项目
    _dir: tempfile::TempDir,
    paths: ProjectPaths,
    root: std::path::PathBuf,
    frags: Vec<String>,
    batch_id: String,
    befores: Vec<(String, String)>,
    afters: Vec<(String, String)>,
}

fn crashed_replace_project(crash_nth: usize) -> RecoverFixture {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let frags: Vec<String> = (1..=6)
        .map(|i| make_fragment(&paths, &sc, &format!("旧名{i}。")))
        .collect();
    let befores: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();
    // after 内容按字面替换直接算出（每片段恰 1 处命中、frontmatter 不含
    // 命中文本），preview 与 execute 之间不留多余的盘面窗口
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| {
            let content = read_frag(&paths, id);
            (id.clone(), content.replace("旧名", "新名"))
        })
        .collect();
    let plan = preview_all(&root, "旧名", "新名");
    assert_eq!(plan.matches.len(), 6, "测试前提：6 个片段各 1 处命中");
    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth: crash_nth });
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("崩溃必须附带批次状态");
    assert_eq!(batch.state, BatchState::Applying);
    RecoverFixture {
        _dir: dir,
        paths,
        root,
        frags,
        batch_id: batch.id,
        befores,
        afters,
    }
}

/// P0-2：续做期间最后一个待写片段被外部换稿 → 停在 Conflict，新稿一字
/// 不动、不留快照；已写片段的 manifest / progress / 盘面一致，批次仍未完成
#[test]
fn recover_complete_stops_on_external_change_without_overwriting() {
    let fx = crashed_replace_project(1);
    // 前提：f1 == after（execute 已写入），f2..f6 == before
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);
    for i in 1..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }

    // 恢复的写入顺序是 f2..f6：第 5 个待写片段 = f6
    let new_draft = "李明月在屋内。";
    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforeRecoverWrite {
        nth: 5,
        content: new_draft.to_string(),
    });
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("期望 Conflict，实际: {recovered:?}");
    };
    assert_eq!(
        conflicts
            .iter()
            .map(|c| c.fragment_id.as_str())
            .collect::<Vec<_>>(),
        vec![fx.frags[5].as_str()],
        "冲突恰为被换稿的片段"
    );
    assert!(
        conflicts[0].reason.contains("恢复期间"),
        "{}",
        conflicts[0].reason
    );
    assert!(message.contains("已续做 4 个片段后停止"), "{message}");
    assert!(
        message.contains("批次仍未完成") && message.contains("再次恢复"),
        "{message}"
    );

    // 磁盘：f6 保留外部新稿（一个字节都没被覆盖），其余 5 个片段 == after
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), new_draft);
    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }

    // 批次状态仍未完成；manifest 的 Written 数 == 盘面 == after 的数量 == 5
    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    let written_manifest = detail
        .fragments
        .iter()
        .filter(|f| f.status == FragmentBatchStatus::Written)
        .count();
    let written_disk = fx
        .frags
        .iter()
        .enumerate()
        .filter(|(i, id)| read_frag(&fx.paths, id) == fx.afters[*i].1)
        .count();
    assert_eq!(written_manifest, 5);
    assert_eq!(written_disk, 5);
    assert_eq!(detail.summary.written_fragments, 5);

    // progress.log 只含真正写过的片段：f1（execute）+ f2..f5（recover）
    let lines = progress_lines(&fx.root, &fx.batch_id);
    assert_eq!(lines.len(), 5);
    for (idx, frag) in fx.frags.iter().take(5).enumerate() {
        assert!(
            lines[idx].contains("written") && lines[idx].contains(frag.as_str()),
            "第 {idx} 行应是 {frag} 的 written 记录: {}",
            lines[idx]
        );
    }

    // 没有给外部新稿留版本历史快照
    assert!(history::list_versions(&fx.paths, &fx.frags[5])
        .unwrap()
        .is_empty());
}

/// P0-2：回退期间最后一个待回退片段被外部换稿 → 停在 Conflict，其余片段
/// 已回退成 before，批次仍未完成
#[test]
fn recover_rollback_stops_on_external_change_without_overwriting() {
    let fx = crashed_replace_project(6);
    // 前提：6 个片段全部写完（盘面 == after），批次停在 Applying
    for i in 0..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }
    assert_eq!(progress_lines(&fx.root, &fx.batch_id).len(), 6);

    let new_draft = "李明月在屋内。";
    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforeRecoverWrite {
        nth: 6,
        content: new_draft.to_string(),
    });
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("期望 Conflict，实际: {recovered:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(
        conflicts[0].reason.contains("恢复期间"),
        "{}",
        conflicts[0].reason
    );
    assert!(message.contains("已回退 5 个片段后停止"), "{message}");
    assert!(
        message.contains("批次仍未完成") && message.contains("再次恢复"),
        "{message}"
    );

    // 磁盘：f1..f5 == before（已回退），f6 == 外部新稿（未被覆盖成 before）
    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), new_draft);

    // 状态仍未完成
    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);

    // progress.log：6 written（execute）+ 5 rolledback（recover），f6 没有回退记录
    let lines = progress_lines(&fx.root, &fx.batch_id);
    assert_eq!(lines.len(), 11);
    assert!(!lines[..6].iter().any(|l| l.contains("rolledback")));
    let rolled = &lines[6..];
    for (idx, frag) in fx.frags.iter().take(5).enumerate() {
        assert!(
            rolled[idx].contains("rolledback") && rolled[idx].contains(frag.as_str()),
            "第 {idx} 条回退记录应是 {frag}: {}",
            rolled[idx]
        );
    }

    // f6 的历史只有 execute 留底的那一份 before，没有给新稿留快照
    let versions = history::list_versions(&fx.paths, &fx.frags[5]).unwrap();
    assert_eq!(versions.len(), 1);
    let latest = history::read_version(&fx.paths, &fx.frags[5], versions[0].timestamp).unwrap();
    assert_eq!(latest, fx.befores[5].1);
}

/// P0-2：恢复写入的第 1 个片段就被换稿 → Conflict，零写入
#[test]
fn recover_conflict_on_first_write_writes_nothing() {
    let fx = crashed_replace_project(1);
    let before_recover: Vec<String> = fx.frags.iter().map(|id| read_frag(&fx.paths, id)).collect();

    // 第 1 个待写片段 = f2
    let new_draft = "李明月在屋内。";
    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforeRecoverWrite {
        nth: 1,
        content: new_draft.to_string(),
    });
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("期望 Conflict，实际: {recovered:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, fx.frags[1]);
    assert!(message.contains("已续做 0 个片段后停止"), "{message}");

    // 零写入：除 f2 保留外部新稿外，其余片段与恢复前完全一致
    for i in 0..6 {
        if i == 1 {
            assert_eq!(read_frag(&fx.paths, &fx.frags[1]), new_draft);
        } else {
            assert_eq!(read_frag(&fx.paths, &fx.frags[i]), before_recover[i]);
        }
    }
    // progress.log 只有 execute 写 f1 的那一行
    let lines = progress_lines(&fx.root, &fx.batch_id);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("written") && lines[0].contains(&fx.frags[0]));
    // f2 没有留下任何版本历史快照
    assert!(history::list_versions(&fx.paths, &fx.frags[1])
        .unwrap()
        .is_empty());
    // 批次仍未完成
    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
}

/// P2-3：选中的命中替换后正文无变化——忽略大小写 Alpha→Alpha，原文
/// `Alpha alpha`，只选第 0 处 → Err，磁盘不变、无批次；选两处 → Applied，
/// 只统计真的改变正文的那 1 处
#[test]
fn selected_matches_with_no_change_are_not_written() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let fa = make_fragment(&paths, &sc, "Alpha alpha");
    let before = read_frag(&paths, &fa);

    // 忽略大小写：真实 preview 算出的两处命中里，第 0 处 Alpha→Alpha 不变
    let options = replace_engine::MatchOptions {
        query: "alpha".to_string(),
        replacement: "Alpha".to_string(),
        case_sensitive: false,
        regex: false,
    };
    let plan = replace::preview(&root, &options, &replace_engine::ReplaceScope::All).unwrap();
    assert_eq!(plan.matches.len(), 2);
    assert_eq!(plan.matches[0].matched, "Alpha");
    assert_eq!(plan.matches[0].replaced, "Alpha");
    assert_eq!(plan.matches[1].matched, "alpha");

    // 只选第 0 处：正文无变化 → Config，磁盘一字不动、无批次记录
    let err = replace::execute(
        &root,
        &plan.plan_id,
        &Selection::Matches {
            ids: vec![format!("{fa}#0")],
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, story_studio_lib::error::StudioError::Config(ref m) if m.contains("无变化")),
        "{err}"
    );
    assert_eq!(read_frag(&paths, &fa), before, "磁盘一字不动");
    assert_no_batches(&root);

    // 选两处：只有第 1 处（alpha → Alpha）真的改变正文
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际: {outcome:?}");
    };
    assert_eq!(batch.total_matches, 1, "只统计替换后正文会变的命中");
    assert_eq!(changed_fragment_ids, vec![fa.clone()]);
    assert_eq!(body_of(&read_frag(&paths, &fa)), "Alpha Alpha\n");
}

// ============================================================================
// 提交窗口 P0：五个写入路径在「写前核对通过之后、落位之前」被外部编辑器
// 换稿时，外部新稿必须一字不动地留在目标位置，我们的内容不得落盘。
// 每条用例同时断言：磁盘字节、版本历史快照内容、批次记录 / manifest、回执。
// ============================================================================

/// 五条路径共用：断言提交冲突的版本历史——外部新稿从未成为任何快照
fn assert_history_keeps_expected_only(
    paths: &ProjectPaths,
    id: &str,
    expected: &str,
    expect_count: usize,
) {
    let versions = history::list_versions(paths, id).unwrap();
    assert_eq!(versions.len(), expect_count, "片段 {id} 的快照数量不符");
    for v in &versions {
        let content = history::read_version(paths, id, v.timestamp).unwrap();
        assert_ne!(content, EXTERNAL_DRAFT, "片段 {id} 的快照绝不能是外部新稿");
    }
    if expect_count == 1 {
        let latest = history::read_version(paths, id, versions[0].timestamp).unwrap();
        assert_eq!(latest, expected, "片段 {id} 的快照应是预期内容");
    }
}

/// 执行路径 · 暂存校验后换稿（第 1 个片段）：外部新稿保留、零落盘、
/// 批次 RolledBack、冲突片段标 Conflict
#[test]
fn execute_swap_after_staged_verify_keeps_external_draft() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-1", "旧名", "新名");
    let hook = nth_call_swaps(
        &frag_path(&paths, &f1),
        journal_hooks::Stage::AfterStagedVerify,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("提交窗口被外部换稿必须失败而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("提交冲突必须附带批次状态");
    assert!(
        message.contains("未覆盖") && message.contains("外部内容已保留"),
        "回执应写明未覆盖且外部内容已保留: {message}"
    );

    // 磁盘逐字节：f1 == 外部新稿，其余 == before
    assert_eq!(read_frag(&paths, &f1), EXTERNAL_DRAFT, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);

    // 记录：f1 Conflict，f2/f3 未写入，批次 RolledBack，与盘面一致
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.summary.written_fragments, 0);

    // 版本历史：f1 只留了 before 的快照，外部新稿没有成为快照
    assert_history_keeps_expected_only(&paths, &f1, &befores[0].1, 1);
    assert!(history::list_versions(&paths, &f2).unwrap().is_empty());
    assert!(history::list_versions(&paths, &f3).unwrap().is_empty());
}

/// 执行路径 · 暂存校验后换稿（第 2 个片段）：f1 已写入但在中止时被回滚回
/// before，f2 保留外部新稿
#[test]
fn execute_swap_after_staged_verify_on_second_fragment() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-2", "旧名", "新名");
    let hook = nth_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::AfterStagedVerify,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("提交窗口被外部换稿必须失败而不是覆盖，实际: {outcome:?}");
    };
    assert!(message.contains("未覆盖"), "回执应写明未覆盖: {message}");
    assert!(
        message.contains("第 2 个片段"),
        "回执应指出是第 2 个片段: {message}"
    );
    let batch = batch.expect("提交冲突必须附带批次状态");

    // 磁盘：f1 被回滚回 before，f2 == 外部新稿，f3 == before
    assert_eq!(read_frag(&paths, &f1), befores[0].1, "已写的 f1 应回滚");
    assert_eq!(read_frag(&paths, &f2), EXTERNAL_DRAFT, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, &f3), befores[2].1);

    // 记录：f1 RolledBack，f2 Conflict，f3 Pending
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::RolledBack);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);

    assert_history_keeps_expected_only(&paths, &f2, &befores[1].1, 1);
}

/// 撤销路径 · 暂存校验后换稿（第 1 个片段）：外部新稿保留，撤销失败，
/// 原批次保持 Applied
#[test]
fn undo_swap_after_staged_verify_keeps_external_draft() {
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id: x_id,
        ..
    } = applied_replace_project("p-cw-u1");
    let [f1, f2] = &frags;
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    let hook = nth_call_swaps(
        &frag_path(&paths, f1),
        journal_hooks::Stage::AfterStagedVerify,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);

    let UndoOutcome::Failed { batch, message, .. } = undo else {
        panic!("提交窗口被外部换稿必须失败而不是覆盖，实际: {undo:?}");
    };
    assert!(
        message.contains("未覆盖"),
        "撤销回执应写明未覆盖: {message}"
    );
    assert!(batch.is_some(), "撤销失败必须附带撤销批次状态");

    // 磁盘：f1 == 外部新稿（不是 before！），f2 未被波及仍是 after
    assert_eq!(read_frag(&paths, f1), EXTERNAL_DRAFT, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, f2), afters[1].1);

    // 原批次保持 Applied（现有语义）
    let detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);

    // f1 的历史：execute 的 before + 撤销留底的 after，绝没有外部新稿
    assert_history_keeps_expected_only(&paths, f1, &afters[0].1, 2);
}

/// 撤销路径 · 暂存校验后换稿（第 2 个片段）：f1 已回写但在中止时被回滚回
/// after，f2 保留外部新稿，原批次保持 Applied
#[test]
fn undo_swap_after_staged_verify_on_second_fragment() {
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id: x_id,
        ..
    } = applied_replace_project("p-cw-u2");
    let [f1, f2] = &frags;
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    let hook = nth_call_swaps(
        &frag_path(&paths, f2),
        journal_hooks::Stage::AfterStagedVerify,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);

    let UndoOutcome::Failed { batch, message, .. } = undo else {
        panic!("提交窗口被外部换稿必须失败而不是覆盖，实际: {undo:?}");
    };
    let batch = batch.expect("撤销失败必须附带撤销批次状态");
    assert_eq!(batch.state, BatchState::RolledBack, "撤销事务应已回滚");
    assert!(message.contains("未覆盖"), "{message}");

    // 磁盘：f1 已被撤销改写又在回滚中回到 after，f2 == 外部新稿
    assert_eq!(
        read_frag(&paths, f1),
        afters[0].1,
        "已回写的 f1 应回滚回 after"
    );
    assert_eq!(read_frag(&paths, f2), EXTERNAL_DRAFT, "外部新稿一字不动");

    // 原批次保持 Applied
    let detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);

    // f2 的历史：execute 的 before + 撤销留底的 after，绝没有外部新稿
    assert_history_keeps_expected_only(&paths, f2, &afters[1].1, 2);
}

/// 自动回滚 · 回滚提交在暂存校验后被换稿（钩子第 2 次回调 = 回滚阶段）：
/// 外部新稿保留，批次 FailedPartial，第 1 个片段 Conflict
#[test]
fn rollback_swap_after_staged_verify_keeps_external_draft() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-r", "旧名", "新名");
    // 钩子第 1 次回调 = f1 的正向提交（放行），第 2 次 = f1 的回滚提交（换稿）
    let hook = nth_call_swaps(
        &frag_path(&paths, &f1),
        journal_hooks::Stage::AfterStagedVerify,
        2,
        EXTERNAL_DRAFT,
    );
    let _hook_guard = HookGuard::install(hook);
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    drop(_hook_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("回滚提交被外部换稿必须失败而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert!(
        message.contains("未覆盖") && message.contains("需人工处理"),
        "回执应写明外部内容已保留、需人工处理: {message}"
    );

    // 磁盘：f1 == 外部新稿（回滚绝不能覆盖它），f2/f3 == before
    assert_eq!(read_frag(&paths, &f1), EXTERNAL_DRAFT, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);

    // 记录：f1 Conflict（盘面既非 before 也非 after），f2/f3 Pending
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::FailedPartial);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);
}

/// 崩溃续做 · 第 6 个片段的续做提交在暂存校验后被换稿：Conflict、外部新稿
/// 保留、前 5 个 == after、批次仍未完成
#[test]
fn recover_complete_swap_after_staged_verify_keeps_external_draft() {
    let fx = crashed_replace_project(1);
    // 前提：f1 == after，f2..f6 == before；续做的写入顺序是 f2..f6
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);

    let hook = nth_call_swaps(
        &frag_path(&fx.paths, &fx.frags[5]),
        journal_hooks::Stage::AfterStagedVerify,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("续做提交被外部换稿必须停在冲突而不是覆盖，实际: {recovered:?}");
    };
    assert_eq!(
        conflicts
            .iter()
            .map(|c| c.fragment_id.as_str())
            .collect::<Vec<_>>(),
        vec![fx.frags[5].as_str()],
        "冲突恰为被换稿的片段"
    );
    assert!(
        message.contains("已续做 4 个片段后停止") && message.contains("批次仍未完成"),
        "{message}"
    );

    // 磁盘：f1..f5 == after，f6 == 外部新稿
    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }
    assert_eq!(
        read_frag(&fx.paths, &fx.frags[5]),
        EXTERNAL_DRAFT,
        "外部新稿一字不动"
    );

    // 批次仍未完成，已写片段的记录与盘面一致
    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    let written = detail
        .fragments
        .iter()
        .filter(|f| f.status == FragmentBatchStatus::Written)
        .count();
    assert_eq!(written, 5);
    assert_eq!(detail.summary.written_fragments, 5);

    // f6 没有把外部新稿留成快照（留底的是恢复开始时的 before）
    assert_history_keeps_expected_only(&fx.paths, &fx.frags[5], &fx.befores[5].1, 1);
}

/// 崩溃回退 · 第 6 个片段的回退提交在暂存校验后被换稿：Conflict、外部新稿
/// 保留、前 5 个 == before、批次仍未完成
#[test]
fn recover_rollback_swap_after_staged_verify_keeps_external_draft() {
    let fx = crashed_replace_project(6);
    // 前提：6 个片段全部写完，回退顺序 f1..f6
    for i in 0..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }

    let hook = nth_call_swaps(
        &frag_path(&fx.paths, &fx.frags[5]),
        journal_hooks::Stage::AfterStagedVerify,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("回退提交被外部换稿必须停在冲突而不是覆盖，实际: {recovered:?}");
    };
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(
        message.contains("已回退 5 个片段后停止") && message.contains("批次仍未完成"),
        "{message}"
    );

    // 磁盘：f1..f5 == before，f6 == 外部新稿
    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), EXTERNAL_DRAFT);

    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);

    // f6 的历史：execute 的 before + 回退留底的 after，绝没有外部新稿
    assert_history_keeps_expected_only(&fx.paths, &fx.frags[5], &fx.befores[5].1, 2);
}

/// 交换窗口用例的门槛：当前文件系统不支持交换原语（`exchange` 返回
/// Ok(false)）时打印说明并跳过「换回」断言——硬链接退路下交换前钩子发生
/// 在核对 preserve 之后，rename 之前落盘的外部写入会被覆盖，这是退路的
/// 已知窗口（macOS APFS 与 Linux 主流文件系统都走交换，不受此限）。
/// 明确打印而非静默通过。
fn require_exchange_support() -> bool {
    if exchange_supported() {
        true
    } else {
        println!(
            "[跳过换回断言] 当前文件系统不支持交换原语（exchange == Ok(false)）：走硬链接退路，\
             交换前钩子窗口内的外部写入会被 rename 覆盖（退路已知窗口）"
        );
        false
    }
}

/// 执行路径 · 交换前换稿（第 2 个片段，关键用例）：证明交换瞬间落进来的
/// 外部版本会被换回目标、我们的内容不落盘
#[test]
fn execute_swap_before_swap_keeps_external_draft() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-s2", "旧名", "新名");
    let hook = nth_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("交换瞬间换入的外部版本必须被换回而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert!(message.contains("未覆盖"), "{message}");

    // 磁盘：f1 回滚为 before，f2 == 外部新稿（外部版本被换回了目标位置），
    // f3 == before；不留任何 .tmp 残渣
    assert_eq!(read_frag(&paths, &f1), befores[0].1);
    assert_eq!(read_frag(&paths, &f2), EXTERNAL_DRAFT, "外部新稿被换回目标");
    assert_eq!(read_frag(&paths, &f3), befores[2].1);
    let leftovers: Vec<_> = std::fs::read_dir(paths.fragments_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let n = name.to_string_lossy();
            n.ends_with(".tmp") || n.ends_with(".displaced") || n.contains(".replace-preserve")
        })
        .collect();
    assert!(leftovers.is_empty(), "不应残留临时文件: {leftovers:?}");

    // 记录：f1 RolledBack，f2 Conflict，f3 Pending；批次 RolledBack
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::RolledBack);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[2].status, FragmentBatchStatus::Pending);

    assert_history_keeps_expected_only(&paths, &f2, &befores[1].1, 1);
}

/// 撤销路径 · 交换前换稿（第 2 个片段）：外部新稿换回目标，原批次仍 Applied
#[test]
fn undo_swap_before_swap_keeps_external_draft() {
    if !require_exchange_support() {
        return;
    }
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id: x_id,
        ..
    } = applied_replace_project("p-cw-us");
    let [f1, f2] = &frags;
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    let hook = nth_call_swaps(
        &frag_path(&paths, f2),
        journal_hooks::Stage::BeforeSwap,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);

    let UndoOutcome::Failed { batch, message, .. } = undo else {
        panic!("交换瞬间换入的外部版本必须被换回而不是覆盖，实际: {undo:?}");
    };
    assert!(batch.is_some());
    assert!(message.contains("未覆盖"), "{message}");

    // 磁盘：f1 已回写又被回滚回 after，f2 == 外部新稿
    assert_eq!(
        read_frag(&paths, f1),
        afters[0].1,
        "已回写的 f1 应回滚回 after"
    );
    assert_eq!(read_frag(&paths, f2), EXTERNAL_DRAFT, "外部新稿被换回目标");

    // 原批次保持 Applied
    let detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);

    assert_history_keeps_expected_only(&paths, f2, &afters[1].1, 2);
}

/// 自动回滚 · 回滚提交在交换前被换稿（钩子第 2 次回调 = 回滚提交）：
/// 外部新稿被换回目标，批次 FailedPartial
#[test]
fn rollback_swap_before_swap_keeps_external_draft() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-rs", "旧名", "新名");
    let hook = nth_call_swaps(
        &frag_path(&paths, &f1),
        journal_hooks::Stage::BeforeSwap,
        2,
        EXTERNAL_DRAFT,
    );
    let _hook_guard = HookGuard::install(hook);
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    drop(_hook_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("回滚提交被外部换稿必须失败而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert!(message.contains("未覆盖"), "{message}");

    // 磁盘：f1 == 外部新稿（被换回目标位置，绝没有被回滚覆盖）
    assert_eq!(read_frag(&paths, &f1), EXTERNAL_DRAFT);
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);

    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
}

/// 崩溃续做 · 第 6 个片段的续做提交在交换前被换稿：外部版本换回目标，
/// 前 5 个 == after，批次仍未完成
#[test]
fn recover_complete_swap_before_swap_keeps_external_draft() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);

    let hook = nth_call_swaps(
        &frag_path(&fx.paths, &fx.frags[5]),
        journal_hooks::Stage::BeforeSwap,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("续做提交被外部换稿必须停在冲突而不是覆盖，实际: {recovered:?}");
    };
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(message.contains("已续做 4 个片段后停止"), "{message}");

    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), EXTERNAL_DRAFT);

    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    assert_history_keeps_expected_only(&fx.paths, &fx.frags[5], &fx.befores[5].1, 1);
}

/// 崩溃回退 · 第 6 个片段的回退提交在交换前被换稿：外部版本换回目标，
/// 前 5 个 == before，批次仍未完成
#[test]
fn recover_rollback_swap_before_swap_keeps_external_draft() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(6);
    for i in 0..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }

    let hook = nth_call_swaps(
        &frag_path(&fx.paths, &fx.frags[5]),
        journal_hooks::Stage::BeforeSwap,
        1,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("回退提交被外部换稿必须停在冲突而不是覆盖，实际: {recovered:?}");
    };
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(message.contains("已回退 5 个片段后停止"), "{message}");

    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), EXTERNAL_DRAFT);

    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    assert_history_keeps_expected_only(&fx.paths, &fx.frags[5], &fx.befores[5].1, 2);
}

// ============================================================================
// 提交窗口 P0：留底之后、暂存之前（ExternalSaveAfterSnapshot 故障注入）
// ============================================================================

/// 执行路径 · 留底后换稿（第 1 个片段）：外部新稿一字不动
#[test]
fn execute_swap_after_history_snapshot_keeps_external_draft() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-h1", "旧名", "新名");
    let _guard = FaultGuard::single(test_hooks::Fault::ExternalSaveAfterSnapshot {
        nth: 1,
        content: EXTERNAL_DRAFT.to_string(),
    });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("提交窗口被外部换稿必须失败而不是覆盖，实际: {outcome:?}");
    };
    assert!(message.contains("未覆盖"), "{message}");
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(read_frag(&paths, &f1), EXTERNAL_DRAFT, "外部新稿一字不动");
    assert_eq!(read_frag(&paths, &f2), befores[1].1);

    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::Conflict);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);

    // 快照是留底时的 before，不是外部新稿
    assert_history_keeps_expected_only(&paths, &f1, &befores[0].1, 1);
}

/// 撤销路径 · 留底后换稿：外部新稿保留，原批次仍 Applied
#[test]
fn undo_swap_after_history_snapshot_keeps_external_draft() {
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id: x_id,
        ..
    } = applied_replace_project("p-cw-uh");
    let [f1, _f2] = &frags;
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    let _guard = FaultGuard::single(test_hooks::Fault::ExternalSaveAfterSnapshot {
        nth: 1,
        content: EXTERNAL_DRAFT.to_string(),
    });
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);

    let UndoOutcome::Failed {
        batch: _, message, ..
    } = undo
    else {
        panic!("提交窗口被外部换稿必须失败而不是覆盖，实际: {undo:?}");
    };
    assert!(message.contains("未覆盖"), "{message}");
    assert_eq!(read_frag(&paths, f1), EXTERNAL_DRAFT, "外部新稿一字不动");

    let detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
    assert_history_keeps_expected_only(&paths, f1, &afters[0].1, 2);
}

/// 崩溃续做 · 第 6 个片段（续做顺序第 5 个待写）在留底后被换稿：Conflict、
/// 外部新稿保留、前 5 个 == after
#[test]
fn recover_complete_swap_after_history_snapshot_keeps_external_draft() {
    let fx = crashed_replace_project(1);
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);

    let _guard = FaultGuard::single(test_hooks::Fault::ExternalSaveAfterSnapshot {
        nth: 5, // 续做顺序：f2,f3,f4,f5,f6 → 第 5 个待写 = f6
        content: EXTERNAL_DRAFT.to_string(),
    });
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("续做提交被外部换稿必须停在冲突而不是覆盖，实际: {recovered:?}");
    };
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(message.contains("已续做 4 个片段后停止"), "{message}");

    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), EXTERNAL_DRAFT);

    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    assert_history_keeps_expected_only(&fx.paths, &fx.frags[5], &fx.befores[5].1, 1);
}

/// 崩溃回退 · 第 6 个片段在留底后被换稿：Conflict、外部新稿保留、
/// 前 5 个 == before
#[test]
fn recover_rollback_swap_after_history_snapshot_keeps_external_draft() {
    let fx = crashed_replace_project(6);
    for i in 0..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }

    let _guard = FaultGuard::single(test_hooks::Fault::ExternalSaveAfterSnapshot {
        nth: 6, // 回退顺序 f1..f6 → 第 6 个 = f6
        content: EXTERNAL_DRAFT.to_string(),
    });
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("回退提交被外部换稿必须停在冲突而不是覆盖，实际: {recovered:?}");
    };
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(message.contains("已回退 5 个片段后停止"), "{message}");

    for i in 0..5 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }
    assert_eq!(read_frag(&fx.paths, &fx.frags[5]), EXTERNAL_DRAFT);

    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    assert_history_keeps_expected_only(&fx.paths, &fx.frags[5], &fx.befores[5].1, 2);
}

// ============================================================================
// 提交窗口 P0：冲突版本可找回（双重竞写）
// ============================================================================

/// 双重竞写：外部写者在「换回」期间又写了一次，导致 3 次换回都没能把
/// displaced 上的未知版本换干净 → 竞写版本必须被保存到
/// `.novelstudio/replace/raced/`，绝不删除未知版本；外部新稿留在目标位置
#[test]
fn raced_external_version_is_preserved_in_raced_dir() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = build_plan(&paths, &root, "p-cw-race", "旧名", "新名");
    // 每一次交换前回调都写入外部新稿：初次交换换入外部版本，随后每次
    // 换回期间又被写一次 → 3 次换回都没能把 displaced 换干净
    let hook = every_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("双重竞写必须报告冲突而不是覆盖，实际: {outcome:?}");
    };
    assert!(message.contains("未覆盖"), "{message}");

    // 外部新稿完整留在目标位置
    assert_eq!(read_frag(&paths, &f1), befores[0].1);
    assert_eq!(read_frag(&paths, &f2), EXTERNAL_DRAFT);

    // 竞写版本被保存到 raced/，内容就是外部新稿
    let raced_dir = root.join(".novelstudio").join("replace").join("raced");
    let entries: Vec<_> = std::fs::read_dir(&raced_dir)
        .expect("raced 目录应存在")
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1, "应恰好保存一份竞写版本");
    let saved = std::fs::read_to_string(entries[0].path()).unwrap();
    assert_eq!(saved, EXTERNAL_DRAFT, "raced 文件的内容应是外部新稿");
    let name = entries[0].file_name().to_string_lossy().to_string();
    assert!(
        name.starts_with(&format!("{f2}.md.")) && name.ends_with(".md"),
        "raced 文件名应为 <片段文件名>.<时间戳>.md: {name}"
    );

    // 回执 message 必须写明较新那份外部版本的保全位置
    assert!(
        message.contains(&entries[0].path().to_string_lossy().to_string()),
        "message 应包含 raced 路径: {message}"
    );

    // 记录：f2 Conflict，批次 RolledBack；重开项目（重读记录 + 扫描 raced）
    // 副本仍可读、内容 == 外部新稿
    let batch = batch.expect("必须附带批次状态");
    assert!(replace::list_batches(&root)
        .unwrap()
        .iter()
        .any(|s| s.id == batch.id));
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Conflict);
    assert_history_keeps_expected_only(&paths, &f2, &befores[1].1, 1);
    let reopened: Vec<_> = std::fs::read_dir(&raced_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(reopened.len(), 1, "重开后 raced 副本仍在");
    assert_eq!(
        std::fs::read(reopened[0].path()).unwrap(),
        EXTERNAL_DRAFT.as_bytes(),
        "重开后副本内容 == 外部新稿"
    );
}

// ============================================================================
// 权威操作目标与净改动回执（P1 × 2 + 边界）
// ============================================================================

/// 本节用例的崩溃现场：3 个片段各 1 处命中，写完第 `nth` 个片段后「崩溃」
/// （盘面停在 Applying，记录停在最后一次成功重写）
struct Crash3 {
    /// 保留临时目录的所有权：解构时丢弃它等于删掉整个测试项目
    _dir: tempfile::TempDir,
    paths: ProjectPaths,
    root: std::path::PathBuf,
    frags: [String; 3],
    batch_id: String,
    befores: Vec<(String, String)>,
    afters: Vec<(String, String)>,
}

fn crashed_after(plan_tag: &str, nth: usize) -> Crash3 {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, plan_tag, "旧名", "新名");
    let afters: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), expected_after(&paths, id, &plan)))
        .collect();
    let _guard = FaultGuard::single(test_hooks::Fault::CrashAfterWrites { nth });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("崩溃必须附带批次状态");
    assert_eq!(batch.state, BatchState::Applying);
    Crash3 {
        _dir: dir,
        paths,
        root,
        frags: [f1, f2, f3],
        batch_id: batch.id,
        befores,
        afters,
    }
}

/// 2a：部分回滚现场的权威操作目标——第 3 个写入失败、第 2 个回滚也失败 →
/// FailedPartial，逐片段 rolledBack / written / pending；
/// actionTargets：complete = [f1, f3]（盘面仍是替换前内容，续做会写它们，
/// 含已回滚片段）、rollback = [f2]（盘面已是替换后内容，回退会写回）、
/// undo = []（未完成批次不可撤销）；回执 changedFragmentIds = [f2]（净改动
/// 恰为仍等于替换后内容的片段）
#[test]
fn action_targets_and_changed_ids_on_failed_partial() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let plan = build_plan(&paths, &root, "p-at-partial", "旧名", "新名");
    let _guard = FaultGuard::many(vec![
        test_hooks::Fault::FragmentWrite { nth: 3 },
        test_hooks::Fault::RollbackWrite { nth: 2 },
    ]);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed {
        batch,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("失败必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert_eq!(
        changed_fragment_ids,
        vec![f2.clone()],
        "净改动 = 仍 == after 的片段"
    );

    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    let statuses: Vec<_> = detail.fragments.iter().map(|f| f.status).collect();
    assert_eq!(
        statuses,
        vec![
            FragmentBatchStatus::RolledBack,
            FragmentBatchStatus::Written,
            FragmentBatchStatus::Pending,
        ]
    );
    assert_eq!(detail.action_targets.undo, Vec::<String>::new());
    assert_eq!(
        detail.action_targets.complete,
        vec![f1.clone(), f3.clone()],
        "续做目标含已回滚片段（盘面仍是替换前内容）"
    );
    assert_eq!(detail.action_targets.rollback, vec![f2.clone()]);
}

/// 2b：执行失败且全部回滚成功 → 回执净改动为空（盘面未变）；
/// 批次 RolledBack 终态的 actionTargets 三个目标都为空
#[test]
fn execute_rollback_all_reports_empty_changed_ids_and_empty_targets() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let _f1 = make_fragment(&paths, &sc, "旧名一。");
    let _f2 = make_fragment(&paths, &sc, "旧名二。");
    let plan = build_plan(&paths, &root, "p-at-rollback", "旧名", "新名");
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed {
        batch,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("失败必须附带批次状态");
    assert_eq!(batch.state, BatchState::RolledBack);
    assert_eq!(
        changed_fragment_ids,
        Vec::<String>::new(),
        "全部回滚 → 净改动为空"
    );

    // RolledBack 终态：undo / complete / rollback 都为空
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert!(detail.action_targets.undo.is_empty());
    assert!(detail.action_targets.complete.is_empty());
    assert!(detail.action_targets.rollback.is_empty());
}

/// 2b：回退中途冲突——3 片段全部写完（崩溃在第 3 个之后），回退时第 2 个
/// 待写片段被外部换稿 → Conflict { conflicts: [f2], changedFragmentIds: [f1] }；
/// f1 已回写为替换前内容，f2 保持外部新稿，f3 未动
#[test]
fn recover_rollback_mid_conflict_changed_ids() {
    let Crash3 {
        _dir,
        paths,
        root,
        frags,
        batch_id,
        befores,
        afters,
    } = crashed_after("p-chg-rollback", 3);
    let [f1, f2, f3] = &frags;

    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforeRecoverWrite {
        nth: 2,
        content: EXTERNAL_DRAFT.to_string(),
    });
    let outcome = replace_batch::recover(&root, &batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);
    let RecoverOutcome::Conflict {
        conflicts,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("期望 Conflict，实际: {outcome:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, *f2);
    assert_eq!(
        changed_fragment_ids,
        vec![f1.clone()],
        "净改动 = 已回写的片段"
    );

    assert_eq!(read_frag(&paths, f1), befores[0].1, "f1 已回写");
    assert_eq!(read_frag(&paths, f2), EXTERNAL_DRAFT, "f2 保持外部新稿");
    assert_eq!(read_frag(&paths, f3), afters[2].1, "f3 未动");
}

/// 2b：续做中途冲突——崩溃在第 1 个片段之后（f1 == after，f2 / f3 ==
/// before），续做时第 2 个待写片段（f3）被外部换稿 →
/// Conflict { conflicts: [f3], changedFragmentIds: [f2] }
#[test]
fn recover_complete_mid_conflict_changed_ids() {
    let Crash3 {
        _dir,
        paths,
        root,
        frags,
        batch_id,
        afters,
        ..
    } = crashed_after("p-chg-complete", 1);
    let [f1, f2, f3] = &frags;

    let _guard = FaultGuard::single(test_hooks::Fault::SwapBeforeRecoverWrite {
        nth: 2,
        content: EXTERNAL_DRAFT.to_string(),
    });
    let outcome = replace_batch::recover(&root, &batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);
    let RecoverOutcome::Conflict {
        conflicts,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("期望 Conflict，实际: {outcome:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, *f3);
    assert_eq!(
        changed_fragment_ids,
        vec![f2.clone()],
        "净改动 = 已补写的片段"
    );

    assert_eq!(read_frag(&paths, f1), afters[0].1, "f1 崩溃前已写入");
    assert_eq!(read_frag(&paths, f2), afters[1].1, "f2 已补写");
    assert_eq!(read_frag(&paths, f3), EXTERNAL_DRAFT, "f3 保持外部新稿");
}

/// 2b：分类阶段就冲突 → 一处不写，净改动为空
#[test]
fn recover_classification_conflict_changed_ids_empty() {
    let Crash3 {
        _dir,
        paths,
        root,
        frags,
        batch_id,
        afters,
        ..
    } = crashed_after("p-chg-classify", 3);
    let [f1, f2, f3] = &frags;

    // 手工把第 3 个片段改成别的内容（分类阶段即冲突）
    mutations::write_fragment_text(&paths, f3, "手改的内容").unwrap();
    let manual = read_frag(&paths, f3);

    let outcome = replace_batch::recover(&root, &batch_id, RecoverAction::Rollback).unwrap();
    let RecoverOutcome::Conflict {
        conflicts,
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("期望 Conflict，实际: {outcome:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, *f3);
    assert_eq!(
        changed_fragment_ids,
        Vec::<String>::new(),
        "分类阶段就停 → 净改动为空"
    );

    // 一处不写
    assert_eq!(read_frag(&paths, f1), afters[0].1);
    assert_eq!(read_frag(&paths, f2), afters[1].1);
    assert_eq!(read_frag(&paths, f3), manual);
}

/// 2b：撤销失败——自动回滚成功 → 净改动为空；回滚也失败 → 净改动恰为
/// 仍等于撤销目标（原批次替换前内容）的片段
#[test]
fn undo_failure_changed_fragment_ids() {
    // (a) 撤销第 2 个片段写入失败、自动回滚成功 → 盘面未变，净改动为空
    let fx = applied_replace_project("p-chg-undo-rollback");
    let afters: Vec<(String, String)> = fx
        .frags
        .iter()
        .map(|id| (id.clone(), read_frag(&fx.paths, id)))
        .collect();
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let undo = replace_batch::undo(&fx.root, &fx.batch_id).unwrap();
    drop(_guard);
    let UndoOutcome::Failed {
        batch,
        changed_fragment_ids,
        ..
    } = undo
    else {
        panic!("期望 Failed，实际: {undo:?}");
    };
    let batch = batch.expect("撤销失败应附带撤销批次状态");
    assert_eq!(batch.state, BatchState::RolledBack);
    assert_eq!(changed_fragment_ids, Vec::<String>::new());
    for (id, after) in &afters {
        assert_eq!(read_frag(&fx.paths, id), *after, "盘面未变");
    }

    // (b) 撤销第 2 个片段写入失败、第 1 个的回滚也失败 → f1 停在撤销目标
    // （原批次替换前内容），净改动恰为 [f1]
    let fx = applied_replace_project("p-chg-undo-partial");
    let befores = fx.befores.clone();
    let afters: Vec<(String, String)> = fx
        .frags
        .iter()
        .map(|id| (id.clone(), read_frag(&fx.paths, id)))
        .collect();
    let _guard = FaultGuard::many(vec![
        test_hooks::Fault::FragmentWrite { nth: 2 },
        test_hooks::Fault::RollbackWrite { nth: 1 },
    ]);
    let undo = replace_batch::undo(&fx.root, &fx.batch_id).unwrap();
    drop(_guard);
    let UndoOutcome::Failed {
        batch,
        changed_fragment_ids,
        ..
    } = undo
    else {
        panic!("期望 Failed，实际: {undo:?}");
    };
    let batch = batch.expect("撤销失败应附带撤销批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert_eq!(
        changed_fragment_ids,
        vec![befores[0].0.clone()],
        "净改动 = 仍 == 撤销目标的片段"
    );
    assert_eq!(
        read_frag(&fx.paths, &befores[0].0),
        befores[0].1,
        "f1 停在替换前内容"
    );
    assert_eq!(read_frag(&fx.paths, &afters[1].0), afters[1].1, "f2 未动");
}

/// 2a：终态批次的权威操作目标——Applied 替换批次 undo = 全部片段、另两个
/// 为空；撤销后原批次 Undone 三个目标都为空，撤销批次（kind Undo 的终态）
/// 三个目标也都为空
#[test]
fn action_targets_on_terminal_batches() {
    let fx = applied_replace_project("p-at-terminal");
    let [f1, f2] = &fx.frags;

    // Applied：undo = 全部片段
    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
    assert_eq!(detail.action_targets.undo, vec![f1.clone(), f2.clone()]);
    assert!(detail.action_targets.complete.is_empty());
    assert!(detail.action_targets.rollback.is_empty());

    // 撤销 → 原批次 Undone：三个目标都为空
    let undo = replace_batch::undo(&fx.root, &fx.batch_id).unwrap();
    let UndoOutcome::Undone { undo_batch_id, .. } = undo else {
        panic!("期望 Undone，实际: {undo:?}");
    };
    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Undone);
    assert!(detail.action_targets.undo.is_empty());
    assert!(detail.action_targets.complete.is_empty());
    assert!(detail.action_targets.rollback.is_empty());

    // 撤销批次本身（kind Undo，终态 Applied）：undo 目标为空（只对替换批次）
    let undo_detail = replace_batch::batch_detail(&fx.root, &undo_batch_id).unwrap();
    assert_eq!(undo_detail.summary.kind, BatchKind::Undo);
    assert_eq!(undo_detail.summary.state, BatchState::Applied);
    assert!(undo_detail.action_targets.undo.is_empty());
    assert!(undo_detail.action_targets.complete.is_empty());
    assert!(undo_detail.action_targets.rollback.is_empty());
}

/// 2a：Conflict 片段不在任何操作目标里——崩溃现场把 f4 改成别的内容，
/// 详情重算后 complete / rollback 都不含它
#[test]
fn action_targets_exclude_conflict_fragments() {
    let fx = crashed_replace_project(2);
    // 前提：f1、f2 == after（已写入），f3..f6 == before
    let ids: Vec<String> = fx.frags.clone();

    // 把 f4 改成别的内容 → 盘面既不是 before 也不是 after
    mutations::write_fragment_text(&fx.paths, &ids[3], "手改的内容").unwrap();

    let detail = replace_batch::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
    let statuses: Vec<_> = detail.fragments.iter().map(|f| f.status).collect();
    assert_eq!(
        statuses,
        vec![
            FragmentBatchStatus::Written,
            FragmentBatchStatus::Written,
            FragmentBatchStatus::Pending,
            FragmentBatchStatus::Conflict,
            FragmentBatchStatus::Pending,
            FragmentBatchStatus::Pending,
        ]
    );
    assert_eq!(detail.action_targets.undo, Vec::<String>::new());
    assert_eq!(
        detail.action_targets.complete,
        vec![ids[2].clone(), ids[4].clone(), ids[5].clone()],
        "冲突片段不在续做目标里"
    );
    assert_eq!(
        detail.action_targets.rollback,
        vec![ids[0].clone(), ids[1].clone()],
        "冲突片段不在回退目标里"
    );
}

/// 撤销冲突的净改动一律为空：即使某个冲突片段已被外部退回替换前内容（看起来
/// "像撤销的结果"），本次调用也一处未写，前端不得据此刷新或保留撤销栈重置标记
#[test]
fn undo_conflict_reports_empty_changed_ids_even_when_fragment_already_reverted() {
    let (dir, paths) = setup_project();
    let root = dir.path();
    let (_chapter, sc) = make_scene(&paths, "撤冲");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<String> = [&f1, &f2, &f3]
        .iter()
        .map(|id| read_frag(&paths, id))
        .collect();

    let plan = build_plan(&paths, root, "p12", "旧名", "新名");
    let ExecuteOutcome::Applied { batch, .. } =
        replace_batch::execute(root, &plan, &Selection::All).unwrap()
    else {
        panic!("期望 Applied")
    };
    let afters: Vec<String> = [&f1, &f2, &f3]
        .iter()
        .map(|id| read_frag(&paths, id))
        .collect();
    // 外部把 f1 退回替换前内容、f2 改成别的：两者都与替换结果不一致
    std::fs::write(frag_path(&paths, &f1), &befores[0]).unwrap();
    std::fs::write(frag_path(&paths, &f2), "作者改写。").unwrap();

    let UndoOutcome::Conflict {
        conflicts,
        changed_fragment_ids,
        ..
    } = replace_batch::undo(root, &batch.id).unwrap()
    else {
        panic!("期望 Conflict")
    };
    let mut ids: Vec<String> = conflicts.iter().map(|c| c.fragment_id.clone()).collect();
    ids.sort();
    assert_eq!(ids, vec![f1.clone(), f2.clone()]);
    assert!(changed_fragment_ids.is_empty(), "{changed_fragment_ids:?}");
    assert_eq!(read_frag(&paths, &f1), befores[0]);
    assert_eq!(read_frag(&paths, &f2), "作者改写。");
    assert_eq!(read_frag(&paths, &f3), afters[2]);
}

// ============================================================================
// 提交窗口 P0：换回失败 / 连续竞写时外部新稿的保全与批次状态
// ============================================================================

/// 全项目内递归找一份字节完全相同的副本（「项目里仍可找回」判定）
fn contains_copy(root: &Path, expected: &[u8]) -> bool {
    fn walk(dir: &Path, expected: &[u8]) -> bool {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                if walk(&p, expected) {
                    return true;
                }
            } else if std::fs::read(&p).unwrap() == expected {
                return true;
            }
        }
        false
    }
    walk(root, expected)
}

/// 外部编辑器的原子保存：写临时文件再 rename（模拟真实编辑器落盘）
fn external_atomic_save(target: &Path, content: &str) {
    let tmp = target.with_extension("external-new");
    std::fs::write(&tmp, content).unwrap();
    std::fs::rename(&tmp, target).unwrap();
}

/// 目录下的暂存 / 留底残渣（Manual 用例里 displaced 原地保留是预期行为，
/// 该断言只用于确认副本已被正常安置的场景）
fn assert_no_swap_leftovers(dir: &Path) {
    let leftovers: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let n = name.to_string_lossy();
            n.ends_with(".tmp") || n.ends_with(".displaced") || n.contains(".replace-preserve")
        })
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(leftovers.is_empty(), "不应残留临时文件: {leftovers:?}");
}

/// 外部新稿甲（P0 换回失败时序里外部编辑器确认写入的那一份）
const EXTERNAL_DRAFT_A: &str = "外部编辑器在提交窗口里保存的新稿甲。\n";

/// P0 时序（走真实 preview → execute）：外部新稿甲在第 1 次交换前原子保存；
/// 准备换回时（第 2 次交换前回调）另一进程把目标文件改名移走 → 换回失败，
/// 新稿甲只在 displaced 里。它必须被放回目标路径（或保全后由 Manual 指明
/// 位置），批次不得宣称「已全部回滚 / 盘面未变」；重开项目仍可在项目内
/// 找回这份稿件
#[test]
fn external_save_survives_restore_error() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    let plan = replace::preview(
        &root,
        &replace_engine::MatchOptions {
            query: "旧名".to_string(),
            replacement: "新名".to_string(),
            case_sensitive: true,
            regex: false,
        },
        &replace_engine::ReplaceScope::All,
    )
    .unwrap();

    let target = frag_path(&paths, &f2);
    let seen = std::rc::Rc::new(Cell::new(0usize));
    let hook_hits = std::rc::Rc::clone(&seen);
    let hook_target = target.clone();
    let hook = Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if *t != hook_target || s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = hook_hits.get() + 1;
        hook_hits.set(n);
        match n {
            1 => external_atomic_save(&hook_target, EXTERNAL_DRAFT_A),
            2 => {
                // 准备换回时目标被改名移走：目标路径不复存在，新稿甲只在
                // displaced 里
                let moved = hook_target.with_extension("moved-away");
                let _ = std::fs::rename(&hook_target, moved);
            }
            _ => {}
        }
    });
    let _guard = HookGuard::install(hook);
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    drop(_guard);

    assert!(seen.get() >= 2, "环境没有进入换回路径");
    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("换回失败必须如实报告而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");

    // 外部新稿甲必须可找回
    assert!(contains_copy(&root, EXTERNAL_DRAFT_A.as_bytes()));
    if message.contains("需人工处理") {
        // 保全分支：批次 FailedPartial，message 含保全路径
        assert_eq!(batch.state, BatchState::FailedPartial);
        let raced_dir = root.join(".novelstudio").join("replace").join("raced");
        let entries: Vec<_> = std::fs::read_dir(&raced_dir)
            .expect("Manual 必须有保全副本")
            .filter_map(|e| e.ok())
            .collect();
        assert!(!entries.is_empty());
        for e in &entries {
            assert!(
                message.contains(&e.path().to_string_lossy().to_string()),
                "message 应包含保全路径: {message}"
            );
        }
    } else {
        // 换回失败且目标缺失 → 外部版本 rename 放回原路径（Conflict）：
        // 批次照常回滚，message 不宣称「盘面未变」
        assert_eq!(batch.state, BatchState::RolledBack);
        assert!(message.contains("未覆盖"), "{message}");
        assert!(!message.contains("盘面未变"), "{message}");
        assert_eq!(
            read_frag(&paths, &f2),
            EXTERNAL_DRAFT_A,
            "外部新稿应被放回目标位置"
        );
        assert_no_swap_leftovers(&paths.fragments_dir());
    }
    // 未被竞写波及的片段保持原样；f2 标 Conflict
    assert_eq!(read_frag(&paths, &f1), befores[0].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Conflict);

    // 项目重开后仍可找回：重读记录并扫描 raced 目录（副本路径可读、
    // 内容 == 外部新稿）
    assert!(replace::list_batches(&root)
        .unwrap()
        .iter()
        .any(|s| s.id == batch.id));
    replace::batch_detail(&root, &batch.id).unwrap();
    if let Ok(raced) = std::fs::read_dir(root.join(".novelstudio").join("replace").join("raced")) {
        for e in raced.filter_map(|e| e.ok()) {
            assert_eq!(
                std::fs::read(e.path()).unwrap(),
                EXTERNAL_DRAFT_A.as_bytes(),
                "raced 副本内容应 == 外部新稿"
            );
        }
    }
}

/// 备份失败时序：raced 路径被普通文件占位 + 「每次 BeforeSwap 都换稿」驱动
/// 3 次换回不收敛 → 走保全分支且保全失败 → displaced 原地保留，Manual，
/// 批次 FailedPartial，message 含 displaced 路径与「需人工处理」；副本仍在
/// 且内容 == 外部新稿
#[test]
fn restore_failure_with_unavailable_raced_dir_reports_manual() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let befores: Vec<(String, String)> = [&f1, &f2]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();

    // raced 路径被普通文件占用 → create_dir_all 必失败 → 保全必失败
    std::fs::create_dir_all(root.join(".novelstudio").join("replace")).unwrap();
    std::fs::write(
        root.join(".novelstudio").join("replace").join("raced"),
        "占位，不是目录",
    )
    .unwrap();

    let plan = build_plan(&paths, &root, "p-cw-raced-file", "旧名", "新名");
    let hook = every_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, message, .. } = outcome else {
        panic!("保全失败必须报 Manual 而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(
        batch.state,
        BatchState::FailedPartial,
        "Manual → FailedPartial"
    );
    assert!(message.contains("需人工处理"), "{message}");

    // displaced 原地保留（fragments 目录下恰一个 .tmp 残渣），副本内容 == 外部新稿
    let displaced: Vec<_> = std::fs::read_dir(paths.fragments_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .map(|e| e.path())
        .collect();
    assert_eq!(displaced.len(), 1, "保全失败时 displaced 必须原地保留");
    assert_eq!(
        std::fs::read_to_string(&displaced[0]).unwrap(),
        EXTERNAL_DRAFT
    );
    assert!(
        message.contains(&displaced[0].to_string_lossy().to_string()),
        "message 应包含 displaced 路径: {message}"
    );
    assert!(contains_copy(&root, EXTERNAL_DRAFT.as_bytes()));

    // f1 已回滚；f2 目标位置 == 外部新稿（最后一次换回把它送回了目标）；
    // 重开项目记录仍可读
    assert_eq!(read_frag(&paths, &f1), befores[0].1);
    assert_eq!(read_frag(&paths, &f2), EXTERNAL_DRAFT);
    assert!(replace::list_batches(&root)
        .unwrap()
        .iter()
        .any(|s| s.id == batch.id));
}

// ============================================================================
// 五条写入路径的 Manual 用例（换回失败时序）：换回前把片段目录切成只读
// （unix）→ 换回必失败、目标仍在 → 外部版本复制保全到 raced → Manual。
// 各路径都让 Manual 落在第一个待写片段上，避免回滚阶段被只读目录连带失败
// ============================================================================

/// 目录只读 / 可写开关（unix；换回失败 = rename 需要目录写权限）
#[cfg(unix)]
fn set_dir_readonly(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(dir).unwrap().permissions();
    perms.set_mode(0o555);
    let _ = std::fs::set_permissions(dir, perms);
}

#[cfg(unix)]
fn set_dir_writable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(dir).unwrap().permissions();
    perms.set_mode(0o755);
    let _ = std::fs::set_permissions(dir, perms);
}

/// 构造换回失败时序的钩子：对 `path` 第 1 次 BeforeSwap 回调时原子保存
/// 外部新稿甲，第 2 次回调（换回前）把 `ro_dir` 切成只读
#[cfg(unix)]
fn manual_restore_failure_hook(path: &Path, ro_dir: &Path) -> journal_hooks::BeforeCommitHook {
    let hook_target = path.to_path_buf();
    let ro_dir = ro_dir.to_path_buf();
    let seen = Cell::new(0usize);
    Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if *t != hook_target || s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = seen.get() + 1;
        seen.set(n);
        if n == 1 {
            external_atomic_save(&hook_target, EXTERNAL_DRAFT_A);
        } else if n == 2 {
            set_dir_readonly(&ro_dir);
        }
    })
}

/// Manual 用例共用：扫描 raced 目录，断言恰好一份副本且内容 == 外部新稿甲
#[cfg(unix)]
fn assert_single_raced_copy(root: &Path) -> std::path::PathBuf {
    let raced_dir = root.join(".novelstudio").join("replace").join("raced");
    let entries: Vec<_> = std::fs::read_dir(&raced_dir)
        .expect("raced 目录应存在")
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1, "应恰好保全一份外部版本");
    assert_eq!(
        std::fs::read_to_string(entries[0].path()).unwrap(),
        EXTERNAL_DRAFT_A
    );
    entries[0].path()
}

/// 五条路径 1 · 正向（第 1 个片段）：换回失败 → 外部版本保全到 raced →
/// Manual；批次 FailedPartial，message 含 raced 路径与「需人工处理」；
/// changedFragmentIds 按盘面 == after 计算（提交已落位 → f1 计入）
#[cfg(unix)]
#[test]
fn execute_manual_on_forward_write_reports_failed_partial() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, "p-cw-manual-w", "旧名", "新名");
    let afters: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), expected_after(&paths, id, &plan)))
        .collect();

    let frags_dir = paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&paths, &f1), &frags_dir);
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let ExecuteOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("换回失败必须报 Manual 而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert!(message.contains("需人工处理"), "{message}");

    let raced = assert_single_raced_copy(&root);
    assert!(
        message.contains(&raced.to_string_lossy().to_string()),
        "message 应包含 raced 路径: {message}"
    );
    // 盘面：f1 == after（提交已落位），f2 / f3 == before
    assert_eq!(read_frag(&paths, &f1), afters[0].1);
    assert_eq!(read_frag(&paths, &f2), befores[1].1);
    assert_eq!(read_frag(&paths, &f3), befores[2].1);
    // changedFragmentIds 按盘面 == after 计算
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    // 该片段 manifest 标 Conflict
    let raw =
        std::fs::read_to_string(batches_root(&root).join(&batch.id).join("manifest.json")).unwrap();
    assert!(raw.contains("\"status\":\"conflict\""), "{raw}");
    // 重开项目仍可找回
    assert!(replace::list_batches(&root)
        .unwrap()
        .iter()
        .any(|s| s.id == batch.id));
    assert!(contains_copy(&root, EXTERNAL_DRAFT_A.as_bytes()));
}

/// 五条路径 2 · 撤销（第 1 个撤销片段）：换回失败 → Manual；撤销批次
/// FailedPartial，原批次仍 Applied；撤销目标 = 原批次 before，f1 盘面已
/// 落位为 before → 计入净改动
#[cfg(unix)]
#[test]
fn undo_manual_reports_failed_partial_with_preserved_path() {
    if !require_exchange_support() {
        return;
    }
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        befores,
        batch_id: x_id,
    } = applied_replace_project("p-cw-manual-u");
    let [f1, f2] = &frags;
    let afters: Vec<(String, String)> = frags
        .iter()
        .map(|id| (id.clone(), read_frag(&paths, id)))
        .collect();

    let frags_dir = paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&paths, f1), &frags_dir);
    let _guard = HookGuard::install(hook);
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let UndoOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = undo
    else {
        panic!("撤销换回失败必须报 Manual 而不是覆盖，实际: {undo:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert!(message.contains("需人工处理"), "{message}");

    let raced = assert_single_raced_copy(&root);
    assert!(
        message.contains(&raced.to_string_lossy().to_string()),
        "message 应包含 raced 路径: {message}"
    );
    // 盘面：f1 == 原批次 before（撤销提交已落位），f2 == after 未动
    assert_eq!(read_frag(&paths, f1), befores[0].1);
    assert_eq!(read_frag(&paths, f2), afters[1].1);
    // 净改动：撤销目标 = 原批次 before；f1 盘面 == 目标 → 计入
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    // 原批次仍 Applied
    let detail = replace_batch::batch_detail(&root, &x_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
    assert!(contains_copy(&root, EXTERNAL_DRAFT_A.as_bytes()));
}

/// 五条路径 3 · 自动回滚（第 1 个片段的回滚提交）：换回失败 → Manual；
/// 批次 FailedPartial，message 含 raced 路径与「需人工处理」；回滚提交已
/// 落位（f1 == before），盘面无 == after 的片段 → 净改动为空
#[cfg(unix)]
#[test]
fn rollback_manual_reports_failed_partial_with_preserved_path() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, "p-cw-manual-rb", "旧名", "新名");

    // 第 2 个片段写入失败 → 自动回滚第 1 个片段。钩子（按 f1 的路径计数）：
    // call 1 = f1 正向提交前（不动）；call 2 = f1 回滚提交前保存外部新稿；
    // call 3 = f1 回滚换回前切只读
    let frags_dir = paths.fragments_dir();
    let hook_target = frag_path(&paths, &f1);
    let seen = Cell::new(0usize);
    let hooked = hook_target.clone();
    let ro_dir = frags_dir.clone();
    let hook = Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if *t != hooked || s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = seen.get() + 1;
        seen.set(n);
        match n {
            2 => external_atomic_save(&hooked, EXTERNAL_DRAFT_A),
            3 => set_dir_readonly(&ro_dir),
            _ => {}
        }
    });
    let _hook_guard = HookGuard::install(hook);
    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    drop(_hook_guard);
    set_dir_writable(&frags_dir);

    let ExecuteOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("回滚换回失败必须报 Manual 而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);
    assert!(message.contains("需人工处理"), "{message}");

    let raced = assert_single_raced_copy(&root);
    assert!(
        message.contains(&raced.to_string_lossy().to_string()),
        "message 应包含 raced 路径: {message}"
    );
    // 盘面：三片段全部 == before（回滚提交已落位，回滚未中断内容本身）
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before, "片段 {id} 应 == before");
    }
    // 净改动：盘面无 == after 的片段 → 空
    assert_eq!(changed_fragment_ids, Vec::<String>::new());
    // f1 manifest 标 Conflict
    let raw =
        std::fs::read_to_string(batches_root(&root).join(&batch.id).join("manifest.json")).unwrap();
    assert!(raw.contains("\"status\":\"conflict\""), "{raw}");
    assert!(contains_copy(&root, EXTERNAL_DRAFT_A.as_bytes()));
}

/// 五条路径 4 · 崩溃续做（第 1 个续做片段）：换回失败 → Manual；
/// RecoverOutcome::Failed，批次仍未完成（Applying）；f2 已落位为 after →
/// 计入净改动（与磁盘差异一致）
#[cfg(unix)]
#[test]
fn recover_complete_manual_keeps_batch_unfinished_with_preserved_path() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    // 前提：f1 == after，f2..f6 == before
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);

    let frags_dir = fx.paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&fx.paths, &fx.frags[1]), &frags_dir);
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let RecoverOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = recovered
    else {
        panic!("续做换回失败必须报 Failed 而不是覆盖，实际: {recovered:?}");
    };
    let batch = batch.expect("失败必须附带批次状态");
    assert_eq!(
        batch.state,
        BatchState::Applying,
        "批次仍未完成（状态不变）"
    );
    assert!(message.contains("需人工处理"), "{message}");
    assert!(message.contains(&fx.frags[1]), "{message}");

    let raced = assert_single_raced_copy(&fx.root);
    assert!(
        message.contains(&raced.to_string_lossy().to_string()),
        "message 应包含 raced 路径: {message}"
    );
    // 盘面：f1、f2 == after（f2 提交已落位），f3..f6 == before
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);
    assert_eq!(read_frag(&fx.paths, &fx.frags[1]), fx.afters[1].1);
    for i in 2..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }
    // 净改动 == 磁盘差异（f2 落位为 after）
    assert_eq!(changed_fragment_ids, vec![fx.frags[1].clone()]);
    assert!(contains_copy(&fx.root, EXTERNAL_DRAFT_A.as_bytes()));
}

/// 五条路径 5 · 崩溃回退（第 1 个回退片段）：换回失败 → Manual；
/// RecoverOutcome::Failed，批次仍未完成（Applying）；f1 已落位为 before →
/// 计入净改动（与磁盘差异一致）
#[cfg(unix)]
#[test]
fn recover_rollback_manual_keeps_batch_unfinished_with_preserved_path() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(3);
    // 前提：f1..f3 == after
    for i in 0..3 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }

    let frags_dir = fx.paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&fx.paths, &fx.frags[0]), &frags_dir);
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let RecoverOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = recovered
    else {
        panic!("回退换回失败必须报 Failed 而不是覆盖，实际: {recovered:?}");
    };
    let batch = batch.expect("失败必须附带批次状态");
    assert_eq!(
        batch.state,
        BatchState::Applying,
        "批次仍未完成（状态不变）"
    );
    assert!(message.contains("需人工处理"), "{message}");
    assert!(message.contains(&fx.frags[0]), "{message}");

    let raced = assert_single_raced_copy(&fx.root);
    assert!(
        message.contains(&raced.to_string_lossy().to_string()),
        "message 应包含 raced 路径: {message}"
    );
    // 盘面：f1 == before（回退提交已落位），f2 / f3 == after，f4..f6 == before
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.befores[0].1);
    assert_eq!(read_frag(&fx.paths, &fx.frags[1]), fx.afters[1].1);
    assert_eq!(read_frag(&fx.paths, &fx.frags[2]), fx.afters[2].1);
    for i in 3..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.befores[i].1);
    }
    // 净改动 == 磁盘差异（f1 落位为 before）
    assert_eq!(changed_fragment_ids, vec![fx.frags[0].clone()]);
    assert!(contains_copy(&fx.root, EXTERNAL_DRAFT_A.as_bytes()));
}

// ============================================================================
// P1：进度日志不可写时失败回执的变更列表不漏报
// ============================================================================

/// 续做：progress.log 被目录占位 → 第 1 个续做片段写入成功后追加日志失败
/// → Failed；changedFragmentIds == 操作前后有差异的片段；重读 batch_detail
/// 的片段状态与盘面一致
#[test]
fn recover_complete_log_error_reports_real_changes() {
    let fx = crashed_replace_project(1);
    // progress.log → 目录占位（与验收脚本同做法）
    let log = batches_root(&fx.root)
        .join(&fx.batch_id)
        .join("progress.log");
    std::fs::rename(&log, log.with_extension("orig")).unwrap();
    std::fs::create_dir(&log).unwrap();

    let before: Vec<String> = fx.frags.iter().map(|id| read_frag(&fx.paths, id)).collect();
    let outcome = replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    let after: Vec<String> = fx.frags.iter().map(|id| read_frag(&fx.paths, id)).collect();

    let RecoverOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("进度日志不可写时应明确报告失败。{outcome:?}")
    };
    let batch = batch.expect("失败必须附带批次状态");
    let actual: Vec<String> = fx
        .frags
        .iter()
        .enumerate()
        .filter(|(i, _)| before[*i] != after[*i])
        .map(|(_, id)| id.clone())
        .collect();
    assert!(!actual.is_empty(), "本用例前提：至少一个片段被写成");
    assert_eq!(
        changed_fragment_ids, actual,
        "失败回执的变更列表须与操作前后文件差异一致"
    );
    assert!(message.contains("进度记录失败"), "{message}");
    assert_eq!(batch.state, BatchState::Applying, "批次仍未完成");

    // 重读详情：片段状态与盘面一致（== after → Written；== before → Pending）
    let detail = replace_batch::batch_detail(&fx.root, &batch.id).unwrap();
    for (i, f) in detail.fragments.iter().enumerate() {
        let expected = if after[i] == fx.afters[i].1 {
            FragmentBatchStatus::Written
        } else if after[i] == fx.befores[i].1 {
            FragmentBatchStatus::Pending
        } else {
            FragmentBatchStatus::Conflict
        };
        assert_eq!(
            f.status, expected,
            "片段 {} 状态应与盘面一致",
            f.fragment_id
        );
    }
}

/// 回退：progress.log 被目录占位 → 第 1 个回退片段写入成功后追加日志失败
/// → Failed；changedFragmentIds == 磁盘差异；片段状态与盘面一致
#[test]
fn recover_rollback_log_error_reports_real_changes() {
    let fx = crashed_replace_project(3);
    let log = batches_root(&fx.root)
        .join(&fx.batch_id)
        .join("progress.log");
    std::fs::rename(&log, log.with_extension("orig")).unwrap();
    std::fs::create_dir(&log).unwrap();

    let before: Vec<String> = fx.frags.iter().map(|id| read_frag(&fx.paths, id)).collect();
    let outcome = replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    let after: Vec<String> = fx.frags.iter().map(|id| read_frag(&fx.paths, id)).collect();

    let RecoverOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("进度日志不可写时应明确报告失败。{outcome:?}")
    };
    let batch = batch.expect("失败必须附带批次状态");
    let actual: Vec<String> = fx
        .frags
        .iter()
        .enumerate()
        .filter(|(i, _)| before[*i] != after[*i])
        .map(|(_, id)| id.clone())
        .collect();
    assert!(!actual.is_empty(), "本用例前提：至少一个片段被写成");
    assert_eq!(
        changed_fragment_ids, actual,
        "失败回执的变更列表须与操作前后文件差异一致"
    );
    assert!(message.contains("进度记录失败"), "{message}");
    assert_eq!(batch.state, BatchState::Applying, "批次仍未完成");

    let detail = replace_batch::batch_detail(&fx.root, &batch.id).unwrap();
    for (i, f) in detail.fragments.iter().enumerate() {
        let expected = if after[i] == fx.afters[i].1 {
            FragmentBatchStatus::Written
        } else if after[i] == fx.befores[i].1 {
            FragmentBatchStatus::Pending
        } else {
            FragmentBatchStatus::Conflict
        };
        assert_eq!(
            f.status, expected,
            "片段 {} 状态应与盘面一致",
            f.fragment_id
        );
    }
}

/// 正向执行：首次提交前钩子把 progress.log 占成目录 → 第 1 个片段写入后
/// 追加日志失败 → 自动回滚 → 批次 RolledBack，盘面 == before，净改动为空；
/// 片段状态与盘面一致
#[test]
fn execute_append_progress_failure_rolls_back_and_reports_empty_changes() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");
    let befores: Vec<(String, String)> = [&f1, &f2, &f3]
        .iter()
        .map(|id| ((*id).clone(), read_frag(&paths, id)))
        .collect();
    let plan = build_plan(&paths, &root, "p-log-fail", "旧名", "新名");

    // 钩子：第 1 次提交前回调时批次记录目录已建好（manifest 已写），
    // progress.log 尚未创建——把它占成目录，让首次追加失败
    let batches = batches_root(&root);
    let seen = Cell::new(0usize);
    let _guard = HookGuard::install(Box::new(move |_t, s| {
        if s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = seen.get() + 1;
        seen.set(n);
        if n == 1 {
            for entry in std::fs::read_dir(&batches).unwrap().flatten() {
                let d = entry.path();
                if d.join("manifest.json").exists() && !d.join("progress.log").exists() {
                    std::fs::create_dir(d.join("progress.log")).unwrap();
                    break;
                }
            }
        }
    }));
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed {
        batch,
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    let batch = batch.expect("失败必须附带批次状态");
    assert_eq!(batch.state, BatchState::RolledBack, "已写入片段应回滚干净");
    assert!(message.contains("进度"), "{message}");
    // 盘面 == before（回滚干净）→ 净改动为空
    for (id, before) in &befores {
        assert_eq!(read_frag(&paths, id), *before, "片段 {id} 应保持原样");
    }
    assert_eq!(changed_fragment_ids, Vec::<String>::new());
    // 重读详情：片段状态与盘面一致
    let detail = replace_batch::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.state, BatchState::RolledBack);
    assert_eq!(detail.fragments[0].status, FragmentBatchStatus::RolledBack);
    assert_eq!(detail.fragments[1].status, FragmentBatchStatus::Pending);
}

// ============================================================================
// 测试缝后端（ReplaceWithBackup）：在 macOS/Linux 上验证 Windows 语义——
// displaced 路径每次都变、旧 displaced 被消耗，换回循环必须按每次返回的
// displaced 继续。三个时序的结局与 unix 交换路径完全一致（任意平台可跑）
// ============================================================================

struct SwapBackendGuard;

impl SwapBackendGuard {
    fn install() -> Self {
        story_project_format::atomic::test_hooks::set_swap_backend(Some(
            story_project_format::atomic::test_hooks::SwapBackend::ReplaceWithBackup,
        ));
        SwapBackendGuard
    }
}

impl Drop for SwapBackendGuard {
    fn drop(&mut self) {
        story_project_format::atomic::test_hooks::set_swap_backend(None);
    }
}

/// 测试缝后端 · 单次换稿：外部新稿回到目标位置，
/// Conflict { found = 外部内容, preserved: None }，残渣清理干净
#[test]
fn seam_backend_single_external_save_matches_unix_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let target = root.join("frag.md");
    std::fs::write(&target, "旧稿").unwrap();

    let _backend = SwapBackendGuard::install();
    let seen = Cell::new(0usize);
    let hooked = target.clone();
    let _guard = HookGuard::install(Box::new(move |_t, s| {
        if s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = seen.get() + 1;
        seen.set(n);
        if n == 1 {
            let _ = std::fs::write(&hooked, "外部新稿甲");
        }
    }));
    let outcome = journal::commit_verified(&root, "cw_seam", &target, "新稿", "旧稿").unwrap();
    drop(_guard);
    drop(_backend);

    assert_eq!(
        outcome,
        journal::CommitOutcome::Conflict {
            found: Some("外部新稿甲".to_string()),
            preserved: None,
        }
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "外部新稿甲");
    assert_no_swap_leftovers(&root);
}

/// 测试缝后端 · 连续两份不同换稿：甲回到目标、乙保全到 raced，
/// Conflict { found = 乙, preserved = raced 路径 }；旧 displaced 全部被
/// 消耗、残渣清理干净（换回循环按每次返回的新 displaced 继续）
#[test]
fn seam_backend_two_distinct_saves_both_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let target = root.join("frag.md");
    std::fs::write(&target, "旧稿").unwrap();

    let _backend = SwapBackendGuard::install();
    let seen = Cell::new(0usize);
    let hooked = target.clone();
    let _guard = HookGuard::install(Box::new(move |_t, s| {
        if s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = seen.get() + 1;
        seen.set(n);
        match n {
            1 => {
                let _ = std::fs::write(&hooked, "外部新稿甲");
            }
            2 => {
                let _ = std::fs::write(&hooked, "外部新稿乙");
            }
            _ => {}
        }
    }));
    let outcome = journal::commit_verified(&root, "cw_seam2", &target, "新稿", "旧稿").unwrap();
    drop(_guard);
    drop(_backend);

    let journal::CommitOutcome::Conflict { found, preserved } = outcome else {
        panic!("连续竞写应保全第二份并报 Conflict，实际: {outcome:?}");
    };
    let raced = preserved.expect("第二份竞写版本必须被保全");
    assert!(
        raced.starts_with(root.join(".novelstudio").join("replace").join("raced")),
        "preserved 应是 raced 路径: {raced:?}"
    );
    assert_eq!(std::fs::read_to_string(&raced).unwrap(), "外部新稿乙");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "外部新稿甲",
        "第一次换入的外部新稿应留在目标位置"
    );
    assert_eq!(found.as_deref(), Some("外部新稿乙"));
    assert_no_swap_leftovers(&root);
    let raced_entries: Vec<_> =
        std::fs::read_dir(root.join(".novelstudio").join("replace").join("raced"))
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
    assert_eq!(raced_entries.len(), 1, "raced 目录应恰有一份副本");
}

/// 测试缝后端 · 换回失败（目标被移走）：外部新稿放回原位置，
/// Conflict { found = 外部内容, preserved: None }，残渣清理干净
#[test]
fn seam_backend_restore_failure_with_missing_target_matches_unix_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let target = root.join("frag.md");
    std::fs::write(&target, "旧稿").unwrap();

    let _backend = SwapBackendGuard::install();
    let seen = Cell::new(0usize);
    let hooked = target.clone();
    let _guard = HookGuard::install(Box::new(move |_t, s| {
        if s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = seen.get() + 1;
        seen.set(n);
        match n {
            1 => {
                let _ = std::fs::write(&hooked, "外部新稿甲");
            }
            2 => {
                let moved = hooked.with_extension("moved-away");
                let _ = std::fs::rename(&hooked, moved);
            }
            _ => {}
        }
    }));
    let outcome = journal::commit_verified(&root, "cw_seam3", &target, "新稿", "旧稿").unwrap();
    drop(_guard);
    drop(_backend);

    assert_eq!(
        outcome,
        journal::CommitOutcome::Conflict {
            found: Some("外部新稿甲".to_string()),
            preserved: None,
        }
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "外部新稿甲");
    assert_no_swap_leftovers(&root);
}

// ============================================================================
// 外部稿件副本的持久化记录（preservedCopies）：重开项目后可从历史定位副本
// ============================================================================

/// Conflict 带副本（副本已保全）的人工处理提示（与实现的文案一字不差）
const COPY_NOTE_CONFLICT: &str =
    "提交窗口里被外部保存的稿件（较新一份），未覆盖，请人工核对后决定保留哪一份";

/// Manual（换回失败）的人工处理提示（与实现的文案一字不差）
const COPY_NOTE_MANUAL: &str =
    "换回失败，外部稿件未覆盖，已保全；请人工核对目标位置与副本后决定保留哪一份";

/// 副本记录的共同断言：盘上内容仍可读（相对路径直接定位）、清单 JSON 含
/// 相对路径与 preservedCopies 键、列表行与详情都带片段 / 路径 / 文案、
/// 行 JSON 的键名为 preservedCopies
fn assert_copy_recorded(
    root: &Path,
    batch_id: &str,
    fragment_id: &str,
    rel_path: &Path,
    content: &str,
    note: &str,
) {
    let rel = rel_path.to_string_lossy().to_string();
    // 磁盘上副本内容仍可读：按记录的相对路径在项目根下直接定位
    let copy = root.join(rel_path);
    assert_eq!(
        std::fs::read_to_string(&copy)
            .unwrap_or_else(|e| panic!("副本应能按相对路径定位（{}）: {e}", copy.display())),
        content,
        "副本内容应是外部稿"
    );
    // 清单 JSON 含相对路径与 preservedCopies 键
    let raw =
        std::fs::read_to_string(batches_root(root).join(batch_id).join("manifest.json")).unwrap();
    assert!(
        raw.contains(&rel),
        "manifest.json 应含副本相对路径 {rel}: {raw}"
    );
    assert!(
        raw.contains("preservedCopies"),
        "manifest.json 应含 preservedCopies 键: {raw}"
    );
    // list_batches 行（从盘读）与 batch_detail 都带
    let row = replace::list_batches(root)
        .unwrap()
        .into_iter()
        .find(|s| s.id == batch_id)
        .unwrap_or_else(|| panic!("历史列表应含批次 {batch_id}"));
    assert_eq!(row.preserved_copies.len(), 1, "列表行应恰好一条副本记录");
    assert_eq!(row.preserved_copies[0].fragment_id, fragment_id);
    assert_eq!(row.preserved_copies[0].path, rel, "路径应为相对项目根");
    assert_eq!(
        row.preserved_copies[0].note, note,
        "文案应指明来历与人工处理"
    );
    let detail = replace::batch_detail(root, batch_id).unwrap();
    assert_eq!(detail.summary.preserved_copies, row.preserved_copies);
    // JSON 键名为 preservedCopies（前端对接字段）
    let json = serde_json::to_string(&row).unwrap();
    assert!(
        json.contains("\"preservedCopies\""),
        "行 JSON 应含 preservedCopies 键: {json}"
    );
    let json = serde_json::to_string(&detail).unwrap();
    assert!(
        json.contains("\"preservedCopies\""),
        "详情 JSON 应含 preservedCopies 键: {json}"
    );
}

/// raced 目录里实际保全的文件（相对项目根的路径；断言恰好一份）
fn raced_copy_rel(root: &Path) -> std::path::PathBuf {
    let raced_dir = root.join(".novelstudio").join("replace").join("raced");
    let entries: Vec<_> = std::fs::read_dir(&raced_dir)
        .expect("raced 目录应存在")
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1, "应恰好保全一份副本");
    entries[0].path().strip_prefix(root).unwrap().to_path_buf()
}

/// 正向写 Conflict 带副本（连续两份竞写）：较新一份外部版本保全到 raced/，
/// 已写片段全部回滚；列表行与详情都带 preservedCopies，路径 == 实际 raced
/// 文件（相对项目根），文案指明「未覆盖、请人工核对」
#[test]
fn forward_conflict_preserved_copy_recorded_in_history() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let _f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p-preserve-cw", "旧名", "新名");
    let hook = every_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("双重竞写必须报告冲突而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::RolledBack, "已写片段应全部回滚");

    // 回执 batch 也带记录
    let rel = raced_copy_rel(&root);
    assert_eq!(batch.preserved_copies.len(), 1, "回执应带一条副本记录");
    assert_eq!(batch.preserved_copies[0].fragment_id, f2);
    assert_eq!(
        batch.preserved_copies[0].path,
        rel.to_string_lossy().to_string()
    );
    assert_eq!(batch.preserved_copies[0].note, COPY_NOTE_CONFLICT);
    assert_copy_recorded(
        &root,
        &batch.id,
        &f2,
        &rel,
        EXTERNAL_DRAFT,
        COPY_NOTE_CONFLICT,
    );
}

/// 正向写 Manual（保全目录可用）：外部新稿保全到 raced/，批次
/// FailedPartial；记录进清单，文案指明「换回失败、已保全、请人工核对」
#[cfg(unix)]
#[test]
fn forward_manual_preserved_copy_recorded_in_history() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let _f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p-preserve-manual-w", "旧名", "新名");
    let frags_dir = paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&paths, &f1), &frags_dir);
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("换回失败必须报 Manual 而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(
        batch.state,
        BatchState::FailedPartial,
        "Manual → FailedPartial"
    );

    let raced = assert_single_raced_copy(&root);
    let rel = raced.strip_prefix(&root).unwrap().to_path_buf();
    assert_eq!(batch.preserved_copies[0].note, COPY_NOTE_MANUAL);
    assert_copy_recorded(
        &root,
        &batch.id,
        &f1,
        &rel,
        EXTERNAL_DRAFT_A,
        COPY_NOTE_MANUAL,
    );
}

/// 保全目录不可用：副本（displaced）留在片段目录的 `.tmp`，记录的路径指向
/// 它且文件内容 == 外部稿；批次 FailedPartial
#[test]
fn fallback_tmp_copy_recorded_when_raced_dir_unavailable() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let _f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");

    // raced 路径被普通文件占用 → 保全必失败 → displaced 原地保留
    std::fs::create_dir_all(root.join(".novelstudio").join("replace")).unwrap();
    std::fs::write(
        root.join(".novelstudio").join("replace").join("raced"),
        "占位，不是目录",
    )
    .unwrap();

    let plan = build_plan(&paths, &root, "p-preserve-tmp", "旧名", "新名");
    let hook = every_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("保全失败必须报 Manual 而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);

    // 副本留在片段目录的 .tmp，内容 == 外部稿
    let displaced: Vec<_> = std::fs::read_dir(paths.fragments_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .map(|e| e.path())
        .collect();
    assert_eq!(displaced.len(), 1, "displaced 必须原地保留");
    assert_eq!(
        std::fs::read_to_string(&displaced[0]).unwrap(),
        EXTERNAL_DRAFT
    );
    let rel = displaced[0].strip_prefix(&root).unwrap().to_path_buf();
    assert_copy_recorded(
        &root,
        &batch.id,
        &f2,
        &rel,
        EXTERNAL_DRAFT,
        COPY_NOTE_MANUAL,
    );
}

/// 恢复 · 续做遇 Manual：保全下来的副本记进原批次清单（不是新批次），
/// batch_detail 可见；批次保持未完成
#[cfg(unix)]
#[test]
fn recover_complete_manual_copy_recorded_in_original_batch() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    // 前提：f1 == after，f2..f6 == before
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);

    // 续做顺序 f2..f6：第 1 个待写片段（f2）提交时换回失败 → Manual + raced 副本
    let frags_dir = fx.paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&fx.paths, &fx.frags[1]), &frags_dir);
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let RecoverOutcome::Failed { batch, message, .. } = recovered else {
        panic!("续做遇换回失败必须报 Manual，实际: {recovered:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::Applying, "批次保持未完成");
    assert!(message.contains("需人工处理"), "{message}");
    assert!(message.contains("恢复中止"), "{message}");

    let raced = assert_single_raced_copy(&fx.root);
    let rel = raced.strip_prefix(&fx.root).unwrap().to_path_buf();
    // 记录在原批次（fx.batch_id）的清单里；回执 batch 也带
    assert_eq!(batch.preserved_copies[0].fragment_id, fx.frags[1]);
    assert_eq!(batch.preserved_copies[0].note, COPY_NOTE_MANUAL);
    assert_copy_recorded(
        &fx.root,
        &fx.batch_id,
        &fx.frags[1],
        &rel,
        EXTERNAL_DRAFT_A,
        COPY_NOTE_MANUAL,
    );
}

/// 恢复 · 回退遇 Conflict 带副本（双重竞写）：竞写版本保全到 raced/，
/// 记进原批次清单，batch_detail 可见；批次保持未完成
#[test]
fn recover_rollback_conflict_copy_recorded_in_original_batch() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(6);
    for i in 0..6 {
        assert_eq!(read_frag(&fx.paths, &fx.frags[i]), fx.afters[i].1);
    }

    // 回退顺序 f1..f6：第 6 个（f6）回退提交时连续竞写 → raced 副本
    let hook = every_call_swaps(
        &frag_path(&fx.paths, &fx.frags[5]),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Rollback).unwrap();
    drop(_guard);

    let RecoverOutcome::Conflict {
        conflicts, message, ..
    } = recovered
    else {
        panic!("回退提交被外部换稿必须停在冲突，实际: {recovered:?}");
    };
    assert_eq!(conflicts[0].fragment_id, fx.frags[5]);
    assert!(message.contains("已回退 5 个片段后停止"), "{message}");

    let rel = raced_copy_rel(&fx.root);
    assert_copy_recorded(
        &fx.root,
        &fx.batch_id,
        &fx.frags[5],
        &rel,
        EXTERNAL_DRAFT,
        COPY_NOTE_CONFLICT,
    );
    // 批次仍未完成（Applying），可在历史里再次恢复
    let detail = replace::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applying);
}

/// 撤销遇 Manual：副本记录写在撤销批次的清单里，原批次清单不因此多出记录
#[cfg(unix)]
#[test]
fn undo_manual_copy_recorded_in_undo_batch() {
    if !require_exchange_support() {
        return;
    }
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        batch_id: x_id,
        ..
    } = applied_replace_project("p-preserve-manual-u");
    let f1 = &frags[0];

    let frags_dir = paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&paths, f1), &frags_dir);
    let _guard = HookGuard::install(hook);
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);

    let UndoOutcome::Failed { batch: Some(u), .. } = undo else {
        panic!("撤销换回失败必须报 Manual，实际: {undo:?}");
    };
    assert_eq!(u.kind, BatchKind::Undo);
    assert_eq!(u.state, BatchState::FailedPartial);

    let raced = assert_single_raced_copy(&root);
    let rel = raced.strip_prefix(&root).unwrap().to_path_buf();
    // 记录在撤销批次的清单里
    assert_eq!(u.preserved_copies[0].fragment_id, *f1);
    assert_eq!(u.preserved_copies[0].note, COPY_NOTE_MANUAL);
    assert_copy_recorded(&root, &u.id, f1, &rel, EXTERNAL_DRAFT_A, COPY_NOTE_MANUAL);
    // 原批次清单不因此多出记录
    let original = replace::batch_detail(&root, &x_id).unwrap();
    assert!(original.summary.preserved_copies.is_empty());
}

/// 多片段多副本：正向写与回滚写各保全一份（f2 先、f1 后）→ 两条记录，
/// 顺序按写入顺序
#[test]
fn two_fragments_two_copies_recorded_in_write_order() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p-preserve-multi", "旧名", "新名");
    // f2 的每一次提交窗口都竞写（正向提交保全一份）；f1 只在回滚提交窗口
    // 竞写（第 1 次回调是正向提交，放行）
    let t1 = frag_path(&paths, &f1);
    let t2 = frag_path(&paths, &f2);
    let f1_calls = Cell::new(0usize);
    let hook = Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        if *t == t2 {
            let _ = std::fs::write(&t2, EXTERNAL_DRAFT);
        } else if *t == t1 {
            let n = f1_calls.get() + 1;
            f1_calls.set(n);
            if n >= 2 {
                let _ = std::fs::write(&t1, EXTERNAL_DRAFT);
            }
        }
    });
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed { batch, .. } = outcome else {
        panic!("双重竞写必须报告冲突而不是覆盖，实际: {outcome:?}");
    };
    let batch = batch.expect("必须附带批次状态");
    assert_eq!(batch.state, BatchState::FailedPartial);

    // raced 目录恰好两份副本（f2 一份、f1 一份），内容都是外部新稿
    let raced_dir = root.join(".novelstudio").join("replace").join("raced");
    let entries: Vec<_> = std::fs::read_dir(&raced_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 2, "两个片段各保全一份");
    for e in &entries {
        assert_eq!(std::fs::read_to_string(e.path()).unwrap(), EXTERNAL_DRAFT);
    }
    // 两条记录：f2 的先记（正向写），f1 的后记（回滚写）
    assert_eq!(batch.preserved_copies.len(), 2);
    assert_eq!(batch.preserved_copies[0].fragment_id, f2);
    assert_eq!(batch.preserved_copies[0].note, COPY_NOTE_CONFLICT);
    assert_eq!(batch.preserved_copies[1].fragment_id, f1);
    assert_eq!(batch.preserved_copies[1].note, COPY_NOTE_CONFLICT);
    // 两条路径互不相同，且都能在盘上定位到内容 == 外部稿
    assert_ne!(
        batch.preserved_copies[0].path,
        batch.preserved_copies[1].path
    );
    for copy in &batch.preserved_copies {
        let raw = std::fs::read_to_string(root.join(&copy.path)).unwrap();
        assert_eq!(raw, EXTERNAL_DRAFT, "副本 {} 内容应是外部稿", copy.path);
    }
    // 列表行与详情都带两条
    let row = replace::list_batches(&root)
        .unwrap()
        .into_iter()
        .find(|s| s.id == batch.id)
        .unwrap();
    assert_eq!(row.preserved_copies.len(), 2);
    assert_eq!(row.preserved_copies, batch.preserved_copies);
    let detail = replace::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.preserved_copies, batch.preserved_copies);
}

/// 去重：同一副本被重复报告（测试缝模拟 recover 重复报告）只保留一条，
/// 原有记录不受影响
#[cfg(unix)]
#[test]
fn duplicate_copy_reports_are_deduped() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let _f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p-preserve-dup", "旧名", "新名");
    let frags_dir = paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&paths, &f1), &frags_dir);
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);
    let ExecuteOutcome::Failed {
        batch: Some(batch), ..
    } = outcome
    else {
        panic!("期望 Failed，实际: {outcome:?}");
    };

    // 基线：恰一条记录
    let raced = assert_single_raced_copy(&root);
    let row = replace::list_batches(&root)
        .unwrap()
        .into_iter()
        .find(|s| s.id == batch.id)
        .unwrap();
    assert_eq!(row.preserved_copies.len(), 1);

    // 同一片段同一副本再报告两次：仍只保留一条
    for _ in 0..2 {
        replace_batch::test_note_preserved_copy(&root, &batch.id, &f1, &raced, COPY_NOTE_MANUAL)
            .unwrap();
    }
    let row = replace::list_batches(&root)
        .unwrap()
        .into_iter()
        .find(|s| s.id == batch.id)
        .unwrap();
    assert_eq!(row.preserved_copies.len(), 1, "重复报告只保留一条");
    assert_eq!(row.preserved_copies[0].fragment_id, f1);
    assert_eq!(row.preserved_copies[0].note, COPY_NOTE_MANUAL);
}

/// 不被重算覆盖：对 Applying 批次反复 batch_detail / list_batches，再
/// recover 续做收尾，副本记录原样保留
#[cfg(unix)]
#[test]
fn recompute_and_recover_do_not_clobber_preserved_copies() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    let frags_dir = fx.paths.fragments_dir();
    let hook = manual_restore_failure_hook(&frag_path(&fx.paths, &fx.frags[1]), &frags_dir);
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);
    let RecoverOutcome::Failed { batch: Some(b), .. } = recovered else {
        panic!("期望 Failed，实际: {recovered:?}");
    };
    let baseline = b.preserved_copies.clone();
    assert_eq!(baseline.len(), 1);

    // 反复读（重算进度 / 撤销推导都不碰 preserved）
    for _ in 0..3 {
        let detail = replace::batch_detail(&fx.root, &fx.batch_id).unwrap();
        assert_eq!(detail.summary.preserved_copies, baseline);
        let row = replace::list_batches(&fx.root)
            .unwrap()
            .into_iter()
            .find(|s| s.id == fx.batch_id)
            .unwrap();
        assert_eq!(row.preserved_copies, baseline);
    }

    // 再次 recover 续做收尾（f2 已 == after 视为已写，f3..f6 写完 → Applied）
    let done = replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    let RecoverOutcome::Recovered { batch, .. } = done else {
        panic!("期望 Recovered，实际: {done:?}");
    };
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(batch.preserved_copies, baseline, "收尾重写清单不得覆盖记录");

    // 终态后从盘读仍然在
    let detail = replace::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.preserved_copies, baseline);
    let raw = std::fs::read_to_string(
        batches_root(&fx.root)
            .join(&fx.batch_id)
            .join("manifest.json"),
    )
    .unwrap();
    assert!(raw.contains("preservedCopies"), "{raw}");
}

/// 兼容旧记录：手写一份没有 preserved 字段的旧形态 manifest.json（合法批次
/// 目录名，只有 summary + fragments）→ list_batches / batch_detail 正常返回
/// 且 preserved_copies 为空
#[test]
fn legacy_manifest_without_preserved_field_reads_empty() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");

    let batch_id = "b-123-45";
    let manifest_dir = batches_root(&root).join(batch_id);
    std::fs::create_dir_all(&manifest_dir).unwrap();
    let raw = format!(
        r#"{{"summary":{{"id":"{batch_id}","kind":"replace","createdMs":1,"finishedMs":2,"state":"applied","options":{{"query":"旧","replacement":"新","caseSensitive":false,"regex":false}},"scope":{{"kind":"all"}},"totalMatches":1,"totalFragments":1,"writtenFragments":1,"chapters":1,"message":null,"undoneBy":null,"undoes":null}},"fragments":[{{"fragmentId":"{f1}","sceneId":"sc_01","chapterId":"ch_01","chapterTitle":"第一章","matchCount":1,"status":"written"}}]}}"#
    );
    std::fs::write(manifest_dir.join("manifest.json"), raw).unwrap();

    let rows = replace::list_batches(&root).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, batch_id);
    assert!(rows[0].preserved_copies.is_empty(), "旧记录 → 空");
    let detail = replace::batch_detail(&root, batch_id).unwrap();
    assert!(detail.summary.preserved_copies.is_empty());
    // 行 JSON 里 preservedCopies 是空数组（键始终存在）
    let json = serde_json::to_string(&rows[0]).unwrap();
    assert!(json.contains("\"preservedCopies\":[]"), "{json}");
}

/// 清单的 `preserved` 是权威记录，摘要里的 `preservedCopies` 只是写时同步出的
/// 一份拷贝：两者不一致（清单被外部工具改写、或由别的版本写出）时，列表行与
/// 详情一律以 `preserved` 为准（读时回填）——两个方向都钉住
#[test]
fn manifest_preserved_field_is_authoritative_over_stale_summary() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let summary = |copies: &str| {
        format!(
            r#"{{"id":"b-123-46","kind":"replace","createdMs":1,"finishedMs":2,"state":"rolledBack","options":{{"query":"旧","replacement":"新","caseSensitive":false,"regex":false}},"scope":{{"kind":"all"}},"totalMatches":1,"totalFragments":1,"writtenFragments":0,"chapters":1,"message":null,"undoneBy":null,"undoes":null,"preservedCopies":{copies}}}"#
        )
    };
    let fragments = format!(
        r#"[{{"fragmentId":"{f1}","sceneId":"sc_01","chapterId":"ch_01","chapterTitle":"第一章","matchCount":1,"status":"conflict"}}]"#
    );
    let copy = format!(
        r#"{{"fragmentId":"{f1}","path":".novelstudio/replace/raced/{f1}.md.1.0.md","absolutePath":"/elsewhere/.novelstudio/replace/raced/{f1}.md.1.0.md","note":"人工核对"}}"#
    );
    let manifest_dir = batches_root(&root).join("b-123-46");
    std::fs::create_dir_all(&manifest_dir).unwrap();

    // 方向一：摘要里的列表过期（空），清单 preserved 有一条 → 读到那一条
    std::fs::write(
        manifest_dir.join("manifest.json"),
        format!(
            r#"{{"summary":{},"fragments":{fragments},"preserved":[{copy}]}}"#,
            summary("[]")
        ),
    )
    .unwrap();
    let rows = replace::list_batches(&root).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].preserved_copies.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0].preserved_copies[0].path,
        format!(".novelstudio/replace/raced/{f1}.md.1.0.md")
    );
    assert_eq!(rows[0].preserved_copies[0].note, "人工核对");
    let detail = replace::batch_detail(&root, "b-123-46").unwrap();
    assert_eq!(detail.summary.preserved_copies, rows[0].preserved_copies);

    // 方向二：清单 preserved 为空，摘要里残留一条 → 以清单为准，空
    std::fs::write(
        manifest_dir.join("manifest.json"),
        format!(
            r#"{{"summary":{},"fragments":{fragments},"preserved":[]}}"#,
            summary(&format!("[{copy}]"))
        ),
    )
    .unwrap();
    let rows = replace::list_batches(&root).unwrap();
    assert!(rows[0].preserved_copies.is_empty(), "清单为权威：{rows:?}");
    let detail = replace::batch_detail(&root, "b-123-46").unwrap();
    assert!(detail.summary.preserved_copies.is_empty());
}

/// 重开项目（一）：重新 list_batches + batch_detail（都从盘读）+ 副本内容
/// 仍可读；重开项目（二）：把整个项目目录拷到另一个位置后读，记录的路径
/// 仍是相对路径，在新位置直接定位到同一份内容
#[test]
fn preserved_copy_survives_reopen_and_project_move() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let _f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p-preserve-move", "旧名", "新名");
    let hook = every_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed {
        batch: Some(batch), ..
    } = outcome
    else {
        panic!("双重竞写必须报告冲突，实际: {outcome:?}");
    };
    let rel = raced_copy_rel(&root);
    assert!(Path::new(&rel).is_relative(), "记录的应是相对路径: {rel:?}");

    // 重开（一）：同进程内重新从盘读（新的一次 list_batches + batch_detail）
    assert_copy_recorded(
        &root,
        &batch.id,
        &f2,
        &rel,
        EXTERNAL_DRAFT,
        COPY_NOTE_CONFLICT,
    );

    // 重开（二）：整目录复制到另一个临时目录（模拟项目被移动 / 跨机器）
    let moved = tempfile::tempdir().unwrap();
    copy_dir_recursive(&root, moved.path());
    let new_root = moved.path().to_path_buf();
    let row = replace::list_batches(&new_root)
        .unwrap()
        .into_iter()
        .find(|s| s.id == batch.id)
        .expect("移动后的项目应能列出批次");
    assert_eq!(row.preserved_copies.len(), 1);
    assert_eq!(
        row.preserved_copies[0].path,
        rel.to_string_lossy().to_string(),
        "移动后记录的仍是相对路径"
    );
    // 相对路径在新项目根下直接定位到同一份内容
    let copy = new_root.join(&rel);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), EXTERNAL_DRAFT);
    let detail = replace::batch_detail(&new_root, &batch.id).unwrap();
    assert_eq!(detail.summary.preserved_copies, row.preserved_copies);
}

/// 递归复制目录（重开用例：整目录拷到新位置）
fn copy_dir_recursive(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap().flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

// ============================================================================
// 第五轮返修：副本记录写不进盘上清单时，回执如实报告（recordSaved = false）
// 与副本路径的可移植形态
// ============================================================================

/// 历史记录保存失败的回执提示开头（与实现的固定文案一致）
const RECORD_FAILED_NOTE: &str = "历史记录保存失败";

/// 回执说明的收尾断言：原说明仍在（追加而非替换），其后是「历史记录保存
/// 失败 … 请立即按下面的位置人工核对」与逐份副本的绝对路径；不承诺
/// 「见修改记录」
#[cfg(unix)] // 只被 unix 权限位的用例调用
fn assert_unsaved_record_note(message: &str, base: &str, copies: &[(String, std::path::PathBuf)]) {
    assert!(message.contains(base), "原说明应保留：{message}");
    let note_at = message
        .find(RECORD_FAILED_NOTE)
        .unwrap_or_else(|| panic!("回执应说明历史记录保存失败：{message}"));
    let base_at = message
        .find(base)
        .unwrap_or_else(|| panic!("原说明应保留：{message}"));
    assert!(base_at < note_at, "提示应追加在原说明之后：{message}");
    assert!(message.contains("修改记录里看不到这些副本"), "{message}");
    assert!(
        message.contains("请立即按下面的位置人工核对："),
        "{message}"
    );
    for (fragment_id, absolute) in copies {
        let shown = format!("片段 {fragment_id}：{}", absolute.display());
        assert!(
            message.contains(&shown),
            "回执应当场给出副本的完整路径 {shown}：{message}"
        );
    }
    assert!(
        !message.contains("见修改记录"),
        "记录未落盘时不得承诺可在修改记录找回：{message}"
    );
}

/// 目录权限（unix；严格版：设不上立即失败，避免用例因权限未生效而误报）
#[cfg(unix)]
fn chmod(dir: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// 批次记录目录里唯一的批次目录（新建项目只会有这一笔）
#[cfg(unix)]
fn only_batch_dir(root: &Path) -> std::path::PathBuf {
    let entries: Vec<_> = std::fs::read_dir(batches_root(root))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    assert_eq!(entries.len(), 1, "应恰有一个批次目录：{entries:?}");
    entries[0].clone()
}

/// 盘上清单与历史（从盘读）共同断言：清单 JSON 不含副本路径与 recordSaved
/// 键，列表行与详情的副本列表为空且 record_saved 恒为 true（读路径不报错、
/// 不丢批次）
#[cfg(unix)] // 只被 unix 权限位的用例调用
fn assert_history_reflects_disk_without_copies(root: &Path, batch_id: &str, copy_rel_prefix: &str) {
    let raw =
        std::fs::read_to_string(batches_root(root).join(batch_id).join("manifest.json")).unwrap();
    assert!(
        !raw.contains(copy_rel_prefix) && !raw.contains("recordSaved"),
        "清单写不进去时盘上不应被改写：{raw}"
    );
    let rows = replace::list_batches(root).unwrap();
    let row = rows
        .iter()
        .find(|s| s.id == batch_id)
        .unwrap_or_else(|| panic!("历史列表应含批次 {batch_id}"));
    assert!(
        row.preserved_copies.is_empty(),
        "盘上确实没记上，历史如实为空：{:?}",
        row.preserved_copies
    );
    assert!(row.record_saved, "从盘读出的记录恒为已落盘");
    let detail = replace::batch_detail(root, batch_id).unwrap();
    assert!(detail.summary.preserved_copies.is_empty());
    assert!(detail.summary.record_saved);
}

/// 构造双重竞写时序的钩子：对 `path` 第 1 次 BeforeSwap 回调时外部保存
/// `first`；第 2 次（换回前）先执行 `before_second`（把批次目录设为只读 /
/// 恢复权限），再外部保存 `second` → 连续竞写，较新一份保全到 raced/，
/// 原位置留 `first`
#[cfg(unix)]
fn double_race_hook(
    path: &Path,
    first: &str,
    second: &str,
    before_second: impl FnMut() + 'static,
) -> journal_hooks::BeforeCommitHook {
    let target = path.to_path_buf();
    let first = first.to_string();
    let second = second.to_string();
    let mut before_second = before_second;
    let hits = Cell::new(0usize);
    Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if *t != target || s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = hits.get() + 1;
        hits.set(n);
        match n {
            1 => external_atomic_save(&target, &first),
            2 => {
                before_second();
                external_atomic_save(&target, &second);
            }
            _ => {}
        }
    })
}

/// 执行 · 双重竞写 + 批次目录只读（独立验收时序 unwritable.rs · double）：外部
/// 稿乙保全到 raced/，但即时记录与收尾清单都写不进批次目录 → 回执 Failed、
/// `record_saved == false`、message 当场给出副本的绝对路径与人工核对提示；
/// 恢复权限后历史如实反映盘上清单（副本列表为空）
#[cfg(unix)]
#[test]
fn execute_readonly_batch_dir_receipt_carries_copy_paths() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let before = read_frag(&paths, &f1);
    let external_a = before.replace("旧名一", "外部稿甲");
    let external_b = before.replace("旧名一", "外部稿乙");
    let plan = build_plan(&paths, &root, "p-unsaved-exec", "旧名", "新名");

    // 第 2 次回调时批次目录已建好（第 1 步写过清单）：整个目录设为只读，
    // 保全目录 raced/ 仍可写
    let hook_root = root.clone();
    let hook = double_race_hook(
        &frag_path(&paths, &f1),
        &external_a,
        &external_b,
        move || chmod(&only_batch_dir(&hook_root), 0o555),
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    // 恢复权限：让临时目录能被清理，也让随后的历史读取不受影响
    chmod(&only_batch_dir(&root), 0o755);

    let ExecuteOutcome::Failed {
        batch: Some(batch),
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("双重竞写 + 目录只读必须报失败，实际: {outcome:?}");
    };
    assert_eq!(batch.state, BatchState::RolledBack, "已写片段全部回滚");
    assert!(changed_fragment_ids.is_empty());
    assert!(
        !batch.record_saved,
        "副本记录写不进盘上清单 → record_saved == false"
    );
    // 回执仍带副本记录（内存）：相对路径为可移植形态，绝对路径指向保全文件
    assert_eq!(batch.preserved_copies.len(), 1);
    let copy = &batch.preserved_copies[0];
    assert_eq!(copy.fragment_id, f1);
    assert_eq!(copy.note, COPY_NOTE_CONFLICT);
    assert!(
        copy.path.starts_with(".novelstudio/replace/raced/"),
        "{}",
        copy.path
    );
    let raced = std::path::PathBuf::from(&copy.absolute_path);
    assert_eq!(
        raced,
        root.join(&copy.path),
        "相对路径拼上项目根 == 绝对路径"
    );
    assert_unsaved_record_note(
        &message,
        "已回滚全部已写入片段",
        &[(f1.clone(), raced.clone())],
    );
    // 线上形态：recordSaved: false
    let json = serde_json::to_value(&batch).unwrap();
    assert_eq!(json["recordSaved"], serde_json::json!(false));
    // 盘面：原位置 == 外部稿甲；回执给出的位置上就是外部稿乙
    assert_eq!(read_frag(&paths, &f1), external_a);
    assert_eq!(std::fs::read_to_string(&raced).unwrap(), external_b);
    // 历史如实：盘上确实没记上
    assert_history_reflects_disk_without_copies(&root, &batch.id, "raced/");
}

/// 执行 · 同一时序，但权限在收尾清单写入之前恢复（第 1 个片段的回滚提交窗口
/// 里把批次目录改回可写）：回滚期间的清单重写与收尾重试都成功 →
/// `record_saved == true`、message 保持现状（不含「历史记录保存失败」）、
/// 历史里有这份副本
#[cfg(unix)]
#[test]
fn execute_readonly_restored_before_final_write_keeps_record_saved_true() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f1_before = read_frag(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);
    let external_a = f2_before.replace("旧名二", "外部稿甲");
    let external_b = f2_before.replace("旧名二", "外部稿乙");
    let plan = build_plan(&paths, &root, "p-unsaved-restore", "旧名", "新名");

    // f2：双重竞写 + 批次目录只读；f1：第 1 次回调是正向提交（放行），第 2 次
    // 是回滚提交——此时副本记录已因目录只读写失败，改回可写让收尾重试成功
    let hook_root = root.clone();
    let restore_root = root.clone();
    let t1 = frag_path(&paths, &f1);
    let f1_calls = std::rc::Rc::new(Cell::new(0usize));
    let f1_calls_hook = std::rc::Rc::clone(&f1_calls);
    let mut f2_hook = double_race_hook(
        &frag_path(&paths, &f2),
        &external_a,
        &external_b,
        move || chmod(&only_batch_dir(&hook_root), 0o555),
    );
    let hook = Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if *t == t1 && s == journal_hooks::Stage::BeforeSwap {
            let n = f1_calls_hook.get() + 1;
            f1_calls_hook.set(n);
            if n == 2 {
                chmod(&only_batch_dir(&restore_root), 0o755);
            }
        }
        f2_hook(t, s);
    });
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    chmod(&only_batch_dir(&root), 0o755); // 已恢复；再设一次保证清理

    let ExecuteOutcome::Failed {
        batch: Some(batch),
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("双重竞写必须报失败，实际: {outcome:?}");
    };
    assert_eq!(
        f1_calls.get(),
        2,
        "测试前提：f1 的第 2 次回调（回滚提交）确实发生，权限在此时恢复"
    );
    assert_eq!(batch.state, BatchState::RolledBack);
    assert!(changed_fragment_ids.is_empty());
    assert!(batch.record_saved, "收尾重试成功 → 已落盘");
    assert!(
        !message.contains(RECORD_FAILED_NOTE),
        "收尾重试成功时说明保持现状：{message}"
    );
    assert!(message.contains("已回滚全部已写入片段"), "{message}");
    assert_eq!(batch.preserved_copies.len(), 1);
    assert_eq!(batch.preserved_copies[0].fragment_id, f2);
    // 线上形态：recordSaved 为 true 不输出键
    let json = serde_json::to_value(&batch).unwrap();
    assert!(json.get("recordSaved").is_none(), "{json}");
    // 盘面：f1 已回滚；f2 原位置 == 外部稿甲；副本 == 外部稿乙
    assert_eq!(read_frag(&paths, &f1), f1_before);
    assert_eq!(read_frag(&paths, &f2), external_a);
    let copy = &batch.preserved_copies[0];
    assert_eq!(
        std::fs::read_to_string(root.join(&copy.path)).unwrap(),
        external_b
    );
    // 历史：副本记上了
    let row = replace::list_batches(&root)
        .unwrap()
        .into_iter()
        .find(|s| s.id == batch.id)
        .unwrap();
    assert_eq!(row.preserved_copies, batch.preserved_copies);
    assert!(row.record_saved);
    let detail = replace::batch_detail(&root, &batch.id).unwrap();
    assert_eq!(detail.summary.preserved_copies, batch.preserved_copies);
    let raw =
        std::fs::read_to_string(batches_root(&root).join(&batch.id).join("manifest.json")).unwrap();
    assert!(
        raw.contains(&copy.path) && !raw.contains("recordSaved"),
        "{raw}"
    );
}

/// 回滚路径 · 第 1 个片段写成功、第 2 个触发双重竞写 + 批次目录只读（直到
/// execute 返回）：第 1 个回滚成功，但回滚期间的清单重写与收尾都写不进去 →
/// 回执 RolledBack、`record_saved == false`、message 含副本绝对路径
#[cfg(unix)]
#[test]
fn execute_rollback_with_readonly_batch_dir_reports_unsaved_record() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f1_before = read_frag(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);
    let external_a = f2_before.replace("旧名二", "外部稿甲");
    let external_b = f2_before.replace("旧名二", "外部稿乙");
    let plan = build_plan(&paths, &root, "p-unsaved-rollback", "旧名", "新名");

    let hook_root = root.clone();
    let hook = double_race_hook(
        &frag_path(&paths, &f2),
        &external_a,
        &external_b,
        move || chmod(&only_batch_dir(&hook_root), 0o555),
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    chmod(&only_batch_dir(&root), 0o755);

    let ExecuteOutcome::Failed {
        batch: Some(batch),
        message,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("双重竞写 + 目录只读必须报失败，实际: {outcome:?}");
    };
    assert_eq!(batch.state, BatchState::RolledBack, "第 1 个片段已回滚");
    assert!(changed_fragment_ids.is_empty());
    assert!(!batch.record_saved);
    assert_eq!(batch.preserved_copies.len(), 1);
    assert_eq!(batch.preserved_copies[0].fragment_id, f2);
    let raced = std::path::PathBuf::from(&batch.preserved_copies[0].absolute_path);
    assert_unsaved_record_note(
        &message,
        "已回滚全部已写入片段",
        &[(f2.clone(), raced.clone())],
    );
    // 盘面：f1 回到替换前；f2 原位置 == 外部稿甲；副本 == 外部稿乙
    assert_eq!(read_frag(&paths, &f1), f1_before);
    assert_eq!(read_frag(&paths, &f2), external_a);
    assert_eq!(std::fs::read_to_string(&raced).unwrap(), external_b);
    assert_history_reflects_disk_without_copies(&root, &batch.id, "raced/");
}

/// 构造「换回失败（Manual）+ 批次目录只读」时序的钩子：对 `path` 第 1 次
/// BeforeSwap 回调时外部保存 `external`；第 2 次（换回前）先执行
/// `before_restore`（把批次目录设为只读），再把片段目录切成只读 → 换回
/// 失败，外部稿保全到 raced/
#[cfg(unix)]
fn manual_readonly_hook(
    path: &Path,
    external: &str,
    frags_dir: &Path,
    before_restore: impl FnMut() + 'static,
) -> journal_hooks::BeforeCommitHook {
    let target = path.to_path_buf();
    let external = external.to_string();
    let frags_dir = frags_dir.to_path_buf();
    let mut before_restore = before_restore;
    let hits = Cell::new(0usize);
    Box::new(move |t: &Path, s: journal_hooks::Stage| {
        if *t != target || s != journal_hooks::Stage::BeforeSwap {
            return;
        }
        let n = hits.get() + 1;
        hits.set(n);
        match n {
            1 => external_atomic_save(&target, &external),
            2 => {
                before_restore();
                chmod(&frags_dir, 0o555);
            }
            _ => {}
        }
    })
}

/// 恢复路径 · 续做遇 Manual（换回失败）+ 批次目录只读：外部稿保全到 raced/，
/// 但记录写不进原批次清单 → `RecoverOutcome::Failed`、`batch.record_saved ==
/// false`、message 含「历史记录保存失败」与副本绝对路径；净改动仍如实
#[cfg(unix)]
#[test]
fn recover_complete_readonly_batch_dir_reports_unsaved_record() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    // 前提：f1 == after（execute 已写入），f2..f6 == before
    assert_eq!(read_frag(&fx.paths, &fx.frags[0]), fx.afters[0].1);
    let f2 = &fx.frags[1];
    let batch_dir = batches_root(&fx.root).join(&fx.batch_id);

    // 续做第 1 个待写片段（f2）：第 1 次交换前外部保存稿甲；换回前把批次目录
    // 与片段目录都设为只读 → 换回失败走保全，副本记录与收尾清单都写不进去
    let frags_dir = fx.paths.fragments_dir();
    let hook_batch = batch_dir.clone();
    let hook = manual_readonly_hook(
        &frag_path(&fx.paths, f2),
        EXTERNAL_DRAFT_A,
        &frags_dir,
        move || chmod(&hook_batch, 0o555),
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);
    chmod(&batch_dir, 0o755);

    let RecoverOutcome::Failed {
        batch: Some(batch),
        message,
        changed_fragment_ids,
    } = recovered
    else {
        panic!("续做遇换回失败 + 目录只读必须报失败并带批次，实际: {recovered:?}");
    };
    assert_eq!(batch.state, BatchState::Applying, "批次保持未完成");
    assert_eq!(batch.id, fx.batch_id);
    assert!(!batch.record_saved);
    assert_eq!(batch.preserved_copies.len(), 1);
    assert_eq!(batch.preserved_copies[0].fragment_id, *f2);
    assert_eq!(batch.preserved_copies[0].note, COPY_NOTE_MANUAL);
    let raced = std::path::PathBuf::from(&batch.preserved_copies[0].absolute_path);
    assert_unsaved_record_note(&message, "恢复中止", &[(f2.clone(), raced.clone())]);
    // 净改动如实：换回失败时我们的内容已落位（盘面 == 目标内容）→ f2 计入
    assert_eq!(changed_fragment_ids, vec![f2.clone()]);
    assert_eq!(read_frag(&fx.paths, f2), fx.afters[1].1);
    assert_eq!(std::fs::read_to_string(&raced).unwrap(), EXTERNAL_DRAFT_A);
    assert_history_reflects_disk_without_copies(&fx.root, &fx.batch_id, "raced/");
}

/// 精确口径 · 恢复路径：副本记录在**上一次**恢复里就已落盘（续做遇双重竞写、
/// 目录可写）；用户把冲突片段改回替换前内容后再次续做，这次续做的**第一次**清单
/// 写入之前批次目录就变只读（读入之后没有任何一次成功写入）→ 回执如实报
/// 「收尾失败」，但 `record_saved` 保持 true、message 不得说「修改记录里看不到
/// 这些副本」——那份副本是从盘上读来的，在修改记录里一直找得到
#[cfg(unix)]
#[test]
fn recover_with_saved_copies_final_write_failure_keeps_record_saved() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    let f2 = fx.frags[1].clone();
    let batch_dir = batches_root(&fx.root).join(&fx.batch_id);

    // 第一次续做：第 2 个片段连续两次外部保存（目录可写）→ 副本落盘、停在冲突
    let hook = double_race_hook(
        &frag_path(&fx.paths, &f2),
        EXTERNAL_DRAFT_A,
        EXTERNAL_DRAFT,
        || {},
    );
    let first = {
        let _guard = HookGuard::install(hook);
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap()
    };
    assert!(
        matches!(first, RecoverOutcome::Conflict { .. }),
        "{first:?}"
    );
    let detail = replace::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.preserved_copies.len(), 1, "{detail:?}");
    let copy = detail.summary.preserved_copies[0].clone();
    assert!(detail.summary.record_saved);

    // 人工处理：冲突片段改回替换前内容，续做才允许整批继续
    std::fs::write(frag_path(&fx.paths, &f2), &fx.befores[1].1).unwrap();

    // 第二次续做：这次要写的第一个片段（第 2 个，已改回替换前内容）提交前就把
    // 批次目录设为只读 → 读入之后没有一次清单写成功，收尾也失败
    let hook_batch = batch_dir.clone();
    let hook_first = frag_path(&fx.paths, &f2);
    let hook: journal_hooks::BeforeCommitHook = Box::new(move |t: &Path, s| {
        // 不改内容：只在这个片段的提交前把批次目录设为只读
        if *t == hook_first && s == journal_hooks::Stage::BeforeSwap {
            chmod(&hook_batch, 0o555);
        }
    });
    let second = {
        let _guard = HookGuard::install(hook);
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap()
    };
    chmod(&batch_dir, 0o755);
    let RecoverOutcome::Failed {
        batch: Some(batch),
        message,
        ..
    } = second
    else {
        panic!("收尾写失败应报失败，实际：{second:?}")
    };
    assert!(message.contains("收尾失败"), "{message}");
    assert!(
        !message.contains("看不到这些副本"),
        "副本早在上一次恢复就落盘：不得说修改记录里看不到：{message}"
    );
    assert!(batch.record_saved, "{batch:?}");
    assert_eq!(batch.preserved_copies, vec![copy.clone()]);
    // 修改记录里那份副本仍找得到
    let detail = replace::batch_detail(&fx.root, &fx.batch_id).unwrap();
    assert_eq!(detail.summary.preserved_copies, vec![copy.clone()]);
    assert_eq!(
        std::fs::read_to_string(fx.root.join(&copy.path)).unwrap(),
        EXTERNAL_DRAFT
    );
}

/// 恢复路径 · 续做遇 Conflict 带副本（双重竞写）+ 批次目录只读：Conflict 回执
/// 没有 batch 字段，提示追加在 message 里；外部新稿原位置不动，副本在 raced/
#[cfg(unix)]
#[test]
fn recover_complete_conflict_readonly_batch_dir_appends_copy_paths_to_message() {
    if !require_exchange_support() {
        return;
    }
    let fx = crashed_replace_project(1);
    let f2 = &fx.frags[1];
    let batch_dir = batches_root(&fx.root).join(&fx.batch_id);
    let hook_batch = batch_dir.clone();
    let hook = double_race_hook(
        &frag_path(&fx.paths, f2),
        EXTERNAL_DRAFT_A,
        EXTERNAL_DRAFT,
        move || chmod(&hook_batch, 0o555),
    );
    let _guard = HookGuard::install(hook);
    let recovered =
        replace_batch::recover(&fx.root, &fx.batch_id, RecoverAction::Complete).unwrap();
    drop(_guard);
    chmod(&batch_dir, 0o755);

    let RecoverOutcome::Conflict {
        conflicts,
        message,
        changed_fragment_ids,
    } = recovered
    else {
        panic!("续做提交被连续竞写拦下必须停在冲突，实际: {recovered:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].fragment_id, *f2);
    assert!(
        changed_fragment_ids.is_empty(),
        "被外部换稿拦下的片段不算净改动"
    );
    // 副本（外部稿乙）在 raced/，恰好一份；回执说明当场给出它的绝对路径
    let raced = assert_single_raced_copy_with(&fx.root, EXTERNAL_DRAFT);
    assert_unsaved_record_note(
        &message,
        "可在历史里再次恢复",
        &[(f2.clone(), raced.clone())],
    );
    // 原位置留外部稿甲，一字未动
    assert_eq!(read_frag(&fx.paths, f2), EXTERNAL_DRAFT_A);
    assert_history_reflects_disk_without_copies(&fx.root, &fx.batch_id, "raced/");
}

/// raced 目录里恰好一份内容 == `content` 的副本，返回其路径
#[cfg(unix)] // 只被 unix 权限位的用例调用
fn assert_single_raced_copy_with(root: &Path, content: &str) -> std::path::PathBuf {
    let raced_dir = root.join(".novelstudio").join("replace").join("raced");
    let entries: Vec<_> = std::fs::read_dir(&raced_dir)
        .expect("raced 目录应存在")
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1, "应恰好保全一份外部版本");
    assert_eq!(std::fs::read_to_string(entries[0].path()).unwrap(), content);
    entries[0].path()
}

/// 撤销路径 · 撤销事务遇 Manual（换回失败）+ 撤销批次目录只读：副本保全到
/// raced/，但记录写不进撤销批次的清单 → `UndoOutcome::Failed`、
/// `batch.record_saved == false`、message 含副本绝对路径；原批次仍 Applied
#[cfg(unix)]
#[test]
fn undo_readonly_batch_dir_reports_unsaved_record() {
    if !require_exchange_support() {
        return;
    }
    let AppliedFixture {
        _dir,
        paths,
        root,
        frags,
        befores,
        batch_id: x_id,
    } = applied_replace_project("p-unsaved-undo");
    let f1 = &frags[0];

    // 撤销批次的目录此时还没建：换回前按「不是原批次」认出它，与片段目录一起
    // 设为只读 → 换回失败走保全，副本记录与收尾清单都写不进撤销批次
    let frags_dir = paths.fragments_dir();
    let hook_batches = batches_root(&root);
    let original_id = x_id.clone();
    let hook = manual_readonly_hook(
        &frag_path(&paths, f1),
        EXTERNAL_DRAFT_A,
        &frags_dir,
        move || {
            let undo_dir = std::fs::read_dir(&hook_batches)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .find(|p| p.file_name().and_then(|n| n.to_str()) != Some(original_id.as_str()))
                .expect("撤销批次的目录应已建好");
            chmod(&undo_dir, 0o555);
        },
    );
    let _guard = HookGuard::install(hook);
    let undo = replace_batch::undo(&root, &x_id).unwrap();
    drop(_guard);
    set_dir_writable(&frags_dir);
    chmod(&only_batch_dir_other_than(&root, &x_id), 0o755);

    let UndoOutcome::Failed {
        batch: Some(u),
        message,
        changed_fragment_ids,
    } = undo
    else {
        panic!("撤销遇换回失败 + 目录只读必须报失败并带批次，实际: {undo:?}");
    };
    assert_eq!(u.kind, BatchKind::Undo);
    assert_eq!(u.state, BatchState::FailedPartial);
    assert!(!u.record_saved);
    assert_eq!(u.preserved_copies.len(), 1);
    assert_eq!(u.preserved_copies[0].fragment_id, *f1);
    assert_eq!(u.preserved_copies[0].note, COPY_NOTE_MANUAL);
    let raced = std::path::PathBuf::from(&u.preserved_copies[0].absolute_path);
    assert_unsaved_record_note(&message, "需人工处理", &[(f1.clone(), raced.clone())]);
    // 净改动如实：撤销提交已落位（盘面 == 原批次 before）→ f1 计入
    assert_eq!(changed_fragment_ids, vec![f1.clone()]);
    assert_eq!(read_frag(&paths, f1), befores[0].1);
    assert_eq!(std::fs::read_to_string(&raced).unwrap(), EXTERNAL_DRAFT_A);
    // 历史如实：撤销批次的清单里没记上；原批次仍 Applied、不因撤销多出记录
    assert_history_reflects_disk_without_copies(&root, &u.id, "raced/");
    let original = replace::batch_detail(&root, &x_id).unwrap();
    assert_eq!(original.summary.state, BatchState::Applied);
    assert!(original.summary.preserved_copies.is_empty());
}

/// 除 `except` 之外唯一的批次目录
#[cfg(unix)]
fn only_batch_dir_other_than(root: &Path, except: &str) -> std::path::PathBuf {
    let entries: Vec<_> = std::fs::read_dir(batches_root(root))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()) != Some(except))
        .collect();
    assert_eq!(entries.len(), 1, "应恰有一个其它批次目录：{entries:?}");
    entries[0].clone()
}

/// 对照：没有副本记录的普通失败（第 2 个片段写入失败自动回滚、目录可写）→
/// `record_saved == true`，message 不含「历史记录保存失败」，线上不输出该键
#[test]
fn failed_without_copies_keeps_record_saved_true() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let _f2 = make_fragment(&paths, &sc, "旧名二。");
    let _f3 = make_fragment(&paths, &sc, "旧名三。");
    let before = read_frag(&paths, &f1);
    let plan = build_plan(&paths, &root, "p-unsaved-none", "旧名", "新名");

    let _guard = FaultGuard::single(test_hooks::Fault::FragmentWrite { nth: 2 });
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);

    let ExecuteOutcome::Failed {
        batch: Some(batch),
        message,
        ..
    } = outcome
    else {
        panic!("期望 Failed，实际: {outcome:?}");
    };
    assert_eq!(batch.state, BatchState::RolledBack);
    assert!(batch.record_saved);
    assert!(batch.preserved_copies.is_empty());
    assert!(!message.contains(RECORD_FAILED_NOTE), "{message}");
    let json = serde_json::to_value(&batch).unwrap();
    assert!(json.get("recordSaved").is_none(), "{json}");
    // 盘面未变
    assert_eq!(read_frag(&paths, &f1), before);
    // 成功路径同样不带该键
    let plan2 = build_plan(&paths, &root, "p-unsaved-none-2", "旧名", "新名");
    let ExecuteOutcome::Applied { batch, .. } =
        replace_batch::execute(&root, &plan2, &Selection::All).unwrap()
    else {
        panic!("期望 Applied");
    };
    assert!(batch.record_saved);
    let json = serde_json::to_value(&batch).unwrap();
    assert!(json.get("recordSaved").is_none(), "{json}");
}

/// 可移植路径：真实保全产生的项目内副本 `path` 恒为 `/` 分隔（不含本平台
/// 分隔符），各组件与 `Path::components` 一致，拼上项目根能读到副本内容
#[test]
fn preserved_copy_path_is_portable_slash_form() {
    if !require_exchange_support() {
        return;
    }
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let _f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");

    let plan = build_plan(&paths, &root, "p-portable", "旧名", "新名");
    let hook = every_call_swaps(
        &frag_path(&paths, &f2),
        journal_hooks::Stage::BeforeSwap,
        EXTERNAL_DRAFT,
    );
    let _guard = HookGuard::install(hook);
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    drop(_guard);
    let ExecuteOutcome::Failed {
        batch: Some(batch), ..
    } = outcome
    else {
        panic!("双重竞写必须报告冲突，实际: {outcome:?}");
    };
    assert!(batch.record_saved, "目录可写：副本记录已落盘");

    let rel = raced_copy_rel(&root);
    let expected: String = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    for copies in [
        batch.preserved_copies.clone(),
        replace::batch_detail(&root, &batch.id)
            .unwrap()
            .summary
            .preserved_copies,
    ] {
        assert_eq!(copies.len(), 1);
        let path = &copies[0].path;
        assert!(!path.contains('\\'), "可移植形态不含本平台分隔符：{path}");
        assert_eq!(path, &expected, "各组件与 Path::components 一致");
        assert!(Path::new(path).is_relative());
        assert_eq!(
            std::fs::read_to_string(root.join(path)).unwrap(),
            EXTERNAL_DRAFT
        );
        assert_eq!(copies[0].absolute_path, root.join(path).to_string_lossy());
    }
    // 清单 JSON 里的形态一致
    let raw =
        std::fs::read_to_string(batches_root(&root).join(&batch.id).join("manifest.json")).unwrap();
    assert!(raw.contains(&format!("\"path\":\"{expected}\"")), "{raw}");
}

/// 可移植路径：手写旧清单（Windows 写出的反斜杠相对路径、残留的
/// recordSaved: false）→ list_batches / batch_detail 返回 `/` 分隔的相对路径，
/// 拼上项目根能读到副本；Windows 盘符路径与 UNC 路径原样返回
#[test]
fn legacy_backslash_relative_path_is_normalized_on_read() {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch, sc) = make_scene(&paths, "第一章");
    let f1 = make_fragment(&paths, &sc, "旧名一。");
    let f2 = make_fragment(&paths, &sc, "旧名二。");
    let f3 = make_fragment(&paths, &sc, "旧名三。");

    // 副本文件真实存在：按返回的路径拼上项目根要能读到它
    let copy_file = root
        .join(".novelstudio")
        .join("replace")
        .join("raced")
        .join("f.md.1.0.md");
    std::fs::create_dir_all(copy_file.parent().unwrap()).unwrap();
    std::fs::write(&copy_file, EXTERNAL_DRAFT).unwrap();

    let batch_id = "b-123-77";
    let copy = |fragment_id: &str, path: &str, absolute_path: &str| {
        serde_json::json!({
            "fragmentId": fragment_id,
            "path": path,
            "absolutePath": absolute_path,
            "note": "人工核对",
        })
    };
    let manifest = serde_json::json!({
        "summary": {
            "id": batch_id,
            "kind": "replace",
            "createdMs": 1,
            "finishedMs": 2,
            "state": "rolledBack",
            "options": {"query": "旧", "replacement": "新", "caseSensitive": false, "regex": false},
            "scope": {"kind": "all"},
            "totalMatches": 3,
            "totalFragments": 3,
            "writtenFragments": 0,
            "chapters": 1,
            "message": null,
            "undoneBy": null,
            "undoes": null,
            "recordSaved": false,
            "preservedCopies": [],
        },
        "fragments": [
            {"fragmentId": f1, "sceneId": "sc_01", "chapterId": "ch_01", "chapterTitle": "第一章", "matchCount": 1, "status": "conflict"},
            {"fragmentId": f2, "sceneId": "sc_01", "chapterId": "ch_01", "chapterTitle": "第一章", "matchCount": 1, "status": "rolledBack"},
            {"fragmentId": f3, "sceneId": "sc_01", "chapterId": "ch_01", "chapterTitle": "第一章", "matchCount": 1, "status": "rolledBack"},
        ],
        "preserved": [
            copy(&f1, ".novelstudio\\replace\\raced\\f.md.1.0.md", "C:\\书稿\\.novelstudio\\replace\\raced\\f.md.1.0.md"),
            copy(&f2, "C:\\书稿\\.novelstudio\\x.md", "C:\\书稿\\.novelstudio\\x.md"),
            copy(&f3, "\\\\server\\share\\x.md", "\\\\server\\share\\x.md"),
        ],
    });
    let manifest_dir = batches_root(&root).join(batch_id);
    std::fs::create_dir_all(&manifest_dir).unwrap();
    std::fs::write(
        manifest_dir.join("manifest.json"),
        serde_json::to_string(&manifest).unwrap(),
    )
    .unwrap();

    let rows = replace::list_batches(&root).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, batch_id);
    let copies = &rows[0].preserved_copies;
    assert_eq!(copies.len(), 3);
    assert_eq!(copies[0].path, ".novelstudio/replace/raced/f.md.1.0.md");
    assert!(!copies[0].path.contains('\\'));
    assert_eq!(
        copies[0].absolute_path, "C:\\书稿\\.novelstudio\\replace\\raced\\f.md.1.0.md",
        "absolute_path 是旧位置的绝对路径，原样保留"
    );
    assert_eq!(
        copies[1].path, "C:\\书稿\\.novelstudio\\x.md",
        "Windows 盘符路径原样"
    );
    assert_eq!(copies[2].path, "\\\\server\\share\\x.md", "UNC 路径原样");
    assert!(
        rows[0].record_saved,
        "从盘读出的记录恒为已落盘（残留的 false 不作数）"
    );
    // 按返回的路径拼上项目根，能读到副本
    assert_eq!(
        std::fs::read_to_string(root.join(&copies[0].path)).unwrap(),
        EXTERNAL_DRAFT
    );
    let detail = replace::batch_detail(&root, batch_id).unwrap();
    assert_eq!(detail.summary.preserved_copies, rows[0].preserved_copies);
    assert!(detail.summary.record_saved);
    // 线上形态：列表行与详情 JSON 的 path 为 / 分隔，且不带 recordSaved 键
    let json = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(
        json["preservedCopies"][0]["path"],
        ".novelstudio/replace/raced/f.md.1.0.md"
    );
    assert!(json.get("recordSaved").is_none(), "{json}");
}

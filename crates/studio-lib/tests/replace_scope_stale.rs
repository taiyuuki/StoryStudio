//! 全书查找替换 — 入口范围校验与命中原文核对的验收测试。
//!
//! 针对独立验收抓到的三类问题（真实临时项目，绝不碰用户稿件）：
//! - P1-1：预览后用户把章节移卷 / 移出阅读序、场景挪到别的章节（含跨卷的
//!   章）、片段挪场（chapters.toml / structure.toml 被改），旧计划不得按旧
//!   范围继续改写——`replace::execute` 必须判 `Stale` 且一处不写；未被选中
//!   的片段怎么变都不影响会写入的片段
//! - 命中原文核对：计划的命中原文 / 区间与盘面正文对不上（指纹核对被绕过时
//!   的最后一道防线），执行必须报 `Err` 且一处不写
//!
//! chapters.toml / structure.toml 直接改写以模拟用户的移动操作。计划表
//! （`replace::MAX_PLANS` = 8）是进程级共享：本文件全部用例先取文件级锁
//! 串行执行，避免并行互相淘汰对方的计划；合计登记 10 份计划，超出上限
//! 淘汰的只会是早已执行完的最早计划，不影响后续用例（命中原文用例的基线
//! 计划走引擎级 preview，不登记）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use replace::{BatchState, ExecuteOutcome, MatchOptions, ReplacePlan, ReplaceScope, Selection};
use story_project_format::{init_project, ProjectPaths, StructureFile};
use story_studio_lib::error::StudioError;
use story_studio_lib::{history, mutations, replace, replace_engine};

// ============================================================================
// 串行
// ============================================================================

/// 全部用例串行：进程内计划表只保留最近 8 份计划（`MAX_PLANS` = 8），并行
/// 测试互相淘汰会让别人的 execute 撞上「预览已失效」；串行后每个用例紧挨着
/// 预览就执行，被淘汰的计划早已用完。锁毒化不做级联（取内层守卫继续）
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

// ============================================================================
// 夹具
// ============================================================================

/// 普通文本条件（默认不区分大小写）
fn opts(query: &str, replacement: &str) -> MatchOptions {
    MatchOptions {
        query: query.into(),
        replacement: replacement.into(),
        case_sensitive: false,
        regex: false,
    }
}

fn setup_project() -> (tempfile::TempDir, ProjectPaths) {
    let dir = tempfile::tempdir().unwrap();
    init_project(dir.path(), "replace-scope-stale").unwrap();
    let paths = ProjectPaths::new(dir.path());
    (dir, paths)
}

/// 一章一场
fn make_scene(paths: &ProjectPaths, title: &str) -> (String, String) {
    let chapter = mutations::create_chapter(paths, title).unwrap();
    let scene = mutations::create_scene(paths, &chapter, title, None).unwrap();
    (chapter, scene)
}

/// outline.toml 登记两卷（卷序号按数组位置，1 起）
fn write_volume_outline(paths: &ProjectPaths) {
    std::fs::write(
        paths.outline_toml(),
        "[[volumes]]\nname = \"第一卷\"\n\n[[volumes]]\nname = \"第二卷\"\n",
    )
    .unwrap();
}

/// chapters.toml 直接改写：模拟用户在章节脉络里调整两章的卷归属
fn write_chapters_toml(paths: &ProjectPaths, ch1: &str, ch1_order: u32, ch2: &str, ch2_order: u32) {
    std::fs::write(
        paths.chapters_toml(),
        format!(
            "[[chapters]]\nchapter_id = \"{ch1}\"\ntitle = \"第一章\"\nvolume_order = {ch1_order}\n\n[[chapters]]\nchapter_id = \"{ch2}\"\ntitle = \"第二章\"\nvolume_order = {ch2_order}\n"
        ),
    )
    .unwrap();
}

fn frag_path(paths: &ProjectPaths, id: &str) -> PathBuf {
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

// ============================================================================
// 断言辅助
// ============================================================================

/// 项目全树的字节快照（相对路径 → 字节）：「一处不写」的逐字节核对
fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut map = BTreeMap::new();
    walk_tree(root, root, &mut map);
    map
}

fn walk_tree(root: &Path, dir: &Path, map: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            walk_tree(root, &path, map);
        } else {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            map.insert(rel, std::fs::read(&path).unwrap());
        }
    }
}

fn assert_tree_unchanged(root: &Path, expected: &BTreeMap<String, Vec<u8>>) {
    let after = snapshot_tree(root);
    assert_eq!(after, *expected, "磁盘必须逐字节不变（左侧为执行后的盘面）");
}

/// `.novelstudio/replace/batches/` 下的批次目录名
fn batch_dir_names(root: &Path) -> Vec<String> {
    let dir = root.join(".novelstudio").join("replace").join("batches");
    match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// `history` 模块可读的版本快照数
fn version_count(paths: &ProjectPaths, fragment_id: &str) -> usize {
    history::list_versions(paths, fragment_id).unwrap().len()
}

fn expect_stale(outcome: ExecuteOutcome) -> Vec<String> {
    match outcome {
        ExecuteOutcome::Stale {
            changed_fragment_ids,
        } => changed_fragment_ids,
        other => panic!("期望 Stale，实际：{other:?}"),
    }
}

/// 剥 frontmatter（与 `fragment::fragment_body` 同逻辑；pub(crate) 拿不到）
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

/// 计划里某片段的预期新内容（frontmatter 前缀分毫不动 + 应用计划命中后的正文）
fn expected_after(paths: &ProjectPaths, id: &str, plan: &ReplacePlan) -> String {
    let before = read_frag(paths, id);
    let body = body_of(&before);
    let offset = before.len() - body.len();
    let refs: Vec<&_> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == id)
        .collect();
    let after_body = replace_engine::apply_matches(body, &refs).unwrap();
    format!("{}{}", &before[..offset], after_body)
}

// ============================================================================
// P1-1：预览后章节移卷 → 卷计划过期
// ============================================================================

/// 第一卷预览命中第一章 3 处 → 通过 chapters.toml 把第一章移入第二卷 →
/// 旧范围重新核对：Stale，`changed_fragment_ids` 恰为该章片段；全部文件
/// 逐字节不变，无版本快照，无批次记录
#[test]
fn chapter_moved_to_another_volume_makes_volume_plan_stale() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    write_volume_outline(&paths);
    let (ch1, sc1) = make_scene(&paths, "第一章");
    let f1 = mutations::create_fragment(&paths, &sc1, "目标在开头。中间也有目标，结尾又是目标。")
        .unwrap();
    let (ch2, sc2) = make_scene(&paths, "第二章");
    let _f2 = mutations::create_fragment(&paths, &sc2, "第二章里也有一个目标。").unwrap();
    write_chapters_toml(&paths, &ch1, 1, &ch2, 2);

    // 预览：卷 1 的计划，命中第一章的片段 3 处
    let plan = replace::preview(
        &root,
        &opts("目标", "改写"),
        &ReplaceScope::Volume { order: 1 },
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 3);
    assert_eq!(plan.fragments.len(), 1);
    assert_eq!(plan.fragments[0].fragment_id, f1);
    assert_eq!(plan.fragments[0].chapter_id, ch1);
    assert_eq!(plan.fragments[0].volume_order, 1);

    // 用户把第一章移入第二卷（chapters.toml 直接改写）；移动后的盘面就是
    // 执行必须保持的原样
    write_chapters_toml(&paths, &ch1, 2, &ch2, 2);
    let expected_tree = snapshot_tree(&root);
    let f1_versions = version_count(&paths, &f1);
    assert!(batch_dir_names(&root).is_empty());

    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let stale = expect_stale(outcome);
    assert_eq!(stale, vec![f1.clone()], "过期的必须是第一章的片段");

    // 一处不写：磁盘逐字节不变、无新版本快照、无批次记录
    assert_tree_unchanged(&root, &expected_tree);
    assert_eq!(version_count(&paths, &f1), f1_versions);
    assert!(batch_dir_names(&root).is_empty(), "不得产生批次记录");
}

// ============================================================================
// P1-1：预览后章节移出阅读序 → 全书计划过期
// ============================================================================

/// 全书预览命中两章 → 把第一章移出 `book.chapters`（章 / 场景定义保留）→
/// Stale 且只有第一章的片段过期；零写入
#[test]
fn chapter_removed_from_reading_order_makes_whole_book_plan_stale() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (ch1, sc1) = make_scene(&paths, "第一章");
    let f1 = mutations::create_fragment(&paths, &sc1, "目标在第一章。目标再来一次。").unwrap();
    let (_ch2, sc2) = make_scene(&paths, "第二章");
    let _f2 = mutations::create_fragment(&paths, &sc2, "第二章有目标。").unwrap();

    let plan = replace::preview(&root, &opts("目标", "改写"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 3);
    assert_eq!(plan.fragments.len(), 2);

    // 用户把第一章移出阅读序：book.chapters 里去掉 ch1，章节与场景定义保留
    let mut structure = read_structure(&paths);
    structure.book.chapters.retain(|c| c != &ch1);
    save_structure(&paths, &structure);
    // 定义还在，只是不在阅读序里——预览时的「范围归属」已不成立
    let structure_after = read_structure(&paths);
    assert!(structure_after.chapter.contains_key(&ch1));
    assert!(!structure_after.book.chapters.contains(&ch1));

    let expected_tree = snapshot_tree(&root);
    let f1_versions = version_count(&paths, &f1);

    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let stale = expect_stale(outcome);
    assert_eq!(stale, vec![f1.clone()], "过期的必须是第一章的片段");

    assert_tree_unchanged(&root, &expected_tree);
    assert_eq!(version_count(&paths, &f1), f1_versions);
    assert!(batch_dir_names(&root).is_empty());
}

// ============================================================================
// P1-1：未选中的片段移卷不阻塞选中的片段
// ============================================================================

/// 选中片段在第二章、未选中的命中在第一章；把第一章移卷 → 仍 `Applied`，
/// 只改第二章片段，第一章逐字节不变、无新快照
#[test]
fn unselected_chapter_moved_does_not_block_selected_fragments() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    write_volume_outline(&paths);
    let (ch1, sc1) = make_scene(&paths, "第一章");
    let f1 = mutations::create_fragment(&paths, &sc1, "第一章有目标，不选它。").unwrap();
    let (ch2, sc2) = make_scene(&paths, "第二章");
    let f2 =
        mutations::create_fragment(&paths, &sc2, "第二章选中的目标，另一处目标也选。").unwrap();
    write_chapters_toml(&paths, &ch1, 1, &ch2, 2);

    let plan = replace::preview(&root, &opts("目标", "改写"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 3, "第一章 1 处 + 第二章 2 处");
    // 只选中第二章的两处命中
    let ids: Vec<String> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == f2)
        .map(|m| m.id.clone())
        .collect();
    assert_eq!(ids.len(), 2);

    let f1_before = read_frag(&paths, &f1);
    let f2_before = read_frag(&paths, &f2);
    // 预期的写入结果在执行前算好（执行后盘面已是 after，不能再按盘面算）
    let expected_f2 = expected_after(&paths, &f2, &plan);
    let f1_versions = version_count(&paths, &f1);
    let f2_versions = version_count(&paths, &f2);

    // 用户把第一章移入第二卷（未选中的命中所在章）
    write_chapters_toml(&paths, &ch1, 2, &ch2, 2);

    let outcome = replace::execute(&root, &plan.plan_id, &Selection::Matches { ids }).unwrap();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际：{outcome:?}");
    };
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(changed_fragment_ids, vec![f2.clone()], "只写第二章片段");

    // 第一章逐字节不变、无新快照；第二章恰有一份新快照 == 写入前内容
    assert_eq!(read_frag(&paths, &f1), f1_before);
    assert_eq!(version_count(&paths, &f1), f1_versions);
    assert_eq!(version_count(&paths, &f2), f2_versions + 1);
    let versions = history::list_versions(&paths, &f2).unwrap();
    let latest = history::read_version(&paths, &f2, versions[0].timestamp).unwrap();
    assert_eq!(latest, f2_before);

    // 第二章片段的新内容 = frontmatter 前缀 + 应用计划命中后的正文
    assert_eq!(read_frag(&paths, &f2), expected_f2);

    // 批次记录：恰好新增一笔，状态 Applied
    let names = batch_dir_names(&root);
    assert_eq!(names.len(), 1);
    let detail = replace::batch_detail(&root, &names[0]).unwrap();
    assert_eq!(detail.summary.state, BatchState::Applied);
    assert_eq!(detail.summary.total_fragments, 1);
}

// ============================================================================
// P1：混合勾选的预检口径 — 入口只核对真的会写入的片段
// ============================================================================

/// 混合勾选场景：片段一 `Alpha alpha`、片段二 `alpha`，忽略大小写把 `Alpha`
/// 换成 `Alpha`（原样替换）。片段一里有原样命中（matched == replaced，选中
/// 它不会写入片段一）与会变命中（alpha → Alpha）各一条，片段二一条会变命中
struct AlphaScenario {
    dir: tempfile::TempDir,
    paths: ProjectPaths,
    f1: String,
    f2: String,
    plan: ReplacePlan,
    /// 片段一里原样的命中（matched == replaced）
    f1_same: String,
    /// 片段一里会变的命中（matched != replaced）
    f1_change: String,
    /// 片段二里会变的命中
    f2_change: String,
}

fn setup_alpha_scenario() -> AlphaScenario {
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (_ch1, sc1) = make_scene(&paths, "第一章");
    let f1 = mutations::create_fragment(&paths, &sc1, "Alpha alpha").unwrap();
    let (_ch2, sc2) = make_scene(&paths, "第二章");
    let f2 = mutations::create_fragment(&paths, &sc2, "alpha").unwrap();

    let plan = replace::preview(&root, &opts("Alpha", "Alpha"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 3, "片段一 2 处 + 片段二 1 处");
    assert_eq!(plan.fragments.len(), 2);
    let mut same: Vec<String> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == f1 && m.matched == m.replaced)
        .map(|m| m.id.clone())
        .collect();
    let mut change1: Vec<String> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == f1 && m.matched != m.replaced)
        .map(|m| m.id.clone())
        .collect();
    let mut change2: Vec<String> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == f2 && m.matched != m.replaced)
        .map(|m| m.id.clone())
        .collect();
    assert_eq!(same.len(), 1, "片段一恰有一条原样命中");
    assert_eq!(change1.len(), 1, "片段一恰有一条会变命中");
    assert_eq!(change2.len(), 1, "片段二恰有一条会变命中");
    AlphaScenario {
        dir,
        paths,
        f1,
        f2,
        plan,
        f1_same: same.remove(0),
        f1_change: change1.remove(0),
        f2_change: change2.remove(0),
    }
}

/// 片段一里只选原样的 `Alpha`（matched == replaced，不会写入）加片段二的
/// 会变命中，预览后把片段一整体换稿：入口只核对真的会写入的片段，片段一
/// 的换稿不得阻塞 → 仍 `Applied`，只写片段二，片段一（连同外部改动）逐
/// 字节不变、无新快照
#[test]
fn selected_no_change_hits_do_not_block_write_scope() {
    let _serial = lock();
    let s = setup_alpha_scenario();
    let ids = vec![s.f1_same.clone(), s.f2_change.clone()];

    // 预览后外部把片段一整体换稿；换稿后的盘面就是执行必须保持的原样
    let f1_tampered = format!("{}（预览后外部改过）", read_frag(&s.paths, &s.f1));
    std::fs::write(frag_path(&s.paths, &s.f1), &f1_tampered).unwrap();
    // 预期的写入结果在执行前算好（执行后盘面已是 after，不能再按盘面算）
    let f2_before = read_frag(&s.paths, &s.f2);
    let expected_f2 = expected_after(&s.paths, &s.f2, &s.plan);
    let f1_versions = version_count(&s.paths, &s.f1);
    let f2_versions = version_count(&s.paths, &s.f2);

    let outcome =
        replace::execute(s.dir.path(), &s.plan.plan_id, &Selection::Matches { ids }).unwrap();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际：{outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec![s.f2.clone()], "只写片段二");
    assert_eq!(batch.state, BatchState::Applied);
    assert_eq!(batch.total_fragments, 1, "写入范围只有片段二");
    assert_eq!(batch.total_matches, 1, "只统计会变的选中命中");

    // 片段一逐字节不变（外部改动原样保留）、无新版本快照
    assert_eq!(read_frag(&s.paths, &s.f1), f1_tampered);
    assert_eq!(version_count(&s.paths, &s.f1), f1_versions);
    // 片段二恰有一份新快照 == 写入前内容，正文 == 预期写入结果
    assert_eq!(version_count(&s.paths, &s.f2), f2_versions + 1);
    let versions = history::list_versions(&s.paths, &s.f2).unwrap();
    let latest = history::read_version(&s.paths, &s.f2, versions[0].timestamp).unwrap();
    assert_eq!(latest, f2_before);
    assert_eq!(read_frag(&s.paths, &s.f2), expected_f2);

    // 批次记录恰好一笔，逐片段只有片段二
    let names = batch_dir_names(s.dir.path());
    assert_eq!(names.len(), 1);
    let detail = replace::batch_detail(s.dir.path(), &names[0]).unwrap();
    assert_eq!(detail.summary.id, batch.id);
    assert_eq!(detail.fragments.len(), 1);
    assert_eq!(detail.fragments[0].fragment_id, s.f2);
}

/// 对照：选了片段一里会变的那条命中（真的会写入片段一）加片段二的命中、
/// 再换稿片段一 → 仍 `Stale` 且恰为片段一；零写入
#[test]
fn selected_changing_hit_of_tampered_fragment_is_stale() {
    let _serial = lock();
    let s = setup_alpha_scenario();
    let ids = vec![s.f1_change.clone(), s.f2_change.clone()];

    let f1_tampered = format!("{}（预览后外部改过）", read_frag(&s.paths, &s.f1));
    std::fs::write(frag_path(&s.paths, &s.f1), &f1_tampered).unwrap();
    let expected_tree = snapshot_tree(s.dir.path());
    let f1_versions = version_count(&s.paths, &s.f1);
    let f2_versions = version_count(&s.paths, &s.f2);
    assert!(batch_dir_names(s.dir.path()).is_empty());

    let outcome =
        replace::execute(s.dir.path(), &s.plan.plan_id, &Selection::Matches { ids }).unwrap();
    let stale = expect_stale(outcome);
    assert_eq!(stale, vec![s.f1.clone()], "会写入的片段被换稿，必须拦下");

    assert_tree_unchanged(s.dir.path(), &expected_tree);
    assert_eq!(version_count(&s.paths, &s.f1), f1_versions);
    assert_eq!(version_count(&s.paths, &s.f2), f2_versions);
    assert!(batch_dir_names(s.dir.path()).is_empty());
}

// ============================================================================
// P1-1：预览后片段挪到另一场 → Stale
// ============================================================================

/// 场景范围预览命中前一场的片段 2 处 → 把片段移到同章的另一场
/// （mutations 没有移动片段的 API，structure.toml 直接改写）→ Stale，零写入
#[test]
fn fragment_moved_to_another_scene_is_stale() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let ch = mutations::create_chapter(&paths, "第一章").unwrap();
    let sc_a = mutations::create_scene(&paths, &ch, "前一场", None).unwrap();
    let f = mutations::create_fragment(&paths, &sc_a, "目标在开头。目标在后面。").unwrap();
    let sc_b = mutations::create_scene(&paths, &ch, "后一场", None).unwrap();

    let plan = replace::preview(
        &root,
        &opts("目标", "改写"),
        &ReplaceScope::Scene { id: sc_a.clone() },
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    assert_eq!(plan.fragments.len(), 1);
    assert_eq!(plan.fragments[0].scene_id, sc_a);
    assert_eq!(plan.fragments[0].fragment_id, f);

    // 用户把片段从前一场移到后一场
    let mut structure = read_structure(&paths);
    structure
        .scene
        .get_mut(&sc_a)
        .unwrap()
        .fragments
        .retain(|x| x != &f);
    structure
        .scene
        .get_mut(&sc_b)
        .unwrap()
        .fragments
        .push(f.clone());
    save_structure(&paths, &structure);

    let expected_tree = snapshot_tree(&root);
    let versions = version_count(&paths, &f);

    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let stale = expect_stale(outcome);
    assert_eq!(stale, vec![f.clone()]);

    assert_tree_unchanged(&root, &expected_tree);
    assert_eq!(version_count(&paths, &f), versions);
    assert!(batch_dir_names(&root).is_empty());
}

// ============================================================================
// P1-1：预览后场景挪到别的章节 → Stale（跨卷的章同样拦下）
// ============================================================================

/// 两章的书，全书预览后把命中片段所在场景挪到另一章（场景定义不动）：
/// 此时计划里的片段仍挂在原场景下、原章仍在阅读序里，只有「场景仍挂在
/// 计划章节下」这一条能拦——挪走后必须 Stale，零写入
#[test]
fn scene_moved_to_another_chapter_is_stale() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (ch1, sc1) = make_scene(&paths, "第一章");
    let f1 = mutations::create_fragment(&paths, &sc1, "目标在第一章的场景里。").unwrap();
    let (ch2, sc2) = make_scene(&paths, "第二章");
    let _f2 = mutations::create_fragment(&paths, &sc2, "第二章有目标。").unwrap();

    let plan = replace::preview(&root, &opts("目标", "改写"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    assert_eq!(plan.fragments.len(), 2);
    assert_eq!(plan.fragments[0].fragment_id, f1);
    assert_eq!(plan.fragments[0].scene_id, sc1);
    assert_eq!(plan.fragments[0].chapter_id, ch1);

    // 用户把 sc1 从第一章挪到第二章（从原章 scenes 移除、加到新章 scenes，
    // 场景定义不动，片段仍挂在场景里）
    let mut structure = read_structure(&paths);
    structure
        .chapter
        .get_mut(&ch1)
        .unwrap()
        .scenes
        .retain(|s| s != &sc1);
    structure
        .chapter
        .get_mut(&ch2)
        .unwrap()
        .scenes
        .push(sc1.clone());
    save_structure(&paths, &structure);
    // 挪动后的盘面就是执行必须保持的原样
    let moved = read_structure(&paths);
    assert!(!moved.chapter[&ch1].scenes.contains(&sc1));
    assert!(moved.chapter[&ch2].scenes.contains(&sc1));
    assert!(moved.scene[&sc1].fragments.contains(&f1));

    let expected_tree = snapshot_tree(&root);
    let f1_versions = version_count(&paths, &f1);
    assert!(batch_dir_names(&root).is_empty());

    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let stale = expect_stale(outcome);
    assert_eq!(stale, vec![f1.clone()], "过期的必须是挪走场景里的片段");

    assert_tree_unchanged(&root, &expected_tree);
    assert_eq!(version_count(&paths, &f1), f1_versions);
    assert!(batch_dir_names(&root).is_empty());
}

/// 两卷的书，`Volume{order:1}` 预览命中第一卷的场景 → 把该场景挪进第二卷
/// 的章 → Stale。范围归属按计划里的旧章节查卷号不会被放过：旧章已不再
/// 挂着这个场景，阅读序核对必须拦下，否则会按第一卷的旧归属继续改写
#[test]
fn scene_moved_into_other_volume_volume_plan_is_stale() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    write_volume_outline(&paths);
    let (ch1, sc1) = make_scene(&paths, "第一章");
    let f1 = mutations::create_fragment(&paths, &sc1, "目标在第一卷。目标再来。").unwrap();
    let (ch2, sc2) = make_scene(&paths, "第二章");
    let _f2 = mutations::create_fragment(&paths, &sc2, "第二卷也有目标。").unwrap();
    write_chapters_toml(&paths, &ch1, 1, &ch2, 2);

    let plan = replace::preview(
        &root,
        &opts("目标", "改写"),
        &ReplaceScope::Volume { order: 1 },
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    assert_eq!(plan.fragments.len(), 1);
    assert_eq!(plan.fragments[0].fragment_id, f1);
    assert_eq!(plan.fragments[0].scene_id, sc1);
    assert_eq!(plan.fragments[0].chapter_id, ch1);
    assert_eq!(plan.fragments[0].volume_order, 1);

    // 用户把命中场景挪进第二卷的章（ch2）：场景现在真实属于第二卷，
    // 与计划的 Volume{1} 范围不符
    let mut structure = read_structure(&paths);
    structure
        .chapter
        .get_mut(&ch1)
        .unwrap()
        .scenes
        .retain(|s| s != &sc1);
    structure
        .chapter
        .get_mut(&ch2)
        .unwrap()
        .scenes
        .push(sc1.clone());
    save_structure(&paths, &structure);

    let expected_tree = snapshot_tree(&root);
    let f1_versions = version_count(&paths, &f1);
    assert!(batch_dir_names(&root).is_empty());

    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let stale = expect_stale(outcome);
    assert_eq!(stale, vec![f1.clone()], "过期的必须是挪进第二卷的场景");

    assert_tree_unchanged(&root, &expected_tree);
    assert_eq!(version_count(&paths, &f1), f1_versions);
    assert!(batch_dir_names(&root).is_empty());
}

// ============================================================================
// 命中原文核对：计划 matched / 区间与正文对不上 → Err，零写入
// ============================================================================

/// 用 `replace::register_plan` 登记指纹与盘面一致、但命中原文 / 区间与正文
/// 对不上的计划：`replace::execute` 返回 `Err`（带片段 ID 与「计划已过期」），
/// 磁盘逐字节不变、无批次记录。指纹核对之外这是执行前的最后一道防线
#[test]
fn plan_with_stale_matched_text_is_rejected_without_writes() {
    let _serial = lock();
    let (dir, paths) = setup_project();
    let root = dir.path().to_path_buf();
    let (ch, sc) = make_scene(&paths, "第一章");
    let f = mutations::create_fragment(&paths, &sc, "目标在开头。").unwrap();

    // 真实引擎算一份计划（指纹与盘面一致；引擎级 preview 不登记计划表，
    // 只登记下面两份改坏的变体，控制本文件的计划表占用），再登记两份
    // 「改坏」的变体
    let plan = replace_engine::preview(&root, &opts("目标", "改写"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1);

    // 变体 1：matched 与正文区间不一致（正文对应区间仍是「目标」）
    let mut bad_matched = plan.clone();
    bad_matched.plan_id = "p-bad-matched".into();
    bad_matched.matches[0].matched = "别的内容".into();
    replace::register_plan(bad_matched);

    // 变体 2：区间指到别处（仍是合法区间、字符边界，但原文不再是「目标」）
    // 正文「目标在开头。\n」：在 占 6..9
    let mut bad_range = plan.clone();
    bad_range.plan_id = "p-bad-range".into();
    bad_range.matches[0].start = 6;
    bad_range.matches[0].end = 9;
    replace::register_plan(bad_range);

    let expected_tree = snapshot_tree(&root);
    let versions = version_count(&paths, &f);
    assert!(batch_dir_names(&root).is_empty());

    let err = replace::execute(&root, "p-bad-matched", &Selection::All).unwrap_err();
    match &err {
        StudioError::Config(msg) => {
            assert!(msg.contains(&f), "错误要带片段 ID：{msg}");
            assert!(msg.contains("计划已过期"), "错误要说明计划过期：{msg}");
        }
        other => panic!("期望 Config 错误，实际：{other:?}"),
    }

    let err = replace::execute(&root, "p-bad-range", &Selection::All).unwrap_err();
    match &err {
        StudioError::Config(msg) => {
            assert!(msg.contains("计划已过期"), "错误要说明计划过期：{msg}");
        }
        other => panic!("期望 Config 错误，实际：{other:?}"),
    }

    assert_tree_unchanged(&root, &expected_tree);
    assert_eq!(version_count(&paths, &f), versions);
    assert!(batch_dir_names(&root).is_empty());
    // 章节定义仍在（借用确认结构未被改动影响断言本身）
    assert!(read_structure(&paths).chapter.contains_key(&ch));
}

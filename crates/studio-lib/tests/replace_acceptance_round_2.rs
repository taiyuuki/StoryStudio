// 独立验收回归（第二轮返修验收附件 acceptance_round_2.rs 原样纳入，由主管登记）：
// 提交窗口里外部稿件的保全（单次换稿 / 连续两份不同换稿 / 换回失败）与
// 进度日志不可写时失败回执的变更列表。只创建临时书。
// 验收要求：这 5 项断言不得修改；若更改提交策略需迁移注入点并保持同等场景覆盖。
use std::{cell::Cell, fs, path::Path, rc::Rc};
use story_studio_lib::{
    journal::test_hooks::{self as commit, Stage},
    mutations::*,
    replace::*,
    replace_batch::test_hooks::{self as tx, Fault},
    ProjectPaths,
};

fn book(count: usize) -> (tempfile::TempDir, Vec<String>, String) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    story_project_format::init_project(p, "独立验收").unwrap();
    let paths = ProjectPaths::new(p);
    let ch = create_chapter(&paths, "庭院").unwrap();
    let sc = create_scene(&paths, &ch, "初见", None).unwrap();
    let ids = (0..count)
        .map(|_| create_fragment(&paths, &sc, "沈清秋在门外。").unwrap())
        .collect();
    let plan = preview(
        p,
        &MatchOptions {
            query: "沈清秋".into(),
            replacement: "沈知秋".into(),
            regex: false,
            case_sensitive: true,
        },
        &ReplaceScope::All,
    )
    .unwrap();
    (dir, ids, plan.plan_id)
}
fn contains_copy(root: &Path, expected: &[u8]) -> bool {
    fs::read_dir(root).unwrap().flatten().any(|entry| {
        let p = entry.path();
        if p.is_dir() {
            contains_copy(&p, expected)
        } else {
            fs::read(&p).unwrap() == expected
        }
    })
}
enum Race {
    Single,
    Move,
    TwoSaves,
}
fn race(mode: Race) {
    let (temp, ids, plan) = book(1);
    let root = temp.path();
    let file = ProjectPaths::new(root).file_for_id(&ids[0]).unwrap();
    let old = fs::read_to_string(&file).unwrap();
    let first = old.replace("沈清秋在门外", "李明月在屋内");
    let second = old.replace("沈清秋在门外", "柳如烟在廊下");
    let path = file.clone();
    let external_a = first.clone();
    let external_b = second.clone();
    let hits = Rc::new(Cell::new(0));
    let hook_hits = hits.clone();
    let move_file = matches!(mode, Race::Move);
    let second_save = matches!(mode, Race::TwoSaves);
    commit::set_before_commit(Some(Box::new(move |target, stage| {
        if target != path || stage != Stage::BeforeSwap {
            return;
        }
        hook_hits.set(hook_hits.get() + 1);
        let save = |text: &str| {
            let tmp = target.with_extension("new");
            fs::write(&tmp, text).unwrap();
            fs::rename(tmp, target).unwrap();
            assert_eq!(fs::read_to_string(target).unwrap(), text);
        };
        match hook_hits.get() {
            1 => save(&external_a),
            2 if move_file => {
                fs::rename(target, target.with_extension("moved")).unwrap();
                assert!(contains_copy(
                    target.parent().unwrap(),
                    external_a.as_bytes()
                ));
            }
            2 if second_save => save(&external_b),
            _ => {}
        }
    })));
    let result = execute(root, &plan, &Selection::All).unwrap();
    commit::set_before_commit(None);
    assert!(
        hits.get() >= 2,
        "环境没有进入换回路径，请核对文件系统或注入点"
    );
    assert!(matches!(
        result,
        ExecuteOutcome::Failed { .. } | ExecuteOutcome::Stale { .. }
    ));
    assert!(
        contains_copy(root, first.as_bytes()),
        "无法找回已确认写入的外部稿件。回执 {result:?}"
    );
    if second_save {
        assert!(
            contains_copy(root, second.as_bytes()),
            "第二份外部稿件也必须可找回"
        );
    } else if !move_file {
        assert_eq!(fs::read_to_string(file).unwrap(), first);
    }
}
#[test]
fn one_external_save_is_kept() {
    race(Race::Single)
}
#[test]
fn both_distinct_external_saves_are_kept() {
    race(Race::TwoSaves)
}
#[test]
fn external_save_survives_restore_error() {
    race(Race::Move)
}

fn log_error(action: RecoverAction, n: usize) {
    let (temp, ids, plan) = book(3);
    let root = temp.path();
    tx::set_fault(Some(Fault::CrashAfterWrites { nth: n }));
    let _ = execute(root, &plan, &Selection::All).unwrap();
    tx::set_fault(None);
    let batch = list_batches(root).unwrap().remove(0);
    let log = root
        .join(".novelstudio/replace/batches")
        .join(&batch.id)
        .join("progress.log");
    fs::rename(&log, log.with_extension("orig")).unwrap();
    fs::create_dir(&log).unwrap();
    let paths = ProjectPaths::new(root);
    let read = || {
        ids.iter()
            .map(|id| fs::read(paths.file_for_id(id).unwrap()).unwrap())
            .collect::<Vec<_>>()
    };
    let before = read();
    let outcome = recover(root, &batch.id, action).unwrap();
    let after = read();
    let actual = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| before[*i] != after[*i])
        .map(|(_, id)| id.clone())
        .collect::<Vec<_>>();
    let RecoverOutcome::Failed {
        changed_fragment_ids,
        ..
    } = outcome
    else {
        panic!("进度日志不可写时应明确报告失败。{outcome:?}")
    };
    assert_eq!(
        changed_fragment_ids, actual,
        "失败回执的变更列表须与操作前后文件差异一致"
    );
}
#[test]
fn complete_log_error_reports_real_changes() {
    log_error(RecoverAction::Complete, 1)
}
#[test]
fn rollback_log_error_reports_real_changes() {
    log_error(RecoverAction::Rollback, 3)
}

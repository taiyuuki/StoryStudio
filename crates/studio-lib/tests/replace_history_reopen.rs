// 独立验收回归（第三轮返修验收附件 replace_history_reopen.rs 原样纳入，由主管登记）：
// 批量替换中止后，实际保留的外部稿件副本路径必须能从批次历史与详情中找回（正常
// 保全目录、备用 .tmp、重开项目）。只在临时项目中写入。
// 验收要求：断言不得修改；如以后提供专门的查询接口可改用，同时保留「真实文件
// 内容」与「重开后可定位」两项断言。
use std::{fs, path::Path};
use story_studio_lib::{journal::test_hooks as hook, mutations::*, replace::*, ProjectPaths};
fn run_case(backup_dir_unavailable: bool, verify_history: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    story_project_format::init_project(root, "复验历史中的副本位置").unwrap();
    let paths = ProjectPaths::new(root);
    let ch = create_chapter(&paths, "渡口").unwrap();
    let sc = create_scene(&paths, &ch, "相遇", None).unwrap();
    let id = create_fragment(&paths, &sc, "旧名出门。").unwrap();
    let path = paths.file_for_id(&id).unwrap();
    let old = fs::read_to_string(&path).unwrap();
    let first = old.replace("旧名出门", "甲稿进门");
    let second = old.replace("旧名出门", "乙稿进门");
    let plan = preview(
        root,
        &MatchOptions {
            query: "旧名".into(),
            replacement: "新名".into(),
            case_sensitive: false,
            regex: false,
        },
        &ReplaceScope::All,
    )
    .unwrap();
    let raced = root.join(".novelstudio/replace/raced");
    if backup_dir_unavailable {
        fs::create_dir_all(raced.parent().unwrap()).unwrap();
        fs::write(&raced, "模拟备份目录不可用").unwrap();
    }
    let first_copy = first.clone();
    let second_copy = second.clone();
    let target = path.clone();
    let mut hit = 0;
    hook::set_before_commit(Some(Box::new(move |p, stage| {
        if p != target || stage != hook::Stage::BeforeSwap {
            return;
        }
        hit += 1;
        if hit <= 2 {
            let edit = p.with_extension("ext");
            fs::write(&edit, if hit == 1 { &first_copy } else { &second_copy }).unwrap();
            fs::rename(edit, p).unwrap();
        }
    })));
    let outcome = execute(root, &plan.plan_id, &Selection::All);
    hook::set_before_commit(None);
    let ExecuteOutcome::Failed {
        batch: Some(batch),
        message,
        ..
    } = outcome.unwrap()
    else {
        panic!("预期执行中止并报告外部换稿")
    };
    let primary = fs::read_to_string(&path).unwrap();
    assert!(primary == first || primary == second);
    let extra = if primary == first { second } else { first };
    let files = |dir: &Path| {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
    };
    let saved = files(&raced)
        .chain(files(path.parent().unwrap()))
        .find(|file| fs::read(file).unwrap_or_default() == extra.as_bytes())
        .expect("必须能找回另一份外部内容");
    let name = saved.file_name().unwrap().to_string_lossy();
    assert!(message.contains(name.as_ref()), "即时回执缺少副本位置");
    if verify_history {
        let rows = list_batches(root).unwrap();
        let row = rows.iter().find(|row| row.id == batch.id).unwrap();
        let detail = batch_detail(root, &batch.id).unwrap();
        let serialized = serde_json::to_string(&(row, detail)).unwrap();
        assert!(
            serialized.contains(name.as_ref()),
            "副本 {name} 仍在，历史和详情都没有保留该文件名。历史摘要 {:?}",
            row.message
        );
    }
}
#[test]
fn two_versions_remain_readable() {
    run_case(false, false)
}
#[test]
fn history_locates_preserved_copy() {
    run_case(false, true)
}
#[test]
fn history_locates_fallback_copy() {
    run_case(true, true)
}

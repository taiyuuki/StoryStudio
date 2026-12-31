// 独立验收回归（第四轮返修验收附件 unwritable.rs 与 win_manifest.py 的两条失败
// 断言，由主管登记为正式回归）：
// 1. 批次目录只读、副本记录没能写进清单时，回执不得承诺「可在历史里找回」，
//    必须当场给出每份副本的完整位置；重开后历史如实反映盘上清单。
// 2. 清单里的相对路径是 Windows 反斜杠形态时，项目搬到别的系统后仍能按接口
//    返回的路径实际读到副本，内容逐字一致。
// 只在临时项目中写入；需要 Unix 权限位。
#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use story_studio_lib::replace::{
    batch_detail, execute, list_batches, preview, ExecuteOutcome, MatchOptions, ReplaceScope,
    Selection,
};
use story_studio_lib::{journal::test_hooks as j, mutations::*, ProjectPaths};

const SEED: &str = "沈清秋在门外。";
const EXTERNAL_A_BODY: &str = "外部稿甲在屋内";
const EXTERNAL_B_BODY: &str = "外部稿乙在廊下";

/// 临时项目：一个片段 + 一份全书预览；返回片段文件与计划 ID
fn book(root: &Path) -> (PathBuf, String) {
    story_project_format::init_project(root, "跨进程复验").unwrap();
    let paths = ProjectPaths::new(root);
    let ch = create_chapter(&paths, "庭院").unwrap();
    let sc = create_scene(&paths, &ch, "初见", None).unwrap();
    let id = create_fragment(&paths, &sc, SEED).unwrap();
    let file = paths.file_for_id(&id).unwrap();
    let plan = preview(
        root,
        &MatchOptions {
            query: "沈清秋".into(),
            replacement: "沈知秋".into(),
            case_sensitive: false,
            regex: false,
        },
        &ReplaceScope::All,
    )
    .unwrap();
    (file, plan.plan_id)
}

/// 在当前线程装钩子并执行替换（故障钩子是线程局部的；每个 #[test] 本身
/// 就跑在自己的线程上，时序与独立验收脚本完全一致），返回后卸下钩子
fn execute_with_hook(
    root: &Path,
    plan_id: &str,
    hook: impl FnMut(&Path, j::Stage) + 'static,
) -> ExecuteOutcome {
    j::set_before_commit(Some(Box::new(hook)));
    let outcome = execute(root, plan_id, &Selection::All).unwrap();
    j::set_before_commit(None);
    outcome
}

/// 目录里内容含 `needle` 的文件（非递归）
fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| fs::read_to_string(p).unwrap_or_default().contains(needle))
        .collect()
}

/// 另起进程重开项目（真实的重开），取回批次列表与详情 JSON：探针就是本测试
/// 二进制本身——带 `--probe <root> <batch_id>` 参数时只打开项目、打印两段 JSON
fn reopen_in_new_process(root: &Path, batch_id: &str) -> (serde_json::Value, serde_json::Value) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "probe_entry",
            "--ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("STORYSTUDIO_REPLACE_PROBE_ROOT", root)
        .env("STORYSTUDIO_REPLACE_PROBE_BATCH", batch_id)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "探针进程失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let start = text.find("PROBE_BEGIN").expect("PROBE_BEGIN");
    let json = &text[start + "PROBE_BEGIN".len()..];
    let end = json.find("PROBE_END").expect("PROBE_END");
    let mut parts = json[..end].split('\n').filter(|l| !l.trim().is_empty());
    let history = serde_json::from_str(parts.next().expect("history json")).unwrap();
    let detail = serde_json::from_str(parts.next().expect("detail json")).unwrap();
    (history, detail)
}

/// 独立验收的时序（unwritable.rs · double）：首次外部保存甲；第二次交换前把
/// 该批次目录设为只读（保全目录仍可写）再外部保存乙。即时回执必须当场给出
/// 副本位置、不得承诺可在历史定位；另起进程重开后历史如实反映盘上清单
#[test]
fn unwritable_batch_dir_never_promises_history_can_locate_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let (file, plan_id) = book(&root);
    let batches = root.join(".novelstudio/replace/batches");
    // 两份外部稿都从事先读好的原稿算出（第二次交换前盘上已是甲，不能再从
    // 盘面替换）
    let seed = fs::read_to_string(&file).unwrap();
    let external_a = seed.replace(SEED, EXTERNAL_A_BODY);
    let external_b = seed.replace(SEED, EXTERNAL_B_BODY);
    let hook_file = file.clone();
    let hook_batches = batches.clone();
    let mut hits = 0usize;
    let outcome = execute_with_hook(&root, &plan_id, move |path, stage| {
        if path != hook_file || stage != j::Stage::BeforeSwap {
            return;
        }
        hits += 1;
        let save = |value: &str| {
            let t = path.with_extension("ext");
            fs::write(&t, value).unwrap();
            fs::rename(&t, path).unwrap();
        };
        if hits == 1 {
            save(&external_a);
        }
        if hits == 2 {
            let dir = fs::read_dir(&hook_batches)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
            save(&external_b);
        }
    });
    let ExecuteOutcome::Failed {
        batch: Some(batch),
        message,
        ..
    } = outcome
    else {
        panic!("双重竞写 + 目录只读必须报失败，实际：{outcome:?}")
    };

    // 盘面：原位置是外部稿甲；外部稿乙保全在 raced/，恰好一份
    let a = fs::read_to_string(&file).unwrap();
    assert!(a.contains(EXTERNAL_A_BODY), "原位置应是外部稿甲：{a:?}");
    let raced = root.join(".novelstudio/replace/raced");
    let copies = files_containing(&raced, EXTERNAL_B_BODY);
    assert_eq!(copies.len(), 1, "外部稿乙恰好保全一份：{copies:?}");

    // 回执：不得承诺「见修改记录」——目录只读期间清单写不进去；必须当场写出
    // 每份副本的完整路径
    assert!(
        !message.contains("见修改记录"),
        "记录未落盘时不得承诺可在历史找回：{message}"
    );
    assert!(message.contains("历史记录保存失败"), "{message}");
    let copy = copies[0].display().to_string();
    assert!(
        message.contains(copy.as_str()),
        "回执必须当场写出副本的完整路径 {copy}：{message}"
    );

    // execute 已返回，恢复权限后另起进程重开：接口正常返回，历史如实反映
    // 盘上清单——这次确实没记上，所以为空；不会报错、不会丢批次
    let dir = root.join(".novelstudio/replace/batches").join(&batch.id);
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
    let (history, detail) = reopen_in_new_process(&root, &batch.id);
    assert_eq!(history[0]["id"], batch.id.as_str());
    assert_eq!(detail["summary"]["id"], batch.id.as_str());
    let manifest = fs::read_to_string(dir.join("manifest.json")).unwrap();
    assert!(
        !manifest.contains("raced/f_0001") && !manifest.contains("raced\\f_0001"),
        "目录只读期间清单不应被改写：{manifest}"
    );
}

/// 跨系统迁移（win_manifest.py）：把清单里副本的相对路径改成 Windows 反斜杠
/// 形态（在 Windows 上写出的旧记录搬到 macOS），另起进程经 open_project /
/// list_batches / batch_detail 重读；按接口返回的 path 拼上项目根必须能实际
/// 读到副本，内容与预期逐字一致
#[test]
fn windows_style_relative_path_still_locates_copy_after_migration() {
    let tmp = tempfile::tempdir().unwrap();
    let original = tmp.path().join("原项目");
    fs::create_dir(&original).unwrap();
    let (file, plan_id) = book(&original);
    // 产生一份真实副本：连续两次不同的外部保存（第二份进 raced/，原位置留第一份）
    let seed = fs::read_to_string(&file).unwrap();
    let external_a = seed.replace(SEED, EXTERNAL_A_BODY);
    let external_b = seed.replace(SEED, EXTERNAL_B_BODY);
    let a = external_b.clone();
    let hook_file = file.clone();
    let mut hits = 0usize;
    let outcome = execute_with_hook(&original, &plan_id, move |path, stage| {
        if path != hook_file || stage != j::Stage::BeforeSwap {
            return;
        }
        hits += 1;
        let save = |value: &str| {
            let t = path.with_extension("ext");
            fs::write(&t, value).unwrap();
            fs::rename(&t, path).unwrap();
        };
        if hits == 1 {
            save(&external_a);
        }
        if hits == 2 {
            save(&external_b);
        }
    });
    let ExecuteOutcome::Failed {
        batch: Some(batch), ..
    } = outcome
    else {
        panic!("{outcome:?}")
    };
    // 副本是第二份外部稿乙（第一份在原位置）
    let row = &list_batches(&original).unwrap()[0];
    assert_eq!(row.id, batch.id);
    let copy = &row.preserved_copies[0];
    assert!(
        !copy.path.contains('\\'),
        "新写出的相对路径按 / 分隔：{}",
        copy.path
    );
    let rel = Path::new(&copy.path);
    assert!(rel.is_relative());
    assert_eq!(fs::read_to_string(original.join(rel)).unwrap(), a);

    // 整目录搬迁到含中文和空格的路径，再把清单改成 Windows 形态（模拟在
    // Windows 上写出的旧记录）
    let dest = tmp.path().join("项目搬迁 测试").join("Windows 移入");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    copy_dir_recursive(&original, &dest);
    let manifest_path = dest
        .join(".novelstudio/replace/batches")
        .join(&batch.id)
        .join("manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    for field in ["preserved", "summary"] {
        let list = if field == "summary" {
            &mut manifest["summary"]["preservedCopies"]
        } else {
            &mut manifest["preserved"]
        };
        for c in list.as_array_mut().unwrap() {
            let win = c["path"].as_str().unwrap().replace('/', "\\");
            c["path"] = serde_json::Value::String(win);
            c["absolutePath"] =
                serde_json::Value::String(format!("C:\\书稿\\{}", c["path"].as_str().unwrap()));
        }
    }
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    // 另起进程重开：接口返回的 path 是可移植形态，拼上项目根能实际读到副本
    let (history, detail) = reopen_in_new_process(&dest, &batch.id);
    let copies = history[0]["preservedCopies"].as_array().unwrap();
    assert_eq!(copies.len(), 1, "{history}");
    assert_eq!(
        &history[0]["preservedCopies"],
        &detail["summary"]["preservedCopies"]
    );
    let path_from_api = copies[0]["path"].as_str().unwrap();
    assert!(
        !path_from_api.contains('\\'),
        "接口返回的相对路径应为可移植形态：{path_from_api}"
    );
    let real = dest.join(path_from_api);
    assert_eq!(
        fs::read_to_string(&real).unwrap(),
        a,
        "按接口返回的路径必须读到副本（{}）",
        real.display()
    );
    // Windows 绝对路径（旧位置的 absolutePath）原样保留
    assert!(copies[0]["absolutePath"]
        .as_str()
        .unwrap()
        .starts_with("C:\\书稿\\"));
}

/// 递归复制目录（跨系统搬迁用例）
fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

/// 探针入口：另起进程的「重开」靠它——父测试用环境变量指定项目与批次，子进程
/// 以 `--exact probe_entry --ignored` 只运行这一条；它打开项目后把 history /
/// detail 两段 JSON 打到 stdout。正常运行时它是 ignored 且环境变量不存在，不做事
#[test]
#[ignore = "探针入口：只在另起进程的重开用例里由环境变量驱动"]
fn probe_entry() {
    let (Ok(root), Ok(batch_id)) = (
        std::env::var("STORYSTUDIO_REPLACE_PROBE_ROOT"),
        std::env::var("STORYSTUDIO_REPLACE_PROBE_BATCH"),
    ) else {
        return;
    };
    let root = Path::new(&root);
    let _opened = story_studio_lib::open_project(root).unwrap();
    let history = list_batches(root).unwrap();
    let detail = batch_detail(root, &batch_id).unwrap();
    println!("PROBE_BEGIN");
    println!("{}", serde_json::to_string(&history).unwrap());
    println!("{}", serde_json::to_string(&detail).unwrap());
    println!("PROBE_END");
}

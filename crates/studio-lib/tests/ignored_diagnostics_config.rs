//! 单条诊断例外表的配置边界（#8/F14、F15、F17、F22）：
//! 手写配置与写接口共用同一有效性规则；坏例外表不能拖垮可读的规则覆盖；
//! 列表状态/计数与实际过滤一致；增删只动目标条目。
//!
//! 夹具：两个场景各自引用了不存在的 POV 角色（同码 orphan_pov_target、不同目标）。
//! 默认级别为 error；用 severity_overrides 降为 warning 才可忽略。

use story_studio_lib::diagnostic_ignore::test_hooks;
use story_studio_lib::diagnostic_ignore::{
    ignore_diagnostic, list_ignores, restore_ignore, IgnoreRequest,
};
use story_studio_lib::error::StudioError;
use story_studio_lib::{compile_project, compile_project_full};

const POV_STRUCTURE: &str = r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01", "sc_01_02"]

[scene.sc_01_01]
title = "开场"
pov = "c_missing"

[scene.sc_01_02]
title = "回忆"
pov = "c_other_missing"
"#;

const WARN_OVERRIDE: &str = "[severity_overrides]\norphan_reference = \"warning\"\n";

fn pov_project(compiler_toml: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    story_project_format::init_project(dir, "t").unwrap();
    std::fs::write(dir.join("structure.toml"), POV_STRUCTURE).unwrap();
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/compiler.toml"), compiler_toml).unwrap();
    tmp
}

fn scene_of(d: &story_compiler::Diagnostic) -> &str {
    d.loc.structure.as_ref().map(|s| s.as_str()).unwrap_or("")
}

fn orphan_povs(result: &story_studio_lib::CompileResult) -> Vec<(&str, Severity)> {
    result
        .diagnostics
        .0
        .iter()
        .filter(|d| d.code.as_str() == "orphan_pov_target")
        .map(|d| (scene_of(d), d.severity))
        .collect()
}

use story_compiler::Severity;

// ---------------------------------------------------------------------------
// F14：ignored_diagnostics 类型错误的 TOML 不能连带取消合法的规则覆盖
// ---------------------------------------------------------------------------

/// 顶层 `ignored_diagnostics = "坏值"` 使整个文档反序列化失败；
/// 编译必须仍读到 `[severity_overrides]`，不能把作者的合法降级悄悄变回 Error。
#[test]
fn broken_ignored_table_does_not_drop_valid_severity_override() {
    let tmp = pov_project(
        "ignored_diagnostics = \"坏值\"\n[severity_overrides]\nduplicate_symbol = \"error\"\norphan_reference = \"warning\"\n",
    );
    let dir = tmp.path();

    let result = compile_project(dir).unwrap();
    let orphans = orphan_povs(&result);
    assert_eq!(orphans.len(), 2, "两条 orphan_pov_target 都应报出");
    assert!(
        orphans.iter().all(|(_, s)| *s == Severity::Warning),
        "坏例外表不得让合法的 warning 覆盖失效: {orphans:?}"
    );
    assert_eq!(result.ignored_count, 0);

    // 写侧仍然拒绝损坏文件，且绝不覆盖
    let before = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert!(matches!(list_ignores(dir), Err(StudioError::Config(_))));
    let req = IgnoreRequest::for_diagnostic(&result.diagnostics.0[0], "回忆");
    assert!(matches!(
        ignore_diagnostic(dir, &req),
        Err(StudioError::Config(_))
    ));
    assert!(matches!(
        restore_ignore(dir, "nope"),
        Err(StudioError::Config(_))
    ));
    let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert_eq!(after, before, "损坏配置不得被覆盖");
}

// ---------------------------------------------------------------------------
// F15：手写例外不得吞掉无具体目标 / 无原因的诊断（与写接口同一规则）
// ---------------------------------------------------------------------------

fn thread_project(ignored_toml: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    story_project_format::init_project(dir, "t").unwrap();
    let paths = story_project_format::ProjectPaths::new(dir);
    std::fs::write(
        paths.threads_toml(),
        "[[thread]]\nid = \"th_letter\"\ntitle = \"神秘信\"\npriority = \"main\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/compiler.toml"), ignored_toml).unwrap();
    tmp
}

const UNUSED_THREAD_MSG: &str =
    "线索 '神秘信' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）";

#[test]
fn handwritten_entry_without_target_or_reason_never_hides_a_diagnostic() {
    // 对照：没有例外表时 Hint 照常报出
    let plain = thread_project("");
    let hints = || {
        compile_project(plain.path())
            .unwrap()
            .diagnostics
            .0
            .iter()
            .filter(|d| d.code.as_str() == "unused_thread")
            .count()
    };
    assert_eq!(hints(), 1, "夹具应产生 1 条 unused_thread Hint");

    for (label, entry) in [
        ("无目标无原因", format!(
            "[[ignored_diagnostics]]\nsource = \"compiler:thread_checks\"\ncode = \"unused_thread\"\nevidence = \"{UNUSED_THREAD_MSG}\"\nseverity = \"hint\"\n"
        )),
        ("有目标无原因", format!(
            "[[ignored_diagnostics]]\nsource = \"compiler:thread_checks\"\ncode = \"unused_thread\"\nevidence = \"{UNUSED_THREAD_MSG}\"\nseverity = \"hint\"\nreason = \"   \"\nentity = \"th_letter\"\n"
        )),
    ] {
        let tmp = thread_project(&entry);
        let dir = tmp.path();
        let result = compile_project(dir).unwrap();
        assert_eq!(
            result
                .diagnostics
                .0
                .iter()
                .filter(|d| d.code.as_str() == "unused_thread")
                .count(),
            1,
            "{label}：手写例外不得吞掉诊断"
        );
        assert_eq!(result.ignored_count, 0, "{label}");

        // 列表保留审计记录但不计入生效，且仍可恢复
        let list = list_ignores(dir).unwrap();
        assert_eq!(list.entries.len(), 1, "{label}");
        assert!(!list.entries[0].active, "{label}");
        assert_eq!(list.suppressed_count, 0, "{label}");
        let restored = restore_ignore(dir, &list.entries[0].id).unwrap();
        assert!(restored.entries.is_empty(), "{label}：应能恢复");
    }
}

// ---------------------------------------------------------------------------
// F17：诊断升为 Error 后，列表不得仍显示「生效中」，计数与实际过滤一致
// ---------------------------------------------------------------------------

#[test]
fn escalated_entry_is_listed_as_paused_not_active_and_still_restorable() {
    use story_studio_lib::diagnostic_ignore::IgnoreState;
    let tmp = pov_project(WARN_OVERRIDE);
    let dir = tmp.path();
    let d = compile_project(dir).unwrap().diagnostics.0[0].clone();
    let list = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(&d, "回忆场景")).unwrap();
    assert_eq!(list.suppressed_count, 1);
    assert_eq!(list.entries[0].state, IgnoreState::Active);
    assert_eq!(compile_project_full(dir).unwrap().ignored_count, 1);

    // 升级为 Error：实际过滤保留 Error、ignored_count=0
    std::fs::write(
        dir.join("config/compiler.toml"),
        std::fs::read_to_string(dir.join("config/compiler.toml"))
            .unwrap()
            .replace(
                "orphan_reference = \"warning\"",
                "orphan_reference = \"error\"",
            ),
    )
    .unwrap();
    let escalated = compile_project(dir).unwrap();
    assert_eq!(escalated.ignored_count, 0);
    assert_eq!(orphan_povs(&escalated).len(), 2);

    // 列表必须与之一致：记录保留供审计，但不再显示生效中
    let list = list_ignores(dir).unwrap();
    assert_eq!(list.entries.len(), 1, "升级不自动删例外（审计）");
    assert!(!list.entries[0].active, "升级后不得显示生效中");
    assert_eq!(list.entries[0].state, IgnoreState::Escalated);
    assert_eq!(list.suppressed_count, 0, "计数应与实际过滤一致");

    // 仍可恢复
    let restored = restore_ignore(dir, &list.entries[0].id).unwrap();
    assert!(restored.entries.is_empty());
}

// ---------------------------------------------------------------------------
// F22：增删一条例外只改目标条目，其余条目的未知字段与批注原样保留
// ---------------------------------------------------------------------------

#[test]
fn restore_and_ignore_only_touch_the_target_entry() {
    // 第一条：手写，带扩展字段与行内批注；第二条由面板写入后撤销
    let handwritten = format!(
        "# 作者批注\n[severity_overrides]\norphan_reference = \"warning\"\n\n[[ignored_diagnostics]]\nsource = \"compiler:orphan_reference\"\ncode = \"orphan_pov_target\"\nstructure = \"sc_01_02\"\nevidence = \"{}\"\nseverity = \"warning\"\nreason = \"回忆场景\"  # 回忆里出现的角色\nreviewer = \"甲\"\nignoredAt = 1700000000000\n",
        "Scene sc_01_02 的 pov 引用了不存在的角色 c_other_missing"
    );
    let tmp = pov_project(&handwritten);
    let dir = tmp.path();

    // 经接口新增一条（sc_01_01）：既有条目的扩展字段与批注不得丢失
    let d = compile_project(dir)
        .unwrap()
        .diagnostics
        .0
        .into_iter()
        .find(|d| scene_of(d) == "sc_01_01")
        .unwrap();
    let list = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(&d, "开场")).unwrap();
    let second_id = list
        .entries
        .iter()
        .find(|e| e.entry.structure.as_deref() == Some("sc_01_01"))
        .unwrap()
        .id
        .clone();
    let after_add = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    for keep in [
        "# 作者批注",
        "# 回忆里出现的角色",
        "reviewer = \"甲\"",
        "sc_01_02",
        "ignoredAt = 1700000000000",
        "[[ignored_diagnostics]]\nsource = \"compiler:orphan_reference\"\ncode = \"orphan_pov_target\"\nstructure = \"sc_01_01\"",
    ] {
        assert!(after_add.contains(keep), "新增后应保留 {keep:?}: {after_add}");
    }

    // 撤销第二条：第一条仍分毫不动
    let restored = restore_ignore(dir, &second_id).unwrap();
    assert_eq!(restored.entries.len(), 1);
    let after_remove = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert_eq!(
        after_remove, handwritten,
        "撤销第二条不得改写第一条的扩展字段与批注"
    );
    // 第一条仍生效（它是合法手写条目）
    let result = compile_project(dir).unwrap();
    assert_eq!(result.ignored_count, 1);
    assert_eq!(orphan_povs(&result).len(), 1);
}

/// 作者把例外写成合法的内联数组时，增删同样只动目标条目
#[test]
fn inline_array_form_is_edited_in_place() {
    let handwritten = format!(
        "ignored_diagnostics = [ {{ source = \"compiler:orphan_reference\", code = \"orphan_pov_target\", structure = \"sc_01_02\", evidence = \"{}\", severity = \"warning\", reason = \"回忆场景\", reviewer = \"甲\" }} ]\n\n[severity_overrides]\norphan_reference = \"warning\"\n",
        "Scene sc_01_02 的 pov 引用了不存在的角色 c_other_missing"
    );
    let tmp = pov_project(&handwritten);
    let dir = tmp.path();
    let d = compile_project(dir)
        .unwrap()
        .diagnostics
        .0
        .into_iter()
        .find(|d| scene_of(d) == "sc_01_01")
        .unwrap();
    let list = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(&d, "开场")).unwrap();
    assert_eq!(list.entries.len(), 2);
    let added = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert!(
        added.contains("reviewer = \"甲\"") && added.contains("reason = \"回忆场景\""),
        "{added}"
    );

    let id = list.entries[1].id.clone();
    assert_eq!(restore_ignore(dir, &id).unwrap().entries.len(), 1);
    let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert!(
        after.contains("reviewer = \"甲\""),
        "撤销不得改写既有条目: {after}"
    );
    assert!(!after.contains("sc_01_01"), "{after}");
    assert_eq!(compile_project(dir).unwrap().ignored_count, 1);
}

// ---------------------------------------------------------------------------
// #23/F2：两次读取之间文件被外部改写时，必须按内容在将编辑的那份文档上重新定位
// ---------------------------------------------------------------------------

fn entry_toml(scene: &str, target: &str, reason: &str, reviewer: &str) -> String {
    format!(
        "[[ignored_diagnostics]]\nsource = \"compiler:orphan_reference\"\ncode = \"orphan_pov_target\"\nstructure = \"{scene}\"\nevidence = \"Scene {scene} 的 pov 引用了不存在的角色 {target}\"\nseverity = \"warning\"\nreason = \"{reason}\"\nreviewer = \"{reviewer}\"\nignoredAt = 1700000000000\n",
    )
}

const A_ENTRY: &str = "sc_01_01";
const B_ENTRY: &str = "sc_01_02";

fn two_entry_file() -> String {
    format!(
        "# 作者批注\n[severity_overrides]\norphan_reference = \"warning\"\n\n{}\n{}",
        entry_toml(A_ENTRY, "c_missing", "开场", "甲"),
        entry_toml(B_ENTRY, "c_other_missing", "回忆场景", "乙"),
    )
}

/// 钩子：写路径读取将编辑的文档之前，把 compiler.toml 改成 `content`
fn rewrite_before_edit(dir: &std::path::Path, content: String) {
    let path = dir.join("config/compiler.toml");
    test_hooks::set_before_edit_read(Some(Box::new(move || {
        std::fs::write(&path, &content).unwrap();
    })));
}

fn id_of(list: &story_studio_lib::diagnostic_ignore::IgnoreList, scene: &str) -> String {
    list.entries
        .iter()
        .find(|e| e.entry.structure.as_deref() == Some(scene))
        .unwrap()
        .id
        .clone()
}

/// 读取 [A,B] 后外部把顺序改成 [B,A]：撤销 B 仍必须删 B，而不是旧下标上的 A
#[test]
fn restore_relocates_by_content_when_reordered_between_reads() {
    let tmp = pov_project(&two_entry_file());
    let dir = tmp.path();
    let b_id = id_of(&list_ignores(dir).unwrap(), B_ENTRY);

    let reordered = format!(
        "# 作者批注\n[severity_overrides]\norphan_reference = \"warning\"\n\n{}\n{}",
        entry_toml(B_ENTRY, "c_other_missing", "回忆场景", "乙"),
        entry_toml(A_ENTRY, "c_missing", "开场", "甲"),
    );
    rewrite_before_edit(dir, reordered);
    let restored = restore_ignore(dir, &b_id);
    test_hooks::set_before_edit_read(None);
    restored.unwrap();

    let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert!(after.contains(A_ENTRY), "应保留 A：{after}");
    assert!(
        !after.contains(B_ENTRY),
        "应删 B 而不是旧下标上的 A：{after}"
    );
    assert_eq!(compile_project(dir).unwrap().ignored_count, 1);
}

/// 读取 [A,B] 后外部清空为 `ignored_diagnostics = []`：明确报错、不写入、不下溢
#[test]
fn restore_refuses_when_cleared_between_reads() {
    let tmp = pov_project(&two_entry_file());
    let dir = tmp.path();
    let b_id = id_of(&list_ignores(dir).unwrap(), B_ENTRY);

    let cleared = format!("ignored_diagnostics = []\n{WARN_OVERRIDE}");
    rewrite_before_edit(dir, cleared.clone());
    let result = restore_ignore(dir, &b_id);
    test_hooks::set_before_edit_read(None);
    assert!(result.is_err(), "目标已不存在必须报错：{result:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
        cleared,
        "失败不得写入"
    );
}

/// 新增前外部把例外表改成字符串：追加不得覆盖它，报错且不写入
#[test]
fn ignore_refuses_when_table_shape_changed_between_reads() {
    let tmp = pov_project(&format!(
        "{WARN_OVERRIDE}\n{}",
        entry_toml(B_ENTRY, "c_other_missing", "回忆场景", "乙")
    ));
    let dir = tmp.path();
    let d = compile_project(dir)
        .unwrap()
        .diagnostics
        .0
        .into_iter()
        .find(|d| scene_of(d) == A_ENTRY)
        .unwrap();

    let broken = format!("ignored_diagnostics = \"坏值\"\n{WARN_OVERRIDE}");
    rewrite_before_edit(dir, broken.clone());
    let result = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(&d, "开场"));
    test_hooks::set_before_edit_read(None);
    assert!(
        matches!(result, Err(StudioError::Config(_))),
        "形态不符应报配置错误：{result:?}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
        broken,
        "失败不得覆盖外部的改写"
    );
}

// ---------------------------------------------------------------------------
// #23/F3：同稳定键、不同原因的两条手写记录必须能各按所点的那条恢复
// ---------------------------------------------------------------------------

fn same_key_two_reasons() -> String {
    format!(
        "# 作者批注\n[severity_overrides]\norphan_reference = \"warning\"\n\n{}\n{}",
        entry_toml(B_ENTRY, "c_other_missing", "回忆场景", "乙"),
        entry_toml(B_ENTRY, "c_other_missing", "已与作者确认", "丙"),
    )
}

#[test]
fn same_key_records_get_distinct_ids_and_restore_the_clicked_one() {
    use story_studio_lib::diagnostic_ignore::entry_id;
    let file = same_key_two_reasons();
    let tmp = pov_project(&file);
    let dir = tmp.path();
    let list = list_ignores(dir).unwrap();
    assert_eq!(list.entries.len(), 2);
    assert_ne!(
        list.entries[0].id, list.entries[1].id,
        "同键不同原因的两条记录必须有不同的标识"
    );

    // 只给稳定键（旧面板的裸 id）且命中多条：冲突报错，不删第一条
    let bare = entry_id(&list.entries[0].entry);
    let err = restore_ignore(dir, &bare).unwrap_err();
    assert!(matches!(err, StudioError::Config(_)), "{err}");
    assert_eq!(
        std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
        file
    );

    // 点第二行：删掉的是第二行，第一行分毫不动
    let restored = restore_ignore(dir, &list.entries[1].id).unwrap();
    assert_eq!(restored.entries.len(), 1);
    assert_eq!(restored.entries[0].entry.reason, "回忆场景");
    let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert_eq!(
        after,
        format!(
            "# 作者批注\n[severity_overrides]\norphan_reference = \"warning\"\n\n{}",
            entry_toml(B_ENTRY, "c_other_missing", "回忆场景", "乙")
        ),
        "应只删所点的第二条"
    );
}

// ---------------------------------------------------------------------------
// #23/F5：列表的吞掉数与编译的 ignored_count 同单位（实际被过滤的诊断条数）
// ---------------------------------------------------------------------------

#[test]
fn duplicate_entries_count_suppressed_diagnostics_not_entries() {
    let single = entry_toml(B_ENTRY, "c_other_missing", "回忆场景", "乙");
    let tmp = pov_project(&format!("{WARN_OVERRIDE}\n{single}\n{single}"));
    let dir = tmp.path();

    let list = list_ignores(dir).unwrap();
    assert_eq!(list.entries.len(), 2, "重复记录都保留在列表里");
    let full = compile_project_full(dir).unwrap().ignored_count;
    let incr = compile_project(dir).unwrap().ignored_count;
    assert_eq!((full, incr), (1, 1), "同一条 Warning 只被过滤一次");
    assert_eq!(
        list.suppressed_count, full,
        "列表计数应与编译按同一单位（被过滤的诊断条数）"
    );
    assert_eq!(orphan_povs(&compile_project(dir).unwrap()).len(), 1);
}

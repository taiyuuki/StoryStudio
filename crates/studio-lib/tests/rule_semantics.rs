//! 规则语义回归（#8/F13、F20、F21、F23）：
//! 后置诊断遵循有效级别、off 有效即禁用、内联表 off 可恢复、
//! 关闭再恢复保留 rules / severity_overrides 各自原值。

use story_project_format::init::init_project;
use story_studio_lib::compiler_config::{list_rules, set_rule_enabled};
use story_studio_lib::{compile_project, compile_project_full};

fn severity_of(dir: &std::path::Path, id: &str) -> Option<String> {
    list_rules(dir)
        .unwrap()
        .into_iter()
        .find(|r| r.id == id)
        .unwrap()
        .severity
}

fn write_config(dir: &std::path::Path, toml: &str) {
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/compiler.toml"), toml).unwrap();
}

/// 两个非闪回场景，越写年份越早 → scene_time_regression
fn timeline_fixture(dir: &std::path::Path) {
    let structure = r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01", "sc_02"]

[scene.sc_01]
title = "出发"
story_time = { year = 1024 }

[scene.sc_02]
title = "抵达"
story_time = { year = 1023 }
"#;
    std::fs::write(dir.join("structure.toml"), structure).unwrap();
}

fn diag_severity(dir: &std::path::Path, code: &str) -> Option<String> {
    compile_project(dir)
        .unwrap()
        .diagnostics
        .iter()
        .find(|d| d.code.as_str() == code)
        .map(|d| d.severity.as_str().to_string())
}

// ---------------------------------------------------------------------------
// F13：编排层后置诊断遵循面板显示的有效级别
// ---------------------------------------------------------------------------

/// 无覆盖：scene_time_regression 仍是既有的 Hint
#[test]
fn f13_timeline_regression_default_hint_without_override() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    timeline_fixture(tmp.path());
    assert_eq!(
        diag_severity(tmp.path(), "scene_time_regression").as_deref(),
        Some("hint")
    );
}

/// severity_overrides.timeline_checks = "error" → 完整与增量检查都产出 Error
#[test]
fn f13_timeline_error_override_applies_to_post_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    timeline_fixture(tmp.path());
    write_config(
        tmp.path(),
        "[severity_overrides]\ntimeline_checks = \"error\"\n",
    );

    assert_eq!(
        severity_of(tmp.path(), "timeline_checks").as_deref(),
        Some("error"),
        "面板显示 Error"
    );
    assert_eq!(
        diag_severity(tmp.path(), "scene_time_regression").as_deref(),
        Some("error"),
        "完整检查应产出 Error 而非 Hint"
    );
    assert_eq!(
        compile_project_full(tmp.path())
            .unwrap()
            .diagnostics
            .iter()
            .find(|d| d.code.as_str() == "scene_time_regression")
            .map(|d| d.severity.as_str()),
        Some("error"),
        "增量路径同样应产出 Error"
    );
}

/// severity_overrides.thread_checks = "error" → 未埋主线 unused_thread 也是 Error
#[test]
fn f13_thread_error_override_applies_to_unused_thread() {
    use story_project_format::ProjectPaths;
    use story_studio_lib::mutations::create_thread;
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    create_thread(
        &ProjectPaths::new(tmp.path()),
        "长线",
        "",
        "main",
        None,
        None,
        None,
    )
    .unwrap();
    write_config(
        tmp.path(),
        "[severity_overrides]\nthread_checks = \"error\"\n",
    );

    assert_eq!(
        severity_of(tmp.path(), "thread_checks").as_deref(),
        Some("error")
    );
    assert_eq!(
        diag_severity(tmp.path(), "unused_thread").as_deref(),
        Some("error"),
        "后置重生成的 unused_thread 应为 Error"
    );
}

/// 降级同样生效：timeline_checks = "hint" → time_anchor_mismatch 从 Warning 降为 Hint
#[test]
fn f13_timeline_downgrade_applies_to_post_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let structure = r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01"]

[scene.sc_01]
title = "开场"
story_time = { year = 1023, anchor = "1025年春" }
"#;
    std::fs::write(tmp.path().join("structure.toml"), structure).unwrap();
    assert_eq!(
        diag_severity(tmp.path(), "time_anchor_mismatch").as_deref(),
        Some("warning")
    );
    write_config(
        tmp.path(),
        "[severity_overrides]\ntimeline_checks = \"hint\"\n",
    );
    assert_eq!(
        diag_severity(tmp.path(), "time_anchor_mismatch").as_deref(),
        Some("hint")
    );
}

/// off 仍然有效：后置检查整体跳过，即使 overrides 同时写了级别
#[test]
fn f13_off_still_disables_post_checks() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    timeline_fixture(tmp.path());
    write_config(
        tmp.path(),
        "[rules]\ntimeline_checks = \"off\"\n\n[severity_overrides]\ntimeline_checks = \"error\"\n",
    );
    let result = compile_project(tmp.path()).unwrap();
    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "scene_time_regression"),
        "off 有效时后置检查必须静默"
    );
    assert_eq!(severity_of(tmp.path(), "timeline_checks"), None);
}

// ---------------------------------------------------------------------------
// F20：rules 的 off 与 severity_overrides 的 error 同键并存 → off 胜出（禁用）
// ---------------------------------------------------------------------------

#[test]
fn f20_off_wins_over_error_override_for_builtin_rule() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let structure = r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01"]

[scene.sc_01_01]
title = "开场"
pov = "c_missing"
"#;
    std::fs::write(tmp.path().join("structure.toml"), structure).unwrap();
    write_config(
        tmp.path(),
        "[rules]\norphan_reference = \"off\"\n\n[severity_overrides]\norphan_reference = \"error\"\n",
    );
    assert!(!compile_project(tmp.path())
        .unwrap()
        .diagnostics
        .iter()
        .any(|d| d.code.as_str() == "orphan_pov_target"));
    assert_eq!(severity_of(tmp.path(), "orphan_reference"), None);
}

// ---------------------------------------------------------------------------
// F21：合法内联表里的 off 与普通表有相同的开关行为
// ---------------------------------------------------------------------------

#[test]
fn f21_inline_table_off_can_be_restored() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    write_config(
        dir,
        "# 作者批注\nrules = { orphan_reference = \"off\" }\nseverity_overrides = { dead_character_revived = \"warning\" }\n",
    );
    assert_eq!(severity_of(dir, "orphan_reference"), None);

    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    assert_eq!(
        severity_of(dir, "orphan_reference").as_deref(),
        Some("error"),
        "恢复后应回到默认级别"
    );
    let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert!(after.contains("# 作者批注"), "{after}");
    assert!(
        after.contains("dead_character_revived = \"warning\""),
        "无关内联表条目保留: {after}"
    );
}

#[test]
fn f21_inline_table_can_be_disabled_and_restored() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    write_config(dir, "rules = { orphan_reference = \"warning\" }\n");

    set_rule_enabled(dir, "orphan_reference", false).unwrap();
    assert_eq!(severity_of(dir, "orphan_reference"), None);
    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    assert_eq!(
        severity_of(dir, "orphan_reference").as_deref(),
        Some("warning")
    );
}

#[test]
fn f21_inline_table_off_detected_in_both_tables() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    write_config(
        dir,
        "severity_overrides = { orphan_reference = \"off\" }\nrules = { thread_checks = \"off\" }\n",
    );
    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    set_rule_enabled(dir, "thread_checks", true).unwrap();
    assert_eq!(
        severity_of(dir, "orphan_reference").as_deref(),
        Some("error")
    );
    assert_eq!(severity_of(dir, "thread_checks").as_deref(), Some("error"));
}

// ---------------------------------------------------------------------------
// F23：关闭再恢复保留两层输入
// ---------------------------------------------------------------------------

/// 场景 POV 引用不存在的角色 → orphan_reference 的 orphan_pov_target
fn orphan_fixture(dir: &std::path::Path) {
    let structure = r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01_01"]

[scene.sc_01_01]
title = "开场"
pov = "c_missing"
"#;
    std::fs::write(dir.join("structure.toml"), structure).unwrap();
}

#[test]
fn f23_disable_restore_keeps_both_layers() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    orphan_fixture(dir);
    let before = "[rules]\norphan_reference = \"error\" # 基础\n\n[severity_overrides]\norphan_reference = \"warning\"\n";
    write_config(dir, before);

    set_rule_enabled(dir, "orphan_reference", false).unwrap();
    assert_eq!(severity_of(dir, "orphan_reference"), None);
    let off = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert!(
        off.contains("orphan_reference = \"error\" # 基础"),
        "关闭时 rules 的基础级别不得被改写: {off}"
    );
    assert!(
        off.contains("[rule_stash]") && off.contains("orphan_reference = \"warning\""),
        "被顶替的覆盖条目应整项暂存: {off}"
    );
    assert_eq!(
        diag_severity(dir, "orphan_pov_target"),
        None,
        "关闭后不产出该规则诊断"
    );

    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
    assert_eq!(after, before, "恢复后两层输入应逐字回来");
    let rule = list_rules(dir)
        .unwrap()
        .into_iter()
        .find(|r| r.id == "orphan_reference")
        .unwrap();
    assert_eq!(rule.severity.as_deref(), Some("warning"));
    assert!(rule.overridden);
    assert_eq!(
        diag_severity(dir, "orphan_pov_target").as_deref(),
        Some("warning"),
        "恢复后按覆盖级别重新报告"
    );
}

// ---------------------------------------------------------------------------
// F1：恢复前校验暂存条目——冲突时明确报错、不改盘
// ---------------------------------------------------------------------------

fn read_config(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap()
}

/// 暂存条目不是字符串（整数 7）→ 恢复报错，文件逐字不动，盘面配置仍可读
#[test]
fn f1_restore_rejects_non_string_stash_entry() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    let before =
        "[severity_overrides]\norphan_reference = \"off\"\n\n[rule_stash]\norphan_reference = 7\n";
    write_config(dir, before);

    let err = set_rule_enabled(dir, "orphan_reference", true)
        .unwrap_err()
        .to_string();
    assert!(err.contains("rule_stash"), "应指出暂存条目有问题：{err}");
    assert_eq!(read_config(dir), before, "冲突时不得改盘");
    assert_eq!(severity_of(dir, "orphan_reference"), None, "off 仍在");
}

/// 暂存有该规则、但覆盖层目标位置已有作者输入 → 恢复报错，文件逐字不动
#[test]
fn f1_restore_rejects_occupied_override_slot() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    let before = "[rules]\norphan_reference = \"off\"\n\n[severity_overrides]\norphan_reference = \"warning\"\n\n[rule_stash]\norphan_reference = \"hint\"\n";
    write_config(dir, before);

    let err = set_rule_enabled(dir, "orphan_reference", true)
        .unwrap_err()
        .to_string();
    assert!(err.contains("rule_stash"), "应指出暂存冲突：{err}");
    assert_eq!(read_config(dir), before, "冲突时不得改盘");
    assert_eq!(severity_of(dir, "orphan_reference"), None);
}

/// 关闭时 [rule_stash] 已有同键暂存值 → 报错且不覆盖既有暂存，文件不动
#[test]
fn f1_disable_does_not_overwrite_existing_stash() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    let before = "[rules]\norphan_reference = \"error\"\n\n[severity_overrides]\norphan_reference = \"warning\"\n\n[rule_stash]\norphan_reference = \"hint\" # 既有暂存\n";
    write_config(dir, before);

    let err = set_rule_enabled(dir, "orphan_reference", false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("rule_stash"), "应指出暂存冲突：{err}");
    assert_eq!(read_config(dir), before, "冲突时不得改盘");
    assert_eq!(
        severity_of(dir, "orphan_reference").as_deref(),
        Some("warning"),
        "规则应保持原生效状态"
    );
}

// ---------------------------------------------------------------------------
// F6：覆盖键的前置批注与原顺序在往返中不丢
// ---------------------------------------------------------------------------

/// 关闭时未改动的键不移动，目标键留在原位并带着前置批注；恢复后逐字回到原样
#[test]
fn f6_disable_restore_keeps_override_key_decor_and_order() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    orphan_fixture(dir);
    let before = "[rules]\norphan_reference = \"error\" # 基础\n\n[severity_overrides]\ndead_character_revived = \"hint\"\n# 覆盖缘由\norphan_reference = \"warning\"\nthread_checks = \"hint\"\n";
    write_config(dir, before);

    set_rule_enabled(dir, "orphan_reference", false).unwrap();
    let off = read_config(dir);
    let pos_dead = off.find("dead_character_revived").unwrap();
    let pos_off = off.find("orphan_reference = \"off\"").unwrap();
    let pos_thread = off.find("thread_checks").unwrap();
    assert!(
        pos_dead < pos_off && pos_off < pos_thread,
        "键顺序应保持: {off}"
    );
    assert!(
        off.contains("# 覆盖缘由\norphan_reference = \"off\""),
        "目标键的前置批注应留在键上: {off}"
    );

    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    assert_eq!(read_config(dir), before, "恢复后覆盖层应逐字回来");
}

/// 内联覆盖表同理：off 原位换值，键顺序不变，恢复后逐字回到原样
#[test]
fn f6_inline_override_keeps_key_order() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    let before = "rules = { orphan_reference = \"error\" }\nseverity_overrides = { dead_character_revived = \"hint\", orphan_reference = \"warning\", thread_checks = \"hint\" }\n";
    write_config(dir, before);

    set_rule_enabled(dir, "orphan_reference", false).unwrap();
    let off = read_config(dir);
    assert!(
        off.contains(
            "severity_overrides = { dead_character_revived = \"hint\", orphan_reference = \"off\", thread_checks = \"hint\" }"
        ),
        "内联表键顺序应保持: {off}"
    );

    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    assert_eq!(read_config(dir), before, "恢复后内联表应逐字回来");
}

#[test]
fn f23_restore_only_rules_layer_keeps_override_level() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    let before = "[severity_overrides]\norphan_reference = \"warning\"\n";
    write_config(dir, before);
    set_rule_enabled(dir, "orphan_reference", false).unwrap();
    assert_eq!(severity_of(dir, "orphan_reference"), None);
    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
        before
    );
}

#[test]
fn f23_restore_only_rules_base_keeps_base_level() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    let dir = tmp.path();
    let before = "[rules]\norphan_reference = \"warning\"\n";
    write_config(dir, before);
    set_rule_enabled(dir, "orphan_reference", false).unwrap();
    assert_eq!(severity_of(dir, "orphan_reference"), None);
    set_rule_enabled(dir, "orphan_reference", true).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
        before
    );
    assert_eq!(
        severity_of(dir, "orphan_reference").as_deref(),
        Some("warning")
    );
}

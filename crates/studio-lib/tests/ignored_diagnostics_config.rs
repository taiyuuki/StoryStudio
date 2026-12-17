//! 单条诊断例外表的配置边界（#8/F14、F15、F17、F22）：
//! 手写配置与写接口共用同一有效性规则；坏例外表不能拖垮可读的规则覆盖；
//! 列表状态/计数与实际过滤一致；增删只动目标条目。
//!
//! 夹具：两个场景各自引用了不存在的 POV 角色（同码 orphan_pov_target、不同目标）。
//! 默认级别为 error；用 severity_overrides 降为 warning 才可忽略。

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
            .replace("orphan_reference = \"warning\"", "orphan_reference = \"error\""),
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

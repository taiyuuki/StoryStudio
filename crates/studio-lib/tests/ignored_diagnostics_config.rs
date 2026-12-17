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

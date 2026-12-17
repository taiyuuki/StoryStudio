//! 诊断规则管理 — config/compiler.toml 的项目级读写（RFC-0003 §5.6）
//!
//! 面板用：列出全部可配规则的真实生效级别（复用 compile.rs 的合并语义），
//! 关闭/恢复一条规则。写侧走「读改写」+ 原子落盘，格式保持（注释、插件、
//! 未知表原样保留），损坏文件拒绝覆盖。

use std::path::Path;

use serde::Serialize;
use story_compiler::{CompilerConfig, RuleRegistry, Severity};
use story_project_format::ProjectPaths;

use crate::error::StudioError;

// ============================================================================
// 规则目录 — 可配规则来源：内置注册表 + 编排层检查
// ============================================================================

/// 一条规则的管理视图（真实生效状态，按现有编译语义合并得出）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleStatus {
    /// 规则 ID（config/compiler.toml 的键）
    pub id: String,
    /// 中文显示名
    pub name: String,
    /// 默认严重级别（"error" / "warning" / "hint" / "info"）
    pub default_severity: String,
    /// 生效级别；null = 已关闭（全项目不再产出该规则诊断）
    pub severity: Option<String>,
    /// 生效级别是否来自配置覆盖（≠ 默认）
    pub overridden: bool,
}

/// 编排层检查（compile.rs 里受 `rules.<id> = "off"` 控制的 studio-lib 检查），
/// 不在 compiler 内置注册表里，这里补进管理目录。产出以 Warning/Hint 为主，
/// 默认按 Warning 展示。
const ORCHESTRATION_RULES: &[(&str, &str)] = &[("timeline_checks", "时间线冲突")];

/// 规则 ID → 中文名（面板展示用；ID 仍是唯一键）
const RULE_NAMES: &[(&str, &str)] = &[
    ("ir_invariants", "IR 不变量"),
    ("orphan_reference", "引用完整性"),
    ("duplicate_symbol", "同名冲突"),
    ("anchor_target_exists", "锚点目标存在"),
    ("fragment_text_residue", "正文残留块"),
    ("assertion_contradiction", "断言矛盾"),
    ("orphan_assertion", "孤儿断言"),
    ("dead_character_revived", "死人复活"),
    ("age_inconsistency", "年龄矛盾"),
    ("validity_window_illegal", "有效期倒置"),
    ("evidence_mismatch", "证据失配"),
    ("thread_checks", "线索检查"),
    ("knowledge_regression", "认知倒退"),
];

fn rule_name(id: &str) -> String {
    RULE_NAMES
        .iter()
        .chain(ORCHESTRATION_RULES.iter())
        .find(|(rid, _)| *rid == id)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| id.to_string())
}

/// 全部可配规则 ID（内置注册表 + 编排层检查）
fn known_rule_ids() -> Vec<(String, String)> {
    let registry = RuleRegistry::new(CompilerConfig::default());
    let mut ids: Vec<(String, String)> = registry
        .all_rules()
        .map(|r| (r.id().to_string(), r.default_severity().as_str().to_string()))
        .collect();
    for (id, _) in ORCHESTRATION_RULES {
        ids.push((id.to_string(), Severity::Warning.as_str().to_string()));
    }
    ids
}

// ============================================================================
// 读 — 生效状态
// ============================================================================

/// 列出全部可配规则及其真实生效状态。
///
/// 合并语义与 `crate::compile::load_compiler_config` 完全一致：
/// `rules` 与 `severity_overrides` 链式合并（后者优先），"off" = 关闭，
/// 非法值忽略（退回默认）。文件缺失 → 全默认；文件损坏 → Err（写侧据此
/// 拒绝覆盖，读侧让面板显式报告而不是假装默认）。
pub fn list_rules(dir: &Path) -> Result<Vec<RuleStatus>, StudioError> {
    let paths = ProjectPaths::new(dir);
    let path = paths.config_dir().join("compiler.toml");

    // 先按严格口径解析一次：损坏文件要可见，而不是静默退回默认
    if path.exists() {
        let content = std::fs::read_to_string(&path)?;
        story_project_format::CompilerConfigFile::from_toml_str(&content).map_err(|e| {
            StudioError::Config(format!(
                "config/compiler.toml 已损坏，为避免覆盖不会修改它：{e}"
            ))
        })?;
    }

    let config = crate::compile::load_compiler_config(&paths);
    let mut rules: Vec<RuleStatus> = known_rule_ids()
        .into_iter()
        .map(|(id, default_severity)| {
            let disabled = config.disabled.contains(&id);
            let effective = if disabled {
                None
            } else {
                Some(
                    config
                        .severities
                        .get(&id)
                        .map(|s| s.as_str().to_string())
                        .unwrap_or(default_severity.clone()),
                )
            };
            let overridden = match &effective {
                Some(sev) => *sev != default_severity,
                None => true,
            };
            RuleStatus {
                name: rule_name(&id),
                id,
                default_severity,
                severity: effective,
                overridden,
            }
        })
        .collect();
    rules.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(rules)
}

// ============================================================================
// 写 — 关闭 / 恢复
// ============================================================================

/// 判定一个配置值的语义（与 compile.rs 的解析口径一致）：
/// "off"（忽略大小写）= 关闭；合法 Severity 字符串 = 级别；其余 = 无效
enum SevValue {
    Off,
    Sev(Severity),
    Invalid,
}

fn classify(value: &str) -> SevValue {
    if value.eq_ignore_ascii_case("off") {
        SevValue::Off
    }
    else if let Ok(s) = value.parse::<Severity>() {
        SevValue::Sev(s)
    }
    else {
        SevValue::Invalid
    }
}

/// 关闭 / 恢复一条规则（写 config/compiler.toml，原子落盘）。
///
/// - 关闭：在优先级最高的 `severity_overrides` 写 `<id> = "off"`。若该处
///   原有合法级别（覆盖），先把它挪进 `rules` 暂存——恢复时级别原样回来，
///   「已有覆盖语义」不丢。
/// - 恢复：摘掉 `severity_overrides` 的 "off"（若该处是合法级别则本来就没
///   关）；`rules` 里的 "off" 一并摘除，否则规则仍处关闭。
/// - 其余内容（插件、未知表、未知规则键、注释、排版）分毫不动：用
///   toml_edit 做格式保持的读改写，而不是整文件重序列化。
/// - 文件不存在：关闭 = 新建只含该条目的最小文件；恢复 = 无事可做。
/// - 文件损坏（toml 语法或结构类型错误）：Err，绝不覆盖。
pub fn set_rule_enabled(dir: &Path, rule_id: &str, enabled: bool) -> Result<(), StudioError> {
    let paths = ProjectPaths::new(dir);
    if !known_rule_ids().iter().any(|(id, _)| id == rule_id) {
        return Err(StudioError::NotFound(format!("未知规则 '{rule_id}'")));
    }
    let path = paths.config_dir().join("compiler.toml");

    // 读 + 严格校验（损坏文件到此为止）
    let mut doc: toml_edit::Document = if path.exists() {
        let content = std::fs::read_to_string(&path)?;
        story_project_format::CompilerConfigFile::from_toml_str(&content).map_err(|e| {
            StudioError::Config(format!(
                "config/compiler.toml 已损坏，为避免覆盖不会修改它：{e}"
            ))
        })?;
        content
            .parse::<toml_edit::Document>()
            .map_err(|e| StudioError::Config(format!("解析 config/compiler.toml 失败：{e}")))?
    }
    else {
        if enabled {
            return Ok(()); // 无文件 = 全默认启用，恢复无事可做
        }
        toml_edit::Document::new()
    };

    if enabled {
        // 恢复：摘掉关闭标记，让暂存/原有级别重新生效
        let so_off = is_off(doc.get("severity_overrides"), rule_id);
        let rules_off = is_off(doc.get("rules"), rule_id);
        if so_off {
            ensure_table(&mut doc, "severity_overrides")?.remove(rule_id);
        }
        if rules_off {
            ensure_table(&mut doc, "rules")?.remove(rule_id);
        }
    }
    else {
        // 关闭：优先级最高的 severity_overrides 写 "off"。
        // 该处原有合法级别（覆盖）→ 先挪进 rules 暂存，恢复时原样回来。
        let stash = doc
            .get("severity_overrides")
            .and_then(|i| i.as_table())
            .and_then(|t| t.get(rule_id))
            .and_then(|i| i.as_str())
            .and_then(|v| match classify(v) {
                SevValue::Sev(s) => Some(s),
                _ => None,
            });
        if let Some(sev) = stash {
            ensure_table(&mut doc, "rules")?.insert(rule_id, toml_edit::value(sev.as_str()));
        }
        ensure_table(&mut doc, "severity_overrides")?.insert(rule_id, toml_edit::value("off"));
    }

    // 原子落盘（先建目录再写：项目可能从未生成过 config/）
    std::fs::create_dir_all(paths.config_dir())?;
    story_project_format::atomic::write(&path, &doc.to_string())
        .map_err(|e| StudioError::Io(format!("写入 config/compiler.toml 失败：{e}")))
}

/// 取名（或建）顶层 table；该键存在但不是 table → 报错（不动它）
fn ensure_table<'a>(
    doc: &'a mut toml_edit::Document,
    key: &str,
) -> Result<&'a mut toml_edit::Table, StudioError> {
    if doc.get(key).is_none() {
        doc[key] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    doc.get_mut(key)
        .and_then(|item| item.as_table_mut())
        .ok_or_else(|| {
            StudioError::Config(format!(
                "config/compiler.toml 的 [{key}] 不是表，无法安全修改"
            ))
        })
}

/// 顶层表某键的值是否为 "off"（键/表不存在 = false）
fn is_off(item: Option<&toml_edit::Item>, rule_id: &str) -> bool {
    item.and_then(|i| i.as_table())
        .and_then(|t| t.get(rule_id))
        .and_then(|i| i.as_str())
        .map(|v| matches!(classify(v), SevValue::Off))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use story_project_format::init::init_project;

    fn rule_severity(dir: &Path, id: &str) -> Option<String> {
        list_rules(dir)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
            .severity
    }

    /// 默认（无任何覆盖）：全部内置规则按默认级别启用
    #[test]
    fn default_status_lists_builtin_rules() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();

        let rules = list_rules(tmp.path()).unwrap();
        assert!(rules.len() >= 13, "内置规则应全部在列: {}", rules.len());
        assert_eq!(
            rule_severity(tmp.path(), "orphan_reference").as_deref(),
            Some("error")
        );
        assert_eq!(
            rule_severity(tmp.path(), "evidence_mismatch").as_deref(),
            Some("warning")
        );
        assert!(rules.iter().any(|r| r.id == "timeline_checks"));
    }

    /// 关闭一条规则：编译语义上该规则静默，其余配置原样保留
    #[test]
    fn disable_rule_silences_and_preserves_rest() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();

        // 制造 orphan_pov_target 触发条件（与 compile.rs 同款夹具）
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

        // 作者手写的既有配置：插件段 + 未知表 + 注释 + 无关规则键
        std::fs::write(
            dir.join("config/compiler.toml"),
            "# 作者手写注释\n[plugins.weather_consistency]\nenabled = true\nseverity = \"warning\"\n\n[unknown_future_table]\nkey = \"value\"\n\n[rules]\ndead_character_revived = \"error\"\n",
        )
        .unwrap();

        assert!(
            crate::compile_project(dir)
                .unwrap()
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "orphan_pov_target")
        );

        set_rule_enabled(dir, "orphan_reference", false).unwrap();

        let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
        assert!(
            after.contains("# 作者手写注释"),
            "注释应保留: {after}"
        );
        assert!(after.contains("[plugins.weather_consistency]"), "{after}");
        assert!(after.contains("[unknown_future_table]"), "{after}");
        assert!(after.contains("dead_character_revived = \"error\""), "{after}");

        let result = crate::compile_project(dir).unwrap();
        assert!(
            !result.diagnostics.iter().any(|d| d.code.as_str() == "orphan_pov_target"),
            "关闭后不应再报"
        );
        assert!(
            rule_severity(dir, "orphan_reference").is_none(),
            "列表应显示已关闭"
        );
    }

    /// 覆盖并存 + 关闭重开恢复：rules 与 severity_overrides 并存时，
    /// 关闭→恢复后原生效级别与覆盖语义原样回来
    #[test]
    fn restore_preserves_override_level() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();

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

        // rules 有基级别、severity_overrides 有覆盖 → 生效 warning
        std::fs::write(
            dir.join("config/compiler.toml"),
            "[rules]\norphan_reference = \"error\"\n\n[severity_overrides]\norphan_reference = \"warning\"\n",
        )
        .unwrap();
        assert_eq!(
            rule_severity(dir, "orphan_reference").as_deref(),
            Some("warning")
        );

        // 关闭 → 恢复 → 原级别与覆盖语义回来（仍是 warning 覆盖）
        set_rule_enabled(dir, "orphan_reference", false).unwrap();
        assert_eq!(rule_severity(dir, "orphan_reference"), None);

        set_rule_enabled(dir, "orphan_reference", true).unwrap();
        let rule = list_rules(dir)
            .unwrap()
            .into_iter()
            .find(|r| r.id == "orphan_reference")
            .unwrap();
        assert_eq!(rule.severity.as_deref(), Some("warning"));
        assert!(rule.overridden, "覆盖语义应保留");

        let result = crate::compile_project(dir).unwrap();
        let diag = result
            .diagnostics
            .iter()
            .find(|d| d.code.as_str() == "orphan_pov_target")
            .expect("恢复后应重新报告");
        assert_eq!(diag.severity.as_str(), "warning");
    }

    /// 无覆盖直接关闭再恢复：回到默认级别
    #[test]
    fn restore_without_override_back_to_default() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();

        set_rule_enabled(dir, "thread_checks", false).unwrap();
        assert_eq!(rule_severity(dir, "thread_checks"), None);

        set_rule_enabled(dir, "thread_checks", true).unwrap();
        assert_eq!(
            rule_severity(dir, "thread_checks").as_deref(),
            Some("error")
        );
    }

    /// 损坏文件：读列表报错可见，写操作拒绝且不覆盖原文
    #[test]
    fn corrupted_file_visible_and_never_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let broken = "not [ valid toml";
        std::fs::write(dir.join("config/compiler.toml"), broken).unwrap();

        let err = list_rules(dir).unwrap_err().to_string();
        assert!(err.contains("已损坏"), "{err}");
        assert!(set_rule_enabled(dir, "orphan_reference", false).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
            broken,
            "损坏文件必须原样保留"
        );
    }

    /// 未知规则 ID 拒绝写入
    #[test]
    fn unknown_rule_id_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();

        let err = set_rule_enabled(dir, "no_such_rule", false).unwrap_err().to_string();
        assert!(err.contains("未知规则"), "{err}");
    }

    /// 文件尚不存在（作者删了/老项目）：关闭 = 新建最小文件；恢复 = 无事可做
    #[test]
    fn missing_file_disable_creates_minimal_config() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        std::fs::remove_file(dir.join("config/compiler.toml")).unwrap();

        set_rule_enabled(dir, "orphan_reference", true).unwrap(); // 无事可做，不建文件
        assert!(!dir.join("config/compiler.toml").exists());

        set_rule_enabled(dir, "orphan_reference", false).unwrap();
        let content = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
        assert!(content.contains("orphan_reference = \"off\""), "{content}");
        assert_eq!(rule_severity(dir, "orphan_reference"), None);
    }

    /// 写失败可见：目录不可写 → Err 返回，原文件不被破坏
    #[test]
    fn write_failure_visible_and_file_intact() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let before = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();

        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(dir.join("config")).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(dir.join("config"), perms).unwrap();

        let err = set_rule_enabled(dir, "orphan_reference", false).unwrap_err().to_string();
        let mut perms = std::fs::metadata(dir.join("config")).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(dir.join("config"), perms).unwrap();

        assert!(err.contains("失败"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
            before,
            "失败后原文件应原样"
        );
    }
}

//! config/compiler.toml — Lint 规则配置 (RFC-0003 §5.6)

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// config/compiler.toml 的完整内容
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompilerConfigFile {
    /// rule_id → severity（"error" / "warning" / "hint" / "info" / "off"）
    #[serde(default)]
    pub rules: BTreeMap<String, String>,
    /// 插件规则配置
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginRuleConfig>,
    /// 全局严重级别覆盖
    #[serde(default)]
    pub severity_overrides: BTreeMap<String, String>,
    /// 单条诊断例外（RFC-0005 §6 的项目级忽略，与规则开关分开）。
    /// 旧项目没有此表 → 空列表，免迁移。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_diagnostics: Vec<IgnoredDiagnostic>,
}

/// 一条被忽略的诊断——按「稳定来源/规则 + code + 具体目标 + 必要证据」
/// 精确区分一个问题，绝不含数组下标或仅靠显示文案。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredDiagnostic {
    /// 稳定来源："parser" / "compiler:<rule_id>" / "validator:<name>"
    #[serde(default)]
    pub source: String,
    /// 稳定诊断码
    #[serde(default)]
    pub code: String,
    /// 具体目标（稳定 ID，至少一项非空才允许忽略）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assertion: Option<String>,
    /// 必要证据：忽略时的诊断消息（与稳定键联合匹配，消息变了即视为新问题）
    #[serde(default)]
    pub evidence: String,
    /// 忽略时的级别（error 永不可忽略；升级为 error 后不再吞）
    #[serde(default)]
    pub severity: String,
    /// 作者填写的原因（非空，审计可见）
    #[serde(default)]
    pub reason: String,
    /// 忽略时间（Unix 毫秒）
    #[serde(default)]
    pub ignored_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginRuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
}

fn default_true() -> bool {
    true
}

impl CompilerConfigFile {
    /// 从 TOML 字符串解析
    pub fn from_toml_str(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }

    /// 序列化
    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    /// 只读规则相关部分（`rules` / `plugins` / `severity_overrides`），例外表
    /// 一律视为空。
    ///
    /// 例外表 `ignored_diagnostics` 类型错误时整个文档的严格反序列化会失败
    /// （新增的 Vec 字段不该拖垮可读的规则覆盖——编译用它保留作者写下的
    /// 级别，避免悄悄发布降级结果）。例外表自身的读写仍走严格口径
    /// [`Self::from_toml_str`]：损坏即 Err，不覆盖。
    pub fn rule_sections_from_toml_str(s: &str) -> Result<Self, toml::de::Error> {
        #[derive(Deserialize)]
        struct RuleSections {
            #[serde(default)]
            rules: BTreeMap<String, String>,
            #[serde(default)]
            plugins: BTreeMap<String, PluginRuleConfig>,
            #[serde(default)]
            severity_overrides: BTreeMap<String, String>,
        }
        let sections: RuleSections = toml::from_str(s)?;
        Ok(Self {
            rules: sections.rules,
            plugins: sections.plugins,
            severity_overrides: sections.severity_overrides,
            ignored_diagnostics: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单条例外表往返：缺字段的旧条目按默认补齐，完整条目字段原样
    #[test]
    fn ignored_diagnostics_roundtrip_and_lenient_entries() {
        let toml_str = r#"
[[ignored_diagnostics]]
source = "compiler:orphan_reference"
code = "orphan_pov_target"
structure = "sc_01_01"
evidence = "Scene sc_01_01 的 pov 引用了不存在的角色 c_x"
severity = "warning"
reason = "回忆场景"
ignoredAt = 1700000000000

[[ignored_diagnostics]]
code = "legacy_entry_without_fields"
"#;
        let config = CompilerConfigFile::from_toml_str(toml_str).unwrap();
        assert_eq!(config.ignored_diagnostics.len(), 2);
        let e = &config.ignored_diagnostics[0];
        assert_eq!(e.structure.as_deref(), Some("sc_01_01"));
        assert!(e.entity.is_none());
        assert_eq!(e.ignored_at, 1700000000000);
        let legacy = &config.ignored_diagnostics[1];
        assert_eq!(legacy.code, "legacy_entry_without_fields");
        assert_eq!(legacy.source, "");
        assert_eq!(legacy.ignored_at, 0);

        let out = config.to_toml_string().unwrap();
        let back = CompilerConfigFile::from_toml_str(&out).unwrap();
        assert_eq!(back.ignored_diagnostics, config.ignored_diagnostics);
    }

    #[test]
    fn parse_example() {
        let toml_str = r#"
[rules]
dead_character_revived = "error"
age_inconsistency = "error"
item_disappeared = "warning"

[plugins.weather_consistency]
enabled = true
severity = "warning"

[severity_overrides]
item_disappeared = "error"
"#;
        let config = CompilerConfigFile::from_toml_str(toml_str).unwrap();
        assert_eq!(
            config
                .rules
                .get("dead_character_revived")
                .map(|s| s.as_str()),
            Some("error")
        );
        // 旧项目：没有 ignored_diagnostics 表 → 空列表，免迁移
        assert!(config.ignored_diagnostics.is_empty());
        assert_eq!(config.plugins.len(), 1);
        assert_eq!(
            config
                .severity_overrides
                .get("item_disappeared")
                .map(|s| s.as_str()),
            Some("error")
        );
    }
}

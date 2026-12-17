//! 单条诊断忽略（RFC-0005 §6 的项目级例外）
//!
//! 与规则开关（`rules` / `severity_overrides`，整条规则）分开：这里按
//! 「稳定来源/规则 + code + 具体目标 + 必要证据」精确区分一条问题，只吞掉
//! 完全吻合的非 Error 诊断。记录持久化在 config/compiler.toml 的
//! `[[ignored_diagnostics]]`，带原因、忽略时级别与时间，可随时恢复。

use std::path::Path;

use serde::{Deserialize, Serialize};
use story_compiler::{Diagnostic, DiagnosticSource, Diagnostics, Lifecycle, Severity};
use story_project_format::{CompilerConfigFile, IgnoredDiagnostic, ProjectPaths};

use crate::error::StudioError;

const TABLE: &str = "ignored_diagnostics";

// ============================================================================
// 标识 — 稳定键
// ============================================================================

/// 诊断的稳定来源字符串："parser" / "compiler:<rule_id>" / "validator:<name>"
pub fn source_key(source: &DiagnosticSource) -> String {
    match source {
        DiagnosticSource::Parser => "parser".to_string(),
        DiagnosticSource::Compiler { rule_id } => format!("compiler:{rule_id}"),
        DiagnosticSource::SemanticValidator { name } => format!("validator:{name}"),
    }
}

/// 稳定键是否带有具体目标（四个定位 ID 至少一项）
pub fn has_target(entry: &IgnoredDiagnostic) -> bool {
    entry.entity.is_some()
        || entry.fragment.is_some()
        || entry.structure.is_some()
        || entry.assertion.is_some()
}

/// 内容派生的条目 ID（两个不同种子的 FNV-1a 128 位；不是数组下标）
fn fnv1a(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = seed;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 条目 ID：由全部稳定键字段派生，同一条问题重算恒等
pub fn entry_id(entry: &IgnoredDiagnostic) -> String {
    let material = format!(
        "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
        entry.source,
        entry.code,
        entry.entity.as_deref().unwrap_or(""),
        entry.fragment.as_deref().unwrap_or(""),
        entry.structure.as_deref().unwrap_or(""),
        entry.assertion.as_deref().unwrap_or(""),
        entry.evidence,
    );
    let bytes = material.as_bytes();
    format!(
        "{:016x}{:016x}",
        fnv1a(0xcbf29ce484222325, bytes),
        fnv1a(0x9e3779b97f4a7c15, bytes)
    )
}

/// 稳定键是否与一条诊断完全吻合（来源、code、四个定位、证据消息）
fn key_matches(entry: &IgnoredDiagnostic, d: &Diagnostic) -> bool {
    entry.source == source_key(&d.source)
        && entry.code == d.code.as_str()
        && entry.entity.as_deref() == d.loc.entity.as_ref().map(|s| s.as_str())
        && entry.fragment.as_deref() == d.loc.fragment.as_ref().map(|s| s.as_str())
        && entry.structure.as_deref() == d.loc.structure.as_ref().map(|s| s.as_str())
        && entry.assertion.as_deref() == d.loc.assertion.as_ref().map(|s| s.as_str())
        && entry.evidence == d.message
}

/// 一条例外是否具备生效资格：有具体目标且原因非空。
///
/// 写接口（`ignore_diagnostic`）与磁盘读取（编译应用、列表状态）共用这一
/// 规则——手写条目缺目标或原因时永远不吞诊断，但仍保留在列表里供恢复。
pub fn is_effective(entry: &IgnoredDiagnostic) -> bool {
    has_target(entry) && !entry.reason.trim().is_empty()
}

/// 这条例外此刻是否吞掉这条诊断。`apply_ignores`（实际过滤）与
/// `status_list`（列表/计数）共用，保证三者一致：Error 与已修复的永不吞。
fn suppresses(entry: &IgnoredDiagnostic, d: &Diagnostic) -> bool {
    is_effective(entry)
        && d.severity != Severity::Error
        && d.lifecycle != Lifecycle::Resolved
        && key_matches(entry, d)
}

/// 一条例外当前的状态（列表展示用）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IgnoreState {
    /// 正吞着一条诊断
    Active,
    /// 问题仍在，但级别已升为 Error：保留审计记录，不再吞
    Escalated,
    /// 问题已消失或已修复
    Missing,
    /// 手写条目缺具体目标或原因：从不生效，只待作者恢复
    Invalid,
}

fn state_of(entry: &IgnoredDiagnostic, diagnostics: &Diagnostics) -> IgnoreState {
    if !is_effective(entry) {
        return IgnoreState::Invalid;
    }
    match diagnostics.0.iter().find(|d| key_matches(entry, d)) {
        Some(d) if d.severity == Severity::Error => IgnoreState::Escalated,
        Some(d) if d.lifecycle == Lifecycle::Resolved => IgnoreState::Missing,
        Some(_) => IgnoreState::Active,
        None => IgnoreState::Missing,
    }
}

/// 当前能否忽略这条诊断；不能则返回原因
pub fn ignorable_reason(d: &Diagnostic) -> Option<String> {
    if d.severity == Severity::Error {
        return Some("Error 级诊断不可忽略".to_string());
    }
    if d.lifecycle == Lifecycle::Resolved {
        return Some("问题已修复，无需忽略".to_string());
    }
    let probe = IgnoredDiagnostic {
        source: source_key(&d.source),
        code: d.code.as_str().to_string(),
        entity: d.loc.entity.as_ref().map(|s| s.as_str().to_string()),
        fragment: d.loc.fragment.as_ref().map(|s| s.as_str().to_string()),
        structure: d.loc.structure.as_ref().map(|s| s.as_str().to_string()),
        assertion: d.loc.assertion.as_ref().map(|s| s.as_str().to_string()),
        ..Default::default()
    };
    if !has_target(&probe) {
        return Some("该诊断没有具体目标，无法唯一辨别，不能忽略".to_string());
    }
    None
}

// ============================================================================
// 读写
// ============================================================================

/// 严格读取配置文件（不存在 → 默认；损坏 → Err，绝不覆盖）
fn load_file(paths: &ProjectPaths) -> Result<CompilerConfigFile, StudioError> {
    let path = paths.config_dir().join("compiler.toml");
    let Some(content) = read_or_none(&path)? else {
        return Ok(CompilerConfigFile::default());
    };
    CompilerConfigFile::from_toml_str(&content).map_err(|e| {
        StudioError::Config(format!(
            "config/compiler.toml 已损坏，为避免覆盖不会修改它：{e}"
        ))
    })
}

fn read_or_none(path: &Path) -> Result<Option<String>, StudioError> {
    match std::fs::read_to_string(path) {
        Ok(c) => Ok(Some(c)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// 编译侧只读：忽略列表（损坏文件静默退回空，不阻断编译——与规则配置同口径）
pub(crate) fn load_ignores_for_compile(paths: &ProjectPaths) -> Vec<IgnoredDiagnostic> {
    load_file(paths)
        .map(|f| f.ignored_diagnostics)
        .unwrap_or_default()
}

/// 把忽略应用到诊断集合上，返回吞掉的条数。Error 永不吞；缺目标/原因的
/// 手写条目不生效（与写接口同一规则）。
pub fn apply_ignores(diagnostics: &mut Diagnostics, ignores: &[IgnoredDiagnostic]) -> usize {
    if ignores.is_empty() {
        return 0;
    }
    let before = diagnostics.0.len();
    diagnostics
        .0
        .retain(|d| !ignores.iter().any(|e| suppresses(e, d)));
    before - diagnostics.0.len()
}

// ============================================================================
// API
// ============================================================================

/// 一条忽略请求：完整稳定键 + 当前级别 + 非空原因
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreRequest {
    pub source: String,
    pub code: String,
    #[serde(default)]
    pub entity: Option<String>,
    #[serde(default)]
    pub fragment: Option<String>,
    #[serde(default)]
    pub structure: Option<String>,
    #[serde(default)]
    pub assertion: Option<String>,
    pub evidence: String,
    /// 调用方看到的级别，须与当前编译结果一致
    pub severity: String,
    pub reason: String,
}

impl IgnoreRequest {
    /// 由一条当前诊断构造（级别取该诊断的级别）
    pub fn for_diagnostic(d: &Diagnostic, reason: &str) -> Self {
        Self {
            source: source_key(&d.source),
            code: d.code.as_str().to_string(),
            entity: d.loc.entity.as_ref().map(|s| s.as_str().to_string()),
            fragment: d.loc.fragment.as_ref().map(|s| s.as_str().to_string()),
            structure: d.loc.structure.as_ref().map(|s| s.as_str().to_string()),
            assertion: d.loc.assertion.as_ref().map(|s| s.as_str().to_string()),
            evidence: d.message.clone(),
            severity: d.severity.as_str().to_string(),
            reason: reason.to_string(),
        }
    }

    fn entry(&self) -> IgnoredDiagnostic {
        IgnoredDiagnostic {
            source: self.source.clone(),
            code: self.code.clone(),
            entity: self.entity.clone(),
            fragment: self.fragment.clone(),
            structure: self.structure.clone(),
            assertion: self.assertion.clone(),
            evidence: self.evidence.clone(),
            severity: self.severity.clone(),
            reason: self.reason.clone(),
            ignored_at: 0,
        }
    }
}

/// 列表里一条忽略的状态
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreEntryStatus {
    pub id: String,
    #[serde(flatten)]
    pub entry: IgnoredDiagnostic,
    /// 当前是否正吞着一条诊断（问题仍在、未升级、条目有效）
    pub active: bool,
    /// 当前状态（`active` 的细分：升级为 Error 暂停 / 手写无效 / 问题消失）
    pub state: IgnoreState,
}

/// 忽略列表 + 计数
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreList {
    pub entries: Vec<IgnoreEntryStatus>,
    /// 当前实际被吞掉的总条数（与 compile 的 ignored_count 同一口径）
    pub suppressed_count: usize,
}

/// 列出全部忽略及其当前状态（读命令；损坏文件 → Err）
pub fn list_ignores(dir: &Path) -> Result<IgnoreList, StudioError> {
    let paths = ProjectPaths::new(dir);
    let file = load_file(&paths)?;
    let result = crate::compile::compile_project_full_unfiltered(dir)?;
    Ok(status_list(file.ignored_diagnostics, &result.diagnostics))
}

fn status_list(ignores: Vec<IgnoredDiagnostic>, diagnostics: &Diagnostics) -> IgnoreList {
    let mut suppressed_count = 0;
    let entries = ignores
        .into_iter()
        .map(|entry| {
            let state = state_of(&entry, diagnostics);
            let active = state == IgnoreState::Active;
            if active {
                suppressed_count += 1;
            }
            let id = entry_id(&entry);
            IgnoreEntryStatus {
                id,
                entry,
                active,
                state,
            }
        })
        .collect();
    IgnoreList {
        entries,
        suppressed_count,
    }
}

/// 忽略一条诊断（写闸内调用）：校验当前问题、非空原因、级别，持久化后返回列表
pub fn ignore_diagnostic(dir: &Path, req: &IgnoreRequest) -> Result<IgnoreList, StudioError> {
    let paths = ProjectPaths::new(dir);
    let mut entry = req.entry();

    if entry.reason.trim().is_empty() {
        return Err(StudioError::Config("忽略原因不能为空".into()));
    }
    if !has_target(&entry) {
        return Err(StudioError::Config(
            "该诊断没有具体目标，无法唯一辨别，不能忽略".into(),
        ));
    }

    // 当前编译结果（未应用忽略）里必须正好有这条问题
    let current = find_current(dir, &entry)?;
    let Some(d) = current else {
        return Err(StudioError::NotFound(
            "问题已不存在或已变化，请刷新诊断后重试".into(),
        ));
    };
    if let Some(reason) = ignorable_reason(&d) {
        return Err(StudioError::Config(reason));
    }
    let actual = d.severity.as_str();
    if !entry.severity.eq_ignore_ascii_case(actual) {
        return Err(StudioError::Config(format!(
            "诊断级别已变为 {actual}，请刷新后重试"
        )));
    }
    entry.severity = actual.to_string();
    entry.ignored_at = now_millis();

    // 读改写（格式保持）
    let file = load_file(&paths)?;
    let id = entry_id(&entry);
    if file.ignored_diagnostics.iter().any(|e| entry_id(e) == id) {
        return list_ignores(dir); // 幂等
    }
    // 读改写（格式保持）：只追加这一条，既有条目分毫不动
    append_ignore(&paths, &entry)?;
    list_ignores(dir)
}

/// 未应用忽略的当前诊断集合里找匹配项
fn find_current(dir: &Path, entry: &IgnoredDiagnostic) -> Result<Option<Diagnostic>, StudioError> {
    let result = crate::compile::compile_project_full_unfiltered(dir)?;
    Ok(result
        .diagnostics
        .0
        .iter()
        .find(|d| key_matches(entry, d))
        .cloned())
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 恢复一条忽略（写闸内调用）：按 id 摘除条目，返回列表
pub fn restore_ignore(dir: &Path, id: &str) -> Result<IgnoreList, StudioError> {
    let paths = ProjectPaths::new(dir);
    let mut file = load_file(&paths)?;
    let Some(pos) = file
        .ignored_diagnostics
        .iter()
        .position(|e| entry_id(e) == id)
    else {
        return Err(StudioError::NotFound(format!("忽略记录 {id} 不存在")));
    };
    file.ignored_diagnostics.remove(pos);
    remove_ignore(&paths, pos)?;
    list_ignores(dir)
}

/// 解析现有 compiler.toml 为格式保持文档（不存在 → 空文档）
fn load_doc(paths: &ProjectPaths) -> Result<toml_edit::Document, StudioError> {
    let path = paths.config_dir().join("compiler.toml");
    match read_or_none(&path)? {
        Some(content) => content
            .parse()
            .map_err(|e| StudioError::Config(format!("解析 config/compiler.toml 失败：{e}"))),
        None => Ok(toml_edit::Document::new()),
    }
}

fn write_doc(paths: &ProjectPaths, doc: &toml_edit::Document) -> Result<(), StudioError> {
    let path = paths.config_dir().join("compiler.toml");
    std::fs::create_dir_all(paths.config_dir())?;
    story_project_format::atomic::write(&path, &doc.to_string())
        .map_err(|e| StudioError::Io(format!("写入 config/compiler.toml 失败：{e}")))
}

/// 新条目写成表：只含已知字段（手写扩展字段不会出现在新条目里）
fn entry_table(e: &IgnoredDiagnostic) -> toml_edit::Table {
    let mut t = toml_edit::Table::new();
    t["source"] = toml_edit::value(e.source.as_str());
    t["code"] = toml_edit::value(e.code.as_str());
    for (k, v) in [
        ("entity", &e.entity),
        ("fragment", &e.fragment),
        ("structure", &e.structure),
        ("assertion", &e.assertion),
    ] {
        if let Some(v) = v {
            t[k] = toml_edit::value(v.as_str());
        }
    }
    t["evidence"] = toml_edit::value(e.evidence.as_str());
    t["severity"] = toml_edit::value(e.severity.as_str());
    t["reason"] = toml_edit::value(e.reason.as_str());
    t["ignoredAt"] = toml_edit::value(e.ignored_at as i64);
    t
}

/// 格式保持地追加一条例外：只动数组本身，既有条目（含扩展字段与批注）
/// 原样保留。数组既可以是 `[[ignored_diagnostics]]` 表数组，也可以是作者
/// 手写的内联数组 `ignored_diagnostics = [ {...} ]`。
fn append_ignore(paths: &ProjectPaths, entry: &IgnoredDiagnostic) -> Result<(), StudioError> {
    let mut doc = load_doc(paths)?;
    let table = entry_table(entry);
    match doc.entry(TABLE).or_insert(toml_edit::Item::None) {
        toml_edit::Item::ArrayOfTables(arr) => arr.push(table),
        toml_edit::Item::Value(toml_edit::Value::Array(arr)) => arr.push(table.into_inline_table()),
        other => {
            let mut arr = toml_edit::ArrayOfTables::new();
            arr.push(table);
            *other = toml_edit::Item::ArrayOfTables(arr);
        }
    }
    write_doc(paths, &doc)
}

/// 例外数组当前的条目数（表数组或内联数组；其他形式 → None）
fn doc_len(doc: &toml_edit::Document) -> Option<usize> {
    match doc.get(TABLE) {
        Some(toml_edit::Item::ArrayOfTables(arr)) => Some(arr.len()),
        Some(toml_edit::Item::Value(toml_edit::Value::Array(arr))) => Some(arr.len()),
        _ => None,
    }
}

/// 格式保持地摘除第 `pos` 条例外（下标来自同一文件的严格读取），其余条目
/// 原样保留；摘空后移除整个数组键。
fn remove_ignore(paths: &ProjectPaths, pos: usize) -> Result<(), StudioError> {
    let mut doc = load_doc(paths)?;
    let before = doc_len(&doc);
    if before.is_some_and(|n| n > pos) {
        match doc.entry(TABLE).or_insert(toml_edit::Item::None) {
            toml_edit::Item::ArrayOfTables(arr) => arr.remove(pos),
            toml_edit::Item::Value(toml_edit::Value::Array(arr)) => {
                arr.remove(pos);
            }
            _ => unreachable!("doc_len 只对两种数组形式返回 Some"),
        }
    }
    let after = doc_len(&doc);
    if before.is_none() || after != before.map(|n| n - 1) {
        return Err(StudioError::NotFound(format!(
            "config/compiler.toml 的 {TABLE} 里没有第 {} 条记录",
            pos + 1
        )));
    }
    if after == Some(0) {
        doc.remove(TABLE);
    }
    write_doc(paths, &doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::StudioError;
    use story_compiler::{Diagnostic, Severity};
    use story_project_format::init::init_project;

    /// 两个场景各自引用了不存在的 POV 角色：同码（orphan_pov_target）、不同目标
    fn two_orphan_pov_scenes(dir: &Path) {
        init_project(dir, "t").unwrap();
        let structure = r#"[book]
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
        std::fs::write(dir.join("structure.toml"), structure).unwrap();
        // 默认 error 不可忽略：降为 warning 再测
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::write(
            dir.join("config/compiler.toml"),
            "[severity_overrides]\norphan_reference = \"warning\"\n",
        )
        .unwrap();
    }

    fn scene_of(d: &story_compiler::Diagnostic) -> &str {
        d.loc.structure.as_ref().map(|s| s.as_str()).unwrap_or("")
    }

    /// 同码不同目标：只忽略一项，另一项照常报出
    #[test]
    fn ignore_one_of_same_code_different_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        two_orphan_pov_scenes(dir);

        let before = crate::compile_project(dir).unwrap();
        let target = before
            .diagnostics
            .iter()
            .find(|d| d.code.as_str() == "orphan_pov_target" && scene_of(d) == "sc_01_01")
            .expect("夹具应报 sc_01_01");

        ignore_diagnostic(
            dir,
            &IgnoreRequest::for_diagnostic(target, "回忆场景，角色已故但以回忆出场"),
        )
        .unwrap();

        let after = crate::compile_project(dir).unwrap();
        let codes: Vec<&str> = after
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "orphan_pov_target")
            .map(scene_of)
            .collect();
        assert_eq!(
            codes,
            vec!["sc_01_02"],
            "只应吞掉 sc_01_01，sc_01_02 照常报出"
        );
        assert_eq!(after.ignored_count, 1);
    }

    fn first_orphan_pov<'a>(result: &'a crate::CompileResult, scene: &str) -> &'a Diagnostic {
        result
            .diagnostics
            .iter()
            .find(|d| d.code.as_str() == "orphan_pov_target" && scene_of(d) == scene)
            .unwrap()
    }

    /// 无效请求：Error 级、空原因、不存在的目标/证据 → 全部拒绝且不落盘
    #[test]
    fn rejects_error_blank_reason_and_nonexistent_problem() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        two_orphan_pov_scenes(dir);

        // 空原因
        let result = crate::compile_project(dir).unwrap();
        let d = first_orphan_pov(&result, "sc_01_01");
        let err = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(d, "  ")).unwrap_err();
        assert!(err.to_string().contains("原因"), "{err}");

        // 证据变了（目标角色换成另一个）= 另一个问题，不存在
        let mut req = IgnoreRequest::for_diagnostic(d, "回忆");
        req.evidence = req.evidence.replace("c_missing", "c_ghost");
        let err = ignore_diagnostic(dir, &req).unwrap_err();
        assert!(matches!(err, StudioError::NotFound(_)), "{err}");

        // 级别与当前不一致
        let mut req = IgnoreRequest::for_diagnostic(d, "回忆");
        req.severity = "hint".into();
        assert!(ignore_diagnostic(dir, &req).is_err());

        // Error 级不可忽略：恢复默认级别（error）
        std::fs::write(dir.join("config/compiler.toml"), "").unwrap();
        let result = crate::compile_project(dir).unwrap();
        let d = first_orphan_pov(&result, "sc_01_01");
        let err = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(d, "回忆")).unwrap_err();
        assert!(err.to_string().contains("Error"), "{err}");

        let toml = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
        assert!(
            !toml.contains("ignored_diagnostics"),
            "拒绝的请求不得落盘: {toml}"
        );
    }

    /// 重开仍生效、升级为 Error 不再吞、撤销（恢复）后问题回来
    #[test]
    fn persists_across_reopen_escalates_and_restores() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        two_orphan_pov_scenes(dir);

        let result = crate::compile_project(dir).unwrap();
        let d = first_orphan_pov(&result, "sc_01_01");
        let list = ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(d, "回忆场景")).unwrap();
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.suppressed_count, 1);
        assert!(list.entries[0].active);
        assert_eq!(list.entries[0].entry.reason, "回忆场景");
        assert_eq!(list.entries[0].entry.severity, "warning");
        assert!(list.entries[0].entry.ignored_at > 0);

        // 重开：只从磁盘读（新进程语义）
        let reopened = list_ignores(dir).unwrap();
        assert_eq!(reopened.entries.len(), 1);
        assert!(reopened.entries[0].active);
        assert_eq!(
            reopened.entries[0].id, list.entries[0].id,
            "id 由内容派生，重算恒等"
        );
        let after = crate::compile_project_full(dir).unwrap();
        assert_eq!(after.ignored_count, 1);
        assert_eq!(
            after
                .diagnostics
                .iter()
                .filter(|d| d.code.as_str() == "orphan_pov_target")
                .count(),
            1
        );

        // 升级为 Error：不再吞，照常报出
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
        let escalated = crate::compile_project(dir).unwrap();
        assert_eq!(escalated.ignored_count, 0);
        assert_eq!(
            escalated
                .diagnostics
                .iter()
                .filter(|d| d.code.as_str() == "orphan_pov_target")
                .count(),
            2,
            "升级为 Error 的诊断不能被吞掉"
        );
        assert!(!escalated
            .diagnostics
            .iter()
            .any(|d| scene_of(d) == "sc_01_01" && d.severity != Severity::Error));

        // 撤销：问题回来，列表清空
        let restored = restore_ignore(dir, &list.entries[0].id).unwrap();
        assert!(restored.entries.is_empty());
        assert_eq!(restored.suppressed_count, 0);
        std::fs::write(
            dir.join("config/compiler.toml"),
            "[severity_overrides]\norphan_reference = \"warning\"\n",
        )
        .unwrap();
        let result = crate::compile_project(dir).unwrap();
        assert_eq!(result.ignored_count, 0);
        assert_eq!(
            result
                .diagnostics
                .iter()
                .filter(|d| d.code.as_str() == "orphan_pov_target")
                .count(),
            2
        );
        assert!(matches!(
            restore_ignore(dir, "nope"),
            Err(StudioError::NotFound(_))
        ));
    }

    /// 与规则开关共存：关→开规则不丢例外，格式保持；增量与全量一致；无目标不可忽略
    #[test]
    fn coexists_with_rule_toggle_preserves_format_and_is_path_independent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        two_orphan_pov_scenes(dir);
        std::fs::write(
            dir.join("config/compiler.toml"),
            "# 作者注释\n[plugins.weather_consistency]\nenabled = true\n\n[severity_overrides]\n# 回忆场景先降级\norphan_reference = \"warning\"\n\n[unknown_future_table]\nk = \"v\"\n",
        )
        .unwrap();

        let result = crate::compile_project(dir).unwrap();
        let d = first_orphan_pov(&result, "sc_01_01");
        ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(d, "回忆场景")).unwrap();

        let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
        for keep in [
            "# 作者注释",
            "[plugins.weather_consistency]",
            "# 回忆场景先降级",
            "[unknown_future_table]",
            "[[ignored_diagnostics]]",
            "reason = \"回忆场景\"",
        ] {
            assert!(after.contains(keep), "应保留 {keep:?}: {after}");
        }

        // 规则开关关→开：例外仍在且仍生效（两者分开存放）
        crate::compiler_config::set_rule_enabled(dir, "orphan_reference", false).unwrap();
        assert_eq!(crate::compile_project(dir).unwrap().ignored_count, 0);
        crate::compiler_config::set_rule_enabled(dir, "orphan_reference", true).unwrap();
        let result = crate::compile_project(dir).unwrap();
        assert_eq!(result.ignored_count, 1, "规则重开后例外应继续生效");
        assert_eq!(list_ignores(dir).unwrap().entries.len(), 1);
        let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
        assert!(
            after.contains("# 作者注释") && after.contains("[unknown_future_table]"),
            "{after}"
        );

        // 增量与全量路径结果一致
        let full = crate::compile_project_full(dir).unwrap();
        assert_eq!(full.ignored_count, result.ignored_count);
        assert_eq!(full.diagnostics.len(), result.diagnostics.len());

        // 无具体目标的诊断不可忽略
        let floating = Diagnostic::new(
            story_compiler::DiagnosticSource::Parser,
            Severity::Warning,
            "x",
            "m",
            story_compiler::SourceLocation::none(),
        );
        assert!(ignorable_reason(&floating).unwrap().contains("具体目标"));
        assert!(ignorable_reason(d).is_none());
    }

    /// 问题消失：例外保留供审计但标记 inactive；损坏的配置文件 → Err 且不覆盖
    #[test]
    fn vanished_problem_keeps_inactive_entry_and_corrupt_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        two_orphan_pov_scenes(dir);
        let result = crate::compile_project(dir).unwrap();
        let d = first_orphan_pov(&result, "sc_01_01");
        ignore_diagnostic(dir, &IgnoreRequest::for_diagnostic(d, "回忆场景")).unwrap();

        // 修好 POV：问题消失，例外仍在（inactive），不被吞任何东西
        let structure = std::fs::read_to_string(dir.join("structure.toml"))
            .unwrap()
            .replace("pov = \"c_missing\"", "pov = \"\"");
        std::fs::write(dir.join("structure.toml"), structure).unwrap();
        let result = crate::compile_project(dir).unwrap();
        assert_eq!(result.ignored_count, 0);
        let list = list_ignores(dir).unwrap();
        assert_eq!(list.entries.len(), 1, "问题消失不自动删例外（审计）");
        assert!(!list.entries[0].active);
        assert_eq!(list.suppressed_count, 0);

        // 损坏文件：读写都拒绝，内容不动
        let broken = "[severity_overrides\norphan_reference = \n";
        std::fs::write(dir.join("config/compiler.toml"), broken).unwrap();
        assert!(matches!(list_ignores(dir), Err(StudioError::Config(_))));
        let result = crate::compile_project(dir).unwrap();
        assert_eq!(result.ignored_count, 0, "损坏时编译退回无忽略，不阻断");
        assert!(matches!(
            restore_ignore(dir, &entry_id(&d_entry(d))),
            Err(StudioError::Config(_))
        ));
        assert_eq!(
            std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap(),
            broken
        );
    }

    fn d_entry(d: &Diagnostic) -> story_project_format::IgnoredDiagnostic {
        IgnoreRequest::for_diagnostic(d, "x").entry()
    }
}

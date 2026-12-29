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
/// 不在 compiler 内置注册表，这里补进管理目录。无覆盖时按硬编码分级产出
/// （Hint/Warning），默认按 Warning 展示；作者给了显式级别则后置诊断整体
/// 改用该级别（compile.rs `apply_orchestration_severity`），与这里的显示一致。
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

/// 规则 ID → 中文名（面板展示用；ID 仍是唯一键）。公开查找：审稿工作台、
/// 审稿报告与规则面板共用同一口径，未知 ID 回退 ID 本身。
pub fn rule_display_name(id: &str) -> String {
    RULE_NAMES
        .iter()
        .chain(ORCHESTRATION_RULES.iter())
        .find(|(rid, _)| *rid == id)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| id.to_string())
}

fn rule_name(id: &str) -> String {
    rule_display_name(id)
}

/// 规则 ID → 一句静态修复建议。文案由内置规则实现（`story_compiler` 的
/// `builtin_rules.rs`）与编排层后置检查（`compile.rs`）归纳而来：说明什么
/// 情况会触发、改什么能消除，与规则行为同源，不含 AI。
const RULE_ADVICE: &[(&str, &str)] = &[
    (
        "ir_invariants",
        "语义边的端点或片段链表指向了不存在的对象（多为手工改坏的结构数据）：运行修复数据（repair_project）或重新录入相关实体与片段可消除",
    ),
    (
        "orphan_reference",
        "片段锚点或场景 POV 引用了不存在的实体：补建被引用的实体，或把引用改为已存在的实体 ID",
    ),
    (
        "duplicate_symbol",
        "同类型实体共享同一显示名，Entity Linking 无法区分、提及会被丢弃：修改其中之一的显示名，或改用别名（symbol / aliases）",
    ),
    (
        "anchor_target_exists",
        "预留检查，当前版本不产出诊断：如需核对锚点，检查片段 anchors 引用的实体是否存在",
    ),
    (
        "fragment_text_residue",
        "片段正文里混入了 frontmatter 形态的 id / anchors 残块：运行修复数据（repair_project）清理",
    ),
    (
        "assertion_contradiction",
        "同一实体的同一单值事实（年龄 / 生死等）在重叠时间段记录了不同取值：给旧断言补 valid_until 收窄区间，或废弃（retire / delete）其中一条",
    ),
    (
        "orphan_assertion",
        "断言引用的主体或对象实体已不存在：恢复该实体，或废弃 / 删除这条断言",
    ),
    (
        "dead_character_revived",
        "角色在死亡断言之后仍有确认出场（appears）锚点：删除该出场锚点、把出场改为提及（mentioned），或修正死亡时间",
    ),
    (
        "age_inconsistency",
        "同一角色相邻两条年龄断言的年龄差与间隔年数不符：修正年龄值或起始年份，使年龄差等于时间差",
    ),
    (
        "validity_window_illegal",
        "断言的有效区间倒置（valid_until 早于 valid_from）：修正这两个时间字段",
    ),
    (
        "evidence_mismatch",
        "断言引用的证据不存在、指向的片段被删，或片段正文已偏离登记摘录：事实仍成立时用 refresh_evidence 刷新基线，不成立则废弃该断言",
    ),
    (
        "thread_checks",
        "核对线索的埋设 / 揭示 / 回收设置：revealed_at 不得早于 planted_at、resolves 不成环且目标存在、引用的实体存在；长期不用的 Planned 线索补 planted_at，或设 due_volume 获得卷级提醒",
    ),
    (
        "knowledge_regression",
        "观察者对线索的认知沿阅读序出现倒退（unknown → suspected → known 之外的方向）：核对相关场景的认知录入，调整状态使其单调推进",
    ),
    (
        "timeline_checks",
        "核对场景的 story_time / story_time_anchor / story_time_gap：时间应沿阅读序推进、数值与标签锚一致、间隔标注与实际差值相符；确为闪回 / 倒叙时给场景加倒叙标记可豁免时序提示",
    ),
];

/// 解析器诊断的静态建议
const PARSER_ADVICE: &str =
    "解析阶段的结构或 frontmatter 格式错误：按消息定位到对应文件修正写法后重新检查";

/// 语义校验器诊断的静态建议
const VALIDATOR_ADVICE: &str =
    "语义校验器提示：按消息内容核对相应事实，确认属于刻意设计时可单条忽略";

/// 未知规则的通用建议
const GENERIC_ADVICE: &str = "在诊断面板的规则说明里查看该检查的含义";

/// 规则 ID → 一句静态修复建议。
///
/// 覆盖内置规则（RULE_NAMES）与编排层检查（ORCHESTRATION_RULES）的全部 ID；
/// 解析器（"parser"）与语义校验器（"validator:<name>"）诊断各给一句对应
/// 建议；未知 ID 回退通用建议。
pub fn rule_advice(id: &str) -> String {
    if id == "parser" {
        return PARSER_ADVICE.to_string();
    }
    if id.starts_with("validator:") {
        return VALIDATOR_ADVICE.to_string();
    }
    RULE_ADVICE
        .iter()
        .find(|(rid, _)| *rid == id)
        .map(|(_, advice)| (*advice).to_string())
        .unwrap_or_else(|| GENERIC_ADVICE.to_string())
}

/// 全部可配规则 ID（内置注册表 + 编排层检查）
fn known_rule_ids() -> Vec<(String, String)> {
    let registry = RuleRegistry::new(CompilerConfig::default());
    let mut ids: Vec<(String, String)> = registry
        .all_rules()
        .map(|r| {
            (
                r.id().to_string(),
                r.default_severity().as_str().to_string(),
            )
        })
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
    Sev,
    Invalid,
}

fn classify(value: &str) -> SevValue {
    if value.eq_ignore_ascii_case("off") {
        SevValue::Off
    } else if value.parse::<Severity>().is_ok() {
        SevValue::Sev
    } else {
        SevValue::Invalid
    }
}

/// 暂存表：关闭规则时被 "off" 顶替的原条目（连同批注）整项挪到这里，
/// 恢复时原样挪回。编译不读此表；只在两层都已显式给值时才会用到。
const STASH_TABLE: &str = "rule_stash";

/// 关闭 / 恢复一条规则（写 config/compiler.toml，原子落盘）。
///
/// - 关闭：在空闲的一层写 `<id> = "off"`——`severity_overrides` 该键不存在
///   就写它，否则写 `rules`；两层都已有值时，把 `severity_overrides` 的原条目
///   整项（含批注）挪进 `[rule_stash]`，再在 `severity_overrides` 写 "off"。
///   这样 `rules` 与 `severity_overrides` 各自的输入都不会被改写或折叠。
/// - 恢复：摘掉两层的 "off"；`[rule_stash]` 有该规则则挪回
///   `severity_overrides` 原位。关闭→恢复后文件逐字回到原样。
/// - 普通表与合法内联表（`rules = { x = "off" }`）行为相同。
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
    } else {
        if enabled {
            return Ok(()); // 无文件 = 全默认启用，恢复无事可做
        }
        toml_edit::Document::new()
    };

    if enabled {
        // 恢复：摘掉关闭标记，让两层原有输入重新生效
        let so_off = matches!(
            entry_str(doc.get("severity_overrides"), rule_id).map(classify),
            Some(SevValue::Off)
        );
        let rules_off = matches!(
            entry_str(doc.get("rules"), rule_id).map(classify),
            Some(SevValue::Off)
        );
        // 暂存条目挪回前，先在同一份已解析文档上校验：类型必须是字符串
        // （覆盖表要求 String），目标位置（摘掉 off 之后）不能已有作者输入；
        // 任一冲突 → 明确报错、不落盘
        let restoring = so_off || rules_off;
        let stashed = if restoring {
            entry(doc.get(STASH_TABLE), rule_id).cloned()
        } else {
            None
        };
        // 暂存条目挪回前，先在同一份已解析文档上校验：类型必须是字符串
        // （覆盖表要求 String），目标位置（摘掉 off 之后）不能已有作者输入；
        // 任一冲突 → 明确报错、不落盘
        let slot_taken = entry(doc.get("severity_overrides"), rule_id).is_some_and(|_| !so_off);
        if let Some(stashed) = &stashed {
            if stashed.as_str().is_none() {
                return Err(stash_conflict(rule_id, "暂存条目不是字符串"));
            }
            if slot_taken {
                return Err(stash_conflict(
                    rule_id,
                    "而 [severity_overrides] 同键已有作者输入",
                ));
            }
        }
        if let Some(item) = stashed {
            // 被关闭顶替的覆盖条目挪回原位：原位换值，键的装饰与位置不动
            remove_entry(&mut doc, STASH_TABLE, rule_id)?;
            if so_off {
                replace_entry(&mut doc, "severity_overrides", rule_id, item)?;
            } else {
                insert_entry(&mut doc, "severity_overrides", rule_id, item)?;
            }
        } else if so_off {
            remove_entry(&mut doc, "severity_overrides", rule_id)?;
        }
        if rules_off {
            remove_entry(&mut doc, "rules", rule_id)?;
        }
        if so_off && is_blank_table(&doc, "severity_overrides") {
            doc.remove("severity_overrides");
        }
        if rules_off && is_blank_table(&doc, "rules") {
            doc.remove("rules");
        }
        // 暂存表空了就整表摘掉，不给作者留空壳
        if doc
            .get(STASH_TABLE)
            .and_then(|i| i.as_table())
            .is_some_and(toml_edit::Table::is_empty)
        {
            doc.remove(STASH_TABLE);
        }
    } else {
        // 已在任一层关闭 → 不重复写
        let already_off = ["severity_overrides", "rules"].iter().any(|t| {
            entry_str(doc.get(t), rule_id).is_some_and(|v| matches!(classify(v), SevValue::Off))
        });
        if !already_off {
            let so_taken = entry(doc.get("severity_overrides"), rule_id).is_some();
            let rules_taken = entry(doc.get("rules"), rule_id).is_some();
            if !so_taken {
                insert_entry(&mut doc, "severity_overrides", rule_id, off_item())?;
            } else if !rules_taken {
                insert_entry(&mut doc, "rules", rule_id, off_item())?;
            } else {
                // 两层都已有作者输入：覆盖条目整项挪进暂存表，保住批注与原值。
                // 暂存表已有同键 → 冲突，不覆盖既有暂存、不落盘
                if entry(doc.get(STASH_TABLE), rule_id).is_some() {
                    return Err(stash_conflict(rule_id, "已有同键暂存值，不覆盖"));
                }
                let displaced = replace_entry(&mut doc, "severity_overrides", rule_id, off_item())?;
                let stash = ensure_table(&mut doc, STASH_TABLE)?;
                if stash
                    .decor()
                    .prefix()
                    .is_none_or(|p| p.as_str().unwrap_or("").is_empty())
                {
                    stash
                        .decor_mut()
                        .set_prefix("\n# StoryStudio 暂存：关闭规则时被 \"off\" 顶替的原覆盖条目，恢复规则时自动挪回\n");
                }
                if let Some(item) = displaced {
                    stash.insert(rule_id, item);
                } else {
                    // 键本就不在（理论不可达）：退回追加写入
                    insert_entry(&mut doc, "severity_overrides", rule_id, off_item())?;
                }
            }
        }
    }

    // 落盘前把结果按严格口径重新解析一次：不通过就放弃写入，保留原文件
    let out = doc.to_string();
    story_project_format::CompilerConfigFile::from_toml_str(&out).map_err(|e| {
        StudioError::Config(format!(
            "修改后的 config/compiler.toml 未通过校验，已放弃写入、保留原文件：{e}"
        ))
    })?;
    // 原子落盘（先建目录再写：项目可能从未生成过 config/）
    std::fs::create_dir_all(paths.config_dir())?;
    story_project_format::atomic::write(&path, &out)
        .map_err(|e| StudioError::Io(format!("写入 config/compiler.toml 失败：{e}")))
}

/// `[rule_stash]` 与本次修改冲突：文件未改动，由作者决定如何处置
fn stash_conflict(rule_id: &str, why: &str) -> StudioError {
    StudioError::Config(format!(
        "config/compiler.toml 的 [rule_stash] 与规则 {rule_id} 冲突（{why}），未修改文件"
    ))
}

/// 顶层表某键的条目；普通表 `[table]` 与内联表 `key = { .. }` 都支持。
/// 表或键不存在、不是表 → None
fn off_item() -> toml_edit::Item {
    toml_edit::value("off")
}

fn entry<'a>(item: Option<&'a toml_edit::Item>, rule_id: &str) -> Option<&'a toml_edit::Item> {
    item.and_then(|i| i.get(rule_id)).filter(|i| !i.is_none())
}

/// 顶层表某键的原始字符串值（普通表 / 内联表；键或表不存在 = None）
fn entry_str<'a>(item: Option<&'a toml_edit::Item>, rule_id: &str) -> Option<&'a str> {
    entry(item, rule_id)?.as_str()
}

fn not_a_table(key: &str) -> StudioError {
    StudioError::Config(format!(
        "config/compiler.toml 的 [{key}] 不是表，无法安全修改"
    ))
}

/// 取名（或建）顶层 table（新建的总是普通表）；该键存在但不是表/内联表 → 报错（不动它）
fn ensure_table<'a>(
    doc: &'a mut toml_edit::Document,
    key: &str,
) -> Result<&'a mut toml_edit::Table, StudioError> {
    if doc.get(key).is_none() {
        doc[key] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    match doc.get_mut(key) {
        Some(toml_edit::Item::Table(t)) => Ok(t),
        _ => Err(not_a_table(key)),
    }
}

/// 顶层表写入（或替换）一个键；内联表走 `key = { .. }` 内部，普通表走表体
fn insert_entry(
    doc: &mut toml_edit::Document,
    table_key: &str,
    rule_id: &str,
    item: toml_edit::Item,
) -> Result<(), StudioError> {
    match doc.get_mut(table_key) {
        Some(toml_edit::Item::Table(t)) => {
            t.insert(rule_id, item);
        }
        Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(t))) => {
            let value = item.into_value().map_err(|_| not_a_table(table_key))?;
            t.insert(rule_id, value);
        }
        Some(_) => return Err(not_a_table(table_key)),
        None => {
            ensure_table(doc, table_key)?.insert(rule_id, item);
        }
    }
    Ok(())
}

/// 从顶层表摘出一个键，返回其整项（含批注）；表或键不存在 → None
fn remove_entry(
    doc: &mut toml_edit::Document,
    table_key: &str,
    rule_id: &str,
) -> Result<Option<toml_edit::Item>, StudioError> {
    Ok(match doc.get_mut(table_key) {
        Some(toml_edit::Item::Table(t)) => t.remove(rule_id),
        Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(t))) => {
            t.remove(rule_id).map(toml_edit::Item::Value)
        }
        Some(_) => return Err(not_a_table(table_key)),
        None => None,
    })
}

/// 原位替换顶层表某键的值——键的装饰与位置都不动——返回被换下的整项；
/// 表或键不存在 → None（调用方决定是否追加）
fn replace_entry(
    doc: &mut toml_edit::Document,
    table_key: &str,
    rule_id: &str,
    item: toml_edit::Item,
) -> Result<Option<toml_edit::Item>, StudioError> {
    Ok(match doc.get_mut(table_key) {
        Some(toml_edit::Item::Table(t)) => {
            t.get_mut(rule_id).map(|old| std::mem::replace(old, item))
        }
        Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(t))) => {
            let value = item.into_value().map_err(|_| not_a_table(table_key))?;
            t.get_mut(rule_id)
                .map(|old| toml_edit::Item::Value(std::mem::replace(old, value)))
        }
        Some(_) => return Err(not_a_table(table_key)),
        None => None,
    })
}

/// 空且无任何批注的普通表：摘掉后不留痕（关闭时由我们新建的那种；
/// toml_edit 新建表自带 "\n" 前缀，纯空白不算批注）
fn is_blank_table(doc: &toml_edit::Document, key: &str) -> bool {
    let Some(toml_edit::Item::Table(t)) = doc.get(key) else {
        return false;
    };
    let blank = |d: &toml_edit::Decor| {
        // 纯空白（含 toml_edit 新建表自带的 "\n" 前缀）视作无批注
        d.prefix()
            .is_none_or(|p| p.as_str().unwrap_or("").trim().is_empty())
            && d.suffix()
                .is_none_or(|p| p.as_str().unwrap_or("").trim().is_empty())
    };
    let key_decor = doc.as_table().key_decor(key).map(blank).unwrap_or(true);
    t.is_empty() && blank(t.decor()) && key_decor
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

        assert!(crate::compile_project(dir)
            .unwrap()
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "orphan_pov_target"));

        set_rule_enabled(dir, "orphan_reference", false).unwrap();

        let after = std::fs::read_to_string(dir.join("config/compiler.toml")).unwrap();
        assert!(after.contains("# 作者手写注释"), "注释应保留: {after}");
        assert!(after.contains("[plugins.weather_consistency]"), "{after}");
        assert!(after.contains("[unknown_future_table]"), "{after}");
        assert!(
            after.contains("dead_character_revived = \"error\""),
            "{after}"
        );

        let result = crate::compile_project(dir).unwrap();
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "orphan_pov_target"),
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

        let err = set_rule_enabled(dir, "no_such_rule", false)
            .unwrap_err()
            .to_string();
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
    #[cfg(unix)]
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

        let err = set_rule_enabled(dir, "orphan_reference", false)
            .unwrap_err()
            .to_string();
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

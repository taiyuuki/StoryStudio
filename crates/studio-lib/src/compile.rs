//! 编译编排 — parse → load KB → compile → 结构化结果

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use story_compiler::{compile, CompileRequest, CompilerConfig, Diagnostics, RuleRegistry};
use story_ir::{LocationIndex, StoryIR};
use story_knowledge::KnowledgeBase;
use story_parser::{parse_project, ParseOutput};
use story_project_format::{AssertionsFile, EvidenceFile, ProjectPaths, ThreadsFile};

use crate::error::StudioError;

// ============================================================================
// CompileResult
// ============================================================================

/// 编译结果——包含解析产物 + 诊断 + 统计
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompileResult {
    /// 解析后的 Story IR
    pub ir: StoryIR,
    /// 实体出场索引（派生缓存）
    pub location_index: LocationIndex,
    /// 编译诊断（Error / Warning）
    pub diagnostics: Diagnostics,
    /// 解析阶段的警告（非阻断）
    pub warnings: Vec<story_parser::ParseError>,
    /// 被项目级单条忽略吞掉的诊断数（RFC-0005 §6；只吞非 Error）
    #[serde(default)]
    pub ignored_count: usize,
    /// 与 `diagnostics` 逐条对齐的场景 ID：该诊断落到的场景（结构定位是场景、
    /// 片段所属场景、断言证据所在场景），按阅读序去重。时间线视图靠它把问题
    /// 挂到事件卡片上；断言级问题（年龄 / 生死）因此能回溯到写下证据的场景
    #[serde(default)]
    pub diag_scenes: Vec<Vec<String>>,
    /// 统计信息
    pub stats: CompileStats,
}

/// 编译统计
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompileStats {
    pub fragment_count: usize,
    pub entity_count: usize,
    pub edge_count: usize,
    pub assertion_count: usize,
    pub evidence_count: usize,
}

// ============================================================================
// API
// ============================================================================

/// 编译项目（带增量解析尝试）
///
/// 编排流程：
/// 1. 尝试增量解析（有缓存时），否则全量解析
/// 2. 加载 Knowledge Base（可选）
/// 3. 执行编译检查
/// 4. 返回结构化结果
pub fn compile_project(dir: &Path) -> Result<CompileResult, StudioError> {
    compile_impl(dir, false)
}

/// 强制全量编译（忽略增量缓存）
pub fn compile_project_full(dir: &Path) -> Result<CompileResult, StudioError> {
    compile_impl(dir, true)
}

/// 未应用单条忽略的编译结果（校验忽略请求用：要看到被吞掉的问题本身）
pub(crate) fn compile_project_full_unfiltered(dir: &Path) -> Result<CompileResult, StudioError> {
    compile_with(dir, true, false)
}

// ============================================================================
// 内部实现
// ============================================================================

fn compile_impl(dir: &Path, force_full: bool) -> Result<CompileResult, StudioError> {
    compile_with(dir, force_full, true)
}

/// `apply_ignore` = false 时返回未应用单条忽略的集合（校验忽略请求用）
fn compile_with(
    dir: &Path,
    force_full: bool,
    apply_ignore: bool,
) -> Result<CompileResult, StudioError> {
    let paths = ProjectPaths::new(dir);

    // 1. 解析
    let parse_output = if force_full {
        parse_full(dir)?
    } else {
        // 尝试增量（CLI v0.1 策略：每次重新解析）
        parse_full(dir)?
    };

    // 保存缓存（hash 快照，供未来增量用）
    save_parse_cache(&paths, &parse_output);

    // 2. 加载 KB
    let kb = load_knowledge_base(&paths);

    // 3. 编译（规则配置来自 config/compiler.toml，文件缺失/损坏退回默认）
    let compiler_config = load_compiler_config(&paths);
    let registry = RuleRegistry::new(compiler_config.clone());
    let request = CompileRequest::full_build();
    let mut diagnostics = compile(
        &registry,
        &parse_output.ir,
        Some(&parse_output.location_index),
        kb.as_ref(),
        Some(&parse_output.threads),
        &request,
        // 全量编译，无增量续期（接入增量时传上次结果，未跑规则的诊断以
        // Stale 续期而不是消失——那是"增量假绿"的根源）
        None,
    );

    // 3.5 unused_thread 卷级分级（见下方函数注释）；thread_checks 被禁用时一并跳过
    if !compiler_config.disabled.contains("thread_checks") {
        grade_unused_thread_diagnostics(&paths, &mut diagnostics);
        apply_orchestration_severity(&compiler_config, "thread_checks", &mut diagnostics);
    }

    // 3.6 时间线冲突检查（场景时序回退 / 数值锚与历法标签锚不一致 / 间隔标注脱节）；
    // timeline_checks 被禁用时一并跳过
    if !compiler_config.disabled.contains("timeline_checks") {
        check_timeline_conflicts(&paths, &parse_output.ir, &mut diagnostics);
        apply_orchestration_severity(&compiler_config, "timeline_checks", &mut diagnostics);
    }

    // 3.7 项目级单条忽略（RFC-0005 §6）：只吞稳定键完全吻合的非 Error 诊断。
    // 完整与增量走同一条路径，重查结果一致。
    let ignored_count = if apply_ignore {
        let ignores = crate::diagnostic_ignore::load_ignores_for_compile(&paths);
        crate::diagnostic_ignore::apply_ignores(&mut diagnostics, &ignores)
    } else {
        0
    };

    // 组装结果（诊断 → 场景的映射在忽略生效之后算，才与最终列表逐条对齐）
    let reading_order = parse_output.ir.document.reading_index_map();
    let diag_scenes = diagnostics
        .0
        .iter()
        .map(|d| diagnostic_scenes(d, &parse_output.ir, kb.as_ref(), &reading_order))
        .collect();
    let stats = CompileStats {
        fragment_count: parse_output.ir.document.all_fragments().count(),
        entity_count: parse_output.ir.semantic.node_count(),
        edge_count: parse_output.ir.semantic.edge_count(),
        assertion_count: kb.as_ref().map(|k| k.assertion_count()).unwrap_or(0),
        evidence_count: kb.as_ref().map(|k| k.evidence_count()).unwrap_or(0),
    };

    Ok(CompileResult {
        ir: parse_output.ir,
        location_index: parse_output.location_index,
        diagnostics,
        warnings: parse_output.warnings,
        ignored_count,
        diag_scenes,
        stats,
    })
}

/// 一条诊断落到的场景（去重、按阅读序）。
///
/// - 结构定位是场景 → 该场景；
/// - 片段定位 → 片段所属场景；
/// - 断言定位 → 断言证据所在的场景（断言本身没有「发生在哪一场」，能回溯的
///   只有写下它的正文）。
///
/// 只做确定性的归属，不推测：定位不到任何场景时返回空，调用方按「全书级问题」展示。
/// `reading_order` 是调用方一次建好的阅读序索引表（逐键查 `reading_index` 是 O(n²)）。
pub(crate) fn diagnostic_scenes(
    d: &story_compiler::Diagnostic,
    ir: &StoryIR,
    kb: Option<&KnowledgeBase>,
    reading_order: &BTreeMap<story_ir::StableId, u32>,
) -> Vec<String> {
    let mut scenes: Vec<&str> = Vec::new();
    if let Some(id) = &d.loc.structure {
        if ir.document.get_scene(id).is_some() {
            scenes.push(id.as_str());
        }
    }
    if let Some(fragment) = &d.loc.fragment {
        if let Some(scene) = ir.document.scene_of_fragment(fragment) {
            scenes.push(scene.as_str());
        }
    }
    if let (Some(assertion_id), Some(kb)) = (&d.loc.assertion, kb) {
        if let Some(assertion) = kb.get_assertion(assertion_id) {
            for evidence in kb.evidence_for(assertion) {
                if let Some(scene) = ir.document.scene_of_fragment(&evidence.loc) {
                    scenes.push(scene.as_str());
                }
            }
        }
    }
    scenes.sort_by_key(|id| {
        reading_order
            .get(&story_ir::StableId::new_unchecked(*id))
            .copied()
            .unwrap_or(u32::MAX)
    });
    scenes.dedup();
    scenes.into_iter().map(str::to_string).collect()
}

/// 全量解析（错误归一化为 StudioError）
fn parse_full(dir: &Path) -> Result<ParseOutput, StudioError> {
    parse_project(dir).map_err(StudioError::from)
}

/// 从 config/compiler.toml 构建规则配置（RFC-0003 §5.6）。
///
/// `rules` 与 `severity_overrides` 合并（后者后写、级别覆盖优先级更高）；
/// 值为 "off" 时禁用整条规则——关闭标记在任一层出现即生效，且不会被另一层
/// 的级别覆盖（`disabled` 集合只增不删：`[rules] x = "off"` +
/// `[severity_overrides] x = "error"` 的实际语义是关闭，规则面板同样显示关闭）。
/// 其余按 Severity 解析；非法值静默忽略——配置是作者手改的文件，写错不该
/// 阻断编译。文件不存在/解析失败 → 默认配置（全部内置规则按默认级别）。
///
/// 例外表 `[[ignored_diagnostics]]` 类型错误时严格反序列化会整体失败；这里
/// 退一步只读规则部分（`rule_sections_from_toml_str`），不让坏例外表把作者
/// 写下的 Error 覆盖悄悄降回默认级别。例外表的读写另有严格口径（损坏即
/// Err、不覆盖），与这里无关。
pub(crate) fn load_compiler_config(paths: &ProjectPaths) -> CompilerConfig {
    let path = paths.config_dir().join("compiler.toml");
    let Ok(content) = std::fs::read_to_string(&path) else {
        return CompilerConfig::default();
    };
    let Ok(file) =
        story_project_format::CompilerConfigFile::from_toml_str(&content).or_else(|_| {
            story_project_format::CompilerConfigFile::rule_sections_from_toml_str(&content)
        })
    else {
        return CompilerConfig::default();
    };
    let mut config = CompilerConfig::default();
    for (rule_id, sev) in file.rules.into_iter().chain(file.severity_overrides) {
        if sev.eq_ignore_ascii_case("off") {
            config.disabled.insert(rule_id);
        } else if let Ok(s) = sev.parse() {
            config.severities.insert(rule_id, s);
        }
    }
    config
}

/// 编排层后置诊断遵循项目的有效级别（与规则面板 list_rules 的显示一致）。
///
/// 后置检查（unused_thread 分级、时间线冲突）按硬编码的 Hint/Warning 产出；
/// 作者在 config/compiler.toml 给 `thread_checks` / `timeline_checks` 写了
/// 显式级别（rules 或 severity_overrides）时，这里把该规则下全部诊断改成
/// 该级别——升级 Error 与降级 Hint 同样生效。无显式级别 → 保持硬编码分级。
/// 关闭（off）在调用方已整体跳过，后置处理不会让被关闭的规则复活。
fn apply_orchestration_severity(
    config: &CompilerConfig,
    rule_id: &str,
    diagnostics: &mut Diagnostics,
) {
    use story_compiler::DiagnosticSource;

    let Some(effective) = config.severities.get(rule_id) else {
        return;
    };
    for d in &mut diagnostics.0 {
        if matches!(&d.source, DiagnosticSource::Compiler { rule_id: rid } if rid.as_str() == rule_id)
        {
            d.severity = *effective;
        }
    }
}

// ============================================================================
// unused_thread 卷级分级
// ============================================================================

/// 用设计层信息（threads.toml 的 due_volume + chapters.toml 的卷完稿进度）
/// 重排 compiler 的 unused_thread 诊断。
///
/// compiler 只知道结构层（structure/fragments），不该读设计层的 chapters.toml；
/// 「该卷埋没埋」的判断放编排层做：
/// - due_volume 已到（该卷已封卷仍 Planned）→ Warning「本卷该埋未埋」；
/// - due_volume 未到 → 已排期，不报警；
/// - 未设 due_volume → 全书长线，降为 Hint（消除写作期长期挂着的黄色告警）。
///
/// 封卷判定：更大卷号里存在已动笔（writing/completed）的章节，其前的卷即封卷。
/// 不能只看本卷已有章节是否全部 completed——章节随写随录入，连载到一半时
/// 本卷已录章节全部完稿是常态，据此判「卷完稿」会在写作期频繁误报
/// （更大卷里只有规划章也不算：本卷之后仍可能补章）。
fn grade_unused_thread_diagnostics(paths: &ProjectPaths, diagnostics: &mut Diagnostics) {
    use story_compiler::{Diagnostic, DiagnosticSource, Severity, SourceLocation};

    if !diagnostics
        .0
        .iter()
        .any(|d| d.code.as_str() == "unused_thread")
    {
        return;
    }

    let threads = read_toml_if_exists::<ThreadsFile>(&paths.threads_toml()).unwrap_or_default();
    // 卷号语义依赖统一卷结构（outline.toml 为唯一真相源），走迁移读取
    let chapters = crate::mutations::load_chapters_file(paths).unwrap_or_default();

    // 封卷卷号：已动笔的最大卷号 - 1（该卷之前的全部封卷）；
    // 只立了规划章的更大卷不算——作者可能回到前卷继续补章
    let done_volume = chapters
        .chapters
        .iter()
        .filter(|c| c.status != story_project_format::STATUS_PLANNED)
        .map(|c| c.volume_order.saturating_sub(1))
        .max()
        .unwrap_or(0);

    // 摘除 compiler 的 unused_thread，按台账重排
    diagnostics.0.retain(|d| d.code.as_str() != "unused_thread");

    for t in &threads.threads {
        if t.priority != "main" || t.abandoned || t.planted_at.is_some() {
            continue;
        }
        match t.due_volume {
            Some(dv) if done_volume >= dv => {
                diagnostics.0.push(Diagnostic::new(
                    DiagnosticSource::Compiler {
                        rule_id: "thread_checks".to_string(),
                    },
                    Severity::Warning,
                    "unused_thread",
                    format!(
                        "线索 '{}' 计划第 {dv} 卷埋设，该卷已完稿仍未埋（本卷该埋未埋）",
                        t.title
                    ),
                    SourceLocation::none(),
                ));
            }
            Some(_) => {} // 已排期未到期，不算问题
            None => {
                diagnostics.0.push(Diagnostic::new(
                    DiagnosticSource::Compiler {
                        rule_id: "thread_checks".to_string(),
                    },
                    Severity::Hint,
                    "unused_thread",
                    format!(
                        "线索 '{}' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）",
                        t.title
                    ),
                    SourceLocation::none(),
                ));
            }
        }
    }
}

fn read_toml_if_exists<T>(path: &Path) -> Option<T>
where
    T: for<'de> serde::Deserialize<'de>,
{
    let content = std::fs::read_to_string(path).ok()?;
    if content.trim().is_empty() {
        return None;
    }
    toml::from_str(&content).ok()
}

// ============================================================================
// 时间线冲突检查
// ============================================================================

/// 场景时间线的三类静态冲突（RFC-0009 时间坐标系的编排层检查）：
///
/// - `scene_time_regression`：阅读序靠后的场景，可比时间反而更早。
///   先后按时间的覆盖范围判定（[`crate::timeline::classify_step`]，与时间线视图
///   同一条）：只到年的「2025 年」与「2025 年 12 月 31 日」先后未定，不算回退。
///   闪回/倒叙是合法叙事手段——回退场景或它的参照场景带倒叙 / 插叙标记
///   （标题或叙事功能含回忆、闪回、倒叙、插叙等字样，判定见
///   [`crate::timeline::is_flashback_scene`]，与时间线视图的叙事结构提示
///   共用）时豁免，其余报 Hint 提示核对。
///   挂在时间回退的那个场景上。
/// - `time_anchor_mismatch`：同一场景的数值时间（story_time）与历法标签锚
///   （story_time_anchor）折算后相差超过 1 年（仅单纪元可比；多纪元项目
///   两套刻度不同源，跳过）。Warning。挂在该场景上。
/// - `time_gap_mismatch`：story_time_gap 标注的间隔与前后场景时间锚差值
///   脱节（如标「3天」实际跨了两年）。差值同样按覆盖范围算：有一端只到月 / 年时
///   真实间隔落在一个范围里，标注值与其中某个值在容忍范围内吻合就不报；
///   先后未定（范围重叠）则核对不了、不报。
///   Hint。挂在标注间隔的场景上。
///
/// 三类诊断都带场景定位：一致性检查面板能跳回场景，作者能按场景逐条忽略，
/// 时间线视图靠 `CompileResult::diag_scenes` 把问题挂到事件卡片上。
///
/// 长篇写到几十万字时「分身两地、季节脱节、三天变半月」这类矛盾靠人眼
/// 已经盯不住；可比序数沿用 timeline.rs 的锚点折算（含纪元表）。
fn check_timeline_conflicts(
    paths: &ProjectPaths,
    ir: &story_ir::StoryIR,
    diagnostics: &mut Diagnostics,
) {
    use story_compiler::{Diagnostic, DiagnosticSource, Severity, SourceLocation};

    let eras = crate::timeline::load_eras(paths);
    // 阅读序索引一次建好：下面排序与定位都查它（逐键调 reading_index 是 O(n²)）
    let reading_order = ir.document.reading_index_map();

    // 阅读序场景序列（含时间标注）
    let mut scenes: Vec<&story_ir::SceneNode> = ir
        .document
        .all_nodes()
        .filter_map(|(_, node)| match node {
            story_ir::DocNode::Scene(s) => Some(s),
            _ => None,
        })
        .collect();
    scenes.sort_by_key(|s| reading_order.get(&s.id).copied().unwrap_or(0));

    let report = |diagnostics: &mut Diagnostics,
                  scene: &story_ir::SceneNode,
                  code: &str,
                  severity: Severity,
                  msg: String| {
        diagnostics.0.push(Diagnostic::new(
            DiagnosticSource::Compiler {
                rule_id: "timeline_checks".to_string(),
            },
            severity,
            code,
            msg,
            SourceLocation::structure(scene.id.clone()),
        ));
    };

    let scene_label = |s: &story_ir::SceneNode| {
        format!(
            "{}「{}」",
            s.id.as_str(),
            s.title.as_deref().unwrap_or("无标题")
        )
    };
    // 数值时间 → 单纪元序数（与 timeline.rs 的锚点折算同一刻度）
    let abs_ordinal = |cal: &story_ir::StoryCalendar| -> i64 {
        crate::timeline::numeric_ordinal(cal.year, cal.month, cal.day)
    };
    let calendar_label = |cal: &story_ir::StoryCalendar| -> String {
        match (cal.month, cal.day) {
            (Some(m), Some(d)) => format!("{}年{}月{}日", cal.year, m, d),
            (Some(m), None) => format!("{}年{}月", cal.year, m),
            _ => format!("{}年", cal.year),
        }
    };
    // 展示标签：优先历法标签锚（作者语言），否则数值时间
    let time_label = |s: &story_ir::SceneNode| -> String {
        s.story_time_anchor
            .clone()
            .or_else(|| s.story_time.as_ref().map(calendar_label))
            .unwrap_or_else(|| "?".to_string())
    };

    // 每个场景的可比序数：历法标签锚优先（可跨纪元），退回数值时间
    fn ordinal_of(s: &story_ir::SceneNode, eras: &[String]) -> Option<i64> {
        s.story_time_anchor
            .as_deref()
            .and_then(|a| crate::timeline::anchor_ordinal(a, eras))
            .or_else(|| {
                s.story_time
                    .as_ref()
                    .map(|cal| crate::timeline::numeric_ordinal(cal.year, cal.month, cal.day))
            })
    }

    // 步进输入：与全书时间线（scene_index::reading_steps）同一套范围与精度
    fn step_input_of<'a>(
        s: &'a story_ir::SceneNode,
        eras: &[String],
    ) -> crate::timeline::StepInput<'a> {
        let parts = ordinal_of(s, eras).map(crate::timeline::ordinal_parts);
        let range = parts.map(|(era, y, m, d)| {
            crate::timeline::TimeRange::from_parts(era, y, m as i64, d as i64)
        });
        let precision = match parts {
            Some((_, _, 0, _)) => crate::scene_index::TimePrecisionInfo::Year,
            Some((_, _, _, 0)) => crate::scene_index::TimePrecisionInfo::Month,
            Some(_) => crate::scene_index::TimePrecisionInfo::Day,
            None => crate::scene_index::TimePrecisionInfo::None,
        };
        crate::timeline::StepInput {
            id: s.id.as_str(),
            range,
            precision,
            flashback: crate::timeline::is_flashback_scene(
                s.title.as_deref(),
                s.function.as_deref(),
            ),
        }
    }

    // —— 1. 阅读序时序回退 ——
    // 判定与时间线视图是同一个函数：先后确定的回退才算，先后未定（范围重叠）不报
    let mut reference: Option<crate::timeline::StepInput<'_>> = None;
    let mut reference_scene: Option<&story_ir::SceneNode> = None;
    for scene in &scenes {
        let cur = step_input_of(scene, &eras);
        let comparable = cur.range.is_some();
        let (step, _) = crate::timeline::classify_step(reference.as_ref(), &cur);
        if let Some(p) = reference_scene {
            if step.kind == crate::timeline::StepKind::Backward && !step.narrative {
                report(
                    diagnostics,
                    scene,
                    "scene_time_regression",
                    Severity::Hint,
                    format!(
                        "阅读序上 {}（{}）晚于 {}（{}），故事时间反而更早——若非闪回/倒叙，请核对时间标注",
                        scene_label(scene),
                        time_label(scene),
                        scene_label(p),
                        time_label(p),
                    ),
                );
            }
        }
        // 未设时间与先后未定的场景之后，参照都换成当前这个可比场景
        if comparable {
            reference = Some(cur);
            reference_scene = Some(scene);
        }
    }

    // —— 2. 数值时间 vs 历法标签锚（仅单纪元刻度可比）——
    for scene in &scenes {
        let (Some(cal), Some(anchor)) = (&scene.story_time, &scene.story_time_anchor) else {
            continue;
        };
        let Some(a_ord) = crate::timeline::anchor_ordinal(anchor, &eras) else {
            continue; // 模糊标签（"某年"）合法，仅展示
        };
        // 多纪元刻度（锚落在非 0 纪元）与数值时间不同源，跳过
        if a_ord / crate::timeline::ERA_SPAN != 0 {
            continue;
        }
        let diff = (a_ord - abs_ordinal(cal)).abs();
        if diff > 10_000 {
            report(
                diagnostics,
                scene,
                "time_anchor_mismatch",
                Severity::Warning,
                format!(
                    "{} 的历法标签锚「{anchor}」与数值时间「{}」相差超过一年，两处标注应一致",
                    scene_label(scene),
                    calendar_label(cal),
                ),
            );
        }
    }

    // —— 3. 间隔标注 vs 时间锚差值 ——
    for window in scenes.windows(2) {
        let (a, b) = (window[0], window[1]);
        // gap 挂在靠后场景上（“与阅读序前一场景的间隔”）
        let Some(gap) = &b.story_time_gap else {
            continue;
        };
        let Some(gap_days) = parse_gap_days(gap) else {
            continue; // 模糊间隔（"数月"）合法
        };
        // 差值与时间线同一套判定：时间不可比、或两场时间范围重叠（先后未定）时核对不了
        let a_in = step_input_of(a, &eras);
        let b_in = step_input_of(b, &eras);
        let (step, _) = crate::timeline::classify_step(Some(&a_in), &b_in);
        let Some(min_days) = step.days.map(i64::abs) else {
            continue;
        };
        // 能确定的只有下限；上限取两端离对方最远的边界。有一端只到月 / 年时真实间隔
        // 落在这之间——标注值只要与其中的某个值吻合就不算脱节，不能只按下限判
        let (a_range, b_range) = (a_in.range.unwrap(), b_in.range.unwrap());
        let max_days = if step.kind == crate::timeline::StepKind::Backward {
            a_range.end - b_range.start
        } else {
            b_range.end - a_range.start
        }
        .max(min_days);
        // 脱节判据：沿用「量级差 3 倍以上，且较大一方超过一个月」（容忍月大月小的
        // 粗粒度误差）。标注偏大时与上限比，偏小时与下限比
        let too_large = gap_days > max_days && gap_days > max_days * 3 && gap_days > 30;
        let too_small = gap_days < min_days && min_days > gap_days * 3 && min_days > 30;
        if too_large || too_small {
            report(
                diagnostics,
                b,
                "time_gap_mismatch",
                Severity::Hint,
                format!(
                    "{} 标注「距上一场景 {gap}」，但其与前一场景的时间锚差值{}——间隔标注与时间线脱节",
                    scene_label(b),
                    if step.exact {
                        format!("约 {min_days} 天")
                    } else {
                        format!("至少 {min_days} 天")
                    },
                ),
            );
        }
    }
}

/// 解析间隔标注为天数：`3天` / `3日` / `2周` / `5月` / `1年`（ASCII 数字；
/// 中文数字与模糊量词（"数月"）返回 None，属于合法的仅展示数据）
fn parse_gap_days(gap: &str) -> Option<i64> {
    let t = gap.trim();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let n: i64 = digits.parse().ok()?;
    let rest = &t[digits.len()..];
    // 紧跟量词（允许"个"字：3个月）
    let unit = rest.trim_start_matches('个').trim();
    let per_day = match unit {
        u if u.starts_with('天') || u.starts_with('日') => 1,
        u if u.starts_with('周') || u.starts_with("星期") => 7,
        u if u.starts_with('月') => 30,
        u if u.starts_with('年') => 360,
        _ => return None,
    };
    Some(n * per_day)
}

/// 加载 Knowledge Base（无文件时返回 None）
pub(crate) fn load_knowledge_base(paths: &ProjectPaths) -> Option<KnowledgeBase> {
    let assertions_path = paths.knowledge_dir().join("assertions.toml");
    let evidence_path = paths.knowledge_dir().join("evidence.toml");

    let has_assertions = assertions_path.exists();
    let has_evidence = evidence_path.exists();

    if !has_assertions && !has_evidence {
        return None;
    }

    let mut kb = KnowledgeBase::new();

    if has_assertions {
        if let Ok(content) = std::fs::read_to_string(&assertions_path) {
            if let Ok(file) = AssertionsFile::from_toml_str(&content) {
                if let Ok(assertions) = file.to_assertions() {
                    for a in assertions {
                        kb.insert_assertion(a);
                    }
                }
            }
        }
    }

    if has_evidence {
        if let Ok(content) = std::fs::read_to_string(&evidence_path) {
            if let Ok(file) = EvidenceFile::from_toml_str(&content) {
                for e in file.to_evidence() {
                    kb.insert_evidence(e);
                }
            }
        }
    }

    Some(kb)
}

/// 保存解析缓存（文件 hash 快照）
fn save_parse_cache(paths: &ProjectPaths, _output: &ParseOutput) {
    let cache_path = paths.cache_dir().join("parse-cache.bin");

    // 确保 .novelstudio/cache/ 存在
    let _ = std::fs::create_dir_all(paths.cache_dir());

    // v0.1：只存文件 hash，不存 IR 快照
    let (_, cache) = story_parser::detect_dirty(paths.root(), &story_parser::ParseCache::default());

    let snapshot = CacheSnapshot {
        hashes: cache
            .file_hashes
            .iter()
            .map(|(path, hash)| (path.display().to_string(), *hash))
            .collect(),
    };

    if let Ok(json) = serde_json::to_string(&snapshot) {
        let _ = std::fs::write(&cache_path, json);
    }
}

/// 缓存文件的序列化格式
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct CacheSnapshot {
    hashes: Vec<(String, u64)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutations::{
        create_chapter, create_scene, create_thread, load_chapters_file, save_chapters_file,
    };
    use story_project_format::init::init_project;
    use story_project_format::ChapterOutlineDef;

    /// config/compiler.toml 生效：severity_overrides 降级、rules 关闭规则
    #[test]
    fn compiler_toml_overrides_and_disables_rules() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();

        // 制造 orphan_reference 触发条件：场景 POV 引用不存在的角色
        // （片段锚点引用缺失实体会被解析层拦成硬错误，到不了编译规则）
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

        let write_config = |toml: &str| {
            std::fs::create_dir_all(dir.join("config")).unwrap();
            std::fs::write(dir.join("config/compiler.toml"), toml).unwrap();
        };

        // 默认：orphan_pov_target 为 error
        let result = compile_project(dir).unwrap();
        let diag = result
            .diagnostics
            .iter()
            .find(|d| d.code.as_str() == "orphan_pov_target")
            .expect("默认应报 orphan_pov_target");
        assert_eq!(diag.severity.as_str(), "error");

        // severity_overrides 降级为 warning
        write_config("[severity_overrides]\norphan_reference = \"warning\"\n");
        let result = compile_project(dir).unwrap();
        let diag = result
            .diagnostics
            .iter()
            .find(|d| d.code.as_str() == "orphan_pov_target")
            .expect("降级后仍应报，只是级别变化");
        assert_eq!(diag.severity.as_str(), "warning");

        // rules 关闭规则 → 诊断消失
        write_config("[rules]\norphan_reference = \"off\"\n");
        let result = compile_project(dir).unwrap();
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "orphan_pov_target"),
            "规则关闭后不应再报"
        );
    }

    /// thread_checks 关闭时，编排层的 unused_thread 卷级分级也一并跳过
    #[test]
    fn compiler_toml_off_skips_unused_thread_grading() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);

        // 未埋设的 main 线索：默认会有 unused_thread Hint
        create_thread(&paths, "长线", "", "main", None, None, None).unwrap();
        let result = compile_project(dir).unwrap();
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "unused_thread"),
            "默认应有 unused_thread"
        );

        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::write(
            dir.join("config/compiler.toml"),
            "[rules]\nthread_checks = \"off\"\n",
        )
        .unwrap();
        let result = compile_project(dir).unwrap();
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "unused_thread"),
            "thread_checks 关闭后 unused_thread 分级也应静默"
        );
    }

    fn completed_chapter(
        chapter_id: Option<String>,
        title: &str,
        volume_order: u32,
    ) -> ChapterOutlineDef {
        ChapterOutlineDef {
            chapter_id,
            title: title.into(),
            volume_order,
            summary: None,
            goal: None,
            beats: vec![],
            characters: vec![],
            threads: vec![],
            scenes: vec![],
            hook: None,
            notes: None,
            status: "completed".into(),
        }
    }

    #[test]
    fn unused_thread_graded_by_volume() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);

        // 到期未埋（due 1）、已排期未到期（due 2）、全书长线（无 due）、已埋设
        create_thread(&paths, "到期未埋", "", "main", None, Some(1), None).unwrap();
        create_thread(&paths, "已排期", "", "main", None, Some(2), None).unwrap();
        create_thread(&paths, "全书长线", "", "main", None, None, None).unwrap();
        let ch = create_chapter(&paths, "第一章").unwrap();
        let sc = create_scene(&paths, &ch, "场景", None).unwrap();
        create_thread(&paths, "已埋设", "", "main", Some(&sc), None, None).unwrap();

        // 作者已动笔第二卷 → 第一卷封卷
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters
            .chapters
            .push(completed_chapter(Some(ch), "第一章", 1));
        chapters.chapters.push(ChapterOutlineDef {
            chapter_id: None,
            title: "第二卷首章".into(),
            volume_order: 2,
            summary: None,
            goal: None,
            beats: vec![],
            characters: vec![],
            threads: vec![],
            scenes: vec![],
            hook: None,
            notes: None,
            status: "writing".into(),
        });
        save_chapters_file(&paths, &chapters).unwrap();

        let result = compile_project(dir).unwrap();
        let unused: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "unused_thread")
            .collect();
        assert!(!unused.is_empty(), "应有 unused_thread 诊断");

        let overdue = unused
            .iter()
            .find(|d| d.message.contains("到期未埋"))
            .expect("到期线索应有诊断");
        assert_eq!(overdue.severity.as_str(), "warning");
        assert!(
            overdue.message.contains("本卷该埋未埋"),
            "{}",
            overdue.message
        );

        let longline = unused
            .iter()
            .find(|d| d.message.contains("全书长线"))
            .expect("全书长线线索应有 Hint");
        assert_eq!(longline.severity.as_str(), "hint");

        assert!(
            unused.iter().all(|d| !d.message.contains("已排期")),
            "未到期的排期线索不应报警"
        );
        assert!(
            unused.iter().all(|d| !d.message.contains("已埋设")),
            "已埋设线索不应报警"
        );
    }

    #[test]
    fn writing_volume_not_counted_as_done() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);

        create_thread(&paths, "写作中卷的线索", "", "main", None, Some(1), None).unwrap();
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(ChapterOutlineDef {
            chapter_id: None,
            title: "第一章".into(),
            volume_order: 1,
            summary: None,
            goal: None,
            beats: vec![],
            characters: vec![],
            threads: vec![],
            scenes: vec![],
            hook: None,
            notes: None,
            status: "writing".into(),
        });
        save_chapters_file(&paths, &chapters).unwrap();

        let result = compile_project(dir).unwrap();
        let unused: Vec<_> = result
            .diagnostics
            .iter()
            .filter(|d| d.code.as_str() == "unused_thread")
            .collect();
        // 卷还在写作中（无完稿章）：未到期，完全静默——写作期不制造告警疲劳
        assert!(
            unused.iter().all(|d| !d.message.contains("写作中卷的线索")),
            "写作中的卷不应触发 unused_thread: {:?}",
            unused.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
    }

    #[test]
    fn completed_chapters_in_writing_volume_not_counted_as_done() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);

        // 报告中的误报场景：连载开篇，第一卷已录入章节全部完稿、
        // 后续卷尚未动笔——第一卷仍在写作中，不该报「本卷该埋未埋」
        create_thread(&paths, "连载线索", "", "main", None, Some(1), None).unwrap();
        let mut chapters = load_chapters_file(&paths).unwrap();
        for i in 1..=3 {
            chapters
                .chapters
                .push(completed_chapter(None, &format!("第{i}章"), 1));
        }
        save_chapters_file(&paths, &chapters).unwrap();

        let result = compile_project(dir).unwrap();
        assert!(
            result
                .diagnostics
                .iter()
                .all(|d| !d.message.contains("连载线索")),
            "未封卷不应触发 unused_thread: {:?}",
            result
                .diagnostics
                .iter()
                .map(|d| &d.message)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn planned_only_later_volume_not_counted_as_done() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();
        let dir = tmp.path();
        let paths = ProjectPaths::new(dir);

        // 更大卷里只有规划章：作者可能回到前卷补章，前卷不算封卷
        create_thread(&paths, "排期线索", "", "main", None, Some(1), None).unwrap();
        let mut chapters = load_chapters_file(&paths).unwrap();
        chapters.chapters.push(completed_chapter(None, "第一章", 1));
        chapters.chapters.push(ChapterOutlineDef {
            chapter_id: None,
            title: "第二卷规划章".into(),
            volume_order: 2,
            summary: None,
            goal: None,
            beats: vec![],
            characters: vec![],
            threads: vec![],
            scenes: vec![],
            hook: None,
            notes: None,
            status: "planned".into(),
        });
        save_chapters_file(&paths, &chapters).unwrap();

        let result = compile_project(dir).unwrap();
        assert!(
            result
                .diagnostics
                .iter()
                .all(|d| !d.message.contains("排期线索")),
            "只有规划章的后续卷不应封前卷: {:?}",
            result
                .diagnostics
                .iter()
                .map(|d| &d.message)
                .collect::<Vec<_>>()
        );
    }

    // ========================================================================
    // 时间线冲突检查测试
    // ========================================================================

    /// 构造带时间标注的双场景结构
    fn timeline_fixture(
        dir: &Path,
        s1: &str, // 场景1 的 [scene] 段体（不含表头）
        s2: &str,
    ) {
        let structure = format!(
            r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01", "sc_02"]

[scene.sc_01]
{s1}

[scene.sc_02]
{s2}
"#
        );
        std::fs::write(dir.join("structure.toml"), structure).unwrap();
    }

    fn has_code(result: &CompileResult, code: &str) -> bool {
        result.diagnostics.iter().any(|d| d.code.as_str() == code)
    }

    #[test]
    fn timeline_regression_detected_and_flashback_exempted() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();

        // 场景2 阅读序靠后但时间更早 → Hint
        timeline_fixture(
            tmp.path(),
            "title = \"出发\"\nstory_time = { year = 1024 }",
            "title = \"抵达\"\nstory_time = { year = 1023 }",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(
            has_code(&result, "scene_time_regression"),
            "{:?}",
            result
                .diagnostics
                .iter()
                .map(|d| &d.message)
                .collect::<Vec<_>>()
        );

        // 标记为闪回的场景豁免
        timeline_fixture(
            tmp.path(),
            "title = \"出发\"\nstory_time = { year = 1024 }",
            "title = \"闪回：三年前\"\nstory_time = { year = 1021 }",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(!has_code(&result, "scene_time_regression"));

        // 正常推进不报
        timeline_fixture(
            tmp.path(),
            "title = \"出发\"\nstory_time = { year = 1023 }",
            "title = \"抵达\"\nstory_time = { year = 1024, month = 3 }",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(!has_code(&result, "scene_time_regression"));
    }

    #[test]
    fn timeline_anchor_mismatch_detected() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();

        // 数值 1023 年 vs 标签锚 1025 年 → Warning（anchor/gap 嵌套于 story_time 内）
        timeline_fixture(
            tmp.path(),
            "title = \"开场\"\nstory_time = { year = 1023, anchor = \"1025年春\" }",
            "title = \"终局\"",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(
            has_code(&result, "time_anchor_mismatch"),
            "{:?}",
            result
                .diagnostics
                .iter()
                .map(|d| &d.message)
                .collect::<Vec<_>>()
        );

        // 一致（同年不同表述）不报
        timeline_fixture(
            tmp.path(),
            "title = \"开场\"\nstory_time = { year = 1023, month = 3, anchor = \"1023年\" }",
            "title = \"终局\"",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(!has_code(&result, "time_anchor_mismatch"));
    }

    #[test]
    fn timeline_gap_mismatch_and_config_off() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "t").unwrap();

        // 标注「3天」实际跨两年 → Hint
        timeline_fixture(
            tmp.path(),
            "title = \"启程\"\nstory_time = { year = 1023, month = 1, day = 1 }",
            "title = \"重聚\"\nstory_time = { year = 1025, month = 1, day = 1, gap = \"3天\" }",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(
            has_code(&result, "time_gap_mismatch"),
            "{:?}",
            result
                .diagnostics
                .iter()
                .map(|d| &d.message)
                .collect::<Vec<_>>()
        );

        // 间隔与时间线一致（3 天）不报
        timeline_fixture(
            tmp.path(),
            "title = \"启程\"\nstory_time = { year = 1023, month = 1, day = 1 }",
            "title = \"重聚\"\nstory_time = { year = 1023, month = 1, day = 4, gap = \"3天\" }",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(!has_code(&result, "time_gap_mismatch"));

        // timeline_checks 关闭 → 全部静默
        std::fs::create_dir_all(tmp.path().join("config")).unwrap();
        std::fs::write(
            tmp.path().join("config/compiler.toml"),
            "[rules]\ntimeline_checks = \"off\"\n",
        )
        .unwrap();
        timeline_fixture(
            tmp.path(),
            "title = \"启程\"\nstory_time = { year = 1023, month = 1, day = 1 }",
            "title = \"重聚\"\nstory_time = { year = 1025, month = 1, day = 1, gap = \"3天\" }",
        );
        let result = compile_project(tmp.path()).unwrap();
        assert!(
            !has_code(&result, "time_gap_mismatch"),
            "timeline_checks 关闭后应静默"
        );
    }

    #[test]
    fn gap_parser_variants() {
        assert_eq!(parse_gap_days("3天"), Some(3));
        assert_eq!(parse_gap_days("3日"), Some(3));
        assert_eq!(parse_gap_days("2周"), Some(14));
        assert_eq!(parse_gap_days("5个月"), Some(150));
        assert_eq!(parse_gap_days("1年"), Some(360));
        assert_eq!(parse_gap_days("数月"), None);
        assert_eq!(
            parse_gap_days("三天"),
            None,
            "中文数字暂不支持，按模糊间隔跳过"
        );
    }
}

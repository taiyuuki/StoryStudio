//! 审稿数据模型测试：
//! 1. 真实临时项目 — `review_overview` 条数 / 计数与编译结果一致、章节归属、忽略透传
//! 2. 空项目 — 全零不 panic
//! 3. 手工构造的 `CompileResult` + `SceneIndex` — 无法归属、跨章、重名、排序、
//!    计数不变量、卷 / 规则形状、可忽略性与实体名、key 与确定性
//! 4. 规模 — 500 章 20000 条诊断在预算内完成
//! 5. `rule_display_name` / `rule_advice` 表驱动
//! 6. 稳定键证据摘要 — 同码同定位不同证据的 key 互异、完全重复按序号区分、
//!    已知向量钉死摘要算法、跨编辑稳定、单条忽略不受影响

use std::collections::HashSet;
use std::time::{Duration, Instant};

use story_compiler::{Diagnostic, DiagnosticSource, Diagnostics, Severity, SourceLocation};
use story_ir::{LocationIndex, StableId, StoryIR};
use story_project_format::init::init_project;
use story_studio_lib::compiler_config::{rule_advice, rule_display_name};
use story_studio_lib::{
    build_review_overview, compile_project, issue_key, review_overview, ChapterBrief,
    CompileResult, CompileStats, EntityBrief, ProjectPaths, ReviewChapterState, ReviewCounts,
    ReviewIssue, SceneEntry, SceneIndex, VolumeBrief,
};

// ============================================================================
// 真实临时项目
// ============================================================================

/// 两个章、三个场景：sc_02 时间回退（hint）、sc_03 POV 悬空（error）
fn review_fixture(dir: &std::path::Path) {
    let structure = r#"[book]
id = "b_root"
title = "t"
chapters = ["ch_01", "ch_02"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_01", "sc_02"]

[chapter.ch_02]
title = "第二章"
scenes = ["sc_03"]

[scene.sc_01]
title = "出发"
story_time = { year = 1024 }

[scene.sc_02]
title = "抵达"
story_time = { year = 1023 }

[scene.sc_03]
title = "重逢"
pov = "c_missing"
"#;
    std::fs::write(dir.join("structure.toml"), structure).unwrap();
}

/// 条数与各级计数与 `compile_project` 的诊断面板口径一致；归属到正确章节
#[test]
fn review_overview_matches_compile_and_attributes_chapters() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "t").unwrap();
    review_fixture(tmp.path());

    let compiled = compile_project(tmp.path()).unwrap();
    let overview = review_overview(tmp.path()).unwrap();

    assert_eq!(overview.issues.len(), compiled.diagnostics.len());
    // 全局不变量：一份总览里问题 key 两两不同
    let mut keys: HashSet<&str> = HashSet::with_capacity(overview.issues.len());
    for issue in &overview.issues {
        assert!(keys.insert(issue.key.as_str()), "key 重复：{}", issue.key);
    }
    let mut exp = ReviewCounts::default();
    for d in &compiled.diagnostics.0 {
        match d.severity.as_str() {
            "error" => exp.error += 1,
            "warning" => exp.warning += 1,
            "hint" => exp.hint += 1,
            "info" => exp.info += 1,
            _ => {}
        }
    }
    exp.total = exp.error + exp.warning + exp.hint + exp.info;
    assert_eq!(overview.stats.counts, exp);

    // 时间回退：hint、time_related、可忽略、归属 sc_02 → ch_01
    let regression = overview
        .issues
        .iter()
        .find(|i| i.code == "scene_time_regression")
        .expect("夹具应报 scene_time_regression");
    assert_eq!(regression.severity, "hint");
    assert_eq!(regression.rule.as_deref(), Some("timeline_checks"));
    assert_eq!(regression.rule_key, "timeline_checks");
    assert_eq!(regression.rule_name, "时间线冲突");
    assert!(regression.time_related);
    assert!(regression.ignorable);
    assert_eq!(regression.chapter_ids, vec!["ch_01"]);
    assert_eq!(regression.scenes.len(), 1);
    assert_eq!(regression.scenes[0].id, "sc_02");
    assert_eq!(regression.scenes[0].chapter_no, 1);

    // POV 悬空：error、不可忽略、归属 sc_03 → ch_02
    let orphan = overview
        .issues
        .iter()
        .find(|i| i.code == "orphan_pov_target")
        .expect("夹具应报 orphan_pov_target");
    assert_eq!(orphan.severity, "error");
    assert!(!orphan.ignorable);
    assert!(orphan.ignore_blocker.is_some());
    assert_eq!(orphan.rule_name, "引用完整性");
    assert_eq!(orphan.chapter_ids, vec!["ch_02"]);

    // 章状态与计数
    let ch1 = overview.chapters.iter().find(|c| c.id == "ch_01").unwrap();
    assert_eq!(ch1.chapter_no, 1);
    assert_eq!(ch1.counts.hint, 1);
    assert_eq!(ch1.state, ReviewChapterState::Issues);
    let ch2 = overview.chapters.iter().find(|c| c.id == "ch_02").unwrap();
    assert_eq!(ch2.counts.error, 1);
    assert_eq!(ch2.counts.total, 1);

    // 规则目录：出现过的规则类型都有中文名与非空建议
    let timeline = overview
        .rules
        .iter()
        .find(|r| r.id == "timeline_checks")
        .expect("时间线规则应在规则目录里");
    assert_eq!(timeline.name, "时间线冲突");
    assert!(!timeline.advice.is_empty());
    assert_eq!(timeline.counts.total, 1);

    // 忽略透传：把时间回退单条忽略后，stats.ignored = 1 且问题从清单消失
    let d = compiled
        .diagnostics
        .0
        .iter()
        .find(|d| d.code.as_str() == "scene_time_regression")
        .unwrap();
    let ignore_toml = format!(
        "[[ignored_diagnostics]]\nsource = \"compiler:timeline_checks\"\ncode = \"scene_time_regression\"\nstructure = \"sc_02\"\nevidence = \"{}\"\nseverity = \"hint\"\nreason = \"测试忽略\"\nignoredAt = 1\n",
        d.message
    );
    std::fs::create_dir_all(tmp.path().join("config")).unwrap();
    std::fs::write(tmp.path().join("config/compiler.toml"), ignore_toml).unwrap();

    let after = review_overview(tmp.path()).unwrap();
    assert_eq!(after.stats.ignored, 1, "ignored_count 应透传");
    assert!(!after
        .issues
        .iter()
        .any(|i| i.code == "scene_time_regression"));
    assert_eq!(after.issues.len(), 1, "只剩 POV 悬空一条");
    assert_eq!(
        after
            .chapters
            .iter()
            .find(|c| c.id == "ch_01")
            .unwrap()
            .counts
            .total,
        0
    );
    let ch1_after = after.chapters.iter().find(|c| c.id == "ch_01").unwrap();
    assert_eq!(ch1_after.state, ReviewChapterState::Clean);
}

/// 空项目（刚 init、无章节）：全部计数为 0、chapters 为空、不 panic
#[test]
fn empty_project_is_all_zero() {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "空").unwrap();
    let o = review_overview(tmp.path()).unwrap();
    assert_eq!(o.issues.len(), 0);
    assert_eq!(o.stats.counts, ReviewCounts::default());
    assert_eq!(o.stats.unattributed, 0);
    assert_eq!(o.stats.ignored, 0);
    assert!(o.chapters.is_empty());
    assert_eq!(o.stats.chapter_count, 0);
    assert_eq!(o.stats.scene_count, 0);
    assert!(o.rules.is_empty());
}

// ============================================================================
// 手工构造的 CompileResult + SceneIndex
// ============================================================================

/// 基准索引：两卷 + 未分卷章，重名的章与场景用于去混淆测试
fn base_index() -> SceneIndex {
    let scene =
        |id: &str, chapter: &str, no: usize, sn: usize, ri: usize, title: &str| SceneEntry {
            id: id.into(),
            chapter_id: chapter.into(),
            chapter_no: no,
            scene_no: sn,
            reading_index: ri,
            title: Some(title.into()),
            ..Default::default()
        };
    SceneIndex {
        book_title: "测试书".into(),
        volumes: vec![
            VolumeBrief {
                order: 1,
                name: "第一卷".into(),
            },
            VolumeBrief {
                order: 2,
                name: "第二卷".into(),
            },
        ],
        chapters: vec![
            ChapterBrief {
                id: "ch_a".into(),
                title: "甲章".into(),
                volume_order: 1,
            },
            ChapterBrief {
                id: "ch_b".into(),
                title: "甲章".into(), // 与 ch_a 重名
                volume_order: 1,
            },
            ChapterBrief {
                id: "ch_c".into(),
                title: "丙章".into(),
                volume_order: 2,
            },
            ChapterBrief {
                id: "ch_d".into(),
                title: "丁章".into(),
                volume_order: 0, // 未分卷
            },
        ],
        entities: vec![EntityBrief {
            id: "c_x".into(),
            kind: "character".into(),
            display_name: "小明".into(),
            symbol: None,
        }],
        scenes: vec![
            scene("sc_a1", "ch_a", 1, 1, 0, "开场"),
            scene("sc_a2", "ch_a", 1, 2, 1, "同场"),
            scene("sc_b1", "ch_b", 2, 1, 2, "开场"), // 与 sc_a1 重名
            scene("sc_c1", "ch_c", 3, 1, 3, "转折"),
            scene("sc_d1", "ch_d", 4, 1, 4, "尾声"),
        ],
        warnings: vec!["索引警告一条".into()],
        eras: vec![],
    }
}

fn compiler_diag(rule: &str, sev: Severity, code: &str, structure: Option<&str>) -> Diagnostic {
    let loc = structure
        .map(|s| SourceLocation::structure(StableId::new_unchecked(s)))
        .unwrap_or_default();
    Diagnostic::new(
        DiagnosticSource::Compiler {
            rule_id: rule.into(),
        },
        sev,
        code,
        format!("m:{rule}:{code}:{structure:?}"),
        loc,
    )
}

/// 指定证据消息的诊断：同定位不同证据 / 完全重复 / 已知向量用
fn compiler_msg_diag(
    rule: &str,
    sev: Severity,
    code: &str,
    structure: Option<&str>,
    message: &str,
) -> Diagnostic {
    let loc = structure
        .map(|s| SourceLocation::structure(StableId::new_unchecked(s)))
        .unwrap_or_default();
    Diagnostic::new(
        DiagnosticSource::Compiler {
            rule_id: rule.into(),
        },
        sev,
        code,
        message,
        loc,
    )
}

fn compile_result_of(
    diagnostics: Vec<Diagnostic>,
    diag_scenes: Vec<Vec<String>>,
    ignored: usize,
) -> CompileResult {
    CompileResult {
        ir: StoryIR::new(),
        location_index: LocationIndex::new(),
        diagnostics: Diagnostics(diagnostics),
        warnings: Vec::new(),
        ignored_count: ignored,
        diag_scenes,
        stats: CompileStats::default(),
    }
}

fn ids_of(scenes: &[&str]) -> Vec<String> {
    scenes.iter().map(|s| (*s).to_string()).collect()
}

/// 无法归属（diag_scenes 为空 / 场景不在索引里）：chapter_ids 空、排末尾、计数正确
#[test]
fn unattributed_issues_sort_last_and_count() {
    let index = base_index();
    let diagnostics = vec![
        compiler_diag(
            "orphan_reference",
            Severity::Error,
            "orphan_anchor_target",
            Some("sc_c1"),
        ),
        compiler_diag(
            "ir_invariants",
            Severity::Error,
            "ir.linklist_inconsistent",
            None,
        ),
        compiler_diag(
            "orphan_reference",
            Severity::Warning,
            "orphan_pov_target",
            Some("sc_a1"),
        ),
    ];
    let scenes = vec![ids_of(&["sc_c1"]), vec![], ids_of(&["sc_a1"])];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    assert_eq!(o.stats.unattributed, 1);
    let last = o.issues.last().unwrap();
    assert!(last.chapter_ids.is_empty());
    assert!(last.scenes.is_empty());
    assert_eq!(last.code, "ir.linklist_inconsistent");

    // 可归属的按阅读序：ch_a 在 ch_c 之前
    assert_eq!(o.issues[0].chapter_ids, vec!["ch_a"]);
    assert_eq!(o.issues[1].chapter_ids, vec!["ch_c"]);
    // 全书计数：按条
    assert_eq!(o.stats.counts.error, 2);
    assert_eq!(o.stats.counts.warning, 1);
    assert_eq!(o.stats.counts.total, 3);
    assert_eq!(o.stats.counts.total, o.issues.len());
    // 无法归属的条目不进任何章 / 卷计数
    let chapter_sum: usize = o.chapters.iter().map(|c| c.counts.total).sum();
    assert_eq!(chapter_sum, 2);
    let vol_total: usize = o.volumes.iter().map(|v| v.counts.total).sum();
    assert_eq!(vol_total, 2);
}

/// 场景 ID 不在索引里 = 无法归属
#[test]
fn ghost_scene_id_is_unattributed() {
    let index = base_index();
    let diagnostics = vec![compiler_diag("r", Severity::Warning, "c", Some("sc_a1"))];
    let scenes = vec![ids_of(&["sc_ghost"])];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);
    assert_eq!(o.stats.unattributed, 1);
    let issue = &o.issues[0];
    assert!(issue.chapter_ids.is_empty());
    assert!(issue.scenes.is_empty());
    assert_eq!(
        o.chapters
            .iter()
            .find(|c| c.id == "ch_a")
            .unwrap()
            .counts
            .total,
        0
    );
}

/// 一条诊断涉及多场景多章：计入每一章、同卷只计一次、scenes 保持阅读序
#[test]
fn cross_chapter_issue_counts_each_chapter_once_per_volume() {
    let index = base_index();
    let diagnostics = vec![compiler_diag(
        "assertion_contradiction",
        Severity::Error,
        "assertion.contradiction",
        Some("sc_a1"),
    )];
    // sc_c1 重复出现（畸形输入也不 panic）：章去重后仍只计 ch_c 一次
    let scenes = vec![ids_of(&["sc_a1", "sc_b1", "sc_c1", "sc_c1"])];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    let issue = &o.issues[0];
    assert_eq!(
        issue.chapter_ids,
        vec!["ch_a".to_string(), "ch_b".to_string(), "ch_c".to_string()]
    );
    let scene_ids: Vec<&str> = issue.scenes.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        scene_ids,
        ["sc_a1", "sc_b1", "sc_c1", "sc_c1"],
        "scenes 保持 diag_scenes 给的序"
    );

    let chapter_total = |id: &str| o.chapters.iter().find(|c| c.id == id).unwrap().counts.total;
    assert_eq!(
        (
            chapter_total("ch_a"),
            chapter_total("ch_b"),
            chapter_total("ch_c")
        ),
        (1, 1, 1)
    );
    let vol_total = |order: u32| {
        o.volumes
            .iter()
            .find(|v| v.order == order)
            .unwrap()
            .counts
            .total
    };
    // 同卷两章（ch_a、ch_b 同卷 1）只计一次
    assert_eq!(vol_total(1), 1);
    assert_eq!(vol_total(2), 1);
    // 不变量：各章之和 = 全书 − 无法归属 + 跨章重复数（1 − 0 + 2 = 3）
    let sum: usize = o.chapters.iter().map(|c| c.counts.total).sum();
    assert_eq!(sum, o.issues.len() - o.stats.unattributed + 2);
}

/// 重名章节 / 重名场景按 ID 归属，不混淆
#[test]
fn duplicate_titles_do_not_confuse_attribution() {
    let index = base_index();
    let diagnostics = vec![compiler_diag("r", Severity::Warning, "c", None)];
    let scenes = vec![ids_of(&["sc_b1"])];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);
    let issue = &o.issues[0];
    assert_eq!(issue.chapter_ids, vec!["ch_b"], "同名标题的两章按 ID 归属");
    assert_eq!(issue.scenes[0].chapter_no, 2);
    assert_eq!(issue.scenes[0].chapter_id, "ch_b");
    assert_eq!(
        o.chapters
            .iter()
            .find(|c| c.id == "ch_b")
            .unwrap()
            .counts
            .total,
        1
    );
    assert_eq!(
        o.chapters
            .iter()
            .find(|c| c.id == "ch_a")
            .unwrap()
            .counts
            .total,
        0
    );
}

/// 排序：阅读序（章 → 场景）优先于严重度；同级按 code；同 code 按 key
#[test]
fn issue_ordering_follows_contract() {
    let index = base_index();
    let diagnostics = vec![
        compiler_diag("r", Severity::Warning, "b_code", Some("sc_a1")),
        compiler_diag("r", Severity::Error, "z_code", Some("sc_a1")),
        compiler_diag("r", Severity::Error, "a_code", Some("sc_a1")),
        compiler_diag("r", Severity::Error, "a_code", Some("sc_a2")),
        compiler_diag("r", Severity::Info, "x_code", Some("sc_c1")),
    ];
    let scenes = vec![
        ids_of(&["sc_a1"]),
        ids_of(&["sc_a1"]),
        ids_of(&["sc_a1"]),
        ids_of(&["sc_a2"]),
        ids_of(&["sc_c1"]),
    ];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    // ch_a（first_chapter = 0）组按 场景阅读序 → 严重度 → code；
    // sc_a2（阅读序靠后）虽是 Error 也排在 ch_a 的 warning 之后；
    // ch_c（章序靠后）的 Info 排最后
    let shape: Vec<(&str, &str, &str)> = o
        .issues
        .iter()
        .map(|i| {
            (
                i.structure.as_deref().unwrap_or(""),
                i.severity.as_str(),
                i.code.as_str(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            ("sc_a1", "error", "a_code"),
            ("sc_a1", "error", "z_code"),
            ("sc_a1", "warning", "b_code"),
            ("sc_a2", "error", "a_code"),
            ("sc_c1", "info", "x_code"),
        ]
    );
}

/// 计数不变量（多章多级别混合）
#[test]
fn counting_invariants_hold() {
    let index = base_index();
    let diagnostics = vec![
        compiler_diag("r1", Severity::Error, "e1", Some("sc_a1")),
        compiler_diag("r1", Severity::Error, "e2", Some("sc_b1")),
        compiler_diag("r2", Severity::Warning, "w1", Some("sc_c1")),
        compiler_diag("r2", Severity::Hint, "h1", Some("sc_d1")),
        compiler_diag("r3", Severity::Info, "i1", Some("sc_a2")),
        compiler_diag("r3", Severity::Error, "e3", None), // 无法归属
    ];
    let scenes = vec![
        ids_of(&["sc_a1"]),
        ids_of(&["sc_b1"]),
        ids_of(&["sc_c1"]),
        ids_of(&["sc_d1"]),
        ids_of(&["sc_a2"]),
        vec![],
    ];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    // stats.counts.total = issues.len()
    assert_eq!(o.stats.counts.total, o.issues.len());
    assert_eq!(o.stats.counts.total, 6);
    assert_eq!(
        (
            o.stats.counts.error,
            o.stats.counts.warning,
            o.stats.counts.hint,
            o.stats.counts.info
        ),
        (3, 1, 1, 1)
    );
    // 各规则计数之和 = issues.len()
    let rule_sum: usize = o.rules.iter().map(|r| r.counts.total).sum();
    assert_eq!(rule_sum, o.issues.len());
    // 各章 / 各卷 counts.total = 四级之和
    for chapter in &o.chapters {
        assert_eq!(
            chapter.counts.total,
            chapter.counts.error
                + chapter.counts.warning
                + chapter.counts.hint
                + chapter.counts.info
        );
    }
    for volume in &o.volumes {
        assert_eq!(
            volume.counts.total,
            volume.counts.error + volume.counts.warning + volume.counts.hint + volume.counts.info
        );
    }
    // 各章计数之和 = 全书 − 无法归属（无跨章问题）
    let sum: usize = o.chapters.iter().map(|c| c.counts.total).sum();
    assert_eq!(sum, o.issues.len() - o.stats.unattributed);
}

/// volumes 形状：升序、含未分卷且排最后；rules 升序且 name / advice 非空；
/// parser 与 validator:<name> 的 rule_key；stats 的透传字段
#[test]
fn volumes_and_rules_shapes() {
    let index = base_index();
    let diagnostics = vec![
        compiler_diag("b_rule", Severity::Warning, "c_b", Some("sc_d1")),
        compiler_diag("a_rule", Severity::Hint, "c_a", Some("sc_a1")),
        Diagnostic::new(
            DiagnosticSource::Parser,
            Severity::Error,
            "parse_error",
            "坏 frontmatter",
            SourceLocation::structure(StableId::new_unchecked("sc_c1")),
        ),
        Diagnostic::new(
            DiagnosticSource::SemanticValidator {
                name: "weather".into(),
            },
            Severity::Hint,
            "v_code",
            "天气矛盾",
            SourceLocation::structure(StableId::new_unchecked("sc_b1")),
        ),
    ];
    let scenes = vec![
        ids_of(&["sc_d1"]),
        ids_of(&["sc_a1"]),
        ids_of(&["sc_c1"]),
        ids_of(&["sc_b1"]),
    ];
    let mut result = compile_result_of(diagnostics, scenes, 0);
    result.stats.fragment_count = 42;
    let o = build_review_overview(&result, &index);

    // 卷：1 → 2 → 0（未分卷）排最后
    let vol_shape: Vec<(u32, &str, usize)> = o
        .volumes
        .iter()
        .map(|v| (v.order, v.name.as_str(), v.chapter_count))
        .collect();
    assert_eq!(
        vol_shape,
        vec![(1, "第一卷", 2), (2, "第二卷", 1), (0, "未分卷", 1),]
    );
    let unfiled = o.volumes.last().unwrap();
    assert_eq!(unfiled.counts.warning, 1);

    // 规则：rule_key 升序；name / advice 非空；parser / validator 键与展示名
    let keys: Vec<&str> = o.rules.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(keys, ["a_rule", "b_rule", "parser", "validator:weather"]);
    assert!(o
        .rules
        .iter()
        .all(|r| !r.name.is_empty() && !r.advice.is_empty()));
    let parser = o.rules.iter().find(|r| r.id == "parser").unwrap();
    assert_eq!(parser.name, "解析器");
    let validator = o
        .rules
        .iter()
        .find(|r| r.id == "validator:weather")
        .unwrap();
    assert_eq!(validator.name, "weather");
    // 未知编译器 ID：展示名回退 ID 本身，建议回退通用句
    let unknown = o.rules.iter().find(|r| r.id == "a_rule").unwrap();
    assert_eq!(unknown.name, "a_rule");

    // stats 透传
    assert_eq!(o.stats.fragment_count, 42);
    assert_eq!(o.stats.chapter_count, 4);
    assert_eq!(o.stats.scene_count, 5);
    assert_eq!(o.warnings, vec!["索引警告一条".to_string()]);
    assert_eq!(o.book_title, "测试书");
    // 没问题的章 state = Clean
    assert!(o
        .chapters
        .iter()
        .all(|c| c.state == ReviewChapterState::Issues));
}

/// 可忽略性：Error 永不可忽略（blocker 非空）；有目标的 Warning 可忽略；
/// 无具体目标不可忽略；entity_name 能查到 / 查不到
#[test]
fn ignorable_and_entity_name() {
    let index = base_index();
    let diagnostics = vec![
        compiler_diag("r", Severity::Error, "e_code", Some("sc_a1")),
        Diagnostic::new(
            DiagnosticSource::Compiler {
                rule_id: "r".into(),
            },
            Severity::Warning,
            "ent_code",
            "m",
            SourceLocation {
                entity: Some(StableId::new_unchecked("c_x")),
                ..Default::default()
            },
        ),
        Diagnostic::new(
            DiagnosticSource::Compiler {
                rule_id: "r".into(),
            },
            Severity::Warning,
            "ghost_code",
            "m",
            SourceLocation {
                entity: Some(StableId::new_unchecked("c_ghost")),
                ..Default::default()
            },
        ),
        Diagnostic::new(
            DiagnosticSource::Parser,
            Severity::Warning,
            "p_code",
            "m",
            SourceLocation::none(),
        ),
    ];
    let scenes = vec![ids_of(&["sc_a1"]), vec![], vec![], vec![]];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    let error_issue = &o.issues[0];
    assert!(!error_issue.ignorable);
    assert_eq!(
        error_issue.ignore_blocker.as_deref(),
        Some("Error 级诊断不可忽略")
    );

    let named = &o.issues[1];
    assert!(named.ignorable);
    assert_eq!(named.ignore_blocker, None);
    assert_eq!(named.entity_name.as_deref(), Some("小明"));

    let ghost = &o.issues[2];
    assert_eq!(
        ghost.entity_name, None,
        "实体不在索引里时 entity_name = None"
    );
    assert!(ghost.ignorable);

    let floating = &o.issues[3];
    assert!(!floating.ignorable, "无具体目标的诊断不可忽略");
    assert!(floating
        .ignore_blocker
        .as_deref()
        .unwrap()
        .contains("具体目标"));
}

/// key 稳定、目标不同则不同；同输入两次构建结果相等（确定性）
#[test]
fn keys_are_stable_and_build_is_deterministic() {
    let index = base_index();
    let diagnostics = vec![
        compiler_diag("r", Severity::Warning, "c", Some("sc_a1")),
        compiler_diag("r", Severity::Warning, "c", Some("sc_a2")),
    ];
    let scenes = vec![ids_of(&["sc_a1"]), ids_of(&["sc_a2"])];
    let result = compile_result_of(diagnostics, scenes, 0);

    let o = build_review_overview(&result, &index);
    let k1 = &o.issues[0].key;
    let k2 = &o.issues[1].key;
    assert_ne!(k1, k2, "目标不同 key 必不同");
    assert_eq!(
        k1,
        &issue_key(
            "compiler:r",
            "c",
            None,
            None,
            Some("sc_a1"),
            None,
            "m:r:c:Some(\"sc_a1\")",
            0
        ),
        "key 与 issue_key 的格式一致"
    );

    let again = build_review_overview(&result, &index);
    assert_eq!(o, again, "同输入两次构建结果相等");
}

// ============================================================================
// 规模：500 章、20000 条诊断
// ============================================================================

/// 大书也能在预算内构建完成（HashMap 索引避免 O(n²)）
#[test]
fn large_project_builds_within_budget() {
    let mut index = SceneIndex {
        book_title: "大书".into(),
        ..Default::default()
    };
    for ch in 0..500usize {
        let chapter_id = format!("ch_{ch:04}");
        index.chapters.push(ChapterBrief {
            id: chapter_id.clone(),
            title: format!("第{}章", ch + 1),
            volume_order: (ch / 100) as u32 + 1,
        });
        for s in 0..2usize {
            index.scenes.push(SceneEntry {
                id: format!("{chapter_id}_s{s}"),
                chapter_id: chapter_id.clone(),
                chapter_no: ch + 1,
                scene_no: s + 1,
                reading_index: index.scenes.len(),
                ..Default::default()
            });
        }
    }
    index.volumes = (1..=5)
        .map(|order| VolumeBrief {
            order,
            name: format!("第{order}卷"),
        })
        .collect();

    let rules = [
        "orphan_reference",
        "assertion_contradiction",
        "timeline_checks",
    ];
    let severities = [
        Severity::Error,
        Severity::Warning,
        Severity::Hint,
        Severity::Info,
    ];
    let mut diagnostics = Vec::with_capacity(20_000);
    let mut diag_scenes = Vec::with_capacity(20_000);
    for i in 0..20_000usize {
        let scene = &index.scenes[i % index.scenes.len()];
        diagnostics.push(compiler_diag(
            rules[i % rules.len()],
            severities[i % severities.len()],
            &format!("code_{}", i % 7),
            Some(&scene.id),
        ));
        diag_scenes.push(vec![scene.id.clone()]);
    }
    let result = compile_result_of(diagnostics, diag_scenes, 0);

    let start = Instant::now();
    let o = build_review_overview(&result, &index);
    let elapsed = start.elapsed();
    println!(
        "build_review_overview：{} 章、{} 条诊断，耗时 {elapsed:?}",
        index.chapters.len(),
        o.issues.len()
    );
    assert_eq!(o.issues.len(), 20_000);
    assert_eq!(o.stats.counts.total, 20_000);
    assert_eq!(o.stats.unattributed, 0);
    // 全局不变量在大输入下同样成立：两万条 key 两两不同
    let mut keys: HashSet<&str> = HashSet::with_capacity(o.issues.len());
    for issue in &o.issues {
        assert!(keys.insert(issue.key.as_str()), "key 重复：{}", issue.key);
    }
    // 四条不变量在大输入下同样成立
    assert_eq!(o.stats.counts.total, o.issues.len());
    let rule_sum: usize = o.rules.iter().map(|r| r.counts.total).sum();
    assert_eq!(rule_sum, o.issues.len());
    let chapter_sum: usize = o.chapters.iter().map(|c| c.counts.total).sum();
    assert_eq!(chapter_sum, o.issues.len() - o.stats.unattributed);
    assert!(
        elapsed < Duration::from_secs(5),
        "构建耗时超出预算：{elapsed:?}"
    );
}

// ============================================================================
// rule_display_name / rule_advice 表驱动
// ============================================================================

/// 全部已知规则 ID 有中文名与非空建议；parser / validator 各有对应建议；
/// 未知 ID 回退（显示名 = ID、建议 = 通用句）
#[test]
fn rule_display_name_and_advice_cover_known_rules() {
    const KNOWN: &[(&str, &str)] = &[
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
        ("timeline_checks", "时间线冲突"),
    ];
    let generic = "在诊断面板的规则说明里查看该检查的含义";
    for (id, name) in KNOWN {
        assert_eq!(&rule_display_name(id), name, "规则 {id} 的中文名");
        let advice = rule_advice(id);
        assert!(!advice.is_empty(), "规则 {id} 的建议非空");
        assert_ne!(advice, generic, "规则 {id} 不应落到通用建议");
    }

    // 解析器与语义校验器：按来源给对应建议
    assert!(
        rule_advice("parser").contains("解析"),
        "{}",
        rule_advice("parser")
    );
    assert!(
        rule_advice("validator:weather").contains("校验"),
        "{}",
        rule_advice("validator:weather")
    );
    // "validator:" 空名同样有建议（review 模型把空名展示为「语义校验」）
    assert!(!rule_advice("validator:").is_empty());

    // 未知 ID 回退
    assert_eq!(
        rule_display_name("definitely_not_a_rule"),
        "definitely_not_a_rule"
    );
    assert_eq!(rule_advice("definitely_not_a_rule"), generic);
}

// ============================================================================
// 稳定键证据摘要：同码同定位不同证据互异、完全重复按序号区分（返修 review-fix/key）
// ============================================================================

/// 两条未埋设 main 线索：同码 unused_thread、定位全空（`SourceLocation::none()`）、
/// 只有消息（线索标题）不同 —— 稳定键冲突的真实复现场景
fn two_threads_fixture(dir: &std::path::Path) {
    init_project(dir, "t").unwrap();
    let paths = ProjectPaths::new(dir);
    story_studio_lib::mutations::create_thread(&paths, "神秘信", "", "main", None, None, None)
        .unwrap();
    story_studio_lib::mutations::create_thread(&paths, "古盒", "", "main", None, None, None)
        .unwrap();
}

/// 已知向量：固定 message 的完整 key 字面量（含 32 位摘要）。摘要 = 对 message
/// 的 UTF-8 字节做两个种子的 FNV-1a 64（种子 `0xcbf29ce484222325` 与
/// `0x9e3779b97f4a7c15`，与 `diagnostic_ignore::entry_id` 同一算法），
/// 格式 `{:016x}{:016x}`
const MSG_LETTER: &str = "线索 '神秘信' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）";
const MSG_BOX: &str = "线索 '古盒' 仍为 Planned（全书长线暂缓；设 due_volume 可获得卷级提醒）";
const KEY_LETTER: &str =
    "compiler:thread_checks|unused_thread|||||84892346625f7b414b6693b6cd2f74f1";
const KEY_BOX: &str = "compiler:thread_checks|unused_thread|||||b346995d0687e347d263689a754eb7f7";
const KEY_DUP: &str = "compiler:thread_checks|unused_thread|||||4a0c97bb1d02fbb7e6ee77cda76d47c7";

/// 两条未埋设线索的 key 必须不同，且逐条钉在已知向量上；同一项目两次构建
/// 结果完全一致（确定性）
#[test]
fn unused_thread_keys_are_distinct_and_pinned_by_literals() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    two_threads_fixture(dir);

    let o1 = review_overview(dir).unwrap();
    let o2 = review_overview(dir).unwrap();
    assert_eq!(o1, o2, "同一项目两次构建结果完全一致（确定性）");

    let unused: Vec<&ReviewIssue> = o1
        .issues
        .iter()
        .filter(|i| i.code == "unused_thread")
        .collect();
    assert_eq!(unused.len(), 2, "夹具应报出两条未埋设 main 线索");
    assert_ne!(
        unused[0].key, unused[1].key,
        "两条未埋设线索的 key 必须不同"
    );

    // 清单同前缀组按消息文本排序：古(U+53E4) < 神(U+795E)，古盒在前。两条
    // 的消息不同 → 摘要不同 → 基键就互异，都是第 1 次出现，不带重复序号
    // （序号只给前缀与摘要全同的完全重复诊断，见 fully_duplicate 用例）
    assert_eq!(unused[0].key, KEY_BOX);
    assert_eq!(unused[1].key, KEY_LETTER);

    // 可重复计算：每条 key 等于用同一组参数重算 issue_key 的结果
    let recompute = |issue: &ReviewIssue, occurrence: usize| {
        issue_key(
            &issue.source,
            &issue.code,
            issue.entity.as_deref(),
            issue.fragment.as_deref(),
            issue.structure.as_deref(),
            issue.assertion.as_deref(),
            &issue.message,
            occurrence,
        )
    };
    let letter = unused
        .iter()
        .find(|i| i.message.contains("神秘信"))
        .expect("神秘信应在清单里");
    assert_eq!(letter.key, recompute(letter, 0));
    let boxed = unused
        .iter()
        .find(|i| i.message.contains("古盒"))
        .expect("古盒应在清单里");
    assert_eq!(boxed.key, recompute(boxed, 0));
}

/// 已知向量钉死摘要算法：手工构造单条无定位诊断，完整 key 字面量断言
#[test]
fn issue_key_pins_evidence_digest_vector() {
    let index = base_index();
    let diagnostics = vec![compiler_msg_diag(
        "thread_checks",
        Severity::Hint,
        "unused_thread",
        None,
        MSG_LETTER,
    )];
    let o = build_review_overview(&compile_result_of(diagnostics, vec![vec![]], 0), &index);
    assert_eq!(o.issues.len(), 1);
    assert_eq!(o.issues[0].key, KEY_LETTER);

    // 直接调 issue_key 与模型产物一致；occurrence n ≥ 1 → 追加 #(n+1)
    assert_eq!(
        issue_key(
            "compiler:thread_checks",
            "unused_thread",
            None,
            None,
            None,
            None,
            MSG_LETTER,
            0
        ),
        KEY_LETTER
    );
    assert_eq!(
        issue_key(
            "compiler:thread_checks",
            "unused_thread",
            None,
            None,
            None,
            None,
            MSG_LETTER,
            2
        ),
        format!("{KEY_LETTER}#3")
    );
}

/// 同规则同定位不同证据：key 不同（摘要不同），且都不带重复序号
#[test]
fn same_prefix_different_evidence_gets_distinct_keys() {
    let index = base_index();
    let diagnostics = vec![
        compiler_msg_diag(
            "thread_checks",
            Severity::Hint,
            "unused_thread",
            None,
            MSG_LETTER,
        ),
        compiler_msg_diag(
            "thread_checks",
            Severity::Hint,
            "unused_thread",
            None,
            MSG_BOX,
        ),
    ];
    let scenes = vec![vec![], vec![]];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    let keys: Vec<&str> = o.issues.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(keys, vec![KEY_BOX, KEY_LETTER], "互异且都不带序号后缀");
}

/// 完全重复的诊断（来源、code、定位、消息全同）：按产出序编号 —— 第 1 条不带
/// 后缀，第 2 条 `#2`，第 3 条 `#3`；组内清单按完整 key 排序即 1、2、3 依次
#[test]
fn fully_duplicate_diagnostics_get_occurrence_suffixes() {
    let index = base_index();
    let diagnostics = (0..3)
        .map(|_| {
            compiler_msg_diag(
                "thread_checks",
                Severity::Hint,
                "unused_thread",
                None,
                "同一条重复消息",
            )
        })
        .collect::<Vec<_>>();
    let scenes = vec![vec![], vec![], vec![]];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    let keys: Vec<&str> = o.issues.iter().map(|i| i.key.as_str()).collect();
    let k2 = format!("{KEY_DUP}#2");
    let k3 = format!("{KEY_DUP}#3");
    assert_eq!(keys, vec![KEY_DUP, k2.as_str(), k3.as_str()]);
}

/// severity 不参与判重：同消息不同级别的两条也算完全重复，第 2 条带 `#2`
/// （severity 只参与清单排序：Warning 排在 Hint 前）
#[test]
fn severity_is_not_part_of_key_identity() {
    let index = base_index();
    let diagnostics = vec![
        compiler_msg_diag(
            "thread_checks",
            Severity::Hint,
            "unused_thread",
            None,
            "同一条重复消息",
        ),
        compiler_msg_diag(
            "thread_checks",
            Severity::Warning,
            "unused_thread",
            None,
            "同一条重复消息",
        ),
    ];
    let scenes = vec![vec![], vec![]];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    assert_eq!(o.issues[0].key, format!("{KEY_DUP}#2"));
    assert_eq!(o.issues[1].key, KEY_DUP);
}

/// 选择恢复：改掉其中一条线索的标题再构建，未被改动那条的 key 不变
/// （key 只由问题自身的稳定字段 + 自身证据消息派生，与别的线索无关）
#[test]
fn unchanged_thread_keeps_key_across_project_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    two_threads_fixture(dir);

    let before = review_overview(dir).unwrap();
    let key_of = |needle: &str, o: &story_studio_lib::ReviewOverview| {
        o.issues
            .iter()
            .find(|i| i.message.contains(needle))
            .unwrap_or_else(|| panic!("{needle} 应在清单里"))
            .key
            .clone()
    };
    let k_letter = key_of("神秘信", &before);
    assert_ne!(k_letter, key_of("古盒", &before), "改动前两条 key 互异");

    // 改另一条（古盒）的标题：只影响它自己的证据消息
    let paths = ProjectPaths::new(dir);
    story_studio_lib::mutations::update_thread(
        &paths,
        "t_002",
        Some("青铜古盒"),
        None,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();

    let after = review_overview(dir).unwrap();
    assert_eq!(
        key_of("神秘信", &after),
        k_letter,
        "未被改动线索的 key 保持不变"
    );
    assert_eq!(k_letter, KEY_LETTER, "且与已知向量一致");
}

/// 「稳定键改版不影响忽略机制」护栏（主管裁决：钉现状语义，不是待修缺陷）：
/// 无定位诊断（如分级后的 unused_thread）不可被任何手写条目吞掉 —— 条目必须
/// 带具体目标且与诊断逐项相等，诊断定位全空时 Some(目标) ≠ None 永不匹配
/// （与 ignored_diagnostics_config.rs 的 F15「无目标不生效」同口径）。这里按
/// 派单原样写条目（entity + evidence），断言两条都还在清单里、ignored = 0
#[test]
fn handwritten_ignore_never_swallows_targetless_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    two_threads_fixture(dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(
        dir.join("config/compiler.toml"),
        format!(
            "[[ignored_diagnostics]]\nsource = \"compiler:thread_checks\"\ncode = \"unused_thread\"\nentity = \"t_001\"\nevidence = \"{MSG_LETTER}\"\nseverity = \"hint\"\nreason = \"长线暂缓\"\nignoredAt = 1\n"
        ),
    )
    .unwrap();

    let o = review_overview(dir).unwrap();
    let unused: Vec<&ReviewIssue> = o
        .issues
        .iter()
        .filter(|i| i.code == "unused_thread")
        .collect();
    assert_eq!(
        unused.len(),
        2,
        "无定位诊断不可被手写条目吞掉，两条都应在清单里"
    );
    assert_eq!(o.stats.ignored, 0, "ignored_count 应为 0");
    assert_ne!(unused[0].key, unused[1].key, "两条的 key 仍互异");
}

/// 单条忽略的消息精确性（主管裁决的 B 条；不经真实管线，直调
/// `apply_ignores`）：带 entity 定位、同来源同 code 同目标、只有 message 不同
/// 的两条诊断，只有 evidence 完全吻合的条目生效；evidence 差一个字的条目
/// 一条都不吞
#[test]
fn apply_ignores_matches_evidence_exactly() {
    use story_studio_lib::diagnostic_ignore::apply_ignores;

    let diag = |message: &str| {
        Diagnostic::new(
            DiagnosticSource::Compiler {
                rule_id: "thread_checks".into(),
            },
            Severity::Hint,
            "unused_thread",
            message,
            SourceLocation::entity(StableId::new_unchecked("t_001")),
        )
    };
    let entry = |evidence: &str| story_project_format::IgnoredDiagnostic {
        source: "compiler:thread_checks".into(),
        code: "unused_thread".into(),
        entity: Some("t_001".into()),
        fragment: None,
        structure: None,
        assertion: None,
        evidence: evidence.into(),
        severity: "hint".into(),
        reason: "长线暂缓".into(),
        ignored_at: 1,
    };

    // 只吞消息完全吻合的那条，另一条保留
    let mut diagnostics = Diagnostics(vec![diag(MSG_LETTER), diag(MSG_BOX)]);
    let swallowed = apply_ignores(&mut diagnostics, &[entry(MSG_LETTER)]);
    assert_eq!(swallowed, 1);
    assert_eq!(diagnostics.0.len(), 1);
    assert_eq!(diagnostics.0[0].message, MSG_BOX);

    // evidence 差一个字（多一个字符）：一条都不吞
    let mut diagnostics = Diagnostics(vec![diag(MSG_LETTER), diag(MSG_BOX)]);
    let near_miss = MSG_LETTER.replace("神秘信", "神秘信！");
    let swallowed = apply_ignores(&mut diagnostics, &[entry(&near_miss)]);
    assert_eq!(swallowed, 0, "evidence 不吻合的条目不得吞任何诊断");
    assert_eq!(diagnostics.0.len(), 2);
}

/// 「完全重复」= 六段前缀 + 证据摘要全同（集成补充用例）：同一条消息挂在
/// 不同定位上（如同一条规则对不同场景报出同样的文字）不是重复 —— 两条都不带
/// 重复序号且 key 互异；重复序号只给前缀与摘要全同的诊断
#[test]
fn same_message_on_different_targets_is_not_duplicate() {
    let index = base_index();
    let diagnostics = vec![
        compiler_msg_diag(
            "thread_checks",
            Severity::Hint,
            "unused_thread",
            Some("sc_a1"),
            MSG_LETTER,
        ),
        compiler_msg_diag(
            "thread_checks",
            Severity::Hint,
            "unused_thread",
            Some("sc_b1"),
            MSG_LETTER,
        ),
        compiler_msg_diag(
            "thread_checks",
            Severity::Hint,
            "unused_thread",
            None,
            MSG_LETTER,
        ),
    ];
    let scenes = vec![ids_of(&["sc_a1"]), ids_of(&["sc_b1"]), vec![]];
    let o = build_review_overview(&compile_result_of(diagnostics, scenes, 0), &index);

    let keys: Vec<&str> = o.issues.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(keys.len(), 3);
    for k in &keys {
        assert!(
            !k.contains('#'),
            "不同定位的相同消息不是重复，不得编号：{k}"
        );
    }
    let digest = issue_key(
        "compiler:thread_checks",
        "unused_thread",
        None,
        None,
        Some("sc_a1"),
        None,
        MSG_LETTER,
        0,
    );
    assert!(
        keys.contains(&digest.as_str()),
        "带定位那条的 key 可由 issue_key 重算：{keys:?}"
    );
    let mut distinct: Vec<&str> = keys.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), 3, "三条 key 互异：{keys:?}");
}

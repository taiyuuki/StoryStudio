//! 查找替换 DTO 的序列化契约：桌面前端 `backend.ts` 的 DTO 与这里的 JSON 键
//! 逐一对应。带标签的枚举上 `rename_all` 只改变体名、不改变体字段名——字段
//! 必须显式 `rename_all_fields`，否则回执里是 `changed_fragment_ids`，前端读
//! `changedFragmentIds` 得到 undefined（集成验收时真实命令回传抓到过）。

use story_studio_lib::replace_batch::{
    ActionTargets, BatchDetail, BatchFragment, BatchKind, BatchState, ExecuteOutcome,
    FragmentBatchStatus, FragmentConflict, RecoverAction, RecoverOutcome, Selection, UndoOutcome,
};
use story_studio_lib::replace_engine::{
    MatchOptions, ReplacePlan, ReplaceScope, UnreadableFragment, CONTEXT_CHARS,
};
use story_studio_lib::BatchSummary;

fn summary(state: BatchState) -> BatchSummary {
    BatchSummary {
        id: "b-1-1".into(),
        kind: BatchKind::Replace,
        created_ms: 1,
        finished_ms: Some(2),
        state,
        options: MatchOptions {
            query: "甲".into(),
            replacement: "乙".into(),
            case_sensitive: false,
            regex: false,
        },
        scope: ReplaceScope::All,
        total_matches: 3,
        total_fragments: 2,
        written_fragments: 2,
        chapters: 1,
        message: None,
        undone_by: None,
        undoes: None,
        preserved_copies: Vec::new(),
        record_saved: true,
    }
}

fn keys(v: &serde_json::Value) -> Vec<String> {
    let mut ks: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
    ks.sort();
    ks
}

fn conflict() -> FragmentConflict {
    FragmentConflict {
        fragment_id: "f_0001".into(),
        scene_id: "sc_01".into(),
        chapter_title: "第一章".into(),
        reason: "已继续编辑，与替换结果不一致".into(),
    }
}

/// 执行结果三种状态的 JSON 形状
#[test]
fn execute_outcome_json_shape() {
    let applied = serde_json::to_value(ExecuteOutcome::Applied {
        batch: summary(BatchState::Applied),
        changed_fragment_ids: vec!["f_0001".into()],
    })
    .unwrap();
    assert_eq!(applied["status"], "applied");
    assert_eq!(applied["changedFragmentIds"], serde_json::json!(["f_0001"]));
    assert_eq!(keys(&applied), ["batch", "changedFragmentIds", "status"]);

    let stale = serde_json::to_value(ExecuteOutcome::Stale {
        changed_fragment_ids: vec!["f_0002".into()],
    })
    .unwrap();
    assert_eq!(
        stale,
        serde_json::json!({ "status": "stale", "changedFragmentIds": ["f_0002"] })
    );

    let failed = serde_json::to_value(ExecuteOutcome::Failed {
        batch: Some(summary(BatchState::RolledBack)),
        message: "写入失败，已自动回滚".into(),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["message"], "写入失败，已自动回滚");
    assert_eq!(failed["batch"]["state"], "rolledBack");
    assert_eq!(
        keys(&failed),
        ["batch", "changedFragmentIds", "message", "status"]
    );
    assert_eq!(failed["changedFragmentIds"], serde_json::json!([]));

    let failed_partial = serde_json::to_value(ExecuteOutcome::Failed {
        batch: Some(summary(BatchState::FailedPartial)),
        message: "需人工恢复".into(),
        changed_fragment_ids: vec!["f_0001".into(), "f_0002".into()],
    })
    .unwrap();
    assert_eq!(
        failed_partial["changedFragmentIds"],
        serde_json::json!(["f_0001", "f_0002"])
    );

    let failed_none = serde_json::to_value(ExecuteOutcome::Failed {
        batch: None,
        message: "未改动任何片段".into(),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert!(failed_none["batch"].is_null());
    assert_eq!(failed_none["changedFragmentIds"], serde_json::json!([]));
}

/// 撤销 / 恢复结果的 JSON 形状（含冲突片段的键）
#[test]
fn undo_and_recover_outcome_json_shape() {
    let undone = serde_json::to_value(UndoOutcome::Undone {
        batch: summary(BatchState::Applied),
        undo_batch_id: "b-2-2".into(),
        changed_fragment_ids: vec!["f_0001".into()],
    })
    .unwrap();
    assert_eq!(undone["status"], "undone");
    assert_eq!(undone["undoBatchId"], "b-2-2");
    assert_eq!(
        keys(&undone),
        ["batch", "changedFragmentIds", "status", "undoBatchId"]
    );

    let undo_conflict = serde_json::to_value(UndoOutcome::Conflict {
        conflicts: vec![conflict()],
        message: "1 个片段的当前内容与该批次替换结果不一致".into(),
        changed_fragment_ids: vec!["f_0002".into()],
    })
    .unwrap();
    assert_eq!(undo_conflict["status"], "conflict");
    assert_eq!(
        keys(&undo_conflict),
        ["changedFragmentIds", "conflicts", "message", "status"]
    );
    assert_eq!(
        undo_conflict["changedFragmentIds"],
        serde_json::json!(["f_0002"])
    );
    assert_eq!(
        keys(&undo_conflict["conflicts"][0]),
        ["chapterTitle", "fragmentId", "reason", "sceneId"]
    );

    // 失败 / 冲突回执一律带 changedFragmentIds（本次调用实际造成的净改动）
    let undo_failed = serde_json::to_value(UndoOutcome::Failed {
        batch: Some(summary(BatchState::Applying)),
        message: "撤销写入中断".into(),
        changed_fragment_ids: vec!["f_0003".into()],
    })
    .unwrap();
    assert_eq!(undo_failed["status"], "failed");
    assert_eq!(
        undo_failed["changedFragmentIds"],
        serde_json::json!(["f_0003"])
    );

    let recover_conflict = serde_json::to_value(RecoverOutcome::Conflict {
        conflicts: vec![conflict()],
        message: "已回退 1 个片段后停止".into(),
        changed_fragment_ids: vec!["f_0001".into()],
    })
    .unwrap();
    assert_eq!(recover_conflict["status"], "conflict");
    assert_eq!(
        keys(&recover_conflict),
        ["changedFragmentIds", "conflicts", "message", "status"]
    );
    assert_eq!(
        recover_conflict["changedFragmentIds"],
        serde_json::json!(["f_0001"])
    );

    let recover_failed = serde_json::to_value(RecoverOutcome::Failed {
        batch: Some(summary(BatchState::Applying)),
        message: "恢复中止".into(),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(recover_failed["changedFragmentIds"], serde_json::json!([]));

    let recovered = serde_json::to_value(RecoverOutcome::Recovered {
        batch: summary(BatchState::Applied),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(recovered["status"], "recovered");
    assert!(recovered["changedFragmentIds"].is_array());
}

/// 批次详情的键与前端 BatchDetailDto 对应：`actionTargets` 是权威操作目标
/// （undo / complete / rollback 三个列表，camelCase 键）
#[test]
fn batch_detail_json_shape_pins_action_targets() {
    let detail = BatchDetail {
        summary: summary(BatchState::Applying),
        fragments: vec![],
        action_targets: ActionTargets {
            undo: vec![],
            complete: vec!["f_0001".into(), "f_0003".into()],
            rollback: vec!["f_0002".into()],
        },
    };
    let v = serde_json::to_value(&detail).unwrap();
    assert_eq!(keys(&v), ["actionTargets", "fragments", "summary"]);
    assert_eq!(keys(&v["actionTargets"]), ["complete", "rollback", "undo"]);
    assert_eq!(
        v["actionTargets"],
        serde_json::json!({
            "undo": [],
            "complete": ["f_0001", "f_0003"],
            "rollback": ["f_0002"],
        })
    );
    // 命令层回传给前端的形态能原样反序列化
    let back: BatchDetail = serde_json::from_value(v).unwrap();
    assert_eq!(back, detail);
}

/// 撤销 / 恢复动作与批次状态、片段状态的字符串形态
#[test]
fn enum_string_forms() {
    assert_eq!(
        serde_json::to_value(RecoverAction::Complete).unwrap(),
        "complete"
    );
    assert_eq!(
        serde_json::to_value(RecoverAction::Rollback).unwrap(),
        "rollback"
    );
    assert_eq!(
        serde_json::to_value(BatchState::Applying).unwrap(),
        "applying"
    );
    assert_eq!(
        serde_json::to_value(BatchState::Applied).unwrap(),
        "applied"
    );
    assert_eq!(
        serde_json::to_value(BatchState::RolledBack).unwrap(),
        "rolledBack"
    );
    assert_eq!(
        serde_json::to_value(BatchState::FailedPartial).unwrap(),
        "failedPartial"
    );
    assert_eq!(serde_json::to_value(BatchState::Undone).unwrap(), "undone");
    assert_eq!(serde_json::to_value(BatchKind::Replace).unwrap(), "replace");
    assert_eq!(serde_json::to_value(BatchKind::Undo).unwrap(), "undo");
    assert_eq!(
        serde_json::to_value(FragmentBatchStatus::Pending).unwrap(),
        "pending"
    );
    assert_eq!(
        serde_json::to_value(FragmentBatchStatus::Written).unwrap(),
        "written"
    );
    assert_eq!(
        serde_json::to_value(FragmentBatchStatus::RolledBack).unwrap(),
        "rolledBack"
    );
    assert_eq!(
        serde_json::to_value(FragmentBatchStatus::Conflict).unwrap(),
        "conflict"
    );
}

/// 批次摘要 / 片段条目的键与前端 BatchSummaryDto / BatchFragmentDto 对应
#[test]
fn batch_summary_and_fragment_json_shape() {
    let s = serde_json::to_value(summary(BatchState::Undone)).unwrap();
    assert_eq!(
        keys(&s),
        [
            "chapters",
            "createdMs",
            "finishedMs",
            "id",
            "kind",
            "message",
            "options",
            "preservedCopies",
            "scope",
            "state",
            "totalFragments",
            "totalMatches",
            "undoes",
            "undoneBy",
            "writtenFragments",
        ]
    );
    // 空列表也序列化为 preservedCopies: []（前端始终读得到该键）
    assert_eq!(s["preservedCopies"], serde_json::json!([]));
    let f = serde_json::to_value(BatchFragment {
        fragment_id: "f_0001".into(),
        scene_id: "sc_01".into(),
        chapter_id: "ch_01".into(),
        chapter_title: "第一章".into(),
        match_count: 2,
        status: FragmentBatchStatus::Written,
    })
    .unwrap();
    assert_eq!(
        keys(&f),
        [
            "chapterId",
            "chapterTitle",
            "fragmentId",
            "matchCount",
            "sceneId",
            "status"
        ]
    );
}

/// 外部稿件副本的 JSON 形状与旧记录兼容：键为 fragmentId / path /
/// absolutePath / note；缺 absolutePath（更早的记录）或缺 preservedCopies
/// （旧清单摘要）都能反序列化，缺省为空 / 空串
#[test]
fn preserved_copy_json_shape_and_legacy_compat() {
    use story_studio_lib::PreservedCopy;
    let copy = PreservedCopy {
        fragment_id: "f_0001".into(),
        path: ".novelstudio/replace/raced/f_0001.md.1.1.md".into(),
        absolute_path: "/tmp/project/.novelstudio/replace/raced/f_0001.md.1.1.md".into(),
        note: "提交窗口里被外部保存的稿件（较新一份），未覆盖，请人工核对后决定保留哪一份".into(),
    };
    let v = serde_json::to_value(&copy).unwrap();
    assert_eq!(keys(&v), ["absolutePath", "fragmentId", "note", "path"]);

    // 更早的记录没有 absolutePath 字段 → 反序列化为空串
    let legacy: PreservedCopy = serde_json::from_value(serde_json::json!({
        "fragmentId": "f_0001",
        "path": "fragments/f_0001.md.46794.14.tmp",
        "note": "换回失败，外部稿件未覆盖，已保全；请人工核对目标位置与副本后决定保留哪一份",
    }))
    .unwrap();
    assert_eq!(legacy.fragment_id, "f_0001");
    assert_eq!(legacy.absolute_path, "");
    assert_eq!(
        legacy.note,
        "换回失败，外部稿件未覆盖，已保全；请人工核对目标位置与副本后决定保留哪一份"
    );

    // 旧清单摘要没有 preservedCopies 字段 → 反序列化为空
    let legacy_summary: story_studio_lib::BatchSummary =
        serde_json::from_value(serde_json::json!({
            "id": "b-1-1",
            "kind": "replace",
            "createdMs": 1,
            "finishedMs": 2,
            "state": "applied",
            "options": {
                "query": "甲",
                "replacement": "乙",
                "caseSensitive": false,
                "regex": false,
            },
            "scope": { "kind": "all" },
            "totalMatches": 1,
            "totalFragments": 1,
            "writtenFragments": 1,
            "chapters": 1,
            "message": null,
            "undoneBy": null,
            "undoes": null,
        }))
        .unwrap();
    assert!(legacy_summary.preserved_copies.is_empty());

    // 带副本的摘要 JSON 往返一致（回执 / 详情都走这个形状）
    let mut with_copy = summary(BatchState::FailedPartial);
    with_copy.preserved_copies = vec![copy.clone()];
    let back: story_studio_lib::BatchSummary =
        serde_json::from_value(serde_json::to_value(&with_copy).unwrap()).unwrap();
    assert_eq!(back.preserved_copies, vec![copy]);
}

/// `recordSaved`（副本记录是否已写进盘上清单）的 JSON 契约：为 true 时不输出
/// 该键（旧前端 / 旧测试的 JSON 形态不变），只有「记录未落盘」才输出
/// `recordSaved: false`；旧 JSON 缺省解析为 true。三种回执里的 batch 同样如此
#[test]
fn record_saved_is_omitted_when_true_and_emitted_when_false() {
    // true：键不输出（摘要、回执里的 batch 都一样）
    let saved = summary(BatchState::Applied);
    let v = serde_json::to_value(&saved).unwrap();
    assert!(v.get("recordSaved").is_none(), "true 时不输出键: {v}");
    for receipt in [
        serde_json::to_value(ExecuteOutcome::Applied {
            batch: saved.clone(),
            changed_fragment_ids: vec![],
        })
        .unwrap(),
        serde_json::to_value(UndoOutcome::Undone {
            batch: saved.clone(),
            undo_batch_id: "b-2-2".into(),
            changed_fragment_ids: vec![],
        })
        .unwrap(),
        serde_json::to_value(RecoverOutcome::Recovered {
            batch: saved.clone(),
            changed_fragment_ids: vec![],
        })
        .unwrap(),
    ] {
        assert!(receipt["batch"].get("recordSaved").is_none(), "{receipt}");
    }

    // false：输出 recordSaved: false，且能原样往返（命令层回传给前端）
    let mut unsaved = summary(BatchState::RolledBack);
    unsaved.record_saved = false;
    let v = serde_json::to_value(&unsaved).unwrap();
    assert_eq!(v["recordSaved"], serde_json::json!(false));
    let back: BatchSummary = serde_json::from_value(v).unwrap();
    assert!(!back.record_saved);
    let failed = serde_json::to_value(ExecuteOutcome::Failed {
        batch: Some(unsaved.clone()),
        message: "写入失败，已自动回滚".into(),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(failed["batch"]["recordSaved"], serde_json::json!(false));
    let undo_failed = serde_json::to_value(UndoOutcome::Failed {
        batch: Some(unsaved.clone()),
        message: "撤销失败".into(),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(
        undo_failed["batch"]["recordSaved"],
        serde_json::json!(false)
    );
    let recover_failed = serde_json::to_value(RecoverOutcome::Failed {
        batch: Some(unsaved.clone()),
        message: "恢复中止".into(),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(
        recover_failed["batch"]["recordSaved"],
        serde_json::json!(false)
    );

    // 旧 JSON 没有 recordSaved → 解析为 true（旧记录视为已落盘）
    let mut legacy = serde_json::to_value(summary(BatchState::Applied)).unwrap();
    legacy.as_object_mut().unwrap().remove("recordSaved"); // 本就不输出；显式移除以示这是旧形态
    let parsed: BatchSummary = serde_json::from_value(legacy).unwrap();
    assert!(parsed.record_saved, "旧 JSON 缺省解析为 true");

    // 副本 path 的可移植形态：/ 分隔的相对路径原样输出（JSON 不转义 /），往返一致
    let copy = story_studio_lib::PreservedCopy {
        fragment_id: "f_0001".into(),
        path: ".novelstudio/replace/raced/f_0001.md.1.0.md".into(),
        absolute_path: "/tmp/project/.novelstudio/replace/raced/f_0001.md.1.0.md".into(),
        note: "人工核对".into(),
    };
    let json = serde_json::to_string(&copy).unwrap();
    assert!(
        json.contains(r#""path":".novelstudio/replace/raced/f_0001.md.1.0.md""#),
        "{json}"
    );
    let back: story_studio_lib::PreservedCopy = serde_json::from_str(&json).unwrap();
    assert_eq!(back, copy);
}

/// 范围与选择的标签形态（scope 的 kind 取值与前端 ReplaceScopeDto 对应）
#[test]
fn scope_and_selection_json_shape() {
    assert_eq!(
        serde_json::to_value(ReplaceScope::All).unwrap(),
        serde_json::json!({ "kind": "all" })
    );
    assert_eq!(
        serde_json::to_value(ReplaceScope::Volume { order: 0 }).unwrap(),
        serde_json::json!({ "kind": "volume", "order": 0 })
    );
    assert_eq!(
        serde_json::to_value(ReplaceScope::Chapter { id: "ch_01".into() }).unwrap(),
        serde_json::json!({ "kind": "chapter", "id": "ch_01" })
    );
    assert_eq!(
        serde_json::to_value(ReplaceScope::Scene { id: "sc_01".into() }).unwrap(),
        serde_json::json!({ "kind": "scene", "id": "sc_01" })
    );
    assert_eq!(
        serde_json::to_value(Selection::Matches {
            ids: vec!["f_0001#0".into()]
        })
        .unwrap(),
        serde_json::json!({ "kind": "matches", "ids": ["f_0001#0"] })
    );
    // 前端回传的形态能原样反序列化（命令层把 match_ids 直接映射成 Selection）
    let sel: Selection =
        serde_json::from_value(serde_json::json!({ "kind": "matches", "ids": ["f_0001#0"] }))
            .unwrap();
    assert_eq!(
        sel,
        Selection::Matches {
            ids: vec!["f_0001#0".into()]
        }
    );
    let scope: ReplaceScope =
        serde_json::from_value(serde_json::json!({ "kind": "volume", "order": 2 })).unwrap();
    assert_eq!(scope, ReplaceScope::Volume { order: 2 });
}

/// 计划的键与前端 ReplacePlanDto / PlanMatchDto / PlanFragmentDto 对应
#[test]
fn plan_json_shape_round_trips() {
    let plan = ReplacePlan {
        plan_id: "p-1-1".into(),
        project_root: "/tmp/x".into(),
        book_id: "b_0001".into(),
        created_ms: 7,
        options: MatchOptions {
            query: "甲".into(),
            replacement: "乙".into(),
            case_sensitive: true,
            regex: true,
        },
        scope: ReplaceScope::Scene { id: "sc_01".into() },
        summary: Default::default(),
        fragments: vec![],
        matches: vec![],
        unreadable: vec![UnreadableFragment {
            fragment_id: "f_0009".into(),
            scene_id: "sc_01".into(),
            chapter_id: "ch_01".into(),
            reason: "片段文件不存在".into(),
        }],
        plan_hash: "h".into(),
    };
    let v = serde_json::to_value(&plan).unwrap();
    assert_eq!(
        keys(&v),
        [
            "bookId",
            "createdMs",
            "fragments",
            "matches",
            "options",
            "planHash",
            "planId",
            "projectRoot",
            "scope",
            "summary",
            "unreadable",
        ]
    );
    assert_eq!(
        keys(&v["options"]),
        ["caseSensitive", "query", "regex", "replacement"]
    );
    assert_eq!(
        keys(&v["unreadable"][0]),
        ["chapterId", "fragmentId", "reason", "sceneId"]
    );
    let back: ReplacePlan = serde_json::from_value(v).unwrap();
    assert_eq!(back, plan);
    assert_eq!(CONTEXT_CHARS, 40);
}

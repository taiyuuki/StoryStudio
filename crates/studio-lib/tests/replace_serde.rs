//! 查找替换 DTO 的序列化契约：桌面前端 `backend.ts` 的 DTO 与这里的 JSON 键
//! 逐一对应。带标签的枚举上 `rename_all` 只改变体名、不改变体字段名——字段
//! 必须显式 `rename_all_fields`，否则回执里是 `changed_fragment_ids`，前端读
//! `changedFragmentIds` 得到 undefined（集成验收时真实命令回传抓到过）。

use story_studio_lib::replace_batch::{
    BatchFragment, BatchKind, BatchState, ExecuteOutcome, FragmentBatchStatus, FragmentConflict,
    RecoverAction, RecoverOutcome, Selection, UndoOutcome,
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
    })
    .unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["message"], "写入失败，已自动回滚");
    assert_eq!(failed["batch"]["state"], "rolledBack");

    let failed_none = serde_json::to_value(ExecuteOutcome::Failed {
        batch: None,
        message: "未改动任何片段".into(),
    })
    .unwrap();
    assert!(failed_none["batch"].is_null());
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

    let conflict = serde_json::to_value(UndoOutcome::Conflict {
        conflicts: vec![conflict()],
        message: "1 个片段的当前内容与该批次替换结果不一致".into(),
    })
    .unwrap();
    assert_eq!(conflict["status"], "conflict");
    assert_eq!(
        keys(&conflict["conflicts"][0]),
        ["chapterTitle", "fragmentId", "reason", "sceneId"]
    );

    let recovered = serde_json::to_value(RecoverOutcome::Recovered {
        batch: summary(BatchState::Applied),
        changed_fragment_ids: vec![],
    })
    .unwrap();
    assert_eq!(recovered["status"], "recovered");
    assert!(recovered["changedFragmentIds"].is_array());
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
            "scope",
            "state",
            "totalFragments",
            "totalMatches",
            "undoes",
            "undoneBy",
            "writtenFragments",
        ]
    );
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

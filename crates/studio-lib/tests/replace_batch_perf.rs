//! 全书查找替换 — 性能回归（独立文件；`-- --nocapture` 查看耗时）。
//!
//! 规模：1000 片段 × 每片段约 1000 汉字 × 每片段 10 处命中（100 章）。
//! 预算：debug 构建下，全书替换执行与撤销各 ≤ 60 秒；入口对 11000 命中
//! 全选的过期校验（→ Stale）≤ 3 秒。
//! 搭建（写 1000 个片段文件与 structure.toml）不计入执行 / 撤销耗时。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use story_project_format::{init_project, ChapterDef, ProjectPaths, SceneDef, StructureFile};
use story_studio_lib::replace_batch::{self, ExecuteOutcome, Selection, UndoOutcome};
use story_studio_lib::{journal, replace, replace_engine};

const QUERY: &str = "青石巷";
const REPLACEMENT: &str = "梧桐巷";

/// 每片段正文：10 段，每段各含 1 处命中，合计约 1000 汉字
fn body_text() -> String {
    let mut body = String::new();
    for i in 0..10 {
        body.push_str(&format!(
            "第{i}段，他撑着伞慢慢走过{QUERY}，雨点敲打着油纸伞面。"
        ));
        body.push_str(
            &"巷子深处灯火明灭，雨雾把旧年的青瓦洇成一片淡墨，像谁未寄出的信笺。".repeat(2),
        );
        body.push_str("他想起很多年前的另一个雨季，雨水也是这样落在檐上。");
    }
    body
}

/// 剥 frontmatter（与 fragment::fragment_body 同约定）
fn body_of(content: &str) -> &str {
    let Some(rest) = content.strip_prefix("---") else {
        return content;
    };
    let Some(end) = rest.find("\n---") else {
        return content;
    };
    let after = &rest[end + 4..];
    after.trim_start_matches(['\r', '\n'])
}

/// 把字节偏移收紧到字符边界（上下文窗用）
fn floor_boundary(text: &str, mut pos: usize) -> usize {
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn ceil_boundary(text: &str, mut pos: usize) -> usize {
    while pos < text.len() && !text.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

/// 按当前盘面构造替换计划（字面匹配，阅读序）
fn build_plan(paths: &ProjectPaths, root: &std::path::Path) -> replace_engine::ReplacePlan {
    let structure =
        StructureFile::from_toml_str(&std::fs::read_to_string(paths.structure_toml()).unwrap())
            .unwrap();
    let mut fragments = Vec::new();
    let mut matches = Vec::new();
    let mut chapters = HashSet::new();
    let mut scene_no = 0usize;
    for (chapter_idx, ch_id) in structure.book.chapters.iter().enumerate() {
        let ch = &structure.chapter[ch_id];
        chapters.insert(ch_id.clone());
        for sc_id in &ch.scenes {
            scene_no += 1;
            let sc = &structure.scene[sc_id];
            for frag_id in &sc.fragments {
                let content =
                    std::fs::read_to_string(paths.fragments_dir().join(format!("{frag_id}.md")))
                        .unwrap();
                let body = body_of(&content);
                let mut ordinal = 0usize;
                let mut cursor = 0usize;
                let mut frag_matches = Vec::new();
                while let Some(pos) = body[cursor..].find(QUERY) {
                    let start = cursor + pos;
                    let end = start + QUERY.len();
                    frag_matches.push(replace_engine::PlanMatch {
                        id: format!("{frag_id}#{ordinal}"),
                        fragment_id: frag_id.clone(),
                        ordinal,
                        start,
                        end,
                        matched: QUERY.to_string(),
                        replaced: REPLACEMENT.to_string(),
                        context_before: body
                            [floor_boundary(body, start.saturating_sub(120))..start]
                            .to_string(),
                        context_after: body[end..ceil_boundary(body, (end + 120).min(body.len()))]
                            .to_string(),
                    });
                    ordinal += 1;
                    cursor = end;
                }
                let refs: Vec<_> = frag_matches.iter().collect();
                let after_body = replace_engine::apply_matches(body, &refs).unwrap();
                fragments.push(replace_engine::PlanFragment {
                    fragment_id: frag_id.clone(),
                    scene_id: sc_id.clone(),
                    scene_title: sc.title.clone(),
                    scene_no,
                    chapter_id: ch_id.clone(),
                    chapter_title: ch.title.clone(),
                    chapter_no: chapter_idx + 1,
                    volume_order: 0,
                    volume_name: None,
                    fingerprint: replace_engine::content_fingerprint(&content),
                    match_count: frag_matches.len(),
                    changes: after_body != body,
                });
                matches.extend(frag_matches);
            }
        }
    }
    replace_engine::ReplacePlan {
        plan_id: "perf-plan".to_string(),
        project_root: root.to_string_lossy().to_string(),
        book_id: structure.book.id.clone(),
        created_ms: journal::now_ms(),
        options: replace_engine::MatchOptions {
            query: QUERY.to_string(),
            replacement: REPLACEMENT.to_string(),
            case_sensitive: true,
            regex: false,
        },
        scope: replace_engine::ReplaceScope::All,
        summary: replace_engine::PlanSummary {
            total_matches: matches.len(),
            matched_fragments: fragments.len(),
            changed_fragments: fragments.len(),
            scenes: 100,
            chapters: chapters.len(),
            volumes: 0,
            unchanged_fragments: 0,
            unreadable_fragments: 0,
        },
        fragments,
        matches,
        unreadable: Vec::new(),
        plan_hash: "perf-plan-hash".to_string(),
    }
}

#[test]
fn perf_full_book_execute_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    init_project(&root, "perf").unwrap();
    let paths = ProjectPaths::new(&root);
    std::fs::create_dir_all(paths.fragments_dir()).unwrap();

    // —— 搭建：100 章 × 1 场景 × 10 片段；structure.toml 与片段文件直写 ——
    let mut structure = StructureFile::new("性能测试");
    for c in 1..=100u32 {
        let ch_id = format!("ch_{c:03}");
        let sc_id = format!("sc_{c:03}_01");
        structure.book.chapters.push(ch_id.clone());
        let fragments: Vec<String> = ((c - 1) * 10 + 1..=c * 10)
            .map(|k| format!("f_{k:04}"))
            .collect();
        structure.chapter.insert(
            ch_id.clone(),
            ChapterDef {
                title: format!("第{c}章"),
                symbol: None,
                scenes: vec![sc_id.clone()],
            },
        );
        structure.scene.insert(
            sc_id,
            SceneDef {
                title: Some(format!("第{c}章场景")),
                fragments,
                ..SceneDef::default()
            },
        );
    }
    std::fs::write(paths.structure_toml(), structure.to_toml_string().unwrap()).unwrap();
    let body = body_text();
    for i in 1..=1000u32 {
        let id = format!("f_{i:04}");
        let content = format!("---\nid: {id}\n---\n\n{body}");
        std::fs::write(paths.fragments_dir().join(format!("{id}.md")), content).unwrap();
    }

    let plan = build_plan(&paths, &root);
    assert_eq!(plan.fragments.len(), 1000);
    assert_eq!(plan.matches.len(), 10_000);
    let words = story_ir::count_words(&body);
    println!("每片段正文字数（口径同码字统计）: {words}");
    assert!(
        (900..=1400).contains(&words),
        "每片段应为约 1000 汉字量级，实际 {words}"
    );

    // —— 全书替换：预算 60 秒 ——
    let started = Instant::now();
    let outcome = replace_batch::execute(&root, &plan, &Selection::All).unwrap();
    let execute_elapsed = started.elapsed();
    let ExecuteOutcome::Applied {
        batch,
        changed_fragment_ids,
    } = outcome
    else {
        panic!("期望 Applied，实际: {outcome:?}");
    };
    assert_eq!(
        batch.state,
        story_studio_lib::replace_batch::BatchState::Applied
    );
    assert_eq!(changed_fragment_ids.len(), 1000);
    println!("执行（1000 片段 / 10000 命中）: {execute_elapsed:.3?}");
    assert!(
        execute_elapsed < Duration::from_secs(60),
        "执行超出预算 60 秒: {execute_elapsed:?}"
    );

    // —— 撤销：预算 60 秒（不依赖任何内存状态）——
    let undo_started = Instant::now();
    let undo = replace_batch::undo(&root, &batch.id).unwrap();
    let undo_elapsed = undo_started.elapsed();
    let UndoOutcome::Undone { .. } = undo else {
        panic!("期望 Undone，实际: {undo:?}");
    };
    println!("撤销（1000 片段）: {undo_elapsed:.3?}");
    assert!(
        undo_elapsed < Duration::from_secs(60),
        "撤销超出预算 60 秒: {undo_elapsed:?}"
    );

    // —— 抽验盘面回到替换前 ——
    for i in [1u32, 500, 1000] {
        let content =
            std::fs::read_to_string(paths.fragments_dir().join(format!("f_{i:04}.md"))).unwrap();
        assert!(body_of(&content).contains(QUERY), "f_{i:04} 应回到替换前");
        assert!(!body_of(&content).contains(REPLACEMENT));
    }

    // —— 入口校验复杂度：11000 命中全选 + 预览后改动一个被选中片段 →
    //    Stale 的耗时（预算 3 秒，debug 构建）——
    //    盘面刚被撤销回替换前，计划的指纹仍然成立，可重新登记执行入口校验
    replace::register_plan(plan.clone());
    // 把 f_0001 改成不含查找词的内容：指纹失配 → 必须判 Stale
    let tampered = format!("---\nid: f_0001\n---\n\n{}", body.replace(QUERY, "巷口"));
    std::fs::write(paths.fragments_dir().join("f_0001.md"), &tampered).unwrap();
    let stale_started = Instant::now();
    let outcome = replace::execute(&root, &plan.plan_id, &Selection::All).unwrap();
    let stale_elapsed = stale_started.elapsed();
    let ExecuteOutcome::Stale {
        changed_fragment_ids,
    } = outcome
    else {
        panic!("改动被选中片段后应判 Stale，实际: {outcome:?}");
    };
    assert_eq!(changed_fragment_ids, vec!["f_0001".to_string()]);
    println!("入口校验（11000 命中全选 → Stale）: {stale_elapsed:.3?}");
    assert!(
        stale_elapsed < Duration::from_secs(3),
        "入口校验超出预算 3 秒: {stale_elapsed:?}"
    );
}

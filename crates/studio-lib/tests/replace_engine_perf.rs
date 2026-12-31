//! 全书查找替换 — 预览引擎性能测试。
//!
//! 规模（验收用例 16）：100 章 × 每章 10 片段 = 1000 片段，每片段约 1000 汉字
//! （全书约 100 万字），每片段 10 处命中（全书 10000 处）。
//!
//! 预算：debug 构建下 `preview`（普通文本与正则各一次）每次 ≤ 10 秒；
//! `apply_matches` 对单片段 10 处命中毫秒级。耗时用 `eprintln!` 打印，
//! `-- --nocapture` 可见。
//!
//! 夹具直接写 structure.toml 与片段文件（不走 mutations 逐条保存）：
//! 千次「读改写 structure.toml + 取证日志」的建库开销与被测的扫描无关，
//! 只会把测试时间花在setup 上。

use std::time::{Duration, Instant};

use story_project_format::init::init_project;
use story_project_format::ProjectPaths;
use story_studio_lib::replace_engine::{apply_matches, preview, MatchOptions, ReplaceScope};

const CHAPTERS: usize = 100;
const FRAGMENTS_PER_CHAPTER: usize = 10;
/// 每片段的命中数（「林风」出现次数）
const HITS_PER_FRAGMENT: usize = 10;

/// 每个命中单元：「林风」+ 98 字填充 = 100 字；× 10 = 每片段 1000 字
fn fragment_body() -> String {
    // 14 字一句、不含「林」「风」的填充，× 7 = 98 字
    let filler = "云雾散尽山河静灯影摇曳夜未央".repeat(7);
    let unit = format!("林风{filler}");
    assert_eq!(unit.chars().count(), 100);
    unit.repeat(HITS_PER_FRAGMENT)
}

/// 100 章 × 10 片段的临时项目，返回 (临时目录, 项目路径)
fn perf_project() -> (tempfile::TempDir, ProjectPaths) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = ProjectPaths::new(tmp.path());
    init_project(tmp.path(), "性能压测").unwrap();

    // structure.toml：一次写成
    let mut structure = String::from("[book]\nid = \"b_0001\"\ntitle = \"性能压测\"\nchapters = [");
    for ch in 1..=CHAPTERS {
        structure.push_str(&format!("\"ch_{ch:03}\", "));
    }
    structure.truncate(structure.len() - 2);
    structure.push_str("]\n\n");
    let mut fid = 0usize;
    for ch in 1..=CHAPTERS {
        structure.push_str(&format!(
            "[chapter.ch_{ch:03}]\ntitle = \"第 {ch} 章\"\nscenes = [\"sc_{ch:03}\"]\n\n"
        ));
        structure.push_str(&format!(
            "[scene.sc_{ch:03}]\ntitle = \"一场\"\nfragments = ["
        ));
        for _ in 0..FRAGMENTS_PER_CHAPTER {
            fid += 1;
            structure.push_str(&format!("\"f_{fid:04}\", "));
        }
        structure.truncate(structure.len() - 2);
        structure.push_str("]\n\n");
    }
    std::fs::write(paths.structure_toml(), structure).unwrap();

    // 片段文件：一次一写
    let body = fragment_body();
    assert_eq!(body.chars().count(), 1000);
    for i in 1..=fid {
        let content = format!("---\nid: f_{i:04}\n---\n\n{body}\n");
        std::fs::write(paths.file_for_id(&format!("f_{i:04}")).unwrap(), content).unwrap();
    }
    (tmp, paths)
}

/// 普通文本与正则各跑一次预览，打印耗时与总览
#[test]
fn preview_perf_on_million_char_book() {
    let (tmp, _paths) = perf_project();
    let total_chars = CHAPTERS * FRAGMENTS_PER_CHAPTER * 1000;

    // —— 普通文本 ——
    let opts = MatchOptions {
        query: "林风".into(),
        replacement: "林风少爷".into(),
        case_sensitive: false,
        regex: false,
    };
    let start = Instant::now();
    let plan = preview(tmp.path(), &opts, &ReplaceScope::All).unwrap();
    let literal = start.elapsed();
    assert_eq!(plan.summary.total_matches, 10_000, "全书命中数");
    assert_eq!(plan.summary.matched_fragments, 1_000);
    assert_eq!(plan.summary.changed_fragments, 1_000);
    assert_eq!(plan.summary.chapters, 100);
    // 抽查一处：区间切片与上下文都落在原文上
    let m = &plan.matches[0];
    assert_eq!(m.matched, "林风");
    assert_eq!(m.replaced, "林风少爷");
    eprintln!("[perf] 普通文本 preview：{literal:?}（{total_chars} 字 / 10000 命中，预算 10s）");
    assert!(
        literal < Duration::from_secs(10),
        "普通文本超预算：{literal:?}"
    );

    // —— 正则 ——
    let opts = MatchOptions {
        query: "林[风]".into(),
        replacement: "林风少爷".into(),
        case_sensitive: false,
        regex: true,
    };
    let start = Instant::now();
    let plan = preview(tmp.path(), &opts, &ReplaceScope::All).unwrap();
    let regex = start.elapsed();
    assert_eq!(plan.summary.total_matches, 10_000);
    eprintln!("[perf] 正则 preview：{regex:?}（{total_chars} 字 / 10000 命中，预算 10s）");
    assert!(regex < Duration::from_secs(10), "正则超预算：{regex:?}");

    // —— apply_matches：单片段 10 处命中，毫秒级 ——
    let first_frag = &plan.fragments[0].fragment_id;
    let frag_matches: Vec<&_> = plan
        .matches
        .iter()
        .filter(|m| m.fragment_id == *first_frag)
        .collect();
    assert_eq!(frag_matches.len(), HITS_PER_FRAGMENT);
    // 片段正文按夹具格式重建（frontmatter 后的 body = 生成正文 + 结尾换行），
    // 与引擎扫描的是同一份字节串
    let frag_body = format!("{}\n", fragment_body());
    let start = Instant::now();
    let applied = apply_matches(&frag_body, &frag_matches).unwrap();
    let apply_cost = start.elapsed();
    assert_eq!(applied.matches("林风少爷").count(), HITS_PER_FRAGMENT);
    eprintln!("[perf] apply_matches 单片段 10 处命中：{apply_cost:?}");
    assert!(
        apply_cost < Duration::from_millis(10),
        "apply_matches 超毫秒级：{apply_cost:?}"
    );
}

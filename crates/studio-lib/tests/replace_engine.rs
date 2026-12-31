//! 全书查找替换 — 预览引擎集成测试（真实临时项目，绝不碰用户稿件）。
//!
//! 验收用例与测试的对应（用例编号见任务派单）：
//! 1. 全书单次命中 → `single_match_across_book`
//! 2. 同片段多次命中 → `multiple_matches_in_one_fragment`
//! 3. 230 片段不截断 → `no_truncation_with_many_fragments`
//! 4. 中英数字标点 Emoji 混排 → `multibyte_offsets_and_contexts`
//! 5. 大小写折叠改变字节长度 → `case_fold_with_different_byte_lengths`
//! 6. 正则特殊符号按字面 → `literal_mode_escapes_metacharacters`
//! 7. 替换为空串 → `empty_replacement_clears_matches`
//! 8. 替换含原查找文本 → `replacement_containing_query_replaces_once`
//! 9. 替换前后相同不写入 → `identical_replacement_is_not_writeable`
//! 10. 零长度 / 无效 / 空白查找 → `invalid_patterns_are_rejected`
//! 11. 多行匹配 → `multiline_matches`
//! 12. 正则替换展开 → `regex_replacement_expansion`
//! 13. 范围（All / 卷 / 章 / 场景 / 非法范围）→ `scope_limits_scanning`
//! 14. 无法处理片段与 frontmatter 不参与 → `unreadable_fragments_are_reported`
//! 15. plan_hash / plan_id → `plan_hash_is_deterministic` 与 `preview_ids_unique`
//!
//! 性能（用例 16）见 `replace_engine_perf.rs`。
//! 17. 空白只判空、首尾空格参与匹配 → `query_keeps_leading_and_trailing_whitespace`

use story_project_format::init::init_project;
use story_project_format::ProjectPaths;
use story_studio_lib::error::StudioError;
use story_studio_lib::mutations;
use story_studio_lib::replace_engine::{
    plan_with_id, preview, MatchOptions, ReplacePlan, ReplaceScope, CONTEXT_CHARS,
};
use tempfile::TempDir;

// ============================================================================
// 夹具
// ============================================================================

/// 普通文本条件（默认不区分大小写）
fn opts(query: &str, replacement: &str) -> MatchOptions {
    MatchOptions {
        query: query.into(),
        replacement: replacement.into(),
        case_sensitive: false,
        regex: false,
    }
}

/// 正则条件（默认不区分大小写）
fn regex_opts(query: &str, replacement: &str) -> MatchOptions {
    MatchOptions {
        query: query.into(),
        replacement: replacement.into(),
        case_sensitive: false,
        regex: true,
    }
}

/// 初始化一个空的临时项目
fn setup() -> (TempDir, ProjectPaths) {
    let tmp = tempfile::tempdir().unwrap();
    init_project(tmp.path(), "替换测试").unwrap();
    let paths = ProjectPaths::new(tmp.path());
    (tmp, paths)
}

/// 一章一场一片段的迷你项目（片段正文即 `body`）
fn one_fragment_project(body: &str) -> (TempDir, ProjectPaths, String) {
    let (tmp, paths) = setup();
    let ch = mutations::create_chapter(&paths, "第一章").unwrap();
    let sc = mutations::create_scene(&paths, &ch, "渡口", None).unwrap();
    let fid = mutations::create_fragment(&paths, &sc, body).unwrap();
    (tmp, paths, fid)
}

/// 断言结果是 `Config` 错误并取回消息（预览的所有用户输入错误都是 Config）
fn expect_config(result: Result<ReplacePlan, StudioError>) -> String {
    match result {
        Err(StudioError::Config(msg)) => msg,
        Err(e) => panic!("期望 Config 错误，实际：{e}"),
        Ok(plan) => panic!("期望 Config 错误，实际得到计划 {}", plan.plan_id),
    }
}

// ============================================================================
// 1. 全书只有一次匹配
// ============================================================================

#[test]
fn single_match_across_book() {
    let (tmp, _paths, _fid) = one_fragment_project("林风推开客栈的门。");
    let plan = preview(tmp.path(), &opts("林风", "阿远"), &ReplaceScope::All).unwrap();

    assert_eq!(plan.summary.total_matches, 1);
    assert_eq!(plan.matches.len(), 1);
    assert_eq!(plan.fragments.len(), 1);
    assert_eq!(plan.summary.matched_fragments, 1);
    assert_eq!(plan.summary.changed_fragments, 1);
    assert_eq!(plan.summary.scenes, 1);
    assert_eq!(plan.summary.chapters, 1);
    // init_project 的 book id 固定为 b_0001；卷数据缺失 → 未分卷（0、无名）
    assert_eq!(plan.book_id, "b_0001");
    let frag = &plan.fragments[0];
    assert_eq!(frag.chapter_no, 1);
    assert_eq!(frag.scene_no, 1);
    assert_eq!(frag.chapter_title, "第一章");
    assert_eq!(frag.scene_title.as_deref(), Some("渡口"));
    assert_eq!(frag.volume_order, 0);
    assert_eq!(frag.volume_name, None);
    assert_eq!(frag.match_count, 1);
    assert!(frag.changes);
    let m = &plan.matches[0];
    assert_eq!(m.fragment_id, frag.fragment_id);
    assert_eq!(m.ordinal, 0);
    assert_eq!(m.matched, "林风");
    assert_eq!(m.replaced, "阿远");
    // project_root 原样记录（tmp 的可显示路径）
    assert_eq!(plan.project_root, tmp.path().display().to_string());
}

// ============================================================================
// 2. 同一片段多次命中
// ============================================================================

#[test]
fn multiple_matches_in_one_fragment() {
    let (tmp, _paths, _fid) = one_fragment_project("林风走过来，林风坐下，林风笑了。");
    let plan = preview(tmp.path(), &opts("林风", "阿远"), &ReplaceScope::All).unwrap();

    assert_eq!(plan.summary.total_matches, 3);
    assert_eq!(plan.matches.len(), 3);
    assert_eq!(plan.fragments[0].match_count, 3);
    // ordinal 0/1/2 按正文顺序；区间互不重叠且逐字节对得上原文
    let body: &str = "林风走过来，林风坐下，林风笑了。";
    let mut last_end = 0usize;
    for (i, m) in plan.matches.iter().enumerate() {
        assert_eq!(m.ordinal, i);
        assert_eq!(m.id, format!("{}#{i}", m.fragment_id));
        assert!(m.start >= last_end, "区间不得重叠/乱序");
        assert!(body.is_char_boundary(m.start) && body.is_char_boundary(m.end));
        assert_eq!(&body[m.start..m.end], m.matched);
        assert_eq!(m.matched, "林风");
        last_end = m.end;
    }
    // 用计划里的区间与替换文本一次应用 = 三处全部替换、只替换一次
    let refs: Vec<&_> = plan.matches.iter().collect();
    let applied = story_studio_lib::replace_engine::apply_matches(body, &refs).unwrap();
    assert_eq!(applied, "阿远走过来，阿远坐下，阿远笑了。");
}

// ============================================================================
// 3. 超过 200 个片段各一处命中（全书检索会截断到 200，预览不得截断）
// ============================================================================

#[test]
fn no_truncation_with_many_fragments() {
    let (tmp, paths) = setup();
    let ch = mutations::create_chapter(&paths, "长卷").unwrap();
    let sc = mutations::create_scene(&paths, &ch, "群像", None).unwrap();
    for i in 0..230 {
        mutations::create_fragment(&paths, &sc, &format!("第{i}段有目标词。")).unwrap();
    }
    let plan = preview(tmp.path(), &opts("目标词", "靶心"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 230);
    assert_eq!(plan.matches.len(), 230);
    assert_eq!(plan.fragments.len(), 230);
    assert_eq!(plan.summary.matched_fragments, 230);
    assert_eq!(plan.summary.changed_fragments, 230);
    assert_eq!(plan.summary.unchanged_fragments, 0);
}

// ============================================================================
// 4. 中文、英文、数字、标点、Emoji 混排（含组合 Emoji 与 4 字节码点）
// ============================================================================

#[test]
fn multibyte_offsets_and_contexts() {
    // 家庭 Emoji（👨‍👩‍👧 = 3 个 4 字节码点 + 2 个 ZWJ，18 字节 5 字符）紧邻命中；
    // 😀 是单个 4 字节码点。结尾带 \n：片段文件正文与此变量逐字节一致，
    // 上下文窗（含结尾）才能直接对变量做切片断言
    let body = "👨‍👩‍👧一家出门了。Hero 123 次，😀大笑。hero 又回来了。\n甲乙丙。\n";
    let (tmp, _paths, _fid) = one_fragment_project(body);

    // 不区分大小写：两次命中（Hero / hero），区间切片恰为命中文本
    let plan = preview(tmp.path(), &opts("hero", "主角"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    for m in &plan.matches {
        assert_eq!(&body[m.start..m.end], m.matched, "切片必须等于命中原文");
        assert!(body.is_char_boundary(m.start) && body.is_char_boundary(m.end));
        assert!(m.matched.chars().count() == 4);
    }
    // 第一处命中紧跟家庭 Emoji：上下文按字符截取（≤40），且把整个组合
    // Emoji 完整含住（不切坏 ZWJ 序列）
    let first = &plan.matches[0];
    assert!(
        first.context_before.contains("👨‍👩‍👧"),
        "{}",
        first.context_before
    );
    for m in &plan.matches {
        assert!(m.context_before.chars().count() <= CONTEXT_CHARS);
        assert!(m.context_after.chars().count() <= CONTEXT_CHARS);
        assert!(body[..m.start].ends_with(&m.context_before));
        assert!(body[m.end..].starts_with(&m.context_after));
    }
    // 4 字节码点本身作为查找对象：区间长度是 4 字节而非 1 字符×错位
    let plan = preview(tmp.path(), &opts("😀", "😊"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    let m = &plan.matches[0];
    assert_eq!(m.matched, "😀");
    assert_eq!(m.end - m.start, "😀".len());
    assert_eq!(&body[m.start..m.end], "😀");
    // 数字与标点同样可查
    let plan = preview(
        tmp.path(),
        &opts("123 次，", "999 回，"),
        &ReplaceScope::All,
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    assert_eq!(plan.matches[0].matched, "123 次，");
}

// ============================================================================
// 5. 大小写不敏感且折叠改变字节长度（regex 引擎定位，非 to_lowercase）
// ============================================================================

#[test]
fn case_fold_with_different_byte_lengths() {
    // U+212A（开尔文 K，3 字节）能被不区分大小写的 "k" 命中（1 字节查询）；
    // U+017F（长音 s ſ，2 字节）同理。折叠改变字节长度时定位仍须落在原文上
    let (tmp, _paths, _fid) = one_fragment_project("温度 212.9 \u{212A}。");
    let plan = preview(tmp.path(), &opts("k", "开"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    let m = &plan.matches[0];
    assert_eq!(m.matched, "\u{212A}");
    assert_eq!(m.end - m.start, 3, "开尔文符号占 3 字节");
    assert_eq!(&"温度 212.9 \u{212A}。"[m.start..m.end], "\u{212A}");
    assert_eq!(m.replaced, "开");
    // 用计划区间应用后正文精确 = 替换不串位
    let body: &str = "温度 212.9 \u{212A}。";
    let refs: Vec<&_> = plan.matches.iter().collect();
    assert_eq!(
        story_studio_lib::replace_engine::apply_matches(body, &refs).unwrap(),
        "温度 212.9 开。"
    );

    let (tmp, _paths, _fid) = one_fragment_project("长音写法 \u{017F}。");
    let plan = preview(tmp.path(), &opts("s", "s"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    let m = &plan.matches[0];
    assert_eq!(m.matched, "\u{017F}");
    assert_eq!(m.end - m.start, 2, "ſ 占 2 字节");

    // 区分大小写时开尔文符号不等于 k：折叠来自 (?i)
    let (tmp, _paths, _fid) = one_fragment_project("温度 212.9 \u{212A}。");
    let strict = MatchOptions {
        query: "k".into(),
        replacement: "开".into(),
        case_sensitive: true,
        regex: false,
    };
    let plan = preview(tmp.path(), &strict, &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 0);

    // 简单大小写折叠的已知边界：ß↔ss、İ↔i̇ 是「完全折叠」，regex 引擎不跨过
    // ——这些对不命中（文档化行为：预览不用 to_lowercase 定位，也不假装能匹配）
    let (tmp, _paths, _fid) = one_fragment_project("STRASSE 与 İ 准备。");
    let plan = preview(tmp.path(), &opts("straße", "街"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 0);
    let plan = preview(tmp.path(), &opts("i̇", "i"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 0);
}

// ============================================================================
// 6. 查找内容含正则特殊符号（普通文本模式按字面匹配）
// ============================================================================

#[test]
fn literal_mode_escapes_metacharacters() {
    let query = "a.b*c(d)[e]{f}|g^h$i\\j";
    let body = format!("口令 {query} 在这里。");
    let (tmp, _paths, _fid) = one_fragment_project(&body);
    let plan = preview(tmp.path(), &opts(query, "口令已换"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1, "每个元字符都必须按字面解释");
    let m = &plan.matches[0];
    assert_eq!(m.matched, query);
    assert_eq!(&body[m.start..m.end], query);
}

// ============================================================================
// 7. 替换为空字符串（删除命中内容）
// ============================================================================

#[test]
fn empty_replacement_clears_matches() {
    let (tmp, _paths, _fid) = one_fragment_project("前目标后目标尾");
    let plan = preview(tmp.path(), &opts("目标", ""), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    for m in &plan.matches {
        assert_eq!(m.replaced, "");
    }
    assert!(plan.fragments[0].changes);
    assert_eq!(plan.summary.changed_fragments, 1);
    // 应用后命中内容全部移除、首尾原样
    let refs: Vec<&_> = plan.matches.iter().collect();
    let applied = story_studio_lib::replace_engine::apply_matches("前目标后目标尾", &refs).unwrap();
    assert_eq!(applied, "前后尾");
}

// ============================================================================
// 8. 替换文本包含原查找文本（不递归替换）
// ============================================================================

#[test]
fn replacement_containing_query_replaces_once() {
    let (tmp, _paths, _fid) = one_fragment_project("林风来了，林风走了。");
    let plan = preview(tmp.path(), &opts("林风", "林风少爷"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    let refs: Vec<&_> = plan.matches.iter().collect();
    let applied =
        story_studio_lib::replace_engine::apply_matches("林风来了，林风走了。", &refs).unwrap();
    // 每处只替换一次：结果里是两个「林风少爷」，不会从「少爷」里再长出新的
    assert_eq!(applied, "林风少爷来了，林风少爷走了。");
    assert_eq!(applied.matches("林风少爷").count(), 2);
    assert!(plan.fragments[0].changes);
}

// ============================================================================
// 9. 替换前后完全相同（不进入写入范围，但仍出现在 fragments / matches）
// ============================================================================

#[test]
fn identical_replacement_is_not_writeable() {
    let (tmp, _paths, _fid) = one_fragment_project("林风来了，林风走了。");
    // 普通文本：替换内容 == 查找内容
    let plan = preview(tmp.path(), &opts("林风", "林风"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    assert_eq!(plan.fragments.len(), 1);
    assert_eq!(plan.matches.len(), 2);
    assert!(!plan.fragments[0].changes);
    assert_eq!(plan.summary.changed_fragments, 0);
    assert_eq!(plan.summary.unchanged_fragments, 1);

    // 正则：$0 引用整个命中，展开后与原文相同
    let plan = preview(tmp.path(), &regex_opts("林风", "$0"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    assert!(plan.matches.iter().all(|m| m.replaced == "林风"));
    assert_eq!(plan.summary.changed_fragments, 0);
    assert_eq!(plan.summary.unchanged_fragments, 1);
}

// ============================================================================
// 10. 零长度正则 / 无效正则 / 空白查找
// ============================================================================

#[test]
fn invalid_patterns_are_rejected() {
    let (tmp, _paths, _fid) = one_fragment_project("有一段正文在这里。");

    // 零长度匹配：整次预览失败，不产出计划
    for query in ["a*", "(?:)*", "^"] {
        let msg = expect_config(preview(
            tmp.path(),
            &regex_opts(query, "x"),
            &ReplaceScope::All,
        ));
        assert!(msg.contains("空内容"), "query={query} msg={msg}");
    }
    // 正则语法错误：带 regex 库的原始说明
    let msg = expect_config(preview(
        tmp.path(),
        &regex_opts("(", "x"),
        &ReplaceScope::All,
    ));
    assert!(msg.contains("正则"), "msg={msg}");
    // 空查找 / 纯空白
    let msg = expect_config(preview(tmp.path(), &opts("", "x"), &ReplaceScope::All));
    assert!(msg.contains("不能为空"), "msg={msg}");
    let msg = expect_config(preview(tmp.path(), &opts("   ", "x"), &ReplaceScope::All));
    assert!(msg.contains("不能为空"), "msg={msg}");
}

// ============================================================================
// 11. 多行文本
// ============================================================================

#[test]
fn multiline_matches() {
    let body = "首行甲乙\n次行丙丁\n第三行";
    let (tmp, _paths, _fid) = one_fragment_project(body);

    // 普通文本含 \n：整段（跨行）按字面命中
    let plan = preview(
        tmp.path(),
        &opts("甲乙\n次行", "甲乙接丙丁"),
        &ReplaceScope::All,
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    assert_eq!(plan.matches[0].matched, "甲乙\n次行");

    // 正则跨行：表达式自己开 (?s)
    let plan = preview(
        tmp.path(),
        &regex_opts("(?s)甲.*?丁", "中段"),
        &ReplaceScope::All,
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    assert_eq!(plan.matches[0].matched, "甲乙\n次行丙丁");

    // 默认多行模式：^ 锚到每行行首，第二行开头可命中
    let plan = preview(tmp.path(), &regex_opts("^次行", "末行"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    let m = &plan.matches[0];
    assert_eq!(m.matched, "次行");
    assert_eq!(m.start, body.find("次行").unwrap(), "^ 必须锚在第二行行首");
}

// ============================================================================
// 12. 正则替换展开（$1 ${name} $$；普通文本模式 $ 字面）
// ============================================================================

#[test]
fn regex_replacement_expansion() {
    // 分组交换：$2$1
    let (tmp, _paths, _fid) = one_fragment_project("甲乙丙");
    let plan = preview(
        tmp.path(),
        &regex_opts("(甲)(乙)", "$2$1"),
        &ReplaceScope::All,
    )
    .unwrap();
    assert_eq!(plan.matches[0].replaced, "乙甲");
    let refs: Vec<&_> = plan.matches.iter().collect();
    assert_eq!(
        story_studio_lib::replace_engine::apply_matches("甲乙丙", &refs).unwrap(),
        "乙甲丙"
    );

    // 命名分组：${name}
    let (tmp, _paths, _fid) = one_fragment_project("林风到了");
    let plan = preview(
        tmp.path(),
        &regex_opts("(?<name>林)风", "${name}家"),
        &ReplaceScope::All,
    )
    .unwrap();
    assert_eq!(plan.matches[0].replaced, "林家");

    // $$ 转义成一个 $
    let (tmp, _paths, _fid) = one_fragment_project("甲乙");
    let plan = preview(tmp.path(), &regex_opts("甲", "$$"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.matches[0].replaced, "$");

    // 普通文本模式：$1 原样保留，不展开
    let (tmp, _paths, _fid) = one_fragment_project("甲乙");
    let plan = preview(tmp.path(), &opts("甲", "$1"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.matches[0].replaced, "$1");
}

// ============================================================================
// 13. 范围：All / 卷（含未分卷）/ 章 / 场景；非法范围报 Config
// ============================================================================

#[test]
fn scope_limits_scanning() {
    let (tmp, paths) = setup();
    let mut scene_ids = Vec::new();
    for title in ["第一章", "第二章", "第三章"] {
        let ch = mutations::create_chapter(&paths, title).unwrap();
        let sc = mutations::create_scene(&paths, &ch, &format!("{title}的场景"), None).unwrap();
        mutations::create_fragment(&paths, &sc, "目标在这里。").unwrap();
        scene_ids.push(sc);
    }
    // 卷：第一卷 = ch_01，第二卷 = ch_02，ch_03 不登记（未分卷，order 0）
    std::fs::write(
        paths.outline_toml(),
        "[[volumes]]\nname = \"第一卷\"\n\n[[volumes]]\nname = \"第二卷\"\n",
    )
    .unwrap();
    std::fs::write(
        paths.chapters_toml(),
        "[[chapters]]\nchapter_id = \"ch_01\"\ntitle = \"第一章\"\nvolume_order = 1\n\n[[chapters]]\nchapter_id = \"ch_02\"\ntitle = \"第二章\"\nvolume_order = 2\n",
    )
    .unwrap();

    let q = opts("目标", "改写");

    // All：三章全扫
    let plan = preview(tmp.path(), &q, &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.matched_fragments, 3);
    assert_eq!(plan.summary.chapters, 3);
    assert_eq!(plan.summary.scenes, 3);
    assert_eq!(
        plan.summary.volumes, 3,
        "卷 1、卷 2、未分卷（order 0）各算一个"
    );

    // 章：只扫 ch_02；章号仍是全书阅读序的 2（不受范围收窄影响）
    let plan = preview(
        tmp.path(),
        &q,
        &ReplaceScope::Chapter { id: "ch_02".into() },
    )
    .unwrap();
    assert_eq!(plan.summary.matched_fragments, 1);
    assert_eq!(plan.summary.total_matches, 1);
    assert_eq!(plan.fragments[0].chapter_id, "ch_02");
    assert_eq!(plan.fragments[0].chapter_no, 2);
    assert_eq!(plan.fragments[0].volume_order, 2);
    assert_eq!(plan.fragments[0].volume_name.as_deref(), Some("第二卷"));

    // 场景：只扫第三章那一场；卷未登记 → 未分卷（order 0、无卷名）
    let plan = preview(
        tmp.path(),
        &q,
        &ReplaceScope::Scene {
            id: scene_ids[2].clone(),
        },
    )
    .unwrap();
    assert_eq!(plan.summary.matched_fragments, 1);
    assert_eq!(plan.fragments[0].chapter_id, "ch_03");
    assert_eq!(plan.fragments[0].volume_order, 0);
    assert_eq!(plan.fragments[0].volume_name, None);

    // 卷：只扫该卷的章；order 0 = 未分卷
    let plan = preview(tmp.path(), &q, &ReplaceScope::Volume { order: 1 }).unwrap();
    assert_eq!(plan.summary.matched_fragments, 1);
    assert_eq!(plan.fragments[0].chapter_id, "ch_01");
    assert_eq!(plan.fragments[0].volume_name.as_deref(), Some("第一卷"));
    let plan = preview(tmp.path(), &q, &ReplaceScope::Volume { order: 0 }).unwrap();
    assert_eq!(plan.summary.matched_fragments, 1);
    assert_eq!(plan.fragments[0].chapter_id, "ch_03");

    // 非法范围：章 / 场景 / 卷不存在 → Config，消息面向用户
    let msg = expect_config(preview(
        tmp.path(),
        &q,
        &ReplaceScope::Chapter { id: "ch_99".into() },
    ));
    assert!(msg.contains("章节不存在"), "msg={msg}");
    let msg = expect_config(preview(
        tmp.path(),
        &q,
        &ReplaceScope::Scene { id: "sc_99".into() },
    ));
    assert!(msg.contains("场景不存在"), "msg={msg}");
    let msg = expect_config(preview(tmp.path(), &q, &ReplaceScope::Volume { order: 99 }));
    assert!(msg.contains("卷不存在"), "msg={msg}");
}

// ============================================================================
// 14. 无法处理的片段（缺失 / 解析失败 / 无效 ID）与 frontmatter 不参与
// ============================================================================

#[test]
fn unreadable_fragments_are_reported() {
    let (tmp, paths) = setup();
    // 结构里登记一个非法前缀的片段 ID（file_for_id 推导不出路径）
    std::fs::write(
        paths.structure_toml(),
        r#"[book]
id = "b_root"
title = "不可读"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_a"]

[scene.sc_a]
title = "一场"
fragments = ["f_0001", "f_gone", "f_bad", "zz_notanid", "f_front"]
"#,
    )
    .unwrap();
    std::fs::create_dir_all(paths.fragments_dir()).unwrap();
    let write_frag = |id: &str, content: &str| {
        std::fs::write(paths.file_for_id(id).unwrap(), content).unwrap();
    };
    write_frag("f_0001", "---\nid: f_0001\n---\n\n目标正文，目标再来。\n");
    // f_gone：结构里有登记、文件被删
    // f_bad：frontmatter 损坏（无 --- 围栏）
    write_frag("f_bad", "没有 frontmatter 的坏文件");
    // f_front：正文不含自己的 ID，只有 frontmatter 里有
    write_frag("f_front", "---\nid: f_front\n---\n\n干净的正文。\n");

    // 正常片段照常出计划；坏片段逐个进 unreadable 并带原因，不进 matches
    let plan = preview(tmp.path(), &opts("目标", "改写"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 2);
    assert_eq!(plan.fragments.len(), 1);
    assert_eq!(plan.fragments[0].fragment_id, "f_0001");
    assert_eq!(plan.summary.unreadable_fragments, 3);
    let ids: Vec<&str> = plan
        .unreadable
        .iter()
        .map(|u| u.fragment_id.as_str())
        .collect();
    assert_eq!(ids, vec!["f_gone", "f_bad", "zz_notanid"], "按阅读序排列");
    let reasons = plan
        .unreadable
        .iter()
        .map(|u| (u.fragment_id.as_str(), u.reason.as_str()))
        .collect::<Vec<_>>();
    assert!(reasons
        .iter()
        .any(|(id, r)| *id == "f_gone" && r.contains("不存在")));
    assert!(reasons
        .iter()
        .any(|(id, r)| *id == "f_bad" && r.contains("解析失败")));
    assert!(reasons
        .iter()
        .any(|(id, r)| *id == "zz_notanid" && r.contains("无效的片段 ID")));
    // 归属场景 / 章节照常记录
    assert!(plan
        .unreadable
        .iter()
        .all(|u| u.scene_id == "sc_a" && u.chapter_id == "ch_01"));

    // frontmatter 里的 id 不参与匹配：查 "f_front" 零命中；f_front 本身
    // 处理正常（不进 unreadable——unreadable 是「无法处理的片段」清单，
    // 与条件无关，f_gone / f_bad / zz_notanid 每次预览都在）
    let plan = preview(tmp.path(), &opts("f_front", "x"), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 0);
    assert!(plan.fragments.is_empty());
    let ids: Vec<&str> = plan
        .unreadable
        .iter()
        .map(|u| u.fragment_id.as_str())
        .collect();
    assert!(!ids.contains(&"f_front"), "{ids:?}");

    // structure.toml 缺失 → Config
    std::fs::remove_file(paths.structure_toml()).unwrap();
    let msg = expect_config(preview(tmp.path(), &opts("目标", "x"), &ReplaceScope::All));
    assert!(msg.contains("structure.toml"), "msg={msg}");
}

// ============================================================================
// 15. plan_hash 稳定性与 plan_id 唯一性
// ============================================================================

#[test]
fn plan_hash_is_deterministic() {
    let (tmp, paths, _fid) = one_fragment_project("林风来了，林风走了。");
    let o = opts("林风", "阿远");

    // 同项目同内容：不同 plan_id / created_ms 的两次计算，hash 相同，
    // 且除这两个字段外计划完全相等
    let p1 = plan_with_id(tmp.path(), &o, &ReplaceScope::All, "p-test-1", 1_000).unwrap();
    let p2 = plan_with_id(tmp.path(), &o, &ReplaceScope::All, "p-test-2", 2_000).unwrap();
    assert_eq!(p1.plan_hash, p2.plan_hash);
    let mut normalized = p1.clone();
    normalized.plan_id = p2.plan_id.clone();
    normalized.created_ms = p2.created_ms;
    assert_eq!(normalized, p2);

    // 改一个片段正文：指纹变化 → hash 变化
    let frag_path = paths.file_for_id(&p1.fragments[0].fragment_id).unwrap();
    let mut content = std::fs::read_to_string(&frag_path).unwrap();
    content.push_str("林风又笑了。\n");
    std::fs::write(&frag_path, content).unwrap();
    let p3 = plan_with_id(tmp.path(), &o, &ReplaceScope::All, "p-test-3", 3_000).unwrap();
    assert_ne!(p3.plan_hash, p1.plan_hash);
    assert_eq!(p3.summary.total_matches, 3, "新命中也要进计划");

    // 换范围 / 换条件 → hash 变化（结果可能相同，摘要必须区分条件）
    let p_chapter = plan_with_id(
        tmp.path(),
        &o,
        &ReplaceScope::Chapter { id: "ch_01".into() },
        "p-test-4",
        4_000,
    )
    .unwrap();
    assert_ne!(p_chapter.plan_hash, p1.plan_hash);
    let p_other = plan_with_id(
        tmp.path(),
        &opts("林风走了", "没走"),
        &ReplaceScope::All,
        "p-test-5",
        5_000,
    )
    .unwrap();
    assert_ne!(p_other.plan_hash, p1.plan_hash);

    // 项目根变化也体现在计划里（执行时必须一致）
    assert_eq!(p1.project_root, tmp.path().display().to_string());
}

#[test]
fn preview_ids_unique_in_process() {
    let (tmp, _paths, _fid) = one_fragment_project("命中目标一次。");
    let a = preview(tmp.path(), &opts("目标", "改"), &ReplaceScope::All).unwrap();
    let b = preview(tmp.path(), &opts("目标", "改"), &ReplaceScope::All).unwrap();
    assert!(a.plan_id.starts_with("p-"), "{}", a.plan_id);
    assert!(b.plan_id.starts_with("p-"), "{}", b.plan_id);
    assert_ne!(a.plan_id, b.plan_id, "进程内 plan_id 不得重复");
    assert!(b.created_ms >= a.created_ms);
}

// ============================================================================
// 补充（复审缺口）：同一片段挂在两个场景只在首见处处理一次
// ============================================================================

/// 结构脏数据：片段 X（2 处命中）同时挂在场景 A（阅读序在前）与场景 B，
/// 片段 Y（1 处命中）只在 B。不去重会让 X 在 fragments / matches 里出两份、
/// 匹配 ID（`<fid>#<ordinal>`）重复，执行层就会对同一文件处理两次
#[test]
fn duplicate_fragment_processed_once_at_first_scene() {
    let (tmp, paths) = setup();
    std::fs::write(
        paths.structure_toml(),
        r#"[book]
id = "b_root"
title = "重复片段"
chapters = ["ch_01"]

[chapter.ch_01]
title = "第一章"
scenes = ["sc_a", "sc_b"]

[scene.sc_a]
title = "前一场"
fragments = ["f_0001"]

[scene.sc_b]
title = "后一场"
fragments = ["f_0001", "f_0002"]
"#,
    )
    .unwrap();
    std::fs::create_dir_all(paths.fragments_dir()).unwrap();
    std::fs::write(
        paths.file_for_id("f_0001").unwrap(),
        "---\nid: f_0001\n---\n\n目标一次，目标两次。\n",
    )
    .unwrap();
    std::fs::write(
        paths.file_for_id("f_0002").unwrap(),
        "---\nid: f_0002\n---\n\n目标三处。\n",
    )
    .unwrap();

    let plan = preview(tmp.path(), &opts("目标", "改"), &ReplaceScope::All).unwrap();

    // X 只产出一份片段条目，且归首见的场景 A（阅读序在前）；Y 正常在 B
    let x_entries = plan
        .fragments
        .iter()
        .filter(|f| f.fragment_id == "f_0001")
        .count();
    assert_eq!(x_entries, 1, "重复片段不得产出两份片段条目");
    assert_eq!(plan.fragments.len(), 2);
    let x = plan
        .fragments
        .iter()
        .find(|f| f.fragment_id == "f_0001")
        .unwrap();
    assert_eq!(x.scene_id, "sc_a", "必须按首见场景（阅读序在前）归属");
    assert_eq!(x.scene_no, 1);
    assert_eq!(x.match_count, 2);
    let y = plan
        .fragments
        .iter()
        .find(|f| f.fragment_id == "f_0002")
        .unwrap();
    assert_eq!(y.scene_id, "sc_b");
    assert_eq!(y.match_count, 1);

    // 命中按正文算一次（X 2 处 + Y 1 处）；不去重会翻倍成 5
    assert_eq!(plan.summary.matched_fragments, 2);
    assert_eq!(plan.summary.total_matches, 3);
    assert_eq!(plan.matches.len(), 3);

    // 全部匹配 ID 两两不同（id 即 fragment_id#ordinal，去重后不得有重复）
    let ids: Vec<&str> = plan.matches.iter().map(|m| m.id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(ids.len(), sorted.len(), "匹配 ID 不得重复：{ids:?}");
}

// ============================================================================
// 17. 空白只用于判空：查找串的首尾空格参与匹配，不参与判空
// ============================================================================

/// 回归（P1-4）：` cat ` → ` dog `，原文 ` a cat catches a cat.` 只有第一处
/// 带空格包围的「 cat 」命中。把查找串 trim 后再编译会把三处 cat 全部命中，
/// 还会把正文改坏成空格错位的「 a  dog   dog ches a  dog .」
#[test]
fn query_keeps_leading_and_trailing_whitespace() {
    let body = " a cat catches a cat.";
    // create_fragment 会剥掉正文首部空白（strip_leading_frontmatter），
    // 直接覆写片段文件以控制逐字节内容：正文以空格起笔
    let (tmp, paths) = setup();
    let ch = mutations::create_chapter(&paths, "第一章").unwrap();
    let sc = mutations::create_scene(&paths, &ch, "渡口", None).unwrap();
    let fid = mutations::create_fragment(&paths, &sc, "占位").unwrap();
    let content = format!("---\nid: {fid}\n---\n\n{body}");
    std::fs::write(paths.file_for_id(&fid).unwrap(), &content).unwrap();

    // 普通文本：恰好 1 处命中，区间覆盖的原文是 ` cat `（含首尾空格）
    let plan = preview(tmp.path(), &opts(" cat ", " dog "), &ReplaceScope::All).unwrap();
    assert_eq!(plan.summary.total_matches, 1, "首尾空格必须参与匹配");
    let m = &plan.matches[0];
    assert_eq!(m.matched, " cat ");
    assert_eq!(&body[m.start..m.end], " cat ");
    // 替换内容的首尾空格原样保留（本来就没有 trim，钉住这个口径）
    assert_eq!(m.replaced, " dog ");
    let refs: Vec<&_> = plan.matches.iter().collect();
    let applied = story_studio_lib::replace_engine::apply_matches(body, &refs).unwrap();
    assert_eq!(applied, " a dog catches a cat.");

    // 正则模式：首尾空白同样保留，` cat ` 作为正则也只命中那一处
    let plan = preview(
        tmp.path(),
        &regex_opts(" cat ", " dog "),
        &ReplaceScope::All,
    )
    .unwrap();
    assert_eq!(plan.summary.total_matches, 1);
    let m = &plan.matches[0];
    assert_eq!(m.matched, " cat ");
    assert_eq!(&body[m.start..m.end], " cat ");
    let refs: Vec<&_> = plan.matches.iter().collect();
    assert_eq!(
        story_studio_lib::replace_engine::apply_matches(body, &refs).unwrap(),
        " a dog catches a cat."
    );

    // 纯空白查找仍然报「查找内容不能为空」（空白只用于判空，普通文本与正则
    // 两种模式口径一致）
    let msg = expect_config(preview(tmp.path(), &opts("   ", "x"), &ReplaceScope::All));
    assert!(msg.contains("不能为空"), "msg={msg}");
    let msg = expect_config(preview(
        tmp.path(),
        &regex_opts(" \t\n ", "x"),
        &ReplaceScope::All,
    ));
    assert!(msg.contains("不能为空"), "msg={msg}");
}

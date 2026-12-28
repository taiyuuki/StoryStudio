//! HTML Exporter — 导出为单个可离线阅读的 HTML 文件（RFC-0013 §8）
//!
//! 输出是自包含的静态文档：内嵌完整 CSS，无 JavaScript、无外部资源引用，
//! 适合中文长篇小说的浏览器阅读与打印。
//!
//! 文档结构（下游 studio-lib / CLI / 前端依赖的保证）：
//!
//! - `<!DOCTYPE html>` 开头，`<html lang="zh-CN">`，UTF-8 无 BOM，末尾有换行
//! - `<head>`：`meta charset` / `meta viewport` / `<title>`（转义书名，无 Book 节点为
//!   「无题」）/ 恰好一个内嵌 `<style>`
//! - 书名页 `<header class="book-header">` 内 `<h1 class="book-title">`（转义书名）
//! - 目录 `<nav id="toc">`：每个导出章节一条 `<a href="#chapter-N">章节标题文本</a>`，
//!   `include_appendix` 时含 `<a href="#appendix">附录：角色表</a>`；无章节时输出
//!   「（暂无章节）」占位
//! - 每章 `<section class="chapter" id="chapter-N">`（N 为全书序号 `chapter.number`，
//!   绝不由标题派生，重复标题不冲突），内含 `<h2>` 章节标题（文本同
//!   `format_chapter_heading`）与一个回目录链接 `<a class="back-toc" href="#toc">回目录</a>`
//! - 附录 `<section class="appendix" id="appendix">`，标题「附录：角色表」，
//!   角色顺序同 `sorted_characters`（display_name + 别名），无角色时输出「（无角色）」
//! - 空项目输出合法文档（书名「无题」、空目录占位、无章节）；空章节只有标题，
//!   不输出占位正文；正文为空的场景不产生空 `<p>`
//!
//! 正文渲染（手写 Markdown 子集，无新依赖，确定性行为）：
//!
//! - 按行渲染：「一行一段」——空行只是段落分隔不产生元素，其余非空行渲染为块级元素；
//!   行内渲染结果为空的行（如 `[]()`）不产生任何元素，避免空 `<p>`
//! - 行内语法：`***x***` / `___x___` → `<strong><em>`；`**x**` / `__x__` → `<strong>`；
//!   `*x*` / `_x_` → `<em>`；`~~x~~` → `<del>`；`` `x` `` → `<code>`；
//!   `[文字](URL)` → URL 安全时 `<a>`（否则只留文字）；`![替代文字](URL)` → 绝不输出
//!   `<img>`，按链接处理
//! - 安全 URL 白名单：`http:` / `https:` / `mailto:` / `#片段` / 无 scheme 的相对路径；
//!   其余 scheme（含 `javascript:` / `data:` / `vbscript:` / `file:` 以及大小写、空白、
//!   制表符混淆变体）一律视为不安全，只输出链接文字；URL 写入属性值前整体转义
//! - 行首 `#{1,6} ` 标题降级为 `<p class="body-heading"><strong>标题文字</strong></p>`
//!   （标题文字同样走行内渲染，嵌套在外层 strong 内），不产生 h1/h2/h3
//!   （书名 h1 / 章节 h2 / 场景 h3 的层级不被正文破坏）
//! - 分隔线（3 个以上 `-` / `*` / `_`，可含空格）→ `<hr>`；场景分隔用
//!   `<hr class="scene-break">`
//! - 围栏代码块、引用块、列表等不实现，遇到时按普通文字段落转义显示；
//!   任何原始 HTML 一律按文字转义，绝不透传
//! - 章节标题、场景标题、目录条目、书名、角色名等标题类文本按纯文本转义，
//!   不做行内 Markdown 渲染
//!
//! 选项语义与 Markdown / TXT 导出一致：`scope`（章节编号仍用全书序号）、
//! `include_appendix`、`scene_titles`、`chapter_numbering`；`anchor_handling` 恒为剥离
//! （`collect_manuscript` 已剥离，`Keep` 全格式均未实现）；`paragraph_indent` 仅 TXT
//! 生效，HTML 的段首缩进由内嵌 CSS `text-indent: 2em` 负责。
//!
//! 生成结果确定：同一 IR + 同一选项两次导出逐字节一致（无时间戳、无随机数、
//! 不依赖 HashMap 迭代顺序）。

use story_ir::StoryIR;

use crate::manuscript::{
    collect_manuscript, format_chapter_heading, sorted_characters, ChapterText,
};
use crate::{ExportError, ExportFormat, ExportOptions, ExportOutput, ExportScope, Exporter};

// ============================================================================
// 内嵌样式（静态 CSS：无 @import、无 url()、无远程资源引用、无 JavaScript）
// ============================================================================

/// 内嵌 `<style>` 内容。变量在暗色模式与打印样式中分别重定义，
/// `@media print` 位于最后以保证打印时白底黑字正确覆盖暗色变量。
const CSS: &str = r#":root {
  --paper: #ffffff;
  --ink: #1c1c1c;
  --muted: #595959;
  --rule: #c9c9c9;
  --link: #1a4d8f;
}
@media (prefers-color-scheme: dark) {
  :root {
    --paper: #171717;
    --ink: #d6d2cb;
    --muted: #97918a;
    --rule: #3d3d3d;
    --link: #7fb4e6;
  }
}
* {
  box-sizing: border-box;
}
body {
  margin: 0;
  padding: 2.5rem 1.25rem 4rem;
  background: var(--paper);
  color: var(--ink);
  font-family: "Noto Serif CJK SC", "Source Han Serif SC", "Songti SC", "STSong", "SimSun", "PingFang SC", "Microsoft YaHei", serif;
  font-size: 17px;
  line-height: 1.9;
}
header.book-header,
nav#toc,
main.book-body {
  max-width: 38em;
  margin-left: auto;
  margin-right: auto;
}
h1.book-title {
  font-size: 1.8em;
  line-height: 1.4;
  text-align: center;
  margin: 2.5rem 0 2rem;
  overflow-wrap: anywhere;
}
nav#toc {
  border: 1px solid var(--rule);
  border-radius: 6px;
  padding: 1.25rem 1.5rem;
  margin-bottom: 3rem;
}
p.toc-heading {
  text-align: center;
  font-size: 1.1em;
  margin: 0 0 1em;
  overflow-wrap: anywhere;
  text-indent: 0;
}
ol.toc-list {
  list-style: none;
  margin: 0;
  padding: 0;
  columns: 2;
  column-gap: 3em;
}
ol.toc-list li {
  break-inside: avoid;
  margin: 0.2em 0;
  overflow-wrap: anywhere;
}
ol.toc-list a {
  color: inherit;
  text-decoration: none;
}
ol.toc-list a:hover {
  text-decoration: underline;
}
li.toc-empty {
  color: var(--muted);
}
section.chapter > h2 {
  font-size: 1.35em;
  line-height: 1.5;
  margin: 3rem 0 0.75rem;
  overflow-wrap: anywhere;
  break-after: avoid;
}
a.back-toc {
  display: inline-block;
  font-size: 0.8em;
  color: var(--muted);
  text-decoration: none;
  border: 1px solid var(--rule);
  border-radius: 4px;
  padding: 0.15em 0.8em;
  margin: 0 0 1.25rem;
}
h3.scene-title {
  font-size: 1.08em;
  font-weight: 600;
  color: var(--muted);
  margin: 2.25rem 0 1rem;
  overflow-wrap: anywhere;
  break-after: avoid;
}
p {
  margin: 0 0 0.85em;
  text-indent: 2em;
}
p.body-heading {
  text-indent: 0;
  font-size: 1.08em;
  margin: 1.75em 0 0.85em;
  overflow-wrap: anywhere;
  break-after: avoid;
}
main.book-body p a {
  color: var(--link);
  text-decoration: underline;
}
hr {
  border: none;
  border-top: 1px solid var(--rule);
  width: 42%;
  margin: 2.25em auto;
}
code {
  font-family: ui-monospace, Menlo, Consolas, "Courier New", monospace;
  font-size: 0.9em;
  background: rgba(127, 127, 127, 0.16);
  padding: 0.1em 0.35em;
  border-radius: 3px;
}
section.appendix {
  margin-top: 4rem;
  border-top: 1px solid var(--rule);
  padding-top: 1.5rem;
}
h2.appendix-title {
  font-size: 1.25em;
  margin: 0 0 1rem;
  overflow-wrap: anywhere;
  break-after: avoid;
}
ul.character-list {
  list-style: none;
  margin: 0;
  padding: 0;
}
ul.character-list li {
  margin: 0.3em 0;
  overflow-wrap: anywhere;
}
p.appendix-empty {
  text-indent: 0;
  color: var(--muted);
}
@media (max-width: 600px) {
  body {
    padding: 1.25rem 0.9rem 3rem;
    font-size: 16px;
  }
  ol.toc-list {
    columns: 1;
  }
  nav#toc {
    padding: 1rem 1.1rem;
  }
}
@media print {
  :root {
    --paper: #ffffff;
    --ink: #000000;
    --muted: #444444;
    --rule: #888888;
  }
  body {
    padding: 0;
    font-size: 12pt;
  }
  a,
  main.book-body p a {
    text-decoration: none;
    color: inherit;
  }
  a.back-toc {
    display: none;
  }
  nav#toc {
    break-after: page;
  }
  section.chapter,
  section.appendix {
    break-before: page;
  }
  main > section:first-of-type {
    break-before: auto;
  }
  h1,
  h2,
  h3,
  p.body-heading {
    break-after: avoid;
  }
  @page {
    margin: 2.2cm 2cm;
  }
}
"#;

// ============================================================================
// HtmlExporter
// ============================================================================

#[derive(Debug)]
pub struct HtmlExporter;

impl HtmlExporter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for HtmlExporter {
    fn default() -> Self {
        Self::new()
    }
}

impl Exporter for HtmlExporter {
    fn format(&self) -> ExportFormat {
        ExportFormat::Html
    }

    fn export(&self, ir: &StoryIR, options: &ExportOptions) -> Result<ExportOutput, ExportError> {
        let manuscript = collect_manuscript(ir);

        // 范围过滤一次，目录与正文共用，保证顺序一致
        let chapters: Vec<&ChapterText> = manuscript
            .chapters
            .iter()
            .filter(|c| in_scope(c, options))
            .collect();

        let mut doc = String::with_capacity(CSS.len() + 4096);

        // ---- 文档头 ----
        doc.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n");
        doc.push_str("<meta charset=\"utf-8\">\n");
        doc.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
        doc.push_str("<title>");
        push_escaped(&mut doc, &manuscript.book_title);
        doc.push_str("</title>\n");
        doc.push_str("<style>\n");
        doc.push_str(CSS);
        doc.push_str("</style>\n");
        doc.push_str("</head>\n<body>\n");

        // ---- 书名页 ----
        doc.push_str("<header class=\"book-header\">\n<h1 class=\"book-title\">");
        push_escaped(&mut doc, &manuscript.book_title);
        doc.push_str("</h1>\n</header>\n");

        // ---- 目录 ----
        doc.push_str(
            "<nav id=\"toc\">\n<p class=\"toc-heading\">目录</p>\n<ol class=\"toc-list\">\n",
        );
        if chapters.is_empty() {
            doc.push_str("<li class=\"toc-empty\">（暂无章节）</li>\n");
        }
        for chapter in &chapters {
            doc.push_str(&format!("<li><a href=\"#chapter-{}\">", chapter.number));
            push_escaped(&mut doc, &format_chapter_heading(chapter, options));
            doc.push_str("</a></li>\n");
        }
        if options.include_appendix {
            doc.push_str(
                "<li class=\"toc-appendix\"><a href=\"#appendix\">附录：角色表</a></li>\n",
            );
        }
        doc.push_str("</ol>\n</nav>\n");

        // ---- 正文 ----
        doc.push_str("<main class=\"book-body\">\n");
        for chapter in &chapters {
            doc.push_str(&format!(
                "<section class=\"chapter\" id=\"chapter-{}\">\n",
                chapter.number
            ));
            doc.push_str("<h2>");
            push_escaped(&mut doc, &format_chapter_heading(chapter, options));
            doc.push_str("</h2>\n");
            doc.push_str("<a class=\"back-toc\" href=\"#toc\">回目录</a>\n");

            for (i, scene) in chapter.scenes.iter().enumerate() {
                // 场景之间加分隔线（不带场景标题时，与 MD/TXT 的 --- 一致）
                if i > 0 && !options.scene_titles {
                    doc.push_str("<hr class=\"scene-break\">\n");
                }

                // 场景标题（可选，仅非空标题）
                if options.scene_titles {
                    if let Some(title) = scene.title.as_deref().filter(|t| !t.trim().is_empty()) {
                        doc.push_str("<h3 class=\"scene-title\">");
                        push_escaped(&mut doc, title);
                        doc.push_str("</h3>\n");
                    }
                }

                render_body(&scene.body, &mut doc);
            }
            doc.push_str("</section>\n");
        }

        // ---- 附录（角色表）----
        if options.include_appendix {
            doc.push_str("<section class=\"appendix\" id=\"appendix\">\n");
            doc.push_str("<h2 class=\"appendix-title\">附录：角色表</h2>\n");
            let characters = sorted_characters(ir);
            if characters.is_empty() {
                doc.push_str("<p class=\"appendix-empty\">（无角色）</p>\n");
            } else {
                doc.push_str("<ul class=\"character-list\">\n");
                for character in characters {
                    doc.push_str("<li class=\"character\"><strong class=\"character-name\">");
                    push_escaped(&mut doc, &character.display_name);
                    doc.push_str("</strong>");
                    if !character.aliases.is_empty() {
                        doc.push('（');
                        for (i, alias) in character.aliases.iter().enumerate() {
                            if i > 0 {
                                doc.push('、');
                            }
                            push_escaped(&mut doc, alias);
                        }
                        doc.push('）');
                    }
                    doc.push_str("</li>\n");
                }
                doc.push_str("</ul>\n");
            }
            doc.push_str("</section>\n");
        }

        doc.push_str("</main>\n</body>\n</html>\n");

        Ok(ExportOutput {
            content: doc,
            filename: "manuscript.html".to_string(),
        })
    }
}

/// 章节是否在导出范围内（与 Markdown / TXT 一致）
fn in_scope(chapter: &ChapterText, options: &ExportOptions) -> bool {
    match &options.scope {
        ExportScope::All => true,
        ExportScope::Chapters(ids) => ids.iter().any(|id| id == chapter.id.as_str()),
    }
}

// ============================================================================
// HTML 转义
// ============================================================================

/// 将文本按 HTML 语义转义后写入 `out`：`& < > " '` 分别转为对应实体。
/// 用于所有文本节点与属性值（属性值整体转义，保证引号不能截断属性）。
fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

// ============================================================================
// 安全 URL
// ============================================================================

/// 白名单式判定 URL 是否可写入 `href` 属性。
///
/// 仅允许 `http:` / `https:` / `mailto:` / `#片段` / 无 scheme 的相对路径。
/// scheme 识别先去除前后空白，再取第一个 `/ ? #` 之前的部分；
/// 其中的空白与控制字符剔除后小写化（防御 `java\tscript:` 大小写/空白混淆），
/// 命中白名单才安全，其余一律不安全（含 `javascript:` / `data:` / `vbscript:` / `file:`）。
fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    // scheme 只可能出现在第一个路径类分隔符之前
    let head_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
    let head = &trimmed[..head_end];
    let Some(colon) = head.find(':') else {
        // 无 scheme → 相对路径 / 片段
        return true;
    };
    let scheme: String = head[..colon]
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(scheme.as_str(), "http" | "https" | "mailto")
}

// ============================================================================
// 块级渲染（按行）
// ============================================================================

/// 渲染场景正文：非空行渲染为块级元素，仅空白的行只是段落分隔。
/// 行内渲染结果为空的行（如 `[]()`）不产生任何元素，避免空 `<p>`。
fn render_body(body: &str, out: &mut String) {
    for line in body.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if is_horizontal_rule(line) {
            out.push_str("<hr>\n");
            continue;
        }
        if let Some(heading) = line_heading_text(line) {
            // Markdown 标题降级：不产生 h1/h2/h3，保持文档层级由书名/章节/场景持有。
            // 标题文字同样走行内渲染（嵌套在外层 strong 内），与段落行为一致。
            let mut rendered = String::new();
            render_inline(heading.trim(), &mut rendered);
            if !rendered.is_empty() {
                out.push_str("<p class=\"body-heading\"><strong>");
                out.push_str(&rendered);
                out.push_str("</strong></p>\n");
            }
            continue;
        }
        let mut rendered = String::new();
        render_inline(line, &mut rendered);
        if rendered.is_empty() {
            continue;
        }
        out.push_str("<p>");
        out.push_str(&rendered);
        out.push_str("</p>\n");
    }
}

/// 行首 `#{1,6} ` → 标题文字（降级渲染为 body-heading）。
/// `#` 后无空格、`#` 超过 6 个时不是标题，按普通段落处理。
fn line_heading_text(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') {
            return Some(rest);
        }
    }
    None
}

/// 分隔线：仅由 3 个以上 `-` / `*` / `_`（可含空格）组成的行。
fn is_horizontal_rule(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    let mut marks = 0usize;
    for c in t.chars() {
        match c {
            '-' | '*' | '_' => marks += 1,
            ' ' | '\t' => {}
            _ => return false,
        }
    }
    marks >= 3
}

// ============================================================================
// 行内渲染（Markdown 子集 → HTML）
// ============================================================================

/// 行内 Markdown 子集渲染：文本转义，识别强调 / 删除线 / 行内代码 / 链接 / 图片。
/// 遵循 flanking 规则（开标记后、闭标记前不能是空白），`2 * 3 * 4 = 24`
/// 这类算式不会误伤；不成对的标记原样（转义后）保留。
fn render_inline(text: &str, out: &mut String) {
    let chars: Vec<char> = text.chars().collect();
    render_inline_chars(&chars, out);
}

fn render_inline_chars(chars: &[char], out: &mut String) {
    let mut i = 0;
    while i < chars.len() {
        // 图片 ![alt](url)：绝不输出 <img>（离线单文件、不自动加载外部资源），
        // 按链接处理：替代文字作链接文字，URL 不安全则只留文字
        if chars[i] == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some((text_end, url_start, url_end, link_end)) = split_link_at(chars, i + 1) {
                let alt: String = chars[i + 2..text_end].iter().collect();
                let url: String = chars[url_start..url_end].iter().collect();
                render_link(out, &alt, &url);
                i = link_end;
                continue;
            }
        }

        // 链接 [text](url)
        if chars[i] == '[' {
            if let Some((text_end, url_start, url_end, link_end)) = split_link_at(chars, i) {
                let label: String = chars[i + 1..text_end].iter().collect();
                let url: String = chars[url_start..url_end].iter().collect();
                render_link(out, &label, &url);
                i = link_end;
                continue;
            }
        }

        // 成对包裹标记：***x*** / ___x___ / **x** / __x__ / *x* / _x_ / ~~x~~ / `x`
        // （三字符标记优先于双字符，避免 ***粗斜体*** 被拆成 *<strong>…</strong>*）
        if let Some(marker) = opening_marker(chars, i) {
            let mlen = marker.chars().count();
            // `_` 系标记的 intraword 保护（借鉴 CommonMark）：
            // 开标记前不能紧跟 ASCII 字母/数字，避免 some_var_name 之类被误伤；
            // 汉字不触发保护，`__粗体__下文` 这类中文写法正常工作
            let guard = marker.contains('_');
            let open_ok = !guard || i == 0 || !chars[i - 1].is_ascii_alphanumeric();
            // flanking：开标记后不能是空白
            if open_ok && chars.get(i + mlen).is_some_and(|c| !c.is_whitespace()) {
                if let Some(close) = find_closing_marker(chars, i + mlen, marker, guard) {
                    // 标签由外到内嵌套输出（三连 = strong 包 em）
                    let tags: &[&str] = match marker {
                        "***" | "___" => &["strong", "em"],
                        "**" | "__" => &["strong"],
                        "*" | "_" => &["em"],
                        "~~" => &["del"],
                        "`" => &["code"],
                        _ => unreachable!("未知标记"),
                    };
                    for tag in tags {
                        out.push('<');
                        out.push_str(tag);
                        out.push('>');
                    }
                    if marker == "`" {
                        // 行内代码：内容纯转义，不递归渲染行内语法
                        let inner: String = chars[i + mlen..close].iter().collect();
                        push_escaped(out, &inner);
                    } else {
                        render_inline_chars(&chars[i + mlen..close], out);
                    }
                    for tag in tags.iter().rev() {
                        out.push_str("</");
                        out.push_str(tag);
                        out.push('>');
                    }
                    i = close + mlen;
                    continue;
                }
            }
        }

        // 普通字符：转义输出（原始 HTML 只作文字显示）
        match chars[i] {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
        i += 1;
    }
}

/// 输出链接（文字 + URL）。URL 安全时输出 `<a href="URL" rel="noopener noreferrer">文字</a>`
/// （URL 与文字均转义；文字内可再含强调，递归渲染）；
/// URL 不安全时只输出文字。
fn render_link(out: &mut String, label: &str, url: &str) {
    let label_chars: Vec<char> = label.chars().collect();
    if is_safe_url(url) {
        out.push_str("<a href=\"");
        push_escaped(out, url.trim());
        out.push_str("\" rel=\"noopener noreferrer\">");
        render_inline_chars(&label_chars, out);
        out.push_str("</a>");
    } else {
        render_inline_chars(&label_chars, out);
    }
}

/// 解析位置 `i` 处（`chars[i] == '['`）的 `[text](url)`。
/// 返回 `(text 结束下标, url 起始下标, url 结束下标, 整个链接结束下标)`。
///
/// url 按**括号配平**截取（CommonMark 语义，允许目标含配对括号如
/// `https://e.com/wiki/A_(b)`）：从 `(` 起深度为 1，遇 `(` 加一、遇 `)` 减一，
/// 深度回到 0 的那个 `)` 才是链接结束；扫描到行尾仍未配平则整段不是链接
/// （调用方按普通文字转义处理，不留孤立括号）。
fn split_link_at(chars: &[char], i: usize) -> Option<(usize, usize, usize, usize)> {
    let text_end = chars[i + 1..].iter().position(|&c| c == ']')? + i + 1;
    if chars.get(text_end + 1) != Some(&'(') {
        return None;
    }
    let url_start = text_end + 2;
    let mut depth = 1usize;
    let mut url_end = None;
    for (offset, &c) in chars[url_start..].iter().enumerate() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    url_end = Some(url_start + offset);
                    break;
                }
            }
            _ => {}
        }
    }
    let url_end = url_end?;
    Some((text_end, url_start, url_end, url_end + 1))
}

/// 位置 `i` 处的成对包裹标记（长标记优先：三字符先于双字符，双字符先于单字符，
/// 避免 `***` 被当成 `**`、`**` 被当成两个 `*`）
fn opening_marker(chars: &[char], i: usize) -> Option<&'static str> {
    const MARKERS: [&str; 8] = ["***", "___", "**", "__", "~~", "*", "_", "`"];
    MARKERS
        .iter()
        .find(|m| {
            let mc: Vec<char> = m.chars().collect();
            chars[i..].starts_with(&mc)
        })
        .copied()
}

/// 从 `from` 开始查找闭标记。
/// - flanking：闭标记前不能是空白
/// - `intraword_guard`（`_` 系标记）：闭标记后不能紧跟 ASCII 字母/数字
fn find_closing_marker(
    chars: &[char],
    from: usize,
    marker: &str,
    intraword_guard: bool,
) -> Option<usize> {
    let mc: Vec<char> = marker.chars().collect();
    let mut i = from;
    while i + mc.len() <= chars.len() {
        if chars[i..].starts_with(&mc)
            && !chars[i - 1].is_whitespace()
            && !(intraword_guard
                && chars
                    .get(i + mc.len())
                    .is_some_and(|c| c.is_ascii_alphanumeric()))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AnchorHandling;
    use story_ir::*;

    /// 测试用整体转义（实现层只经 `push_escaped` 写入，不单独分配）
    fn escape_html(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        push_escaped(&mut out, text);
        out
    }

    // -----------------------------------------------------------------------
    // IR 构造辅助
    // -----------------------------------------------------------------------

    fn add_book(ir: &mut StoryIR, id: &str, title: &str) {
        ir.document.insert(DocNode::Book(BookNode {
            id: StableId::new_unchecked(id),
            title: title.to_string(),
            symbol: None,
        }));
    }

    fn put_chapter(ir: &mut StoryIR, id: &str, title: &str) {
        ir.document.insert(DocNode::Chapter(ChapterNode {
            id: StableId::new_unchecked(id),
            title: title.to_string(),
            symbol: None,
            prev: None,
            next: None,
            story_time_span: None,
        }));
    }

    fn put_scene(
        ir: &mut StoryIR,
        id: &str,
        chapter_id: &str,
        title: Option<&str>,
        texts: &[&str],
    ) {
        ir.document.insert(DocNode::Scene(SceneNode {
            id: StableId::new_unchecked(id),
            chapter: StableId::new_unchecked(chapter_id),
            title: title.map(|t| t.to_string()),
            symbol: None,
            prev: None,
            next: None,
            pov: None,
            story_time_anchor: None,
            story_time_gap: None,
            story_time: None,
            mood: None,
            function: None,
            summary: None,
        }));
        let frag_ids: Vec<StableId> = texts
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let fid = format!("{id}_f{i}");
                ir.document.insert(DocNode::Fragment(FragmentNode {
                    id: StableId::new_unchecked(&fid),
                    scene: Some(StableId::new_unchecked(id)),
                    prev: None,
                    next: None,
                    text: (*text).to_string(),
                    anchors: vec![],
                }));
                StableId::new_unchecked(&fid)
            })
            .collect();
        ir.document
            .set_children(StableId::new_unchecked(id), frag_ids);
    }

    fn set_children(ir: &mut StoryIR, parent: &str, children: &[&str]) {
        ir.document.set_children(
            StableId::new_unchecked(parent),
            children
                .iter()
                .map(|c| StableId::new_unchecked(*c))
                .collect(),
        );
    }

    fn add_character(ir: &mut StoryIR, id: &str, name: &str, aliases: &[&str]) {
        ir.semantic.insert(SemanticNode::Character(CharacterNode {
            id: StableId::new_unchecked(id),
            symbol: None,
            display_name: name.to_string(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            name_concealed: false,
            attributes: Default::default(),
        }));
    }

    /// 单章单场景（与 markdown.rs / txt.rs 的夹具同构）
    fn make_test_ir() -> StoryIR {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "雨夜行");
        put_chapter(&mut ir, "ch_01", "雨夜");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            Some("渡口"),
            &["林风推开门。\n雨水顺着发梢滴落。"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);
        add_character(&mut ir, "c_001", "林风", &["林少侠"]);
        ir
    }

    /// 两章、各一章场景（第二章场景无标题）
    fn make_two_chapter_ir() -> StoryIR {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "雨夜行");
        put_chapter(&mut ir, "ch_01", "雨夜");
        put_chapter(&mut ir, "ch_02", "晴天");
        set_children(&mut ir, "b_001", &["ch_01", "ch_02"]);
        put_scene(&mut ir, "sc_01", "ch_01", Some("渡口"), &["林风推开门。"]);
        put_scene(&mut ir, "sc_02", "ch_02", None, &["次日清晨，雨停了。"]);
        set_children(&mut ir, "ch_01", &["sc_01"]);
        set_children(&mut ir, "ch_02", &["sc_02"]);
        ir
    }

    /// 单章三场景（测场景分隔线数量）
    fn make_three_scene_ir() -> StoryIR {
        let mut ir = make_test_ir();
        put_scene(
            &mut ir,
            "sc_02",
            "ch_01",
            Some("客栈"),
            &["听雨客栈的二楼临窗。"],
        );
        put_scene(&mut ir, "sc_03", "ch_01", None, &["三更时分，梆子响过。"]);
        set_children(&mut ir, "ch_01", &["sc_01", "sc_02", "sc_03"]);
        ir
    }

    fn export_default(ir: &StoryIR) -> crate::ExportOutput {
        HtmlExporter::new()
            .export(ir, &ExportOptions::default())
            .unwrap()
    }

    // -----------------------------------------------------------------------
    // 检查辅助
    // -----------------------------------------------------------------------

    /// 提取内嵌 `<style>` 段（含起始标签，不含结束标签）
    fn style_section(html: &str) -> &str {
        let start = html.find("<style>").expect("缺少 <style>");
        let end = html.find("</style>").expect("缺少 </style>");
        &html[start..end]
    }

    /// 收集文档中所有 `id="..."` 值（CSS 内无 `id="` 字样，不会误收集）
    fn collect_ids(html: &str) -> Vec<&str> {
        let mut ids = Vec::new();
        let mut rest = html;
        while let Some(pos) = rest.find("id=\"") {
            let after = &rest[pos + 4..];
            let end = after.find('"').expect("id 属性未闭合");
            ids.push(&after[..end]);
            rest = &after[end + 1..];
        }
        ids
    }

    /// 断言每个 `href="#target"` 都存在对应的 `id="target"`
    fn assert_anchor_targets_exist(html: &str) {
        let mut rest = html;
        while let Some(pos) = rest.find("href=\"#") {
            let after = &rest[pos + 6..];
            let end = after.find('"').expect("href 属性未闭合");
            let target = &after[1..end];
            assert!(
                html.contains(&format!("id=\"{target}\"")),
                "缺少锚点目标: #{target}"
            );
            rest = &after[end + 1..];
        }
    }

    // -----------------------------------------------------------------------
    // 1. 基本结构
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_basic_structure() {
        let ir = make_test_ir();
        let output = export_default(&ir);
        let html = &output.content;

        assert!(html.starts_with("<!DOCTYPE html>\n"), "必须以 DOCTYPE 开头");
        assert!(html.contains("<html lang=\"zh-CN\">"));
        assert!(html.contains("<meta charset=\"utf-8\">"));
        assert!(html
            .contains("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">"));
        assert!(html.contains("<title>雨夜行</title>"));
        // 恰好一个内嵌 <style>
        assert_eq!(html.matches("<style>").count(), 1);
        assert_eq!(html.matches("</style>").count(), 1);
        // 目录
        assert!(html.contains("<nav id=\"toc\">"));
        assert!(html.contains("<a href=\"#chapter-1\">雨夜</a>"));
        // 章节
        assert!(html.contains("<section class=\"chapter\" id=\"chapter-1\">"));
        assert!(html.contains("<h2>雨夜</h2>"));
        assert!(html.contains("<a class=\"back-toc\" href=\"#toc\">回目录</a>"));
        // 正文
        assert!(html.contains("<p>林风推开门。</p>"));
        assert!(html.contains("<p>雨水顺着发梢滴落。</p>"));
        // 文件名与末尾换行
        assert_eq!(output.filename, "manuscript.html");
        assert!(html.ends_with("</html>\n"));
        // 所有锚点可跳转
        assert_anchor_targets_exist(html);
    }

    // -----------------------------------------------------------------------
    // 2. 中文及特殊字符转义
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_escapes_special_characters() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "书名&测试<b>「加粗」</b>");
        put_chapter(&mut ir, "ch_01", "章节&标题'引号\"测试");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["他说：& < > \" ' 「」——……"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 书名在 <title> 与 <h1> 中转义
        assert!(html.contains("<title>书名&amp;测试&lt;b&gt;「加粗」&lt;/b&gt;</title>"));
        assert!(
            html.contains("<h1 class=\"book-title\">书名&amp;测试&lt;b&gt;「加粗」&lt;/b&gt;</h1>")
        );
        // 章节标题转义（含单引号 → &#39;、双引号 → &quot;）
        assert!(html.contains("<h2>章节&amp;标题&#39;引号&quot;测试</h2>"));
        // 正文转义，全角标点与破折号原样
        assert!(html.contains("<p>他说：&amp; &lt; &gt; &quot; &#39; 「」——……</p>"));
        // 不存在裸的 & < >（标签自身的 <> 除外，此处验证正文中无未转义 &）
        assert!(!html.contains("&测试</title>"));
    }

    // -----------------------------------------------------------------------
    // 3. 多章多场景顺序与锚点
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_multi_chapter_order_and_anchors() {
        let mut ir = make_two_chapter_ir();
        // 第三章带两个场景
        put_chapter(&mut ir, "ch_03", "归途");
        set_children(&mut ir, "b_001", &["ch_01", "ch_02", "ch_03"]);
        put_scene(&mut ir, "sc_03", "ch_03", Some("渡口"), &["他回到渡口。"]);
        put_scene(&mut ir, "sc_04", "ch_03", Some("夜谈"), &["灯下对坐。"]);
        set_children(&mut ir, "ch_03", &["sc_03", "sc_04"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 章节顺序：chapter-1 → chapter-2 → chapter-3
        let pos1 = html.find("id=\"chapter-1\"").unwrap();
        let pos2 = html.find("id=\"chapter-2\"").unwrap();
        let pos3 = html.find("id=\"chapter-3\"").unwrap();
        assert!(pos1 < pos2 && pos2 < pos3);

        // 正文顺序与 IR 一致
        assert!(html.contains("<p>林风推开门。</p>"));
        assert!(html.contains("<p>次日清晨，雨停了。</p>"));
        assert!(html.contains("<p>他回到渡口。</p>"));
        assert!(html.contains("<p>灯下对坐。</p>"));
        let body_pos = html.find("class=\"book-body\"").unwrap();
        assert!(
            html[body_pos..].find("林风推开门").unwrap()
                < html[body_pos..].find("次日清晨").unwrap()
        );

        // 目录条目顺序与章节一致
        let toc = &html[html.find("<nav id=\"toc\">").unwrap()..html.find("</nav>").unwrap()];
        let t1 = toc.find("href=\"#chapter-1\"").unwrap();
        let t2 = toc.find("href=\"#chapter-2\"").unwrap();
        let t3 = toc.find("href=\"#chapter-3\"").unwrap();
        assert!(t1 < t2 && t2 < t3);

        // 每个 href="#chapter-N" 都有对应 id
        assert_anchor_targets_exist(html);
        // 全文 id 无重复
        let ids = collect_ids(html);
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "存在重复 id: {ids:?}");
    }

    // -----------------------------------------------------------------------
    // 4. 空项目 / 空章节
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_empty_project() {
        let ir = StoryIR::new();
        let output = export_default(&ir);
        let html = &output.content;

        // 合法文档
        assert!(html.starts_with("<!DOCTYPE html>\n"));
        assert!(html.ends_with("</html>\n"));
        // 书名「无题」
        assert!(html.contains("<title>无题</title>"));
        assert!(html.contains("<h1 class=\"book-title\">无题</h1>"));
        // 无章节
        assert!(!html.contains("class=\"chapter\""));
        // 目录占位
        assert!(html.contains("（暂无章节）"));
        assert_anchor_targets_exist(html);
    }

    #[test]
    fn export_html_empty_project_with_appendix_placeholder() {
        let ir = StoryIR::new();
        let options = ExportOptions {
            include_appendix: true,
            ..Default::default()
        };
        let output = HtmlExporter::new().export(&ir, &options).unwrap();

        // 目录含附录链接，附录 section 输出「（无角色）」占位
        assert!(output
            .content
            .contains("<a href=\"#appendix\">附录：角色表</a>"));
        assert!(output
            .content
            .contains("<section class=\"appendix\" id=\"appendix\">"));
        assert!(output.content.contains("附录：角色表"));
        assert!(output.content.contains("（无角色）"));
        assert_anchor_targets_exist(&output.content);
    }

    #[test]
    fn export_html_empty_chapter_no_placeholder_paragraphs() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "无场景的章");
        put_chapter(&mut ir, "ch_02", "场景无正文的章");
        set_children(&mut ir, "b_001", &["ch_01", "ch_02"]);
        put_scene(&mut ir, "sc_02", "ch_02", None, &[]);
        set_children(&mut ir, "ch_01", &[]);
        set_children(&mut ir, "ch_02", &["sc_02"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 只有标题与回目录链接，无空 <p>
        assert!(html.contains("<section class=\"chapter\" id=\"chapter-1\">\n<h2>无场景的章</h2>"));
        assert!(
            html.contains("<section class=\"chapter\" id=\"chapter-2\">\n<h2>场景无正文的章</h2>")
        );
        assert_eq!(html.matches("<p>").count(), 0);
        assert!(!html.contains("<p></p>"));
    }

    // -----------------------------------------------------------------------
    // 5. 重复章节名
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_duplicate_chapter_titles_unique_ids() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "同名章");
        put_chapter(&mut ir, "ch_02", "同名章");
        set_children(&mut ir, "b_001", &["ch_01", "ch_02"]);
        put_scene(&mut ir, "sc_01", "ch_01", None, &["第一章正文。"]);
        put_scene(&mut ir, "sc_02", "ch_02", None, &["第二章正文。"]);
        set_children(&mut ir, "ch_01", &["sc_01"]);
        set_children(&mut ir, "ch_02", &["sc_02"]);

        let output = export_default(&ir);
        let html = &output.content;

        // ID 由序号派生，不冲突
        assert!(html.contains("id=\"chapter-1\""));
        assert!(html.contains("id=\"chapter-2\""));
        // 目录两条链接目标不同，都能跳转
        assert!(html.contains("<a href=\"#chapter-1\">同名章</a>"));
        assert!(html.contains("<a href=\"#chapter-2\">同名章</a>"));
        assert_anchor_targets_exist(html);
        // 全文无重复 id
        let ids = collect_ids(html);
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(ids.len(), unique.len());
    }

    // -----------------------------------------------------------------------
    // 6. 超长标题
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_very_long_title() {
        let mut ir = StoryIR::new();
        let long_title = format!("{}&{}", "长".repeat(300), "题".repeat(200));
        add_book(&mut ir, "b_001", &long_title);
        put_chapter(&mut ir, "ch_01", &long_title);
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(&mut ir, "sc_01", "ch_01", None, &["正文。"]);
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir); // 不 panic
        let html = &output.content;

        // 不截断、正确转义
        let escaped = escape_html(&long_title);
        assert!(html.contains(&escaped));
        assert!(html.contains(&format!("<title>{escaped}</title>")));
        assert!(html.contains(&format!("<h2>{escaped}</h2>")));
    }

    // -----------------------------------------------------------------------
    // 7. 附录 / 目录锚点跳转
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_appendix_and_toc_anchors() {
        let ir = make_test_ir();
        let options = ExportOptions {
            include_appendix: true,
            ..Default::default()
        };
        let output = HtmlExporter::new().export(&ir, &options).unwrap();
        let html = &output.content;

        assert!(html.contains("href=\"#appendix\""));
        assert!(html.contains("id=\"appendix\""));
        assert!(html.contains("href=\"#toc\""));
        assert!(html.contains("id=\"toc\""));
        assert_anchor_targets_exist(html);
    }

    // -----------------------------------------------------------------------
    // 8. 章节编号开关
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_chapter_numbering_toggle() {
        let ir = make_test_ir();
        let exporter = HtmlExporter::new();

        let with_number = exporter
            .export(
                &ir,
                &ExportOptions {
                    chapter_numbering: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(with_number.content.contains("<h2>第1章 雨夜</h2>"));
        assert!(with_number
            .content
            .contains("<a href=\"#chapter-1\">第1章 雨夜</a>"));

        let without_number = exporter
            .export(
                &ir,
                &ExportOptions {
                    chapter_numbering: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(without_number.content.contains("<h2>雨夜</h2>"));
        assert!(!without_number.content.contains("<h2>第1章"));
    }

    #[test]
    fn export_html_empty_chapter_title_falls_back_to_number() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "");
        set_children(&mut ir, "b_001", &["ch_01"]);

        // 标题为空：不加编号时 fallback「第N章」，加编号时「第N章」（无标题可拼）
        let output = export_default(&ir);
        assert!(output.content.contains("<h2>第1章</h2>"));
    }

    // -----------------------------------------------------------------------
    // 9. 场景标题开关
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_scene_titles_on() {
        let ir = make_three_scene_ir();
        let options = ExportOptions {
            scene_titles: true,
            ..Default::default()
        };
        let output = HtmlExporter::new().export(&ir, &options).unwrap();
        let html = &output.content;

        assert!(html.contains("<h3 class=\"scene-title\">渡口</h3>"));
        assert!(html.contains("<h3 class=\"scene-title\">客栈</h3>"));
        // 无标题的场景（title=None）不输出 h3
        assert_eq!(html.matches("<h3 class=\"scene-title\">").count(), 2);
        // 带场景标题时不用分隔线
        assert!(!html.contains("scene-break"));
    }

    #[test]
    fn export_html_scene_breaks_when_no_titles() {
        let ir = make_three_scene_ir();
        let output = export_default(&ir);
        let html = &output.content;

        // 无 h3
        assert!(!html.contains("<h3"));
        // 第 2、3 个场景前各一条分隔线
        assert_eq!(html.matches("<hr class=\"scene-break\">").count(), 2);
        // 场景顺序正确：分隔线位于场景正文之间
        let s1 = html.find("林风推开门").unwrap();
        let br1 = html.find("<hr class=\"scene-break\">").unwrap();
        let s2 = html.find("听雨客栈").unwrap();
        let br2 = html.rfind("<hr class=\"scene-break\">").unwrap();
        let s3 = html.find("三更时分").unwrap();
        assert!(s1 < br1 && br1 < s2 && s2 < br2 && br2 < s3);
    }

    // -----------------------------------------------------------------------
    // 10. 角色附录开关
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_appendix_on_sorted_with_aliases() {
        let mut ir = make_test_ir();
        // display_name 排序：「阿紫」<「林风」（Unicode 序），插入顺序相反以验证排序
        add_character(&mut ir, "c_002", "阿紫", &[]);
        add_character(&mut ir, "c_003", "韩烈", &["韩三爷", "烈爷"]);

        let options = ExportOptions {
            include_appendix: true,
            ..Default::default()
        };
        let output = HtmlExporter::new().export(&ir, &options).unwrap();
        let html = &output.content;

        assert!(html.contains("<section class=\"appendix\" id=\"appendix\">"));
        assert!(html.contains("附录：角色表"));
        // 按 sorted_characters 排序（UTF-8 码点序）：林风(U+6797) → 阿紫(U+963F) → 韩烈(U+97E9)
        let appendix = &html[html.find("id=\"appendix\"").unwrap()..];
        let p1 = appendix.find("林风").unwrap();
        let p2 = appendix.find("阿紫").unwrap();
        let p3 = appendix.find("韩烈").unwrap();
        assert!(p1 < p2 && p2 < p3);
        // 别名出现（顿号连接）
        assert!(appendix.contains("韩三爷、烈爷"));
        assert!(appendix.contains("林少侠"));
        assert!(!appendix.contains("阿紫（"));
    }

    #[test]
    fn export_html_appendix_off() {
        let ir = make_test_ir();
        let output = export_default(&ir);
        assert!(!output.content.contains("附录"));
        assert!(!output.content.contains("林风（林少侠）"));
        // 正文中的角色名与附录无关，不因此断言
    }

    // -----------------------------------------------------------------------
    // 11. 锚点注释剥离
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_anchor_comments_stripped() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["<!-- @entity hero: appears -->\n林风推开门。"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        assert!(!output.content.contains("@entity"));
        assert!(!output.content.contains("<!--"));
        assert!(output.content.contains("<p>林风推开门。</p>"));
    }

    // -----------------------------------------------------------------------
    // 12. 原始 HTML 转义
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_escapes_raw_html() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "书名<b>粗</b>");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["<script>alert(1)</script>\n<b>加粗</b><!-- 注释 -->"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;
        let lower = html.to_lowercase();

        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&lt;b&gt;加粗&lt;/b&gt;"));
        assert!(!lower.contains("<script"));
        assert!(!lower.contains("<b>"));
        assert!(!html.contains("<!--"));
        // 书名同理
        assert!(!lower.contains("<b>粗</b>"));
        assert!(html.contains("书名&lt;b&gt;粗&lt;/b&gt;"));
    }

    // -----------------------------------------------------------------------
    // 13. 危险链接 / 图片 / 属性注入
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_dangerous_schemes_rejected() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "一[点我](javascript:alert(1))二",
                "[x](JavaScript:alert(1))",
                "[y](data:text/html,<script>)",
                "[z](vbscript:x)",
                "[f](file:///etc/passwd)",
                "[t](java\tscript:alert(1))",
                " end",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;
        let lower = html.to_lowercase();

        // 危险 scheme 一律不出现
        for scheme in ["javascript:", "data:", "vbscript:", "file:"] {
            assert!(!lower.contains(scheme), "不应出现 {scheme}");
        }
        // 链接按括号配平截取：整个 URL（含配对括号）判为不安全，只留文字，无孤立括号
        assert!(html.contains("<p>一点我二</p>"));
        assert!(html.contains("<p>x</p>"));
        assert!(html.contains("<p>y</p>"));
        assert!(html.contains("<p>z</p>"));
        assert!(html.contains("<p>f</p>"));
        assert!(html.contains("<p>t</p>"));
        // 正文区域无任何孤立括号残留（CSS 的 var() 在 head 中，不在此范围）
        let main_body = &html[html.find("<main").unwrap()..];
        assert!(!main_body.contains(')'));
        // 场景内不存在任何链接输出（rel 属性仅在 URL 安全时输出，
        // 文档自身的目录/回目录链接不含 rel）
        assert!(!html.contains("rel=\"noopener noreferrer\""));
    }

    #[test]
    fn export_html_safe_links_and_relative_urls() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "见[剑谱](https://example.com/jianpu?a=1&b=2)记载",
                "片段[锚](#chapter-1)与[相对](notes/x.html)路径",
                "[邮箱](mailto:a@b.com)与 [带空格](  https://example.com/space  )",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // https 安全；URL 属性值整体转义（& → &amp;）
        assert!(html.contains(
            "<a href=\"https://example.com/jianpu?a=1&amp;b=2\" rel=\"noopener noreferrer\">剑谱</a>"
        ));
        // 片段与相对路径安全
        assert!(html.contains("<a href=\"#chapter-1\" rel=\"noopener noreferrer\">锚</a>"));
        assert!(html.contains("<a href=\"notes/x.html\" rel=\"noopener noreferrer\">相对</a>"));
        assert!(html.contains("<a href=\"mailto:a@b.com\" rel=\"noopener noreferrer\">邮箱</a>"));
        // 前后空白剥离后安全
        assert!(html.contains(
            "<a href=\"https://example.com/space\" rel=\"noopener noreferrer\">带空格</a>"
        ));
    }

    #[test]
    fn export_html_image_never_becomes_img() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["开头![插图](https://e.com/a.png)结尾 ![坏图](javascript:alert(1))。"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;
        let lower = html.to_lowercase();

        assert!(!lower.contains("<img"));
        // 安全 URL 的图片按链接处理
        assert!(
            html.contains("<a href=\"https://e.com/a.png\" rel=\"noopener noreferrer\">插图</a>")
        );
        // 不安全 URL 只留文字（括号配平，无孤立括号残留）
        assert!(html.contains("开头"));
        assert!(html.contains("结尾 坏图。"));
    }

    #[test]
    fn export_html_attribute_injection_escaped() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["[x](https://e.com/\" onclick=\"alert(1))"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // URL（括号配平到末尾的 `)`）里的引号被转义，不能截断 href 属性注入 onclick
        assert!(html.contains("onclick=&quot;alert(1)"));
        assert!(!html.contains("onclick=\"alert"));
        // 属性值中的引号实体化后，<a 标签属性完好，段落无孤立括号
        assert!(html.contains(
            "<p><a href=\"https://e.com/&quot; onclick=&quot;alert(1)\" rel=\"noopener noreferrer\">x</a></p>"
        ));
    }

    #[test]
    fn export_html_link_url_balanced_parens() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "见[维基](https://en.wikipedia.org/wiki/A_(b))条目",
                "残缺[x](https://e.com/a",
                "空括号[a](https://e.com/())对",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 目标含配对括号：href 完整到末尾 `)`，其后无多余文字
        assert!(html.contains(
            "<a href=\"https://en.wikipedia.org/wiki/A_(b)\" rel=\"noopener noreferrer\">维基</a>条目"
        ));
        // 到行尾未配平：整行不是链接，按文字转义输出
        assert!(html.contains("<p>残缺[x](https://e.com/a</p>"));
        assert!(!html.contains("rel=\"noopener noreferrer\">x</a>"));
        // 空括号对计入选取范围：href 含 ()
        assert!(html.contains("<a href=\"https://e.com/()\" rel=\"noopener noreferrer\">a</a>对"));
    }

    // -----------------------------------------------------------------------
    // 14. 行内渲染
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_inline_rendering() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "剑光**暴涨**一闪",
                "心中*一凛*",
                "旧稿~~删改~~处",
                "口诀`气沉丹田`三遍",
                "**外层 *内层* 嵌套**",
                "__双下划粗__与_单下划斜_",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        assert!(html.contains("剑光<strong>暴涨</strong>一闪"));
        assert!(html.contains("心中<em>一凛</em>"));
        assert!(html.contains("旧稿<del>删改</del>处"));
        assert!(html.contains("口诀<code>气沉丹田</code>三遍"));
        assert!(html.contains("<strong>外层 <em>内层</em> 嵌套</strong>"));
        assert!(html.contains("<strong>双下划粗</strong>与<em>单下划斜</em>"));
        // 代码内容不做行内渲染
        put_scene(&mut ir, "sc_02", "ch_01", None, &["符号`**不是粗体**`原样"]);
        set_children(&mut ir, "ch_01", &["sc_01", "sc_02"]);
        let output2 = export_default(&ir);
        assert!(output2.content.contains("<code>**不是粗体**</code>"));
    }

    #[test]
    fn export_html_math_and_unpaired_markers_preserved() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "计数 2 * 3 * 4 = 24",
                "一颗*星",
                "残句~~未完",
                "some_var_name 保持",
                "井号#在句中",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        assert!(html.contains("<p>计数 2 * 3 * 4 = 24</p>"));
        assert!(html.contains("<p>一颗*星</p>"));
        assert!(html.contains("<p>残句~~未完</p>"));
        // `_` 的 intraword 保护
        assert!(html.contains("<p>some_var_name 保持</p>"));
        assert!(html.contains("<p>井号#在句中</p>"));
        assert!(!html.contains("<strong>"));
        assert!(!html.contains("<em>"));
        assert!(!html.contains("<del>"));
    }

    #[test]
    fn export_html_one_line_one_paragraph() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["第一段。\n\n第二段。\n　　　　\n第三段。"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 三行 → 三个 <p>；空白行（含全角空格行）不产生元素
        assert_eq!(html.matches("<p>").count(), 3);
        assert!(html.contains("<p>第一段。</p>\n<p>第二段。</p>\n<p>第三段。</p>"));
        assert!(!html.contains("<br"));
        assert!(!html.contains("<p></p>"));
    }

    #[test]
    fn export_html_triple_marker_renders_strong_em() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "***粗斜体***一闪",
                "___下划粗斜___",
                "**粗体**与*斜体*依旧",
                // 三连找不到闭标记时回退到双连：首个 `*` 按文字保留
                "***未闭合**尾",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        assert!(html.contains("<p><strong><em>粗斜体</em></strong>一闪</p>"));
        assert!(html.contains("<p><strong><em>下划粗斜</em></strong></p>"));
        assert!(html.contains("<p><strong>粗体</strong>与<em>斜体</em>依旧</p>"));
        // `***未闭合**`：三连失败回退，`**未闭合**` 成对，残余按行内结构输出
        assert!(html.contains("<p>*<strong>未闭合</strong>尾</p>"));
    }

    #[test]
    fn export_html_empty_link_line_produces_no_empty_paragraph() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["[]()", "前后行", "[](#x)"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // `[]()` 行内渲染为空 → 整行不产生任何元素，不输出空 <p>
        assert!(!html.contains("<p></p>"));
        assert_eq!(html.matches("<p>").count(), 2);
        assert!(html.contains("<p>前后行</p>"));
        // 空文字的安全锚点链接仍输出（段落非空）
        assert!(html.contains("<a href=\"#x\" rel=\"noopener noreferrer\"></a>"));
    }

    #[test]
    fn export_html_body_heading_demoted() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["# 一级\n## 二级 <b>转义</b>\n###### 六级\n####### 七个不算\n无井号行"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        assert!(html.contains("<p class=\"body-heading\"><strong>一级</strong></p>"));
        assert!(html.contains(
            "<p class=\"body-heading\"><strong>二级 &lt;b&gt;转义&lt;/b&gt;</strong></p>"
        ));
        assert!(html.contains("<p class=\"body-heading\"><strong>六级</strong></p>"));
        // 7 个 # 不是标题，按普通段落转义
        assert!(html.contains("<p>####### 七个不算</p>"));
        // 文档层级不被破坏：h1 仅书名、h2 仅章节
        assert_eq!(html.matches("<h1").count(), 1);
        assert_eq!(html.matches("<h2").count(), 1);
    }

    #[test]
    fn export_html_body_heading_inline_rendering() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "# 带强调 **粗**与[链接](https://e.com/a)行",
                "## 转义 <b>保持</b>",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 标题文字走行内渲染（嵌套在外层 strong 内），与段落行为一致
        assert!(html.contains(
            "<p class=\"body-heading\"><strong>带强调 <strong>粗</strong>与<a href=\"https://e.com/a\" rel=\"noopener noreferrer\">链接</a>行</strong></p>"
        ));
        // 原始 HTML 在标题内仍按文字转义
        assert!(html.contains(
            "<p class=\"body-heading\"><strong>转义 &lt;b&gt;保持&lt;/b&gt;</strong></p>"
        ));
    }

    #[test]
    fn export_html_css_link_theme_and_indent_rules() {
        let ir = make_test_ir();
        let output = export_default(&ir);
        let style = style_section(&output.content);

        // --link 变量：浅色墨蓝、暗色浅蓝（正文链接随主题可读）
        assert!(style.contains("--link: #1a4d8f;"), "缺少浅色 --link 变量");
        assert!(style.contains("--link: #7fb4e6;"), "缺少暗色 --link 变量");
        // 正文链接跟随主题变量并带下划线；目录链接保持 inherit
        assert!(style.contains(
            "main.book-body p a {\n  color: var(--link);\n  text-decoration: underline;\n}"
        ));
        assert!(style.contains("ol.toc-list a {\n  color: inherit;"));
        // 目录标题与附录占位取消段首缩进（不继承 p 的 text-indent: 2em）
        assert!(style.contains(
            "p.toc-heading {\n  text-align: center;\n  font-size: 1.1em;\n  margin: 0 0 1em;\n  overflow-wrap: anywhere;\n  text-indent: 0;\n}"
        ));
        assert!(style.contains("p.appendix-empty {\n  text-indent: 0;\n  color: var(--muted);\n}"));
        // 打印样式以同特异性选择器覆盖正文链接（无下划线、继承文字色）
        assert!(style.contains(
            "a,\n  main.book-body p a {\n    text-decoration: none;\n    color: inherit;\n  }"
        ));
    }

    #[test]
    fn export_html_horizontal_rules() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &["---", "* * *", "________", "--", "- - 文字", "***分**隔"],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;

        // 三种分隔线 → 3 个裸 <hr>
        assert_eq!(html.matches("<hr>\n").count(), 3);
        // 两个短横不是分隔线
        assert!(html.contains("<p>--</p>"));
        // 含文字的行不是分隔线，按行内渲染
        assert!(html.contains("<p>- - 文字</p>"));
        // `***分**`：三连找不到闭标记时回退——首个 `*` 按文字保留，`**分**` 正常成对
        assert!(html.contains("<p>*<strong>分</strong>隔</p>"));
    }

    // -----------------------------------------------------------------------
    // 15. 外部资源
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_no_external_resources() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "测试");
        put_chapter(&mut ir, "ch_01", "章节");
        set_children(&mut ir, "b_001", &["ch_01"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            None,
            &[
                "<iframe src=\"https://evil.example\"></iframe>",
                "<link rel=\"stylesheet\" href=\"https://evil.example/x.css\">",
                "![图](https://e.com/a.png)",
            ],
        );
        set_children(&mut ir, "ch_01", &["sc_01"]);

        let output = export_default(&ir);
        let html = &output.content;
        let lower = html.to_lowercase();

        assert!(!lower.contains("<link"));
        assert!(!lower.contains("<img"));
        assert!(!lower.contains("<iframe"));
        assert!(!lower.contains("<script"));
        assert!(!html.contains("@import"));
        assert!(!html.contains("url("));
        // 恰好一个 <style>，且其中不引用远程资源
        assert_eq!(html.matches("<style>").count(), 1);
        let style = style_section(html);
        assert!(!style.to_lowercase().contains("http"));
        assert!(!style.contains("@import"));
        assert!(!style.contains("url("));
    }

    // -----------------------------------------------------------------------
    // 16. 确定性
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_deterministic() {
        let ir = make_three_scene_ir();
        let options = ExportOptions {
            include_appendix: true,
            scene_titles: true,
            chapter_numbering: true,
            ..Default::default()
        };
        let a = HtmlExporter::new().export(&ir, &options).unwrap();
        let b = HtmlExporter::new().export(&ir, &options).unwrap();
        assert_eq!(a.content, b.content);
        assert_eq!(a.filename, b.filename);
    }

    // -----------------------------------------------------------------------
    // 17. 导出范围
    // -----------------------------------------------------------------------

    #[test]
    fn export_html_scope_filters_chapters_keeps_numbering() {
        let ir = make_two_chapter_ir();
        let options = ExportOptions {
            scope: ExportScope::Chapters(vec!["ch_02".to_string()]),
            include_appendix: false,
            scene_titles: false,
            chapter_numbering: true,
            paragraph_indent: false,
            anchor_handling: AnchorHandling::Strip,
        };
        let output = HtmlExporter::new().export(&ir, &options).unwrap();
        let html = &output.content;

        // 只导出命中章节，编号保持全书序号 chapter-2
        assert!(html.contains("<section class=\"chapter\" id=\"chapter-2\">"));
        assert!(html.contains("<h2>第2章 晴天</h2>"));
        assert!(!html.contains("id=\"chapter-1\""));
        assert!(!html.contains("林风推开门"));
        assert!(html.contains("次日清晨，雨停了。"));
        // 目录只有一条
        assert!(html.contains("<a href=\"#chapter-2\">第2章 晴天</a>"));
        assert!(!html.contains("href=\"#chapter-1\""));
        assert_anchor_targets_exist(html);
    }

    // -----------------------------------------------------------------------
    // 单元测试：转义 / URL 安全 / 块级判定
    // -----------------------------------------------------------------------

    #[test]
    fn escape_html_covers_all_specials() {
        assert_eq!(
            escape_html("a&b<c>d\"e'f"),
            "a&amp;b&lt;c&gt;d&quot;e&#39;f"
        );
        assert_eq!(escape_html("中文「」——……"), "中文「」——……");
        assert_eq!(escape_html(""), "");
    }

    #[test]
    fn safe_url_whitelist() {
        // 安全
        for url in [
            "https://example.com/a",
            "http://example.com",
            "HTTPS://EXAMPLE.COM",
            "mailto:a@b.com",
            "#chapter-1",
            "notes/x.html",
            "/absolute/path",
            "  https://example.com/padded  ",
        ] {
            assert!(is_safe_url(url), "{url} 应安全");
        }
        // 不安全
        for url in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "java\tscript:alert(1)",
            "java script:alert(1)",
            " javascript:alert(1)",
            "data:text/html,<script>",
            "DATA:x",
            "vbscript:x",
            "file:///etc/passwd",
            "ftp://example.com",
            "unknown-scheme:x",
            "",
            "   ",
        ] {
            assert!(!is_safe_url(url), "{url:?} 应不安全");
        }
    }

    #[test]
    fn horizontal_rule_variants() {
        assert!(is_horizontal_rule("---"));
        assert!(is_horizontal_rule("----------"));
        assert!(is_horizontal_rule("* * *"));
        assert!(is_horizontal_rule("___"));
        assert!(!is_horizontal_rule("--"));
        assert!(!is_horizontal_rule("- - 文字"));
        assert!(!is_horizontal_rule(""));
        assert!(!is_horizontal_rule("==="));
    }

    #[test]
    fn line_heading_detection() {
        assert_eq!(line_heading_text("# 一级"), Some(" 一级"));
        assert_eq!(line_heading_text("###### 六级"), Some(" 六级"));
        assert_eq!(line_heading_text("####### 七个"), None);
        assert_eq!(line_heading_text("#无空格"), None);
        assert_eq!(line_heading_text("正文 # 井号"), None);
    }

    // -----------------------------------------------------------------------
    // 肉眼排版预览（cargo test -p story-exporter preview_html_sample -- --ignored --nocapture）
    // 输出 /tmp/story-export-preview.html，用浏览器打开检查阅读与打印样式；不参与常规测试
    // -----------------------------------------------------------------------

    #[test]
    #[ignore]
    fn preview_html_sample() {
        let mut ir = StoryIR::new();
        add_book(&mut ir, "b_001", "雨夜行");
        put_chapter(&mut ir, "ch_01", "雨夜");
        put_chapter(&mut ir, "ch_02", "晴天");
        put_chapter(&mut ir, "ch_03", "归途");
        set_children(&mut ir, "b_001", &["ch_01", "ch_02", "ch_03"]);
        put_scene(
            &mut ir,
            "sc_01",
            "ch_01",
            Some("渡口"),
            &["<!-- @entity hero: appears -->\n林风推开门，**剑光暴涨**。\n雨水顺着发梢滴落，他想起[剑谱](https://example.com/jianpu)的记载。\n\n一切从头开始。\n# 隐去的小标题\n旧稿~~删改~~处只余口诀`气沉丹田`。"],
        );
        put_scene(
            &mut ir,
            "sc_02",
            "ch_01",
            Some("客栈"),
            &["听雨客栈的二楼临窗。"],
        );
        put_scene(&mut ir, "sc_03", "ch_01", None, &["三更时分，梆子响过。"]);
        put_scene(
            &mut ir,
            "sc_04",
            "ch_02",
            None,
            &["次日清晨，雨停了。\n炊烟四起。"],
        );
        put_scene(
            &mut ir,
            "sc_05",
            "ch_03",
            None,
            &["他回到渡口。\n灯下对坐，*旧事*重提。"],
        );
        set_children(&mut ir, "ch_01", &["sc_01", "sc_02", "sc_03"]);
        set_children(&mut ir, "ch_02", &["sc_04"]);
        set_children(&mut ir, "ch_03", &["sc_05"]);
        add_character(&mut ir, "c_001", "林风", &["林少侠"]);
        add_character(&mut ir, "c_002", "阿紫", &[]);
        add_character(&mut ir, "c_003", "韩烈", &["韩三爷", "烈爷"]);

        let options = ExportOptions {
            include_appendix: true,
            chapter_numbering: true,
            ..Default::default()
        };
        let output = HtmlExporter::new().export(&ir, &options).unwrap();
        let path = std::env::temp_dir().join("story-export-preview.html");
        std::fs::write(&path, &output.content).expect("写入预览文件");
        println!("预览已写入: {}", path.display());
    }
}

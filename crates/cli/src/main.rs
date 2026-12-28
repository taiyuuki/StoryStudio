//! Story Studio CLI — 命令行入口
//!
//! 只负责参数解析 + 输出格式化 + exit code。
//! 业务逻辑全部委托给 story_studio_lib。

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use story_studio_lib::StudioError;

#[derive(Parser)]
#[command(name = "story-studio")]
#[command(about = "Story Studio — 面向长篇小说创作的 IDE")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// 初始化新项目
    Init {
        name: String,
        #[arg(short, long, default_value = ".")]
        location: String,
    },

    /// 一次性修复数据一致性（片段残留 YAML 块、断言证据引用）
    Repair {
        #[arg(short, long, default_value = ".")]
        dir: String,
    },

    /// 编译项目（解析 + 检查）
    Compile {
        #[arg(short, long, default_value = ".")]
        dir: String,
        #[arg(long)]
        full: bool,
    },

    /// 查看全书故事时间线（按故事时间或阅读顺序排列场景，标注时间缺漏与矛盾）
    Timeline {
        #[arg(short, long, default_value = ".")]
        dir: String,
        /// 排列顺序：story=故事时间（默认，可比场景按时间升序分组）；
        /// reading=阅读顺序（标注相对上一可比场景的时间步进）
        #[arg(long, value_parser = ["story", "reading"], default_value = "story")]
        order: String,
        /// 只看第 N 卷（卷序号，1 起）
        #[arg(long)]
        volume: Option<u32>,
        /// 只看指定章节（章节 ID，如 ch_01）
        #[arg(long)]
        chapter: Option<String>,
        /// 只看涉及该实体的场景：POV / 出场 / 提及 / 指代任一命中（实体 ID）
        #[arg(long)]
        character: Option<String>,
        /// 配合 --character：只认确认出场（appears 锚点），不算提及 / 指代 / POV
        #[arg(long)]
        character_confirmed_only: bool,
        /// 只看该实体担任 POV 的场景（实体 ID）
        #[arg(long)]
        pov: Option<String>,
        /// 只看指定时间状态的场景：dated=时间可比 / unplaced=无法定位 / unset=未设置
        #[arg(long, value_parser = ["dated", "unplaced", "unset"])]
        time_state: Option<String>,
        /// 只看带时间相关诊断的场景（需要编译；不能与 --no-check 同用）
        #[arg(long)]
        issues: bool,
        /// 标题 / 摘要 / ID 的关键词过滤（不区分大小写）
        #[arg(long)]
        keyword: Option<String>,
        /// 跳过编译，不标注时间问题（默认会跑一次全书编译）
        #[arg(long)]
        no_check: bool,
        /// 最多显示的场景数（≥ 1；省略 = 全部）
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        limit: Option<u64>,
        /// 跳过前多少条场景（配合 --limit 翻页；文本输出的尾注会给出下一页的 offset）
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// 输出 JSON：{ overview, indices, issues, checked, note }。
        /// indices 是当前顺序的展示序（阅读序下标；故事顺序下不是升序）；
        /// --limit / --offset 只影响文本输出，JSON 始终给出完整结果
        #[arg(long)]
        json: bool,
    },

    /// 导出项目为指定格式
    Export {
        #[arg(short, long, default_value = ".")]
        dir: String,
        /// 导出格式：markdown（别名 md）/ txt / html
        #[arg(short, long, default_value = "markdown")]
        format: String,
        #[arg(short, long)]
        output: Option<String>,
        #[arg(long)]
        appendix: bool,
        /// TXT 段首缩进（两个全角空格）；仅 TXT 生效，Markdown / HTML 忽略
        #[arg(long)]
        indent: bool,
    },

    /// 显示项目信息
    Info {
        #[arg(short, long, default_value = ".")]
        dir: String,
    },

    /// AI 续写 Fragment
    Write {
        #[arg(short, long, default_value = ".")]
        dir: String,
        #[arg(short, long)]
        scene: String,
        #[arg(short, long)]
        provider: Option<String>,
        #[arg(short, long)]
        model: Option<String>,
        #[arg(long)]
        instruction: Option<String>,
        #[arg(long)]
        save: bool,
    },

    /// AI 抽取知识断言
    Extract {
        #[arg(short, long, default_value = ".")]
        dir: String,
        #[arg(short, long)]
        fragment: String,
        #[arg(long)]
        provider: Option<String>,
        #[arg(short = 'm', long)]
        model: Option<String>,
        #[arg(long, default_value = "alive,age")]
        predicates: String,
    },

    /// 逐章生文流水线（节拍 → 流式写整章 → 编译质检 → 硬伤暂停等人决策）
    Workflow {
        #[command(subcommand)]
        action: WorkflowCommands,
    },

    /// 启动 MCP 服务器：把项目工具集暴露给外部 Agent（stdio 或 HTTP 传输）
    Mcp {
        /// Story Studio 项目根目录（须含 project.toml）；省略时为工作区模式，
        /// 启动不绑定项目，由 Agent 通过元工具 create/switch 选书
        #[arg(short, long)]
        dir: Option<String>,
        /// 工作区目录（项目容器，list/create/switch 的默认范围）；
        /// 省略时取项目目录的父级；-d/-w 都省略时默认 ~/Documents/StoryStudio
        #[arg(short, long)]
        workspace: Option<String>,
        /// 只读模式：只暴露查询类工具，不修改项目
        #[arg(long)]
        read_only: bool,
        /// 传输方式：stdio（由客户端拉起）或 http（本方常驻监听）
        #[arg(long, default_value = "stdio")]
        transport: String,
        /// HTTP 监听端口（仅 --transport http 时生效）
        #[arg(long, default_value_t = story_mcp::DEFAULT_HTTP_PORT)]
        port: u16,
        /// HTTP 监听地址（仅 --transport http 时生效，默认仅本机回环）
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// 重置持久化 Token（仅 --transport http：生成新值写入 ~/.story-studio/mcp-token）
        #[arg(long)]
        new_token: bool,
    },
}

#[derive(Subcommand)]
enum WorkflowCommands {
    /// 运行 / 断点续写（硬伤暂停后需先 approve / rewrite / skip）
    Run {
        #[arg(short, long, default_value = ".")]
        dir: String,
        #[arg(short, long)]
        provider: Option<String>,
        #[arg(short = 'm', long)]
        model: Option<String>,
        /// 每章目标字数
        #[arg(long, default_value_t = 2000)]
        target_words: u32,
        /// 本次最多生成的章数
        #[arg(long)]
        max_chapters: Option<u32>,
    },

    /// 查看流水线状态与章节进度
    Status {
        #[arg(short, long, default_value = ".")]
        dir: String,
    },

    /// 批准暂停中的章节，继续下一章
    Approve {
        #[arg(short, long, default_value = ".")]
        dir: String,
        #[arg(short, long)]
        provider: Option<String>,
        #[arg(short = 'm', long)]
        model: Option<String>,
    },

    /// 重写暂停中的章节（带原稿参考与失败原因）
    Rewrite {
        #[arg(short, long, default_value = ".")]
        dir: String,
        #[arg(short, long)]
        provider: Option<String>,
        #[arg(short = 'm', long)]
        model: Option<String>,
    },

    /// 跳过暂停中的章节（标记完成，交还人工处理）
    Skip {
        #[arg(short, long, default_value = ".")]
        dir: String,
    },
}

fn main() {
    let cli = Cli::parse();

    // MCP 的 stdio 传输占用 stdout 作为协议通道，日志必须走 stderr，
    // 否则任何一条 tracing 输出都会破坏 JSON-RPC 帧
    if matches!(cli.command, Commands::Mcp { .. }) {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .init();
    } else {
        tracing_subscriber::fmt::init();
    }

    let result = match cli.command {
        Commands::Init { name, location } => cmd_init(&name, &location),
        Commands::Repair { dir } => cmd_repair(&dir),
        Commands::Compile { dir, full } => cmd_compile(&dir, full),
        Commands::Timeline {
            dir,
            order,
            volume,
            chapter,
            character,
            character_confirmed_only,
            pov,
            time_state,
            issues,
            keyword,
            no_check,
            limit,
            offset,
            json,
        } => cmd_timeline(TimelineArgs {
            dir,
            order,
            volume,
            chapter,
            character,
            character_confirmed_only,
            pov,
            time_state,
            issues,
            keyword,
            no_check,
            limit,
            offset,
            json,
        }),
        Commands::Export {
            dir,
            format,
            output,
            appendix,
            indent,
        } => cmd_export(&dir, &format, output.as_deref(), appendix, indent),
        Commands::Info { dir } => cmd_info(&dir),
        Commands::Write {
            dir,
            scene,
            provider,
            model,
            instruction,
            save,
        } => cmd_write(
            &dir,
            &scene,
            provider.as_deref(),
            model.as_deref(),
            instruction.as_deref(),
            save,
        ),
        Commands::Extract {
            dir,
            fragment,
            provider,
            model,
            predicates,
        } => cmd_extract(
            &dir,
            &fragment,
            provider.as_deref(),
            model.as_deref(),
            &predicates,
        ),
        Commands::Workflow { action } => match action {
            WorkflowCommands::Run {
                dir,
                provider,
                model,
                target_words,
                max_chapters,
            } => cmd_workflow_run(
                &dir,
                provider.as_deref(),
                model.as_deref(),
                target_words,
                max_chapters,
            ),
            WorkflowCommands::Status { dir } => cmd_workflow_status(&dir),
            WorkflowCommands::Approve {
                dir,
                provider,
                model,
            } => cmd_workflow_action(
                &dir,
                story_studio_lib::WorkflowAction::Approve,
                provider.as_deref(),
                model.as_deref(),
            ),
            WorkflowCommands::Rewrite {
                dir,
                provider,
                model,
            } => cmd_workflow_action(
                &dir,
                story_studio_lib::WorkflowAction::Rewrite,
                provider.as_deref(),
                model.as_deref(),
            ),
            WorkflowCommands::Skip { dir } => {
                cmd_workflow_action(&dir, story_studio_lib::WorkflowAction::Skip, None, None)
            }
        },
        Commands::Mcp {
            dir,
            workspace,
            read_only,
            transport,
            port,
            bind,
            new_token,
        } => cmd_mcp(
            dir.as_deref(),
            workspace.as_deref(),
            read_only,
            &transport,
            port,
            &bind,
            new_token,
        ),
    };

    if let Err(e) = result {
        eprintln!("✗ {e}");
        std::process::exit(1);
    }
}

// ============================================================================
// mcp — MCP 服务器
// ============================================================================

fn cmd_mcp(
    dir: Option<&str>,
    workspace: Option<&str>,
    read_only: bool,
    transport: &str,
    port: u16,
    bind: &str,
    new_token: bool,
) -> Result<(), StudioError> {
    // -d / -w 都未指定时，默认工作区 ~/Documents/StoryStudio：
    // 从零场景一条命令起服务，Agent 的第一件事就是 create_project
    let default_workspace = || {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Documents").join("StoryStudio"))
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let project_dir = dir.map(PathBuf::from);
    let workspace = workspace.map(PathBuf::from).or_else(|| {
        if project_dir.is_none() {
            Some(default_workspace())
        } else {
            None
        }
    });
    let options = story_mcp::McpServerOptions {
        project_dir,
        workspace,
        read_only,
    };
    match transport {
        "stdio" => story_mcp::run_server(options),
        "http" => {
            let bind_addr: std::net::IpAddr = bind
                .parse()
                .map_err(|e| StudioError::Config(format!("无效的监听地址 {bind:?}：{e}")))?;
            if new_token {
                let token = story_mcp::regenerate_token()?;
                println!("已重置 Token：{token}");
            }
            let handle = story_mcp::start_server_http(
                options,
                story_mcp::HttpServerOptions {
                    bind: bind_addr,
                    port,
                    token: None,
                    session_path: None,
                },
            )?;
            println!("MCP HTTP 服务已启动：{}", handle.url());
            println!(
                "  Token：{}（持久化于 ~/.story-studio/mcp-token，重启不轮换；接入需携带 Authorization: Bearer <token>）",
                handle.token()
            );
            match handle.project_dir() {
                Some(p) => println!("  初始项目：{}", p.display()),
                None => {
                    println!("  未绑定初始项目（Agent 用 create_project / switch_project 选书）")
                }
            }
            println!("  工作区：{}", handle.workspace().display());
            println!(
                "  工具数：{}（只读模式：{}）",
                handle.tool_count(),
                read_only
            );
            println!("  Ctrl-C 退出。");
            // 阻塞直到服务线程结束（Ctrl-C 直接结束进程，无需信号处理）
            handle.wait();
            Ok(())
        }
        other => Err(StudioError::Config(format!(
            "不支持的传输方式：{other}（支持: stdio, http）"
        ))),
    }
}

// ============================================================================
// init
// ============================================================================

fn cmd_init(name: &str, location: &str) -> Result<(), StudioError> {
    // 目录名由书名 slug 化得到（git 友好），书名原样写入 project.toml
    let root = story_studio_lib::create_project(std::path::Path::new(location), name)?;
    let dir_name = root.file_name().and_then(|s| s.to_str()).unwrap_or(name);

    println!("✓ 项目已创建：{}", root.display());
    println!("  目录结构：");
    println!("    {}/", dir_name);
    println!("    ├── project.toml");
    println!("    ├── structure.toml");
    println!("    ├── fragments/");
    println!("    ├── entities/");
    println!("    │   ├── characters/");
    println!("    │   ├── locations/");
    println!("    │   ├── items/");
    println!("    │   └── organizations/");
    println!("    ├── knowledge/");
    println!("    ├── config/");
    println!("    │   └── compiler.toml");
    println!("    └── .gitignore");
    println!();
    println!("  下一步：");
    println!("    1. 在 entities/characters/ 添加角色");
    println!("    2. 在 fragments/ 添加 Fragment");
    println!("    3. 编辑 structure.toml 组织章节结构");
    println!("    4. 运行 story-studio compile 检查");

    Ok(())
}

// ============================================================================
// compile
// ============================================================================

fn cmd_repair(dir: &str) -> Result<(), StudioError> {
    // 修复是批量写操作，与桌面端 / MCP 在同一把项目锁上排队
    let _gate =
        story_studio_lib::project_lock::ProjectLock::for_root(std::path::Path::new(dir)).write();
    let report = story_studio_lib::repair_project(std::path::Path::new(dir))?;
    let repaired = !report.fragments_cleaned.is_empty()
        || report.assertions_fixed > 0
        || report.evidence_skipped > 0
        || !report.outline_links_cleared.is_empty()
        || !report.outline_status_reverted.is_empty()
        || !report.thread_anchors_cleared.is_empty()
        || !report.threads_revealed_backfilled.is_empty()
        || !report.evidence_orphans_removed.is_empty();
    if !repaired {
        println!("数据一致，无需修复。");
        return Ok(());
    }
    if !report.fragments_cleaned.is_empty() {
        println!(
            "清除正文残留 YAML 块的片段 {} 个: {}",
            report.fragments_cleaned.len(),
            report.fragments_cleaned.join(", ")
        );
    }
    if report.assertions_fixed > 0 {
        println!("重建证据引用的断言 {} 条", report.assertions_fixed);
    }
    if report.evidence_skipped > 0 {
        println!("{} 条证据指向不存在的片段，已保留", report.evidence_skipped);
    }
    if !report.evidence_orphans_removed.is_empty() {
        println!(
            "删除孤儿证据条目 {} 个: {}",
            report.evidence_orphans_removed.len(),
            report.evidence_orphans_removed.join("、")
        );
    }
    if !report.outline_links_cleared.is_empty() {
        println!(
            "清除悬空 chapter_id 的脉络 {} 条（退回虚拟章）: {}",
            report.outline_links_cleared.len(),
            report.outline_links_cleared.join("、")
        );
    }
    if !report.outline_status_reverted.is_empty() {
        println!(
            "回退孤儿进度 {} 条（正文已不存在）: {}",
            report.outline_status_reverted.len(),
            report.outline_status_reverted.join("、")
        );
    }
    if !report.thread_anchors_cleared.is_empty() {
        println!(
            "清除悬空叙事锚点 {} 处: {}",
            report.thread_anchors_cleared.len(),
            report.thread_anchors_cleared.join("、")
        );
    }
    if !report.threads_revealed_backfilled.is_empty() {
        println!(
            "回填 revealed_at 的已终态线索 {} 条: {}",
            report.threads_revealed_backfilled.len(),
            report.threads_revealed_backfilled.join("、")
        );
    }
    Ok(())
}

fn cmd_compile(dir: &str, force_full: bool) -> Result<(), StudioError> {
    let project_dir = PathBuf::from(dir);
    let result = if force_full {
        story_studio_lib::compile_project_full(&project_dir)?
    } else {
        story_studio_lib::compile_project(&project_dir)?
    };

    // 显示解析警告
    if !result.warnings.is_empty() {
        eprintln!("⚠ 解析警告（{} 个）：", result.warnings.len());
        for warn in &result.warnings {
            eprintln!("  [Warning] {}", warn.kind);
        }
        eprintln!();
    }

    // 输出统计
    println!("编译完成。");
    println!("  Fragment: {}", result.stats.fragment_count);
    println!("  Entity:   {}", result.stats.entity_count);
    println!("  Edge:     {}", result.stats.edge_count);
    if result.stats.assertion_count > 0 || result.stats.evidence_count > 0 {
        println!("  Assertion: {}", result.stats.assertion_count);
        println!("  Evidence:  {}", result.stats.evidence_count);
    }
    println!("  诊断:     {} 条", result.diagnostics.len());
    if result.ignored_count > 0 {
        println!(
            "  已忽略:   {} 条（config/compiler.toml 的单条例外，仅非 Error）",
            result.ignored_count
        );
    }
    println!();

    if result.diagnostics.is_empty() {
        println!("✓ 无诊断问题。");
    } else {
        for diag in result.diagnostics.iter() {
            let icon = match diag.severity {
                story_compiler::Severity::Error => "✗",
                story_compiler::Severity::Warning => "⚠",
                story_compiler::Severity::Hint => "→",
                story_compiler::Severity::Info => "·",
            };
            let loc_str = format_location(&diag.loc);
            println!(
                "  {icon} [{severity}] {code}: {msg}",
                icon = icon,
                severity = diag.severity,
                code = diag.code,
                msg = diag.message,
            );
            if !loc_str.is_empty() {
                println!("      @ {loc_str}");
            }
        }

        if result.diagnostics.has_errors() {
            std::process::exit(1);
        }
    }

    Ok(())
}

// ============================================================================
// timeline — 全书故事时间线
// ============================================================================

/// `story-studio timeline` 的参数包（字段与 clap 子命令一一对应，避免长参数列表）
struct TimelineArgs {
    dir: String,
    order: String,
    volume: Option<u32>,
    chapter: Option<String>,
    character: Option<String>,
    character_confirmed_only: bool,
    pov: Option<String>,
    time_state: Option<String>,
    issues: bool,
    keyword: Option<String>,
    no_check: bool,
    limit: Option<u64>,
    offset: usize,
    json: bool,
}

fn cmd_timeline(args: TimelineArgs) -> Result<(), StudioError> {
    use std::collections::BTreeSet;

    if args.issues && args.no_check {
        return Err(StudioError::Config(
            "--issues 要靠编译判断时间问题，不能与 --no-check 同用".to_string(),
        ));
    }

    let timeline_order = match args.order.as_str() {
        "reading" => story_studio_lib::tools::TimelineOrder::Reading,
        _ => story_studio_lib::tools::TimelineOrder::Story,
    };
    let timeline_state = match args.time_state.as_deref() {
        None => story_studio_lib::TimeState::Any,
        Some("dated") => story_studio_lib::TimeState::Dated,
        Some("unplaced") => story_studio_lib::TimeState::Unplaced,
        Some("unset") => story_studio_lib::TimeState::Unset,
        // clap 的 value_parser 已限定取值，这里只是兜底
        Some(other) => {
            return Err(StudioError::Config(format!(
                "无效的 time-state {other:?}（支持: dated, unplaced, unset）"
            )))
        }
    };

    let project_dir = PathBuf::from(&args.dir);
    let paths = story_studio_lib::ProjectPaths::new(&project_dir);
    let index = story_studio_lib::build_scene_index(&paths)?;
    let overview = story_studio_lib::timeline_overview(&index);

    // 默认跑一次全书编译标出时间问题；--no-check 跳过（有问题是正常输出，不非零退出）
    let mut issues: Vec<story_studio_lib::tools::TimelineIssue> = Vec::new();
    let mut issue_note: Option<String> = None;
    if !args.no_check {
        match story_studio_lib::compile_project(&project_dir) {
            Ok(result) => issues = story_studio_lib::tools::time_issues_of(&result),
            Err(e) => issue_note = Some(format!("诊断不可用：{e}")),
        }
    }
    let issue_scenes: BTreeSet<String> = issues
        .iter()
        .map(|issue| issue.scene.clone())
        .filter(|scene| !scene.is_empty())
        .collect();

    let filter = story_studio_lib::TimelineFilter {
        volume: args.volume,
        chapter: args.chapter,
        character: args.character,
        character_confirmed_only: args.character_confirmed_only,
        pov: args.pov,
        time_state: timeline_state,
        keyword: args.keyword,
        issues_only: args.issues,
    };
    let keep: BTreeSet<usize> = filter
        .matching_indices(&overview, &issue_scenes)
        .into_iter()
        .collect();
    let display = story_studio_lib::tools::timeline_display_order(&overview, timeline_order, &keep);

    if args.json {
        // checked=false 时 issues 为空不代表「没有问题」：调用方据此区分
        let payload = serde_json::json!({
            "overview": overview,
            "indices": display,
            "issues": issues,
            "checked": !args.no_check,
            "note": issue_note,
        });
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| StudioError::Config(format!("JSON 序列化失败: {e}")))?;
        println!("{text}");
        return Ok(());
    }

    // 文本输出与 `get_story_timeline` 工具同一套排版；--limit / --offset 只影响展示窗口
    let total = display.len();
    let limit = usize::try_from(args.limit.unwrap_or(u64::MAX))
        .unwrap_or(usize::MAX)
        .min(total);
    let window = if args.offset >= total {
        // 越界：空窗口落在调用方实际传的 offset 上，回执据此报出真实值
        args.offset..args.offset
    } else {
        let start = args.offset;
        start..start.saturating_add(limit).min(total)
    };
    let text = story_studio_lib::tools::format_timeline_text(
        &overview,
        timeline_order,
        &display,
        window,
        !args.no_check,
        &issues,
        issue_note.as_deref(),
    );
    println!("{text}");
    Ok(())
}

// ============================================================================
// export
// ============================================================================

/// `run_export` 的执行结果：导出内容 + 可选的落盘回执
#[derive(Debug)]
struct ExportDone {
    /// 用户传入的原始格式串（回显 `-o` 输出时保持原样）
    format: String,
    /// 导出库给出的文件名（如 manuscript.md / manuscript.html）；仅测试断言用
    #[cfg_attr(not(test), expect(dead_code))]
    filename: String,
    /// 导出内容
    content: String,
    /// 用户传入的原始输出路径（`Some` 时文件已写入）
    output_path: Option<String>,
}

/// 导出执行层：选格式 → 调用 story_studio_lib → `-o` 存在时落盘。
/// 不做任何终端打印，便于单元测试；`cmd_export` 负责按现状输出。
fn run_export(
    dir: &str,
    format: &str,
    output: Option<&str>,
    include_appendix: bool,
    paragraph_indent: bool,
) -> Result<ExportDone, StudioError> {
    let project_dir = PathBuf::from(dir);
    let result = match format {
        "markdown" | "md" => {
            story_studio_lib::export_markdown(&project_dir, include_appendix, false, false)?
        }
        "txt" => story_studio_lib::export_txt(
            &project_dir,
            include_appendix,
            false,
            false,
            paragraph_indent,
        )?,
        "html" => story_studio_lib::export_html(&project_dir, include_appendix, false, false)?,
        other => {
            return Err(StudioError::Config(format!(
                "不支持的导出格式：{other}（支持: markdown, txt, html）"
            )))
        }
    };

    if let Some(path) = output {
        std::fs::write(path, &result.content)?;
    }

    Ok(ExportDone {
        format: format.to_string(),
        filename: result.filename,
        content: result.content,
        output_path: output.map(String::from),
    })
}

fn cmd_export(
    dir: &str,
    format: &str,
    output: Option<&str>,
    include_appendix: bool,
    paragraph_indent: bool,
) -> Result<(), StudioError> {
    let done = run_export(dir, format, output, include_appendix, paragraph_indent)?;

    match done.output_path.as_deref() {
        Some(path) => {
            let lines = done.content.lines().count();
            let chars = done.content.chars().count();
            println!("✓ 已导出到 {path}");
            println!("  格式：{}", done.format);
            println!("  行数：{lines}");
            println!("  字符：{chars}");
        }
        None => {
            print!("{}", done.content);
        }
    }

    Ok(())
}

// ============================================================================
// info
// ============================================================================

fn cmd_info(dir: &str) -> Result<(), StudioError> {
    let project_dir = PathBuf::from(dir);
    let info = story_studio_lib::project_info(&project_dir)?;

    println!("Story Studio 项目信息");
    println!("  目录：{}", info.root.display());
    println!();

    println!("  书名：{}", info.name);
    if let Some(author) = &info.author {
        println!("  作者：{author}");
    }
    if let Some(lang) = &info.language {
        println!("  语言：{lang}");
    }
    println!("  IR 版本：{}", info.ir_version);
    println!();
    println!("  文件统计：");
    println!("    Fragment: {}", info.file_counts.fragments);
    println!("    Character: {}", info.file_counts.characters);
    println!("    Location: {}", info.file_counts.locations);
    println!("    Item: {}", info.file_counts.items);

    Ok(())
}

// ============================================================================
// write — AI 续写 Fragment
// ============================================================================

fn cmd_write(
    dir: &str,
    scene_id_str: &str,
    provider_name: Option<&str>,
    model_name: Option<&str>,
    instruction: Option<&str>,
    save: bool,
) -> Result<(), StudioError> {
    let project_dir = PathBuf::from(dir);

    let provider = story_studio_lib::create_provider(
        provider_name.unwrap_or("anthropic"),
        model_name,
        None,
        None,
        false,
        None,
        None,
        None,
        None,
        None,
        None,
    )?;

    println!("正在生成...");
    let result = story_studio_lib::write_fragment(
        &project_dir,
        scene_id_str,
        provider.as_ref(),
        instruction,
    )?;

    println!(
        "✓ 生成完成（{} 个片段，{} tokens）",
        result.drafts.len(),
        result.tokens_used
    );

    if save {
        // 落盘瞬间进项目锁（生成阶段不持锁），与桌面端 / MCP 写操作排队
        let _gate = story_studio_lib::project_lock::ProjectLock::for_root(&project_dir).write();
        match story_studio_lib::save_write_result(&project_dir, scene_id_str, &result) {
            Ok(saved_ids) => {
                println!("✓ 已保存 {} 个 Fragment：", saved_ids.len());
                for id in &saved_ids {
                    println!("  fragments/{id}.md");
                }
                println!("  structure.toml 已更新（Scene {scene_id_str}）");
            }
            Err(e) => {
                eprintln!("✗ 保存失败：{e}");
                // 保存失败时仍然打印内容，不丢失
                for (i, draft) in result.drafts.iter().enumerate() {
                    println!("\n--- 片段 {} ---", i + 1);
                    println!("{}", draft.text);
                }
            }
        }
    } else {
        println!();
        for (i, draft) in result.drafts.iter().enumerate() {
            println!("--- 片段 {} ---", i + 1);
            if !draft.anchors.is_empty() {
                println!(
                    "（anchors: {:?}）",
                    draft
                        .anchors
                        .iter()
                        .map(|a| format!("{}:{}", a.entity, a.role))
                        .collect::<Vec<_>>()
                );
            }
            println!("{}", draft.text);
        }
        println!("\n提示：使用 --save 自动保存到项目");
    }

    Ok(())
}

// ============================================================================
// extract — AI 抽取知识断言
// ============================================================================

fn cmd_extract(
    dir: &str,
    fragment_id_str: &str,
    provider_name: Option<&str>,
    model_name: Option<&str>,
    predicates_str: &str,
) -> Result<(), StudioError> {
    let project_dir = PathBuf::from(dir);

    let provider = story_studio_lib::create_provider(
        provider_name.unwrap_or("anthropic"),
        model_name,
        None,
        None,
        false,
        None,
        None,
        None,
        None,
        None,
        None,
    )?;

    let predicates: Vec<String> = predicates_str
        .split(',')
        .map(|s| s.trim().to_string())
        .collect();

    println!("正在抽取...");
    let result = story_studio_lib::extract_assertions(
        &project_dir,
        fragment_id_str,
        provider.as_ref(),
        &predicates,
    )?;

    if result.drafts.is_empty() {
        println!("✓ 未发现可抽取的断言（{} tokens）", result.tokens_used);
    } else {
        println!(
            "✓ 抽取到 {} 条断言（{} tokens）\n",
            result.drafts.len(),
            result.tokens_used
        );
        for (i, d) in result.drafts.iter().enumerate() {
            println!("  {}. {} {} = {}", i + 1, d.subject, d.predicate, d.object);
            println!("     证据：\"{}\"", d.quote);
            if let Some(y) = d.from_year {
                println!(
                    "     时间：{} - {}",
                    y,
                    d.until_year.map_or("至今".to_string(), |u| u.to_string())
                );
            }
        }
    }

    Ok(())
}

// ============================================================================
// 辅助
// ============================================================================

fn format_location(loc: &story_compiler::SourceLocation) -> String {
    let mut parts = Vec::new();
    if let Some(e) = &loc.entity {
        parts.push(format!("entity:{e}"));
    }
    if let Some(f) = &loc.fragment {
        parts.push(format!("fragment:{f}"));
    }
    if let Some(s) = &loc.structure {
        parts.push(format!("structure:{s}"));
    }
    if let Some(a) = &loc.assertion {
        parts.push(format!("assertion:{a}"));
    }
    parts.join(", ")
}

// ============================================================================
// workflow — 逐章生文流水线
// ============================================================================

/// 从全局配置解析默认 provider/model（-p/-m 参数优先）
fn resolve_provider_defaults(
    provider: Option<&str>,
    model: Option<&str>,
) -> (String, Option<String>) {
    if let Some(p) = provider {
        return (p.to_string(), model.map(String::from));
    }
    let config = story_studio_lib::read_global_ai_config().unwrap_or_default();
    if let Some(p) = config.active_profile() {
        let name = p
            .provider
            .clone()
            .unwrap_or_else(|| "anthropic".to_string());
        let m = model.map(String::from).or_else(|| p.model.clone());
        return (name, m);
    }
    let name = config
        .default_provider
        .unwrap_or_else(|| "anthropic".to_string());
    let m = model
        .map(String::from)
        .or_else(|| config.default_model.clone());
    (name, m)
}

fn cmd_workflow_run(
    dir: &str,
    provider: Option<&str>,
    model: Option<&str>,
    target_words: u32,
    max_chapters: Option<u32>,
) -> Result<(), StudioError> {
    let (provider_name, model_name) = resolve_provider_defaults(provider, model);
    let provider =
        story_studio_lib::create_provider_from_global(&provider_name, model_name.as_deref())?;

    let config = story_studio_lib::WorkflowConfig {
        target_words,
        min_ratio: 0.6,
        max_rewrites: 2,
        max_chapters,
    };

    let report = run_workflow_cli(
        dir,
        provider,
        story_studio_lib::WorkflowAction::Run,
        Some(config),
    )?;
    print_workflow_report(&report);
    Ok(())
}

fn cmd_workflow_action(
    dir: &str,
    action: story_studio_lib::WorkflowAction,
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<(), StudioError> {
    // Approve / Skip 不需要 LLM；Rewrite 需要
    let provider: Box<dyn story_ai_runtime::AiProvider> =
        if matches!(action, story_studio_lib::WorkflowAction::Rewrite) {
            let (provider_name, model_name) = resolve_provider_defaults(provider, model);
            story_studio_lib::create_provider_from_global(&provider_name, model_name.as_deref())?
        } else {
            // 占位 provider（不会被调用）
            story_studio_lib::create_provider(
                "anthropic",
                None,
                None,
                None,
                false,
                None,
                None,
                None,
                None,
                None,
                None,
            )?
        };

    let report = run_workflow_cli(dir, provider, action, None)?;
    print_workflow_report(&report);
    Ok(())
}

fn run_workflow_cli(
    dir: &str,
    provider: Box<dyn story_ai_runtime::AiProvider>,
    action: story_studio_lib::WorkflowAction,
    config: Option<story_studio_lib::WorkflowConfig>,
) -> Result<story_studio_lib::WorkflowReport, StudioError> {
    use std::io::Write as _;
    use std::sync::Arc;

    let dir_owned = dir.to_string();
    let on_event: story_studio_lib::WorkflowEventCallback = Arc::new(move |event| {
        use story_studio_lib::WorkflowEvent as E;
        match &event {
            E::RunStarted { pending, resume } => println!(
                "{}逐章生文流水线（待写 {pending} 章）",
                if *resume { "继续 " } else { "开始 " }
            ),
            E::ChapterStarted { index, title } => {
                println!();
                println!("▶ 第 {index} 章《{title}》");
            }
            E::BeatsGenerated { beats, .. } => {
                println!("  生成 {} 个节拍：{}", beats.len(), beats.join(" / "));
            }
            E::ChapterMaterialized {
                chapter_id,
                scene_id,
                ..
            } => println!("  落实结构 {chapter_id} / {scene_id}"),
            E::Delta { delta, .. } => {
                print!("{delta}");
                let _ = std::io::stdout().flush();
            }
            E::ChapterCommitted {
                fragment_id, words, ..
            } => println!("\n  提交 {fragment_id}（{words} 字）"),
            E::QualityCheck { passed, issues, .. } => {
                if *passed {
                    println!("  质检通过");
                } else {
                    println!("  质检问题（{} 项）：", issues.len());
                    for issue in issues {
                        println!(
                            "    {} {}",
                            if issue.hard { "✗" } else { "⚠" },
                            issue.message
                        );
                    }
                }
            }
            E::ChapterCompleted { .. } => println!("✓ 本章完成"),
            E::Paused {
                index,
                title,
                issues,
                ..
            } => {
                println!();
                println!(
                    "⏸ 第 {index} 章《{title}》暂停待审（{} 项问题）：",
                    issues.len()
                );
                for issue in issues {
                    println!(
                        "    {} {}",
                        if issue.hard { "✗" } else { "⚠" },
                        issue.message
                    );
                }
                println!(
                    "  决策后继续：story-studio workflow approve | rewrite | skip -d {dir_owned}"
                );
            }
            E::Cancelled => println!("\n已取消（进度已保存，可随时 workflow run 续写）"),
            E::Finished {
                outcome,
                completed_this_run,
                remaining,
            } => {
                println!();
                println!(
                    "结束：{outcome}（本次完成 {completed_this_run} 章，剩余 {remaining} 章）"
                );
            }
        }
    });

    story_studio_lib::run_workflow(
        std::path::Path::new(dir),
        Arc::from(provider),
        action,
        config,
        on_event,
        &story_ai_runtime::CancelToken::new(),
    )
}

fn print_workflow_report(report: &story_studio_lib::WorkflowReport) {
    match report.outcome.as_str() {
        "done" => println!("全部章节已完成。"),
        "paused" => {}
        "cancelled" => {}
        "batch_limit" => println!("达到批次上限，剩余章节下次运行继续。"),
        other => println!("结果：{other}"),
    }
}

fn cmd_workflow_status(dir: &str) -> Result<(), StudioError> {
    let state = story_studio_lib::workflow_status(std::path::Path::new(dir))?;
    println!("流水线状态：{}", state.phase);
    println!(
        "  配置：目标 {} 字/章，重写上限 {} 次",
        state.config.target_words, state.config.max_rewrites
    );
    if let Some(pause) = &state.paused {
        println!(
            "  暂停在：第 {} 章《{}》（已重写 {} 次，{} 项问题）",
            pause.index,
            pause.title,
            pause.rewrites_used,
            pause.issues.len()
        );
        for issue in &pause.issues {
            println!(
                "    {} {}",
                if issue.hard { "✗" } else { "⚠" },
                issue.message
            );
        }
        println!("  继续：story-studio workflow approve | rewrite | skip -d {dir}");
    }

    let progress = story_studio_lib::chapter_progress(std::path::Path::new(dir))?;
    if progress.is_empty() {
        println!();
        println!("chapters.toml 尚无章节设计。先用 AI 助手 design_chapters 或手写章节脉络。");
        return Ok(());
    }
    println!();
    println!("章节进度：");
    for c in &progress {
        let mark = match c.status.as_str() {
            "completed" => "✓",
            "writing" => "…",
            _ => "·",
        };
        println!("  {mark} 第 {} 章 {}", c.index, c.title);
    }
    Ok(())
}

// ============================================================================
// tests — run_export 单元回归（不触终端输出）
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use story_studio_lib::mutations::{self, EntityKind};
    use story_studio_lib::ProjectPaths;

    /// 搭一个最小项目：书《测试之书》、一章一景两段正文、一名角色。
    /// 返回（tempdir 守卫、项目根路径字符串）。
    fn project() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = story_studio_lib::create_project(dir.path(), "测试之书").unwrap();
        let p = ProjectPaths::new(&root);
        let chapter = mutations::create_chapter(&p, "第一章 风起").unwrap();
        let scene = mutations::create_scene(&p, &chapter, "雨夜", None).unwrap();
        mutations::create_fragment(&p, &scene, "林风推开门，雨水顺着屋檐滴落。").unwrap();
        mutations::create_fragment(&p, &scene, "屋内烛火摇曳。").unwrap();
        mutations::create_entity(&p, EntityKind::Character, "林风").unwrap();
        (dir, root.display().to_string())
    }

    /// 递归收集目录下所有常规文件：相对路径 → 内容字节（排序后可直接比对）
    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, &format!("{name}/"), out);
                } else if path.is_file() {
                    out.push((name, std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, "", &mut out);
        out.sort();
        out
    }

    /// -f html 无 -o：返回 HTML 内容，不落任何文件
    #[test]
    fn html_without_output_returns_content_and_writes_nothing() {
        let (dir, root) = project();
        let before = snapshot(dir.path());
        let done = run_export(&root, "html", None, false, false).unwrap();
        assert_eq!(done.filename, "manuscript.html");
        assert!(done.content.starts_with("<!DOCTYPE html>"));
        assert!(done.content.contains("测试之书"));
        assert!(done.content.contains("林风推开门"));
        assert_eq!(done.output_path, None);
        assert_eq!(snapshot(dir.path()), before, "无 -o 时不得写任何文件");
    }

    /// -f html -o：文件写入且字节与返回内容一致（中文内容 + 中文空格路径）
    #[test]
    fn html_with_output_writes_file_matching_content() {
        let (_dir, root) = project();
        let out_dir = tempfile::tempdir().unwrap();
        let out_path = out_dir.path().join("成品 小说.html");
        let done = run_export(
            &root,
            "html",
            Some(out_path.to_str().unwrap()),
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            done.output_path.as_deref(),
            Some(out_path.to_str().unwrap())
        );
        assert_eq!(
            std::fs::read(&out_path).unwrap(),
            done.content.as_bytes(),
            "落盘字节与返回内容一致"
        );
        assert!(done.content.contains("林风推开门"));
    }

    /// --appendix 对 html 生效；--indent 对 html 无影响（带与不带逐字节相同）
    #[test]
    fn html_appendix_takes_effect_and_indent_is_ignored() {
        let (_dir, root) = project();
        let with_appendix = run_export(&root, "html", None, true, false).unwrap();
        assert!(with_appendix.content.contains("附录：角色表"));

        let plain = run_export(&root, "html", None, false, false).unwrap();
        assert!(!plain.content.contains("附录：角色表"));

        let indented = run_export(&root, "html", None, false, true).unwrap();
        assert_eq!(
            indented.content, plain.content,
            "--indent 对 html 逐字节无效"
        );
    }

    /// 不存在的项目 → Err（html 与 markdown 同为解析错误，先于任何导出）
    #[test]
    fn missing_project_is_parse_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("不存在").display().to_string();
        for format in ["markdown", "txt", "html"] {
            let err = run_export(&missing, format, None, false, false).unwrap_err();
            assert!(
                matches!(err, StudioError::Parse { .. }),
                "{format} 应报解析错误，实际：{err}"
            );
        }
    }

    /// -o 指向无法写入的路径 → Err(Io)，且不留半成品文件
    #[test]
    fn unwritable_output_is_io_error_and_leaves_no_file() {
        let (_dir, root) = project();
        // 父目录不存在
        let out_dir = tempfile::tempdir().unwrap();
        let orphan = out_dir.path().join("没有这个目录").join("out.md");
        let err = run_export(
            &root,
            "markdown",
            Some(orphan.to_str().unwrap()),
            false,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, StudioError::Io(_)), "实际：{err}");
        assert!(!orphan.exists());
        // 目标路径是一个已存在目录
        let dir_out = tempfile::tempdir().unwrap();
        let err = run_export(
            &root,
            "markdown",
            Some(dir_out.path().to_str().unwrap()),
            false,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, StudioError::Io(_)), "实际：{err}");
        // html 分支的写入失败同样落到 Io（此刻会先被核心占位挡住，合入后生效）
        let err =
            run_export(&root, "html", Some(orphan.to_str().unwrap()), false, false).unwrap_err();
        assert!(matches!(err, StudioError::Io(_)), "实际：{err}");
        assert!(!orphan.exists());
    }

    /// 不支持的格式 → Err(Config)，文案列出 html
    #[test]
    fn unsupported_format_mentions_html() {
        let (_dir, root) = project();
        let err = run_export(&root, "epub", None, false, false).unwrap_err();
        assert!(matches!(err, StudioError::Config(_)), "实际：{err}");
        let msg = err.to_string();
        assert!(msg.contains("html"), "错误文案应含 html，实际：{msg}");
        assert!(msg.contains("markdown") && msg.contains("txt"));
    }

    /// 旧格式兼容：markdown / md / txt 仍返回正确文件名与内容；txt 的 --indent 仍生效
    #[test]
    fn legacy_formats_unchanged() {
        let (_dir, root) = project();

        for format in ["markdown", "md"] {
            let done = run_export(&root, format, None, false, false).unwrap();
            assert_eq!(done.filename, "manuscript.md", "格式 {format}");
            assert!(done.content.contains("第一章 风起"));
            assert!(done.content.contains("林风推开门"));
        }

        let txt_plain = run_export(&root, "txt", None, false, false).unwrap();
        assert_eq!(txt_plain.filename, "manuscript.txt");
        assert!(txt_plain.content.contains("林风推开门"));

        let txt_indent = run_export(&root, "txt", None, false, true).unwrap();
        assert_ne!(
            txt_indent.content, txt_plain.content,
            "--indent 必须改变 txt 输出"
        );
        assert!(
            txt_indent.content.contains("\u{3000}\u{3000}林风推开门"),
            "缩进版段首应有两个全角空格"
        );
    }

    /// Unicode 输出路径（含中文 / 空格）可写入
    #[test]
    fn unicode_output_path_writes() {
        let (_dir, root) = project();
        let out_dir = tempfile::tempdir().unwrap();
        let out_path = out_dir.path().join("我的 小说 成品.txt");
        let done = run_export(&root, "txt", Some(out_path.to_str().unwrap()), false, true).unwrap();
        assert_eq!(
            std::fs::read(&out_path).unwrap(),
            done.content.as_bytes(),
            "中文空格路径落盘与返回一致"
        );
    }
}

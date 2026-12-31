# RFC 索引

Story Studio 的设计文档集。RFC-0001 ~ RFC-0018 写于 2026-07-10 ~ 07-12，
先于代码仓库（2026-09-30 初始化）近三个月，是 crates/ 下 48 个源文件注释中
`RFC-xxxx §x.x` 引用的出处。

状态于 2026-10-12 对照代码库逐篇核对；RFC-0009 / 0012 的时间线部分于 2026-12-24
随「全书故事时间线」落地更新，RFC-0012 的 §3.3 / §3.4 于 2026-12-27 随时间线入口的
「出场热度 / 叙事结构」视图更新，RFC-0013 于 2026-12-28 随「HTML 成品导出」落地更新
（并补记此前已落地但漏记的 TXT 导出），RFC-0005 于 2026-12-29 随「全书审稿工作台」更新。RFC-0019 起为代码期设计文档
（为已落地功能补设计，或为新功能先立设计再实现）。

## 状态一览

| RFC | 标题 | 状态 | 备注 |
|-----|------|------|------|
| [0001](RFC-0001.md) | 愿景与总体架构 | ✅ Implemented | 四层架构与双索引均已落地 |
| [0002](RFC-0002.md) | Story IR | ✅ Implemented | crates/ir，双图 + 三重 ID |
| [0003](RFC-0003.md) | Project Format | ✅ Implemented | crates/project-format，被引用最多 |
| [0004](RFC-0004.md) | Compiler | ✅ Implemented | Rule / RuleRegistry / DryRun |
| [0005](RFC-0005.md) | Diagnostics | ⚠️ Partially | §6.2 规则禁用与项目级单条忽略已落地（桌面面板 + compiler.toml）；§7 修复建议以按规则的静态建议落地、§9 新增审稿工作台与导出前检查两个消费方（见文内落地注记；2026-12-30 审稿返修：问题稳定键含证据摘要）；§6.1 内联抑制与 QuickFix 自动修复未做 |
| [0006](RFC-0006.md) | Parser | ✅ Implemented | 解析管线 + 确定性实体链接 |
| [0007](RFC-0007.md) | Scene Model | ✅ Implemented | POV / Mood / 故事时间 |
| [0008](RFC-0008.md) | Character Model | ✅ Implemented | 自定义属性随插件系统未做 |
| [0009](RFC-0009.md) | Timeline | ✅ Implemented | StoryTime + 纪元历法；全书时间线查询已落地（studio-lib 场景索引，见文内落地注记） |
| [0010](RFC-0010.md) | AI Runtime | ✅ Implemented | 配置形态已演进为全局档案制（见文内说明） |
| [0011](RFC-0011.md) | Plugin System | ❌ Not Implemented | RFC 自身声明 v0.1 不做，trait 已预留 |
| [0012](RFC-0012.md) | Graph | ⚠️ Partially | §3.1 关系图、§3.2 时间线视图（桌面端中央视图 + CLI `timeline` + Agent 工具 `get_story_timeline`）、§3.3 出场热度图与 §3.4 叙事结构视图均已落地（后两者是时间线入口下的只读桌面视图，见文内落地注记）；§4 统一图数据模型与 §5.2 图筛选未做 |
| [0013](RFC-0013.md) | Export | ⚠️ Partially | Markdown / TXT / HTML 三种导出器已落地（§8 有落地注记：HTML 为单文件离线阅读版，含目录、内嵌样式与打印样式）；EPUB / PDF、§5 Keep 模式与 §6 导出前 Error 阻断未做 |
| [0014](RFC-0014.md) | World Model | ✅ Implemented | Location / Item / Organization |
| [0015](RFC-0015.md) | Knowledge Extraction & Evidence Mode | ✅ Implemented | 断言 / 证据 / 抽取提交链路 |
| [0016](RFC-0016.md) | Story Outline | ✅ Implemented | outline.toml + 续排大纲 |
| [0017](RFC-0017.md) | Narrative Threads | ✅ Implemented | threads.toml + 状态推导；伏笔沉寂预警与桌面「伏笔追踪」看板共用一份只读查询（§7.4 有落地注记） |
| [0018](RFC-0018.md) | Story Mechanics | ❌ Not Implemented | 现有豁免均为规则内硬编码特例 |
| [0019](RFC-0019.md) | File Watch & Live Sync | ✅ Implemented | Phase 1 落地；Phase 2 可选项 L3 记账 / 聚焦兜底未做，冲突 diff 视图已随冲突对话框提前落地（§8.3 有落地注记） |
| [0020](RFC-0020.md) | 全书查找替换与批量修订 | ✅ Implemented | 预览与执行分离（计划只在 Rust 算、执行前按指纹复核）、批次事务（快照先行 / 逐片段原子写 + 进度日志 / 失败回滚 / 崩溃识别与恢复）、全有或全无的撤销、前端草稿与撤销栈防线（2026-12-31 落地） |

0001 ~ 0018 合计：Implemented 12 / Partially 3 / Not Implemented 2；
0019 起为 Draft / Implemented 状态随实现更新。

## 状态含义

- **Implemented** —— 设计已按本文档落地（细节偏差见文内 Status 注记）。
- **Partially Implemented** —— 核心落地，未实现部分在文内 Status 注记中标明。
- **Not Implemented** —— 仅有设计，代码中没有对应实现。

## 未走 RFC 的功能

RFC-0001 ~ 0018 覆盖 2026-07 的基础设计期。此后（尤其 2026-09 仓库初始化后）
大量功能直接开发、未补 RFC，主要包括：

- **MCP 服务**（crates/mcp）—— 向外部 Agent 暴露书籍的读写工具集，
  含会话持久化与跨进程读写闸门
- **AI 工作流** —— AI 建书向导、逐章成书、续排大纲、妙笔对话、续写、
  AI 检测报告；按用途分配模型
- **编辑器可靠性** —— IME 组词保护、保存单飞互斥、片段版本历史、
  取证日志、写入回读校验
- **桌面端体验** —— 码字统计双账本、整章阅读视图、全文检索、
  提示词覆盖、AI 档案设置页、水墨主题
- **全书故事时间线** —— 场景索引（`crates/studio-lib/src/scene_index.rs`）与
  排布语义（`studio-lib::timeline`）补齐了 RFC-0009 / 0012 只写了设计的时间线部分；
  权威描述见 `app/README.md` 与代码本身

这些功能的权威描述在 `app/README.md` 与代码本身。RFC-0019 即为其中
**MCP 服务的前端可感知性**补的第一份设计文档，RFC-0020 为**全书查找替换与批量修订**
（正文批量写入的事务与恢复）补的设计文档；其余若需补档，从 RFC-0021 起编号。

# 文档策略

本页规定 ZenUI 文档的类型、真相来源、更新与归档规则。它面向维护者与 agent；具体操作流程见 [docs 技能](../../.agents/skills/docs/SKILL.md)，文档入口见 [文档地图](../README.md)。

## 原则

1. **一条事实一个 canonical home。** 同一规则只在一个页面定义，其他页面链接；禁止平行副本。
2. **能生成的不要手写。** 索引、crate/依赖表、状态页、验收索引由文件树、front matter 或 `cargo metadata` 产生或校验。
3. **能执行的不要只靠 review。** 示例、命令、路径、测试名、链接、架构表由脚本或测试验证。
4. **应冻结的不要改写。** ADR、设计快照、验收记录与证据在记录后保持不变。
5. **手写只保留 why、边界与取舍。** 代码事实、API 契约与行为本身由源码、rustdoc 和测试承载。

## 文档类型

| 类型 | 位置 | 更新方式 | 过期处理 |
| --- | --- | --- | --- |
| 当前能力 | `docs/status.md` | 能力变化时更新；每行链到测试或验收 | 旧结论进验收/路由图；不保留旧副本 |
| 用户指南 | `docs/guide/` | 与公共 API / 行为同 PR 更新 | 改或删；不归档教程 |
| 参考 | `docs/reference/` | 与实现同 PR 更新 | 与实现不一致即修 |
| 当前架构 | `ARCHITECTURE.md`、`docs/internals/` | 代码变化同 PR 更新 | 历史进 `docs/design/archive/` 或删除 |
| 决策 | `docs/adr/` | append-only；新 ADR 取代旧 ADR | 旧 ADR 标 `superseded` / `superseded-in-part` |
| 设计 | `docs/design/` | 实现前/中更新；实现后冻结 | 标 `implemented` 或 `superseded`；原文归档 |
| 验收记录 | `docs/acceptance/` | 新运行新建记录；不改旧记录 | 新记录取代时归档；能被测试覆盖时退役 |
| 证据 | `docs/acceptance/evidence/` | 只追加、不修改 | 删除无引用文件；达到预算后迁移 |
| 生成物 | `docs/README.md`、`docs/adr/README.md`、验收索引 | 由脚本生成或校验 | 重新生成；不手改 |
| 代理约定 | `AGENTS.md`、`docs/agents/` | 工具/流程变化时更新 | 季度复核；超长下沉技能 |

## 当前页规则

当前页（`status.md`、`guide/`、`reference/`、`internals/`、`ARCHITECTURE.md`）只描述今天的行为：

- 不写“将来会”“计划中”；计划属于 [路线图](../product/路线图.md) 或 issue。
- 行为依据是测试、ADR 或不变量，不是设计草案、验收记录或 issue 编号。
- 每一条无法由测试直接证明的声明，链接到具体验收记录或残余检查。
- 同一个主题已有页面时，改旧页；不要新建平行入口。

## ADR

ADR 是短决策记录，不是设计指南。最小 front matter：

```yaml
---
status: accepted        # proposed / accepted / rejected / deprecated / superseded / superseded-in-part
date: 2026-11-25        # 决定日期，不是最后编辑日期
supersedes: [0008]      # 可选
superseded_by: [0016]   # 可选
---
```

- 正文只写背景、决策、后果与考虑过的选项；长设计链接到 `docs/design/`。
- 接受后不改正文。状态、日期、取代关系可以更新；实质变更写新 ADR，两边登记。
- 索引在 [docs/adr/README.md](../adr/README.md)，由 front matter 生成或校验；编号不复用，允许缺号。

## 设计

设计文档写目标、非目标、边界与取舍，不把目标写成现状。最小 front matter：

```yaml
---
status: draft           # draft / proposed / accepted / implemented / superseded
date: 2026-11-26
implemented_by: "#452"  # 可选
---
```

- 实现后标 `implemented` 并冻结；当前行为写回 `ARCHITECTURE.md`、`internals/` 或 `guide/`。
- 被取代时标 `superseded`，原文保留；不要删除历史设计。
- 当前页不得把设计文档的章节号当作行为依据。

## 验收

验收记录冻结在 baseline commit。front matter：

```yaml
---
kind: record            # record / protocol / matrix
status: historical      # historical / current
date: 2026-11-24
baseline: ac58dcd       # record 必填；没有功能基线时写 none
evidence: evidence/     # 有截图/日志时填写
---
```

- 记录写清环境、步骤、读数、证据和未覆盖边界；不写“当前能力”。
- 新运行优先用 [验收记录模板](../../.github/ISSUE_TEMPLATE/acceptance.yml) 记录在 GitHub issue；仓库只保留需要长期离线审计的里程碑摘要。
- 不改旧记录；被新记录取代时移入 `archive/` 或标 `superseded`。
- 能用自动化测试覆盖的行为写成测试，不再新增验收文档。
- 证据目录按能力命名；新增文件必须被引用或在 `manifest.json` 中登记。

## 代码块

- 每个 Rust/shell 代码块必须有可执行标记：`rust,compile` 或 `rust,ignore`，`sh,run` 或 `sh,ignore`。裸 `rust`/`sh` 由 `check-docs` 拒绝。
- `compile`/`run` 表示由文档示例工具执行；`ignore` 表示未纳入执行验证。新增或修改示例时优先转成 `compile`/`run`。
- 目标设计、历史验收与伪代码使用 `rust,ignore`；它们不承诺编译。

## 注释

- 公共 API：`///` 写调用契约、`# Errors`、`# Panics`、`# Safety` 与可运行示例。
- 内部：`//` 只写 why、不变量、生命周期、跨阶段时序、缓存键、失效、所有权与非显然外部约束。
- 不用 `§`、`docs/…` 或 issue 编号替代局部解释；ADR 引用只在局部说明之后作为精确出处。
- 修改契约时同步检查同一函数的每个相关分支与必要调用方。

## 更新与归档

- 行为/API/命令变化：更新 canonical 页，并在 PR 写 `Verified by:`。
- 纯重构、格式化、依赖升级：不要求文档 diff；不要制造空话。
- 新决策：新 ADR；旧 ADR 只改状态与取代链接。
- 设计实现：标 `implemented`，把当前行为写回架构/指南，原文冻结。
- 旧页被取代：删除或归档，修所有入链；不要留下第二份“当前”。
- 每个里程碑：更新 `status.md` 与路线图，复核 design 的 implemented 状态，清理孤儿证据。

## 完成定义

1. `cargo run -p xtask --locked -- check-docs` 通过；
2. 新/改文档已进入 `docs/README.md` 的索引；
3. 旧页已删除、归档或标 `superseded`；
4. PR 写明 `Docs:`、`Verified by:` 与必要的 `Supersedes:`。

## 例外

`docs/check-allowlist.json` 的每条例外必须包含 `rule`、`path`、`reason`、`owner`、`expires`。缺少 `reason` 或 `expires` 的例外直接失败；到期后必须清理或修复。

公共项 rustdoc 覆盖仍是迁移期债务：`check-docs` 对未启用 `missing_docs` 的 SDK crate 报告警告。启用 lint 前先补齐对应 crate 的公共项文档，再把 crate 根改为 `#![deny(missing_docs)]`。

## 反模式

- 让 agent 全量重写文档；只改受影响的 canonical 页。
- 用 `last_updated` 日期当保鲜；用 baseline + `Verified by`。
- 把所有规则塞进 `AGENTS.md`；根文件只放地图与硬规则。
- 为每个 PR 强制文档 diff；只对行为变化要求。
- 把验收截图当 living 文档；它是冻结证据。
- 在 accepted ADR 上原地改写；新 ADR + 双向链接。
- 只检查本次改动的 Markdown；必须全仓扫描。
- 文档只增不减；日常小步维护，季度清理。

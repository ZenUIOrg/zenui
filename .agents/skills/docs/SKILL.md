---
name: docs
description: 选择 ZenUI 文档类型、找到 canonical 页面、更新索引、运行 check-docs 并归档旧页。创建或修改 README、docs/、ADR、设计、验收记录、AGENTS.md 或源码注释时使用。
---

# ZenUI 文档

按生命周期处理文档，不按文件位置猜。先读 `docs/README.md` 与 `docs/agents/doc-policy.md`。

## 1. 分类

确定要改的是哪一类：

- **current**：`status.md`、`guide/`、`reference/`、`internals/`、`ARCHITECTURE.md`。描述今天的行为。
- **design**：`design/`。目标模型；实现后冻结。
- **decision**：`adr/`。接受后不改正文。
- **record**：`acceptance/` 与证据。冻结在 baseline commit。
- **generated**：`docs/README.md`、`docs/adr/README.md`、验收索引。只改生成器或索引脚本，不手改结果。

## 2. 找 canonical

搜索标题、术语与相邻模块。已有同主题页面就改它；不要新建平行副本。没有页面时：

- 用户任务 → `docs/guide/`
- 语法参考 → `docs/reference/`
- 当前实现/门禁/验证 → `docs/internals/`
- 决策 → `docs/adr/`（新编号，不改旧正文）
- 未实现的目标设计 → `docs/design/`
- 实机验收 → `docs/acceptance/`（新记录）
- 流程/约定 → `docs/agents/`

## 3. 写

- **current**：先写行为、边界与失败路径，再附 `Verified by:` 命令或测试路径；不写“将来/计划”。
- **ADR**：用 `status` / `date` / `supersedes` / `superseded_by` front matter；正文只写背景、决策、后果、选项。接受后只改元数据。
- **design**：写目标、非目标、取舍；实现后标 `implemented` 并冻结。
- **record**：写 `kind` / `status` / `date` / `baseline` / `evidence`；写环境、步骤、读数、边界；不改旧记录。

## 4. 索引

运行 `cargo run -p xtask --locked -- check-docs`。检查失败时，按提示更新 `docs/README.md`、ADR 索引或验收索引；不要手工绕过。

## 5. 检查

```sh
cargo run -p xtask --locked -- check-docs
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
```

改了公共项时再跑 `cargo test --workspace --locked`。`check-docs` 失败不允许用删除检查的方式通过；例外写进 `docs/check-allowlist.json`，必须带 `reason` 与 `expires`。

## 6. 归档

- 旧 ADR：不改正文，标 `superseded` / `superseded-in-part`，在新 ADR 登记 `supersedes`。
- 旧设计：标 `implemented` 或 `superseded`，当前行为写回 current 页面。
- 旧验收：新运行新建记录；被取代时移入 archive 或标 `superseded`。
- 无历史价值的 current 页：删除并修所有入链；不要留下“旧版”。

完成判据：`check-docs` 通过；索引已更新；旧页已删除、归档或标 `superseded`；PR 写明 `Docs:` 与 `Verified by:`。

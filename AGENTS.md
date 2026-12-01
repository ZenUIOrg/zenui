# AGENTS.md

ZenUI 是用 Rust 写原生桌面界面的框架；Windows 优先，pre-1.0，未发布 crates.io。
文档地图：`docs/README.md`。先读它，再动手。

## 文档

- 当前事实只放在一个 canonical 页面；已有同主题页面就改它，不建平行副本。
- 当前页的行为依据是测试、ADR 或不变量，不是设计草案、验收记录或 issue 编号。
- ADR accepted 后不改正文；变更写新 ADR，两边登记 `supersedes` / `superseded_by`。
- 设计实现后标 `implemented` 并冻结；当前行为写回 architecture / guide。
- 验收记录冻结在 baseline commit；新运行新建记录，不改旧记录。
- 注释只写 why / invariant；不用 `§`、`docs/…`、issue 编号替代局部解释。
- 行为变化 PR 更新对应 canonical 页；纯重构不制造文档 diff。

完成定义：

1. `cargo run -p xtask --locked -- check-docs` 通过；
2. 新/改文档已进入 `docs/README.md` 的索引；
3. 旧页已删除、归档或标 `superseded`；
4. PR 写明 `Verified by:` 命令或 baseline commit。

## 工作流

### Issue tracker

Issue 在 GitHub Issues（`ZenUIOrg/zenui`），使用 `gh` CLI。详见 `docs/agents/issue-tracker.md`。

### Triage labels

使用五个默认标签（`needs-triage`、`needs-info`、`ready-for-agent`、`ready-for-human`、`wontfix`）。详见 `docs/agents/triage-labels.md`。

### Domain docs

单上下文布局：仓库根 `GLOSSARY.md` + `docs/adr/`。详见 `docs/agents/domain.md`。

### Docs

`docs/README.md` 是文档地图；`docs/agents/doc-policy.md` 是类型、模板与归档规则；`.agents/skills/docs/SKILL.md` 是操作流程。

## 检查

`CONTRIBUTING.md` 的必做检查 + `check-docs`。只改文档时至少运行 `check-docs`。

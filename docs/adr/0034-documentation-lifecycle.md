---
status: accepted
date: 2026-12-01
---

# 文档按生命周期分区，并让可判定的事实进入 check-docs

## 背景

仓库文档同时承载当前能力、实现架构、设计提案、已接受的 ADR 与实机验收证据。它们的更新方式相反：当前文档必须随代码变化，ADRs 接受后不可改写，验收记录冻结在 baseline commit，设计在实现后冻结。此前这些内容混在 `docs/实现/`，索引靠 README 手工维护，导致旧文档被当作现状、验收截图与用户指南混读、270 KB 的设计方案被源码注释引用。

维护者与 agent 都直接读这些文档。Agent 没有跨会话记忆，读到旧文档就会按旧系统行动；仅靠提示词要求“记得更新文档”无法阻止这一点。

## 决策

- 文档按生命周期分区：`guide/`、`reference/`、`internals/`、`design/`、`adr/`、`acceptance/`、`product/`、`agents/`；`docs/README.md` 是唯一地图，`docs/status.md` 是唯一的当前能力摘要。
- 一条事实只有一个 canonical home。当前页不把设计草案、验收记录或 issue 编号当作行为依据；行为依据是测试、ADR 或不变量。
- ADR 是 append-only 的短决策记录，带 `status` / `date` / `supersedes` / `superseded_by`；接受后不改正文。设计实现后标 `implemented` 并冻结；验收记录冻结在 baseline commit。
- `xtask check-docs` 检查可机械判定的事实：全仓相对链接、`docs/README.md` 可达性、ADR/验收元数据与取代回链、证据引用与预算、`ARCHITECTURE.md` 的 crate 集合，以及源码注释中的 `§`/`docs/` 历史引用。不能判定的散文准确性留给 review。
- `AGENTS.md` 只放地图、不可协商规则与完成定义；文档类型、模板与归档规则在 `docs/agents/doc-policy.md`，操作流程在 `.agents/skills/docs/SKILL.md`。
- 能由测试覆盖的行为写成测试；验收记录只保留测试覆盖不到的实机残余，运行证据优先放 PR / issue / release，而不是继续堆积在 `docs/`。

## 后果

- `docs/` 从混装目录变为生命周期分区；旧验收记录冻结并加历史横幅，README 只保留产品门面与入口。
- `check-docs` 进入 CI；新增文档必须被索引收录，ADR/验收必须有元数据，注释不得新增历史引用。
- 迁移期债务保留：27 条源码注释的 issue 编号进入 `docs/check-allowlist.json`（到期 2027-06-01）；7 个 SDK crate 未启用 `missing_docs` lint，仍由 `check-docs` 警告。它们是后续 ratchet 项，不阻塞本次结构迁移。
- 文档站延后到出现外部用户或首个发布；当前用 `docs/README.md` 与相对链接提供导航。
- `zenui-test` 的公共测试宿主是后续独立工程；它覆盖一条能力后，对应验收记录退役为测试链接。

## 考虑过的选项

- **继续把 README 当唯一索引**：每次新增页面都要改 README，旧页面无法判断是否过期。拒绝。
- **先上 mdBook 文档站**：会放大现有的信息架构问题，并增加构建与部署维护；样本中的项目在站点之前已有清晰分层。延迟。
- **把所有设计文档转成 ADR**：ADR 是短决策记录，长设计会失去可读性；方案拆成 ADR、internals、路线图和 design/archive。拒绝。
- **为每个 PR 强制文档 diff**：纯重构和依赖升级会被迫制造空话。只对行为、API、命令、决策与验收要求文档更新。拒绝。
- **用日期字段判断新鲜度**：日期会撒谎；用 baseline commit、测试和 `Verified by` 命令。拒绝。

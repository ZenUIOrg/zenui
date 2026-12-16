---
name: zenui-engine-invariants
description: >-
  Anti-divergence engineering checklist for ZenUI crates/css, crates/style, and
  crates/tailwind: single-source-of-truth validation without shadow replicas or
  divergent fast paths, two-phase atomic interning with fixed lock order and
  ABA-free dry runs, parallel-safe global pool tests, ADR-0086 3-tier boundary,
  and Tier-1 API purity. Use when editing CSS parsing, cascade/resolve,
  CapabilityMatrix gates, SheetBuilder/interners, or Tailwind lowering.
---

# ZenUI 样式引擎与 Tailwind 下沉工程清单

修改 `crates/css`、`crates/style` 或 `crates/tailwind` 时，用本清单从结构上消除多入口漂移、全局池泄漏与并行测试竞态。

## 1. 单一真值源（禁止影子校验器与快路径分叉）

- **检查与执行共享核心**：干跑检查入口（如 `check_capability`、`compile_checked`、`compile_candidates_checked`、`LoweredSheetChecker`）必须直接复用真实构建路径（`LoweredSheetBuilder` / `SheetBuilder` / `LowerSink`）的 Phase 1 校验与规范排序管线，不手写平行预算器或启发式选择器检查副本。
- **慎用快路径**：任何针对“扁平/简单输入”的跳过逻辑都必须可证明与慢路径观察等价（含转义、`\`/`\0`、定界符、`AtRoot`、批预算与排序顺序）；无法一眼证明等价时，直接走统一核心，删除快路径。
- **跨入口一致性矩阵**：新增或修改预算/门禁时，同步验证全部入口（`check_stylesheet_css` / `parse_css` / `evaluate_supports_css` 与 Tailwind 全部 5 个编译/下沉入口：`check_capability`、`compile_checked`、`compile_candidates_checked`、`lower_candidates_checked`、`lower_candidates`）在相同边界上的 `Ok`/`Err` 行为与错误归因一致。

## 2. 两阶段事务提交、固定锁序与无 ABA 干跑

- **Phase 1 纯预备 + Phase 2 原子提交**：批量构建与下沉（`ingest_parsed_sheet`、`LoweredSheetBuilder::finish`、`parse_inline_decls`）先完成全部语法/能力/确定性上限校验，再通过 `Decl::commit_prepared_batch` 按固定锁序（`PROP_INTERNER -> VALUE_POOL`）一次性原子提交；任一错误必须保证对全局驻留池与构造器本身均**零写入、零半截变更**。
- **干跑零全局锁**：干跑校验路径传 `check_global_capacity = false`，仅执行确定性名称/值/编码键字节上限检查，绝不锁或写全局驻留池。
- **防 ABA 指针复用**：干跑模式会丢弃临时 `Arc` 切片；严禁将已释放对象的 `Arc::as_ptr()` 存入去重集合，按语义键（如非匿名无条件层名 + 单调匿名批次号）追踪。

## 3. 并行安全的全局池测试规范

- **禁止全局计数快照断言**：进程全局 `PROP_INTERNER` / `VALUE_POOL` 会被默认并发的 sibling 单测同时写入，严禁使用 `pool_len() == before` 断言零写入。
- **唯一哨兵探针 + 正例对照**：使用每用例全局唯一的属性名/值哨兵，通过只读探针（`CustomPropId::lookup_existing`、`value_pool_contains_decl`、`value_pool_contains_key_substring`）断言失败或干跑路径未写入，并紧跟一个成功提交的正例断言探针确实返回 `true`，杜绝重言式假绿。
- **避免耗尽进程级全局上限**：测试 65,536 边界时，让干跑验证通过边界、让构建路径在 65,537 提前失败于 `finish()` 之前，避免单测把 65,536 个名字写进全局表拖垮同进程其他测试。

## 4. ADR-0086 三层边界与 Tier-1 纯度

- **遵循 [ADR-0086](../../../docs/adr/0086-css-compatibility-boundary-and-verification-profile.md)**：
  - `Tier-A (CURRENT)`：硬阻断，闭默认，绝不因 `FULL_CASCADE` 解析或 Tailwind 变体下沉绕过；3D 变换与废弃系统色等 `Tier-C` 项为 `Unsupported` 而非 `Deferred`。
  - `Tier-B (FULL_CASCADE)`：锚定钉死版本 Tailwind 4.3.5 向量、643 条语料与安全/DoS/确定性 `Eq`/零 panic 不变量；W3C 规范优先于 Blink 私有怪癖，不新增零语料命中的浏览器长尾。
- **Tier-1 硬约束**：`#![forbid(unsafe_code)]`、`#![deny(missing_docs)]`、`zenui-style` 不依赖 `zenui-tailwind` 且公共签名零 `zenui_css` 类型、`Sheet: Copy`、所有新公共错误枚举 `#[non_exhaustive]`、递归 AST/求值器使用显式迭代栈防栈溢出。

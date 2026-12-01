---
status: proposed
date: 2026-12-01
---

# 类型化词汇与语义：单一 registry、封闭 Role、快照 Semantics

## 背景

当前 `view!` 的 intrinsic、属性、事件、`role` 与 `aria:*` 分散在宏、renderer 与 UIA 映射中。`role` 是字符串，未知值静默落到 Group/Custom；`SnapshotSemantics` 只承载 focusable、actions 与 toggle。组件库需要 radio、switch、combobox、tab、dialog、tree 等角色与状态，字符串路径既没有编译期保护，也无法保证 UIA 映射完整。

## 决策

- 建立单一 vocabulary registry：intrinsic tag、`AttrKey`、`EventKey`、`Role`、semantic state、UIA 映射与样式 token 键。宏、presentation、render 与 UIA 共用这份登记。
- `Role` 是封闭枚举；未知角色是编译错误。语义状态是类型化字段（selected、expanded、checked、pressed、readonly、required、invalid、value range、level、orientation），不再存放在任意 `aria:*` 字符串里。
- `view!` 在展开期按 registry 校验标签、属性、事件与角色；`SnapshotSemantics` 携带完整语义；UIA 对 `Role` 做穷举映射，新增角色必须同时补齐映射。
- `aria:label` 保留为名称来源之一，但它进入类型化 `Semantics.label`，不是匿名属性。
- 迁移采用 expand–contract：先并存类型化路径与旧字符串，再迁移消费者，最后删除旧路径。

## 后果

- 未知角色/状态不会静默降级；组件、场景与 UIA 的语义来源唯一。
- 这是公共 view/presentation 契约的破坏性变更；pre-1.0 内完成，并更新编译失败快照、指南与 conformance。
- 宏与 renderer 不再各自维护 intrinsic 列表；新增标签或属性只有一处登记。
- 新角色需要同时提供 ControlType、Pattern、Property 与 Event 映射及测试。

## 考虑过的选项

- **只给字符串 role 加白名单**：仍无法表达类型化状态，UIA 映射继续靠字符串猜。
- **保留独立语义树**：会形成第二份与快照竞争的界面权威。
- **使用 CSS 风格任意属性**：与 ZenUI 的封闭词汇和编译期诊断冲突。

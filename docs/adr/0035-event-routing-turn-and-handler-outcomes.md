---
status: accepted
date: 2026-12-01
---

# 事件路由、turn 与处理器结果契约

## 背景

指针与键盘输入需要一条可预测的路由；UIA、菜单、拖放与文本编辑有各自语义，但不能各自发明错误与 flush 通道。处理器可能返回 `Err` 或 panic，宿主还需要知道是否应该执行原生默认动作。ADR-0004 只固定原生输入按稳定 Node ID 派发，ADR-0012/0013/0016 只覆盖 UIA、菜单/托盘与拖放；没有 ADR 记录路由策略、turn 报告与默认动作分层。

## 决策

- `Intent` 是唯一的**路由型**用户输入入口，当前载荷为 Click、Activate、Press 与 KeyDown。菜单命令、拖放、UIA 动作与文本原语是独立入口，共享 turn 报告与 flush 通道，但不伪装成 `Intent`。
- 默认路由是 closest-wins：命中节点自身有处理器就运行，否则沿父链找最近的有处理器祖先；交互控件即使没有处理器也阻断穿透，禁用子树整次不派发。
- capture/target/bubble 使用固定锚点：capture 从根到命中节点，target 运行 closest 普通处理器一次，bubble 从命中节点父级到根。`consume` 停止后续阶段与默认动作，`prevent_default` 只跳过默认。
- 直接原语（`click_node`、`change_node`、`replace_text_node`、`type_text_node`、`set_selection_node`、`focus_node`、`submit_node`、`keydown_node`）只执行节点本地默认，不回溯祖先、不执行 capture/bubble，也不执行 `type=submit` 表单默认；`activate_node` 是路由原语。
- `TurnReport { outcome, errors, reveal, changed }` 是一次 turn 的唯一报告。`HandlerOutcome::Err` 与 panic 都停止本事件剩余处理器与默认动作，但保留已提交写入并继续 flush。
- 默认动作按 L0 IME → L1 不可路由编辑键 → L2 菜单 accelerator → L3 用户 keydown → L4 控件默认 → L5 宿主默认分层。用户 keydown consume 后，宿主用 `CharSuppression` 丢弃对应 `WM_CHAR`。
- `TurnBudget` 默认 1024 个处理器、64 个窗口/会话请求、8 轮结构结算。处理器内再次派发进入 FIFO；直接原语在 Event/Delivery/Binding/Memo 内调用返回 `DispatchError::Reentrant`。
- 一个 `drive_tasks` 批次是一个 Delivery turn，批次末 flush 一次；首个失败停止本批次后续 step，但已提交写入仍在批次末 flush。
- `changed` 比较 turn 开始与收尾提交后的已提交帧，而不是派发前后的本地帧；焦点、caret/selection、preedit、文本帧、复选框值、挂载结构、纯文本/属性/样式都参与比较。
- 窗口处理器与 `Drop` 只属于窗口；元素 `Drop` 是编译错误。

## 后果

- 宿主用 `TurnReport.outcome` 决定原生默认，用 `errors` 禁止默认；菜单、拖放、UIA 与文本输入共享同一报告与 flush 规则。
- 事件语义以本 ADR、[响应式与呈现](../internals/响应式与呈现.md) 与测试为准；方案文档的历史章节不再作为依据。
- 统一所有入口为一个 `Intent` 枚举被拒绝，因为 UIA 的 SetSelection/Scroll 与菜单命令语义不同。

## 考虑过的选项

- **完整 DOM 冒泡**：行点击与行内按钮会双重执行，且没有稳定锚点。拒绝。
- **所有输入统一为一个 `Intent` 枚举**：UIA、菜单与拖放的载荷和行为不同，统一会迫使它们伪装成节点事件。拒绝。
- **处理器返回 `bool`**：无法承载 `Err`、`WriteOp` 与 panic 恢复。拒绝。
- **turn 内重入执行**：嵌套派发会让默认动作与错误报告失去单一顺序。拒绝；改为 FIFO 排队。

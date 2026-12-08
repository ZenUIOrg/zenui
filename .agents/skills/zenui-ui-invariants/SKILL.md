---
name: zenui-ui-invariants
description: >-
  Engineering checklist for ZenUI crates/ui, crates/behavior, and crates/runtime changes:
  ElementRef/active_descendant phase & Unbound handling, cx.observe_open memo dirty
  tracking without endpoint dedupe, panic-safe controlled signal reads, RefCell borrow
  release, early-return interaction audits, honest ChangeReason/ChangeSource, and
  non-tautological deterministic tests. Use when editing ZenUI widgets, controllers,
  accessibility relations, reactive observations, or writing widget regression tests.
---

# ZenUI 组件与行为内核工程清单

修改 `crates/ui`、`crates/behavior` 或 `crates/runtime` 交互与无障碍同步逻辑，或编写回归测试时，逐项对照以下不变量。

## 1. `active_descendant` 与 `ElementRef` 时序

- **阶段约束**：`set_active_descendant` / `clear_active_descendant` 仅在 `Phase::Event` 与 `Delivery` 合法；`Setup` / `Cleanup` 调用会返回 `Reentrant`。
- **`Unbound` 必须清旧指针**：当放宽 `show(visible)` 过滤或动态挂载使原本未挂载的行在同 turn 成为 active 时，`set_active_descendant` 可能返回 `Err(ElementRefError::Unbound)`。失败分支必须先调用 `clear_active_descendant()`（防止 UIA 悬空指向旧的已挂载非高亮行），再经 `OpenObservation::request()` 安排挂载后同步。
- **防重同步循环**：在观察回调中执行 `sync_active_descendant` 时，用 RAII 标志（如 `in_active_observation`）阻止内部再次调用 `OpenObservation::request()`，避免触发 `MAX_ROUNDS` / `BudgetExceeded`。

## 2. `cx.observe_open` 观测 `Memo` 与空闲零成本

- **不要在观测 `Memo<bool>` 内做端点值去重**：不要用 `last_key` / `last_obs` 抑制看似相同的 `(open, active)` 端点。外部受控 signal 经多 turn 往返（如 `"" -> "close" -> ""`、`Some -> None -> Some`）或 `ArrowDown` 后直接写 `query_sig` 会回到相同逻辑端点，但底层行 `NodeId` 代际已变；端点去重会吞掉必要同步。直接依赖 runtime memo 的脏追踪即可。
- **关闭空闲零交付**：用 `open || last_open.replace(false)` 或 `if open` 门控 parity 翻转，确保组件关闭且无关受控输入变化时零交付、零树修订（`!report.changed()`）。

## 3. 受控信号、借用与清理安全

- **防 disposed panic**：受控 `Signal` 的 owner 可能在外部回调中释放；跨回调或重入边界读取受控值使用 `Read::from(sig).read_once()`（参见 [ADR-0037](../../../docs/adr/0037-data-positions-read-sources-and-once.md)），避免 `Signal::get()` panic。
- **先释放 `RefCell` 再调回调**：调用任何用户回调（`on_select`、`on_open_change` 等）之前释放所有 `RefCell` 借用。
- **句柄与清理**：`Controller::notify()` 须先校验 `is_attached()`；跨阶段订阅与观测句柄只持有 `Weak<Inner>`，并在 `cx.on_cleanup` 显式清理。

## 4. 交互早退路径与诚实来源

- **早退路径全审计**：凡在交互入口调用 `sync_visible()` 后存在早退分支——如 `handle_input` 的 `min_length`/`open_gate`、`move_active` 的边界 `target == None`、`commit_index` 的取消 `on_select` / 取消关闭、`row_click` / `row_change` / `row_focus`——逐条核对是否遗漏 `reveal_active()` 或 `sync_active_descendant()`。
- **诚实的 `ChangeReason` / `ChangeSource`**：`details.source()` 一律由 `resolve_source(reason, event_source, cause)` 从路由输入事实解析，不把用户指针/键盘操作报成 `Programmatic` 或 `Imperative`；输入来源从控制器入口一路透传到通知点。

## 5. 确定性测试清单

- **杜绝重言式断言**：测试清除态动作（如 `close()`、`clear`）前，紧邻动作之前先断言非空前置态（例如先断言 `active_descendant == Some(id)` 再调 `close()` 并断言 `None`）。
- **错误与空闲回归断言**：涉及 `observe_open` 或 `ElementRef` 重试的测试，显式断言 `report.errors().is_empty()`；关闭态无关外部更新断言 `!report.changed()`。
- **模态框冒泡按键**：测试挂载在模态对话框帧上的冒泡快捷键（如 `Escape`）时，使用 `dispatch_intent(Intent::keydown_with(target, Key::Escape, ...))` 而非不冒泡的 `keydown_node`。

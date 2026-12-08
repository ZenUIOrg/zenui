---
status: accepted
date: 2026-12-07
---

# 统一控制器内核

## 背景

组件层此前各自维护控制器与外部句柄：`SelectHandle`、`ComboboxHandle`、`AutocompleteHandle`、`MenuHandle` 各自手写 `Rc<RefCell<Option<Weak<Inner>>>>`，`DialogController`、`SheetController`、`PopoverController`、`CommandPaletteController`、`ToastQueue` 则各自持有 `Rc<RefCell<Core>>`（其中部分又手写 `attachment: u64`）。这种分散实现带来三个缺口：

1. 未挂载或已卸载的写入调用静默失败，没有可诊断信号，调用方难以排查句柄未接上或已过期的问题。
2. 重挂载顺序交错时缺少统一的代际令牌保护，旧清理容易拆掉新实例。
3. 写入方法只暴露固定原因（`open()`/`close()`），无法在控制器调用上按统一规则携带 `{reason, source}`（例如快捷键或代理调用）。

参考实现是 `vercel-labs/ui` @ `ae79760a20968c829485f14c938ff1e5659af02f` 的 `packages/core/src/foundation/kernel/controller.ts` 与 `details.ts` 的 `ChangeOptions`：用统一控制器句柄承载 attach/detach、未挂载时动作无操作并告警、读方法不告警、监听器随句柄跨实例存活，以及写入方法的 `{reason, event}`。

## 决策

- 在 `zenui-behavior::kernel::controller`（公共路径 `zenui::ui::behavior::kernel`）引入统一控制器内核：
  - `Controller<T>` 只持有对目标实例的弱引用（`Weak<T>`）与单调代际令牌（`ControllerToken`），绝不反向延长组件寿命或制造 `Rc` 环。
  - `attach(&Rc<T>) -> ControllerToken` 绑定实例并推进代际；`detach(token) -> bool` 仅在令牌与当前绑定匹配时解除，旧清理携带过期令牌调用 `detach` 是无操作。
  - `read` 在未挂载或目标失效时返回 `None` 且不记录诊断；`write` 在未挂载、已卸载或弱引用失效时不产生副作用，并记录有界 [`ControllerDiagnostic`]（区分 `BeforeAttach`、`AfterDetach`、`StaleTarget`），同时支持可选诊断回调接收器。
  - `subscribe` 注册的监听器归属于控制器句柄本身，跨组件卸载与重挂载保持有效，在 `attach`、`detach` 与 `notify` 时触发；所有回调与读写闭包均在释放内部借用后执行，允许安全重入。
  - `ChangeOptions { reason, source }` 是写入方法的原因/来源覆盖载荷；`ChangeOptions::resolve` 走 ADR-0080 的 `resolve_source` 规则，保证控制器路径与事件路径一致（代理来源优先，程序化原因保持 `Programmatic`）。
- 与 ADR-0053 的关系：行为状态机本身仍保持纯过渡与无全局状态；`Controller<T>` 是按实例创建的句柄抽象，挂载期由组件通过 `MountCx::on_cleanup` 绑定与解除，不引入进程级注册表。
- 组件层收口：`SelectHandle`、`ComboboxHandle`、`AutocompleteHandle`、`MenuHandle`、`DialogController`、`SheetController`（含 `DrawerController`）、`PopoverController`、`CommandPaletteController` 与 `ToastQueue` 统一接入 `Controller<T>`，并在公开边界提供 `is_attached`、`take_diagnostics`、`subscribe` 与 `open_with_options`/`close_with_options`（队列为 `dismiss_with_options`）。

## 后果

- 既有无参 `open()`/`close()`/`dismiss()` 签名保持兼容，内部转发到 `ChangeOptions::new()`。
- 挂在组件 owner 上的控制器在 owner 卸载后自动 `detach` 并释放核心 `Rc`，原本通过回调捕获控制器产生的引用环随之消除。
- 诊断缓冲有固定上限（64 条），避免长会话无界增长；生产应用可通过 `take_diagnostics` 或测试观测未挂载/已卸载误用。

## 考虑过的选项

- **在各组件内继续复制 `Weak` + 令牌逻辑**：重复代码多，诊断分类与监听器语义容易漂移。
- **把未挂载写入改为返回 `Result`**：破坏全部现有无参便捷方法签名，也与 UI SDK“未挂载动作无操作并记录诊断、读方法静默”的契约不符。
- **维护进程级控制器表**：违背 ADR-0053 与 ADR-0080“没有全局单例或进程级注册表”的约定。

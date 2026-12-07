---
status: accepted
date: 2026-12-07
---

# Overlay Host 与代码打开的 confirm / toast

## 背景

ZenUI 此前只有声明式浮层与需应用自建队列并手工渲染 `ToastHost` 的 `ToastQueue`，缺少按代码即时弹出确认对话框（`confirm`）或按需懒挂载通知（`toast`）的统一宿主入口。应用要在多个按钮或业务处理器里发起确认流时，不得不在每个组件里各自声明 `AlertDialog` 与状态信号，极易出现并发提问串答、焦点恢复丢失或忘记渲染宿主的问题。

参考实现是 `vercel-labs/ui` @ `ae79760a20968c829485f14c938ff1e5659af02f` 的 `page/overlays/overlays.ts`（`createOverlays` 注册表）、`components/dialog/alert-dialog.ts`（`createConfirm`）与 `components/toast/toaster.ts`（首次 `toast()` 懒挂载 `"toaster"` 条目）。

## 决策

- 在 `zenui-ui`（公共路径 `zenui::ui`）引入按实例持有的 `OverlayRegistry` 与组件 `OverlayHost`：
  - 遵循 ADR-0053 与 ADR-0082，不设进程级全局单例：应用或窗口按需创建 `OverlayRegistry`，把句柄传给根处挂载一次的 `<OverlayHost registry={registry} />`。
  - 注册表提供 `mount`/`unmount`/`entries`/`subscribe`/`attach_host`/`has_host` 与诊断接口 `take_diagnostics`。没有宿主挂载时调用 `confirm`/`toast`/`mount` 记录显式 `OverlayDiagnosticKind::NoHostMounted` 诊断。
  - **代码打开的 `confirm`**：`OverlayRegistry::confirm(ConfirmRequest) -> ConfirmAnswer` 按严格 FIFO 队列串行提问。`<OverlayHost>` 使用双槽交替 `show` 分支逐题挂载全新的 `AlertDialog`（复用既有的 `DialogController`、B07 模态焦点作用域与 `ChangeDetails` 回调），前一题结算并卸载后才挂载下一题，确保答案与关闭原因绝不串扰到其他问题。最后一个宿主卸载时，活动与排队中的全部 `confirm` 立即以 `ConfirmOutcome { confirmed: false, reason: ChangeReason::Unmount, source: ChangeSource::Programmatic }` 结算，并记录 `OverlayDiagnosticKind::HostUnmountedDuringConfirm`。
  - **代码打开的 `toast`**：`OverlayRegistry::toast(ToastRequest) -> Option<ToastId>` 在首次调用时向注册表懒挂载唯一的 `OverlayEntryKind::Toaster` 条目并启用宿主内的 `<ToastHost>`，后续调用复用同一宿主与 runtime 注入时钟。
- `<OverlayHost>` 仅使用公共 SDK 能力（`AlertDialog`、`DialogController`、`ToastHost`、`ToastQueue`、`Signal`、`show`、`MountCx::on_cleanup`），不绕过内部路径，也不引入第二套焦点作用域或第二套弹层栈。

## 后果

- 应用只需在根处挂载一次 `<OverlayHost>`，即可在任意事件处理器中代码发起串行确认与按需通知；不使用 `toast` 时不挂载 `ToastHost` 与实时区域。
- 既有的声明式 `AlertDialog` 与独立 `ToastQueue`/`ToastHost` 保持完全兼容，适合需要自定义布局或多宿主分区的场景。

## 考虑过的选项

- **进程级全局 `overlays` 单例**：与 UI SDK 浏览器模型一致，但违背 ZenUI 多窗口/多 `Runtime` 隔离及 ADR-0053 无全局注册表的约束。
- **在单个 `AlertDialog` 内就地复用并替换标题文本**：无法在相邻两题之间重置 B07 模态作用域与初始焦点，且容易把前一题的关闭事件串到后一题；双槽交替 `show` 保证每题独立挂载与卸载。

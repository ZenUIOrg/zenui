---
status: accepted
date: 2026-12-01
---

# `zenui-host` 宿主能力契约

## 背景

宿主能力 seam（剪贴板、文件对话框、托盘、上下文菜单、系统偏好）原本定义在 `zenui-windows`，trait 签名直接出现 `HWND`、`HICON` 与 Windows 专属 `HostError`。这使 `zenui-windows` 必须依赖 facade，也无法为其他平台或测试实现同一组 trait。

## 决策

- 新增 `zenui-host`，只放宿主能力 trait 与宿主无关数据：`ClipboardProvider`、`FileDialogPresenter`、`TrayPresenter`、`ContextMenuPresenter`、`SystemPreferences`/`SystemPreferencesProvider` 及其错误/请求类型。
- 平台句柄用 opaque newtype 表达：`HostWindowId` 替代 `HWND`；`TrayIcon` 用 `Rc<dyn Any>` 承载平台私有负载（Windows 存 HICON，fake 存任意值）。
- presenter 失败用宿主契约的 `ProviderError`；`HostError` 留在 windows 并在调用边界映射，不把 render/runtime 错误变体搬进契约。
- `zenui-host` 的正常依赖只有 `zenui-runtime`，使用 runtime 的公开宿主数据（`MenuSpec`、`WindowCtx`、`FileDialogOptions`/`Outcome`）；不含 Win32 类型、不调用 OS。
- `zenui-windows` 实现这些 trait，并把 trait/类型 re-export 以保持既有路径；正常依赖移除 facade。
- 注入 seam 保持开放：测试与嵌入方实现 trait；只 seal 明确不允许下游实现的内部扩展点。

## 后果

- 未来平台实现同一组 trait；隐藏宿主/测试可用 fake presenter，不触碰系统资源。
- `HostWindowId`/`TrayIcon` 的 opaque 化要求 windows 在每次调用边界做转换；fake 无需构造真实 HWND/HICON。
- `ProviderError` 丢失 `HostError` 的结构化分类；windows 映射时保留消息与上下文，需要结构化诊断的路径仍使用 `HostError`。
- facade 不依赖 host；公共文件对话框数据仍由 runtime 拥有并由 facade re-export。

## 备选方案

- **trait 留在 windows**：其他平台无法复用，测试必须依赖 windows，且 windows 无法摆脱 facade。拒绝。
- **trait 泛型化到平台关联类型**：可保留 HICON 等类型，但注入与 trait object 存储变复杂，宿主内部需要泛型参数扩散。拒绝。
- **把 `HostError` 整体移入 host**：`HostError` 引用 render/runtime 错误并承担宿主错误分类，移入会造成 host→render 反向依赖。拒绝。

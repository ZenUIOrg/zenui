---
status: accepted
date: 2026-12-01
---

# 公共测试宿主 `zenui-test`

## 背景

应用测试目前分散在 runtime 内部测试与 PowerShell/外部 UI 自动化中；前者依赖私有钩子，后者依赖桌面、GPU 与消息时序。框架需要一种与应用代码同构、可在普通 CI 中运行的测试入口，同时不把测试需求写进 runtime 的公共面。

## 决策

- 新增公共 crate `zenui-test`，定位 Tier 2（进阶契约，演进快于 Tier 1，1.0 前不发布）。
- 正常依赖只有 `zenui` facade、`zenui-render` 与 `zenui-host`；不依赖 `zenui-windows`、`zenui-runtime` 的直接路径或 dev-only 的 `zenui-test-support`。
- `TestApp` 持有唯一 `Runtime` 与宿主侧测试状态；`TestWindow` 是借用视图，不复制窗口或树状态。`with_runtime`/`into_runtime` 允许同一个 `Runtime` 在真实宿主与测试宿主之间迁移。
- 测试宿主覆盖 headless、场景与宿主 seam 三层：输入注入、快照/场景投影、剪贴板/对话框/菜单/偏好 fake；不创建 HWND、不加载 COM、不初始化 GPU。
- 真实 Windows E2E 属于独立验证 crate `zenui-platform-tests`，不属于 `zenui-test`；Narrator、第三方 IME、真实 device loss 与多显示器仍留人工验收。
- 不在本阶段引入 `TestClock` 或设备丢失注入：runtime 没有时间 API，任务用真实 worker 与显式 `settle_tasks`，制造没有消费者的时间 seam 只会误导测试。
- 宿主语义只保留一份实现：已提交 selection 的文本切片放在 `SnapshotElement::selected_text`，单行粘贴过滤放在 `zenui_host::single_line_text`，行窗口与显露公式放在 `zenui-render` 的 `Scene`。Windows 宿主与测试宿主调用同一份实现。
- 快照投影不进入黄金断言 `NodeId`、runtime id、指针地址或原始 `f32`；结构路径与量化后的逻辑像素是稳定断言面。

## 后果

- 应用可以用同一套 `Runtime` 与组件树，在无桌面环境中断言输入、模型、场景与宿主 seam；平台适配层仍由 `zenui-platform-tests` 覆盖。
- `zenui-test` 增加 render 的编译依赖，但不初始化 GPU；Linux/macOS 的 headless CI 可以运行。
- 测试宿主与 Windows 宿主共享纯函数，语义漂移只可能来自宿主适配层，并可由平台测试对照发现。
- `zenui-test` 的公共面只包含 `TestApp`、`TestWindow`、`TestHost`、投影与 fake 类型；内部树状态与缓存保持私有。

## 考虑过的选项

- **扩展现有 `zenui-test-support`**：它开启 runtime 的私有 `test-support` feature，公共 API 会污染应用依赖图。拒绝。
- **让 `zenui-test` 依赖 `zenui-windows`**：测试重新要求 Windows、桌面与 GPU，失去 headless CI。拒绝。
- **在 runtime 增加测试专用方法**：会把测试需求固化为公共 API，且 `#[cfg(test)]` 不能跨 crate。拒绝。
- **把真实 E2E、时钟与设备丢失塞进同一个 crate**：破坏分层，无法在非 Windows CI 运行。拒绝；这些留在平台测试或人工验收。

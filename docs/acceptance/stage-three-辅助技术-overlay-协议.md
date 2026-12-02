---
kind: protocol
status: current
date: 2026-12-02
---

# Stage-three 辅助技术 overlay 协议

> 状态：验收操作协议。执行时新建验收记录，不修改本页。

本页规定窗口内 dialog/modal、LiveRegion、Menu/MenuItem 与 ToolTip 的人工 Inspect/Narrator 检查步骤与期望读数。自动化 provider 契约与进程内 UIA client 属性读取由 `crates/windows/src/host/tests/accessibility.rs` 与 `crates/windows/tests/uia_client.rs` 固定；本页只覆盖真实辅助技术能看到的现场行为。可见组件（D01/D11/D12）落地后，用其 gallery 或 `todo_host` 的对应入口执行下列步骤并新建验收记录。

## 前置条件

- Windows 11，单屏；记录实际 build、显示缩放与输入法版本。
- 构建包含 overlay 演示入口的可见宿主；隐藏窗口与 WARP 结果不能升级为现场证据。
- Inspect 以 UI Automation 模式打开；Narrator 用 Speech Recap（`Narrator+Alt+X`）记录逐字短语。
- 自动化对照先跑：`cargo test -p zenui-windows --lib --locked accessibility -- --test-threads=1` 与 `cargo test -p zenui-windows --test uia_client --locked -- --test-threads=1`。

## Dialog 与模态

1. 打开一个 `role="dialog"`、`modal={true}` 的窗口内对话框。
2. Inspect 选中对话框：`ControlType` 是 `Pane`，`IsDialog` 为 true；`WindowPattern.IsModal` 与 `IsTopmost` 为 true；`Name` 来自对话框标题或 `label`。
3. 打开第二个外层对话框或菜单后重新选中背景对话框：`WindowInteractionState` 为 `BlockedByModalWindow`，且 `IsTopmost` 为 false。
4. 对背景按钮调用 Inspect 的 Invoke/Select：调用可能入队，但界面状态不变；焦点、选择或切换都不发生在 topmost 作用域之外。
5. 关闭对话框：焦点回到打开前的元素；Inspect 的 Watch Focus 观察到一次聚焦事件。Narrator 只朗读对话框名称与首个可聚焦控件一次，不重复朗读背景内容。
6. 记录 `WindowOpened`/`WindowClosed` 与 `WindowIsModal` 事件；关闭事件之后旧对话框元素应不可用。

期望：窗口内对话框始终是 `Pane`，没有独立 HWND；`WindowPattern.Close` 与 `SetVisualState` 返回不支持，由应用自己的按钮关闭对话框。

## LiveRegion（toast / alert）

1. 通过 toast 或 alert 演示插入一条 `role="status"`（礼貌）与一条 `role="alert"`（立即）文本。
2. Inspect 选中区域：`LiveSetting` 分别为 1（Polite）与 2（Assertive）；`Name` 是区域文本或 `label`。
3. Narrator 在 toast 出现时朗读文本一次；同一次发布中文本不变时不重复朗读。
4. 连续更新文本：每个新文本朗读一次；清空文本不朗读；区域移除只产生结构/关闭事件。
5. `role="alert"` 打断当前朗读，`role="status"` 等待空闲；两者的 `LiveSetting` 必须与朗读优先级一致。

## Menu 与 MenuItem

1. 打开窗口内菜单（`role="menu"`），Inspect 读 `ControlType=Menu`；子项是 `MenuItem`。
2. 选中已选项：`SelectionItem.IsSelected` 为 true；单选菜单一次只选中一项。
3. 对可展开项读 `ExpandCollapseState` 并调用 Expand/Collapse：子菜单出现/消失，状态与已提交 `expanded` 一致。
4. 对命令项调用 Invoke：处理器运行一次；没有 `on:click` 的项不暴露 Invoke。
5. Inspect 观察 `MenuOpened`/`MenuClosed`；键盘浏览时焦点/选择事件各投递一次。

## ToolTip

1. 打开一个 `role="tooltip"` 的提示气泡，Inspect 读 `ControlType=ToolTip`，`Name` 是提示文本。
2. Narrator 在气泡打开时朗读提示一次；关闭后不再朗读。
3. 气泡只在 overlay `open` 为真时进入树；关闭后 Inspect 中不可见，也没有残留的可聚焦元素。

## 边界

- 本仓库的进程内 UIA client harness 能读取控件类型与元素属性，取回 pattern 接口并调用 Invoke/Toggle/Value/Selection/Scroll；隐藏窗口上的事件投递、前台聚焦与离屏边界见 [UIA client harness 与人工矩阵](../internals/UIA客户端harness.md)。真实朗读与现场操作仍由 Inspect/Narrator 覆盖。
- 运行时隐藏（应用调用隐藏）的窗口不发布树也不投递事件；只是未经 `ShowWindow` 显示的宿主窗口仍按运行时显示状态发布树。后台窗口只抑制聚焦事件，结构、属性、overlay 与实时区域事件仍按发布投递。
- 本协议不覆盖原生菜单栏、托盘菜单或 OS 文件对话框；它们不是窗口内 overlay。
- 记录必须附 Inspect 截图/属性导出与 Narrator Recap 文本；未执行的条目写“待执行”，不能用 CI 通过代替。

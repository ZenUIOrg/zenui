---
status: accepted
date: 2026-12-08
supersedes: [0080]
---

# 桌面组件 ChangeReason 词表补齐与 Web-only 边界

## 背景

[ADR-0080](0080-change-reason-and-source.md) 落地了 `ChangeReason`、`ChangeSource` 与 `resolve_source`，在固定参考提交 `vercel-labs/ui` @ `ae79760a20968c829485f14c938ff1e5659af02f` 的 **67** 个全局 `ReasonVocabulary` 键中接入了 37 个，另加 5 个 ZenUI 独有变体，留下 **30** 个尚未实现的 UI SDK reason。

随后的组件收敛中，这一缺口已经开始产生可见失真与重复变更成本：

- 既有组件 `Select`（清空按钮与 `Delete`/`Backspace`）与 `Combobox`（清空按钮）被迫临时以 `ChangeReason::Press` 代替 `clear-press`；`Combobox` 的辅助技术取消选中也复用该临时路径。
- 后续待接入或对齐的桌面组件族（多选芯片、动态集合移除、按住打开菜单、导航菜单链接、抽屉停靠点、滚动与轮播、可折叠/像素夹紧分栏、数字输入、剪贴板/拖放/系统文件选择器、撤销重做、头像/图像加载、显隐切换等）共用剩余桌面语义；若每迁一个组件族就扩大一次封闭枚举 `ChangeReason`，会在 pre-1.0 期间制造反复的破坏性枚举变更。
- 同时，剩余 30 项并非全部适用于原生桌面框架：其中一部分绑定浏览器 DOM 机制，另一部分在 ZenUI 组件路线中尚无消费者。

## 决策

部分取代 [ADR-0080](0080-change-reason-and-source.md) 中关于词表覆盖度与未实现 30 项的条款，一次性收口桌面组件 `ChangeReason` 词表并明确不纳入项的边界：

1. **补齐 25 个适用于原生桌面组件的 UI SDK 变体**，`ChangeReason::ALL` 从 42 项扩展到 **67** 项（62 个 UI SDK 桌面变体 + 5 个 ZenUI 独有变体）：
   - 集合与清除：`ClearPress`（`clear-press`）、`RemovePress`（`remove-press`）、`ItemRemoved`（`item-removed`）。
   - 浮层与导航：`TriggerRelease`（`trigger-release`）、`LinkPress`（`link-press`）。
   - 抽屉、滚动、轮播与切换：`HandlePress`（`handle-press`）、`HandleKey`（`handle-key`）、`ContentResize`（`content-resize`）、`Scroll`（`scroll`）、`TogglePress`（`toggle-press`）。
   - 分栏：`Collapse`（`collapse`）、`Resize`（`resize`）。
   - 数字输入：`IncrementPress`（`increment-press`）、`DecrementPress`（`decrement-press`）、`Wheel`（`wheel`）、`Scrub`（`scrub`）。
   - 文件、剪贴板与编辑历史：`Drop`（`drop`）、`Paste`（`paste`）、`Cut`（`cut`）、`Picker`（`picker`）、`Undo`（`undo`）、`Redo`（`redo`）。
   - 图像与头像生命周期：`ImageLoad`（`image-load`）、`ImageError`（`image-error`）、`SrcChange`（`src-change`）。
2. **`is_programmatic` 与 UI SDK 中桌面适用的程序化原因子集一致，另保留 5 个 ZenUI 独有程序化原因**：新增 `ItemRemoved`、`Resize`、`ImageLoad`、`ImageError` 四个程序化原因（加上既有 10 项共 14 项）。`ContentResize` 与 `SrcChange` 与参考实现一致不在 `is_programmatic` 中，无输入事件时经 `resolve_source` 回落到 `cause` 或 `Programmatic`，保留因果链。`is_dismissal`（6 项）与 `is_dismiss_attempt`（4 项）保持不变。
3. **弹层关闭策略接管 `TriggerRelease`**：在 `popup::event` 中，`TriggerRelease` 与 `OutsidePress` 共享同级收敛优先级（弱于 `EscapeKey`、强于 `TriggerHover` 与 `FocusOut`），且 `close_restores_focus(TriggerRelease) == false`，避免按住打开菜单在层外松手时把焦点抢回触发器。
4. **立即消除既有组件的临时替代**：
   - `Select`（清空按钮、`Delete`/`Backspace`）改报 `ChangeReason::ClearPress` 并保留真实输入来源；`Combobox` 清空按钮在存在已提交选择时经 `on_select(None, details)` 报告 `ChangeReason::ClearPress` 并保留真实输入来源（仅有未提交草稿文本、无已选选项时只经纯文本 `on_input("")` 清空输入，不触发 `on_select`）。
   - `Combobox` 选项行的辅助技术取消选中（仅针对当前已选且未禁用的目标行）在原因分类上与 `Listbox`/`Table`/`Tree` 对齐，改报 `ChangeReason::ItemPress`。
5. **显式排除 3 个 Web-only reason（记为 N/A，不加入 `ChangeReason`）**：
   - `find-in-page`：依赖浏览器 HTML `beforematch` 与 `hidden="until-found"` 的页内查找自动展开机制，原生桌面无对应运行时语义。
   - `restore`：依赖 Web Custom Elements 的 `ElementInternals.formStateRestoreCallback`（浏览器历史前进/后退表单状态恢复）以及浏览器 SSR 水合后从 `localStorage`/`sessionStorage` 回读持久化偏好；原生桌面应用从持久化存储回填状态是显式的 `Imperative`。
   - `storage-sync`：依赖浏览器跨标签页 `StorageEvent`；桌面多窗口同步经应用状态与控制器显式写入（`Imperative`）。
6. **显式延后 2 个暂无桌面消费者的 UI SDK reason**：
   - `history-key`（命令历史上下键 `createInputHistory`）与 `caret-move`（`@mention` 触发菜单光标离开匹配区）。当前 ZenUI 组件路线均不包含这两类控件；待对应组件立项时再按封闭枚举变更补齐。
7. **参考实现组件局部 reason 的边界不变**：`select-change`（月份下拉）与 `preset-press`（日期预设）不属于 UI SDK 的 67 项全局 `ReasonVocabulary`，ZenUI 日历/日期选择器也不提供这两项部件，继续记为组件局部 N/A。

## 后果

- **词表覆盖度**：UI SDK 固定提交的 67 个全局 `ReasonVocabulary` 键中，ZenUI 实现 **62** 个、显式声明 Web-only N/A **3** 个、延后无消费者项 **2** 个，加上 **5** 个 ZenUI 独有变体（`AnchorLost`、`WindowHidden`、`WindowClosed`、`TriggerUnmounted`、`Overflow`），`ChangeReason` 合计 **67** 个变体。
- **破坏性变更**：`ChangeReason` 是封闭枚举，新增 25 个变体要求外部穷尽匹配同步更新；`Select` 与 `Combobox` 清空路径从 `Press` 切换到 `ClearPress`，`Combobox` 辅助技术取消选中从 `Press` 切换到 `ItemPress`。
- **已声明但当前无行为/组件产生者的变体（29 项）**：除 `ClearPress` 已在 `Select`/`Combobox` 接线外，其余 24 个新变体（`LinkPress`、`TriggerRelease`、`ItemRemoved`、`Scroll`、`HandlePress`、`HandleKey`、`ContentResize`、`RemovePress`、`Collapse`、`Resize`、`IncrementPress`、`DecrementPress`、`Wheel`、`Scrub`、`Drop`、`Paste`、`Picker`、`Cut`、`Undo`、`Redo`、`ImageLoad`、`ImageError`、`SrcChange`、`TogglePress`）与 ADR-0080 遗留的 5 个变体（`ItemHover`、`Shortcut`、`Action`、`FormSubmit`、`PageHide`）均已进入词表并受内核矩阵测试覆盖（`TriggerRelease` 同时受弹层策略测试覆盖），但尚无行为层或生产组件构造发出；另 `WindowBlur`、`Back`、`Swipe` 三项已在 `PopupStack` 行为层构造发出，但 `crates/ui` 组件适配器尚无调用点。这些变体留待各自组件接入 `ChangeDetails` 时接线，本 ADR 不声称相应组件回调已交付。

## 考虑过的选项

- **整包照抄全部 30 个 UI SDK reason**：会引入 `find-in-page`、`restore`、`storage-sync` 三个在原生桌面永远无语义支撑的死变体，稀释封闭词表的准确度。
- **按组件 PR 逐个追加变体（本次只加 `ClearPress`）**：每个后续组件族都要修改 `zenui-behavior` 公共封闭枚举，放大破坏性变更次数并迫使每轮重新更新内核矩阵与文档。
- **放宽为 `#[non_exhaustive]` 或字符串**：违背 ADR-0080 封闭词表的编译期穷尽校验约定，新增变体容易落入通配分支导致静默失真。

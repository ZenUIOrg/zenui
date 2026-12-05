---
kind: record
status: historical
date: 2026-12-05
baseline: 1093b49b
evidence: evidence/visible-dpi-contrast/
---

# 基础 UI 层战役可见验收补齐（100% DPI 与系统高对比度）

> 状态：历史验收记录（2026-12-05，基线 `1093b49b`）。本页描述当时的运行结果，不是当前能力；当前能力见 [status](../status.md)。

本页记录 #693。#527 的完成判据要求 100%/150% DPI 与系统高对比度的可见验收，2026-12-04 的验收（基线 `6a6c928f`）只在 150% 下跑完。本轮在 `1093b49b` 上补齐三件事：100% 与 150% 各跑一遍输入、滚动、点击、焦点显露与 overlay 打开关闭；在真实系统高对比度（高对比黑色）下核对语义色、内建控件与显式字面颜色；关闭高对比度后确认恢复。

## 环境

| 项目 | 读数 |
| --- | --- |
| 系统 | Windows 11 专业版 10.0.26300，console 会话，单显示器 |
| 显示器 | 2560×1600 物理像素内屏，NVIDIA GeForce RTX 4060 Laptop GPU；另装 GameViewer Virtual Display Adapter，无活动路径 |
| 缩放 | 100%（96 DPI）与 150%（144 DPI），DisplayConfig 档位 -4 / -2 |
| 应用 | `zenui-gallery`（`cargo build -p zenui-gallery --locked`，dev profile）与验收专用字面颜色探针（未提交的 `crates/windows/examples/acceptance_literal_probe.rs`） |
| 驱动 | 仓库外 C# 驱动：UIA 读树与 pattern、SendInput 真实键鼠、`Graphics.CopyFromScreen` 截图；进程先 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` |
| 输入法 | 目标线程 HKL `0x4090409`（en-US），未触发微软拼音组合 |
| 高对比度 | `C:\Windows\Resources\Ease of Access Themes\hcblack.theme`（高对比黑色），验收后关闭 |

## 方法

- 缩放：`DisplayConfigGetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE)` 读 `min/cur/max`，`DisplayConfigSetDeviceInfo(DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE)` 写绝对档位（-4=100%、-3=125%、-2=150%、-1=175%、0=200%、+1=225%、+2=250%）。调用进程必须是 per-monitor aware v2，否则两个调用都返回 87。写档位立即生效，`SetDisplayConfig(SDC_APPLY)` 返回 87 且不影响结果。
- 高对比度：`SystemParametersInfo(SPI_SETHIGHCONTRAST, …, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)`；运行中的应用经 `WM_SETTINGCHANGE` 重绘，没有重启。
- 每一步重新按名称查 UIA 元素，不复用旧元素；鼠标点击落在元素当前矩形的中心；截图前先读窗口矩形。全部读数写入 `states.txt`。
- 滚动条不发布 UIA 元素（`ScrollBar` 控件类型计数为 0），轨道点击与 thumb 拖动按"距滚动容器右边缘 N 物理像素"取点：100% 用 8px（thumb 绘制在距右 5–12px），150% 用 12px（距右 7–18px）。

## 100% 与 150% 的五类行为

### 窗口

| 项 | 100% | 150% |
| --- | --- | --- |
| 显示器 DPI | 96 | 144 |
| 窗口客户区 | 1120×780 | 1680×1170 |
| `GetDpiForWindow` / scale | 96 / 1 | 144 / 1.5 |
| 滚动容器 `Page content` | (216,88,872,648) | (323,130,1308,972) |

### 点击

| 步骤 | 100% | 150% |
| --- | --- | --- |
| 真实点击 `Primary action` | `Last action: none` → `Last action: primary` | 同 |
| 真实点击 `Selected action` | ToggleState `On` → `Off` → `On`，文本变为 `Last action: selected` | 同 |

### 输入

| 步骤 | 100% | 150% |
| --- | --- | --- |
| 真实点击 `Account name` 输入框 | 焦点落到该 Edit，rect (596,334,113,34) | rect (893,499,169,51) |
| `Ctrl+A` | 选区文本 `Ada Lovelace`，选区矩形 (609,343,67,16) | (912,513,101,24) |
| 扫描码键入 | ValuePattern = `zenui-693-dpi100` | `zenui-693-dpi150` |
| 键入后的 caret | 空选区，矩形 (697,343,1,16) 位于文本末尾 | (1045,513,1,24) |

### 滚动

可见后代数是 `Page content` 子树里 `IsOffscreen=false` 的元素数；`Notes` 与 `Quantity` 是页面中部与下部的标记元素。

| 步骤 | 100% | 150% |
| --- | --- | --- |
| 起始（顶部） | 可见 39，两个标记离屏 | 可见 39，两个标记离屏 |
| 滚轮 -2 格 | 可见 77，`Notes` (315,488,280,16)，`Quantity` (632,666,160,17) | 可见 77，`Notes` (471,730,420,24)，`Quantity` (947,997,240,25) |
| `PageDown` | 可见 83，`Notes` y 488→378，`Quantity` y 666→556 | 可见 83，`Notes` y 730→565，`Quantity` y 997→832 |
| `PageUp` | 回到顶部（可见 39，两个标记离屏） | 回到顶部（可见 39） |
| 轨道点击 | (1080,671) → 可见 83，`Notes` (315,378,280,16) | (1619,1005) → 可见 83，`Notes` (471,565,420,24) |
| 4×`PageUp` | 回到顶部（可见 39） | 回到顶部（可见 39） |
| thumb 拖动 | (1080,218)→(1080,380) → 可见 79，`Notes` (315,511,280,16) | (1619,324)→(1619,567) → 可见 79，`Notes` (471,765,420,24) |

### 焦点显露

| 步骤 | 100% | 150% |
| --- | --- | --- |
| thumb 拖动后 | `Password` 输入框只有 6px 露在视口底边：rect (512,730,108,6) | rect (767,1093,162,9) |
| 真实点击 `Account name` | 焦点落到该 Edit；容器为显露它回滚，`Password` 变为完全离屏（rect 为 Infinity） | 同 |
| `Tab` ×14 | 依次经过 `Account bio`、`Save account`、`Reset account`、`Cancel account`、`Choose attachments`、`Email`、`Recovery email`、`Notes`、`Subscribe`、`Indeterminate`、`Wi-Fi`、`Locked switch`、`Medium`，最后到 `Password` | 同一序列 |
| 聚焦后 | `Password` rect (512,702,108,34) 完整落在视口内，可见后代 77 | rect (767,1051,162,51)，可见后代 77 |
| `Shift+Tab` | 焦点回到 `Medium` 单选，容器随之上滚（y 568→530） | 焦点回到 `Medium`（y 850→793） |

### overlay 打开关闭

| 步骤 | 100% | 150% |
| --- | --- | --- |
| 进入 Overlays 页 | 模态根 Pane `Rename this file?`，`WindowPattern.IsModal=true`、`IsTopmost=true`，Pane 计数 2 | 同 |
| 模态期间真实点击背景 `Open dialog` | Pane 计数仍为 2，界面不变 | 同 |
| 模态期间 UIA `Invoke` 背景 `Open dialog` | 调用返回成功，Pane 计数仍为 2，没有第二个对话框 | 同 |
| 真实点击 `Cancel rename` | 对话框从树中消失，文本变为 `Last overlay action: dialog cancelled`，焦点回到 `Open dialog` 按钮 | 同 |
| 再次点击 `Open dialog` | 对话框重新出现，`IsModal=true`、`IsTopmost=true` | 同 |
| 点击 `Delete file` | 叠出第二个模态根 Pane `Delete this file?`（`IsModal=true`、`IsTopmost=true`），Pane 计数 3 | 同 |
| 点击 `Keep file` | 只关掉 alert，Pane 计数回到 2 | 同 |
| 点击 `Cancel rename` | Pane 计数回到 1（只剩 `Page content`） | 同 |
| 悬停 `Show help` 900ms | 出现 `ToolTip` 控件 `Opens the help topic` | 同 |
| 指针移开 | Tooltip 消失 | 同 |
| UIA `SetFocus` 触发器 900ms | Tooltip 出现 | 同 |
| `Escape` | Tooltip 消失 | 同 |

## 系统高对比度

150% 下运行。开启期间 `GetSysColor` 读数：窗口 (32,32,32)、窗口文本 (255,255,255)、窗口边框 (255,255,255)、按钮面 (32,32,32)、灰色文本 (166,166,166)、高亮 (142,227,240)、高亮文本 (38,59,80)。应用在开启期间实时重绘。

### gallery 语义色（Themes 页色板）

| 角色 | 普通 | 高对比度 | 关闭后 | 高对比度对应系统色 |
| --- | --- | --- | --- | --- |
| background | (244,244,245) | (32,32,32) | (244,244,245) | 窗口 |
| surface | (255,255,255) | (32,32,32) | (255,255,255) | 窗口 |
| foreground | (24,24,27) | (255,255,255) | (24,24,27) | 窗口文本 |
| muted | (228,228,231) | (32,32,32) | 未采样 | 按钮面 |
| border | (161,161,170) | (255,255,255) | 未采样 | 窗口边框 |
| primary | (37,99,235) | (142,227,240) | (37,99,235) | 高亮 |
| destructive | (220,38,38) | (142,227,240) | 未采样 | 高亮 |
| ring | (37,99,235) | (142,227,240) | 未采样 | 高亮 |
| success | (22,163,74) | (142,227,240) | 未采样 | 高亮 |

### 内建控件

| 控件 | 普通 | 高对比度 | 关闭后 |
| --- | --- | --- | --- |
| `Button` primary（gallery 与探针） | (37,99,235) | (142,227,240) | (37,99,235) |
| `Button` secondary（gallery 与探针） | (228,228,231) | (32,32,32) | (228,228,231) |
| `Checkbox`（gallery） | (255,255,255) | (32,32,32) | 未采样 |
| `TextField`（gallery） | (255,255,255) | (32,32,32) | 未采样 |

### 显式字面颜色（探针）

| 元素 | 普通 | 高对比度 | 关闭后 |
| --- | --- | --- | --- |
| token 块 `Color::Token(Surface)` | (255,255,255) | (32,32,32) | (255,255,255) |
| 字面块 `Color::Literal([37,99,235,255])` | (37,99,235) | (37,99,235) | (37,99,235) |
| 字面块 `Color::Literal([245,158,11,255])` | (245,158,11) | (245,158,11) | (245,158,11) |
| 语义块 `bg-accent` | (37,99,235) | (142,227,240) | (37,99,235) |
| 语义块 `bg-control` | (228,228,231) | (32,32,32) | (228,228,231) |

## 判据对照

| 要求 | 状态 | 证据 |
| --- | --- | --- |
| 100% 与 150% 各跑一遍输入、滚动、点击、焦点显露与 overlay 打开关闭 | 通过 | 上表读数；`100-states.txt`、`150-states.txt` 与对应截图 |
| 高对比度开启时语义色与内建控件改用系统色 | 通过 | Themes 页、High contrast 页与探针的像素读数对上 `GetSysColor` |
| 显式字面颜色不变 | 通过 | 两个 `Color::Literal` 块在三种状态下都是 (37,99,235) 与 (245,158,11) |
| 关闭后恢复 | 通过 | 关闭后应用像素与 `GetSysColor` 都回到运行前值 |
| 记录包含环境、基线 commit、每步读数与证据 | 通过 | 本页环境表、`baseline: 1093b49b`、三份 `states.txt` 与截图 |
| 可见验收矩阵与手动检查清单的对应行同步 | 通过 | [可见验收矩阵](stage-three-可见验收矩阵.md) 的 Phase 0/2/3/4 对应行已指向本页；[手动检查清单](windows-手动检查清单.md) 是执行协议，按其自身“执行时新建验收记录，不修改本页”的规则保持不改写 |

## 边界

- 单显示器、单高对比主题（高对比黑色）；多显示器混合 DPI 与其它高对比主题未覆盖。
- 字面颜色探针是验收专用的未提交 example，渲染 token 块、内建 `Button`/`Checkbox`/`TextField` 与两个 `Color::Literal` 块；它不在仓库里，重跑需要重新写同样的视图。
- 输入用真实扫描码按键；本轮目标线程已是 en-US，没有触发微软拼音组合，IME 组合路径不在本轮范围。
- UIA `Invoke` 对模态背景返回成功但界面不变，宿主在 UI 线程重验时丢弃该动作；本轮只记录“界面不变”，不重新定义客户端可见的返回值契约。
- 关闭高对比度后 `SPI_GETHIGHCONTRAST` 仍返回上一次方案名（`高对比黑色`）；`Flags`、两个方案注册表值与 `GetSysColor` 已还原为运行前状态。
- 滚动条不在 UIA 树里，轨道点击与 thumb 拖动用物理像素坐标驱动；坐标按本轮测得的绘制范围选取，换分辨率或主题后需要重新测。
- 观察到但不在本票范围的缺陷：字段控件的焦点环压住相邻描述文字，见 #722。

## 证据

`evidence/visible-dpi-contrast/`：

- 读数日志：`100-states.txt`、`150-states.txt`、`150-hc-states.txt`。
- 100%：`100-00-initial.png`、`100-01-click-action.png`、`100-02-click-toggle.png`、`100-03-input.png`、`100-04-wheel.png`、`100-05-pagedown.png`、`100-07-track-page.png`、`100-09-thumb-drag.png`、`100-10-focus-reveal.png`、`100-11-dialog-open.png`、`100-12-dialog-inert.png`、`100-13-dialog-closed.png`、`100-14-alert-stacked.png`、`100-16-tooltip-hover.png`、`100-17-tooltip-focus.png`、`100-18-tooltip-closed.png`。
- 150%：`150-00-initial.png`、`150-01-click-action.png`、`150-02-click-toggle.png`、`150-03-input.png`、`150-04-wheel.png`、`150-05-pagedown.png`、`150-07-track-page.png`、`150-09-thumb-drag.png`、`150-10-focus-reveal.png`、`150-11-dialog-open.png`、`150-12-dialog-inert.png`、`150-13-dialog-closed.png`、`150-14-alert-stacked.png`、`150-16-tooltip-hover.png`、`150-17-tooltip-focus.png`、`150-18-tooltip-closed.png`。
- 高对比度：`150-hc-01-themes-light.png`、`150-hc-02-controls-light.png`、`150-hc-03-controls-hc.png`、`150-hc-04-themes-hc.png`、`150-hc-05-themes-restored.png`、`150-hc-06-controls-restored.png`、`150-hc-07-probe-light.png`、`150-hc-08-probe-hc.png`、`150-hc-09-probe-restored.png`。

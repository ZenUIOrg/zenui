# 当前能力

本页描述当前 `main` 上实际交付的能力，以及仍然开放的缺口。它不替代测试或验收记录：每一行都指向可执行的测试或历史验收页。历史验收页冻结在各自 baseline，不描述当前实现。

核对基线：2026-12-02 · `abcee9c8`。

## 平台

| 平台 | 状态 | 说明 |
| --- | --- | --- |
| Windows 10/11 x64 | 已交付 | Win32 + DX12 宿主；可见窗口需要交互式桌面，CI 使用隐藏窗口与 WARP 回退 |
| Linux / macOS | 部分 | 只有 headless Runtime 与跨平台 crate；没有原生宿主 |
| 跨显示器混合 DPI | 开放缺口 | #63；单屏运行中缩放已有记录 |
| 真实 GPU device loss | 部分 | 策略见 [ADR-0017](adr/0017-device-loss-recovery.md)；单屏实机尝试未观察到丢失，真实恢复仍无证据 |

## 能力

| 能力 | 状态 | 证据 | 缺口 / 备注 |
| --- | --- | --- | --- |
| Headless Runtime、target API、行模型、事务、Owner、任务 | 已交付 | `crates/runtime/tests/`、`crates/zenui/tests/`、`crates/conformance/tests/public_sdk/` | — |
| 组件与行为层入口（`zenui::ui`、内部 `zenui-ui`/`zenui-behavior`、可配置宏根） | 已交付 | `crates/zenui/tests/sdk.rs`、`crates/ui/src/lib.rs`、`crates/behavior/src/lib.rs`、`crates/zenui/tests/compile_fail/` | 组件层当前只有最小的 `Label` 证明；行为层已有内核、可按下行为、字段与表单语义、选择模型、roving/typeahead 行为、弹层模型与拖拽/滑块行为，其余具体行为与基础组件由后续票接管 |
| 行为内核（显式状态机、类型化命令、注入时钟、owner 生命周期） | 已交付 | `crates/behavior/tests/kernel/`、[行为内核](internals/行为内核.md)、[ADR-0053](adr/0053-behavior-kernel.md) | `zenui::ui::behavior::kernel` 提供行为定义、实例宿主、标准命令词表、假/宿主时钟与 cleanup 停止；`Activate`/`Open`/`Close`/`Select`/`Dismiss` 作为应用命令由组件适配器解释，元素引用 seam 对它们显式报告 `Unsupported` |
| 可按下行为（指针/键盘激活、按压瞬态、焦点/捕获、禁用门与可切换语义） | 已交付 | `crates/behavior/src/pressable/`、`crates/behavior/tests/kernel/pressable/`、`crates/zenui/tests/ui/main.rs`、[可按下行为](internals/可按下行为.md) | 指针激活沿用运行时 click/tap 路由，行为不重复激活；组件适配器负责把 `Activate` 落到业务回调，组件层接入由后续基础组件票消费 |
| 字段与表单语义（label/description/error 目标、required/invalid、禁用/只读、错误实时区域、表单提交合成） | 已交付 | `crates/behavior/src/field/`、`crates/behavior/tests/kernel/field/`、`crates/test/tests/test_host/field.rs`、`crates/windows/src/host/tests/accessibility.rs`、[字段与表单语义](internals/字段与表单.md) | `zenui::ui::behavior::field` 拒绝重复角色目标；未绑定关系不发布、不回退；错误经 `alert`/`status` 实时区域播报，UIA 发布 Name/HelpText/IsRequiredForForm/IsDataValidForForm；词汇表没有独立错误关系键；组件层字段组合由 D08 接入 |
| 选择与 listbox 模型（单选/多选、active/anchor、范围、全选、禁用跳过、controlled/uncontrolled） | 已交付 | `crates/behavior/tests/selection/`、[选择与 listbox 模型](internals/选择模型.md) | `zenui::ui::behavior::selection` 以稳定项键保存 selected/active/anchor；重排/过滤保留选择，stale 键可查询且受控同步不丢键；组件选择控件由 D02/D05 等后续票接入 |
| roving focus 与 typeahead 行为（单 tab stop、方向/Home/End、循环、禁用跳过、remembered/preferred、累积超时与重复字符循环） | 已交付 | `crates/behavior/tests/roving/`、[roving focus 与 typeahead 行为](internals/roving与typeahead.md) | `zenui::ui::behavior::roving` 组合 runtime 的 `RovingFocus`/`Typeahead` 与内核 `Command::Focus`；焦点落地、模态作用域与 tab stop 属性由适配器和 runtime 执行；组件由 D 轨道接入 |
| 弹层行为（popup 栈、dismiss 原因矩阵、模态屏障、焦点恢复、受控 open） | 已交付 | `crates/behavior/tests/popup/`、`crates/windows/tests/hidden_smoke.rs`、[弹层行为](internals/弹层行为.md) | 模型消费 B03 已提交锚点可见性与 B07 模态作用域，产出 `Open`/`Close`/`Focus` 命令；嵌套关闭顺序、全部 dismiss 原因、受控提案与 stale 标识有 headless 与隐藏宿主覆盖；组件适配器负责把命令落到 `open` 信号，`ElementRef::dismiss()` 仍保留 |
| 拖拽与滑块行为（捕获、阈值、提交/取消、单/范围值映射、键盘、auto-scroll、预览） | 已交付 | `crates/behavior/tests/drag/`、`crates/windows/tests/hidden_smoke.rs`、[拖拽与滑块模型](internals/拖拽模型.md) | `zenui::ui::behavior::drag` 提供共享指针拖拽会话与滑块值映射；取消收束到终态并释放捕获，值不回滚；组件层滑块、分栏与拖拽重排由 D07/D18 接入，auto-scroll 需要适配器送入已提交滚动几何 |
| Windows 窗口、输入、IME、DPI、隐藏 smoke | 已交付 | `crates/windows/tests/hidden_smoke.rs`、[stage-two 验收](acceptance/stage-two-验收.md) | 混合 DPI 见上 |
| 多窗口、显示/隐藏、关闭/重开、关闭确认、应用会话 | 已交付 | `crates/runtime/tests/windows/close_confirmation.rs`、`window_visibility.rs`、`session.rs`、[多窗口验收](acceptance/stage-three-多窗口-验收.md)、[会话验收](acceptance/stage-three-会话-验收.md) | — |
| 原生打开/保存/文件夹对话框、宿主任务 | 已交付 | `crates/windows/tests/file_dialog.rs`、[文件对话框验收](acceptance/stage-three-文件对话框-验收.md)、[保存与文件夹验收](acceptance/stage-three-保存与文件夹-验收.md) | — |
| OLE 文件拖放 | 已交付 | `crates/runtime/tests/events/file_drop.rs`、[文件拖放验收](acceptance/stage-three-文件拖放-验收.md) | — |
| 整页滚动、焦点显露、覆盖层滚动条 | 已交付 | `crates/runtime/tests/events/reveal.rs`、[滚动总验收](acceptance/stage-three-滚动总验收.md)、[滚动条验收](acceptance/stage-three-滚动条-验收.md) | — |
| 嵌套滚动容器、逐层裁剪、每容器滚动条、UIA Scroll 与焦点/caret/selection 显露 | 已交付 | `crates/render/tests/scene/nested_scroll.rs`、`crates/windows/src/host/tests/nested_scroll.rs`、`crates/windows/tests/hidden_smoke.rs`、`crates/test/tests/test_host/element_ref.rs`、[滚动与裁剪](reference/滚动与裁剪.md) | 显露跨单层/多层容器、caret 优先于 selection 与元素盒、模态作用域上界、隐藏/重开与行窗口边缘；任意容器视口虚拟化由窗口化 `For` 承担 |
| 基础布局词汇（flex、grid、绝对定位、尺寸约束、aspect-ratio）、层叠（z-index、overlay 层）与锚点放置（overlay intrinsic、`ResolvedPlacement`） | 已交付 | `crates/render/tests/scene/layout.rs`、`crates/render/tests/scene/grid.rs`、`crates/render/tests/scene/stacking.rs`、`crates/render/tests/scene/overlay.rs`、`crates/render/examples/grid_gallery.rs`、`crates/render/examples/overlay_probe.rs`、[布局参考](reference/布局参考.md)、[渲染场景](guide/渲染场景.md#层叠与-overlay-层) | grid 模板是统一轨道族，混合轨道由显式模板与隐式轨道组合表达；overlay 内部滚动与逐层裁剪由嵌套滚动容器（#546）接管；viewport 与 container 尺寸条件见下一行 |
| 视口断点与 container 尺寸条件 | 已交付 | `crates/render/tests/scene/size_conditions.rs`、`crates/render/examples/responsive_gallery.rs`、`crates/style/src/tests.rs`、`crates/zenui/tests/compile_fail/`、[布局参考](reference/布局参考.md#尺寸条件)、[样式与输入](guide/样式与输入.md#条件与优先级) | `sm:`…`xl:`、`h-sm:`…`h-xl:`、`@sm:`…`@xl:` 与 `@h-sm:`…`@h-xl:`；断点 token 可随主题覆盖；container 条件两阶段布局、固定点校验与显式循环错误；overlay 子树不支持 container 条件；grid 容器内的尺寸条件有场景覆盖 |
| 方向与 RTL（行顺序、逻辑对齐、文本、滚动条、锚点 side、图标标记） | 已交付 | `crates/render/tests/scene/layout.rs`、`crates/test/tests/test_host/scene.rs`、`crates/windows/src/host/tests/preferences.rs`、[方向与 RTL](reference/方向与RTL.md) | 系统默认方向按用户 UI 语言采样；gallery crate（#541）仍开放 |
| locale 与格式化 provider（en-US、zh-CN、ar-EG 的日期/时间/数字） | 已交付 | `crates/behavior/tests/locale/`、`crates/zenui/tests/ui/main.rs`、[区域设置与格式化](reference/区域设置与格式化.md) | 标签回退、模式与数字覆盖、周起始、固定偏移与显式解析错误；组件尚未消费该 provider，当前证据是 provider 层与 facade 路径 |
| 图标 intrinsic 与内建矢量图标集 | 已交付 | `crates/render/tests/scene/icons.rs`、`crates/render/tests/gpu.rs`、`crates/test/tests/test_host/scene.rs`、[图标](reference/图标.md) | 17 个内建线性字形、token 尺寸/颜色/描边、RTL 镜像、自定义 `IconRegistry` 与装饰 UIA 语义；组件层图标按钮随后续组件票交付 |
| 2D 图像内容叶与 GPU 纹理管线 | 已交付 | `crates/render/tests/scene/images.rs`、`crates/render/tests/gpu.rs`、`crates/test/tests/test_host/scene.rs`、`crates/windows/src/host/tests/gpu.rs`、`crates/windows/tests/hidden_smoke.rs`、[图像](reference/图像.md) | `image` intrinsic、`ImageRegistry`、WIC 解码、fit/对齐/圆角/占位、按设备代际的纹理缓存与 UIA Image；Image/Avatar 组件（#599）随后续组件票交付 |
| Outline 与 focus ring | 已交付 | `crates/render/tests/scene/outline.rs`、`crates/render/tests/scene/damage.rs`、`crates/render/tests/gpu.rs`、`crates/render/examples/outline_gallery.rs`、[设计 token 与主题](internals/token与主题.md) | `outline-*`/`ring-*` 的宽度、颜色、间隙与圆角只参与绘制；`focus-visible:ring` 跟随键盘模态，light/dark/高对比度按主题解析，布局、命中与 UIA 边界不变；组件层默认焦点样式随后续组件票接入 |
| 动效、阴影、绘制变换与 reduced motion | 已交付 | `crates/render/tests/scene/motion.rs`、`crates/render/tests/gpu.rs`、`crates/style/src/tests.rs`、[动效与绘制效果](reference/动效与绘制效果.md)、[ADR-0052](adr/0052-renderer-owned-motion-and-paint-effects.md) | 确定性时钟与帧调度、`transition-*` paint 过渡、overlay 进入/退出与延迟卸载、`shadow-*`、`translate/scale/rotate` 绘制变换；动画不改变布局、命中、滚动或 UIA 几何；减少动态由系统动画开关映射；组件与 Windows 宿主帧调度接入随后续组件票 |
| 窗口化 `For`（10,000 行，窗口根与任意滚动容器视口） | 已交付 | `crates/runtime/tests/models/windowed_for.rs`、`crates/render/tests/scene/virtualized.rs`、`crates/windows/src/host/tests/nested_scroll.rs`、[窗口化 For 验收](acceptance/stage-three-窗口化-for-验收.md) | 行带按所属容器视口换算窗口；嵌套容器、双轴、容器尺寸变化、滚到末尾、焦点 grace、重排与失效 ID 有 headless/场景/隐藏宿主覆盖；探针 `crates/render/examples/virtualized_scroll_probe.rs` |
| 菜单栏、快捷键、窗口级上下文菜单、托盘 | 已交付 | `crates/runtime/tests/windows/menu_commands.rs`、`menu_context.rs`、`menu_shortcuts.rs`、`tray.rs`、[菜单栏验收](acceptance/stage-three-菜单栏-验收.md)、[托盘验收](acceptance/stage-three-托盘-验收.md) | — |
| 节点级上下文菜单（运行时契约与 Windows 宿主） | 已交付 | `crates/runtime/tests/events/context_menu.rs`、`crates/runtime/tests/windows/menu_context.rs`、`crates/windows/src/host/tests/node_context_menu.rs`、[ADR-0043](adr/0043-node-level-context-menu-runtime.md) | `on:contextmenu` 路由、节点菜单请求结算与 `WM_CONTEXTMENU` 鼠标/键盘宿主集成已交付；100%/150% 现场可见验收见 [节点级上下文菜单验收](acceptance/stage-three-节点上下文菜单-验收.md)（未留存截图；删除目标行的可见变体待执行） |
| 中文 IME、文本编辑历史、外部替换、剪贴板 | 已交付 | `crates/runtime/tests/text/`、`crates/runtime/tests/events/char_input.rs`、[文本编辑历史验收](acceptance/stage-three-文本编辑历史-验收.md)、[剪贴板验收](acceptance/stage-three-剪贴板-验收.md) | — |
| 多行编辑器（`multiline`/`rows`、内部滚动、视觉行导航、placeholder、password、read-only、max-length） | 已交付 | `crates/runtime/tests/text/multiline.rs`、`crates/render/tests/scene/multiline.rs`、`crates/test/tests/test_host/window.rs`、`crates/windows/src/host/tests/accessibility.rs`、`crates/windows/tests/hidden_smoke.rs`、[样式与输入](guide/样式与输入.md#多行编辑器与输入变体)、[文本排版参考](reference/文本排版参考.md#密码掩码与占位符)、[ADR-0051](adr/0051-text-editor-model.md) | Enter 在多行输入插入换行且不提交；内部滚动复用 B04 容器、B05 显露与 UIA Scroll；密码显示/辅助功能逐字符掩码并暴露 `IsPassword`；真实 IME 在 100%/150% DPI 的可见矩阵仍为人工检查；词级/double-click/拖选（B23）与 emoji 彩色字形（B25）不在本项 |
| 文本排版（truncate、line-clamp、装饰线、字距、断行） | 已交付 | `crates/render/tests/scene/text_layout.rs`、`crates/render/tests/gpu.rs`、`crates/render/src/text/mod.rs`、[文本排版参考](reference/文本排版参考.md) | 省略号按字体宽度测量；截断只隐藏源文本后缀，caret/selection/UIA 偏移不移动；富文本、内嵌图片与逐段样式仍不在范围内 |
| UIA 树、动作、事件、TextPattern、ScrollPattern、Selection/SelectionItem、ExpandCollapse、RangeValue、Grid/GridItem、Table/TableItem、Tree/TreeItem、ScrollItem、Dialog/WindowPattern、LiveRegion、Menu/MenuItem、ToolTip | 已交付 | `crates/windows/src/host/tests/accessibility.rs`、`crates/windows/tests/uia_client.rs`、[辅助技术总验收](acceptance/stage-three-辅助技术总验收.md)、[辅助技术文本验收](acceptance/stage-three-辅助技术文本-验收.md)、[辅助技术滚动验收](acceptance/stage-three-辅助技术滚动-验收.md)、[渲染与平台](internals/渲染与平台.md#uia-gridtabletree-与-scrollitem) | provider 契约与进程内 UIA client 属性协议已自动化；Selection/Expand/Range/Menu 写动作派发已提交的 `change`/`input`，模态背景在 UI 线程重验时丢弃；dialog 保持 Pane 并暴露 IsDialog/WindowPattern，status/alert 暴露 LiveSetting 与 LiveRegionChanged；table 派生行列计数、表头关联与行/列位置，treeitem 派生 Level 与兄弟集合，窗口化表格保持声明总行数与逻辑行号；真实 Narrator/Inspect 的结构 pattern 观察仍按人工矩阵执行 |
| 高对比度、文本缩放、系统偏好 | 已交付 | [系统偏好验收](acceptance/stage-three-系统偏好-验收.md)、[高对比度验收](acceptance/stage-three-高对比度-验收.md)、[文本缩放验收](acceptance/stage-three-文本缩放-验收.md) | — |
| 长运行、空闲重绘、性能/内存门禁 | 部分 | [长运行验收](acceptance/stage-three-长运行-验收.md)、[空闲重绘验收](acceptance/stage-three-空闲重绘-验收.md)、[性能门禁](internals/性能门禁.md) | 固定 `perf-windows` runner 尚未登记 |
| 统一指针输入（pointer down/move/up/cancel/enter/leave、捕获、hover、滚轮、click 合成）与光标语义 | 已交付 | `crates/runtime/src/runtime/tests/interaction/pointer_tests.rs`、`crates/test/tests/test_host/pointer.rs`、`crates/windows/src/host/tests/pointer.rs`、`crates/render/tests/scene/cursor.rs`、`crates/windows/src/host/tests/cursor.rs`、`crates/windows/tests/hidden_smoke.rs`、[光标](reference/光标.md)、[ADR-0047](adr/0047-unified-pointer-input.md) | 鼠标/笔/触控共享同一语义；光标由命中语义与样式投影（disabled、只读、抓取、分栏与宿主生命周期）；文本拖选仍开放（B23） |
| 手势识别（tap、long-press、pan、双指 pinch/rotate）与 long-press 上下文菜单 | 已交付 | `crates/runtime/src/runtime/gesture.rs`、`crates/runtime/tests/events/gesture.rs`、`crates/windows/src/host/tests/gesture.rs`、`crates/windows/tests/hidden_smoke.rs`、[手势](reference/手势.md) | 显式阈值与注入时钟；一次交互最多一类手势，tap 处理器与 click 二选一；捕获丢失/失焦/隐藏/关闭取消 |
| 元素引用与组件能力（`ElementRef`、`ref` 绑定、focus/blur/scroll/anchor、引用关系） | 已交付 | `crates/runtime/src/runtime/tests/engine/element_ref_tests.rs`、`crates/test/tests/test_host/element_ref.rs`、[ADR-0046](adr/0046-element-references-and-component-capabilities.md) | focus/blur/scroll 在事件与交付处理器中排队结算；关系属性只接受 `ElementRef`，快照发布已提交 `NodeId`，失效/跨 runtime 引用让挂载显式失败；重排、卸载与窗口关闭的焦点/锚点/关系生命周期有 headless 覆盖；`dismiss`/`set_timer` 保留为 `Unsupported`：dismiss 语义由行为层弹层栈提供（#560），timer 由 #564 接管；滚动请求由宿主消费，Windows 宿主在场景构建时显露 |
| 焦点作用域、模态、roving 与 active descendant | 已交付 | `crates/runtime/tests/events/focus_scope.rs`、`crates/runtime/src/roving.rs`、[焦点与作用域](guide/焦点与作用域.md)、[ADR-0050](adr/0050-focus-scopes-and-roving-focus.md) | 模态只由 `dialog`/`alertdialog` + `modal` 语义声明；背景 inert 覆盖焦点、指针、键盘、UIA 动作与窗口级滚动；roving/typeahead 模型与 roving 行为状态机已交付；UIA Dialog/Modal 属性与 pattern 已交付，组件由 D 轨道接入 |
| Access key 与 Alt 助记符 | 已交付 | `crates/runtime/tests/events/access_key.rs`、`crates/render/tests/scene/text_layout.rs`、`crates/windows/src/host/tests/input.rs`、`crates/windows/tests/hidden_smoke.rs`、`crates/windows/tests/uia_client.rs`、[焦点与作用域](guide/焦点与作用域.md#access-key-与-alt-助记符) | 显示瞬态在 `SceneEnv`；作用域内按前序解决冲突；UIA `AccessKey`/`AcceleratorKey` 报告 `Alt+X`；原生菜单助记符仍归 OS |
| 公共测试宿主 `zenui-test` | 已交付 | `crates/test/tests/test_host/`、[使用指南](guide/用zenui-test测试应用.md)、[测试架构](internals/测试架构.md) | headless/窗口注入、结构投影、场景摘要、滚动行窗口与引用滚动请求、无障碍树、内存剪贴板与命令/对话框入口；顶层目标按层登记并受 `check-architecture` 预算约束 |
| 原生 Windows 宿主的公共 API E2E | 部分 | `crates/platform-tests/tests/windows_e2e/`、`crates/windows/tests/uia_client.rs` | 隐藏窗口、消息泵、快照发布与进程内 UIA client 协议已交付；可见窗口、进程外 UIA 客户端与 OLE 拖放仍靠人工验收 |

## 阅读规则

- “已交付”表示当前代码、测试或历史验收中有对应证据；不表示所有平台、DPI 或第三方输入法组合都已验证。
- 验收记录是历史证据，不是当前能力；见[验收索引](acceptance/README.md)。
- 测试代码是行为的第一证据；验收页用于测试覆盖不到的实机行为与负证据。
- 能力变化时更新本页，并在同一个 PR 中更新对应 canonical 页面；见[文档策略](agents/doc-policy.md)。

# ZenUI 架构

本页描述当前 workspace 的分层、crate 依赖、模块归属、跨 crate 不变量与公共 API 稳定性。目标技术模型见[技术架构](docs/internals/技术架构.md)；规范路径与宏契约见 [facade 规范路径](docs/internals/facade-规范路径.md)；成员继承、MSRV 与 profile 见[工作区治理](docs/internals/工作区治理.md)。

crate 边以 `cargo metadata --format-version 1 --no-deps --locked` 的输出为准。`cargo run -p xtask --locked -- check-architecture` 按本页的允许表检查依赖边、unsafe 边界、文件与分层测试目标预算，并编译一个只依赖公共 facade 的最小 consumer；CI 的 `architecture` job 运行同一命令。测试金字塔、层分配与证据边界见[测试架构](docs/internals/测试架构.md)；文末列出完整验证命令。

## 分层

根 `Cargo.toml` 是虚拟 workspace，不含 `[package]` 与根 `src/`；`zenui` facade 与其它成员一样位于 `crates/` 下（`crates/zenui`），见 [ADR-0028](docs/adr/0028-virtual-workspace-and-facade.md)。crate 按职责分为六层，依赖只允许指向同层或更低层；精确边见下一节。

```text
验证与应用（不属于公共 SDK 面）
  zenui-conformance   zenui-demo   zenui-perf   zenui-app   zenui-gallery
  zenui-test-support
  zenui-platform-tests（Windows 公共 API E2E）

公共测试
  zenui-test（headless 驱动器，Tier 2）

公共入口与平台
  zenui（facade）                                  zenui-windows（Win32/DX12）

UI 实现层（内部 Tier 3，经 facade 导出）
  zenui-ui   zenui-behavior

皮肤层（内部 Tier 3，经 facade 导出）
  zenui-shadcn

引擎
  zenui-runtime   zenui-render   zenui-host

契约
  zenui-view      zenui-presentation   zenui-macro

词汇层
  zenui-core   zenui-style   zenui-css   zenui-tailwind
```

- 词汇层 `zenui-core`、`zenui-css` 不依赖任何其它 workspace crate；同层的 `zenui-style` 依赖 `zenui-css`，`zenui-tailwind` 作为 Tailwind 前端依赖 `zenui-css` 与 `zenui-style`（不进入引擎核心）。core 定义行模型、响应式图、owner 与事务；css 定义 CSS 词法、值语法、受限选择器、at-rule 与 `css!` 块扫描；style 定义样式引擎的阶段/原点契约、属性登记、紧凑声明、能力矩阵与退役前的旧 class 词表；tailwind 持有钉住的 Tailwind 4.3.5 顺序表、主题表、参考语料、Rust 比较器与候选/工具前端。
- 契约层 `zenui-presentation`、`zenui-view`、`zenui-macro` 描述跨越实现边界的形状：呈现输出、挂载输入与宏展开路径。三者都不执行挂载或呈现。
- 引擎层 `zenui-runtime`、`zenui-render`、`zenui-host` 分别负责执行与状态、布局与绘制、宿主能力 seam；三者互不包含对方的职责。
- UI 实现层 `zenui-ui`、`zenui-behavior`：组件与行为是内部实现 crate，只依赖引擎与契约 crate，不链接 renderer、host 或平台 crate；它们的公共规范路径只有 facade 的 `zenui::ui`。
- 皮肤层 `zenui-shadcn`：shadcn 皮肤与组合是内部实现 crate，只依赖 `zenui-ui`、`zenui-style`、`zenui-view` 与 `zenui-macro`；它不放行为，公共规范路径只有 facade 的 `zenui::shadcn`。
- 入口与平台层 `zenui`、`zenui-windows`：facade 只做 re-export、prelude 与规范路径模块，不链接 renderer、host 或平台 crate；它把组件层 re-export 为 `zenui::ui`，把皮肤层 re-export 为 `zenui::shadcn`。windows 实现 Win32/DX12 宿主，是唯一包含平台 unsafe 的 SDK crate。
- 验证层 crate 不属于公共 SDK 面：`zenui-app`、`zenui-conformance`、`zenui-demo`、`zenui-gallery`、`zenui-perf`、`zenui-test-support`、`zenui-platform-tests` 只服务仓库内测试、示例与门禁。`zenui-gallery` 的离屏矩阵只依赖公共 facade 与 `zenui-render` 的场景输出，不初始化 GPU。

Tier 是稳定性与发布承诺，分层是依赖方向；二者不一一对应（例如 `zenui-style` 属于词汇层，同时是 Tier 1）。

## crate 依赖图

下表列出 `cargo metadata` 报告的全部 workspace normal dependencies。外部依赖只列影响架构边界的组；完整版本由根 `[workspace.dependencies]` 固定。

| crate | 职责 | workspace normal dependencies |
|---|---|---|
| `zenui-core` | 行模型、响应式图、owner、事务、行集查询与 panic containment | 无 |
| `zenui-style` | 样式引擎阶段/原点契约、属性登记、紧凑声明、能力矩阵、CSS 级联与 resolve 求值引擎及旧 class 词表/类型化词汇登记 | `zenui-css` |
| `zenui-css` | CSS 词法、值语法、受限选择器与特异性、受支持 at-rule（含 `FullCascade` 下的 `@layer`）、inline `style` 与 `css!` 解析及块结构扫描 | 无 |
| `zenui-tailwind` | 钉住的 Tailwind v4.3.5 顺序表、主题表、preflight、参考语料、Rust 比较器、候选/变体/工具前端与级联下沉桥接 | `zenui-css`、`zenui-style` |
| `zenui-presentation` | runtime→renderer 的呈现输出契约：节点身份、快照、delta/update、文本编辑状态、语义与行带 | `zenui-style` |
| `zenui-view` | 应用/宏→runtime 的输入契约：`MountPlan`、属性、事件、`For`/`Show`、`Read`、`HandlerOutcome`、挂载错误 | `zenui-core`、`zenui-style`、`zenui-presentation` |
| `zenui-macro` | `view!`、`component` 与 `css!` 的过程宏实现 | `zenui-style`、`zenui-css`、`zenui-tailwind` |
| `zenui-runtime` | headless 引擎：状态、挂载、turn、输入、焦点、文本、窗口、会话、菜单、托盘、任务、观察与诊断 | `zenui-core`、`zenui-style`、`zenui-tailwind`、`zenui-presentation`、`zenui-view` |
| `zenui-render` | 平台无关布局、文本、场景、绘制入口与 GPU 设备；Taffy/Parley/glifo/skrifa/vello_gpu 只在这里接入 | `zenui-presentation`、`zenui-style`；Taffy、Parley、glifo、skrifa、vello_gpu、wgpu |
| `zenui-host` | 宿主能力契约：剪贴板、文件对话框、托盘、上下文菜单、系统偏好；不含 Win32 | `zenui-runtime` |
| `zenui-windows` | Win32/DX12 宿主；唯一平台 unsafe crate | `zenui-runtime`、`zenui-render`、`zenui-host`、`zenui-presentation`、`zenui-style`；`windows`、`windows-core`、`wgpu`、`pollster` |
| `zenui-behavior` | 行为层：状态机、类型化命令、注入时钟与 locale/格式化契约 | `zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime` |
| `zenui-ui` | 组件层：平台无关的挂载单元与组件 API | `zenui-behavior`、`zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro` |
| `zenui-shadcn` | 皮肤层：shadcn 配方数据与部件皮肤组合；不含行为 | `zenui-macro`、`zenui-style`、`zenui-ui`、`zenui-view` |
| `zenui` | 薄 facade、prelude 与规范路径模块 | `zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro`、`zenui-ui`、`zenui-shadcn` |
| `zenui-test` | 公共 headless 测试宿主：输入注入、结构投影与宿主 fake；不依赖 Windows | `zenui`、`zenui-render`、`zenui-host` |
| `zenui-app` | 确定性 headless Todo 场景与 reconcile 输入 | `zenui-core` |
| `zenui-conformance` | 只依赖公共 SDK 的 conformance 消费者 | `zenui`；Windows 原生用例再加 `zenui-windows`；测试宿主上的用例再加 dev 依赖 `zenui-test` |
| `zenui-demo` | headless 示例与 Windows 宿主共享的最小 Todo 组件树 | `zenui-macro`、`zenui-runtime` |
| `zenui-gallery` | 可交互验证 gallery 与确定性离屏绘制记录黄金 | `zenui`、`zenui-render`；Windows 可见宿主的 `zenui-windows` 只在 `cfg(windows)` 下启用 |
| `zenui-perf` | 固定负载与性能/内存门禁 | `zenui-macro`、`zenui-render`、`zenui-runtime`、`zenui-ui`；serde、serde_json |
| `zenui-test-support` | 差分 oracle、trace 重放与共享夹具；dev-only | `zenui-core`、`zenui-macro`、`zenui-presentation`、`zenui-runtime`（`test-support` feature） |
| `zenui-platform-tests` | 真实 Windows 宿主的公共 API E2E harness | `zenui`、`zenui-demo`、`zenui-windows`（`cfg(windows)`） |
| `xtask` | workspace 维护命令：`check-architecture`（依赖边、unsafe、文件与分层测试目标预算、最小 consumer）与 `size-report`（行数热点与分层测试目标占用） | 无 SDK crate；`serde_json` |

补充事实：

- `zenui-windows` 的 `zenui-render` 依赖跨平台存在，用于转发文本资产类型；`zenui-runtime`、`zenui-host`、`zenui-presentation` 与 Win32/DX12 依赖只在 `cfg(windows)` 下启用。
- dev-dependencies 不定义分层：`zenui-render` dev-depend `zenui` 与 `zenui-demo`，`zenui-runtime` 与 `zenui-behavior` dev-depend `zenui-macro`，`zenui-windows` dev-depend `zenui-behavior`/`zenui-demo`/`zenui-macro`，facade dev-depend `zenui-demo`。这些边只服务测试与示例。
- `zenui-test-support` 只允许出现在 dev-dependencies；生产 crate 不依赖它。
- `zenui-ui` 与 `zenui-behavior` 是 Tier 3 内部实现 crate：`publish = false`、crate 级 `doc(hidden)`，不直接定义公共规范路径；facade 只 re-export `zenui::ui`，组件与行为实现留在内部 crate。
- `zenui-shadcn` 同样是 Tier 3 内部实现 crate：配方与部件皮肤留在内部 crate，facade 只 re-export `zenui::shadcn`（[ADR-0068](docs/adr/0068-shadcn-skin-crate-and-second-public-path.md)）。
- 验证 crate 的边不属于公共 SDK 分层，但同受 `check-architecture` 的允许表约束；`zenui-demo`、`zenui-perf`、`zenui-test-support` 对 `zenui-macro` 的依赖与 `zenui-demo` 对 `zenui-runtime` 的直接依赖都登记在该表中。

## 模块地图

- `zenui-core`：公开 `graph`、`handle`、`metrics`、`model`（`change`/`id`/`row`/`rows`/`store`）、`owner`、`runtime`、`store`、`txn`、`view`；`arena`、`layout`、`panic`、`query` 是私有实现模块。
- `zenui-style`：公开 `Property`、`Color`、`Condition`（按书写顺序叠加的 `Layer` 列表，最多 `MAX_LAYERS` 层）、`Layer`、`Breakpoint`、`ContainerType`、`AlignSelf`、`Position`、`AspectRatio`、`TextAlign`、`BorderStyle`、`Length`（逻辑点、em 与百分比单位）、`StyleDeclaration`、`StyleList`（静态配方借用或共享的组合结果）、`Cursor`、`PaintTransform`、`Transition`、`LoopAnimation`/`LoopFrame`、样式值、`vocabulary`（intrinsic、`Role`、`AttrKey`、`DataKey`、`EventKey` 与 overlay 放置值 `PlacementSide`/`PlacementAlign`/`CollisionPolicy` 的登记表与查找），以及 `token`（颜色、间距、圆角、字体、断点、阴影、动效、z 层级的登记）与 `theme`（light/dark/高对比度与自定义主题契约、oklch → sRGB 转换）；class 解析把 utility 发射为 token 引用或字面布局值，条件按括号外的冒号切分并叠成 `Condition`，视口与 container 尺寸条件按断点 token 在场景构建期解析，inline 颜色可以引用颜色 token 或用字面值，场景按 `SceneEnv` 的主题解析；循环动画采样是注入读数的纯函数；不含布局、绘制或运行时状态。公开 `cascade`：阶段与原点契约（`Origin`/`Importance` 的级联名次、四个 `Stage` 的可错输入输出与读取的外部状态、`Sheet`/`CompiledSheet`/`SheetBuilder`/`SheetRef`/`StyleLayers`/`ComposeInput`/`StyleSet`/`StyleSetParts`/`InlineDecl`），`property`（`PropertyId` 固定标准枚举 + 有界自定义属性驻留）、`value`（紧凑 `Copy + Eq` `Value`/`Decl` 与符号保留驻留池）、`capability`（`CapabilityMatrix::CURRENT` / `FULL_CASCADE` 声明式准入矩阵），以及完整 CSS 级联与求值核心（`types` 定点标量与 RGBA8 颜色、`containment_types`（1 字节 `ContainFlags`/`WillChangeFlags` 与 `all` 简写能力校验）、`facts` 元素树（含窗口化逻辑兄弟位、合成 spacer 排除与分段隔离）与环境、`relation`（256-bit 内联/堆溢位关系位集与 4,096 原子复合选择器上限）、`deps`（8 轴静态依赖分析、树级 `TreeRelationFacts` 与多组合子 `MatchDepRecorder`）、`computed` 定点 `Eq` `ComputedStyle` 与 `Inherited`、`resolve` 7 阶段依赖拓扑求值器与 `ResolveTrace`，涵盖 `CascadeKey` 全序、层次 `@layer`、`revert`/`revert-layer`、Kleene 三值 `@media`/`@container`、`@supports`、Selectors 4、`@property`/`var()`/`attr()`、简写与方向逻辑映射、`calc()`、CSS Color 4/5 与 `color-mix()`、`border-style` 归零与 `forced-colors`）。
- `zenui-css`：公开 `syntax`（`css!` 块结构扫描与 class hook 收集）、`lexer`（CSS 词法分析、反转义与 `MacroToken`/`tokens_to_css` 空白保留词法流重建）、`selector`（`Restricted`/`FullCascade` 选择器 AST 与 W3C 特异性计算）、`value`（符号保留的值语法：`var()`、`calc()` 及 CSS Values 4 `round()`/`mod()`/`rem()`/`sin()` 等数学函数、`url()`、`oklch()`、`color-mix()`、`currentColor` 与系统色）、`at_rule`（`@media`/`@container`/`@supports`/`@starting-style`/`@keyframes`/`@property` 解析与 `@supports` 静态求值）与 `parser`（统一 `parse_inline_style`/`parse_stylesheet`/`parse_css_tokens` 解析入口，含 `FullCascade` 下的 `@layer` 与嵌套规则展开）。
- `zenui-tailwind`：公开 `tables`（钉住的 Tailwind 4.3.5 `property_order`、`variant_order`、`decisions`、`theme`、`preflight`、`vectors`）、`order`（八套判定表的 Rust 比较器与排序键）、`candidate`（Tailwind 4 候选与变体解析器）、`properties`（全部 127 条 `--tw-*` `@property` 登记表）、`utility`（`DesignSystem`、覆盖全部 1,201 个 Tailwind 4.3.5 工具键的 1:N 工具展开、`get_class_order`/`get_variant_order` 与 `CapabilityMatrix` 校验）与 `lower`（Tailwind 候选到 `zenui-style::cascade::CompiledSheet` 的变体下沉、`AtRoot` `@property` 提升与同变体类冲突告警 `ClassConflictWarning`）；`corpus`、`frontend_tests` 与 `cascade_corpus_tests` 只在测试里编译，核对 135 条参考向量、3,747 条离线工具对标向量、全部 614 条 Tailwind 语料（含端到端特异性/计算值/胜者/IACVT/置换不变性）与 29 条 Chrome 实测原始 `style`/`css!` 语料；`data/` 与 `corpus/` 是生成脚本与入库数据。
- `zenui-presentation`：数据契约在 crate 根（文本输入的编辑器配置访问器在私有 `editor` 模块，持久子节点序列在私有 `children` 模块，单元测试独立成 `tests` 模块），公开 `NodeId`、`PresentationKey`、`PresentationSnapshot`、`PresentationDelta`、`PresentationUpdate`、`TextEditState`、`Appearance`、语义与行带类型（关系目标是已提交 `NodeId`）；`NodeRef` 是 doc-hidden 的共享身份编码；`SnapshotElement` 携带挂载时合成的 `StyleSet` 句柄（含按原点分层的已编译/token sheet 列表与静态 inline 声明 `StyleSetParts`），并通过可选装箱的 `SnapshotElementExtras` 在 104 B 槽头预算内共享持有 `TextEditState` 与动态 `style:*` 的类型化 `InlineDecl` 切片。
- `zenui-view`：私有模块 `class`、`error`、`event`、`focus_event`、`handler`、`part`、`plan`、`pointer`、`read`，在 crate 根 re-export 挂载计划（含组合 class 声明的 `ClassList`、统一静态/动态 class 入口 `ClassInput`/`IntoClass`、写任意 `data-*` 属性的 `data_attr`、部件上下文 `PartContext`/`PartRenderer` 与事件链式合并 `chain_events`）、事件载荷（含统一指针 `PointerEvent`/`WheelEvent`、`HitPath` 与输入描述 `PointerInput`/`WheelInput`）、handler 结果、读源、元素引用绑定（`ElementRefId`/`IntoElementRef`/`IntoRelationTarget`）与 `MountError`/`StyleMountError`/`MountResult`。元素计划带 compose 输入（作用域表、配方表、调用方 class 表与原始 inline 声明）及可选动态 class 读源；`PlanNode::in_scope` 与 `with_caller_sheet` 把表传给子组件与结构节点产出的顶层节点。
- `zenui-macro`：过程宏 crate，`lib.rs` 负责标签、事件与组件的降级，`attr.rs` 负责属性路由与开放 `data:*`，`style.rs` 负责静态/动态 `class` 与 `style:*` 降级，`inline_style.rs` 负责原始 `style="..."` 校验与降级，`css_block.rs` 负责经 `zenui-css::lexer::tokens_to_css` 重建原文并由 `CompiledSheet::parse_css` 按 `CapabilityMatrix::CURRENT` 校验 `css!` 块，`scope.rs` 负责 `css!` 作用域表的合成与 `view!` 的作用域注入；全部生成可配置宏根下的路径（默认 facade），语法与能力矩阵错误经 `syn::Error` 变成编译错误。
- `zenui-ui`：组件层；crate 根导出 `Label`、`Checkbox`、`Switch`、`RadioGroup` 及选择控件 props（`CheckboxValue`、`SwitchValue`、`RadioItem`、`RadioSelection`、`ToggleControlConfig`、`RadioGroupConfig`、`BoolProp`、回调类型）、`slider` 子模块的 `Slider`/`RangeSlider`、`scroll_view` 子模块的 `ScrollView` 与轴/滚动条/视口尺寸选项（`ScrollViewOptions`/`ScrollViewAxes`/`ScrollViewScrollbar`）、`tabs` 子模块的 `Tabs`、`segmented` 子模块的 `SegmentedControl`、`toolbar` 子模块的 `Toolbar` 与成员/分组/选项、`pagination` 子模块的 `Pagination` 与页面值/选项、`disclosure` 子模块的 `Accordion`/`Collapsible`、`menu` 子模块的 `Menu`/`DropdownMenu`、`listbox` 子模块的 `Listbox` 及 `select` 子模块的 `Select`/`SelectHandle`（含选择/打开值类型与回调）、`combobox` 子模块的 `Combobox`（输入与已提交选择分离、外部过滤、弹层）与 `autocomplete` 子模块的 `Autocomplete` 及各自的句柄/过滤器/匹配源类型、`dialog` 子模块的 `Dialog`/`AlertDialog`/`DialogController`、`command_palette` 子模块的 `CommandPalette`/`CommandPaletteController` 与命令目录/过滤/匹配/最近命令类型、`sheet` 子模块的 `Sheet`/`Drawer`/`SheetController` 与贴边/打开值类型、`action` 子模块的 `Button`/`IconButton`/`ToggleButton`/`Link` 及动作组件选项与回调类型、`breadcrumb` 子模块的 `Breadcrumb`/`BreadcrumbItem`/`BreadcrumbOptions`、`text_field` 子模块的 `TextField`/`PasswordInput`、`search_input` 子模块的 `SearchInput`/`SearchInputOptions`、`textarea` 子模块的 `Textarea`、`number_input` 子模块的 `NumberInput`、`field` 子模块的 `Field`、`calendar` 子模块的 `Calendar`/`CalendarOptions`/`CalendarValue`/`RangeCalendar`/`RangeCalendarOptions`/`DateRangeValue`/`DateRangeHandler`、`date_picker` 子模块的 `DatePicker` 与值/打开选项、`date_range` 子模块的 `DateRangePicker`/`DateRangePickerOptions`、`time_picker` 子模块的 `TimePicker`/`TimePickerOptions`/`TimePickerValue`/`TimePickerHandler` 与 `table` 子模块的基础表格 `Table`/`TableColumn`/`TableRow`/`TableOptions`（稳定行键选择、窗口化行与 UIA Table/Grid）、`tree` 子模块的 `Tree`/`TreeNode`/`TreeChildren`/`TreeOptions`/`TreeExpansion`/`TreeSelection`/`TreeChecked` 及回调类型，以及 `popover`/`toast`/`tooltip`/`overlay_host` 子模块的组件入口（`Popover`/`Popconfirm`/`PopoverController`/`ToastHost`/`ToastQueue`/`Tooltip`/`HoverCard`/`TooltipController`/`TooltipOptions`/`OverlayHost`/`OverlayRegistry`/`ConfirmRequest`/`ConfirmAnswer`/`ConfirmOutcome`/`ToastRequest`）、`feedback` 子模块的展示组件 `Progress`、`Meter`、`Alert`、`Spinner`、`Separator`、`Badge`、`Avatar`、`Image`、`Skeleton`、`Kbd`、`VisuallyHidden`，并以 `behavior` 转发行为 crate。`slider` 提供共享的受控值模型、行为适配器与轨道/thumb/刻度树；`scroll_view` 把逐轴溢出、视口尺寸与覆盖式滚动条声明投影到一个 intrinsic 视口，内容放在不可收缩内容层里，偏移、夹取、显露与 UIA 百分比由宿主与场景派生；导航与折叠组件经 `props` 的共享布尔读源把行为状态投影到属性与条件挂载；`menu` 的项描述、选项、行为适配器与面板渲染只从同一份已提交菜单状态派生属性、overlay 与辅助功能语义；popover 与 toast 适配器分别把 C05 弹层栈和 C09 队列/计时落到打开信号、dismiss 层、lane 与实时区域；`overlay_host` 在 `OverlayRegistry` 上把代码打开的串行 `confirm`（经 `AlertDialog` 双槽交替）与懒挂载 `ToastHost` 落到宿主组件，并支持同 `Runtime` 多宿主主备交接与无头宿主守卫；`tooltip` 适配器把悬停提示的延迟与宽限落到 runtime 截止来源、始终挂载的锚定根与 `role="tooltip"` 面板，声明箭头时在面板内绘制请求边 chevron 并用 `clamp` 保持解析边；`feedback` 共享数值/计数读源、名称校验与 token 化尺寸/色调样式表，展示组件除 `Alert` 的可选关闭动作外不派发事件，动画只声明 renderer 的封闭 `animate-*` class；`breadcrumb` 复用 `Link` 的按下适配器并只把当前页发布为文本；`search_input` 在 `text-input` 之上追加搜索角色、清除动作与字段表单提交，值仍只有编辑器一份权威；`kbd` 与 `visually_hidden` 只发布展示文本与辅助功能文本；`listbox` 把 C04 选择模型、C03 roving/typeahead 与 B05 显露组合成内联列表，选项行是列表元素的直接子级以保持唯一 Selection 容器；`select` 在它之上组合 C05 弹层栈、B03 锚定放置与 trigger 交互，打开/关闭、dismiss 原因与焦点恢复只由弹层栈拥有；`combobox` 把运行时 `text-input` 编辑器、C04 选择、C03 roving/typeahead、C05 弹层栈与 B03 锚定放置组合成可编辑组合框，输入文本与已提交选择分开，过滤只改可见项，外部过滤按查询文本丢弃迟到结果；`autocomplete` 复用同一弹层，采纳建议只写自由文本、不发布选项选中；`action` 共享可按下行为适配、布尔 props 与 token 化变体/尺寸样式表；`segmented` 以动作元素承载每个分段的可按下激活，并组合 C03 roving 与 C04 单选/多选；`toolbar` 组合动作组件与分组结构，把 roving 或顺序焦点策略投影到成员引用；`pagination` 用纯页面窗口函数生成固定槽位，把当前页投影为 SelectionItem；`dialog` 把 C05 弹层栈落到窗口框架、模态背板与受控打开，焦点陷阱与恢复交给 B07；`command_palette` 把 C05 弹层栈、运行时 `text-input` 编辑器、C04 已执行选择与 C03 roving 组合成模态命令面板，命令目录在挂载期固定，过滤对标签/分组/关键词是纯函数，外部结果按查询文本丢弃迟到结果，活动结果与已执行选择分离；`sheet` 在同一窗口框架上贴边布局，模态变体复用 B07 作用域，非模态变体用 `hit-transparent` 保持页面可交互，`slide-from` 交给 B09 进出场；文本字段族复用运行时的 `text-input` 编辑器与字段行为的派生状态，多行变体只增加 `multiline`/`rows` 属性并沿用同一份内部滚动与 UIA Scroll，字段组合把关系目标与状态读源交给任意控件的挂载闭包；`table` 把 Store 行模型、C04 选择、C03 roving/typeahead 与窗口化 `For` 组合成列式表格，表头在正文滚动视口之外（吸顶），行/单元格作为内容视口的直接子级发布行/单元格语义；`tree` 把 C08 展开、C03 roving/typeahead 与 C04 单选/多选组合成前序可见行，可勾选节点的父级三态由可勾选子树派生，延迟节点以 Loading/Failed/Ready 快照挂载禁用状态行，行可见性与展开/选中/勾选语义直接读受控读源，收起子树不挂载行元素，行缩进是行的逻辑首个子元素；`calendar` 的 `RangeCalendar` 在同一六周网格上做单月范围选择（两次提交、预览高亮与 min/max 裁剪），`date_range` 把两个严格日期输入接到同一范围日历弹层，`time_picker` 用 locale 时间模式做严格解析与有界步进；`data_grid` 在基础表格之上增加稳定多列排序、列宽/列序调整、固定列与离散水平列窗口、二维焦点与单元格编辑，排序结果写回 Store 顺序，固定列是边缘覆盖层，窗口外的未固定列与窗口外的行一样不挂载；组件按域拆分为子模块，只使用 runtime、view、presentation 与 style 契约。
- `zenui-behavior`：行为层入口；`kernel` 提供显式状态机（`Behavior`/`Transition`）、类型化实例宿主与 stale key、标准命令词表与执行 seam、注入时钟与一次性计时器、owner 作用域的 `BehaviorCx`，以及 `action`（异步动作单飞与延迟播报）、`change`（统一变更原因/来源/取消语义）、`controlled`（受控与非受控状态模型）、`controller`（生命周期安全控制器壳）与 `live`（实时属性绑定）子模块；`announce` 提供按实例维护 polite/assertive 一对实时区域的播报器；`shortcuts` 提供应用内分层快捷键注册表（键解析、命名 scope、弹层栈层序裁决、阻塞层暂停、输入焦点门与 Escape 让位）；`pressable` 提供可按下状态机（按压瞬态、Enter/Space 激活、焦点/捕获命令、禁用门与 `aria_pressed` 切换），指针激活沿用运行时 click/tap 路由；`field` 提供字段语义状态机（label/description/error 目标、required/invalid、禁用/只读、值状态与错误播报钩子）与按稳定字段键校验、取消/重置和 Enter 策略的表单合成模型；`selection` 提供以稳定项键为中心的 listbox/select/tree/table 选择模型（单选/多选、active/anchor、范围、全选、禁用跳过与 controlled/uncontrolled 值）及组合选择/roving/过滤/typeahead 的 `list_engine`（`ListEngine`）；`roving` 提供 tabs/radio group/toolbar/menu/listbox 共享的 roving focus 与 typeahead 行为（组内唯一 tab stop、方向/Home/End、循环与禁用跳过、remembered/preferred stop，以及经注入时钟的累积、超时与重复字符循环），以及无渲染集合导航原语 `collection` 与组作用域 `scope`（`RovingScope`）；`popup` 提供 overlay 栈（打开/关闭阶段、父子关闭顺序）、dismiss 原因矩阵、焦点恢复与受控 open 提案，命令经 `Command::Open`/`Close`/`Focus` 交给组件适配器；`drag` 提供滑块、范围滑块、分栏与拖拽重排共享的指针拖拽会话（按下捕获、阈值、提交/取消、拖拽预览、auto-scroll，按显式步长量化并夹到 `[min, max]` 的单/范围值映射与键盘调整，以及受控同步与辅助技术写入经 `SetValues` 进入的同一值状态）；`disclosure` 提供 disclosure/accordion 的展开状态机（单开/多开、禁用门、受控展开值与先关后开命令）；`tabs` 组合 roving 导航与单选模型（自动/手动激活、RTL、受控选择）；`menu` 组合每层 roving 导航，提供根开合、子菜单层级、RTL 左右语义、typeahead、复选/单选项、Escape 关闭顺序与焦点还原；`toast` 提供短时通知队列（入队、可见上限、优先级准入与驱逐、同键去重、注入时钟驱动的自动消失、悬停/焦点暂停与窗口生命周期关闭），命令经 `Command::Open`/`Close` 交给组件适配器，关闭原因与 `popup` 共享词表；`tooltip` 提供悬停提示与 hover card 行为（悬停/焦点打开延迟、关闭宽限、交互内容保持、`PointerLeave` 等 dismiss 组合与禁用同步），从不发出 `Focus`，打开/关闭阶段继续由 `popup` 拥有；`toggle` 是复选框与开关共享的勾选状态机（三态值、受控待同步提案、禁用/只读门与每次激活至多一条命令）；`radio` 组合 roving 导航与单选模型（自动选择、禁用跳过、RTL、唯一 tab stop、受控提案与不可清空的单选）；`locale` 提供组件与行为共享的 locale 表、标签回退、日期/时间/数字模式与解析、纯日期/范围模型（年月、六周网格、ISO 周编号、有序 `DateRange`），以及固定偏移下的瞬时时间换算。
- `zenui-runtime`：顶层 `clock`、`context`、`dispatch`、`element_ref`、`file_dialog`、`menu`、`node`、`owner`、`roving`、`runtime`、`session`、`signal`（与私有 `signal_view`）、`store`、`task`、`text_edit`、`tray`、`window`；`clock` 提供注入时钟 `RuntimeClock`/`FakeClock`；`roving` 提供 `RovingFocus`/`Typeahead` 的确定性模型；`runtime/` 子模块按 state/mount（bindings/refresh）/mount_attr/style_mount/turn/intent/input/pointer/gesture/context_menu/focus/focus_scope/access_key/text/text_nav/text_pointer/window/session/menu/tray/task/observe/facts/schedule/memo_deps/row_window/snapshot/diagnostics/element_ref/element_query/spacers 拆分，测试在 `runtime/tests/` 按域分组；`test_support` 只在 `test-support` feature 下编译，且 doc-hidden。
- `zenui-render`：私有模块 `assets`、`icon`、`image`、`layout`（含无 `unsafe` 的 `calc_tree` 承载真实 `calc()`/`min()`/`max()`/`clamp()` 布局求值、CSS `order`、变换祖先/`contain: layout | paint`/`will-change` 的 `position: fixed` 包含块，以及 `contain: size | inline-size` 尺寸隔离与 `size`/`layout` 基线抑制）、`paint`（`blend`/`border`/`clip_stack`/`gradient`/`gradient_avg`/`gradient_bands`/`gradient_build`/`gradient_overlay`/`gradient_project`/`gradient_radial`/`gradient_stops`/`gradient_subdiv`/`mask`/`partial`/`records`/`scale`/`scrollbar`/`shadow`/`shape`/`text_effects`，支持广义 N 层 `ActiveClipStack`/`ClipBarrier`、组级不透明度 `EffectSpan`、`clip-path`、CSS 标准内缩逐边边框、逐角椭圆圆角、多层与 `inset` 阴影、线性/径向/圆锥及重复渐变、`background-clip: text`、多图层 `mask-*` 光栅化与 `backdrop-filter` 圆角槽位绘制、`text-shadow`/扩展文本装饰、`::placeholder`/`::selection` 绘制、`ScenePatchManifest` O(K) 增量差分、传递性 backdrop damage 扩散与 damage-closed 局部编码规划 `planned_encode_ops`）、`scene`（`build`/`caret`/`cascade_bands`/`cascade_bridge`/`cascade_bridge_conv`/`cascade_invalidation`/`cascade_legacy_project`/`cascade_tree`/`clip_path`/`conditions`/`damage`/`defaults`/`element`/`error`/`hover_stability`/`incremental`/`incremental_eq`/`interaction`/`layout`/`layout_overlay`/`motion`/`motion_engine`/`motion_legacy`/`motion_pass`/`motion_presence`/`motion_transform`/`overlay`/`paint_record`/`paint_visuals`/`placement`/`property_tree`/`pseudo`/`retained`/`scroll`/`scroll_snap`/`spatial_grid`/`stacking`/`style`/`style_interp`/`text_decoration`/`view`）、`text`（`color`/`hyphen`/`line_break`/`opentype`/`shaped`/`transform`，承载 S08 统一最优断行引擎、空白/大小写/假名预处理与 `SourceMap`、OpenType 特性/变体/合成小型大写与 `HyphenationProvider`）；`accessibility` 与 `gpu`（含统一 WGSL Render-Graph v2 `filter_{pipeline,graph,schedule}` / `mask_pipeline` / `backdrop_{graph,plan}` 与事务性持久渲染目标 `PersistentTarget`）是公开子模块，其余公共类型（含 `HyphenationProvider`、`PseudoSceneElement`、`PseudoSlot`、`PointerEventsVal`、`UserSelectVal`、`PersistentTarget`、`planned_encode_ops`）在 crate 根 re-export；`accessibility::structure` 是私有子模块，从已提交树形与行带派生表格行列、表头与树层级。`scene::property_tree`、`scene::stacking`、`scene::incremental` 与 `scene::spatial_grid` 以正交 `TransformTree`/`ClipTree`/`EffectTree`、本地坐标 `Arc<PaintElement>`、写时复制分页 `PagedItems`、2D `SpatialGrid`、O(1) `NodeId` 索引与 CSS 2.2 Appendix E 7 桶 `DisplayList` 统一驱动 Tier 1A/1B O(K) 增量发射、`a11y_generation` UIA 跳过、绘制、命中、裁剪、组级不透明度与内联 caret/滚动条；`scene::pseudo` 把 `::before`/`::after` 作为源元素 Taffy 子树中的合成子盒参与布局、绘制与增量 damage，并严格排除在 `Scene::elements()`、`hit_test` 与 UIA 之外；`::placeholder`/`::selection` 经 `scene::paint_visuals` 稀疏载荷在绘制期覆写。`RetainedLayout` 同步保留 `RetainedCascadeTree`，通过交互路径对称差集、8 轴关系位集、`MatchDepRecorder` 反向依赖边与 `Inherited::from_parent` / `read_parent_non_inherited` 继承剪枝执行亚线性增量求值（`LayoutStats::styles_resolved` 计量当帧实际样式求值次数），并在窗口化 `For` 行带中维持逻辑兄弟序号与未挂载断档隔离；`scene::hover_stability` 提供宿主无关的 `HoverConvergence` 两遍收敛与静止指针振荡锁定器（`HoverOscillationDiagnostic`）；`cascade_bridge` 只读取 `ComputedStyle` 的紧凑定点与类型化字段（零帧路径 CSS 字符串解析），经 `WrittenProperties`/`written_explicit` 在并存期精确叠加，且 `display: none` 在布局、发射、滚动、层叠、命中与无障碍全管线跳过。`icon` 提供 24 单位设计坐标的内建/注册字形、注册表与已放置几何。`image` 提供规范化像素资产、Copy 内容 handle、`ImageRegistry` 与已放置几何：像素固定为 RGBA8、sRGB、预乘 alpha，注册表是 `SceneEnv` 输入；`image` 元素按 `name` 或 Copy 内容身份 `handle` 选择已登记资产，两者互斥；GPU 纹理按内容身份与设备代际缓存，同一代际内共享一次上传。`text` 的彩色字形识别只读字体表目录，为每个 run 报告 `ColorGlyphFormat`（COLR/CPAL、CBDT/CBLC 或 sbix、单色）；`paint` 按 glifo 的 COLR > 位图 > 轮廓级联绘制，PNG 位图经当前设备代际的字形图集，无法绘制或超出图集上限的字形画替换标记并在 `PaintStats::glyph_fallbacks` 计数，整形、caret、selection 与 UIA 偏移不变。`scene::motion`、`motion_engine`、`motion_pass`、`motion_presence` 与 `motion_legacy` 实现统一前置 `Animate` 引擎（`Resolve → Animate → Layout → Emit`，[ADR-0079](docs/adr/0079-motion-on-computed-values.md)、[ADR-0088](docs/adr/0088-unified-computed-value-motion-presence-and-target-layout.md)）：持有确定性 `Ticker`、四域计算值过渡（Oklab 颜色与 `currentColor`/继承同步）、`@keyframes`、`@starting-style`、统一渲染器托管 Presence（原子入场 + 活体布局 `inert` 退出幽灵）与 L2 目标布局缓存；宿主经 `SceneCache::advance` 推进时钟、通过 `motion_checkpoint()`/`restore_motion_checkpoint()` 支持事务性跨帧悬停收敛，并从 `Scene::is_animating`/`Scene::frame_delay` 调度帧，空闲停帧。`scene::layout` 与 `scene::layout_overlay` 把 Taffy 的 flex、grid、绝对/固定定位与独立 overlay 发射成统一场景几何；`scene::conditions` 在发射前测量声明容器并对受影响的子树做有界第二次布局，固定点校验失败是显式错误。`Scene::hit_test` / `hit_chain` / `scrollbar_at` 按 `DisplayList` 逆序经 `inv_world_transform` 与 `ClipTree` 求值并携带 `local_size` 与逆变换，供指针 `local_position`、拖拽与滚动条拖动使用；`Scene::cursor_at`/`cursor_for` 在同一命中路径上解析 `Cursor` 语义。`Scene::scroll_container(s)`、`scroll_chain_at` 与 `scrollbars` 发布含正侧变换溢出的嵌套滚动度量，`Scene::scroll_offsets_to_reveal_within` 使用 `target_visual_bounds()` 逐层计算显露偏移；`Scene::caret_visual_bounds` / `caret_visual_bounds_at` 与 `SceneElement::caret_index` 在变换与裁剪下对齐 IME 与编辑定位；`Scene::anchor_visibility` 与 `overlay` 锚定放置同样读取 `target_visual_bounds()`；UIA 读取 `SceneElement::uia_bounds()`（排除 `clip-path` 保留 `sr-only`）。`Scene::word_range`/`word_before`/`word_after` 与 `Scene::line_range` 服务词/行编辑，`Scene::row_bands` 把每个窗口化 `For` 的行带解析到最近垂直裁剪祖先的视口几何。场景从 `SceneEnv` 的主题解析 class token 并派生绘制调色板，`paint` 与 `gpu` 只使用场景携带的调色板。
- `zenui-host`：私有模块 `clipboard`、`context_menu`、`dialog`、`error`、`icon`、`preferences`、`tray`、`window`；根 re-export 只包含 trait 与宿主中立数据。
- `zenui-windows`：根级 `drag_drop`、`file_dialog`、`host_id`、`ole`、`shortcuts`、`startup`；`host` 下按系统分 `accessibility`（`bridge`/`events`（含 `planner`）/`grid`/`overlays`/`patterns`/`scroll`/`text`；`grid` 实现 Grid/GridItem 与 Table/TableItem provider）、`clipboard`、`cursor`（语义光标到系统标准光标映射与刷新）、`dialog`、`gpu`、`ime`、`input`（统一指针核心与 `WM_POINTER*`/鼠标回退、手势截止定时器、键盘与快捷键）、`menu_tray`（`context_menu`/`menus`/`tray`）、`preferences`、`scroll`、`window`（`class`/`proc`），并在 crate 根 re-export `accessibility`、`clipboard`、`menus` 与 `menu_tray` 的 presenter 类型；宿主测试在 `host/tests/` 按 lifecycle、input、IME、GPU、菜单/托盘/对话框、accessibility、preferences、光标与 soak 分组。
- `zenui-shadcn`：皮肤层；`recipe` 把配方保持为数据（类型化变体枚举加 class 字面量，字面量按封闭词表解析），`separator` 提供部件皮肤 `Separator`（经 `PartRenderer` 把 slot、变体 data 属性与配方 class 交给调用方渲染的元素）；配方在前、调用方 class 在后；不含行为、键盘、焦点或可访问性语义。
- `zenui`：`presentation`、`view`、`ui` 与 `shadcn` 是转发模块；根路径只承载 runtime 发布的类型、宏与冻结的挂载计划别名；其余类型经 `model`、`style`、`view`、`presentation`、`ui`、`shadcn` 模块导出；`prelude` 是便利子集；测试在 `crates/zenui/tests/app_flow/`、`crates/zenui/tests/sdk.rs` 与 `crates/zenui/tests/compile_fail.rs`。
- `zenui-test`：`app`、`error`、`host`、`tree`、`window`；`TestApp` 拥有 `Runtime`，`TestWindow` 是借用视图，`TestTree` 是去身份的结构投影；测试在 `tests/test_host/`。
- `zenui-app`：`TodoApp`、`UiState`、`Snapshot` 与确定性场景；只依赖 `zenui-core`。
- `zenui-conformance`：只承载 `tests/public_sdk/main.rs` 一个领域 harness，不实现库逻辑；全工作区唯一的 trybuild harness 在 `crates/zenui/tests/compile_fail.rs`。
- `zenui-demo`：共享 Todo 组件树与 `seed`；宏的 `::zenui::…` 绝对路径由 `extern crate zenui_runtime as zenui` 满足，不引入 facade。
- `zenui-gallery`：`pages`（actions、forms、overlays、panels、navigation、feedback、display、data、states、themes、RTL、文本缩放、高对比度、commands）、`golden`（矩阵、canonical 绘制记录、检查、更新与失败产物）、`app`（可见窗口外壳）与 `assets`（固定字体、棋盘图像与高对比度样例）；离屏入口是 `tests/goldens.rs`，可见宿主只在 Windows 二进制中使用。
- `zenui-perf`：二进制入口与 `alloc`/`baseline`/`fingerprint`/`harness`/`workloads`。
- `zenui-test-support`：`oracle` 与差分重放夹具。
- `zenui-platform-tests`：只有 `tests/windows_e2e/` 一个领域 harness；`src/lib.rs` 只承载 crate 边界与 unsafe 禁止声明。
- `xtask`：`main.rs` 的命令分派与 `check-architecture` 汇总；`edges`、`unsafe_scan`、`budgets`、`files`、`metadata`、`size_report` 与 `consumer` 分别负责依赖边、unsafe 边界、文件与分层测试预算、文件读取、workspace 元数据、尺寸报告与最小 consumer。`budgets` 的 `TEST_LAYERS` 与 `TEST_TARGETS` 是层上限与目标归属的唯一登记处；`evaluate_test_plan` 可用合成清单独立验证超预算行为。

## 不变量

1. **unsafe 边界**（[ADR-0001](docs/adr/0001-windows-host-raw-win32.md)）：平台 unsafe 只出现在 `zenui-windows`，每个生产 `unsafe` 块都有安全说明。`zenui-perf` 的计数分配器需要 `GlobalAlloc` 的 unsafe 实现，是验证工具中的唯一例外，只有 `crates/perf/src/alloc.rs` 在 allowlist 中。除 windows 与 perf 外，其余 crate 的源码不含 unsafe，且都在 crate 根声明 `#![forbid(unsafe_code)]`；`check-architecture` 校验该声明、宿主的安全注释与 perf 的 allowlist。
2. **单向呈现管线**（[ADR-0002](docs/adr/0002-presentation-pipeline.md)、[ADR-0026](docs/adr/0026-published-presentation-updates-and-deltas.md)）：runtime 发布 `PresentationSnapshot`/`PresentationUpdate`，renderer 从快照构建 `Scene`，host 把场景呈现到 surface；没有第二棵用于 diff 的保留树。UIA 不消费 delta，而是从快照与同一份场景派生整树（[ADR-0012](docs/adr/0012-uia-derived-tree-and-action-queue.md)）。
3. **渲染栈可替换**（[ADR-0003](docs/adr/0003-native-renderer-stack.md)）：Taffy、Parley、glifo、skrifa 与 vello_gpu 只在 `zenui-render` 接入；`wgpu` 由 render 的设备层与 windows 的 surface 共用，runtime 不出现 renderer 类型。`scene` 是替换渲染后端的 seam。
4. **窗口与关闭协议**（[ADR-0007](docs/adr/0007-window-catalog-and-close-epoch.md)）：runtime 拥有窗口目录、activation、树、焦点、caret/selection 与 close epoch；host 只驱动原生消息与 surface，不保留第二份关闭决定或编辑状态。
5. **UIA 派生**（[ADR-0012](docs/adr/0012-uia-derived-tree-and-action-queue.md)）：每个 HWND 的 UIA 树从当前 snapshot 与 scene 派生；写操作进入该窗口唯一的 typed action queue，由 UI 线程重验；没有进程级 UIA 树，也没有 provider 线程的 runtime 写入。
6. **响应式生命周期**（[ADR-0027](docs/adr/0027-reactive-slot-recycling-and-cleanup.md)）：槽位复用推进 generation，旧句柄不会命中新节点；owner cleanup 决定资源释放顺序；没有全局注册表或跨 runtime 的槽位复用。
7. **契约方向**（[ADR-0028](docs/adr/0028-virtual-workspace-and-facade.md)、[ADR-0029](docs/adr/0029-presentation-contract.md)、[ADR-0030](docs/adr/0030-view-contract.md)、[ADR-0031](docs/adr/0031-host-contract.md)、[ADR-0081](docs/adr/0081-presentation-carries-the-interned-style-set-handle.md)）：presentation 是纯数据，不含几何、闭包或运行时状态，快照携带的 `StyleSet` 是 `zenui-style` 驻留表里的句柄、注册表不在 presentation；view 不依赖 runtime，也不携带 runtime 句柄；host 不含 Win32 类型、不调用 OS；facade 不依赖 render、host 或 windows；runtime 不依赖 renderer、host 或平台 crate。
8. **唯一公共路径**（[ADR-0032](docs/adr/0032-public-api-tiers.md)、[ADR-0055](docs/adr/0055-ui-crate-and-facade.md)、[ADR-0068](docs/adr/0068-shadcn-skin-crate-and-second-public-path.md)、[facade 规范路径](docs/internals/facade-规范路径.md)）：每个公共类型只有一个 canonical path；`zenui::model`、`zenui::style`、`zenui::view`、`zenui::presentation`、`zenui::ui`、`zenui::shadcn`、`zenui::prelude` 是模块入口；宏默认生成 `::zenui::view::*`、`::zenui::style::*` 与 facade 根类型/函数，内部 crate 用显式宏根把同一组路径指向 `::zenui_runtime`；`zenui::ui` 是内部组件/行为 crate 的唯一公共路径，`zenui::shadcn` 是内部皮肤 crate 的唯一公共路径。根上的 `MountPlan`/`MountError`/`MountResult` 是宏输出冻结的别名，不对应第二个规范路径。
9. **稳定性与发布**（[ADR-0032](docs/adr/0032-public-api-tiers.md)）：Tier 1/2/3 按 crate 划分；公共报告/诊断类型优先 `#[non_exhaustive]`；sealed trait 只用于明确不允许下游实现的内部扩展点；`doc(hidden)` 不是可见性或 semver 边界；1.0 前全部 crate `publish = false`。
10. **测试与尺寸预算**：生产文件目标区间 500–1,500 行；SDK 生产文件硬上限 2,000 行，D13 引擎例外上限 3,000 行（当前 2 个：`crates/runtime/src/runtime/state.rs` 2,894、`crates/core/src/txn.rs` 2,621）。顶层集成测试目标按层分配：behavior 11、scene 5、property 1、ui 4、sdk 6、uia 2、windows 5、gallery 3、perf 2、engine 10，合计上限 49（当前 37 个）；每个目标必须在 `xtask` 的 `TEST_TARGETS` 登记所属层，未登记目标、失效登记项与超过层上限都让 `check-architecture` 失败。GPU、UIA 与 hidden smoke 在同一串行批次执行（`--test-threads=1`，不并行共享显示与合成资源）；`zenui-test-support` 只允许出现在 dev-dependencies。`size-report` 报告行数热点、每层目标占用与上限；`check-architecture` 同时编译只依赖公共 facade 的最小 consumer。当前 SDK 生产文件 776 个、479,454 行，23 个超过 1,500 行。

## 刻意不存在

- 没有全局 runtime 单例、进程级 UIA 树或第二份编辑状态；应用级状态属于应用 owner 或具体 activation。
- 没有第二棵用于 diff 的保留树；呈现是已提交快照的单向投影，滚动等呈现环境值不进入快照。
- 没有 `utils`/`common` 这类无领域归属的模块；新模块必须属于既有词汇、契约、引擎或平台层。
- 没有为所有平台预先抽象；`zenui-host` 只定义已存在的宿主能力，新平台实现同一组 trait。
- 不在 runtime 中暴露 renderer 或平台类型；不在 facade 中保留实现逻辑、状态机或 renderer/host 依赖。
- 1.0 前不发布任何 crate。除 `zenui-runtime` 的非默认 `test-support` feature（只由 dev-only 的 `zenui-test-support` 启用）外，内部 crate 不引入 feature flag；未来若引入，默认 feature 由 facade 拥有。
- 不把 `doc(hidden)` 当作公共面裁剪或 semver 边界；隐藏项仍可被依赖，稳定性承诺只来自 Tier 与规范路径。

## 公共 API 分层

| Tier | crate | 承诺 |
|---|---|---|
| 1（稳定） | `zenui`、`zenui-windows`、`zenui-macro`、`zenui-style` | SDK 公共面：semver、文档、prelude 与规范路径 |
| 2（进阶契约） | `zenui-render`、`zenui-host`、`zenui-presentation`、`zenui-test` | 自定义渲染器、宿主与测试宿主的契约：semver，但演进快于 Tier 1；公开类型优先 `#[non_exhaustive]` |
| 3（实现细节） | `zenui-core`、`zenui-view`、`zenui-runtime`、`zenui-behavior`、`zenui-ui`、`zenui-shadcn`、`zenui-css`、`zenui-tailwind` | 通过 facade 使用；直接依赖不承诺路径或模块稳定 |

验证 crate（`zenui-app`、`zenui-conformance`、`zenui-demo`、`zenui-gallery`、`zenui-perf`、`zenui-test-support`、`zenui-platform-tests`）与 `xtask` 不属于 Tier 1–3，也不发布；它们的依赖只服务仓库内验证。

### 规范路径

| 入口 | 内容 | 定义 crate |
|---|---|---|
| `zenui`（根） | runtime 发布的常用类型、宏函数（`view!`、`component`、`css!`），以及它与契约共享的词汇 | `zenui-runtime`、`zenui-view`、`zenui-core`、`zenui-macro` |
| `zenui::model` | 行模型、字段与过滤身份、事务词汇、行集 | `zenui-core` |
| `zenui::style` | 编译期样式词表：属性、颜色、条件、长度、值，`vocabulary` 词汇登记，`token` 与 `theme` 契约，以及 `cascade` 阶段与原点契约 | `zenui-style` |
| `zenui::view` | 输入契约：挂载计划、事件载荷、`Read`、handler 与挂载错误 | `zenui-view` |
| `zenui::presentation` | 呈现输出契约：节点身份、快照、增量与文本编辑状态 | `zenui-presentation` |
| `zenui::ui` | 组件与行为层：组件入口，行为经 `zenui::ui::behavior` 暴露 | `zenui-ui`、`zenui-behavior` |
| `zenui::shadcn` | 皮肤层：配方数据与部件皮肤 | `zenui-shadcn` |
| `zenui::prelude` | 高频稳定类型与宏的便利子集 | facade 汇总 |

`prelude` 不定义规范路径，也不承诺完整导出；新类型先进入规范路径，稳定且高频后才加入。完整路径表、宏契约与已移除的转发见 [facade 规范路径](docs/internals/facade-规范路径.md)。

## 验证

当前可执行的核对命令：

```sh,ignore
cargo metadata --format-version 1 --no-deps --locked   # crate 列表与 normal 边
cargo tree -p zenui --edges normal                     # facade 只出现十一个 workspace 依赖
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo test --workspace --doc --locked
cargo test -p zenui-gallery --locked                     # 确定性离屏绘制记录矩阵
cargo run -p xtask --locked -- check-architecture        # 边、unsafe、分层预算与最小 consumer
cargo run -p xtask --locked -- size-report               # 行数热点与分层测试目标占用
```

`cargo tree -p zenui --edges normal` 的 workspace crate 只应出现 `zenui-core`、`zenui-style`、`zenui-css`、`zenui-tailwind`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro`、`zenui-behavior`、`zenui-ui` 与 `zenui-shadcn` 十一个；`zenui-render`、`zenui-host` 与 `zenui-windows` 不应出现（第三方依赖照常出现在树中）。`check-architecture` 执行同一核对，并额外检查 unsafe 边界、文件与分层测试目标预算、最小公共 consumer。

集成测试按行为所有者组织，共有 37 个顶层目标，按层登记在 `xtask/src/budgets.rs`。engine 的 10 个在 `crates/runtime/tests/<harness>/`（events、text、models、windows、turns、owners、schedule）、`crates/core/tests/model/`、`crates/app/tests/app/` 与 `crates/demo/tests/demo/`；sdk 的 5 个在 `crates/zenui/tests/app_flow/`、`crates/zenui/tests/sdk.rs`、`crates/zenui/tests/compile_fail.rs`、`crates/test/tests/test_host/` 与 `crates/conformance/tests/public_sdk/`；scene 的 3 个在 `crates/render/tests/{gpu.rs,renderer_probes.rs,scene/}`；windows 的 3 个在 `crates/windows/tests/{file_dialog,hidden_smoke}` 与 `crates/platform-tests/tests/windows_e2e/`；property 的 1 个在 `crates/zenui-test-support/tests/property/`；ui、uia 与 perf 各 1 个，分别在 `crates/zenui/tests/ui/`、`crates/windows/tests/uia_client/` 与 `crates/perf/tests/workloads/`；behavior 的 11 个在 `crates/behavior/tests/{kernel,locale,popup,roving,selection,drag,disclosure,tabs,menu,toast,tooltip}/`；gallery 层的 1 个目标在 `crates/gallery/tests/goldens.rs`，覆盖确定性离屏绘制记录矩阵，其余额度为可见验收保留。全工作区只有 `crates/zenui/tests/compile_fail.rs` 一个 trybuild harness。金字塔层级、命令与证据边界见[测试架构](docs/internals/测试架构.md)，gallery 的页面、黄金策略与证据边界见 [gallery 与黄金回归](docs/internals/gallery与黄金回归.md)。

## 相关文档

- [GLOSSARY.md](GLOSSARY.md)：共享领域词汇。
- [docs/adr](docs/adr/)：已接受的架构决策。
- [facade 规范路径](docs/internals/facade-规范路径.md)：公共入口、宏契约与 Tier 表。
- [词汇登记](docs/internals/词汇登记.md)：intrinsic、Role、属性键与事件键的登记与并存边界。
- [设计 token 与主题](docs/internals/token与主题.md)：token 类别、刻度、主题模式与高对比度契约。
- [技术架构](docs/internals/技术架构.md)：目标技术模型与身份、执行边界。
- [工作区治理](docs/internals/工作区治理.md)：成员继承、MSRV、lint 与尺寸基线。
- [测试架构](docs/internals/测试架构.md)：测试金字塔、按层 target 预算、串行规则与证据边界。
- [验证重点](docs/internals/验证重点.md)与[门禁覆盖](docs/internals/门禁覆盖.md)：行为证据到测试的映射。

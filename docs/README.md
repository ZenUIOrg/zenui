# 文档地图

本页是 ZenUI 文档的唯一入口。先确定你要找的是“现在是什么”“为什么这样定”“当时跑了什么”还是“打算做什么”，再进入对应目录。文档类型与更新规则见[文档策略](agents/doc-policy.md)。

## 按任务找

| 你想… | 去… |
| --- | --- |
| 知道现在能做什么、还缺什么 | [当前能力](status.md) |
| 写一个 ZenUI 应用 | [用户指南](guide/) · [快速开始](guide/快速开始.md) · [从空目录开始](guide/从空目录开始.md) |
| 查界面语法 | [视图语法参考](reference/视图语法参考.md) |
| 用元素引用与组件能力 | [元素引用与组件能力](guide/元素引用与组件能力.md) |
| 改内部实现 | [ARCHITECTURE.md](../ARCHITECTURE.md) · [实现架构](internals/) |
| 查领域术语 | [GLOSSARY.md](../GLOSSARY.md) |
| 看为什么这样设计 | [ADR 索引](adr/README.md) |
| 看还没实现的设计 | [设计索引](design/README.md) |
| 看验收记录与证据 | [验收索引](acceptance/README.md) |
| 了解产品方向 | [愿景](product/愿景.md) · [路线图](product/路线图.md) |
| 了解 agent 约定 | [AGENTS.md](../AGENTS.md) · [领域文档约定](agents/domain.md) · [Issue 约定](agents/issue-tracker.md) · [Triage 标签](agents/triage-labels.md) |

## 目录与生命周期

| 目录 | 内容 | 生命周期 |
| --- | --- | --- |
| `status.md` | 当前能力、证据链接与缺口 | 当前；随能力更新 |
| `guide/` | 用户任务指南 | 当前；随 SDK 更新 |
| `reference/` | 语法与参考 | 当前；随实现更新 |
| `internals/` | 当前实现架构、门禁与验证 | 当前；随代码同 PR 更新 |
| `adr/` | 已接受的决策 | 冻结；append-only |
| `design/` | 目标模型与设计提案 | 草案/冻结；实现后归档 |
| `acceptance/` | 历史验收记录与证据 | 冻结；新运行新建记录 |
| `product/` | 愿景与路线图 | 当前；按阶段更新 |
| `agents/` | 代理与工具约定 | 当前；随流程更新 |

## 用户指南

- [快速开始](guide/快速开始.md)：模板入口、工具链、工作区结构与内部示例。
- [从空目录开始](guide/从空目录开始.md)：在仓库外复制模板或使用 git 依赖，准备 Windows 构建环境、运行第一个窗口并生成 release exe。
- [界面与组件](guide/界面与组件.md)：组件层 `zenui::ui`、属性、条件、列表和 `view!`。
- [元素引用与组件能力](guide/元素引用与组件能力.md)：`ElementRef` 的生命周期、`ref` 绑定、焦点/滚动/锚点能力、关系语义与失效错误。
- [焦点与作用域](guide/焦点与作用域.md)：Tab 顺序与跳过、模态焦点作用域与背景 inert、焦点恢复、roving focus/typeahead 与 active descendant。
- [数据与更新](guide/数据与更新.md)：Signal、Memo、Store、Field 和异步边界。
- [窗口与任务](guide/窗口与任务.md)：窗口实例、关闭确认、对话框、任务归属、runtime 截止调度与延迟任务。
- [样式与输入](guide/样式与输入.md)：静态 class、typed style、文本编辑和 IME。
- [渲染场景](guide/渲染场景.md)：布局、文本、绘制、内容接入和 GPU 渲染层。
- [用 zenui-test 测试应用](guide/用zenui-test测试应用.md)：公共测试宿主、输入注入、假时钟与 tick、隐藏/显示、结构/场景/无障碍断言、framework-free 部件挂载、按键序列与结算观测、APG pattern 校验与迁移。

## 参考

- [视图语法参考](reference/视图语法参考.md)：`view!` 的标签、属性、事件、数据位与条件语法。
- [动作组件](reference/动作组件.md)：无样式 `zenui::ui::{Button, Toggle, ToggleGroup}`、`zenui::shadcn::{Button, Toggle, ToggleGroup, ToggleGroupItem}` 与 `Link` 的 props、禁用/加载、多态 `render`、键盘与 UIA。
- [反馈与展示组件](reference/反馈与展示组件.md)：无样式 `zenui::ui` 部件原语（`Separator`、`Avatar`、`Progress`）与 `Meter`/`Image`/`VisuallyHidden`，以及 `zenui::shadcn` 的 `Card`、`Badge`、`Alert`、`Kbd`/`KbdGroup`、`Label`、`Skeleton`、`Spinner`、`Separator`、`Avatar`、`Progress`、`Empty`、`Item`、`Marker`、`AspectRatio`、`ButtonGroup` 部件与 nova 配方。
- [布局参考](reference/布局参考.md)：flex、二维网格、尺寸与约束、绝对定位、包含块与 aspect-ratio 的当前行为。
- [文本排版参考](reference/文本排版参考.md)：truncate、line-clamp、装饰线、字距与断行规则，以及 caret/selection/UIA 的显示映射。
- [彩色字形与 Emoji](reference/彩色字形与Emoji.md)：COLR/CPAL 与 CBDT/CBLC 的格式识别、应用交付字体、显式替换、缓存身份与 UIA 边界。
- [方向与 RTL](reference/方向与RTL.md)：方向环境、逻辑对齐、文本镜像、滚动条侧、锚点 side 与方向性图标规则。
- [区域设置与格式化](reference/区域设置与格式化.md)：locale 表、标签回退、日期/时间模式、数字分组与解析、周起始、固定偏移与显式错误。
- [选择控件](reference/选择控件.md)：`Checkbox`、`Switch` 与 `RadioGroup` 的 props、受控/非受控、键盘矩阵、UIA Toggle/Selection 契约与验证入口。
- [选择与列表组件](reference/选择与列表组件.md)：`Listbox`、`Select` 与无样式/shadcn `NativeSelect` 的项/分组、选择与 typeahead、锚定弹层、dismiss 与焦点恢复、UIA 投影与已知边界。
- [组合框与自动完成](reference/组合框与自动完成.md)：`Combobox` 与 `Autocomplete` 的文本/选择分离、过滤与异步结果契约、键盘/指针矩阵、提交与取消策略、UIA 与 IME。
- [命令面板](reference/命令面板.md)：`CommandPalette` 的命令目录、查询/过滤与外部竞态、键盘与执行路径、活动结果与已执行选择、模态焦点、UIA 与已知边界。
- [图标](reference/图标.md)：`icon` 叶节点、内建矢量图标集、尺寸/颜色/描边、RTL 镜像、自定义注册与辅助功能语义。
- [图像](reference/图像.md)：`image` 叶节点、固有尺寸、fit/对齐、圆角裁剪、占位/错误、WIC 解码、GPU 纹理代际与辅助功能语义。
- [滚动与裁剪](reference/滚动与裁剪.md)：逐轴 overflow、每容器偏移、嵌套裁剪、滚轮链、覆盖式滚动条与 UIA 滚动。
- [滚动视图组件](reference/滚动视图组件.md)：`ScrollView` 的轴、视口尺寸、滚动条档位、焦点与键盘、嵌套显露、UIA Scroll 与虚拟化组合。
- [分栏与拖拽重排](reference/分栏与拖拽重排.md)：`ResizableSplit` 与 `DragReorder` 的比例/顺序模型、指针与键盘、取消与受控收敛、auto-scroll、拖拽预览边界与 UIA 映射。
- [光标](reference/光标.md)：`cursor-*` 词表、角色/固有默认、禁用与抓取瞬态、命中/捕获生命周期与 Windows 宿主映射。
- [手势](reference/手势.md)：tap、long-press、pan 与 pinch/rotate 的识别矩阵、阈值、事件载荷、取消、long-press 菜单与 runtime 截止接线。
- [滑块组件](reference/滑块组件.md)：统一多 thumb `Slider` 家族（无样式 6 部件 + `zenui::shadcn::Slider`）的值模型、最小间距、零分配百分比布局、指针/键盘矩阵、方向与 RTL、禁用/只读与 UIA RangeValue。
- [菜单与下拉菜单](reference/菜单与下拉菜单.md)：`Menu`/`DropdownMenu` 组件、项与选项、键盘/指针/typeahead、勾选值、dismiss 所有权、UIA 与 RTL。
- [文本字段组件](reference/文本字段组件.md)：`TextField`、`PasswordInput`、`SearchInput`、`Textarea`、`NumberInput`、`Field` 与无样式 `ui::Input` / `shadcn::{Input, Textarea, InputGroup, Field}` 家族的值模型、字段组合、密码/搜索/数字/多行策略、助记符与 UIA 映射。
- [文件选择、拖放与表单组件](reference/文件选择拖放与表单.md)：`FilePicker`、`DropZone` 与 `Form` 的对话框家族、任务归属、OLE 拖放接受策略、字段登记、提交/取消/重置、错误摘要与 UIA 映射。
- [日历、日期范围与时间选择器](reference/日历与日期选择器.md)：`Calendar`、`RangeCalendar`、`DatePicker`、`DateRangePicker` 与 `TimePicker` 的日期/月份/范围/时间值模型、六周网格、范围预览与两次提交、时间步进、文本提交策略、locale/RTL 与 UIA Grid/Selection/ExpandCollapse/Value。
- [基础表格](reference/表格组件.md)：`Table` 的行 Store、列宽与对齐、选择与键盘、窗口化行、吸顶表头、空/加载状态、UIA Table/Grid 与 RTL。
- [数据网格组件](reference/数据网格组件.md)：`DataGrid` 的排序与比较器、列宽/列序调整、固定列与水平列窗口、二维导航、单元格编辑、UIA ItemStatus 与 UIA 行列计数。
- [树组件](reference/树组件.md)：`Tree` 的前序可见行、展开/选择/勾选所有权、单选/多选与可勾选三态、延迟子节点、键盘与 typeahead、滚动显露、辅助功能映射与规模/拖拽边界。
- [动效与绘制效果](reference/动效与绘制效果.md)：确定性时钟与帧调度、四域计算值过渡与 Oklab 插值、`@keyframes`、`@starting-style`、统一 Presence、阴影、滤镜混合、绘制变换与 reduced motion。
- [导航与折叠组件](reference/导航与折叠组件.md)：`Tabs`、`Accordion`、`Collapsible`、`SegmentedControl`、`Toolbar`、`Pagination` 与 `Breadcrumb` 的属性、键盘与焦点、受控值收敛、UIA 与溢出/边界。
- [浮层组件](reference/浮层组件.md)：`Popover`/`Popconfirm`/`Tooltip`/`HoverCard`/`ToastHost` 的触发器与 dismiss 矩阵、悬停延迟与锚定投影、受控打开、焦点、toast lane、runtime 计时、实时区域与已知边界。
- [对话框组件](reference/对话框组件.md)：`Dialog`/`AlertDialog` 的窗口框架、打开与受控收敛、焦点与 dismiss 矩阵、UIA 映射与已知边界。
- [Sheet 与 Drawer](reference/Sheet与Drawer.md)：边缘面板的贴边方向与 RTL、尺寸、模态/非模态、dismiss 矩阵、焦点、滑入滑出与 UIA 映射。

## 实现

- [技术架构](internals/技术架构.md)：目标技术模型、身份、执行边界与研究借鉴。
- [响应式与呈现](internals/响应式与呈现.md)：事件路由、turn、固定时钟采样、读源、提交管线、行身份与快照发布的当前契约。
- [行为内核](internals/行为内核.md)：显式状态机、类型化命令、runtime 注入时钟、冻结计时器身份、owner 生命周期与组合契约。
- [可按下行为](internals/可按下行为.md)：按压瞬态、Enter/Space 激活、焦点/捕获、禁用门与可切换语义。
- [字段与表单语义](internals/字段与表单.md)：label/description/error 目标、required/invalid、禁用/只读、错误实时区域与表单提交合成。
- [选择与 listbox 模型](internals/选择模型.md)：以稳定项键保存 selected/active/anchor，覆盖单选/多选、范围、全选、禁用跳过与 controlled/uncontrolled 值。
- [roving focus 与 typeahead 行为](internals/roving与typeahead.md)：组内唯一 tab stop、方向/Home/End、循环与禁用跳过、remembered/preferred stop，以及 typeahead 累积、超时与重复字符循环。
- [弹层行为](internals/弹层行为.md)：popup 栈、打开/关闭阶段、dismiss 原因矩阵、焦点恢复与受控 open。
- [拖拽与滑块模型](internals/拖拽模型.md)：共享指针拖拽会话的捕获、阈值、值映射、键盘调整、auto-scroll、预览与取消。
- [展开折叠行为](internals/展开折叠行为.md)：disclosure/accordion 的展开值、单开/多开、禁用门与受控请求同步。
- [选项卡行为](internals/选项卡行为.md)：组合 roving 导航与单选模型的 tablist、自动/手动激活、RTL 与受控选择。
- [菜单导航行为](internals/菜单导航行为.md)：菜单根开合、子菜单层级、RTL 左右语义、typeahead、复选/单选项与关闭顺序。
- [选择控件行为](internals/选择控件行为.md)：勾选三态与单选组的显式状态机、受控提案、禁用/只读门与组件适配器职责。
- [toast 队列与计时](internals/toast与计时.md)：入队、可见上限、优先级准入与驱逐、同键去重、runtime 截止来源驱动的自动消失、悬停/焦点暂停与窗口生命周期关闭。
- [悬停提示行为](internals/悬停提示行为.md)：tooltip/hover card 的悬停与焦点打开延迟、关闭宽限、交互内容保持、dismiss 组合、箭头与 UIA 描述语义。
- [渲染与平台](internals/渲染与平台.md)：布局、文本、绘制、内容接入和宿主能力。
- [词汇登记](internals/词汇登记.md)：intrinsic、Role、属性键与事件键的类型化登记、快照语义边界与从字符串 role/aria 的迁移规则。
- [设计 token 与主题](internals/token与主题.md)：颜色、间距、圆角、字体、阴影、动效与 z 层级 token，以及 light/dark/高对比度主题契约。
- [facade 规范路径](internals/facade-规范路径.md)：公共入口、宏契约与 Tier 表。
- [工作区治理](internals/工作区治理.md)：成员继承、实测 MSRV、release profile 与尺寸基线。
- [性能门禁](internals/性能门禁.md)：固定负载、基线文件、计数上限与时间噪声预算。
- [测试架构](internals/测试架构.md)：测试金字塔、按层 target 预算、串行规则与证据边界。
- [UIA client harness 与人工矩阵](internals/UIA客户端harness.md)：隐藏窗口的树、属性、pattern 与事件断言，组件新增 UIA 行的步骤，以及人工 Narrator/Inspect 矩阵和证据边界。
- [Gallery 与可见验证](internals/gallery与黄金回归.md)：基于 Tailwind 4.3.5 与真实可见窗口的组件交互工作台（随组件重写逐页扩展）。
- [Fuzz 与 property 测试](internals/fuzz与property测试.md)：确定性 harness 的输入面、语料、seed 复现、最小化与冒烟预算。
- [验证重点](internals/验证重点.md)：目标模型落地时需要验证的关键语义。
- [门禁覆盖](internals/门禁覆盖.md)：正确性、性能、文档与 ADR 门禁到测试/页面的映射。
- [架构总览](../ARCHITECTURE.md)：当前 workspace 的分层、依赖图、模块地图、不变量与公共 API 分层。

## 决策与设计

- [ADR 索引](adr/README.md)：102 篇决策记录，含状态、日期与取代关系。
- [设计索引](design/README.md)：目标模型、设计草案与历史设计。

## 验收

- [验收索引](acceptance/README.md)：按记录列出的历史验收页、baseline、证据与状态。
- [证据目录说明](acceptance/evidence/README.md)：截图/日志的命名、引用与预算规则。

## 产品

- [愿景](product/愿景.md)：产品定位、原则与边界。
- [路线图](product/路线图.md)：以 Windows 为首个完整产品平台的实现顺序与阶段判据。

## 代理与流程

- [文档策略](agents/doc-policy.md)：文档类型、front matter、更新、归档与完成定义。
- [领域文档约定](agents/domain.md)：探索代码库时如何消费 GLOSSARY 与 ADR。
- [Issue 约定](agents/issue-tracker.md)：issue 位置与 `gh` 用法。
- [Triage 标签](agents/triage-labels.md)：五个默认标签的含义。

## 维护

- [文档图片](assets/README.md)：README 与用户文档引用的图片及来源。
- 文档操作流程：`.agents/skills/docs/SKILL.md`。
- 文档检查：`cargo run -p xtask --locked -- check-docs`。
- 例外：`docs/check-allowlist.json` 的每条必须带 reason 与到期日。

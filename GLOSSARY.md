# ZenUI

ZenUI 是一个 Rust 原生桌面界面框架；这个上下文覆盖 target SDK、headless runtime 与 Windows 宿主之间的共享语言。crate 分层、依赖方向与稳定性分层见 [ARCHITECTURE.md](ARCHITECTURE.md)。

## Language

**SDK facade**:
`zenui` 是只做 re-export 的公共入口，位于 `crates/zenui`，包含规范路径模块与 `prelude`，不含实现逻辑，也不依赖 `zenui-render`、`zenui-host` 或 `zenui-windows`（[ADR-0028](docs/adr/0028-virtual-workspace-and-facade.md)、[ADR-0032](docs/adr/0032-public-api-tiers.md)）。
_Avoid_: root crate, wrapper crate

**Presentation contract**:
runtime 发布、renderer 与宿主消费的纯数据类型，定义于 `zenui-presentation`，包含节点身份、快照、增量/更新、文本编辑状态、外观、语义与行带，不含几何、闭包或运行时状态；元素携带的 `StyleSet` 是 `zenui-style` 驻留表里的句柄（[ADR-0029](docs/adr/0029-presentation-contract.md)、[ADR-0081](docs/adr/0081-presentation-carries-the-interned-style-set-handle.md)）。
_Avoid_: snapshot structs, render types

**View contract**:
宏与应用交给 runtime 的输入描述，定义于 `zenui-view`，包含挂载计划、属性、事件、`For`/`Show`、读源与挂载错误，不持有 `Signal`/`Memo`/`Field` 句柄（[ADR-0030](docs/adr/0030-view-contract.md)）。
_Avoid_: mount tree, component protocol

**Host contract**:
平台中立的宿主能力 trait 与数据，定义于 `zenui-host`，覆盖剪贴板、文件对话框、托盘、上下文菜单与系统偏好，不含 Win32 类型或 OS 调用（[ADR-0031](docs/adr/0031-host-contract.md)）。
_Avoid_: platform backend, shell API

**Direction**:
窗口/应用级界面方向 `Ltr`/`Rtl`（`zenui::style::Direction`），作为场景环境输入驱动 flex 行顺序、`start`/`end` 逻辑对齐、文本起始对齐、滚动条侧与锚点逻辑侧；组件不自行翻转布局。把逻辑值映射到物理轨道的滑块在选项中接收同一方向，调用方负责让它与环境一致（[方向与 RTL](docs/reference/方向与RTL.md)）。
_Avoid_: writing mode, locale (when meaning direction)

**Grid layout**:
Taffy grid 的封闭布局词汇：`grid` 切换容器的内部算法，`grid-cols-*` / `grid-rows-*` 给出显式模板，`auto-cols-*` / `auto-rows-*` 给出隐式轨道，`col-span-*` / `row-span-*` 表达跨度，`grid-flow-*` 选择自动放置；场景只消费 Taffy 输出的矩形，命中、damage 与 UIA 与 flex/绝对定位使用同一份几何（[布局参考](docs/reference/布局参考.md#网格布局)）。
_Avoid_: CSS grid string, arbitrary track list
**Locale provider**:
组件与行为共享的日期、时间与数字格式化/解析入口 `LocaleProvider`（`zenui::ui::behavior::locale`）：签入的 locale 表、显式日期/时间模式、周起始、月名/星期名、数字分组与数字字形，以及固定 `UtcOffset` 下的瞬时时间换算。标签解析区分精确匹配与语言默认回退，未登记区域是显式错误；它不读取系统 locale 或时区（[区域设置与格式化](docs/reference/区域设置与格式化.md)）。
_Avoid_: OS locale, i18n helper, format string

**Pointer event**:
down、move、up、cancel、enter、leave 六类 typed 输入事件；鼠标、笔与触控共享同一载荷：窗口逻辑坐标、目标局部坐标与矩形、命中路径、`PointerType`、指针 id、changed button、buttons、归一化压力与修饰键。down/move/up/cancel 走 capture/target/bubble，enter/leave 由命中路径变化派生且不冒泡；runtime 在松开时合成 click/dblclick（[ADR-0047](docs/adr/0047-unified-pointer-input.md)）。
_Avoid_: mouse event, touch event (when meaning the unified contract)

**Pointer capture**:
runtime 持有的同一指针路由：处理器在 pointerdown 等事件中经 `ElementRef::capture_pointer()` 排队建立，捕获目标接收同一指针 id 的后续 move/up/cancel；up/cancel、显式释放、窗口失焦/隐藏/关闭时结束。宿主用平台捕获（`SetCapture`）保证窗口外仍收到指针消息，二者是同一语义的运行时与平台两面。
_Avoid_: mouse grab, sticky target

**Hit path**:
宿主从当前已提交场景派生的“最深命中 → 根”瞬时元素路径；每级携带窗口逻辑矩形、实际裁剪与已应用滚动偏移，用于构造 pointer/wheel 载荷。它不是第二棵保留树，只在事件处理期间有效；runtime 不保存它（[ADR-0047](docs/adr/0047-unified-pointer-input.md)）。
_Avoid_: hit tree, retained path

**Cursor**:
由指针下已提交元素的 `cursor-*` class、角色/固有默认、祖先继承与禁用状态解析出的语义光标（`zenui::style::Cursor`）；`Scene::cursor_at`/`cursor_for` 是唯一解析入口，宿主只把结果映射到系统光标。抓取在指针按下时投影为抓取中；捕获期间以捕获目标解析（[光标](docs/reference/光标.md)）。
_Avoid_: mouse pointer, OS cursor (when meaning the semantic value)

**Access key**:
元素上的 `access-key` 数据属性声明的单个 Alt 助记符字符（`zenui::style::vocabulary::AttrKey::AccessKey`）。Alt 按住时，宿主把瞬态放进 `SceneEnv`，渲染器给元素直接文本中第一个匹配字符画下划线；Alt+字符在当前 topmost 焦点作用域内按前序注册顺序解析并走普通 click 激活，不需要焦点。它不是标签文本的 `&`/下划线推导，也不是原生菜单助记符（后者归 OS）（[焦点与作用域](docs/guide/焦点与作用域.md#access-key-与-alt-助记符)）。
_Avoid_: mnemonic string, accelerator (when meaning a native menu shortcut), hotkey

**ElementRef**:
组件 setup 创建、`ref` 属性绑定到 intrinsic 元素的 `Copy` 槽位句柄；它不拥有界面状态，也不暴露 `NodeId`。元素挂载时绑定，属性与文本更新保持身份，卸载或 owner 释放后能力返回显式错误；组件经 focus、blur、scroll_into_view、anchor 与关系属性访问元素（[ADR-0046](docs/adr/0046-element-references-and-component-capabilities.md)、[元素引用与组件能力](docs/guide/元素引用与组件能力.md)）。
_Avoid_: node id, element handle, dom ref

**Tier 1**:
稳定公共面：`zenui`、`zenui-windows`、`zenui-macro`、`zenui-style`，提供 semver、文档、prelude 与规范路径（[ADR-0032](docs/adr/0032-public-api-tiers.md)）。
_Avoid_: public crates, stable crates

**Tier 2**:
进阶契约：`zenui-render`、`zenui-host`、`zenui-presentation`，供自定义渲染器与宿主使用，semver 但演进快于 Tier 1（[ADR-0032](docs/adr/0032-public-api-tiers.md)）。
_Avoid_: extension crates, plugin tier

**Tier 3**:
实现细节：`zenui-core`、`zenui-view`、`zenui-runtime`、`zenui-behavior`、`zenui-ui`，通过 facade 使用，不承诺直接路径或模块稳定（[ARCHITECTURE.md](ARCHITECTURE.md)、[ADR-0055](docs/adr/0055-ui-crate-and-facade.md)）。
_Avoid_: internal crates, hidden crates

**UI 实现层**:
内部 crate `zenui-ui`（组件）与 `zenui-behavior`（行为）；组件是平台无关的挂载单元，行为是显式状态机与类型化命令。二者不依赖 renderer、host 或平台 crate，公共规范路径只有 facade 的 `zenui::ui`，行为经 `zenui::ui::behavior` 暴露（[ADR-0055](docs/adr/0055-ui-crate-and-facade.md)）。
_Avoid_: widget crate, component facade

**Behavior kernel**:
`zenui::ui::behavior::kernel` 的显式状态机运行时：`Behavior` 定义封闭的状态/事件/命令，`BehaviorHost` 按实例持有状态并路由事件，注入 `Clock` 结算一次性计时器，过渡返回 `Transition`（下一状态、应用命令、计时器命令）。行为是纯过渡，不依赖 renderer、host 或平台（[ADR-0053](docs/adr/0053-behavior-kernel.md)、[行为内核](docs/internals/行为内核.md)）。
_Avoid_: behavior runtime, state hooks

**Behavior key**:
`BehaviorHost::start` 返回的类型化实例句柄：绑定行为类型、槽位、代际与 host 身份。停止、槽位复用、跨 host 与 owner cleanup 之后的 key 都是 stale，事件被忽略（[行为内核](docs/internals/行为内核.md)）。
_Avoid_: widget id, handler handle

**Behavior timer**:
行为过渡返回的一次性计时器命令（`TimerCommand::Set`/`Cancel`）：host 以“实例 + `TimerId`”为键，在注入时钟到期时派发类型化事件；重复 Set 替换，停止或卸载后取消。`due_timers` 冻结带实例代际、标识与插入版本的 `TimerTicket`，`fire_timer` 重验后派发；新增、替换、取消或到期移除都通过 `timers_changed` 通知适配器推进调度修订号（[行为内核](docs/internals/行为内核.md)）。
_Avoid_: sleep, polling timer

**Injected runtime clock**:
每个 `Runtime` 在构造时选择的唯一时钟来源：生产为单调 `Instant`，headless 为可推进的 `FakeClock`；挂载后不替换。`RuntimeClock` 是只读句柄，turn 内返回最外层 turn 的固定采样，turn 外返回来源当前值；所有处理器入口在最外层采样一次，行为 `now()`、计时器截止与事件载荷共用它。组件适配器不再自建 `HostClock::new()`（[ADR-0063](docs/adr/0063-runtime-deadline-scheduling.md)、[响应式与呈现](docs/internals/响应式与呈现.md#turn-与入口)）。
_Avoid_: system clock, component clock

**Deadline source**:
登记到 runtime 的唤醒来源协议：`next_timeout` 只查询下一剩余时间，`prepare` 只冻结本轮到期身份，`execute_next` 在可写 Event turn 中逐项重验并执行。组件来源、长按与应用延迟任务是不同来源；runtime 聚合成一个 OS 截止定时器，失败或 panic 只把该登记标为 `Faulted`（[ADR-0063](docs/adr/0063-runtime-deadline-scheduling.md)、[行为内核](docs/internals/行为内核.md#时钟与计时器)）。
_Avoid_: timer registry, global timer queue

**Pressable**:
`zenui::ui::behavior::pressable` 的可按下行为：指针按下/抬起/取消维护按压瞬态，Enter/Space 与运行时已路由的 click/tap 产生一条 `Command::Activate`，按下可发出焦点与指针捕获命令，禁用/inert 门结束瞬态，可切换时维护 `aria_pressed`。激活归属（行为拥有或运行时路由）决定谁产生激活，指针抬起从不自行激活（[可按下行为](docs/internals/可按下行为.md)）。
_Avoid_: button hook, click handler

**Field behavior**:
`zenui::ui::behavior::field` 的字段语义状态机：control、label、description 与 error 目标分开构造并拒绝重复角色；required、invalid、disabled、read-only 与空/已填写值状态派生无效与错误可见性，错误从不可见变为可见时输出一条 `FieldCommand::Announce`。label/description 投影为 `labelled-by`/`described-by`，错误经 `alert`/`status` 实时区域播报；目标未绑定时不发布关系、不回退（[字段与表单语义](docs/internals/字段与表单.md)）。
_Avoid_: input wrapper, aria helper

**Form model**:
`zenui::ui::behavior::field::FormModel` 的表单合成模型：按稳定字段键保存必填/无效/值/禁用/Enter 策略摘要，提交返回 `Submitted` 或按登记顺序的 `Rejected`，重置与取消返回字段键，禁用字段不阻止提交。模型没有全局注册表或隐藏的表单状态（[字段与表单语义](docs/internals/字段与表单.md#表单合成)）。
_Avoid_: form singleton, validation store

**Selection model**:
`zenui::ui::behavior::selection` 的 headless 选择状态机：以稳定项键保存 selected、active 与 anchor，支持单选/多选、范围扩展、全选、禁用跳过与 controlled/uncontrolled 值。项重排或过滤只重定位 active/anchor，不按下标改写选择；缺失键作为 stale 可查询（[选择与 listbox 模型](docs/internals/选择模型.md)）。
_Avoid_: index selection, widget selection

**Roving behavior**:
`zenui::ui::behavior::roving` 的 headless roving focus 状态机：成员以目标、显示文本与禁用标记的有序列表表示，组内只有一个 tab stop，方向键与 Home/End 移动并跳过禁用成员，`Remembered`/`Preferred` 决定记忆策略，移动产生 `Command::Focus(target)`。它只拥有导航状态，不渲染，也不复制模态作用域与 inert 判定（[roving focus 与 typeahead 行为](docs/internals/roving与typeahead.md)）。
_Avoid_: focus group state, tab index manager

**Typeahead**:
行为内的字符累积与匹配：已提交文本按注入时钟累积，达到重置间隔后重新开始；大小写不敏感地匹配启用成员的前缀，重复字符在匹配成员之间循环。IME preedit 不进入累积，组合提交后的文本才作为一段查询（[roving focus 与 typeahead 行为](docs/internals/roving与typeahead.md)）。
_Avoid_: autocomplete input, search field

**Popup stack**:
组件挂载拥有的 overlay 行为栈（`zenui::ui::behavior::popup`）：每个 popup 以稳定 `PopupId` 注册，打开顺序即层叠顺序，父项关闭先关闭仍在打开的子项；dismiss 原因互斥且按优先级收敛，受控模式只产生打开/关闭提案。放置、模态焦点作用域与进出场动画分别属于 B03、B07 与 B09，模型不复制它们（[弹层行为](docs/internals/弹层行为.md)）。
_Avoid_: global overlay manager, popup singleton

**Popover controller**:
`zenui::ui::PopoverController`：一次 popover 挂载与 C05 弹层栈之间的共享适配句柄。它把触发器、悬停、Escape、外点 dismiss 层与宿主送入的锚点可见性/焦点事件翻译成弹层事件，把 `Open`/`Close`/`Focus` 命令落到打开信号与元素引用；受控来源的用户意图只产生提案。它不实现第二套 overlay 栈、焦点作用域或放置几何（[浮层组件](docs/reference/浮层组件.md)）。
_Avoid_: popover singleton, overlay manager

**Toast lane**:
`ToastHost` 中一条可见 toast 固定占用的渲染槽位。存活的 toast 在生命周期内不移动 lane，关闭后的空 lane 由下一条晋升 toast 接管；这样实时区域节点身份保持稳定，堆叠位置变化不会重复播报同一段文本。lane 数由可见上限决定（[浮层组件](docs/reference/浮层组件.md)）。
_Avoid_: toast index, live region slot

**Drag session**:
`zenui::ui::behavior::drag` 的共享指针会话：按下捕获并进入待定，位移达到阈值后拖拽，抬起提交；`pointercancel`、捕获丢失、失焦、隐藏、关闭、禁用与显式取消都收束到取消并释放捕获。会话只消费已提交指针位置、轨道与滚动几何，不读取宿主或 renderer（[拖拽与滑块模型](docs/internals/拖拽模型.md)）。
_Avoid_: pointer grab (when meaning the session), resize state

**Slider value mapping**:
`SliderBehavior` 把轨道几何与指针位置映射成单值或一对不可交叉的端点：按显式步长量化并夹到 `[min, max]`，按下时的范围 thumb 取最近者，键盘只调整活动 thumb。只读与禁用不建立新会话，进行中的拖拽被取消且不回滚值。受控同步与辅助技术写入经 `SetValues` 进入同一值状态（[拖拽与滑块模型](docs/internals/拖拽模型.md)）。

**Slider component**:
`zenui::ui::{Slider, SliderControl, SliderTrack, SliderIndicator, SliderThumb, SliderValue}` 与皮肤封装 `zenui::shadcn::Slider`：统一单值、双端范围与任意多 thumb 的滑块原语家族。通过显式 `SliderContext` 承载 `SliderValues`（静态或受控 `f64`/`(f64, f64)`/`Vec<f64>`）、最小 thumb 间距、`HitLevel::scene_to_local` 逆变换拖拽与邻居有界 `role="slider"` / UIA `RangeValue` 语义；轨道控制区是 `tab-index="-1"` 的焦点代理，辅助功能树只暴露分组与各 thumb（[滑块组件](docs/reference/滑块组件.md)）。
_Avoid_: range normalization, thumb index, RangeSlider
**Disclosure behavior**:
`zenui::ui::behavior::disclosure` 的 headless 展开/折叠状态机：成员带目标与禁用标记，单开策略至多展开一项、多开各项独立；用户意图在禁用时被拒绝，受控模式的交互只记录待同步请求并产生 Open/Close 意图，父级经 `SetExpanded` 权威提交。单开的命令顺序是先关闭其他已展开项、再打开目标（[展开折叠行为](docs/internals/展开折叠行为.md)）。
_Avoid_: accordion hook, collapse handler

**Tabs behavior**:
`zenui::ui::behavior::tabs` 的 tablist 状态机：导航委托 roving（唯一 tab stop、方向/Home/End、RTL、循环、禁用跳过、typeahead），选择委托单选模型；自动激活在焦点移动后选择，手动激活只在 Enter/Space 或指针激活时选择。移动产生 `Focus`，选择边沿产生 `Select`，受控选择只提案（[选项卡行为](docs/internals/选项卡行为.md)）。
_Avoid_: tab index manager, tab widget state

**Menu navigation behavior**:
`zenui::ui::behavior::menu` 的窗口内菜单状态机：每个打开层级组合一个垂直 roving 组，自身拥有根开合、子菜单路径、RTL 左右开合、typeahead、复选/单选组、Escape 逐层关闭与焦点还原。激活产生 `Activate`；根关闭按最深子菜单到根的顺序产生 `Close`；受控模式只拥有根打开值与勾选值。指针用完整路径的 `Hover`/`ActivatePath` 进入任意已打开层级；`initially_open` 在 `initial()` 建立根层而不产生命令（[菜单导航行为](docs/internals/菜单导航行为.md)）。
_Avoid_: dropdown hook, context menu model

**Tooltip behavior**:
`zenui::ui::behavior::tooltip` 的悬停提示与 hover card 状态机：锚点悬停/焦点按打开延迟安排一次性计时器，指针离开或失焦使用关闭宽限；交互内容上的指针/焦点进入取消待关闭。打开/关闭阶段与 dismiss 原因由内嵌的 `PopupStack` 拥有，指针离开以 `PointerLeave` 经 `RequestDismiss` 提交；行为从不发出 `Focus`，也没有焦点陷阱。放置与场景箭头几何由 `ResolvedPlacement`/`overlay_arrow` 提供，面板内请求边 chevron 由组件绘制，UIA 由适配器的 `role="tooltip"`/`described-by` 投影（[悬停提示行为](docs/internals/悬停提示行为.md)）。
_Avoid_: hover handler, popover state

**Tooltip component**:
`zenui::ui::{Tooltip, TooltipController, TooltipOptions}` 的挂载组件：组件渲染按钮式触发器与始终挂载的锚定 `overlay` 根，控制器把 tooltip 行为的计时器登记为 runtime 截止来源，并把已提交阶段投影成唯一 `open`。悬停/焦点延迟、关闭宽限、Escape 与禁用由行为拥有；面板默认绘制请求边 chevron，声明箭头时挂载固定 `clamp`；内容发布 `role="tooltip"`，触发器以 `described-by` 提供打开时的 HelpText（[浮层组件](docs/reference/浮层组件.md)）。
_Avoid_: CSS tooltip, native tooltip

**HoverCard component**:
`zenui::ui::HoverCard` 的交互式悬停卡片：与 Tooltip 同一行为与结构，要求 `TooltipOptions::hover_card`（内容可交互、跨间隙关闭宽限 150 毫秒）。内容上的指针进入取消待关闭；没有焦点陷阱，也不夺取焦点（[悬停提示行为](docs/internals/悬停提示行为.md)）。
_Avoid_: info popover, hover popup

**Dropdown menu component**:
`zenui::ui::{Menu, DropdownMenu}` 的窗口内菜单组件：`Menu` 是嵌入外层 overlay 的面板，`DropdownMenu` 组合按钮式 trigger、锚定根 overlay 与面板。项的稳定键是 `on_select`、受控勾选值与 `MenuHandle` 查询的身份；根 overlay 的 Escape/外点/焦点离开/锚点与窗口原因由 `PopupStack` 决定，子菜单开合与 Escape 顺序属于菜单行为（[菜单与下拉菜单](docs/reference/菜单与下拉菜单.md)）。
_Avoid_: native menu, OS dropdown

**Listbox component**:
`zenui::ui::Listbox` 的内联列表：选项以稳定键保存，C04 选择模型拥有 selected/active/anchor，C03 roving/typeahead 拥有组内唯一 tab stop 与字符查找；列表元素是唯一的 UIA List/Selection 容器，分组标签与分隔线同层渲染。长列表在自身滚动容器内显露 active 行，这一层不是窗口化虚拟列表（[选择与列表组件](docs/reference/选择与列表组件.md)）。
_Avoid_: virtual list, dropdown

**Select component**:
`zenui::ui::Select` 的按钮式 trigger 与锚定 listbox 弹层：选择复用 Listbox，打开/关闭、dismiss 原因与焦点恢复由 C05 弹层栈拥有；trigger 发布 combobox、Expanded、Controls 与 Value，单选激活默认关闭，多选保持打开并显示摘要（[选择与列表组件](docs/reference/选择与列表组件.md)）。
_Avoid_: native select, combo box widget

**Combobox component**:
`zenui::ui::Combobox` 的可编辑输入与锚定 listbox 弹层：输入文本与已提交选择是两份状态，键入只形成过滤查询，Enter/指针/辅助技术选择才提交；过滤视图、C03 roving、C04 选择与 C05 弹层栈各自拥有自己的状态，动态 active descendant 指向可见 active 行。外部过滤结果按查询文本丢弃迟到结果，选项全集在挂载时固定（[组合框与自动完成](docs/reference/组合框与自动完成.md)）。
_Avoid_: native combo box, autocomplete (when meaning a committed selection), editable select

**Autocomplete component**:
`zenui::ui::Autocomplete` 的自由文本输入与建议列表：文本始终是唯一值，建议只是候选；Enter 采纳 active 建议并替换文本，Escape/Tab/外点只关闭列表，不存在已提交选择或选项选中语义（[组合框与自动完成](docs/reference/组合框与自动完成.md)）。
_Avoid_: combobox (when meaning free text), search suggestions widget

**Macro root**:
`view!` 与 `component` 展开时生成的路径前缀；默认是 `::zenui` facade，内部 crate 用 `root = <path>;` 或 `#[component(root = <path>)]` 指向 `::zenui_runtime`，不需要 `extern crate … as zenui` 别名（[facade 规范路径](docs/internals/facade-规范路径.md#宏契约)）。
_Avoid_: facade alias, extern crate hack

**Canonical path**:
每个公共类型唯一的文档与导入路径；`zenui` 根、`zenui::model`、`zenui::style`、`zenui::view`、`zenui::presentation`、`zenui::ui` 与 `zenui::prelude` 是全部入口（[facade 规范路径](docs/internals/facade-规范路径.md)、[ADR-0055](docs/adr/0055-ui-crate-and-facade.md)）。
_Avoid_: public path, re-export path

**Prelude**:
`zenui::prelude` 汇总高频稳定类型与宏的便利入口，不定义规范路径，也不承诺完整导出（[ADR-0032](docs/adr/0032-public-api-tiers.md)）。
_Avoid_: glob import, root exports

**Activation**:
一个窗口实例的身份；关闭后旧 activation 的交付被丢弃，重开产生新 activation。目录键上的打开代际由 `ActivationId` 的 runtime 全局令牌承载。
_Avoid_: window instance, window generation

**ActivationId**:
runtime 全局唯一的窗口激活令牌 `{ slot, generation }`；slot 单调分配、不复用，generation 是目录键上的打开代际。provider 把 `(runtime, ActivationId)` 注入动作请求，UI 线程据此丢弃旧 activation 或其它 runtime 的竞态动作；`WindowCtx::activation_id()` 与 `NodeId::runtime_id()` 暴露同一身份。
_Avoid_: window handle, catalog key

**Application owner**:
归属应用而不是某个窗口的 owner 0；`Runtime::setup` 创建的 Signal、Memo 与 Store 在窗口关闭后仍保留，`Runtime::app_owner()` 返回它的公开 `Owner` 身份。owner 0 随 Runtime 存活，窗口关闭不释放它；`Runtime::quit` 结束会话时释放它并恰好运行一次登记在它上面的 cleanup。
_Avoid_: global state, app singleton

**Application session**:
一个 Runtime 拥有的应用级生命周期与最后窗口策略。默认 `QuitOnLastClose` 在最后一个窗口关闭后结束宿主消息循环；`StayResident` 显式允许零窗口会话继续，原生宿主要求同时声明托盘。`Runtime::session()` 返回的 Copy `SessionCtx` 在命令处理器中排队 `request_show` 与 `request_quit`；显式退出关闭全部 activation、释放待决关闭确认并让之后的 show 返回 `State`。直接调用 `Runtime::quit` 时同一 turn 尚未结算的窗口请求被丢弃；排队的 `request_quit` 在窗口请求之后结算。
_Avoid_: process lifetime, app loop

**Window catalog**:
启动时声明的静态窗口集合；每个窗口有稳定键、原生标题、初始逻辑尺寸、primary 标记、ClosePolicy、WindowRole 与可重复执行的 factory。声明本身不挂载界面，并拒绝重复键、缺失或多个 primary 以及无效的关闭确认绑定。
_Avoid_: window list, registry

**Primary window**:
目录中恰好一个的默认窗口；Host 首次显示以它为入口。
_Avoid_: main window (when meaning the catalog flag)

**Hidden window**:
保持 activation、树、焦点与本地编辑状态，但不接收输入、不呈现的窗口；show 恢复同一 activation。
_Avoid_: closed window, minimized window (when meaning runtime visibility)

**Window request**:
UI 处理器通过 `WindowCtx` 排队的 show/hide/close 生命周期动作；在事件或交付结算后由 `Runtime::apply_window_requests` 执行，来源 activation 关闭后失效。
_Avoid_: window command, deferred window event

**Close policy**:
目录窗口收到关闭请求时的处理方式：`Immediate` 直接释放 activation，`Confirm` 先创建一个 close epoch 并等待 Allow/Deny。
_Avoid_: close mode, quit policy

**Close epoch**:
一个父窗口 activation 的一次待决关闭请求；绑定父窗口、声明的确认窗口和挂起前的焦点，只有第一个有效 Allow/Deny 生效。待决期间父窗口输入挂起，其窗口所有权任务交付延迟到 epoch 解除。Deny 恢复焦点的收尾 flush 失败是父窗口归属的诊断，不结束父窗口或宿主消息循环。
_Avoid_: close transaction, close session

**Window role**:
目录窗口在关闭协议中的角色：`Normal`，或绑定一个 `Confirm` 父窗口的 `CloseConfirmation { parent }`。每个父窗口至多声明一个确认窗口，确认窗口自身必须是 `Immediate`。
_Avoid_: dialog role, modal role

**Close confirmation window**:
目录中以 `CloseConfirmation { parent }` 声明并绑定到 `Confirm` 父窗口的目录窗口；其 X、Escape 或关闭请求在 epoch 待决时表示 Deny。
_Avoid_: dialog, modal (when meaning the catalog role)

**File dialog**:
一个由应用从 `WindowCtx::request_file_dialog` 请求、由宿主后端呈现的原生打开、保存或选择文件夹对话框；按 kind 携带标题、类型过滤器、建议文件名、默认扩展名与单选/多选选项，返回 `Picked`、`Cancelled` 或 `Failed`。保存与文件夹都是单路径契约；文件夹忽略过滤器、建议文件名与默认扩展名。它不是窗口目录条目，也不等于关闭确认窗口。
_Avoid_: file dialog window, file picker window, file drop, import dialog

**File drop**:
通过 OLE `IDropTarget` 从资源管理器或其它 OLE 拖放源送到一个可见窗口的一组有序路径。只有可见且在 factory 注册了 `on_drop` 的窗口拥有 target；源必须提供 `CF_HDROP` 并允许 COPY，窗口被禁用（例如模态对话框的 owner 或等待关闭确认）时返回 NONE。宿主在 UI 线程 drain 后以 `DropEvent` 运行一次处理器；它不是文件对话框，也不创建任务或 pending 状态，处理器自行选择 window/app task scope。路径保留顺序、重复、Unicode、非 BMP 与长路径；文件夹也是路径，非文件数据在处理器前拒绝。
_Avoid_: file picker, host task, drag event (when meaning the SDK event), drop task

**Host task**:
由后端服务而不是 worker 线程完成的任务；任务记录没有结果通道，只能经 `Runtime` 的宿主完成入口以恰好一次的方式完成，并在 `Delivery` turn 交付。文件对话框是当前的宿主任务；它与 worker 共享 Task 句柄和 continuation，但不被 `settle_tasks` 等待。
_Avoid_: host worker, UI task, dialog task, file drop

**Scheduled task**:
`TaskScope::spawn_after(after, job)` 登记的应用或窗口延迟任务。登记后处于 `TaskStatus::Scheduled`，不创建 worker、不占 sleep 线程；到期后由 `Runtime::dispatch_tick` 重验所有权与取消状态，启动一次 job 并进入 `Running`，结果继续经 `Completed` 与 Delivery 交付。取消幂等：等待中移除截止并释放 job，运行中置位协作取消令牌并阻止结果交付（[窗口与任务](docs/guide/窗口与任务.md)）。
_Avoid_: sleep task, timer thread

**Host**:
拥有原生窗口、事件循环、DPI 与 surface，并驱动 target runtime 的平台层。
_Avoid_: platform backend, shell

**turn**:
一次派发从处理器运行、模型/UI 写入、flush、快照发布到宿主动作结算的同步边界。一次 turn 可以有多份提交，只发布一次；嵌套派发进入 FIFO，预算超限停止后续执行但保留已提交写入。当前契约见 [响应式与呈现](docs/internals/响应式与呈现.md#turn-与入口)。
_Avoid_: frame, event loop iteration

**Intent**:
指针与键盘输入表达的、尚未绑定具体处理器的动作：来源、目标、`IntentPayload`（Click、ContextMenu、Activate、Press、KeyDown）与修饰键。runtime 在已提交树上按 closest-wins 解析目标并生成 `TurnReport`；它不是 UIA 的 `UiAction`。菜单/托盘命令走 `CommandEvent` 与命令处理器，UIA 写动作走 `UiAction` 与直接原语，文件拖放走窗口级 `DropEvent`，IME 走 `compose_*`；这些入口共享 `TurnReport` 错误通道，但不是 `Intent` 载荷。
_Avoid_: input event (when meaning the semantic action), UIA command

**UiAction**:
UIA provider 排入窗口动作队列的 Node 载荷：Invoke、Toggle、ReplaceValue、SetSelection、SetFocus。UI 线程按 FIFO 重验窗口、NodeId、启用、可见、挂起与组合状态后调用对应 runtime 命令；Scroll 不是 UiAction。
_Avoid_: UIA command (when meaning the Node payload), native click

**TurnReport**:
一次 turn 的公开报告：`TurnOutcome`、`errors`、`RevealFlags` 与 `changed`。`changed` 只在已提交呈现有效变化时为真；`errors` 是该 turn 的唯一错误通道，元素处理器、窗口命令、拖放、焦点/组合、factory、flush 与预算失败都进入这里。宿主据 outcome 决定原生默认，据 reveal 置位显露。完整变体与优先级见 [ADR-0035](docs/adr/0035-event-routing-turn-and-handler-outcomes.md) 与 `TurnReport` rustdoc。
_Avoid_: event result, frame report

**RuntimeDiagnostic**:
`Runtime::take_diagnostics`、`Runtime::take_diagnostics_with_windows` 与 `RefreshReport::diagnostics` 共享的开发诊断队列；每条只交付一次，带窗口归属的入口保留产生诊断时的目录键。变体包括 `NonWindowedFor`、`StaleSource`、`CleanupPanicked`、`WindowRequestFailed`、`CloseConfirmationNotShown` 与 `MemoValueBinding`。枚举标 `#[non_exhaustive]`，下游匹配必须保留通配分支；实现 `Display` 输出自包含的英文开发者消息，没有固定修复写法的变体不附加建议。`MemoValueBinding` 的修复建议由 `suggestion()` 作为结构化数据提供，`Display` 在消息末尾附加同一文本。排队窗口请求、会话 `Show`、hide、关闭协议与应用级 `Quit` 的 factory/首帧刷新、hide 或关闭协议契约失败在请求结算后记录为 `WindowRequestFailed`；关闭协议失败按故障位置归属：Allow 回复、Deny 回复与 Escape/直接关闭释放的确认窗口或父窗口中，哪扇窗口的 cleanup 失败就记到哪扇窗口，同一次失败只记录一次；Deny 的焦点恢复失败归到父窗口，确认窗口 cleanup 同时失败时确认错误保持返回优先级、焦点失败仍记录一次；失败发生在关闭之前时窗口保持失败前状态，关闭/quit 的 cleanup 失败则在窗口已经关闭（quit 时还会话已结束）之后报告。`Pending` 关闭没有显示声明的确认窗口时记录 `CloseConfirmationNotShown`（父窗口 activation 与目录键），父窗口按 Deny 失败关闭。宿主据此继续消息循环，不把它们升级为致命宿主错误；目标级拒绝（`Stale`、`WrongRuntime`、`State`）仍走入口错误。
_Avoid_: warning, log line

**ReactiveError**:
`TurnError::Reactive` 的载荷：turn 内响应式或结构结算的 typed 失败，保留原始错误而不是压成字符串——`Context { operation, phase }`（只读阶段写入/创建）、`Write(WriteError)`、`Store(StoreError)`、`WrongStore` 与 `DuplicateKey`。绑定读取失败不走这里，而是 `TurnError::FieldFault(ReadFault)`。
_Avoid_: action error, command error

**HandlerOutcome**:
事件槽的返回值：`Ok` 或 `Err(HandlerError)`。`Err` 与 panic 停止本事件剩余处理器、传播阶段与默认动作，但已提交写入保留并继续 flush；两者作为 `TurnError::HandlerFailed`/`TurnError::HandlerPanicked` 进入 `TurnReport.errors`。处理器尾值 `()` 与 `Result<(), E>`（含 `StoreError`/`WriteError`）经适配器归一为它。每个事件槽接受零参数或一参数闭包：零参数形式由 `view!` 按槽位的 payload 类型包装成 `&mut Payload` 处理器，不接收 payload，也不能 `consume`/`prevent_default`；需要控制 flow 时写一参数。零参数事件处理器不是数据位置的隐式 memo。
_Avoid_: handler result, callback status

**EventFlow**:
typed 事件载荷（`ClickEvent`、`InputEvent`、`ChangeEvent`、`KeyEvent` 等）的传播决定：`consume` 停止后续捕获/冒泡阶段与全部默认动作，`prevent_default` 只跳过默认动作。它与 `HandlerOutcome::Err` 共享 fail-closed 语义，但属于事件载荷而不进入错误列表。
_Avoid_: propagation flag, event result

**TurnBudget**:
一个 turn 的处理器、窗口/会话请求与结构/焦点结算轮数上限；默认 1024/64/8。超限不再运行用户处理器或接受请求，已执行写入保留，`TurnReport.errors` 记录 `BudgetExceeded`；请求队列同时以该上限约束长度。
_Avoid_: rate limit, timeout

**TurnOutcome**:
turn 的 `consumed` 与 `prevent_default` 两个布尔结果；处理器、窗口根 keydown 与宿主默认动作共同决定。它不表示模型事务是否提交成功，后者由错误与模型结果表达。
_Avoid_: handler result, default action flag

**DeliveryReport**:
一次 `Runtime::drive_tasks` 批次的报告：`delivered`、`discarded` 与 `errors`。批次是一个 Delivery turn：首个失败停止后续 step，已提交写入在批次末 flush 一次；失败不设持久闩锁，未运行的 step 留给下一次批次。各错误通道见 `Runtime::drive_tasks` 与 `DeliveryReport` rustdoc。
_Avoid_: task report, wake result

**effective change**:
会改变已发布呈现的提交：属性、文本、直接子序、焦点、外观或行带等。相等写入、空 click、只推进内部代数或计数的操作不是 effective change；它们不推进树 revision、不构建快照。
_Avoid_: dirty state, write

**closest-wins**:
派发沿“最深命中节点 → 祖先 → 窗口根”的顺序选择第一个拥有该事件处理器的元素；只有它运行，行内按钮自己的处理器因此优先于行处理器。原生交互控件没有处理器时阻断祖先穿透；未消费只影响默认动作，不会把同一事件交给下一个祖先处理器。capture/bubble 变体显式增加祖先或根观察；窗口根 keydown 是最后兜底。
_Avoid_: bubble order, event propagation

**PresentationKey**:
跨快照稳定的呈现身份，是 `NodeRef` 的 8 B 公开编码；元素与文本节点都携带。renderer 用它索引节点与应用 `PresentationDelta`，槽位复用时 generation 改变，旧 key 不会命中新节点。
_Avoid_: snapshot id, render id

**Read**:
intrinsic 数据位与组件 prop 接受的值源：`Signal`、`Memo`、`Field`、`Once` 或静态值。文本子节点、intrinsic 的 `value`/`disabled`/`checked`、除 `role` 外的语义属性、`style:*` 与 `Show when` 的闭包在挂载时降为隐式 memo；其他位置不接受闭包。数据位置与编译错误见 [ADR-0037](docs/adr/0037-data-positions-read-sources-and-once.md)。
_Avoid_: binding value, observable

**ForSource**:
`For` 的唯一数据入口，携带行 Store 与 `Read<RowSet>`；`Rows` 自带 store，裸 `Read<RowSet>` 必须配 `store`。它决定行身份顺序；`key` 提供业务键。契约见 [ADR-0039](docs/adr/0039-generic-row-identity-and-for-data-entry.md)。
_Avoid_: list data, row provider

**RowView**:
`For` 行 factory 的参数。`id()` 是行身份，`key()` 是业务键，`get()` 是本次挂载的快照，`field::<T>(FieldId)` 按本行身份建立响应式字段句柄；行重新进入挂载窗口时得到新的 `RowView` 与本地状态。
_Avoid_: row handle, row item

**Field**:
typed 字段句柄，身份是 `StoreId + RowId + FieldId`，由 `RowView::field` 或 `RowStoreField::field` 构造。读取返回 `Result<T, FieldError>`；删除后同一业务 key 重建会分配新 `RowId`，旧句柄返回 `MissingRow`，不命中新行；句柄以弱引用读取，不延长 Store 存活。写尝试与文本编辑结算的完整规则见 [ADR-0019](docs/adr/0019-text-edit-origin-and-revision.md) 与 [ADR-0104](docs/adr/0104-generic-reactive-row-store-and-extract-todo-domain.md)。
_Avoid_: row property, field cell

**Owner**:
owner 的公开身份（runtime + arena slot，Copy），由 `Runtime::app_owner()`、`Runtime::mount_cx()` 与 `MountCx::owner()` 取得。`signal_in`/`memo_in` 用它在事件、交付或 memo 计算里显式创建资源；跨 runtime 返回 `CreationError::WrongRuntime`，已释放 owner 返回 `CreationError::StaleOwner`。slot 在 Runtime 生命周期内单调分配、不复用；存活校验是该 slot 在 owner 表中存在且未 disposed。cleanup 边界见 [ADR-0027](docs/adr/0027-reactive-slot-recycling-and-cleanup.md)。
_Avoid_: owner id, raw slot, OwnerRef

**MountCx**:
挂载期取得的上下文，携带当前 `Owner`，提供 `signal`/`memo`/`on_cleanup`。获取本身只在组件 setup、窗口 factory 与结构 factory（`Phase::Setup`/`Binding`）期间允许；有 owner 但阶段禁止的 memo 计算与任务交付返回 `CreationError::ForbiddenPhase`，没有当前 owner 的事件处理器返回 `CreationError::NoOwner`，cleanup 中返回 `CreationError::Cleanup`。取得的 `MountCx`/`Owner` 是显式能力，可以存进处理器之后创建资源；在每次重算的 memo 里经捕获的 `MountCx` 创建资源会按重算次数累积，直到 owner 释放。
_Avoid_: mount context, scope

**CreationError**:
Signal/Memo 创建被拒绝的 typed 原因：`NoRuntime`（仅显式入口；当前线程没有安装 runtime 时，隐式 `signal()`/`memo()` 仍是调用契约 panic）、`NoOwner`（隐式创建没有当前 owner：事件处理器、`menu_state` 回调与 flush 期间的 memo 计算）、`ForbiddenPhase`（有 owner 但阶段禁止隐式创建：挂载作用域内的 memo 计算、任务交付）、`Cleanup`、`WrongRuntime` 与 `StaleOwner`。隐式 `signal()`/`memo()` 的拒绝进入 turn/flush 错误通道并返回惰性哨兵句柄：`get`/`with` 按同 owner 契约 panic（disposed owner），`set` 记入 Context fault，作为绑定来源求值报告 `ReadFault::Disposed`；`signal_in`/`memo_in` 直接返回 `Result`。
_Avoid_: creation panic, context error (for creation)

**Cleanup**:
`on_cleanup` 在挂载期登记的 owner 收尾回调。同层按登记逆序执行，子 owner 先于父；全部 cleanup 在资源释放前运行，因此可以读取本 owner 仍存活的 Signal/Memo。cleanup 期间拒绝创建 Signal/Memo 与写入；单条 panic 收敛为 `RuntimeDiagnostic::CleanupPanicked`，后续回调继续。应用 owner 的 cleanup 在窗口关闭时不运行、在 `quit` 时运行；失败的 `setup`/根挂载会运行本次尝试登记过的 cleanup。完整顺序见 [ADR-0027](docs/adr/0027-reactive-slot-recycling-and-cleanup.md) 与 [响应式与呈现](docs/internals/响应式与呈现.md#生命周期与错误)。
_Avoid_: destructor, drop hook

**Source generation**:
Signal/Memo 槽位的 32-bit 代际。槽位随 owner 释放进入 free list，复用时递增；句柄、SourceRef、绑定来源与 oracle 缓存都按代际校验。旧代际读取被拒绝（可失败读取为 `ReadFault::Disposed`），并由 `RuntimeDiagnostic::StaleSource` 上报。内部 4 B `CompactDep` 仍以槽位索引为键，释放时的双向解绑保证索引不会命中新代际。
_Avoid_: handle id, source id

**BindingPart**:
绑定在节点上的稳定部位标识（文本、属性、样式、Show when、For each、值等）。绑定补丁按 `(tree, node, part)` 去重，同一 turn 的重复求值不会产生重复补丁。
_Avoid_: binding key, attribute id

**BindingTable**:
每棵树的类型化绑定槽表，按值类型分 arena；元素只保存 `BindingListId`，槽记录 source、current、fault、generation 与上次成功结算的源代数。槽位复用换 generation，旧 `BindingRef` 失效。
_Avoid_: binding map, slot table

**StoreId**:
Store 实例的稳定身份。`RowSetData` 记录来源 `StoreId`；`For` 拒绝来自其他 Store 的行集，跨 Store 的身份不会被当作同一行。
_Avoid_: store index, model id

**ReadFault**:
typed 读取失败：Disposed、FieldMissing、ComputedPanicked 或 GraphCycle。绑定保留最后已提交值并把 fault 记在槽位上，`RefreshReport::faults()` 报告本轮遇到的失败；故障槽下一轮继续重试。turn 结算期间观察到的 fault 同时以 `TurnError::FieldFault(ReadFault)` 进入该 turn 的报告；公开 `refresh` 的 `faults()` 通道保留。fault 在一个 flush 内按值去重：`ReadFault` 不携带树/窗口身份，两个窗口读到相同 fault 只报告一份。
_Avoid_: read error, missing value

**RefreshReport**:
公开 `Runtime::refresh()` 的刷新报告：`changed`/`changed_windows`、`faults`、`errors` 与开发诊断。`errors` 收集本次刷新**每一棵**失败的树，不只第一棵；`refresh` 的 `Err` 只表示刷新前置条件不成立（没有已提交界面）。turn 内的多树失败仍由该 turn 的 `TurnReport` 承担。
_Avoid_: flush result, frame report

**CloseOutcome**:
关闭处理器对一次 `CloseRequest` 的结算：Allow 释放父窗口与确认窗口，Deny 释放确认窗口并恢复父窗口，Pending 保持 epoch 待决并要求同一 closing turn 内显示确认窗口。Deny 的焦点恢复若在收尾 flush 中失败，父窗口保持打开与可交互，失败以父窗口归属记录为 `WindowRequestFailed`，宿主继续消息循环。它不同于窗口方法返回的 typed `CloseError`；`CloseError::HandlerPanicked` 携带这次关闭 turn 的 `TurnReport`（panic 与收尾错误）。
_Avoid_: close result, confirm result

**PresentationSnapshot**（presentation snapshot）:
从已提交界面状态生成的不可变、结构共享的派生描述，含稳定 node ID、tag、渲染所需属性、文本与本地编辑状态；不含几何或闭包，样式带 `StyleSet` 句柄（[ADR-0081](docs/adr/0081-presentation-carries-the-interned-style-set-handle.md)）与步骤 1 退役前的类型化 `StyleList`，也不是第二棵保留树。对外唯一发布的单位是 `PresentationSnapshot`，它包裹内部的 `Arc<SnapshotRoot>`：同一树 revision 的读取共享同一个根，`Clone` 只增加引用计数，旧根在最后一个引用释放后回收；相等性先比较 revision 与指针身份，再退化到内容比较。元素与文本节点都携带跨快照稳定的 `PresentationKey`。
_Avoid_: render tree, view tree, frame

**Interaction paths**:
宿主逐帧维护的 hover/press/focus“最深节点 → 根”路径集合，按 `Arc<[NodeId]>` 共享。`hover:`/`active:` 条件对路径内任意元素成立，内建 hover/pressed 视觉只落在最深节点；路径不进入 presentation snapshot 或响应式图。路径内容变化推进 `generation`，与快照 revision、环境代际一起构成场景缓存键。
_Avoid_: hover node, hit path

**EnvGeneration**（environment generation）:
每个窗口独立的呈现环境代际，随系统偏好、DPI、滚动偏移与焦点 modality 变化递增；它不是树 revision，也不进入快照。文本缩放/DPI 变化据此重建布局、整形与行带，高对比度据此重建调色板与场景，而 `tree.revision` 保持不变。
_Avoid_: env version, ui revision

**RevealFlags**（reveal flags）:
一次 turn 报告（`TurnReport::reveal`）中的焦点、caret/selection 与组合变化标志；由 runtime 在 turn 开始与结算时比较同一棵树的焦点节点、caret 与 anchor（selection 由二者派生）以及 preedit 得出。宿主只在任一标志为真时置位待决显露，显式滚动清除它；标志不进入快照或响应式图。
_Avoid_: scroll request, focus event

**PresentationDelta**（presentation delta）:
一次提交相对上次成功发布的累计变化，按 `PresentationKey` 给出 changed（含祖先路径）、inserted、removed、removed subtrees 与 layout roots，以及焦点/外观/行带标志；不携带旧值或父链。renderer 用它失效增量缓存，UIA 不消费 delta。
_Avoid_: diff, patch

**PresentationUpdate**（presentation update）:
`PresentationSnapshot` 与可选 `PresentationDelta` 的发布单位。delta 为 `None` 表示完整根：首次发布、隐藏窗口重新显示后的首次发布、顶层根序列变化或无法安全累计时使用。renderer 侧的 `PresentationView` 维护 `applied_revision`，只接受与已应用 revision 连续且与快照同代的 delta；断档时丢弃 delta、按最新根全量重建。
_Avoid_: frame packet, sync message

**Windowed For**:
声明 `row-height` 的 `For`：只挂载宿主行窗口内的行，上下两个 spacer 保持 `总行数 × 行高` 的声明范围；不声明 `row-height` 的 `For` 继续全量挂载。
_Avoid_: virtual list, lazy list

**Row band**:
一个窗口化 `For` 的完整行范围与当前挂载窗口元数据：稳定 band key、顶端 spacer Node ID、统一行高、起始行与总行数。快照携带元数据，场景携带解析后的几何。
_Avoid_: list range, viewport band

**Row window**:
宿主从行带几何、已应用滚动偏移与视口高度换算、经 `Runtime::set_row_windows` 批量应用的 `(first, count)` 挂载区间；同一屏的全部行带（包括嵌套行带）在一个原子结构 turn 里预校验并应用，任一失败则整批不落地。运行时是唯一挂载或卸载行的一方。
_Avoid_: visible range, slice

**Row height**:
窗口化 `For` 声明的统一外层行槽高度；父容器必须零间距，每一行必须恰好占满它。
_Avoid_: item height, row extent

**Icon**:
`icon` intrinsic 叶节点：按 `name` 解析一个 24 单位设计坐标中的矢量字形（内建 `BuiltinIcon` 或 `IconRegistry` 注册项），内容盒内等比缩放并居中；颜色来自文本色，`stroke-*` 控制描边，`mirror-rtl` 在 RTL 中水平镜像。装饰图标默认不进入辅助功能树，`label` 把它提升为 Image（[图标](docs/reference/图标.md)）。
_Avoid_: font glyph, bitmap icon, emoji icon

**Image content leaf**:
`image` intrinsic 叶节点：按 `name` 解析应用注册的已解码图像，用固有像素尺寸参与布局，按 `object-fit` 与 `object-*` 对齐放置、按圆角裁剪，以预乘 alpha 采样；缺失内容或 `invalid` 显示占位。内容身份是 Copy 的 `ImageHandle`，GPU 纹理按设备代际创建（[图像](docs/reference/图像.md)）。
_Avoid_: DOM img, native picture control, raw texture handle in the view tree

**Scene**:
`zenui-render` 根据 presentation snapshot 产出的布局几何、文本 run 与绘制指令；与 GPU 后端无关。
_Avoid_: display list, frame

**Paint order**:
场景元素的最终绘制顺序：逻辑树的递归先序，同级按 `z-index` 升序、同值按声明顺序，子树保持连续；页面内容层在前，窗口 overlay 层在后。绘制、命中、damage 与视口剔除使用同一顺序；辅助功能树不读取它，仍按快照逻辑顺序发布。
_Avoid_: z order (when meaning the whole sequence), DOM order

**Stacking context**:
声明 `z-index` 的元素建立的局部层叠单元：它的子树作为一个绘制单元出现在该元素的槽位，内部 `z-index` 只在该单元内排序，不会把单元抬到父级的下一个兄弟之上。未声明 `z-index` 的子树同样连续，但留在同级 0 层；绝对定位本身不建立层叠上下文。
_Avoid_: layer, z group

**Overlay layer**:
窗口级顶层层叠上下文：`SceneEnv::with_overlay_roots` 标记的页面根与 `overlay` intrinsic 都进入该层，在逻辑树中保持位置与辅助功能顺序，但绘制在页面内容之后、命中在页面内容之前。层内按 `z-index` 与快照逻辑顺序排序；嵌套 overlay 排在父 overlay 之后，页面内容的 `z-index` 不越过层边界。窗口内 overlay 没有独立 HWND。
_Avoid_: popup window, top layer (when meaning OS surfaces)

**Overlay placement**:
`overlay` intrinsic 的两阶段放置：页面布局后独立测量 overlay 内容，解析锚点矩形，按请求的 `side`/`align`/`offset` 放置；空间不足时翻转到对侧、沿交叉轴 shift、夹到 viewport 安全边距，并把主轴限制在该侧可用空间内。碰撞策略是 `flip`（默认）、`clamp` 或 `none`。锚点可以是 `ElementRef` 关系或 `anchor-x`/`anchor-y` 虚拟点。
_Avoid_: popup positioning, anchor math

**ResolvedPlacement**:
场景为每个已打开 `overlay` 根发布的放置结果：最终 `side` 与请求 `align`、锚点矩形、可用宽高、动画 transform origin、锚点可见性，以及 `flipped`/`clamped` 标记。最终矩形仍由 `SceneElement::rect()` 提供，绘制、命中、damage 与 UIA 共用它。
_Avoid_: popup rect, anchor info

**Viewport**:
一次场景构建使用的逻辑视口尺寸与 Window scale；布局始终使用逻辑像素。
_Avoid_: screen size, resolution

**Render target**:
GPU 层的一张目标纹理及其格式与物理像素尺寸；窗口呈现时由 Surface 提供，离屏测试使用独立纹理。
_Avoid_: surface (when meaning the texture target)

**Text run**:
场景中同一字体、字号与 shaping 结果的一段文本，携带绝对字形位置与字体声明的 `ColorGlyphFormat`；不是平台文本句柄。
_Avoid_: glyph line, paragraph

**Color glyph format**:
文本 run 的字体表目录报告的彩色表示：`Colr`（COLR/CPAL）、`Bitmap`（CBDT/CBLC 或 sbix）或 `Monochrome`。它只决定绘制来源，不改变整形、caret、selection 或 UIA 偏移；没有可绘制表示的字形画替换标记（[彩色字形与 Emoji](docs/reference/彩色字形与Emoji.md)）。
_Avoid_: emoji font flag, glyph version

**Surface**:
一个顶层窗口的呈现目标；随窗口尺寸、DPI 或设备代际变化重建。
_Avoid_: swapchain, render target

**Inline declaration**:
通过 `style:<property>` 给出的类型化样式声明；携带 `StyleOrigin::Inline`，覆盖同属性的 class 声明与状态变体。
_Avoid_: inline css, dynamic css

**Class token**:
`class` 字面量中一个空白分隔的项，展开期解析为属性、值与可选条件；词表封闭，未登记的 token 是编译错误。
_Avoid_: css class, utility string

**Condition**:
一条声明生效所需的已提交状态、应用外观、宿主瞬态或尺寸输入，例如 `dark:`、`hover:`、`aria-pressed:`、`selected:`、`invalid:`、`drag-over:`、`sm:`、`@md:`；同属性冲突先比条件 rank，再比源码顺序。状态变体只能设置绘制属性；尺寸条件可以设置布局属性，在场景构建期解析。
_Avoid_: pseudo-class, selector, media query

**Size condition**:
S01 旧封闭词表 `ClassList` 通道中的视口或 container 尺寸条件：`sm:`…`4xl:` 与 `h-sm:`…`h-4xl:` 查询视口逻辑宽高，`@sm:`…`@4xl:` 与 `@h-sm:`…`@h-4xl:` 查询最近声明容器的内容盒；阈值来自 `breakpoint.*` token，按最小尺寸比较（新 CSS 级联通道对应标准的 `@media`/`@container` 与 Tailwind 4.3.5 `--breakpoint-*`/`--container-*` 变体）。container 条件需要显式无条件容器祖先（旧通道 `container`/`container-size` 或新通道 `@container`/`@container-size`），在场景构建期做一次有界第二次布局；第二次布局后仍不稳定是显式循环错误。尺寸条件只改变样式与几何，不改变 Node ID、快照、焦点或业务状态。
_Avoid_: media query, breakpoint listener, resize signal

**Focus ring**:
由 `outline-*` 与 `ring-*` 词表绘制在元素边框盒之外的焦点或装饰轮廓；宽度、间隙、颜色与圆角进入绘制，但不参与布局、命中测试或 UIA 边界。`focus-visible:ring` 只在键盘模态下出现，环色由主题的 `color.ring` / `color.ring-border` 解析。
_Avoid_: border (when meaning the outer ring), box-shadow ring

**Appearance**:
应用的 `Light`/`Dark` 外观，属于已提交状态，随快照参与相等性并驱动 `dark:`；不跟随操作系统设置。宿主按外观选择主题；主题同时决定 class token 与场景派生的绘制调色板。系统高对比度开启时，宿主用高对比度主题覆盖颜色 token，不修改应用状态。
_Avoid_: theme (when meaning the OS mode), color scheme

**Design token**:
样式词表中的命名视觉值：颜色、间距、圆角、字号、字重、行高、边框宽度、滚动条宽度、尺寸断点、阴影、动效与 z 层级。登记在 `zenui-style::token`，具体值由主题提供，组件不复制数值。class 解析把既有 utility 发射为 token 引用，场景按主题解析；绘制调色板也从同一主题派生。
_Avoid_: css variable, utility value

**Theme**:
一组 token 到值的映射，分为 light、dark、宿主采样的高对比度与应用自定义主题；`ThemeMode` 记录来源，缺失 token 是显式错误，不以默认值兜底。它不是 appearance：外观是应用已提交状态，主题是取值集合；宿主把主题放进 `SceneEnv`，场景据此解析 class token 并派生绘制调色板。
_Avoid_: skin, color scheme (when meaning the token set)

**System preferences**:
宿主采样的 Windows 高对比度与辅助功能文本缩放，属于宿主输入，不进入快照或应用事务；高对比度构造覆盖主题，颜色 token 与绘制调色板随之改变，文本缩放放大字号与 `em` 几何。
_Avoid_: accessibility theme, font scale (when meaning the OS setting)

**Resolved style**:
场景构建时由 intrinsic 默认、class 与 inline 声明合并后的值，供布局、文本整形与绘制共用；class 的 token 引用在这一步按 `SceneEnv` 的主题解析成具体颜色与几何值。
_Avoid_: computed style, final css

**Presentation transient**:
宿主拥有、逐帧变化且不进入快照的呈现状态，例如 hovered、pressed 与键盘模态。
_Avoid_: interaction state, hover state (when meaning committed state)

**Applied scroll offset**:
宿主保存的整页逻辑像素偏移，已按当前内容范围夹取并作为下一次 `SceneEnv` 的输入；滚动只平移场景几何，不改变快照、Node ID、焦点或 caret。滚轮、翻页键、滚动条与 UIA `ScrollPattern` 写入同一个值。它是持久的 presentation 环境值，不是 presentation transient，也不是应用状态。
_Avoid_: scroll position (when meaning business state), scroll signal

**Scroll container**:
声明了非 `visible` 逐轴溢出的普通场景元素；它在 padding box 内裁剪内容，`scroll`/`auto` 轴接受滚轮、键盘、滚动条与 UIA 滚动。每个容器（含窗口根）的 `ScrollOffset` 由宿主持有、按 NodeId 存在每窗口映射里，不进入快照、不新增 Node ID，也不改变快照相等性。`Scene::scroll_container` 报告 padding box、内容范围、已应用/最大偏移与每轴溢出（[ADR-0048](docs/adr/0048-nested-scroll-containers.md)、[滚动与裁剪](docs/reference/滚动与裁剪.md)）。
_Avoid_: scroll view, viewport node

**Scroll chain**:
宿主从当前场景派生的“指针下最深的可滚动容器 → 窗口根”候选链（`Scene::scroll_chain_at`）。滚轮默认动作沿链由内到外应用同一增量，内层到边界后剩余距离交给外层；overlay 层内的链在层边界结束，默认不传给页面（[ADR-0048](docs/adr/0048-nested-scroll-containers.md)）。
_Avoid_: scroll propagation tree, nested scroll state

**Overlay scrollbar**:
由容器 padding box、内容范围、已应用偏移与方向推导的覆盖层滚动条；不是快照元素、没有 Node ID、不占布局空间。每个接受用户滚动的轴各有一条，`auto` 在内容溢出时出现、`scroll` 保留空轨道、`scrollbar-none` 隐藏绘制但保留滚动；宿主用 `Scene::scrollbar_at` 让覆盖层先于内容命中，thumb 拖动与轨道翻页写同一个每容器偏移。
_Avoid_: scrollbar node, native scrollbar

**Node ID**:
presentation snapshot 中用于命中测试与事件派发的稳定元素身份；不是 label，也不是公开的内部数组下标。
_Avoid_: element index, view ID

**Accessibility tree**:
每个已提交窗口从 presentation snapshot 与同一份 `Scene` 派生的只读 UIA 树；发布时整体替换，不消费 `PresentationDelta`，而是在相邻两次已发布树之间做比较，节点身份沿用 Node ID，provider 解析当前发布而不是保留第二份界面。每个已发布窗口有自己的 fragment root（ADR-0012）。写 pattern、TextPattern 的 Select 与每个滚动容器的 ScrollPattern/ScrollItem 从这棵树派生动作并排给 UI 线程，不在 provider 线程修改 Runtime；事件由相邻两次发布派生，见 accessibility event。
_Avoid_: a11y DOM, accessibility model (when meaning a separate retained tree)

**Accessibility provider**:
每个已发布窗口的 UIA fragment root 与元素 provider；持有窗口发布单元的弱引用，按调用线程解析当前不可变树，不保存第二份界面，也不在 provider 线程修改 Runtime。写操作经每窗口动作队列交给 UI 线程重验；隐藏、过期或清除发布的查询返回 `UIA_E_ELEMENTNOTAVAILABLE`。
_Avoid_: a11y proxy, retained UIA model

**ProviderAction**（provider action）:
provider 线程排入、UI 线程按 FIFO 取出并重验的一条写请求：`Node(UiActionRequest)`、`Scroll(ScrollRequest)` 或 `ScrollItem(ScrollItemRequest)`，共享每窗口 1024 上限、顺序与隐藏/关闭/零客户区清空。请求只含 POD 身份与载荷，不含 `WindowCtx`；Scroll 请求携带目标容器（`None` 是窗口根），ScrollItem 携带要显露的元素。
_Avoid_: UIA queue item, host action

**UIA action**:
Provider action 的 Node 载荷：Invoke、Toggle、ReplaceValue、SetSelection、SelectItem、ExpandCollapse、SetRangeValue、SetFocus。UI 线程按最新快照重验 NodeId、窗口身份、启用、可见、挂起、组合与模态 inert 状态后调用对应的 Runtime 命令；SetFocus 额外要求前台，ReplaceValue 与 SetSelection 在组合中拒绝。Scroll 不是 UIA action，由宿主在显式滚动路径执行。
_Avoid_: UIA command (when meaning the Node payload), native click

**Accessibility event**:
相邻两次已发布 UIA 树按 runtime ID 比较后产生、在发布线程投递的一次通知；顺序为关闭、出现、结构、属性、播报、焦点。关闭（Window/Menu/ToolTip）在发布替换前按旧树投递，其余事件在替换后按新树投递。UIA 整树发布并比较相邻发布，`PresentationDelta` 只给 renderer，不参与事件派生。只有前台窗口投递焦点事件，后台焦点变化不在激活时补发；焦点清空以 `GetFocus` 为空表达，没有单独事件。hover/press 不进入树，因此不产生事件；滚动偏移与可滚动性变化各投递一条滚动属性事件，但不产生结构或选择事件。
_Avoid_: accessibility notification (when meaning transient UI changes), screen reader message

**In-window dialog**:
`role="dialog"` 或 `role="alertdialog"` 的窗口内 overlay；没有独立 HWND，控制类型保持 `Pane`，`IsDialog=true`。`modal={true}` 时它是焦点作用域的模态根，UIA `WindowPattern` 报告 `IsModal`、`IsTopmost` 与 `WindowInteractionState`；`Close`/`SetVisualState` 没有已提交契约。出现与消失投递 WindowOpened/WindowClosed，模态变化投递 WindowIsModal 属性事件。组件层的 `Dialog`/`AlertDialog` 用 `frame="window"` 的 overlay 框架承载背板与居中面板，因此对话框的 UIA 边界是窗口客户区（[对话框组件](docs/reference/对话框组件.md)）。
_Avoid_: modal HWND, native dialog window

**Dialog controller**:
`zenui::ui::DialogController`：一次对话框挂载与 C05 弹层栈之间的共享适配句柄。它持有打开信号、受控提案、关闭回调与 dismiss 策略，把 `Open`/`Close` 阶段落到框架的 `open` 属性；焦点陷阱与恢复交给 B07，组件不实现第二套作用域。`Dialog` 与 `AlertDialog` 共用同一控制器类型（[对话框组件](docs/reference/对话框组件.md)）。
_Avoid_: modal manager, global dialog stack

**In-window menu**:
`role="menu"`/`role="menuitem"` 的窗口内 overlay；Menu 与 MenuItem 控制类型、SelectionItem/Invoke/ExpandCollapse/Toggle 由已提交 `selected`、`expanded`、`checked` 与动作派生，出现/消失投递 MenuOpened/MenuClosed。它不是原生 `MenuSpec` 菜单栏、上下文菜单或托盘菜单。
_Avoid_: native menu, OS menu bar

**Live region**:
`role="status"`（礼貌）或 `role="alert"`（立即）的窗口内播报区域；UIA `LiveSetting` 分别为 1/2。区域新出现或子树文本变化时投递一次 `LiveRegionChanged`，文本未变化不重复播报；嵌套实时区域只播报最内层变化；播报文本优先子树文本，空时回退到 `label`。当前词汇表没有独立的 `aria-live` 声明，优先级由角色决定。
_Avoid_: aria-live attribute (when meaning the role-derived politeness), notification queue

**ScrollPattern**:
内容溢出的滚动容器（含窗口根）上的 UIA `IScrollProvider`：逐轴报告可滚动状态、view size（viewport 与 content 的百分比）、偏移百分比与 `Scroll`/`SetScrollPercent`；不可滚动的轴报告 `NoScroll`/`false`。窗口根只在整页内容溢出时暴露。`Scroll` 与 `SetScrollPercent` 派生带目标容器的 ScrollCommand 进入 provider action 队列，UI 线程按当前场景夹取后走宿主显式滚动路径；百分比按最近整数逻辑像素映射到 `[0, max]`（[ADR-0048](docs/adr/0048-nested-scroll-containers.md)）。
_Avoid_: scrollbar provider, scroll model (when meaning a second offset)

**ScrollItem pattern**:
元素节点在祖先链上存在可滚动容器时暴露的 UIA `IScrollItemProvider`；`ScrollIntoView` 经 provider action 队列由 UI 线程逐层把元素显露到最近的可滚动祖先，只改变实际需要的每容器偏移。窗口根不暴露 ScrollItem。
_Avoid_: focus reveal (when meaning the automatic B05 policy), scroll to node

**TextPattern**:
文本输入 Edit 节点上的最小 UIA 文本接口：已提交文档（不含 preedit）、当前 selection、文本、场景矩形与 Select。对外偏移是 UTF-16 code unit，运行时仍是字符偏移；Select 经 provider action 的 `SetSelection` 调用 `set_selection_node`，不派发 `on:input`。查找、移动、扩展、比较、多选与滚动等 range 方法不属于本切片，显式返回 `UIA_E_NOTSUPPORTED`。
_Avoid_: rich text provider, text model (when meaning the committed value)

**Text edit**:
在 caret/selection 上执行的平台无关编辑操作，例如插入、退格、删除；每次编辑派发一次 `on:input`。
_Avoid_: input event, keystroke

**Edit lineage**:
一个已挂载文本输入自己的本地编辑血统：origin 取挂载代际（NodeId generation），revision 随每次本地编辑单调前进；血统同时记录在途派发的摘要、已结算水位线与上次观察的已提交值。刷新时用它把已提交值分类为这次编辑的结算（含 handler 规范化或截断的值）、旧 revision 的 stale settlement 或外部 reset。应用值仍是普通 `String`，origin 与 revision 不是 SDK 值类型；同 key 重新挂载得到新 origin、新 revision 与空历史。
_Avoid_: TextValue, model revision, editor protocol value

**Text edit history**:
每个文本输入自己在运行时保存的有界撤销/重做历史：条目记录编辑前后的已提交值、caret、anchor 与归一化 selection；连续单字符输入按 run 合并（至多 64 个字符，空白并入前一个 run），移动、焦点变化、删除、多字符插入、整体替换、组合提交、撤销/重做与外部替换开启新步。撤销/重做通过一次 `on:input` 写回，模型仍是值的权威；精确恢复只对原样提交值的处理器成立。它不是应用层的业务撤销，也不跨输入共享。
_Avoid_: application undo, model undo (when meaning text-input history), shared edit history

**Clipboard**:
Windows 系统剪贴板上的 Unicode 文本交换，不是应用模型、第二套编辑器状态或跨输入共享的历史。可见宿主安装 `ClipboardProvider` 的 `CF_UNICODETEXT` 原生实现，隐藏宿主默认没有；聚焦启用输入上的 Ctrl+C 写出已提交选区且不派发 `on:input`，Ctrl+X 只在 provider 确认写入成功后才删除选区，Ctrl+V 读取文本、过滤控制字符后走同一插入 reducer。组合中、无焦点、禁用输入与读写失败都是静默无操作。它是宿主能力，不是 SDK 的剪贴板 API。
_Avoid_: text edit history, selection anchor, clipboard model, rich clipboard

**Selection anchor**:
selection 的固定端；caret 是活动端（焦点）。Shift+方向键移动活动端而 anchor 不动，折叠时两者相等。
_Avoid_: origin, base offset

**Transaction frame**:
core 的一次事务提交单位；无修饰的 “frame” 不用于 presentation。
_Avoid_: frame

**Application menu**:
窗口目录通过 `WindowCatalog::menu` 声明的原生菜单栏：每个窗口一份 `HMENU`，标签、分隔线、子菜单、快捷键与默认 enabled/checked 来自 `MenuSpec`，原生数字 id 只在窗口内按声明前序分配。选择以 `CommandSource::MenuBar` 进入运行时命令路径；它不是全局菜单，也不包含窗口级上下文菜单。
_Avoid_: global menu, app shell menu

**Menu command**:
`MenuCommand` 声明的一项菜单动作：稳定 id、标签、可选快捷键与默认 enabled/checked；它是声明而不是处理器。菜单栏、上下文菜单与快捷键按 id 进入同一命令路径，窗口处理器优先，窗口没有同一 id 时回退应用级处理器。子菜单与分隔线属于 `MenuSpec`，不是命令。
_Avoid_: menu action, menu item id

**Menu shortcut**:
`MenuCommand` 声明的 Ctrl/Alt 组合与键位；目录拒绝同一窗口的重复归一化快捷键，宿主为每个 HWND 建 `HACCEL`，并在 `TranslateMessage` 之前翻译成 `CommandSource::Accelerator` 命令。聚焦文本输入的 IME 组合与保留编辑键优先，禁用命令不派发。
_Avoid_: global hotkey, raw accelerator string

**Menu command state**:
窗口在菜单打开时通过 `WindowCtx::on_menu_state` 提交的只读 enabled/checked 结果；宿主在 `WM_INITMENU`/`WM_INITMENUPOPUP` 与派发前用 `Runtime::menu_state` 求值，没有回调时使用 `MenuCommand` 的声明默认值。回调内的 Signal 写与 Store 事务被拒绝为 typed error，模型保持已提交值。
_Avoid_: menu flag, UI state snapshot

**Context menu**:
窗口目录通过 `WindowCatalog::context_menu` 声明的窗口级菜单；与菜单栏共享命令处理器但命令 id 不能重复，也不声明快捷键。宿主从 `WM_CONTEXTMENU` 打开，presenter 在 `&mut Host` 借用之外用 `TrackPopupMenuEx(TPM_RETURNCMD)` 展示，返回命令以 `CommandSource::ContextMenu` 派发一次；右键与键盘（Apps/Shift+F10）命中同一份声明。
_Avoid_: right-click handler, popup window state

**Node context menu**:
元素 `on:contextmenu` 处理器在 `Phase::Event` 中经 `WindowCtx::show_context_menu` 排队的节点目标菜单；payload 是 `ContextMenuEvent`，每窗口每 turn 至多一个请求。运行时与处理器都不展示菜单：宿主在 turn 与窗口请求结算之后用 `Runtime::take_context_menu_request` 取走请求，窗口隐藏/关闭时丢弃，目标卸载或替换时返回 `InvalidTarget`。菜单 enabled/checked 由处理器构建的 `MenuSpec` 决定，不复用窗口菜单状态回调；没有节点请求时窗口级 `WindowCatalog::context_menu` 仍是回退。选择项以 `CommandSource::ContextMenu` 与目标 NodeId 进入命令路径（[ADR-0043](docs/adr/0043-node-level-context-menu-runtime.md)）。
_Avoid_: row menu callback, node menu state, second menu registry

**Application command**:
通过 `Runtime::on_app_command` 在首个窗口打开或根树挂载前注册的应用级处理器；没有窗口时也能运行，事件通过 `CommandEvent::window` 暴露可选的目标 activation。窗口菜单声明项可以由它承接，窗口目标派发只在窗口没有注册同一 id 时回退到它，`CommandSource::Tray` 从不运行窗口处理器。处理器在 `Phase::Event` 中可写应用 Signal/Store 并排队窗口请求；启动后注册、重复 id 与 panic 返回 typed error。
_Avoid_: global command, background command

**Application undo**:
应用自己的业务状态撤销或事务回滚，由应用实现；文本编辑历史只撤销单个输入内的本地编辑，不等于应用撤销，也不会撤销窗口请求、模型事务或其它输入。本里程碑不提供通用应用撤销。
_Avoid_: text edit history, editor undo (when meaning application state)

**Tray icon**:
应用级托盘声明 `TraySpec`：一个 tooltip 与一份右键 `MenuSpec`，在首个窗口打开或根树挂载前通过 `Runtime::declare_tray` 注册，全部菜单命令必须有应用级处理器。宿主用一个从不显示的顶层托盘 HWND 接住自己的回调消息与 Explorer 的 `TaskbarCreated` 广播；左键或键盘激活恢复可见焦点窗口，没有可见焦点时恢复 primary，primary 不在时选择任一存活窗口；右键在宿主借用之外展示菜单并以 `CommandSource::Tray` 派发恰好一次。默认会话策略下图标随最后一个窗口关闭移除；`StayResident` 会话保留图标并可在零窗口时恢复 primary。`TaskbarCreated` 后重新添加。第一切片使用共享系统图标，不承诺自定义图标资产；零窗口的托盘独存由应用会话策略显式决定，不是隐式默认，隐藏到托盘由应用的 hide 请求进入。
_Avoid_: notification area widget, tray window, background app icon

**Tray presenter**:
`TrayPresenter` 是宿主执行 `Shell_NotifyIconW` 与右键菜单的 seam。可见宿主安装原生 presenter；隐藏宿主默认没有，测试注入 fake 记录 add/update/remove/menu，CI 不触碰真实通知区域。
_Avoid_: tray backend, shell hook

**Paint transition**:
`transition-*` class 声明的绘制过渡；目标绘制值变化时 renderer 用确定性时钟插值颜色、不透明度、圆角、阴影与绘制变换，布局、排版与边框宽度直接取目标值。只有声明了非零时长的元素产生中间帧，中断与反向从当前帧继续。
_Avoid_: CSS transition, animation state in Signal

**Paint transform**:
`translate-*`/`scale-*`/`rotate-*` 声明的绘制变换，绕边框盒中心（overlay 根使用放置原点）作用于元素与其子树。布局、命中、滚动与辅助功能边界读取稳定几何，damage 使用变换后的包围盒。
_Avoid_: layout transform, hit-test transform

**Reduced motion**:
系统减少动态偏好，是 Windows“显示动画”开关的反向；与高对比度一起让场景跳过 paint 过渡与 overlay 进出场，直接使用最终状态，不改变布局或语义。
_Avoid_: animation off, disabled transitions

**Overlay exit**:
overlay 根关闭后、卸载前的绘制阶段：上一帧的绘制记录保留到过渡结束，只参与绘制与 damage，不进入元素、命中或辅助功能树；重新打开取消退出。
_Avoid_: closing animation, unmount delay

**Window scale**:
窗口逻辑坐标到物理像素的缩放；布局始终使用逻辑像素。
_Avoid_: DPI factor, zoom

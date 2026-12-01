---
status: accepted
date: 2026-12-01
supersedes: [0013]
---

# 节点级上下文菜单的运行时契约

## 背景

[ADR-0013](0013-menu-and-tray-host-services.md) 固定了窗口级上下文菜单：声明来自 `WindowCatalog::context_menu`，宿主从 `WM_CONTEXTMENU` 打开，选择以 `CommandSource::ContextMenu` 进入命令路径。它同时把“节点级上下文菜单”列为不支持的项：那个决定让右键动作只能落在整扇窗口上，行、单元格或列表项无法各自给出菜单，也无法把菜单选择绑定到具体节点。

节点菜单需要节点目标、每行动态的 enabled/checked 状态与显式的目标生命周期。原生 `WM_CONTEXTMENU`、presenter 与消息循环集成仍属于宿主工单；本 ADR 只固定 view 事件、runtime 路由、请求结算与窗口级回退的契约。

## 决策

**声明面**

- 元素事件表新增 `on:contextmenu`、`on:contextmenu_capture` 与 `on:contextmenu_bubble`，payload 是 `ContextMenuEvent`：最初命中节点、随阶段变化的当前节点、逻辑指针位置（`Option`）、修饰键与标准 `EventFlow`。零参数闭包与其他事件一样可用，但不能控制 flow。
- 键盘调用（Apps、Shift+F10）没有指针位置，`position()` 为 `None`，由宿主决定菜单锚点。`ContextMenuEvent` 不携带来源字段；菜单选择仍由命令路径的来源与目标表达。

**事件路由**

- contextmenu 与 click 使用同一固定锚点：capture 从窗口根到命中节点，closest-wins 在命中节点或最近祖先上运行一个普通处理器，bubble 从命中节点父级到窗口根。`consume` 停止后续阶段与宿主默认，`prevent_default` 只跳过宿主默认；`Err` 与 panic 停止路由、保留已提交写入并进入 `TurnReport.errors`。
- 禁用子树整次不派发。与 click 不同，按钮与文本输入没有 contextmenu 处理器时不阻断祖先的行处理器：右键没有控件内建默认，阻断只会让行菜单在嵌套控件上意外消失。
- `IntentPayload::ContextMenu { position }` 与 `Intent::context_menu(_with)` 是该路由的 typed 入口；`Runtime::dispatch_context_menu(window, node, position, modifiers)` 是宿主入口，返回 `ContextMenuReport`。它不是 `TurnReport` 的字段：报告承载 turn 的通用结果，菜单选择是这个入口的附加 seam。

**请求与结算**

- 处理器经捕获的 `WindowCtx::show_context_menu(target, MenuSpec)` 排队请求。请求只在 `Phase::Event` 中有效；窗口必须存活、可见且不在关闭确认中；目标必须是该窗口已提交树里仍存活的元素；每个窗口每个 turn 至多一个请求，第二个请求返回 `AlreadyRequested`，不是 last-wins。请求携带触发事件的指针位置，运行时与处理器从不展示菜单。
- 宿主在 turn 与窗口生命周期请求结算之后调用 `Runtime::take_context_menu_request(window)` 取走请求。窗口已隐藏、关闭、等待关闭确认或 activation 被替换时请求被丢弃并返回 `Ok(None)`；目标已卸载或被新元素替换时返回 `InvalidTarget`，不回退到标签、下标或相邻节点。
- `ContextMenuReport` 报告 turn 报告、是否有 contextmenu 处理器运行过（`handled`）与是否有待决请求（`request_pending`）。`allows_window_fallback()` 在事件未被 `consume`/`prevent_default` 且报告无错误时为真：宿主失败事件不能触发另一份菜单。

**窗口级回退**

- 没有节点请求时，`WindowCatalog::context_menu` 的声明、读取与打开语义不变；宿主自行决定是否打开它。处理器消费事件但不请求菜单时抑制回退；`prevent_default` 与处理器错误同样抑制。节点请求存在时优先于回退，是否展示由宿主在取走请求后决定。

**动态菜单状态**

- 菜单在处理器内按当前模型构建，enabled/checked 来自这次交给 `show_context_menu` 的 `MenuSpec`。不增加节点级菜单状态回调，也不复用 `WindowCtx::on_menu_state`：后者服务窗口菜单栏的原生 `WM_INITMENU` 状态路径，没有节点身份，两套状态会在菜单打开期间分叉。

**命令路径**

- 选择项使用现有 `Runtime::dispatch_command_on(window, id, CommandSource::ContextMenu, Some(node))`。目标失效是现有的 `CommandError::InvalidTarget`。动态菜单的 id 不在目录声明中，窗口处理器注册仍要求目录声明；因此动态项通常由应用级处理器承接，或与静态声明共用同一 id。这条规则与窗口菜单一致，本 ADR 不改变它。

**与 ADR-0013 的关系**

- 窗口级声明的原生所有权、presenter 契约、`TrackPopupMenuEx(TPM_RETURNCMD)` 的一次派发与窗口菜单状态路径全部不变。本 ADR 只取代 ADR-0013 中“不支持节点级上下文菜单”的限制条目；两者在窗口级部分继续同时有效。

## 后果

- 元素可以在事件处理器里为行、单元格或任意容器构建菜单；菜单内容与 enabled/checked 随每次打开求值，不需要第二套状态回调。
- runtime 仍是界面与节点身份的唯一权威：宿主只获得一个带 `NodeId`、锚点与 `MenuSpec` 的请求，并在 turn 之后结算；关闭、隐藏与失效目标都有 typed 结果。
- headless 测试覆盖路由、请求排队、目标生命周期与回退决策；原生弹出、键盘调用与 presenter 行为留给宿主工单与可见验收。
- 动态菜单 id 的处理器解析沿用现有规则；应用级命令是承接动态项的主要入口。

## 考虑过的选项

- **复用 `WindowCtx::on_menu_state` 驱动节点菜单**：窗口菜单与节点菜单的对象、数字 id 空间与状态时机都不同，回调没有节点身份。拒绝；状态随每次打开由处理器构建。
- **在 runtime 内直接展示菜单**：runtime 没有原生句柄，headless 测试也无法注入 presenter。拒绝；宿主在 turn 后结算并展示。
- **把节点请求塞进 `TurnReport`**：报告是每个 turn 的通用结果，菜单选择只属于这个入口；加字段会让其他入口携带永远为空的请求。拒绝；新增 `ContextMenuReport` 包装。
- **同一 turn 第二个请求 last-wins**：静默丢弃第一个请求会让处理器无法发现状态分叉。拒绝；显式 `AlreadyRequested`。
- **节点卸载后按标签、下标或相邻节点重定向**：NodeId 的稳定性就是节点菜单的目标身份，重定向会误操作另一行。拒绝；`InvalidTarget`。
- **让 contextmenu 复用 click 的交互控件阻断**：按钮或输入没有处理器时行菜单会消失；右键没有控件内建默认，不需要阻断。拒绝；只在祖先链上找处理器，禁用子树仍整次不派发。

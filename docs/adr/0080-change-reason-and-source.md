---
status: accepted
date: 2026-12-06
---

# change 的原因与来源词表

## 背景

行为内核（ADR-0053）把交互表达成「状态 + 事件 → 下一状态 + 类型化命令」。命令告诉适配器**做什么**，但没有告诉它**为什么**：一次 `Close` 可能是 Escape、外点、锚点失效、计时器到期或控制器调用。组件回调因此只能收到一个值，调用方无法区分「用户关掉了它」和「它自己消失了」，也无法区分鼠标、触摸、笔、键盘、辅助技术与代理。

参考实现是 `vercel-labs/ui` @ `ae79760a20968c829485f14c938ff1e5659af02f`（只读副本在 `E:/code/mine/refs/ui-sdk`）：`packages/core/src/foundation/kernel/details.ts` 用两个封闭词表解决这件事：`ReasonVocabulary` 说明为什么，`ChangeSource` 说明怎么引起的；`resolveSource` 把原因、事件来源与引起它的那次变化合成一个来源。ZenUI 需要同一套语义，但不能用模块级全局保存「当前来源」——行为内核的约定是一个组件一次挂载拥有一个 host，没有进程级注册表。

## 决策

- 内核新增 `kernel::change`：`ChangeReason`（封闭词表）、`ChangeSource`（`Mouse`/`Touch`/`Pen`/`Keyboard`/`Virtual`/`Programmatic`/`Agent`）、`ChangeDetails`（原因 + 来源 + 可取消）与 `CommitDetails`（不可取消）。
- 表示一次变化的命令（`Activate`、`Open`、`Close`、`Select`、`Dismiss`）携带 `reason: ChangeReason`；焦点、滚动与指针捕获是效果而不是变化，不带原因。
- 行为只报告它确实知道的原因。行为无法区分的原因由事件携带：`PopupEvent::RequestOpen`/`RequestClose`、`MenuEvent::Close`/`CloseSubmenuPath` 都带 `reason`，因为行为不知道这次打开是按下、悬停、焦点到达还是控制器调用。
- 内核提供 `resolve_source(reason, event_source, cause)` 作为来源的**解析规则**：`event_source` 来自路由输入事实（`EventSource` + 指针种类），`cause` 来自引起它的那次变化。适配器提供它确实握着的事实，不猜测，也没有默认回退。`ChangeDetails::new` 与 `CommitDetails::new` 是公开构造器，类型系统**不**阻止调用方直接传入任意来源；生产适配器因此必须走 `resolve_source`，这条约束由代码评审与测试保证，不由类型保证。
- 公开的关闭原因只有一套词表：`PopupChange::Closed`、`PopupChange::DismissRequested`、`DialogCloseHandler`、`SheetCloseHandler`、`ToastClosed` 与 `TooltipState::last_close`/`pending_close_reason` 都携带 `ChangeReason`。弹层栈的 `DismissReason` 降级为**内部**机制：它决定提案收敛的优先级、焦点恢复与生命周期失效记忆，并作为 `PopupEvent::RequestDismiss` 的输入载荷；它不再出现在任何公开的关闭变化或回调上。
- 分页部件有自己的原因：`PreviousPress`、`NextPress`、`FirstPress`、`LastPress`，页码按钮是 `ItemPress`；`Pressable::activation_reason` 让适配器按控件角色声明激活原因，行为不猜测。
- `ChangeSource::Agent` 与 `cause` 目前**没有生产产生者**：三个 `resolve_source` 调用点都传 `cause: None`，也没有来源作用域 API。它们是内核里已实现、留待后续批次接线的机制，本 ADR 不声称它们今天可用。
- 指针种类进入路由点击：`IntentPayload::Click` 与 `ClickEvent` 携带 `pointer_type`，由 `Runtime::dispatch_pointer` 从指针序列填入。指针来源但没有指针序列在后面的点击按 `Virtual` 处理，与辅助技术、菜单命令和托盘动作一致。
- 组件回调按组件家族分批接收 `ChangeDetails`；A10-1 交付 toggle 家族（`Checkbox`、`Switch`、`ToggleButton`）与 `Pagination`。回调先于状态提交运行，`cancel()` 让这次变化不生效。

## 后果

- `DismissReason` 保留为内部机制：它带优先级与焦点恢复规则；`From<DismissReason> for ChangeReason` 是到共享词表的全映射。公开的关闭原因不再经过它，受控提案收敛出的最强原因在提交时以 `ChangeReason` 报告。
- 级联关闭的子项现在在公开变化里报告 `ParentClose`，与它的 `Close` 命令一致；此前公开变化沿用了父项那次输入的原因，与命令和文档都不一致。
- `PaginationHandler` 现在接收 `ChangeDetails`（`FnMut(usize, ChangeDetails)`），并支持 `cancel()`：回调先于非受控值的提交。这是破坏性签名变更。
- `Command` 的变化类变体从元组变体改为结构体变体（`Activate { target, reason }` 等），`PopupEvent::{RequestOpen, RequestClose, SetOpen, SyncOpen}`、`MenuEvent::{Close, CloseSubmenuPath}` 与 `ToastEvent::Close` 增加 `reason` 字段，`IntentPayload::Click` 与 `ClickEvent` 增加 `pointer_type`。这些是 ADR-0053 约定的迁移面：命令与事件的形状变化按 ADR-0053 的显式命令词表演进，不新增第二套命令。
- 参考词表里 ZenUI 暂未实现的 reason 已在 `ChangeReason` 中缺席，本批次不实现它们：`item-hover`（`ItemHover` 已声明但没有产生者）、`back`、`swipe`、`shortcut`、`action`、`unmount`、`reset`、`drag`、`track-press`、`step-key`、`move-key`、`input-change`、`form-submit`、`accessibility-adjust`、`page-hide`、`window-blur`、`focus-in` 之外的宿主手势。原因词表是封闭的，缺一项不会静默失真；需要时按显式 API 变更补齐。
- `ChangeReason` 是封闭枚举：新增变体是一次显式 API 变更，`label` 与 `variant_index` 的穷尽匹配会编译失败。`ChangeReason::ALL` 仍需手工同步；矩阵测试遍历 `ALL`，因此漏掉一个新变体会让它静默失真，测试只检查 `ALL` 与 `variant_index` 一一对应。
- 来源只用于分析与焦点选择，不参与行为判定；行为不因为来源不同而走不同分支。
- 组件回调签名变化是破坏性的（`on_change` 多一个 `ChangeDetails` 形参），按家族分批迁移。

## 考虑过的选项

- **在适配器里猜来源**：实现快，但每个适配器各猜各的，同一行为在不同组件里报告不同来源。
- **模块级「当前来源」全局**：与 UI SDK 一致，但违反「没有全局单例或进程级注册表」的内核约定。
- **给命令加默认原因**：等于把猜测搬进内核；命令的 reason 必须来自行为或事件，不来自默认值。
- **不区分指针种类**：与 UI SDK 的七值来源词表不符，且触摸与笔的焦点选择会与鼠标混同。

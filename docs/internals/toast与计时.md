# toast 队列与计时

本页是行为层 toast 队列与计时模型的 canonical home：入队、可见上限、优先级准入与驱逐、同键去重、自动消失、悬停/焦点暂停与窗口生命周期关闭。它服务 `status`/`alert` 实时区域的短时通知，不描述放置几何、进出场动画或辅助功能树投影。决策背景见 [ADR-0053](../adr/0053-behavior-kernel.md)；当前行为以本页、源码与测试为准。公共路径只有 facade 的 `zenui::ui::behavior::toast`，实现 crate 是 Tier 3 的 `zenui-behavior`。

## 定位与边界

- 行为是 headless 的：`state + event -> next state + commands + timer commands`。它不读时钟、不读几何、不查询元素、不派发事件，也不持有渲染或辅助功能状态。
- 每个组件、每次挂载拥有一个行为实例；条目、标识与计时器都归 `BehaviorHost`。没有全局 toast 队列或进程级注册表。
- 时间只经 runtime 注入时钟进入行为：适配器在事件里携带 `now`（取自 `BehaviorHost::now()`，其值来自 `RuntimeClock` 在外层 turn 的固定采样），行为用内核一次性计时器安排 `Expire`。`ToastHost` 挂载时把 host 的计时器登记为 runtime 截止来源，到期事件由 `Runtime::dispatch_tick` 冻结并逐条 `fire_timer`；行为不 sleep、不轮询系统时间。
- 命令沿用弹层语义：`Command::Open` 表示一条 toast 变为可见，`Command::Close` 表示它离开可见。放置、层叠、进出场动画与聚焦由 B03/B09/B07 拥有；本轮模型只决定谁在队列里、何时关闭。
- 实时区域由适配器投影：`ToastPoliteness::role()` 给出 `status`（礼貌）或 `alert`（立即），渲染器按角色派生 `LiveSetting` 并发出实时区域事件。行为不写辅助功能树，也不自行朗读。

## 标识与配置

`ToastId` 在队列内单调分配、永不复用；关闭、超时或驱逐之后旧标识一直 stale。标识与内核计时器一一对应，因此空间是 `u32`：耗尽后新的入队事件被忽略，不会回绕去命中已关闭的条目。入队事件不返回标识，适配器经 `ToastState::entries()` 按前后状态差异把命令目标或去重键对应到稳定标识。

`ToastConfig` 的默认值：

| 字段 | 默认 |
| --- | --- |
| 超时 | `5s`（`ToastConfig::DEFAULT_TIMEOUT`） |
| 优先级 | `Normal` |
| 礼貌级别 | `Polite`（`status`） |
| 去重键 | 无 |

超时是 `Option<Duration>`：`None` 表示常驻，直到显式关闭或窗口生命周期事件；`Some(Duration::ZERO)` 是合法的零延迟，在安排后的下一次 runtime tick 到期；`Duration::MAX` 饱和到时钟上限，到达该读数时到期。

`ToastQueueConfig` 决定队列容量与去重策略：可见上限默认 5（零按 1 处理），去重默认 `Replace`。配置在行为定义构造时固定。

## 队列与准入

条目按入队顺序保存；可见顺序就是入队顺序，优先级不会重排显示。可见数未达上限时，新条目直接显示并发出一条 `Open`。

可见名额已满时：

| 条件 | 结果 |
| --- | --- |
| 新条目优先级高于最弱可见项 | 驱逐最弱且最旧的可见项（`Close` + `Overflow` 记录），新条目显示（`Open`）；命令顺序是关闭在前 |
| 新条目优先级不高于最弱可见项 | 新条目排队，不产生命令 |

最弱可见项按“优先级最低，同级取最早入队”选择。驱逐只发生在入队过渡内；同一优先级的新条目不会挤掉旧条目。

### 晋升

一次关闭或到期只释放一个可见名额，因此一次最多晋升一条排队项。晋升顺序是“优先级最高，同级取最早入队”。晋升时重新开始完整超时；排队期间不计时、也没有计时器。

### 去重

入队配置带同键键值时，行为在可见与排队条目中查找第一个同键项：

| 策略 | 行为 |
| --- | --- |
| `Ignore` | 丢弃新事件；既有条目与计时完全不变，派发报告不换态 |
| `Replace` | 原地刷新既有条目：保留标识、目标与队列位置，更新优先级、礼貌级别与去重键，按新超时重置计时；不产生第二条 `Open`/`Close` |

替换不重新执行容量准入：排队项替换后仍是排队项，即使新优先级更高；它在之后的名额释放中按新优先级参与晋升。已显示条目的目标已绑定到现有元素，替换不会改绑目标。

## 计时与暂停

每条可见且带超时的 toast 拥有一个内核计时器，标识与 `ToastId` 相同。计时器在显示、晋升与恢复时按剩余时间安排；关闭、驱逐与窗口生命周期事件取消它。排队项与常驻项没有计时器。

悬停与焦点是两个独立的暂停来源：

- 第一个来源进入时，行为用 `now` 计算已流逝时间，冻结剩余时间并取消计时器；第二个来源进入只增加暂停标记，不重复扣减。
- 仍然有任一来源暂停时，离开一个来源不恢复计时。
- 最后一个来源离开时，按冻结的剩余时间重新安排；多次暂停/恢复累积扣减，不会重置为完整超时。
- 在到期时刻或之后到达的暂停事件被忽略：到期优先，下一次 tick 仍然关闭该条目。
- 排队项与常驻项的暂停事件是静默无操作。
- 替换一个暂停中的条目会把它重置为完整剩余时间，但保持暂停；恢复时才重新安排。

适配器必须在同一个时钟读数上派发用户事件与暂停事件；用早于实际时刻的 `now` 派发暂停会取消一个已经到期的计时器。

## 关闭路径

所有关闭经过同一条路径：每次关闭只发一条 `Close`，再追加一条关闭记录。关闭原因与弹层共享同一套 `ChangeReason` 词表：

| 原因 | 来源 | 命令 | 记录 |
| --- | --- | --- | --- |
| `ClosePress` | 内置关闭按钮按下 | `Close` | 是 |
| `Imperative` | 程序化关闭（`ToastQueue::dismiss`） | `Close` | 是 |
| `Timeout` | 计时器到期 | `Close` | 是 |
| `Overflow` | 可见名额被更强的新条目驱逐 | `Close` | 是 |
| `WindowHidden` | 窗口隐藏 | `Close` | 是 |
| `WindowClosed` | 窗口关闭 | `Close` | 是 |

- `Timeout` 与 `Overflow` 只由 toast 队列产生；弹层栈自身不会发出它们，也不参与弹层受控模式的提案收敛。
- 窗口隐藏与关闭按显示顺序逆序（最新在前）关闭全部可见项，并静默丢弃排队项；它们不晋升排队项、不重新显示 toast，并取消全部计时器。
- 显式关闭一个排队项只把它从队列移除，不发 `Close`、不产生关闭记录，因为它从未显示过。
- 未知、已关闭、已被驱逐的标识是 stale：事件被忽略，不产生命令或状态变化；重复关闭不会发第二条命令。
- `ToastState::closed()` 按 `Close` 命令顺序给出最近一次状态替换的关闭记录，下一次状态替换时清空；适配器只在派发报告 `state_changed()` 为真时读取它。

## owner 生命周期

`ToastHost` 在组件 setup 中用 `MountCx::clock()` 的 `RuntimeClock` 构造行为，并经 `BehaviorHost::mount` 启动；随后用 `MountCx::register_deadline_source` 登记队列来源。来源只持队列弱引用，登记句柄属于宿主 owner：`ToastHost` 卸载、窗口最终关闭或 quit 都会注销它，旧代际的冻结 ticket 成为 stale。owner 释放后 host 置为停止：派发返回 stale、`poll_timers`/`due_timers`/`fire_timer` 返回 `HostError::Stopped`、未触发的计时器不再触发，`next_timeout` 返回 `None`。

窗口隐藏或最终关闭时，runtime 在节点仍存活时向 `ToastHost` 的稳定 lane 元素交付 `WindowHidden`/`WindowClosed`；窗口槽按显示顺序逆序关闭全部可见项、丢弃排队项并取消全部计时器。show 不会恢复这些条目，旧计时器也不能把它们带回。应用仍可显式调用 `window_hidden()`/`window_closed()` 供自定义宿主复用同一入口，但内建 `ToastHost` 不再需要应用手动转接。

关闭确认 Pending 不是隐藏或最终关闭：runtime 只停止该窗口 UI 来源参与聚合与执行，`ToastHost` 与行为都保留，队列状态与暂停标记不被冻结，只是到期不进入宿主计划；Deny 后仍未取消且已到期的工作下一 tick 执行一次。行为没有全局单例；两个挂载点之间不共享条目、标识或计时器。

## 实时区域

`ToastPoliteness` 只做语义投射：

| 礼貌级别 | 角色 | 播报 |
| --- | --- | --- |
| `Polite` | `status` | 等待读屏空闲；普通状态通知 |
| `Assertive` | `alert` | 立即播报；需要马上注意的通知 |

适配器在看到 `Open` 后把内容挂载为对应的语义元素，并在同一份提交里带上文本；渲染器的实时区域契约在新区域出现或文本变化时发出 `LiveRegionChanged`。空文本没有可播报内容；`Assertive` 不会被行为自动选择，由组件按通知性质声明。

## 测试与验证

| 层 | 位置 | 覆盖 |
| --- | --- | --- |
| 单元 | `crates/behavior/src/toast/` | 配置默认值、零容量钳制、优先级序、礼貌级别到角色、计时器标识映射 |
| 集成 | `crates/behavior/tests/toast/timers.rs` | 假时钟到期、零/饱和超时、悬停与焦点暂停、来源重叠、多次暂停、到期边界、过期事件 |
| 集成 | `crates/behavior/tests/toast/queue.rs` | 入队顺序、可见上限、晋升、显式关闭、计时器取消、关闭后再入队 |
| 集成 | `crates/behavior/tests/toast/priority.rs` | 优先级准入、驱逐选择、同优先级排队、晋升顺序、替换不重新准入 |
| 集成 | `crates/behavior/tests/toast/dedupe.rs` | `Ignore`/`Replace`、身份与目标保留、暂停中替换、排队项匹配 |
| 集成 | `crates/behavior/tests/toast/lifecycle.rs` | 窗口隐藏/关闭、逆序关闭、丢弃排队项、stale 事件、owner cleanup |
| 来源协议 | `crates/runtime/tests/schedule/main.rs` | 来源登记/冻结/执行、tick 预算、故障隔离、隐藏与待决关闭抑制 |
| 公共路径 | `crates/zenui/tests/ui/main.rs` | toast 经 facade `zenui::ui::behavior::toast` 可达 |
| 公共组件 | `crates/zenui/tests/ui/popover_toast.rs` | 键盘与延迟任务入口的计时、运行时到期 |
| 公共测试宿主 | `crates/sdk-tests/tests/test_host/popover_toast.rs` | WindowHidden/WindowClosed 关闭可见项、丢弃排队项并阻止 show 后复活 |
| 公共测试宿主 | `crates/sdk-tests/tests/test_host/popover_toast.rs` | 隐藏窗口抑制、show 后到期、悬停暂停与剩余时间 |

```sh,run
cargo test -p zenui-behavior --test toast --locked
cargo test -p zenui --test ui --locked
cargo run -p xtask --locked -- check-docs
```

## 组件适配

`zenui::ui::ToastHost` 与 `ToastQueue` 的组件契约（固定 lane、runtime 截止来源、实时区域身份、动作与关闭按钮）见[浮层组件](../reference/浮层组件.md)。组件不读系统时间，也没有应用 `advance`：测试与 headless 驱动推进 runtime 假时钟后调用 `Runtime::dispatch_tick`，原生宿主由唯一的 OS 截止定时器驱动同一入口。

## 相关文档

- [行为内核](行为内核.md)：显式状态机、类型化命令、注入时钟与 owner 生命周期。
- [弹层行为](弹层行为.md)：popup 栈、dismiss 原因矩阵、焦点恢复与受控 open。
- [ADR-0053](../adr/0053-behavior-kernel.md)：行为内核的决策与取舍。
- [焦点与作用域](../guide/焦点与作用域.md)：焦点进入/离开与模态作用域。
- [渲染场景](../guide/渲染场景.md#层叠与-overlay-层)：overlay 放置、层叠与 `ResolvedPlacement`。
- [测试架构](测试架构.md)：分层测试预算与执行规则。

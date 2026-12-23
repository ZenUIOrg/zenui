# roving focus 与 typeahead 行为

本页是行为层 roving focus 与 typeahead 状态机的 canonical home：组内唯一 tab stop、方向键/Home/End、循环与禁用跳过、remembered/preferred stop，以及 typeahead 累积、超时与重复字符循环。runtime 的确定性 `RovingFocus`/`Typeahead` 模型见[焦点与作用域](../guide/焦点与作用域.md)；状态机与命令契约见[行为内核](行为内核.md)。公共路径只有 facade 的 `zenui::ui::behavior::roving`，实现 crate 是 Tier 3 的 `zenui-behavior`。

## 定位与边界

- 行为是 headless 的：只依赖 runtime 的 roving 模型与内核命令，不链接 renderer、host 或平台 crate，也不渲染。
- 行为只拥有导航状态：成员列表、活动下标、首选下标、记忆策略与 typeahead 累积。选择语义属于[选择模型](选择模型.md)，视觉与 tab stop 属性属于组件适配器。
- 成员移动产生 `Command::Focus(target)`，`target` 来自新活动成员的 `RovingItem::target()`；适配器在事件/交付处理器中落地为 `ElementRef::focus`。模态作用域、背景 inert 与焦点恢复由 runtime 的焦点能力判定，行为不复制这些规则。
- 时间只经注入时钟：typeahead 的“现在”由适配器读取 `BehaviorHost::now()` 后放进 `RovingEvent::Text` 的 `now`；过渡不 sleep、不读系统时间。
- 成员顺序就是调用方的逻辑顺序。模型按下标保存活动位置，不按 target 或 label 猜测业务身份；重排后由适配器显式重新记忆。
- 行为不消费无法映射的键：交叉轴方向键、Escape、Enter、Tab、Space 与可打印字符的 keydown 都保持状态不变、不产生命令，由适配器交给其它行为。

## 配置

`RovingConfig` 在行为定义构造时固定；`SetPreferred` 事件只更新首选成员。

| 字段 | 语义 |
| --- | --- |
| `axis` | `Horizontal` 只接受左右键，`Vertical` 只接受上下键，`Both` 四个方向键沿同一逻辑顺序移动 |
| `direction` | `Ltr`/`Rtl`；只交换水平移动，垂直移动与 Home/End 不受影响 |
| `wrap` | 越过首尾是否循环；`false` 时在边界停住并保留当前活动成员 |
| `memory` | `Remembered` 记住最后活动成员；`Preferred` 总是首选成员 |
| `preferred` | 首选成员下标；越界按没有首选处理 |
| `typeahead_timeout` | 累积重置间隔，默认 500ms；零间隔让每次输入都重新开始 |

`RovingConfig::horizontal()`、`vertical()`、`both()` 都使用 LTR、循环、`Remembered` 与默认超时。`motion(key)` 是键绑定的唯一来源，适配器可用它判断一个按键是否属于本行为；边界不循环时状态不变，但 `motion` 仍返回意图，适配器不应以“状态是否变化”判断归属。

## 状态

| 状态 | 语义 |
| --- | --- |
| items | 有序成员：焦点命令目标、typeahead 显示文本、禁用标记 |
| focus | runtime `RovingFocus`：活动下标、首选下标与记忆策略 |
| typeahead | runtime `Typeahead`：累积查询与上次输入的注入时钟读数 |
| tab_stop | 由成员与 focus 按记忆策略解析出的组内唯一 tab stop；不单独存储，查询不改变活动成员 |

`tab_stop()` 的解析顺序是：可用的记住成员、可用的首选成员、第一个启用成员；所有成员禁用或列表为空时返回 `None`。活动成员可能因外部焦点或成员更新指向禁用项，tab stop 仍会跳过它。

## 不变量

1. 一个组只有一个 tab stop；非 tab stop 成员由组件声明 `tab-index={false}` 或 `"-1"`。
2. 方向移动跳过禁用成员，禁用成员不会成为 `First`/`Last`/循环的目标；外部焦点可以记录在禁用成员上，但 tab stop 解析仍跳过它。
3. `Remembered` 策略下活动成员优先；它被禁用时退回首选，再退回第一个启用成员。`Preferred` 策略下首选优先，忽略记住的成员。
4. typeahead 只匹配启用成员的前缀，大小写不敏感；重复字符按循环语义在匹配成员之间轮换。
5. 成员列表更新只按下标保留活动位置；越界时清除活动与越界首选。重排不按业务身份跟随。
6. 每次成功移动只产生一条 `Command::Focus`，目标是新活动成员的 `target`，不是 label。

## 过渡

`RovingEvent` 是封闭意图，`RovingBehavior::transition` 返回 `Transition`：

| 意图 | 行为 |
| --- | --- |
| `Key(key)` | 按配置映射为本轴移动；移动到新成员时产生 `Focus` 命令，边界不循环时保持状态 |
| `Text { text, now }` | 累积查询并移动到第一个匹配成员；没有匹配时保留累积；空文本或含控制字符的文本被忽略 |
| `Focus(index)` | 记忆外部焦点位置；不产生命令；下标越界时忽略 |
| `FocusLost` | 清空 typeahead 累积，保留记忆的活动成员 |
| `SetPreferred(preferred)` | 替换首选成员（`None` 表示没有首选）；下个 tab stop 解析立即使用它 |
| `ItemsChanged(items)` | 替换成员；活动下标越界时清除，首选越界时清除（之后增长不会自动恢复，可用 `SetPreferred` 重设） |

方向移动、外部焦点变化与失焦都会清空 typeahead 累积，避免一次新的交互接着旧查询。成员列表变化保留累积，下一次输入按新标签重新匹配。

## 键映射

| 轴 | LTR | RTL |
| --- | --- | --- |
| `Horizontal` | 左 = 上一个，右 = 下一个 | 左 = 下一个，右 = 上一个 |
| `Vertical` | 上 = 上一个，下 = 下一个 | 同 LTR |
| `Both` | 左右按 LTR，上下同垂直 | 左右按 RTL，上下同垂直 |

Home/End 在两个方向下都指向逻辑首尾。交叉轴键返回 `None`，不被行为消费。`RovingEvent::Key` 只携带逻辑键，不带修饰键快照；Ctrl/Alt/Meta 组合由适配器过滤，不进入导航。

成员因 Tab 进入、指针点击或程序化聚焦而获得焦点时，适配器发送 `Focus(index)` 记忆位置。没有记录活动成员时，下一个 `Next` 从第一个启用成员开始，`Previous` 从最后一个开始。

## typeahead

- 累积在超时（`>= typeahead_timeout`）后从当前输入重新开始；测试使用假时钟推进后构造下一段文本。
- 非重复查询从第一个成员开始匹配前缀；没有匹配时累积保留，便于继续细化。
- 查询全部由同一字符组成时（如连续按 `a`）不是拼接前缀，而是在以该字符开头的成员之间从当前成员之后循环，到末尾回绕。
- CJK 文本与其他 Unicode 文本按同样规则匹配前缀；IME 组合的 preedit 不进入行为，compositionend 提交后的文本作为一段 `Text` 进入。
- 可打印字符的 keydown（`Key::Character`）不映射为导航；适配器只把无 Ctrl/Alt/Meta 的已提交文本构造成 `Text`。

```rust,ignore
use zenui::ui::behavior::kernel::{BehaviorHost, Command, FakeClock};
use zenui::ui::behavior::roving::{RovingBehavior, RovingConfig, RovingEvent, RovingItem};
use zenui::view::Key;

let clock = FakeClock::new();
let mut host = BehaviorHost::<Command<&'static str>, _>::new(clock.clone());
let key = host
    .start(RovingBehavior::new(
        RovingConfig {
            preferred: Some(0),
            ..RovingConfig::horizontal()
        },
        [
            RovingItem::new("tab-a", "Alpha"),
            RovingItem::new("tab-b", "Beta"),
        ],
    ))
    .expect("start");

host.dispatch(&key, RovingEvent::Focus(0));
let report = host.dispatch(&key, RovingEvent::Key(Key::ArrowRight));
assert_eq!(report.commands(), &[Command::Focus("tab-b")]);

let report = host.dispatch(
    &key,
    RovingEvent::Text {
        text: "a".to_owned(),
        now: host.now(),
    },
);
assert_eq!(report.commands(), &[Command::Focus("tab-a")]);
```

## 集合纯函数与跨原语 `RovingScope`

对照 UI SDK 的 [`collection.ts`](https://github.com/vercel-labs/ui/blob/ae79760a20968c829485f14c938ff1e5659af02f/packages/core/src/foundation/focus/collection.ts) 与 [`roving-scope.ts`](https://github.com/vercel-labs/ui/blob/ae79760a20968c829485f14c938ff1e5659af02f/packages/core/src/foundation/focus/roving-scope.ts)，`zenui::ui::behavior::roving` 同时提供两块共享复用层：

- `roving::collection`：无状态纯函数，服务列表、切换按钮组、工具栏与二维网格/日历：
  - `step_for` / `radio_step`：按键与轴向（含 RTL）到 `CollectionStep` 的映射；
  - `roving_stop`：组内唯一 tab stop 的解析（可聚焦的 `remembered` -> 首个启用 `preferred` -> 首个启用 -> 首个可聚焦；与 `RovingBehavior::tab_stop()` 始终跳过禁用项不同，此处对齐 UI SDK 保持当前仍可聚焦的 `remembered` 成员）；
  - `field_keeps_key`：工具栏等复合容器内嵌文本字段何时保留光标键；
  - `move_index` / `move_grid`：一维与二维网格的边界截断/循环下标计算；
  - `in_order` / `scroll_to_show`：按文档序归整选中值与带前后留白的单轴最小滚动目标。
- `roving::scope::RovingScope`：按实例持有的跨原语焦点作用域（`Toolbar` 已直接基于它协调 `ToolbarItem::{Button, IconButton, ToggleButton}`，自定义复合焦点组亦可复用），支持带代际令牌的 `register`（返回 `RovingMemberGuard`）、`update_member`、注册前独占锁存的 `claim`、`focus`、`handle_key`、`set_disabled` 与选择性订阅 `follow(key, listener)`（纯 stop 移动时仅唤醒旧/新 stop 成员，组级禁用或成员元数据变更时通知全部关注者）。

## 测试与验证

| 层 | 位置 | 覆盖 |
| --- | --- | --- |
| 集成 | `crates/behavior/tests/roving/movement.rs` | 水平/垂直/双轴、RTL、Home/End、循环与边界、禁用矩阵、空组与全禁用 |
| 集成 | `crates/behavior/tests/roving/memory.rs` | remembered/preferred 优先级、禁用回退、首选更新、成员收缩与重排 |
| 集成 | `crates/behavior/tests/roving/typeahead.rs` | 累积、超时边界、自定义/零超时、重复字符循环、大小写、CJK 与注入时钟 |
| 集成 | `crates/behavior/tests/roving/focus.rs` | 焦点命令目标、外部焦点、失焦清空累积、成员变化后的 stop |
| 集成 | `crates/behavior/tests/roving/composition.rs` | 字符 keydown、非可打印键、IME 提交文本与控制字符 |
| 集成 | `crates/behavior/tests/roving/collection_scope.rs` | `collection` 纯函数（一维/二维移动、`roving_stop`、`field_keeps_key`、`in_order`、`scroll_to_show`）与跨原语 `RovingScope` 选择性订阅 |
| 单元 | `crates/runtime/src/roving.rs` | 首选成员更新与越界归一化 |
| 公共路径 | `crates/zenui/tests/ui/main.rs` | 行为经 facade `zenui::ui::behavior::roving` 可达 |

```sh,run
cargo test -p zenui-behavior --test roving --locked
cargo test -p zenui --test ui --locked
cargo run -p xtask --locked -- check-docs
```

## 相关文档

- [焦点与作用域](../guide/焦点与作用域.md)：runtime 的 roving/typeahead 确定性模型、焦点作用域与 active descendant。
- [行为内核](行为内核.md)：状态机、命令词表、注入时钟与 owner 生命周期。
- [选择与 listbox 模型](选择模型.md)：与 roving 活动位置独立的选择状态。
- [选项卡行为](选项卡行为.md)：以 roving 为导航的组合行为。
- [菜单导航行为](菜单导航行为.md)：每层一个 roving 组的菜单导航。
- [ADR-0050](../adr/0050-focus-scopes-and-roving-focus.md)：焦点作用域与 roving focus 的决策。
- [ADR-0053](../adr/0053-behavior-kernel.md)：行为内核的决策与取舍。
- [ARCHITECTURE](../../ARCHITECTURE.md)：分层、依赖边与模块地图。

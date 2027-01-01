# Sheet 与 Drawer

本页是 `Sheet` 与 `Drawer` 组件的 canonical 页面：公共路径、贴边方向与尺寸、打开状态与受控收敛、dismiss 矩阵、焦点、动效、UIA 映射与已知边界。共享的弹层状态机与关闭原因见[弹层行为](../internals/弹层行为.md)，焦点作用域与背景 inert 属于 B07，window 框架的放置几何见[渲染场景](../guide/渲染场景.md#锚点放置与-resolvedplacement)；本页只描述组件适配层。

公共路径是 facade 的 `zenui::ui`：

```rust,ignore
use zenui::ui::{
    Drawer, DrawerController, Sheet, SheetChangeHandler, SheetCloseHandler, SheetController,
    SheetOpen, SheetOptions, SheetSide,
};
```

组件是挂载单元：控制器在组件 setup 或窗口 factory 中创建，`Clone` 共享同一份状态。两个组件都渲染一个 `frame="window"` 的 overlay 根，铺满窗口客户区；模态背板（或非模态 dismiss 层）与贴边面板都是它的子树。打开/关闭阶段、dismiss 原因、唯一一次 `Close` 与受控提案来自 C05 弹层栈；模态面板的焦点陷阱与恢复来自 B07；进出场来自 B09。组件不实现第二套作用域，也不读取窗口几何。

## 组件

| 组件 | 模态 | 说明 |
| --- | --- | --- |
| `Sheet` | 始终模态 | 背板、焦点陷阱与背景 inert；控制器必须由默认模态的 `SheetOptions` 构造 |
| `Drawer` | 默认非模态，可显式模态 | 非模态没有背板，页面在面板之外保持可交互；`.modal(true)` 后与 `Sheet` 相同 |

```rust,ignore
let sheet = SheetController::new(
    SheetOptions::default()
        .side(SheetSide::End)
        .size(Length::em(22.0)),
)?;
view! {
    <Sheet
        title="Filters"
        description="Changes apply to the current view."
        controller={sheet.clone()}
    >
        <view class="flex-row justify-between gap-2">
            <button label="Cancel" on:click={move || sheet.close()}>"Cancel"</button>
            <button label="Apply" on:click={move || sheet.close()}>"Apply"</button>
        </view>
    </Sheet>
}
```

`title` 是必需的可访问名称来源，空白标题在挂载期拒绝；`description` 为空串时不渲染描述。框架以 `labelled-by` 指向标题、`described-by` 指向描述，因此 UIA 名称与 HelpText 来自这两段已提交文本。正文由位置 children 提供；动作按钮与普通内容一样放在正文里，组件不内置按钮。

`Drawer` 用 `SheetOptions::drawer` 构造非模态默认值：

```rust,ignore
let drawer = SheetController::new(
    SheetOptions::drawer()
        .side(SheetSide::Start)
        .size(Length::px(240.0)),
)?;
let trigger = element_ref();
let open = drawer.clone();
view! {
    <view>
        <button ref={trigger} label="Menu" on:click={move || open.open()}>"Menu"</button>
        <Drawer
            title="Navigation"
            description="The page stays interactive beside the drawer."
            controller={drawer.clone()}
            trigger={trigger}
        >
            <button label="Close" on:click={move || drawer.close()}>"Close"</button>
        </Drawer>
    </view>
}
```

`trigger` 是可选 prop：绑定到打开面板的那个控件的 `ElementRef`。给出它时面板按 dialog 语义工作，不给时是工具窗口。

## 贴边与尺寸

`SheetSide` 的取值与解析：

| 取值 | 解析 | 面板占满 |
| --- | --- | --- |
| `Start` | 行内起点；LTR 左、RTL 右 | 窗口高度 |
| `End`（默认） | 行内终点；LTR 右、RTL 左 | 窗口高度 |
| `Left` / `Right` | 物理左/右；不随方向翻转 | 窗口高度 |
| `Top` / `Bottom` | 物理上/下 | 窗口宽度 |

`SheetOptions::size(Length)` 是面板沿交叉轴的尺寸：左右向为宽、上下向为高，默认 24em。尺寸受窗口客户区的 100% 上限约束；`em` 在文本缩放之后解析。左右向面板固定高度并随窗口高度伸展；上下向面板固定高度并占满宽度。贴边方向只由已提交环境方向解析，组件不接收方向选项。

逻辑边用行布局与一个 `flex-1` 间隔实现，间隔声明 `hit-transparent`，因此背板或 dismiss 层仍能接收远离面板一侧的外点。窗口框架、背板与面板都是公开的 `overlay`/`view` 结构；面板根带 `slide-from`，进入时从贴边一侧滑入。

## 打开状态与受控

`SheetOpen` 决定打开状态来源：

- `Uncontrolled(initial)`：控制器持有本地 signal；首帧打开状态与弹层栈在构造时对齐，Escape、背板与程序化关闭都从第一帧起可用。
- `Controlled(Signal<bool>)` / `Computed(Memo<bool>)`：外部值是权威。用户意图先经 `on_open_change` 通知；父级写入 signal 后，runtime 在下一次宿主结算的独立观察 turn 把已提交值交给控制器，控制器再把弹层栈收敛到最终值。`controller.sync()` 只请求一次重新观察。
- `on_open_change`（`SheetChangeHandler`）接收 `(open: bool, details: ChangeDetails)`，在非受控提交与受控记录提案之前运行。非受控模式下 `details.cancel()` 阻止提交；受控模式下 `details.cancel()` 撤回本次提案（同一请求可以再次提出，父级直接写入 signal 仍然生效）。`details.reason()` 是 UI SDK `DrawerOpenChangeReason` 的子集（`Imperative`、`ClosePress`、`OutsidePress`、`EscapeKey` 与强制生命周期原因 `WindowHidden`/`WindowClosed`）；`details.source()` 经 `resolve_source` 从路由输入事实解析（背板与 dismiss 层按指针种类报告 `Mouse`/`Touch`/`Pen`，Escape 报告 `Keyboard`，控制器调用报告 `Programmatic`）。
- 生命周期原因（窗口隐藏/关闭、锚点失效、父层关闭）强制关闭受控项，记录旧打开期望已失效，并额外调用 `on_open_change(false, details)`；强制生命周期关闭不能被取消。父级保持旧 `true`、等值写入与被动观察不会复活面板；重开需要交付过 `false` 后的新 `true` 或一次新的显式打开意图。
- `on_close` 在每次提交关闭时调用一次，参数是唯一的关闭原因（`ChangeReason`：`Imperative`、`ClosePress`、`EscapeKey`、`OutsidePress` 或生命周期原因）。

打开与关闭只经 `SheetController::open`/`close`、面板内的动作按钮或受控父级写入。模态面板的关闭后焦点恢复依赖 B07 保存的打开前焦点身份；非模态面板的恢复目标是 `Drawer` 的 `trigger`。

## dismiss 矩阵

| 原因 | 组件来源 | Sheet | Drawer（非模态） | Drawer（模态） |
| --- | --- | --- | --- | --- |
| `EscapeKey` | 框架子树内的 keydown | 关闭 | 焦点在面板内时关闭 | 关闭 |
| `OutsidePress` | 背板或 dismiss 层的 `pointerdown` | 按 `outside_press_dismiss` 关闭，默认开 | 默认不渲染外点层；显式开启后关闭 | 关闭，默认开 |
| `ClosePress` | Close 部件与动作按钮按下 | 关闭 | 关闭 | 关闭 |
| `Imperative` | `controller.close()`、受控父级写入 `false` | 关闭 | 关闭 | 关闭 |
| `WindowHidden` / `WindowClosed` | runtime 生命周期事实经组件挂载的稳定窗口槽交付 | 关闭 | 关闭 | 关闭 |

`SheetOptions::outside_press_dismiss` 未显式设置时跟随模态：模态默认开，非模态默认关。非模态面板默认不渲染 dismiss 层，面板之外的页面继续接收指针输入；显式打开后渲染一个覆盖窗口的透明层，第一次外点按下被它消费并关闭面板，页面交互在打开期间被阻断（与 `Popover` 的 dismiss 层一致）。

Escape 只作用于焦点路径上的框架子树。模态面板的焦点被 B07 锁在作用域内；非模态面板在焦点位于页面其它位置时收不到 Escape，需要页面自行处理或先把焦点移入面板。嵌套组件（例如面板内的 `AlertDialog`）在焦点路径上更靠近按键目标，Escape 先关闭它们，再关闭面板。

## 焦点

- 模态面板打开时 B07 保存当前焦点，关闭后按保存的身份恢复；触发元素在打开前被卸载时只记录 stale 诊断，不回退到相邻元素。
- 模态面板的初始焦点是面板根（`tab-index=-1`）；Tab 进入正文中的第一个可聚焦控件。没有可聚焦内容时焦点仍停在面板上，Escape 仍有目标。
- 非模态面板没有焦点陷阱、没有背景 inert。给出 `trigger` 时，面板打开后焦点移到面板表面（`tab-index=-1`），Escape、返回、滑动、Close 部件按下与显式关闭后焦点回到 `trigger`；外点、指针离开、焦点离开、窗口失焦、锚点失效、父层关闭与窗口生命周期原因不恢复（判据见 `popup::event::close_restores_focus`）。不给 `trigger` 时面板是工具窗口：打开与关闭都不移动焦点，Tab 按整棵树的前序顺序经过页面与面板内容。
- 背景元素对指针命中、键盘、程序化激活、UIA 动作与窗口级滚动的 inert 只由 topmost 模态作用域产生；非模态面板不建立作用域。

## 动效与外观

框架声明 `transition-fast`：进入与退出由 B09 的 overlay 规则驱动。面板带 `slide-from`，进入时从贴边一侧滑入、退出时滑回该侧；标记子树以外的背板只淡入淡出，不随面板平移。减少动态时 `SceneEnv::with_reduced_motion(true)` 直接呈现最终状态，面板不再平移。`SheetOptions::enter_motion(false)` 与 `exit_motion(false)` 都关闭时不声明过渡。

面板背景、边框、阴影与背板颜色全部引用主题 token；组件不接受颜色字符串。非模态面板没有背板，贴边面板不使用圆角，内边距与标题/描述排版与 `Dialog` 一致。

## UIA

框架发布 `role="dialog"` 与显式的 `modal` 状态：模态为 `true`、非模态为 `false`。控制类型沿用 [渲染与平台](../internals/渲染与平台.md#uia-dialogmodalliveregionmenu-与-tooltip)：窗口内面板保持 `Pane`，`IsDialog=true`，`WindowPattern` 报告 `IsModal`/`IsTopmost`；出现与消失投递 `WindowOpened`/`WindowClosed`。名称来自标题、HelpText 来自描述；关闭的 overlay 子树不进入场景，因此关闭中的面板内容在退出动画结束前就已从辅助功能树移除。

非模态面板的框架矩形仍是窗口客户区；`hit-transparent` 只影响指针命中，不改变 UIA 边界、节点顺序或绘制。面板之外的页面节点在非模态面板打开时仍可被读屏与 UIA 激活。

## 已知边界

- 窗口框架按窗口客户区布局，面板的 UIA 边界因此是窗口客户区而不是面板矩形；面板矩形只参与布局与绘制。
- 非模态面板没有全局键盘监听；Escape 只在焦点位于面板子树内时关闭。
- 非模态面板显式开启外点关闭后，透明 dismiss 层会消费第一次外点按下并阻断页面交互；需要页面持续可交互时保持默认关闭。
- 面板高度或宽度超过窗口时按 100% 上限夹取；超出固定尺寸的内容由面板自身的滚动容器接管。
- 每个控制器只对应一个 `Sheet` 或 `Drawer`；组件卸载不改变控制器的打开状态。
- `Sheet` 拒绝非模态控制器；非模态用例使用 `Drawer`。
- `enter_motion` 与 `exit_motion` 在组件层共用同一个 `transition-*` 声明：只有两者都关闭时才不声明过渡，单项关闭不影响 renderer 的进入/退出绘制。

## 验证

| 层 | 位置 | 覆盖 |
| --- | --- | --- |
| 组件单元 | `crates/ui/src/sheet/tests.rs` | 选项默认、打开/关闭、模态/非模态语义、贴边 inset、逻辑行、Escape、背板策略、受控收敛、关闭原因、Sheet 拒绝非模态、`trigger` 的焦点进入与恢复 |
| 公共入口 | `crates/zenui/tests/ui/sheet.rs` | 只经 `zenui::ui` 与默认宏根挂载、打开与关闭 |
| 公共测试宿主 | `crates/sdk-tests/tests/test_host/sheet.rs` | 四边几何与 RTL 逻辑边、Tab 陷阱与焦点恢复、背景 inert、背板策略、嵌套 AlertDialog 的 Escape 顺序、非模态页面交互与无陷阱、显式外点层、进出场与 reduced motion、UIA Pane/IsDialog/HelpText 与隐藏内容 |
| 场景 | `crates/render/tests/scene/motion.rs`、`crates/render/tests/scene/overlay.rs` | `slide-from` 的进入平移、逻辑边方向、reduced motion、`hit-transparent` 的穿透与子元素命中 |
| gallery | `crates/gallery/src/pages/panels.rs`、`crates/gallery/goldens/panels.golden` | 打开的 Sheet 与 Drawer 单元与确定性绘制记录 |

```sh,run
cargo test -p zenui-ui --locked
cargo test -p zenui --test ui --locked
cargo test -p zenui-sdk-tests --test test_host --locked -- --test-threads=1
cargo test -p zenui-gallery --locked
cargo test -p zenui-render --test scene --locked
```

## 相关文档

- [弹层行为](../internals/弹层行为.md)：popup 栈、dismiss 原因优先级、焦点恢复与受控提案。
- [焦点与作用域](../guide/焦点与作用域.md)：模态作用域、背景 inert、焦点恢复与 topmost。
- [对话框组件](对话框组件.md)：共享的窗口框架与模态背板适配。
- [动效与绘制效果](动效与绘制效果.md)：`slide-from`、overlay 进出场与 reduced motion。
- [方向与 RTL](方向与RTL.md)：逻辑边与物理边的解析。
- [Gallery 与黄金回归](../internals/gallery与黄金回归.md)：panels 页面的矩阵单元与黄金更新。

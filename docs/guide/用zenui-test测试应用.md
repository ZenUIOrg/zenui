# 用 zenui-test 测试应用

`zenui-test` 是公共测试宿主：它驱动应用使用的同一个 `Runtime`，注入输入、结算窗口与会话请求，并从已提交快照生成结构投影、场景摘要与辅助功能树。它不创建 HWND、不加载 COM，也不初始化 GPU，因此能在无桌面 CI 中运行。它还提供 framework-free 的部件挂载、浏览器级按键序列、输入结算与读屏播报观测，以及按 WAI-ARIA APG 的 pattern 校验。

真实 Windows 宿主的行为由 `zenui-platform-tests` 验证；两者不互相替代。

## 添加依赖

```toml
[dev-dependencies]
zenui-test = { git = "https://github.com/ZenUIOrg/zenui" }
```

`zenui-test` 的正常依赖是 `zenui` facade、`zenui-render` 与 `zenui-host`；它不启用 runtime 的 `test-support` feature。

## 测试窗口

```rust,ignore
use zenui::prelude::*;
use zenui_test::TestApp;

#[test]
fn a_click_updates_the_window() -> Result<(), zenui_test::TestError> {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            let count = signal(0);
            view! {
                <view>
                    <text aria:label="Count">{move || count.get().to_string()}</text>
                    <button aria:label="Increment" on:click={move |_| count.set(count.get() + 1)}>
                        "Add"
                    </button>
                </view>
            }
        })?;
        Ok(())
    })?;

    let window = app.show("main")?;
    let mut win = app.window(window)?;
    assert_eq!(win.text("Count")?, "0");
    win.click("Increment")?;
    assert_eq!(win.text("Count")?, "1");
    Ok(())
}
```

`TestWindow` 按 `label`（旧名 `aria:label`）在**该棵树内**查找；同名标签在同一棵树中出现多次时返回 `LookupError::Ambiguous`，不会静默取第一个。重复标签确实需要时用 `win.nodes(label)?` 读取全部匹配。

`TestWindow::hide()` / `show()` 模拟原生窗口被隐藏与重新显示：activation、树、焦点与本地编辑状态保留，隐藏期间不接收输入、不发布呈现，也不执行该窗口的组件截止来源；show 后未取消且已到期的工作在下一次 tick 执行一次。

## 注入输入

- `click(label)`：完整路由（closest-wins），返回 `TurnReport`。
- `click_at(x, y)`：用当前场景做命中测试，再派发 pointerdown + press + pointerup；click 由 runtime 合成，坐标是逻辑像素。
- `pointer_down(x, y)` / `pointer_move(x, y)` / `pointer_up(x, y)` / `pointer_cancel(x, y)` / `pointer_leave(x, y)`：鼠标指针注入；命中路径由当前场景计算，没有命中时路径为空。
- `pointer_down_as(pointer_type, pointer_id, x, y)` 等：指定 `PointerType::Mouse`/`Pen`/`Touch` 与指针 id，验证多指或笔输入；同一 id 的 down→up 共享捕获序列。
- `wheel(x, y, delta_y)`：在逻辑坐标处派发滚轮事件，`delta_y` 以滚轮齿计；等价于 `wheel_delta(x, y, 0.0, delta_y, Modifiers::default())`。
- `wheel_delta(x, y, delta_x, delta_y, modifiers)`：带水平增量与修饰键的滚轮；水平滚轮与 Shift+滚轮使用这个入口。`DataGrid` 的列窗口推进就读取 `delta_x` 或 Shift 下的 `delta_y`。
- `type_text(label, text)`：向文本输入插入一段文本，每次调用恰好一次 `on:input`。
- `select(label, start, end)`：设置字符 selection，不派发事件。
- `key(key, modifiers)`：发给当前焦点节点；窗口没有焦点时发给窗口根。
- `keys(&["Tab", "Enter"])`：按名称依次发送按键序列，见[部件挂载、按键序列与结算观测](#部件挂载按键序列与结算观测)。
- `focus(label)`、`copy()`、`cut()`、`paste()`、`command(id, source)`。
- `advance_time(delta)` / `set_time(now)`：推进或设置 runtime 假时钟，不自动结算；随后调用 `tick()`。
- `tick()`：调用 `Runtime::dispatch_tick` 并结算窗口/会话请求。`TestWindow` 与 `TestApp` 都提供同一入口；toast、长按与应用延迟任务都经它到期。
- `settle()`：结算窗口/会话/滚动请求，并在有界循环中驱动受控观察、场景构建与锚点事实；返回 `SettleReport`，保留每轮观察与每个事实目标的 `TurnReport`、轮数与 `changed`。`errors()`/`is_ok()` 让事实处理器错误可见；`settle_checked()` 把非空错误映射为 `TestError::Report`，点击、键事件与关闭等内部入口使用它，因此错误不会在下一次调用前被静默丢弃。
- `scroll_offset()`：当前测试宿主持有的窗口根滚动偏移。
- `scroll_to(offset)` / `scroll_container_to(node, offset)`：把窗口根或某个元素滚动容器移到给定呈现偏移；按当前场景夹取后批量更新行窗口。目标不是滚动容器时返回 `TestError::NotScrollContainer`。

`wheel` 与 `key` 只派发 runtime 的 typed 事件，不模拟宿主的默认滚动动作；滚轮链、键盘翻页与滚动条拖动在 `zenui-windows` 的容器级测试中覆盖。

每个产生 turn 的注入在返回前结算窗口请求、会话请求与元素引用排队的滚动请求；滚动请求按场景的逐容器显露计算（`scroll_offsets_to_reveal_within`）更新窗口根与元素容器的偏移，读取方法不会推进 turn。处理器里的 `ElementRef::focus` / `blur` 与真实宿主一样在 turn 收尾结算。任务交付与文件对话框保持显式：

```rust,ignore
for request in app.take_file_dialog_requests() {
    app.complete_file_dialog(request, FileDialogOutcome::Cancelled)?;
}
let report = app.settle_tasks()?;
```

## 结构、场景与辅助功能

```rust,ignore
let tree = win.tree()?;                 // 无 NodeId 的结构投影
let summary = win.scene_summary()?;     // 四分之一逻辑像素的几何
let a11y = win.a11y()?;                 // 平台中立辅助功能树

assert!(tree.roots.iter().any(|node| node.text == "hello"));
assert_eq!(a11y.root().name(), "main");
assert!(a11y.find_name("Increment").is_some());
```

`TestTree` 的 `path` 是稳定的结构路径（文本节点以 `/#text` 结尾）；黄金断言使用路径而不是 `NodeId`。`SceneSummary::to_text()` 输出确定性行文本，量化为四分之一像素，不含字体度量、颜色或指针地址。

## 无窗口根树

```rust,ignore
let mut app = TestApp::new();
app.mount_headless(|| view! { <text>"hello"</text> })?;
let mut root = app.root();
assert_eq!(root.tree()?.roots[0].text, "hello");
```

headless 根树与窗口不能同时挂载；这是 runtime 的既有约束，测试宿主不绕过它。

## 部件挂载、按键序列与结算观测

部件组件只交出 `PartContext`、自身不产出元素时，用 `mount_part` 把部件和渲染它的元素一起挂到 headless 根树：

```rust,ignore
#[component]
fn NamelessCheckbox(render: PartRenderer) -> MountResult<MountPlan> {
    let part = PartContext::new()
        .attr(data_attr(DataKey::Slot, "nameless-checkbox"))
        .attr(semantic_role(Role::Checkbox));
    render.render(part)
}

app.mount_part(
    |render| NamelessCheckbox::builder().render(render).mount(),
    |part: PartContext| {
        let node = styled_element(
            "view",
            vec![on_focus(|_: &mut FocusEvent| {}), on_keydown(|_: &mut KeyEvent| {})],
            ClassList::from_vec(Vec::new()),
            Vec::new(),
            Vec::new(),
        );
        Ok(MountPlan::new(vec![part.apply_to(node)?]))
    },
)?;
```

`keys` 按名称依次发送按键：`Tab`、`Shift+Tab`、`Space`、`Enter`、`Escape`、四个方向键、`Home`、`End`、`PageUp`、`PageDown`，或单个字符。名称不在其中时返回 `TestError::UnknownKey`，不发送任何输入。

`record_interactions()` 之后的每次输入都会留下一条记录：`settled()` 按顺序给出每次输入的名称、它是否推进了已提交帧、收敛轮数与 revision；`announced()` 给出 `status` 与 `alert` 实时区域在这段时间里的文本变化与优先级。两者读的是测试宿主观察到的同一份已提交状态，不模拟读屏软件。

## APG pattern 校验

`zenui_test::apg` 按 WAI-ARIA APG 校验挂载结果：它读已提交呈现与辅助功能树——键盘与读屏用户实际遇到的那份最终元素——检查角色、可访问名称、状态、关系、tab stop 与键盘接口。校验不读部件内部结构；元素带 `data-slot` 时，失败信息按槽位指出是哪个部件缺了哪条契约。

```rust,ignore
use zenui_test::apg::{self, Pattern};

apg::check_pattern(&mut win, Pattern::Listbox)?;   // 校验一个 pattern
let roots = apg::check_patterns(&mut win)?;        // 扫描整棵树
```

- `Pattern`：checkbox、switch、slider、disclosure、accordion、listbox、tabs、radio group、toolbar、tree view、menu、dialog (modal)、alert dialog、combobox。
- `check_patterns` 的 pattern 由元素角色决定，组件不登记自己属于哪个 pattern。弹层里的根先于弹层本身校验；轮到某个根时它已经不可见就跳过。组合框的弹层列表归组合框；手风琴由包含展开按钮的 heading 识别，否则显式调用 `check_pattern`。
- 校验会按键并改变已提交状态，结束时把能恢复的焦点与状态放回去。弹层必须先打开：关闭的 overlay 不在辅助功能树里。
- 违反契约时返回 `PatternError::Problems`，`Display` 逐条列出 `[pattern] 元素: 缺失的契约`；宿主入口失败返回 `PatternError::Harness`。

公共组件面的目录在 `crates/conformance/tests/public_sdk/apg.rs`：每个带 pattern 角色的公共组件一个最小挂载，已知偏差按 issue 钉住。校验为什么这样归属见 [ADR-0071](../adr/0071-apg-pattern-validation.md)。

## 与真实宿主迁移

`TestApp::with_runtime` 接收已有 `Runtime`，`into_runtime` 把它交回真实 `Host`。测试宿主不复制应用模型，也不要求测试改写组件树。

## 不承诺的能力

- 没有真实 OS 定时器或帧调度：`TestApp` 默认用 runtime 假时钟，时间只在 `advance_time`/`set_time` 后前进；组件截止必须显式 `tick`。任务仍使用真实 worker，`settle_tasks` 阻塞到批次完成，且不会启动等待中的 `Scheduled` 任务。
- 不模拟 device loss、COM、UIA provider、真实 IME 或像素帧；`hide()`/`show()` 只改运行时可见性，不创建或隐藏 HWND。
- 可见窗口的 DPI、OLE 拖放与 Narrator 仍由 `zenui-platform-tests` 或人工验收覆盖。
- APG 校验只证明测试宿主上最终元素的契约；真实读屏软件、UIA provider 与可见窗口不在其中。

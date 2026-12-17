//! 节点级上下文菜单的原生宿主集成。
//!
//! 覆盖鼠标命中、键盘焦点锚点、窗口级回退、最近的处理器、目标生命周期、
//! presenter panic containment 与多窗口归属。隐藏宿主不安装原生弹窗，用例
//! 注入 fake presenter；模块与 `menu_tray_dialog` 的窗口级用例分开。

use super::support::*;
use super::*;

fn row_menu() -> MenuSpec {
    MenuSpec::new()
        .command("row.open", "Open")
        .command("row.delete", "Delete")
}

fn cell_menu() -> MenuSpec {
    MenuSpec::new().command("cell.open", "Open cell")
}

fn button_menu() -> MenuSpec {
    MenuSpec::new().command("row.activate", "Activate")
}

fn window_menu() -> MenuSpec {
    MenuSpec::new().command("edit.copy", "Copy")
}

/// 一次 fake 节点菜单打开收到的请求快照。
#[derive(Clone, Debug, PartialEq)]
struct NodeMenuRecord {
    window: WindowCtx,
    target: Option<NodeId>,
    point: (i32, i32),
    menu: MenuSpec,
}

/// 在“弹窗期间”重入窗口过程的动作。
type DuringShow = Box<dyn FnMut(HWND, &MenuSpec)>;

/// 一次应用级命令记录：id、来源、目标窗口与可选节点目标。
type Run = (
    &'static str,
    CommandSource,
    Option<WindowCtx>,
    Option<NodeId>,
);

type Runs = Rc<RefCell<Vec<Run>>>;

/// 记录请求并返回固定命令的节点菜单 presenter。
struct FakeNodeMenuPresenter {
    records: Rc<RefCell<Vec<NodeMenuRecord>>>,
    result: Option<&'static str>,
    panic_first: Rc<Cell<bool>>,
    during_show: Option<DuringShow>,
}

impl ContextMenuPresenter for FakeNodeMenuPresenter {
    fn show(&mut self, request: ContextMenuRequest) -> Result<Option<&'static str>, ProviderError> {
        if self.panic_first.replace(false) {
            panic!("the fake node context menu presenter failed");
        }
        let anchor = to_hwnd(request.anchor());
        self.records.borrow_mut().push(NodeMenuRecord {
            window: request.window(),
            target: request.target(),
            point: request.point(),
            menu: request.menu().clone(),
        });
        if let Some(action) = self.during_show.as_mut() {
            action(anchor, request.menu());
        }
        Ok(self.result)
    }
}

/// 多窗口用例的共享应用级命令记录。
type WindowCommandRuns = Rc<RefCell<Vec<(Option<WindowCtx>, Option<NodeId>)>>>;

struct NodeMenuHarness {
    host: Host,
    records: Rc<RefCell<Vec<NodeMenuRecord>>>,
    runs: Runs,
}

fn install_presenter(
    host: &mut Host,
    records: Rc<RefCell<Vec<NodeMenuRecord>>>,
    result: Option<&'static str>,
    panic_first: bool,
    during_show: Option<DuringShow>,
) {
    host.set_context_menu_presenter(FakeNodeMenuPresenter {
        records,
        result,
        panic_first: Rc::new(Cell::new(panic_first)),
        during_show,
    });
}

/// 动态菜单项通常没有目录声明，按 ADR-0043 由应用级处理器承接。
fn register_app_commands(runtime: &mut Runtime, runs: Runs) {
    for id in [
        "row.open",
        "row.delete",
        "cell.open",
        "row.activate",
        "edit.copy",
    ] {
        let handler_runs = runs.clone();
        runtime
            .on_app_command(id, move |event| {
                handler_runs.borrow_mut().push((
                    id,
                    event.source(),
                    event.window(),
                    event.target(),
                ));
            })
            .expect("register the node menu app command");
    }
}

/// 行、嵌套单元格与按钮各自请求菜单；窗口级回退与菜单栏命令同时存在。
fn node_menu_host(
    result: Option<&'static str>,
    during_show: Option<DuringShow>,
    panic_first: bool,
) -> NodeMenuHarness {
    let runs: Runs = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    register_app_commands(&mut runtime, runs.clone());
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                let open = signal(true);
                window
                    .on_command("edit.remove", move |_| open.set(false))
                    .expect("register edit.remove");
                view! {
                    <view aria:label="shell" style:height={once(px(400.0))}>
                        <Show when={open}>
                            <view
                                aria:label="row"
                                on:contextmenu={move |event: &mut ContextMenuEvent| {
                                    window
                                        .show_context_menu(event.target(), row_menu())
                                        .expect("queue the row menu");
                                }}
                            >
                                <text aria:label="row-text">"Row"</text>
                                <view
                                    aria:label="cell"
                                    on:contextmenu={move |event: &mut ContextMenuEvent| {
                                        window
                                            .show_context_menu(event.target(), cell_menu())
                                            .expect("queue the cell menu");
                                    }}
                                >
                                    <text aria:label="cell-text">"Cell"</text>
                                </view>
                                <text-input aria:label="note" />
                            </view>
                        </Show>
                        <button
                            aria:label="action"
                            on:contextmenu={move |event: &mut ContextMenuEvent| {
                                window
                                    .show_context_menu(event.target(), button_menu())
                                    .expect("queue the button menu");
                            }}
                        >"Action"</button>
                    </view>
                }
            })?;
            catalog.menu(MAIN, MenuSpec::new().command("edit.remove", "Remove"))?;
            catalog.context_menu(MAIN, window_menu())?;
            Ok(())
        })
        .expect("declare the node menu host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the node menu host");
    host.render().expect("render the node menu host");
    let records = Rc::new(RefCell::new(Vec::new()));
    install_presenter(&mut host, records.clone(), result, panic_first, during_show);
    NodeMenuHarness {
        host,
        records,
        runs,
    }
}

/// 行处理器消费事件但不请求菜单；窗口级回退必须被抑制。
fn consuming_row_host() -> NodeMenuHarness {
    let runs: Runs = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    register_app_commands(&mut runtime, runs.clone());
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                view! {
                    <view>
                        <view
                            aria:label="row"
                            on:contextmenu={move |event: &mut ContextMenuEvent| event.consume()}
                        >
                            <text aria:label="row-text">"Row"</text>
                        </view>
                    </view>
                }
            })?;
            catalog.context_menu(MAIN, window_menu())?;
            Ok(())
        })
        .expect("declare the consuming host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the consuming host");
    host.render().expect("render the consuming host");
    let records = Rc::new(RefCell::new(Vec::new()));
    install_presenter(&mut host, records.clone(), None, false, None);
    NodeMenuHarness {
        host,
        records,
        runs,
    }
}

/// 捕获阶段的消费停止路由：行处理器与回退菜单都不运行。
fn capture_consuming_host() -> NodeMenuHarness {
    let runs: Runs = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    register_app_commands(&mut runtime, runs.clone());
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                view! {
                    <view
                        aria:label="shell"
                        on:contextmenu_capture={move |event: &mut ContextMenuEvent| event.consume()}
                    >
                        <view
                            aria:label="row"
                            on:contextmenu={move |event: &mut ContextMenuEvent| {
                                window
                                    .show_context_menu(event.target(), row_menu())
                                    .expect("queue the row menu");
                            }}
                        >
                            <text aria:label="row-text">"Row"</text>
                        </view>
                    </view>
                }
            })?;
            catalog.context_menu(MAIN, window_menu())?;
            Ok(())
        })
        .expect("declare the capture host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the capture host");
    host.render().expect("render the capture host");
    let records = Rc::new(RefCell::new(Vec::new()));
    install_presenter(&mut host, records.clone(), Some("row.open"), false, None);
    NodeMenuHarness {
        host,
        records,
        runs,
    }
}

fn node_for(host: &Host, key: &'static str, label: &str) -> NodeId {
    let ctx = host.windows[key].ctx;
    host.runtime
        .presentation_of(ctx)
        .expect("window snapshot")
        .find_label(label)
        .expect("labelled element")
        .id()
}

fn scene_for<'a>(host: &'a Host, key: &'static str) -> &'a Scene {
    host.scene(key).expect("a rendered scene")
}

/// 客户区中心的屏幕物理坐标；窗口级回退的键盘锚点。
fn client_center(hwnd: HWND) -> (i32, i32) {
    let mut rect = RECT::default();
    // 安全：rect 是本地输出缓冲；hwnd 由宿主持有。
    unsafe { GetClientRect(hwnd, &mut rect) }.expect("client rect");
    let mut point = POINT {
        x: (rect.right - rect.left) / 2,
        y: (rect.bottom - rect.top) / 2,
    };
    // 安全：point 是本地值；hwnd 由宿主持有。
    assert!(
        unsafe { ClientToScreen(hwnd, &mut point) }.as_bool(),
        "client to screen"
    );
    (point.x, point.y)
}

fn to_screen(host: &Host, key: &'static str, point: &mut POINT) -> (i32, i32) {
    let hwnd = host.hwnd(key).expect("a live window");
    // 安全：hwnd 由宿主持有；point 是本地值。
    assert!(
        unsafe { ClientToScreen(hwnd, point) }.as_bool(),
        "client to screen"
    );
    (point.x, point.y)
}

/// 标签元素中心的屏幕物理坐标。
fn label_center_screen(host: &Host, key: &'static str, label: &str) -> (i32, i32) {
    let node = node_for(host, key, label);
    let scene = scene_for(host, key);
    let rect = scene.node(node).expect("element").rect();
    let scale = scene.viewport().scale();
    let mut point = POINT {
        x: ((rect.x + rect.width / 2.0) * scale).round() as i32,
        y: ((rect.y + rect.height / 2.0) * scale).round() as i32,
    };
    to_screen(host, key, &mut point)
}

/// 元素边框左下角的屏幕物理坐标；键盘调用没有 caret 时的锚点。
fn label_anchor_screen(host: &Host, key: &'static str, label: &str) -> (i32, i32) {
    let node = node_for(host, key, label);
    let scene = scene_for(host, key);
    let rect = scene.node(node).expect("element").rect();
    let scale = scene.viewport().scale();
    let mut point = POINT {
        x: (rect.x * scale).round() as i32,
        y: (rect.bottom() * scale).round() as i32,
    };
    to_screen(host, key, &mut point)
}

/// caret 左下角的屏幕物理坐标；键盘调用聚焦文本输入时的锚点。
fn caret_anchor_screen(host: &Host, key: &'static str, label: &str) -> (i32, i32) {
    let node = node_for(host, key, label);
    let scene = scene_for(host, key);
    let caret = scene.caret(node).expect("a visible caret");
    let scale = scene.viewport().scale();
    let mut point = POINT {
        x: (caret.x * scale).round() as i32,
        y: (caret.bottom() * scale).round() as i32,
    };
    to_screen(host, key, &mut point)
}

/// 视口右缘之外的点：场景没有节点覆盖，用于没有命中目标的回退路径。
fn off_viewport_screen(host: &Host, key: &'static str) -> (i32, i32) {
    let scene = scene_for(host, key);
    let scale = scene.viewport().scale();
    let mut point = POINT {
        x: ((scene.viewport().width() + 8.0) * scale).round() as i32,
        y: (8.0 * scale).round() as i32,
    };
    to_screen(host, key, &mut point)
}

/// 同步派发 `WM_CONTEXTMENU`；`None` 是键盘调用的 (-1,-1)。
fn send_context_menu(
    host: &mut Host,
    key: &'static str,
    point: Option<(i32, i32)>,
) -> Option<HostError> {
    let hwnd = host.hwnd(key).expect("a live window");
    let (x, y) = point.unwrap_or((-1, -1));
    let lparam = LPARAM((((y as u16 as u32) << 16) | (x as u16 as u32)) as isize);
    {
        let _pointer = HostPointer::install(host as *mut Host);
        // 安全：SendMessageW 在调用线程同步派发；调用期间不使用 host。
        unsafe {
            SendMessageW(hwnd, WM_CONTEXTMENU, Some(WPARAM(0)), Some(lparam));
        }
    }
    host.sync_windows().expect("sync windows");
    if std::mem::take(&mut host.focus_after_sync) {
        host.focus_native_focused_window()
            .expect("focus the active window");
    }
    host.repaint_changed_windows().expect("repaint");
    host.deferred_error.take()
}

#[test]
fn a_mouse_right_click_on_a_row_opens_the_row_menu_with_target_and_anchor() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("row.open"), None, false);
    let target = node_for(&host, MAIN, "row-text");
    let point = label_center_screen(&host, MAIN, "row-text");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 1, "one right-click opens one menu");
    assert_eq!(records[0].window, host.windows[MAIN].ctx);
    assert_eq!(
        records[0].target,
        Some(target),
        "the topmost hit node is the command target"
    );
    assert_eq!(
        records[0].point, point,
        "the popup opens at the click point"
    );
    assert_eq!(records[0].menu, row_menu());
    drop(records);

    let runs = runs.borrow();
    assert_eq!(
        runs.len(),
        1,
        "the selected command dispatches exactly once"
    );
    assert_eq!(runs[0].0, "row.open");
    assert_eq!(runs[0].1, CommandSource::ContextMenu);
    assert_eq!(
        runs[0].3,
        Some(target),
        "the command event carries the node target"
    );
    assert_eq!(
        runs[0].2,
        Some(host.windows[MAIN].ctx),
        "the app-level handler still sees the originating window"
    );
}

#[test]
fn a_mouse_right_click_on_a_button_opens_the_button_menu() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("row.activate"), None, false);
    let target = node_for(&host, MAIN, "action");
    let point = label_center_screen(&host, MAIN, "action");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    assert_eq!(records.borrow().len(), 1);
    assert_eq!(records.borrow()[0].target, Some(target));
    assert_eq!(records.borrow()[0].menu, button_menu());
    assert_eq!(runs.borrow().len(), 1);
    assert_eq!(runs.borrow()[0].0, "row.activate");
    assert_eq!(runs.borrow()[0].3, Some(target));
}

#[test]
fn the_nearest_context_menu_handler_wins_over_its_ancestor() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("cell.open"), None, false);
    let target = node_for(&host, MAIN, "cell-text");
    let point = label_center_screen(&host, MAIN, "cell-text");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].menu,
        cell_menu(),
        "the nested cell handler runs instead of the row handler"
    );
    assert_eq!(records[0].target, Some(target));
    drop(records);
    assert_eq!(runs.borrow().len(), 1);
    assert_eq!(runs.borrow()[0].0, "cell.open");
}

#[test]
fn a_node_without_a_handler_keeps_the_window_level_fallback() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("edit.copy"), None, false);
    // shell 没有任何 contextmenu 处理器：事件未消费，目录声明仍可回退。
    let point = label_center_screen(&host, MAIN, "shell");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].menu, window_menu());
    assert_eq!(
        records[0].target, None,
        "the fallback declaration has no node target"
    );
    assert_eq!(records[0].point, point);
    drop(records);
    assert_eq!(runs.borrow().len(), 1);
    assert_eq!(runs.borrow()[0].0, "edit.copy");
    assert_eq!(runs.borrow()[0].3, None);
}

#[test]
fn a_right_click_without_a_hit_keeps_the_window_level_fallback() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("edit.copy"), None, false);
    // 视口之外没有节点覆盖：不派发节点事件，窗口级声明仍可回退。
    let point = off_viewport_screen(&host, MAIN);

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    assert_eq!(records.borrow().len(), 1);
    assert_eq!(records.borrow()[0].menu, window_menu());
    assert_eq!(records.borrow()[0].target, None);
    assert_eq!(records.borrow()[0].point, point);
    assert_eq!(runs.borrow().len(), 1);
    assert_eq!(runs.borrow()[0].0, "edit.copy");
}

#[test]
fn a_consuming_handler_without_a_request_suppresses_both_menus() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = consuming_row_host();
    let point = label_center_screen(&host, MAIN, "row-text");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    assert!(
        records.borrow().is_empty(),
        "consume without a request opens no menu"
    );
    assert!(runs.borrow().is_empty(), "no command runs");
}

#[test]
fn a_capture_handler_consume_stops_the_row_handler_and_the_fallback() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = capture_consuming_host();
    let point = label_center_screen(&host, MAIN, "row-text");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    assert!(
        records.borrow().is_empty(),
        "capture consume stops the normal handler and the fallback"
    );
    assert!(runs.borrow().is_empty());
}

#[test]
fn keyboard_context_menu_anchors_at_the_focused_input_caret() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("row.open"), None, false);
    let target = node_for(&host, MAIN, "note");
    host.runtime.focus_node(target).expect("focus the input");
    host.render().expect("render the focused input");
    let anchor = caret_anchor_screen(&host, MAIN, "note");

    assert!(send_context_menu(&mut host, MAIN, None).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 1, "the keyboard invocation opens one menu");
    assert_eq!(
        records[0].target,
        Some(target),
        "the focused node is the target"
    );
    assert_eq!(
        records[0].point, anchor,
        "the menu opens at the target caret, not the client center"
    );
    assert_eq!(records[0].menu, row_menu());
    drop(records);
    assert_eq!(runs.borrow().len(), 1);
    assert_eq!(runs.borrow()[0].3, Some(target));
}

#[test]
fn keyboard_context_menu_anchors_at_the_focused_button_rect() {
    let NodeMenuHarness {
        mut host, records, ..
    } = node_menu_host(Some("row.activate"), None, false);
    let target = node_for(&host, MAIN, "action");
    host.runtime.focus_node(target).expect("focus the button");
    host.render().expect("render the focused button");
    let anchor = label_anchor_screen(&host, MAIN, "action");

    assert!(send_context_menu(&mut host, MAIN, None).is_none());

    assert_eq!(records.borrow().len(), 1);
    assert_eq!(records.borrow()[0].target, Some(target));
    assert_eq!(records.borrow()[0].menu, button_menu());
    assert_eq!(records.borrow()[0].point, anchor);
}

#[test]
fn keyboard_without_focus_keeps_the_window_level_fallback_at_the_client_center() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("edit.copy"), None, false);
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let center = client_center(hwnd);

    assert!(send_context_menu(&mut host, MAIN, None).is_none());

    assert_eq!(records.borrow().len(), 1);
    assert_eq!(records.borrow()[0].menu, window_menu());
    assert_eq!(records.borrow()[0].target, None);
    assert_eq!(
        records.borrow()[0].point,
        center,
        "the no-focus keyboard fallback keeps the client center"
    );
    assert_eq!(runs.borrow().len(), 1);
    assert_eq!(runs.borrow()[0].0, "edit.copy");
}

#[test]
fn deleting_the_target_row_during_the_menu_drops_the_command() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(
        Some("row.open"),
        Some(Box::new(|hwnd, _| {
            // 弹窗期间同一条消息循环重入窗口过程：菜单栏命令卸载目标行。
            // 安全：hwnd 由宿主持有；SendMessageW 在本线程同步派发。
            unsafe {
                SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(1)), Some(LPARAM(0)));
            }
        })),
        false,
    );

    let point = label_center_screen(&host, MAIN, "row-text");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    assert_eq!(
        records.borrow().len(),
        1,
        "the menu still opened for the row"
    );
    assert_eq!(
        runs.borrow().len(),
        0,
        "a command selected for an unmounted target is dropped silently"
    );
    assert!(
        host.runtime.presentation_of(host.windows[MAIN].ctx).is_ok(),
        "the window survives the dropped selection"
    );
}

#[test]
fn closing_the_owner_during_a_node_menu_drops_the_selection() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(
        Some("row.open"),
        Some(Box::new(|hwnd, _| {
            // 弹窗期间用户关闭 owner：同步派发 WM_CLOSE 重入窗口过程。
            // 安全：hwnd 由宿主持有；SendMessageW 在本线程同步派发。
            unsafe {
                SendMessageW(hwnd, WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
            }
        })),
        false,
    );

    let point = label_center_screen(&host, MAIN, "row-text");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    assert_eq!(records.borrow().len(), 1);
    assert_eq!(runs.borrow().len(), 0, "a closed owner drops the command");
    assert!(host.hwnd(MAIN).is_none());
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter returns even when the owner closes"
    );
}

#[test]
fn a_panicking_node_menu_presenter_is_contained_and_restored() {
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("row.open"), None, true);
    let point = label_center_screen(&host, MAIN, "row-text");

    let error = send_context_menu(&mut host, MAIN, Some(point))
        .expect("the panic cannot cross the window procedure boundary");
    assert!(
        matches!(error, HostError::ContextMenuPresenter(_)),
        "{error}"
    );
    assert!(runs.borrow().is_empty());
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter returns after a contained panic"
    );

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());
    assert_eq!(
        records.borrow().len(),
        1,
        "the second open reaches the restored presenter"
    );
    assert_eq!(runs.borrow().len(), 1);
}

#[test]
fn two_windows_keep_the_request_and_command_in_the_originating_activation() {
    let runs: WindowCommandRuns = Rc::new(RefCell::new(Vec::new()));
    let handler_runs = runs.clone();
    let mut runtime = Runtime::new();
    runtime
        .on_app_command("row.open", move |event| {
            handler_runs
                .borrow_mut()
                .push((event.window(), event.target()));
        })
        .expect("register the shared node menu command");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                view! {
                    <view
                        aria:label="row"
                        on:contextmenu={move |event: &mut ContextMenuEvent| {
                            window
                                .show_context_menu(event.target(), row_menu())
                                .expect("queue the main menu");
                        }}
                    >
                        <text aria:label="row-text">"Main row"</text>
                    </view>
                }
            })?;
            catalog.window(WindowSpec::new("second").sized(320, 200), move |window| {
                view! {
                    <view
                        aria:label="second-row"
                        on:contextmenu={move |event: &mut ContextMenuEvent| {
                            window
                                .show_context_menu(event.target(), row_menu())
                                .expect("queue the second menu");
                        }}
                    >
                        <text aria:label="second-text">"Second row"</text>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the two node menu windows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the two window host");
    host.show("second").expect("show the second window");
    host.render().expect("render both windows");
    let records = Rc::new(RefCell::new(Vec::new()));
    install_presenter(&mut host, records.clone(), Some("row.open"), false, None);
    let second = host.windows["second"].ctx;
    let second_target = node_for(&host, "second", "second-text");
    let second_point = label_center_screen(&host, "second", "second-text");

    assert!(send_context_menu(&mut host, "second", Some(second_point)).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].window, second,
        "the request belongs to the originating activation"
    );
    assert_eq!(
        records[0].target,
        Some(second_target),
        "no cross-window retarget"
    );
    drop(records);
    assert_eq!(
        runs.borrow().as_slice(),
        [(Some(second), Some(second_target))],
        "only the originating window dispatches the command"
    );
}

#[test]
fn a_hidden_host_still_dispatches_the_node_menu_through_the_fake_presenter() {
    // 隐藏宿主没有原生 presenter；注入 fake 后节点菜单路径完整可测。
    let NodeMenuHarness {
        mut host,
        records,
        runs,
    } = node_menu_host(Some("row.open"), None, false);
    assert!(!host.show_windows, "the harness uses the hidden host");
    let point = label_center_screen(&host, MAIN, "row-text");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());
    assert_eq!(records.borrow().len(), 1);
    assert_eq!(runs.borrow().len(), 1);
}

/// 无 contextmenu 处理器的文本输入：右键应打开内建编辑菜单而不是窗口回退。
#[component]
fn EditableNote() -> MountResult<MountPlan> {
    let text = signal(String::from("alpha beta"));
    view! {
        <view>
            <text-input
                aria:label="words"
                value={text}
                on:input={move |next: String| text.set(next)}
            />
        </view>
    }
}

type SharedClipboard = Rc<RefCell<Option<String>>>;

struct TextClipboard(SharedClipboard);

impl ClipboardProvider for TextClipboard {
    fn read_text(&mut self) -> Result<Option<String>, zenui_host::ClipboardError> {
        Ok(self.0.borrow().clone())
    }

    fn write_text(&mut self, text: &str) -> Result<(), zenui_host::ClipboardError> {
        *self.0.borrow_mut() = Some(text.to_owned());
        Ok(())
    }
}

fn open_text_menu_host(result: Option<&'static str>) -> (NodeMenuHarness, SharedClipboard) {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                window
                    .on_command("edit.copy", |_| {})
                    .expect("register the fallback command");
                view! { <EditableNote /> }
            })?;
            // 窗口级回退存在，但文本输入的内建菜单应优先。
            catalog.context_menu(MAIN, window_menu())?;
            Ok(())
        })
        .expect("declare the text menu host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the text menu host");
    host.render().expect("render the text menu host");
    let clipboard: SharedClipboard = Rc::new(RefCell::new(None));
    host.set_clipboard_provider(TextClipboard(clipboard.clone()));
    let records = Rc::new(RefCell::new(Vec::new()));
    install_presenter(&mut host, records.clone(), result, false, None);
    let runs = Rc::new(RefCell::new(Vec::new()));
    (
        NodeMenuHarness {
            host,
            records,
            runs,
        },
        clipboard,
    )
}

fn words_edit(host: &Host) -> (usize, Option<(usize, usize)>, String) {
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let element = snapshot.find_label("words").expect("the words input");
    let edit = element.edit().expect("edit state");
    (
        edit.caret(),
        edit.selection(),
        element.text_value().unwrap_or_default().to_owned(),
    )
}

#[test]
fn a_text_input_without_a_handler_gets_the_builtin_edit_menu() {
    let (
        NodeMenuHarness {
            mut host, records, ..
        },
        _,
    ) = open_text_menu_host(Some("zenui.text.select-all"));
    let target = node_for(&host, MAIN, "words");
    let point = label_center_screen(&host, MAIN, "words");

    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 1, "the built-in menu opens once");
    assert_eq!(records[0].target, Some(target));
    assert_eq!(
        records[0]
            .menu
            .items()
            .iter()
            .filter_map(MenuItem::command_id)
            .collect::<Vec<_>>(),
        [
            "zenui.text.undo",
            "zenui.text.redo",
            "zenui.text.cut",
            "zenui.text.copy",
            "zenui.text.paste",
            "zenui.text.select-all",
        ],
        "the built-in edit menu replaces the window fallback"
    );
    drop(records);
    assert_eq!(
        words_edit(&host),
        (10, Some((0, 10)), String::from("alpha beta")),
        "select-all runs against the text input"
    );
}

#[test]
fn builtin_text_menu_copy_cut_and_paste_use_the_host_clipboard() {
    // 复制：先建立选区，菜单返回 copy。
    let (
        NodeMenuHarness {
            mut host, records, ..
        },
        clipboard,
    ) = open_text_menu_host(Some("zenui.text.copy"));
    let target = node_for(&host, MAIN, "words");
    host.runtime
        .set_selection_node(target, 0, 5)
        .expect("select alpha");
    host.render().expect("render the selection");
    let point = label_center_screen(&host, MAIN, "words");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());
    assert_eq!(
        clipboard.borrow().as_deref(),
        Some("alpha"),
        "Copy writes the selection through the host provider"
    );
    assert_eq!(
        words_edit(&host),
        (5, Some((0, 5)), String::from("alpha beta")),
        "copy never edits the input"
    );
    records.borrow_mut().clear();

    // 剪切：provider 成功后按 Backspace 语义删除选区。
    drop(host);
    let (
        NodeMenuHarness {
            mut host, records, ..
        },
        clipboard,
    ) = open_text_menu_host(Some("zenui.text.cut"));
    let target = node_for(&host, MAIN, "words");
    host.runtime
        .set_caret_node(target, 5)
        .expect("caret after alpha");
    host.runtime
        .set_selection_node(target, 0, 5)
        .expect("select alpha");
    host.render().expect("render the selection");
    let point = label_center_screen(&host, MAIN, "words");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());
    assert_eq!(clipboard.borrow().as_deref(), Some("alpha"));
    assert_eq!(
        words_edit(&host),
        (0, None, String::from(" beta")),
        "Cut deletes the committed selection after the write succeeds"
    );
    records.borrow_mut().clear();

    // 粘贴：菜单命令读 provider 并插入到 caret。
    let (
        NodeMenuHarness {
            mut host, records, ..
        },
        clipboard,
    ) = open_text_menu_host(Some("zenui.text.paste"));
    *clipboard.borrow_mut() = Some(String::from("X"));
    let target = node_for(&host, MAIN, "words");
    host.runtime
        .set_selection_node(target, 0, 5)
        .expect("select alpha");
    host.render().expect("render the selection");
    let point = label_center_screen(&host, MAIN, "words");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());
    assert_eq!(
        words_edit(&host),
        (1, None, String::from("X beta")),
        "Paste replaces the selection through the editor reducer"
    );
    records.borrow_mut().clear();

    // 用户处理器优先：有 on:contextmenu 时不再提供内建菜单。
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                view! {
                    <text-input
                        aria:label="words"
                        value={once(String::from("alpha beta"))}
                        on:contextmenu={move |event: &mut ContextMenuEvent| {
                            window
                                .show_context_menu(event.target(), cell_menu())
                                .expect("queue the input menu");
                        }}
                    />
                }
            })?;
            Ok(())
        })
        .expect("declare the handler host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the handler host");
    host.render().expect("render the handler host");
    let records = Rc::new(RefCell::new(Vec::new()));
    install_presenter(&mut host, records.clone(), None, false, None);
    let point = label_center_screen(&host, MAIN, "words");
    assert!(send_context_menu(&mut host, MAIN, Some(point)).is_none());
    assert_eq!(
        records.borrow()[0].menu,
        cell_menu(),
        "a user contextmenu handler keeps its own node menu"
    );
}

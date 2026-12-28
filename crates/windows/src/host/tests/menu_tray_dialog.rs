//! 原生菜单、托盘、文件对话框/OLE 与命令路由。

use super::support::*;
use super::*;

#[derive(Default)]
struct TrayCalls {
    adds: Vec<(HWND, HICON, u32)>,
    updates: Vec<(HWND, String)>,
    removes: Vec<HWND>,
    menus: Vec<(HWND, (i32, i32), MenuSpec)>,
}

/// 记录通知区域调用并返回固定菜单命令的 fake。
struct FakeTrayPresenter {
    calls: Rc<RefCell<TrayCalls>>,
    result: Option<&'static str>,
    panic_first: Rc<Cell<bool>>,
}

impl TrayPresenter for FakeTrayPresenter {
    fn add(&mut self, request: TrayIconRequest) -> Result<(), ProviderError> {
        let icon = *request
            .icon()
            .downcast_ref::<HICON>()
            .expect("the host passes the shared system icon");
        self.calls.borrow_mut().adds.push((
            to_hwnd(request.anchor()),
            icon,
            request.callback_message(),
        ));
        Ok(())
    }

    fn update(&mut self, request: TrayTooltipRequest<'_>) -> Result<(), ProviderError> {
        self.calls
            .borrow_mut()
            .updates
            .push((to_hwnd(request.anchor()), request.tooltip().to_owned()));
        Ok(())
    }

    fn remove(&mut self, anchor: HostWindowId) -> Result<(), ProviderError> {
        self.calls.borrow_mut().removes.push(to_hwnd(anchor));
        Ok(())
    }

    fn show_menu(
        &mut self,
        request: TrayMenuRequest<'_>,
    ) -> Result<Option<&'static str>, ProviderError> {
        if self.panic_first.replace(false) {
            panic!("the fake tray presenter failed");
        }
        self.calls.borrow_mut().menus.push((
            to_hwnd(request.anchor()),
            request.point(),
            request.menu().clone(),
        ));
        Ok(self.result)
    }
}

type TrayRuns = Rc<RefCell<Vec<(CommandSource, Option<WindowCtx>, Option<NodeId>)>>>;

struct TrayHarness {
    host: Host,
    calls: Rc<RefCell<TrayCalls>>,
    runs: TrayRuns,
}

fn tray_declaration() -> TraySpec {
    TraySpec::new("ZenUI tray").with_menu(
        MenuSpec::new()
            .command("app.one", "One")
            .separator()
            .command("app.two", "Two"),
    )
}

fn tray_host(result: Option<&'static str>, with_presenter: bool) -> TrayHarness {
    let runs: TrayRuns = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    for id in ["app.one", "app.two"] {
        let runs = runs.clone();
        runtime
            .on_app_command(id, move |event| {
                runs.borrow_mut()
                    .push((event.source(), event.window(), event.target()));
            })
            .expect("register the tray app command");
    }
    runtime
        .declare_tray(tray_declaration())
        .expect("declare the tray");
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                view! {
                    <view>
                        <text aria:label="status">"Ready"</text>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the tray window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the tray host");
    let calls = Rc::new(RefCell::new(TrayCalls::default()));
    if with_presenter {
        host.set_tray_presenter(FakeTrayPresenter {
            calls: calls.clone(),
            result,
            panic_first: Rc::new(Cell::new(false)),
        })
        .expect("install the fake tray presenter");
    }
    TrayHarness { host, calls, runs }
}

fn tray_hwnd(host: &Host) -> HWND {
    host.tray.as_ref().expect("a declared tray").window.hwnd
}

/// 同步派发托盘回调，并在返回后完成宿主的同步/重绘结算。
fn send_tray_callback(host: &mut Host, event: u32, point: (i16, i16)) -> Option<HostError> {
    let hwnd = tray_hwnd(host);
    let (x, y) = point;
    // 版本 4：鼠标位置在 wParam，事件和图标 id 在 lParam。
    let wparam = WPARAM((x as u16 as usize) | ((y as u16 as usize) << 16));
    let lparam = LPARAM(((1u32 << 16) | event) as isize);
    {
        let _pointer = HostPointer::install(host as *mut Host);
        // 安全：SendMessageW 在调用线程同步派发；调用期间不使用 host。
        unsafe {
            SendMessageW(
                hwnd,
                host_message::TRAY_CALLBACK,
                Some(wparam),
                Some(lparam),
            );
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
fn the_fake_tray_presenter_records_one_add_update_menu_and_delete() {
    let TrayHarness {
        mut host,
        calls,
        runs,
    } = tray_host(Some("app.one"), true);
    let hwnd = tray_hwnd(&host);
    let main = host.windows[MAIN].ctx;
    {
        let calls = calls.borrow();
        assert_eq!(calls.adds.len(), 1, "installation adds one icon");
        assert_eq!(calls.adds[0].0, hwnd);
        assert!(!calls.adds[0].1.is_invalid(), "the shared system icon");
        assert_eq!(
            calls.adds[0].2,
            host_message::TRAY_CALLBACK,
            "the callback message is the tray value, not worker wake"
        );
        assert_eq!(calls.updates.len(), 1, "one tooltip update follows the add");
        assert_eq!(
            calls.updates[0],
            (hwnd, String::from("ZenUI tray")),
            "the declared tooltip reaches the presenter"
        );
        assert!(calls.menus.is_empty());
        assert!(calls.removes.is_empty());
    }

    assert!(send_tray_callback(&mut host, WM_CONTEXTMENU, (30, 40)).is_none());
    {
        let calls = calls.borrow();
        assert_eq!(calls.menus.len(), 1, "one right-click opens one menu");
        assert_eq!(calls.menus[0].0, hwnd);
        assert_eq!(calls.menus[0].1, (30, 40));
        assert_eq!(calls.menus[0].2, tray_declaration().menu().clone());
    }
    assert_eq!(
        runs.borrow().len(),
        1,
        "the selected command runs exactly once"
    );
    let (source, window, target) = runs.borrow()[0];
    assert_eq!(source, CommandSource::Tray);
    assert_eq!(window, Some(main), "the menu exposes the preferred window");
    assert_eq!(target, None);

    drop(host);
    let calls = calls.borrow();
    assert_eq!(calls.removes, [hwnd], "Host drop removes the icon once");
}

#[test]
fn a_hidden_tray_without_a_presenter_does_not_add_an_icon() {
    let TrayHarness { host, calls, .. } = tray_host(None, false);
    assert!(host.tray_presenter.is_none());
    assert!(
        !host.tray.as_ref().expect("declared tray").added,
        "no presenter means no presenter-side icon state"
    );
    drop(host);
    assert!(
        calls.borrow().adds.is_empty(),
        "hidden mode makes no shell call without a presenter"
    );
}

#[test]
fn the_tray_callback_routes_only_through_the_tray_hwnd() {
    let TrayHarness {
        mut host,
        calls,
        runs,
    } = tray_host(Some("app.one"), true);
    let main_hwnd = host.hwnd(MAIN).expect("the main window");
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：同步派发到普通窗口；托盘分支必须拒绝非托盘 HWND。
        unsafe {
            SendMessageW(
                main_hwnd,
                host_message::TRAY_CALLBACK,
                Some(WPARAM(0)),
                Some(LPARAM(WM_CONTEXTMENU as isize)),
            );
        }
    }
    assert!(
        calls.borrow().menus.is_empty(),
        "a window HWND is not the tray"
    );
    assert!(runs.borrow().is_empty());

    assert!(send_tray_callback(&mut host, WM_CONTEXTMENU, (5, 6)).is_none());
    assert_eq!(calls.borrow().menus.len(), 1);
    assert_eq!(runs.borrow().len(), 1);
}

#[test]
fn clicking_the_tray_restores_the_primary_window() {
    let TrayHarness { mut host, runs, .. } = tray_host(Some("app.one"), true);
    let main = host.windows[MAIN].ctx;
    host.hide(MAIN).expect("hide the only window");
    assert_eq!(
        host.runtime.focused_window(),
        None,
        "a hidden window is not a focused tray target"
    );

    assert!(send_tray_callback(&mut host, NIN_SELECT, (0, 0)).is_none());
    assert_eq!(
        host.runtime.focused_window().map(|window| window.key()),
        Some(MAIN),
        "a left click restores and focuses the primary window"
    );
    assert!(host.runtime.window_alive(main));
    assert!(runs.borrow().is_empty(), "restoring is not a command");
}

#[test]
fn taskbar_created_re_adds_and_the_last_close_removes_once() {
    let TrayHarness {
        mut host,
        calls,
        runs,
    } = tray_host(None, true);
    let hwnd = tray_hwnd(&host);
    let taskbar_created = host.taskbar_created;
    assert_ne!(
        taskbar_created, 0,
        "Explorer's broadcast message is registered"
    );

    // Explorer 向所有顶层窗口广播；只有托盘 HWND 负责重新添加。
    let main_hwnd = host.hwnd(MAIN).expect("the main window");
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：同步派发注册消息；调用期间不使用 host。
        unsafe {
            SendMessageW(hwnd, taskbar_created, Some(WPARAM(0)), Some(LPARAM(0)));
            SendMessageW(main_hwnd, taskbar_created, Some(WPARAM(0)), Some(LPARAM(0)));
        }
    }
    {
        let calls = calls.borrow();
        assert_eq!(
            calls.adds.len(),
            2,
            "the tray HWND re-adds and a normal window does not add a second icon"
        );
        assert_eq!(calls.updates.len(), 2, "the tooltip follows every add");
    }
    assert!(runs.borrow().is_empty());

    host.close(MAIN).expect("close the last window");
    assert_eq!(
        calls.borrow().removes,
        [hwnd],
        "the last close removes the icon"
    );
    drop(host);
    assert_eq!(
        calls.borrow().removes.len(),
        1,
        "Host drop does not delete the icon a second time"
    );
}

struct SessionTrayHarness {
    host: Host,
    calls: Rc<RefCell<TrayCalls>>,
    runs: Rc<Cell<u32>>,
}

/// 常驻会话 + 托盘的隐藏宿主；菜单选中 app.show 或 app.quit。
fn session_tray_host(result: Option<&'static str>) -> SessionTrayHarness {
    let runs = Rc::new(Cell::new(0));
    let show_runs = runs.clone();
    let quit_runs = runs.clone();
    let mut runtime = Runtime::new();
    let session = runtime.session();
    runtime
        .on_app_command("app.show", move |_| {
            show_runs.set(show_runs.get() + 1);
            session.request_show(MAIN).expect("queue the show");
        })
        .expect("register the show command");
    runtime
        .on_app_command("app.quit", move |_| {
            quit_runs.set(quit_runs.get() + 1);
            session.request_quit().expect("queue the quit");
        })
        .expect("register the quit command");
    runtime
        .declare_session(SessionPolicy::StayResident)
        .expect("declare the resident session");
    runtime
        .declare_tray(
            TraySpec::new("ZenUI Tray").with_menu(
                MenuSpec::new()
                    .command("app.show", "Show window")
                    .command("app.quit", "Quit"),
            ),
        )
        .expect("declare the tray");
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                view! {
                    <view>
                        <text aria:label="status">"Ready"</text>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the resident host");
    let calls = Rc::new(RefCell::new(TrayCalls::default()));
    host.set_tray_presenter(FakeTrayPresenter {
        calls: calls.clone(),
        result,
        panic_first: Rc::new(Cell::new(false)),
    })
    .expect("install the fake tray presenter");
    SessionTrayHarness { host, calls, runs }
}

#[test]
fn a_resident_session_keeps_the_tray_and_click_reopens_the_last_window() {
    let SessionTrayHarness {
        mut host,
        calls,
        runs,
    } = session_tray_host(None);
    let hwnd = tray_hwnd(&host);
    let first = host.windows[MAIN].ctx;
    host.close(MAIN).expect("close the last window");
    assert!(host.runtime.windows().is_empty());
    assert!(host.hwnd(MAIN).is_none());
    assert_eq!(
        calls.borrow().removes,
        [],
        "a resident session keeps the icon after the last close"
    );

    assert!(send_tray_callback(&mut host, NIN_SELECT, (0, 0)).is_none());
    assert_eq!(
        host.runtime.windows().len(),
        1,
        "a tray click reopens the primary window"
    );
    assert!(host.hwnd(MAIN).is_some());
    assert_ne!(
        host.windows[MAIN].ctx, first,
        "reopening is a new activation"
    );
    assert_eq!(
        calls.borrow().adds.len(),
        1,
        "the kept icon is not re-added"
    );
    assert_eq!(calls.borrow().removes, []);
    assert_eq!(runs.get(), 0, "reopening is not a command");
    drop(host);
    assert_eq!(calls.borrow().removes, [hwnd], "drop removes the kept icon");
}

#[test]
fn a_resident_session_show_command_reopens_zero_windows() {
    let SessionTrayHarness {
        mut host,
        calls,
        runs,
    } = session_tray_host(Some("app.show"));
    host.close(MAIN).expect("close the last window");
    assert!(host.runtime.windows().is_empty());

    assert!(send_tray_callback(&mut host, WM_CONTEXTMENU, (10, 20)).is_none());
    assert_eq!(runs.get(), 1);
    assert_eq!(host.runtime.windows().len(), 1);
    assert!(host.hwnd(MAIN).is_some());
    assert_eq!(calls.borrow().adds.len(), 1, "the resident icon stays");
    assert_eq!(calls.borrow().removes, []);
}

#[test]
fn a_tray_quit_ends_the_resident_session_and_removes_the_icon_once() {
    let SessionTrayHarness {
        mut host,
        calls,
        runs,
    } = session_tray_host(Some("app.quit"));
    let hwnd = tray_hwnd(&host);
    assert!(!host.runtime.windows().is_empty());

    assert!(send_tray_callback(&mut host, WM_CONTEXTMENU, (10, 20)).is_none());
    assert_eq!(runs.get(), 1);
    assert!(
        host.runtime.windows().is_empty(),
        "quit closes every window"
    );
    assert!(!host.runtime.session_alive());
    assert_eq!(calls.borrow().removes, [hwnd], "the icon is removed once");
    assert!(host.pump().expect("settle the ended session"));
    drop(host);
    assert_eq!(
        calls.borrow().removes.len(),
        1,
        "drop does not delete the icon twice"
    );
}

#[test]
fn a_resident_session_requires_a_declared_tray() {
    let mut runtime = Runtime::new();
    runtime
        .declare_session(SessionPolicy::StayResident)
        .expect("declare the resident policy");
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect("declare the window");
    let error = match Host::open(runtime, HostConfig::hidden()) {
        Ok(_) => panic!("a resident host without a tray must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        HostError::Session(SessionError::TrayRequired)
    ));
}

#[test]
fn reopening_after_the_last_close_adds_the_icon_again() {
    let TrayHarness {
        mut host,
        calls,
        runs,
    } = tray_host(None, true);
    let hwnd = tray_hwnd(&host);
    host.close(MAIN).expect("close the last window");
    assert_eq!(calls.borrow().removes, [hwnd]);
    host.show(MAIN).expect("reopen the catalog window");
    {
        let calls = calls.borrow();
        assert_eq!(calls.adds.len(), 2, "a live window adds the icon again");
        assert_eq!(calls.updates.len(), 2, "the tooltip follows the new add");
    }
    drop(host);
    assert_eq!(calls.borrow().removes.len(), 2, "drop removes the new icon");
    assert!(runs.borrow().is_empty(), "lifecycle changes run no command");
}

#[test]
fn the_tray_uses_the_shared_system_icon() {
    let TrayHarness { host, calls, .. } = tray_host(None, true);
    let icon = calls.borrow().adds[0].1;
    drop(host);
    // 安全：只查询系统共享图标的句柄；宿主从不 DestroyIcon。
    let again = unsafe { LoadIconW(None, IDI_APPLICATION) }.expect("reload the system icon");
    assert_eq!(
        again, icon,
        "the shared system icon survives the host instead of being destroyed"
    );
}

#[test]
fn a_panicking_tray_presenter_is_contained_and_restored() {
    let TrayHarness {
        mut host,
        calls,
        runs,
    } = tray_host(Some("app.one"), true);
    let presenter = host.tray_presenter.take().expect("installed presenter");
    // 重新安装一个 panic-first 的 fake，保留同一个记录器。
    host.set_tray_presenter(FakeTrayPresenter {
        calls: calls.clone(),
        result: Some("app.one"),
        panic_first: Rc::new(Cell::new(true)),
    })
    .expect("replace the fake");
    drop(presenter);

    let error =
        send_tray_callback(&mut host, WM_CONTEXTMENU, (1, 2)).expect("the panic is reported");
    assert!(matches!(error, HostError::TrayPresenter(_)));
    assert!(host.tray_presenter.is_some(), "the presenter is restored");
    assert!(runs.borrow().is_empty(), "a panicking menu runs no command");

    assert!(send_tray_callback(&mut host, WM_CONTEXTMENU, (3, 4)).is_none());
    assert_eq!(
        runs.borrow().len(),
        1,
        "the next open runs the command once"
    );
}

#[test]
fn a_tray_menu_cannot_return_an_undeclared_command() {
    let TrayHarness { mut host, runs, .. } = tray_host(Some("app.undeclared"), true);
    let error = send_tray_callback(&mut host, WM_CONTEXTMENU, (1, 2))
        .expect("the undeclared id is a host error");
    assert!(matches!(
        error,
        HostError::Command(CommandError::MissingHandler("app.undeclared"))
    ));
    assert!(runs.borrow().is_empty());
}

#[test]
fn a_tray_declaration_requires_application_handlers_before_the_host_opens() {
    let mut runtime = Runtime::new();
    runtime
        .declare_tray(
            TraySpec::new("ZenUI tray")
                .with_menu(MenuSpec::new().command("app.missing", "Missing")),
        )
        .expect("declare the tray");
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect("declare the window");
    let error = match Host::open(runtime, HostConfig::hidden()) {
        Ok(_) => panic!("an unhandled tray command must fail the open"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("app.missing"),
        "the host names the missing tray command: {error}"
    );
}

#[test]
fn ole_failures_map_to_the_file_dialog_contract() {
    assert_eq!(
        file_dialog_ole_error(OleError::ChangedMode),
        FileDialogError::Unsupported
    );
    assert_eq!(
        file_dialog_ole_error(OleError::Failed(String::from("boom"))),
        FileDialogError::DialogFailed(String::from("boom"))
    );
}

/// 一次 fake 上下文菜单打开收到的请求快照。
#[derive(Clone, Debug, PartialEq)]
struct ContextMenuRecord {
    window: WindowCtx,
    hwnd: HWND,
    point: (i32, i32),
    menu: MenuSpec,
}

/// 在“弹窗期间”重入窗口过程的动作。
type DuringShow = Box<dyn FnMut(HWND, &MenuSpec)>;

/// 记录请求并返回固定命令的 presenter；可选动作在“弹窗期间”重入窗口过程。
struct FakeContextMenuPresenter {
    records: Rc<RefCell<Vec<ContextMenuRecord>>>,
    result: Option<&'static str>,
    panic_first: Rc<Cell<bool>>,
    during_show: Option<DuringShow>,
}

impl ContextMenuPresenter for FakeContextMenuPresenter {
    fn show(&mut self, request: ContextMenuRequest) -> Result<Option<&'static str>, ProviderError> {
        if self.panic_first.replace(false) {
            panic!("the fake context menu presenter failed");
        }
        let anchor = to_hwnd(request.anchor());
        self.records.borrow_mut().push(ContextMenuRecord {
            window: request.window(),
            hwnd: anchor,
            point: request.point(),
            menu: request.menu().clone(),
        });
        if let Some(action) = self.during_show.as_mut() {
            action(anchor, request.menu());
        }
        Ok(self.result)
    }
}

fn context_menu_declaration() -> MenuSpec {
    MenuSpec::new()
        .command("edit.copy", "Copy")
        .separator()
        .submenu("More", MenuSpec::new().command("edit.paste", "Paste"))
}

/// fake presenter 安装后的隐藏宿主与观察点。
struct ContextMenuHarness {
    host: Host,
    records: Rc<RefCell<Vec<ContextMenuRecord>>>,
    runs: Rc<Cell<u32>>,
}

/// 带上下文菜单声明的隐藏宿主；`edit.copy` 的处理器记录派发次数。
fn context_menu_host(
    result: Option<&'static str>,
    during_show: Option<DuringShow>,
    panic_first: bool,
) -> ContextMenuHarness {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                let handler_runs = handler_runs.clone();
                window
                    .on_command("edit.copy", move |_| {
                        handler_runs.set(handler_runs.get() + 1);
                    })
                    .expect("register edit.copy");
                window
                    .on_command("edit.paste", |_| {})
                    .expect("register edit.paste");
                view! {
                    <view>
                        <text aria:label="status">"Ready"</text>
                    </view>
                }
            })?;
            catalog.context_menu(MAIN, context_menu_declaration())?;
            Ok(())
        })
        .expect("declare the context menu host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the context menu host");
    let records = Rc::new(RefCell::new(Vec::new()));
    host.set_context_menu_presenter(FakeContextMenuPresenter {
        records: records.clone(),
        result,
        panic_first: Rc::new(Cell::new(panic_first)),
        during_show,
    });
    ContextMenuHarness {
        host,
        records,
        runs,
    }
}

/// 同步派发 `WM_CONTEXTMENU`；`None` 是键盘调用的 (-1,-1)。
fn send_context_menu(host: &mut Host, point: Option<(i16, i16)>) -> Option<HostError> {
    let hwnd = host.hwnd(MAIN).expect("a live window");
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

/// 键盘打开时客户区中心的屏幕坐标。
fn client_center(hwnd: HWND) -> (i32, i32) {
    let mut rect = RECT::default();
    // 安全：rect 是本地输出缓冲；hwnd 由宿主持有。
    unsafe { GetClientRect(hwnd, &mut rect) }.expect("client rect");
    let mut point = POINT {
        x: (rect.right - rect.left) / 2,
        y: (rect.bottom - rect.top) / 2,
    };
    // 安全：客户区坐标转屏幕坐标；hwnd 由宿主持有。
    assert!(unsafe { ClientToScreen(hwnd, &mut point) }.as_bool());
    (point.x, point.y)
}

fn menu_host() -> (Host, Rc<Cell<u32>>) {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            let handler_runs = handler_runs.clone();
            catalog.window(
                WindowSpec::new(MAIN).primary().titled("ZenUI Menu"),
                move |window| {
                    let handler_runs = handler_runs.clone();
                    window
                        .on_command("view.status", move |_| {
                            handler_runs.set(handler_runs.get() + 1);
                        })
                        .expect("register view.status");
                    window
                        .on_command("file.close", |_| {})
                        .expect("register file.close");
                    window
                        .on_command("file.quit", |_| {})
                        .expect("register file.quit");
                    view! {
                        <view>
                            <text aria:label="status">"Ready"</text>
                            <text-input aria:label="edit" />
                        </view>
                    }
                },
            )?;
            catalog.menu(
                MAIN,
                MenuSpec::new()
                    .submenu(
                        "File",
                        MenuSpec::new()
                            .command("file.close", "Close")
                            .separator()
                            .item(MenuCommand::new("file.quit", "Quit").enabled(false)),
                    )
                    .submenu(
                        "View",
                        MenuSpec::new().item(
                            MenuCommand::new("view.status", "Show status")
                                .checked(true)
                                .bind_shortcut("Ctrl+S")?,
                        ),
                    ),
            )?;
            Ok(())
        })
        .expect("declare the menu host");
    (
        Host::open(runtime, HostConfig::hidden()).expect("open the menu host"),
        runs,
    )
}

fn menu_confirm_host() -> (Host, Rc<Cell<u32>>) {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            let handler_runs = handler_runs.clone();
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    let handler_runs = handler_runs.clone();
                    window
                        .on_command("act", move |_| {
                            handler_runs.set(handler_runs.get() + 1);
                        })
                        .expect("register act");
                    window
                        .on_close(move |_| {
                            window
                                .request_show("confirm")
                                .expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view /> }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for(MAIN),
                |window| {
                    window
                        .close_request()
                        .expect("read the pending request")
                        .expect("a pending request exists");
                    view! { <view /> }
                },
            )?;
            catalog.menu(MAIN, MenuSpec::new().command("act", "Act"))?;
            Ok(())
        })
        .expect("declare the confirmation menu host");
    (
        Host::open(runtime, HostConfig::hidden()).expect("open the confirmation menu host"),
        runs,
    )
}

fn menu_state_host() -> (Host, Rc<Cell<u32>>) {
    let runs = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    let checked = runtime
        .setup(|| signal(true))
        .expect("menu state application setup");
    let handler_runs = runs.clone();
    runtime
        .declare_windows(move |catalog| {
            let handler_runs = handler_runs.clone();
            catalog.window(
                WindowSpec::new(MAIN).primary().titled("ZenUI Menu State"),
                move |window| {
                    let handler_runs = handler_runs.clone();
                    window
                        .on_command("file.clear", move |_| {
                            handler_runs.set(handler_runs.get() + 1);
                        })
                        .expect("register file.clear");
                    window
                        .on_command("view.status", |_| {})
                        .expect("register view.status");
                    window
                        .on_command("state.toggle", move |_| checked.set(!checked.get()))
                        .expect("register state.toggle");
                    window
                        .on_command("app.about", |_| {})
                        .expect("register app.about");
                    window
                        .on_menu_state(move |command| match command.id() {
                            "file.clear" | "app.about" => {
                                MenuCommandState::new(checked.get(), false)
                            }
                            "view.status" => MenuCommandState::new(true, checked.get()),
                            _ => command.default_state(),
                        })
                        .expect("register menu state");
                    view! {
                        <view>
                            <text aria:label="status">"Ready"</text>
                        </view>
                    }
                },
            )?;
            catalog.menu(
                MAIN,
                MenuSpec::new()
                    .submenu("File", MenuSpec::new().command("file.clear", "Clear"))
                    .submenu(
                        "View",
                        MenuSpec::new()
                            .command("view.status", "Show status")
                            .command("state.toggle", "Toggle"),
                    )
                    .command("app.about", "About"),
            )?;
            Ok(())
        })
        .expect("declare the menu state host");
    (
        Host::open(runtime, HostConfig::hidden()).expect("open the menu state host"),
        runs,
    )
}

fn accelerator_host() -> (Host, Rc<RefCell<Vec<CommandSource>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    let (enabled, draft) = runtime
        .setup(|| (signal(true), signal(String::new())))
        .expect("accelerator application setup");
    let handler_events = events.clone();
    runtime
        .declare_windows(move |catalog| {
            let handler_events = handler_events.clone();
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                let handler_events = handler_events.clone();
                window
                    .on_command("file.save", move |event| {
                        handler_events.borrow_mut().push(event.source());
                    })
                    .expect("register file.save");
                window
                    .on_command("state.toggle", move |_| enabled.set(!enabled.get()))
                    .expect("register state.toggle");
                window
                    .on_menu_state(move |command| match command.id() {
                        "file.save" => MenuCommandState::new(enabled.get(), false),
                        _ => command.default_state(),
                    })
                    .expect("register menu state");
                view! {
                    <view>
                        <text-input
                            aria:label="edit"
                            value={draft}
                            on:input=move |value: String| draft.set(value)
                        />
                        <button aria:label="other">"Other"</button>
                    </view>
                }
            })?;
            catalog.menu(
                MAIN,
                MenuSpec::new()
                    .item(MenuCommand::new("file.save", "Save").bind_shortcut("Ctrl+S")?)
                    .item(MenuCommand::new("state.toggle", "Toggle").bind_shortcut("Ctrl+T")?),
            )?;
            Ok(())
        })
        .expect("declare the accelerator host");
    (
        Host::open(runtime, HostConfig::hidden()).expect("open the accelerator host"),
        events,
    )
}

fn accelerator_entries(accelerator: &NativeAccelerator) -> i32 {
    // 安全：句柄由宿主窗口持有；只查询表项数。
    unsafe { CopyAcceleratorTableW(accelerator.handle(), None) }
}

fn send_command(host: &mut Host, wparam: u32) {
    send_msg(
        host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(wparam as usize),
            ..Default::default()
        },
    );
}

/// 测试线程按住 Ctrl，析构时恢复原来的键盘状态。
struct ControlPressed {
    previous: [u8; 256],
}

impl ControlPressed {
    fn press() -> Self {
        let mut previous = [0u8; 256];
        // 安全：缓冲区由本地数组提供。
        unsafe { GetKeyboardState(&mut previous) }.expect("save the keyboard state");
        let mut pressed = [0u8; 256];
        pressed[VK_CONTROL.0 as usize] = 0x80;
        // 安全：缓冲区由本地数组提供；测试线程与消息循环同一线程。
        unsafe { SetKeyboardState(&pressed) }.expect("press Ctrl");
        Self { previous }
    }
}

impl Drop for ControlPressed {
    fn drop(&mut self) {
        // 安全：恢复测试线程自己的键盘状态。
        let _ = unsafe { SetKeyboardState(&self.previous) };
    }
}

fn menu_label(menu: HMENU, item: u32, flags: MENU_ITEM_FLAGS) -> String {
    let mut buffer = [0u16; 64];
    let length = unsafe { GetMenuStringW(menu, item, Some(&mut buffer), flags) };
    assert!(length > 0, "the menu item has a label");
    String::from_utf16_lossy(&buffer[..length as usize])
}

#[test]
fn hidden_window_reports_the_declared_menu_bar() {
    let (host, _runs) = menu_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    assert!(!menu.is_invalid(), "the HWND owns a native menu");
    assert_eq!(unsafe { GetMenuItemCount(Some(menu)) }, 2);

    let file = unsafe { GetSubMenu(menu, 0) };
    let view = unsafe { GetSubMenu(menu, 1) };
    assert!(!file.is_invalid() && !view.is_invalid());
    assert_eq!(menu_label(menu, 0, MF_BYPOSITION), "File");
    assert_eq!(menu_label(menu, 1, MF_BYPOSITION), "View");
    assert_eq!(unsafe { GetMenuItemCount(Some(file)) }, 3);
    assert_eq!(menu_label(file, 0, MF_BYPOSITION), "Close");
    assert_eq!(menu_label(file, 2, MF_BYPOSITION), "Quit");

    assert_eq!(unsafe { GetMenuItemID(file, 0) }, 1);
    assert_eq!(unsafe { GetMenuItemID(file, 1) }, 0, "a separator has id 0");
    assert_eq!(unsafe { GetMenuItemID(file, 2) }, 2);
    assert_eq!(unsafe { GetMenuItemID(view, 0) }, 3);
    assert_eq!(menu_label(file, 1, MF_BYCOMMAND), "Close");
    assert_eq!(menu_label(view, 3, MF_BYCOMMAND), "Show status\tCtrl+S");

    let quit = unsafe { GetMenuState(file, 2, MF_BYCOMMAND) };
    assert_ne!(quit & MF_GRAYED.0, 0, "the declared disabled state");
    let status = unsafe { GetMenuState(view, 3, MF_BYCOMMAND) };
    assert_ne!(status & MF_CHECKED.0, 0, "the declared checked state");
}

#[test]
fn menu_commands_dispatch_once_and_reject_non_menu_messages() {
    let (mut host, runs) = menu_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(3),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 1, "WM_COMMAND runs the declared handler once");

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(3),
            lParam: LPARAM(1),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 1, "a control notification does not dispatch");

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(3 | (1 << 16)),
            ..Default::default()
        },
    );
    assert_eq!(
        runs.get(),
        2,
        "an accelerator-form command dispatches through the same path"
    );

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(3 | (2 << 16)),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 2, "an unknown command form does not dispatch");

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(9999),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 2, "an unknown id does not dispatch");

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(0),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 2, "separator ids do not dispatch");
}

#[test]
fn accelerator_commands_use_the_accelerator_source_and_refuse_disabled() {
    let (mut host, events) = accelerator_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    let save = unsafe { GetMenuItemID(menu, 0) };
    let toggle = unsafe { GetMenuItemID(menu, 1) };
    assert_eq!((save, toggle), (1, 2));
    let accelerator = host.windows[MAIN]
        .menu
        .as_ref()
        .and_then(WindowMenu::accelerator)
        .expect("two shortcuts create a table");
    assert_eq!(accelerator_entries(accelerator), 2);

    for wparam in [save, save | (1 << 16)] {
        send_command(&mut host, wparam);
    }
    assert_eq!(
        *events.borrow(),
        [CommandSource::MenuBar, CommandSource::Accelerator]
    );

    send_command(&mut host, toggle);
    for wparam in [save, save | (1 << 16)] {
        send_command(&mut host, wparam);
    }
    assert_eq!(
        events.borrow().len(),
        2,
        "a disabled command refuses both entry points"
    );

    send_command(&mut host, toggle | (1 << 16));
    send_command(&mut host, save | (1 << 16));
    assert_eq!(
        events.borrow().last(),
        Some(&CommandSource::Accelerator),
        "re-enabling restores the accelerator"
    );
    assert_eq!(events.borrow().len(), 3);
}

#[test]
fn keyboard_messages_translate_through_the_accelerator_table() {
    let (mut host, events) = accelerator_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.runtime.focus("edit").expect("focus the input");
    let edit = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("edit")
        .expect("input")
        .id();
    for character in ['a', 'b', 'c'] {
        send_msg(
            &mut host,
            MSG {
                message: WM_CHAR,
                wParam: WPARAM(character as usize),
                ..Default::default()
            },
        );
    }

    let _control = ControlPressed::press();

    // 未声明的 Ctrl+A 继续走编辑器路径，即使窗口有 HACCEL。
    // 安全：消息目标是宿主持有的 HWND。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_A.0 as usize), LPARAM(0)) }
        .expect("post Ctrl+A");
    host.pump().expect("pump Ctrl+A");
    let selection = host
        .runtime
        .presentation()
        .expect("snapshot")
        .node(edit)
        .and_then(|element| element.edit())
        .and_then(|edit| edit.selection());
    assert_eq!(selection, Some((0, 3)), "Ctrl+A selects all");

    // 声明的 Ctrl+S 命中 HACCEL，只派发一次命令，不改文本或选择。
    // 安全：同上。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_S.0 as usize), LPARAM(0)) }
        .expect("post Ctrl+S");
    host.pump().expect("pump Ctrl+S");
    assert_eq!(
        *events.borrow(),
        [CommandSource::Accelerator],
        "one key message produces one accelerator command"
    );
    let selection = host
        .runtime
        .presentation()
        .expect("snapshot")
        .node(edit)
        .and_then(|element| element.edit())
        .and_then(|edit| edit.selection());
    assert_eq!(selection, Some((0, 3)), "the shortcut does not edit");
}

#[test]
fn reopening_rebuilds_the_accelerator_table() {
    let (mut host, _events) = accelerator_host();
    let old_hwnd = host.hwnd(MAIN).expect("a live window");
    let table = host.windows[MAIN]
        .menu
        .as_ref()
        .and_then(WindowMenu::accelerator)
        .expect("a table");
    assert_eq!(accelerator_entries(table), 2);
    host.close(MAIN).expect("close the window");
    assert!(
        !host.windows.contains_key(MAIN),
        "the table dies with the window"
    );

    host.show(MAIN).expect("reopen the window");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    assert_ne!(hwnd, old_hwnd);
    let table = host.windows[MAIN]
        .menu
        .as_ref()
        .and_then(WindowMenu::accelerator)
        .expect("the new activation rebuilds the table");
    assert_eq!(accelerator_entries(table), 2);
}

#[test]
fn an_active_composition_shadows_the_accelerator() {
    let (mut host, events) = accelerator_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.runtime.focus("edit").expect("focus the input");
    let edit = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("edit")
        .expect("input")
        .id();
    host.runtime
        .compose_start_node(edit)
        .expect("start the composition");
    host.runtime
        .compose_update_node(edit, "ni")
        .expect("update the composition");

    let _control = ControlPressed::press();
    // 安全：消息目标是宿主持有的 HWND。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_S.0 as usize), LPARAM(0)) }
        .expect("post Ctrl+S");
    host.pump().expect("pump Ctrl+S");
    assert!(
        events.borrow().is_empty(),
        "the IME composition consumes the key"
    );
    let composition = host
        .runtime
        .presentation()
        .expect("snapshot")
        .node(edit)
        .and_then(|element| element.edit())
        .and_then(|edit| edit.composition());
    assert!(composition.is_some(), "the composition survives");
}

#[test]
fn a_composition_that_outlives_focus_still_shadows_the_accelerator() {
    let (mut host, events) = accelerator_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.runtime.focus("edit").expect("focus the input");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let edit = snapshot.find_label("edit").expect("input").id();
    let other = snapshot.find_label("other").expect("button").id();
    drop(snapshot);
    host.runtime
        .compose_start_node(edit)
        .expect("start the composition");
    host.runtime
        .compose_update_node(edit, "ni")
        .expect("update the composition");
    host.runtime
        .focus_node(other)
        .expect("move focus away from the composing input");

    let _control = ControlPressed::press();
    // 安全：消息目标是宿主持有的 HWND。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_S.0 as usize), LPARAM(0)) }
        .expect("post Ctrl+S");
    host.pump().expect("pump Ctrl+S");
    assert!(
        events.borrow().is_empty(),
        "a composition outside focus still shadows the accelerator"
    );
    let composition = host
        .runtime
        .presentation()
        .expect("snapshot")
        .node(edit)
        .and_then(|element| element.edit())
        .and_then(|edit| edit.composition());
    assert!(composition.is_some(), "the composition survives");
}

#[test]
fn menu_commands_are_ignored_while_hidden_or_closing() {
    let (mut host, runs) = menu_host();
    host.hide(MAIN).expect("hide the menu window");
    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(3),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 0, "a hidden window runs nothing");
    host.show(MAIN).expect("show the menu window");

    let (mut closing, closing_runs) = menu_confirm_host();
    send_msg(
        &mut closing,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(closing.hwnd("confirm").is_some());
    send_msg(
        &mut closing,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );
    assert_eq!(
        closing_runs.get(),
        0,
        "a parent awaiting close confirmation runs nothing"
    );
}

#[test]
fn entering_the_menu_loop_cancels_composition_and_pointer_transients() {
    let (mut host, _runs) = menu_host();
    host.runtime.focus("edit").expect("focus the input");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("edit")
        .expect("input")
        .id();
    send_msg(
        &mut host,
        MSG {
            message: WM_IME_STARTCOMPOSITION,
            ..Default::default()
        },
    );
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("input")
            .edit()
            .expect("edit")
            .composition()
            .is_some(),
        "the composition started"
    );
    let hwnd = host.hwnd(MAIN).expect("a live window");
    with_main(&mut host, |_host, window| {
        window.pointer = Some(Point::new(10.0, 10.0));
        window.hovered = Some(node);
        window.pressed = Some(node);
        window.scrollbar_drag = Some(ScrollbarDrag {
            target: None,
            axis: ScrollAxis::Vertical,
            grab: 2.0,
            scrolled: false,
            pointer_id: 1,
            drag_env_generation: window.env_generation,
        });
        window.tracking_leave = true;
        // 安全：捕获属于这个测试窗口；松开或窗口销毁时清除。
        unsafe {
            SetCapture(window.hwnd());
        }
        Ok(())
    });
    assert_eq!(
        // 安全：只查询当前线程的捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "the simulated press holds the pointer capture"
    );

    send_msg(
        &mut host,
        MSG {
            message: WM_ENTERMENULOOP,
            ..Default::default()
        },
    );

    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("input")
            .edit()
            .expect("edit")
            .composition()
            .is_none(),
        "the menu loop cancels the composition"
    );
    let window = &host.windows[MAIN];
    assert!(window.pointer.is_none());
    assert!(window.hovered.is_none());
    assert!(window.pressed.is_none());
    assert!(window.scrollbar_drag.is_none());
    assert!(!window.tracking_leave);
    assert_ne!(
        // 安全：只查询当前线程的捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "the menu loop releases the pointer capture"
    );
}

#[test]
fn menu_bar_keeps_the_logical_client_size_at_96_and_144_dpi() {
    let (mut host, _runs) = menu_host();
    host.resize(MAIN, 640, 480).expect("resize the menu window");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let (client_width, client_height) = client_size(hwnd).expect("client size");
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;
    assert_eq!(
        (client_width, client_height),
        ((640.0 * scale) as u32, (480.0 * scale) as u32),
        "resize keeps the logical client size with a menu bar"
    );

    for new_dpi in [96, 144] {
        let mut size = SIZE::default();
        // 安全：hwnd 属于本线程；WM_GETDPISCALEDSIZE 的 lParam 是 SIZE 的 in/out 指针。
        let result = unsafe {
            SendMessageW(
                hwnd,
                WM_GETDPISCALEDSIZE,
                Some(WPARAM(new_dpi as usize)),
                Some(LPARAM(&mut size as *mut SIZE as isize)),
            )
        };
        assert_eq!(result.0, 1, "the host computes the DPI-scaled size");
        let (width, height) =
            scaled_client_size(client_width as i32, client_height as i32, dpi, new_dpi);
        let mut with_menu = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let mut without_menu = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        // 安全：rect 是本地值；样式与窗口创建时一致。
        unsafe {
            AdjustWindowRectExForDpi(
                &mut with_menu,
                WS_OVERLAPPEDWINDOW,
                true,
                WINDOW_EX_STYLE::default(),
                new_dpi,
            )
            .expect("menu frame metrics");
            AdjustWindowRectExForDpi(
                &mut without_menu,
                WS_OVERLAPPEDWINDOW,
                false,
                WINDOW_EX_STYLE::default(),
                new_dpi,
            )
            .expect("plain frame metrics");
        }
        assert_eq!(
            (size.cx, size.cy),
            (
                with_menu.right - with_menu.left,
                with_menu.bottom - with_menu.top
            ),
            "the candidate outer size at {new_dpi} DPI includes the menu bar"
        );
        assert!(
            with_menu.bottom - with_menu.top > without_menu.bottom - without_menu.top,
            "the menu adds non-client height at {new_dpi} DPI"
        );
    }
}

#[test]
fn menu_handle_dies_with_the_window() {
    let (mut host, _runs) = menu_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    assert!(!menu.is_invalid());
    host.close(MAIN).expect("close the window");
    assert!(
        // 安全：只查询句柄是否仍是一个菜单；不访问已销毁窗口。
        !unsafe { IsMenu(menu) }.as_bool(),
        "the assigned menu dies with its window"
    );
}

fn menu_state_at(menu: HMENU, id: u32) -> u32 {
    // 安全：id 来自同一窗口拥有的菜单。
    unsafe { GetMenuState(menu, id, MF_BYCOMMAND) }
}

fn assert_menu_enabled(menu: HMENU, id: u32, expected: bool) {
    let state = menu_state_at(menu, id);
    assert_eq!(
        state & MF_GRAYED.0 == 0,
        expected,
        "menu item {id} enabled state: {state:#x}"
    );
}

fn assert_menu_checked(menu: HMENU, id: u32, expected: bool) {
    let state = menu_state_at(menu, id);
    assert_eq!(
        state & MF_CHECKED.0 != 0,
        expected,
        "menu item {id} checked state: {state:#x}"
    );
}

#[test]
fn menu_init_messages_reapply_committed_state() {
    let (mut host, runs) = menu_state_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    let file = unsafe { GetSubMenu(menu, 0) };
    let view = unsafe { GetSubMenu(menu, 1) };
    // 安全：位置在菜单项范围内。
    let clear = unsafe { GetMenuItemID(file, 0) };
    let status = unsafe { GetMenuItemID(view, 0) };
    let toggle = unsafe { GetMenuItemID(view, 1) };
    let about = unsafe { GetMenuItemID(menu, 2) };
    assert_eq!((clear, status, toggle, about), (1, 2, 3, 4));

    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENU,
            wParam: WPARAM(menu.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(menu, about, true);
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(file.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(file, clear, true);
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_checked(view, status, true);
    assert_menu_enabled(view, toggle, true);

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(toggle as usize),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENU,
            wParam: WPARAM(menu.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(menu, about, false);
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(file.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(file, clear, false);
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_checked(view, status, false);
    assert_menu_enabled(view, toggle, true);

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(clear as usize),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 0, "a disabled item cannot dispatch");

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(toggle as usize),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENU,
            wParam: WPARAM(menu.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(menu, about, true);
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(file.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(file, clear, true);
    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(clear as usize),
            ..Default::default()
        },
    );
    assert_eq!(runs.get(), 1, "an enabled item dispatches");
}

#[test]
fn hidden_windows_leave_menu_items_unchanged() {
    let (mut host, _runs) = menu_state_host();
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    let view = unsafe { GetSubMenu(menu, 1) };
    let status = unsafe { GetMenuItemID(view, 0) };
    let toggle = unsafe { GetMenuItemID(view, 1) };
    let about = unsafe { GetMenuItemID(menu, 2) };

    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENU,
            wParam: WPARAM(menu.0 as usize),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(menu, about, true);
    assert_menu_checked(view, status, true);

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(toggle as usize),
            ..Default::default()
        },
    );
    host.hide(MAIN).expect("hide the menu window");
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENU,
            wParam: WPARAM(menu.0 as usize),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(menu, about, true);
    assert_menu_checked(view, status, true);

    host.show(MAIN).expect("show the menu window");
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENU,
            wParam: WPARAM(menu.0 as usize),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(menu, about, false);
    assert_menu_checked(view, status, false);
}

#[test]
fn menu_state_errors_leave_the_menu_unchanged() {
    let mut runtime = Runtime::new();
    let checked = runtime
        .setup(|| signal(true))
        .expect("menu state error setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                window
                    .on_command("file.clear", |_| {})
                    .expect("register file.clear");
                window
                    .on_menu_state(move |command| {
                        checked.set(false);
                        command.default_state()
                    })
                    .expect("register menu state");
                view! { <view /> }
            })?;
            catalog.menu(
                MAIN,
                MenuSpec::new().submenu(
                    "File",
                    MenuSpec::new().item(
                        MenuCommand::new("file.clear", "Clear")
                            .enabled(false)
                            .checked(true),
                    ),
                ),
            )?;
            Ok(())
        })
        .expect("declare the menu state error host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    let file = unsafe { GetSubMenu(menu, 0) };
    let clear = unsafe { GetMenuItemID(file, 0) };
    let before = menu_state_at(file, clear);
    assert_ne!(before & MF_GRAYED.0, 0, "the declared disabled state");
    assert_ne!(before & MF_CHECKED.0, 0, "the declared checked state");

    host.handle_message(hwnd, WM_INITMENUPOPUP, WPARAM(file.0 as usize), LPARAM(0));
    match host.deferred_error.take() {
        Some(HostError::MenuState(MenuStateError::Context {
            operation: "Signal::set",
            ..
        })) => {}
        other => panic!("the state error must surface typed: {other:?}"),
    }
    assert_eq!(
        menu_state_at(file, clear),
        before,
        "a failed callback leaves the native menu unchanged"
    );
}

#[test]
fn a_panicking_menu_state_handler_keeps_the_declared_state_and_the_loop() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                window
                    .on_command("file.clear", |_| {})
                    .expect("register file.clear");
                window
                    .on_menu_state(|_| -> MenuCommandState { panic!("menu state boom") })
                    .expect("register menu state");
                view! { <view /> }
            })?;
            catalog.menu(
                MAIN,
                MenuSpec::new().submenu(
                    "File",
                    MenuSpec::new().item(
                        MenuCommand::new("file.clear", "Clear")
                            .enabled(false)
                            .checked(true),
                    ),
                ),
            )?;
            Ok(())
        })
        .expect("declare the panicking menu state host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    let file = unsafe { GetSubMenu(menu, 0) };
    let clear = unsafe { GetMenuItemID(file, 0) };

    host.handle_message(hwnd, WM_INITMENUPOPUP, WPARAM(file.0 as usize), LPARAM(0));
    assert!(
        host.deferred_error.take().is_none(),
        "a menu state panic is a diagnostic, not a message-loop error"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("menu state boom")),
        "the panic is surfaced: {diagnostics:?}"
    );
    assert_eq!(
        menu_state_at(file, clear),
        MF_GRAYED.0 | MF_CHECKED.0,
        "the declared state stays in effect"
    );
    assert!(host.runtime.presentation().is_ok(), "the session survives");
}

#[test]
fn a_menu_state_creation_rejection_keeps_the_declared_state_and_the_loop() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                window
                    .on_command("file.clear", |_| {})
                    .expect("register file.clear");
                window
                    .on_menu_state(|command| {
                        let _rejected = signal(1_u32);
                        command.default_state()
                    })
                    .expect("register the menu state handler");
                view! { <view /> }
            })?;
            catalog.menu(
                MAIN,
                MenuSpec::new().submenu(
                    "File",
                    MenuSpec::new().item(
                        MenuCommand::new("file.clear", "Clear")
                            .enabled(false)
                            .checked(true),
                    ),
                ),
            )?;
            Ok(())
        })
        .expect("declare the menu state creation host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let menu = unsafe { GetMenu(hwnd) };
    let file = unsafe { GetSubMenu(menu, 0) };
    let clear = unsafe { GetMenuItemID(file, 0) };

    host.handle_message(hwnd, WM_INITMENUPOPUP, WPARAM(file.0 as usize), LPARAM(0));
    assert!(
        host.deferred_error.take().is_none(),
        "a menu state creation rejection is a diagnostic, not a message-loop error"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("menu state creation rejected")),
        "the rejection is surfaced: {diagnostics:?}"
    );
    assert_eq!(
        menu_state_at(file, clear),
        MF_GRAYED.0 | MF_CHECKED.0,
        "the declared state stays in effect"
    );
    assert!(host.runtime.presentation().is_ok(), "the session survives");
}

#[test]
fn reopening_rebuilds_the_menu_and_reregisters_state() {
    let (mut host, _runs) = menu_state_host();
    let old_hwnd = host.hwnd(MAIN).expect("a live window");
    let old_menu = unsafe { GetMenu(old_hwnd) };
    assert!(!old_menu.is_invalid());
    host.close(MAIN).expect("close the window");
    assert!(
        // 安全：只查询旧菜单句柄。
        !unsafe { IsMenu(old_menu) }.as_bool(),
        "the old menu dies with its window"
    );

    host.show(MAIN).expect("reopen the window");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    assert_ne!(hwnd, old_hwnd, "reopening creates a new native window");
    let menu = unsafe { GetMenu(hwnd) };
    let file = unsafe { GetSubMenu(menu, 0) };
    let view = unsafe { GetSubMenu(menu, 1) };
    let clear = unsafe { GetMenuItemID(file, 0) };
    let status = unsafe { GetMenuItemID(view, 0) };
    let toggle = unsafe { GetMenuItemID(view, 1) };

    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_checked(view, status, true);
    assert_menu_enabled(view, toggle, true);

    send_msg(
        &mut host,
        MSG {
            message: WM_COMMAND,
            wParam: WPARAM(toggle as usize),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(file.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_enabled(file, clear, false);
    send_msg(
        &mut host,
        MSG {
            message: WM_INITMENUPOPUP,
            wParam: WPARAM(view.0 as usize),
            ..Default::default()
        },
    );
    assert_menu_checked(view, status, false);
}

#[test]
fn an_empty_menu_declaration_creates_no_native_menu_bar() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| view! { <view /> })?;
            catalog.menu(MAIN, MenuSpec::new())?;
            Ok(())
        })
        .expect("declare the empty menu");
    let host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    assert!(
        // 安全：只查询宿主持有的 HWND 的菜单。
        unsafe { GetMenu(hwnd) }.is_invalid(),
        "an empty declaration leaves the HWND without a native menu bar"
    );
}

#[test]
fn context_menu_pointer_and_keyboard_pass_the_same_declaration() {
    let ContextMenuHarness {
        mut host,
        records,
        runs,
    } = context_menu_host(Some("edit.copy"), None, false);
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let window = host.windows[MAIN].ctx;
    let keyboard_point = client_center(hwnd);

    assert!(send_context_menu(&mut host, Some((120, 80))).is_none());
    assert!(send_context_menu(&mut host, None).is_none());

    let records = records.borrow();
    assert_eq!(records.len(), 2, "each open reaches the presenter once");
    assert_eq!(records[0].window, window);
    assert_eq!(records[0].hwnd, hwnd);
    assert_eq!(records[0].point, (120, 80));
    assert_eq!(records[0].menu, context_menu_declaration());
    assert_eq!(
        records[1].point, keyboard_point,
        "the keyboard route opens at the client center"
    );
    assert_eq!(
        records[1].menu,
        context_menu_declaration(),
        "both routes share one declaration"
    );
    assert_eq!(
        runs.get(),
        2,
        "the returned command dispatches once per open, without a second WM_COMMAND"
    );
}

#[test]
fn cancelling_the_context_menu_dispatches_nothing_and_restores_the_presenter() {
    let ContextMenuHarness {
        mut host,
        records,
        runs,
    } = context_menu_host(None, None, false);
    assert!(send_context_menu(&mut host, Some((10, 10))).is_none());
    assert_eq!(records.borrow().len(), 1);
    assert_eq!(runs.get(), 0, "a cancel dispatches no command");
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter returns after a cancel"
    );

    assert!(send_context_menu(&mut host, Some((12, 14))).is_none());
    assert_eq!(
        records.borrow().len(),
        2,
        "the next open reaches the restored presenter"
    );
}

#[test]
fn a_worker_wake_during_the_open_menu_is_delivered() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                window
                    .on_command("edit.copy", |_| {})
                    .expect("register edit.copy");
                window
                    .on_command("edit.paste", |_| {})
                    .expect("register edit.paste");
                view! {
                    <view>
                        <button
                            aria:label="start"
                            on:click={move || {
                                let task = window
                                    .task_scope()
                                    .spawn(|_| String::from("ready"))
                                    .expect("spawn the task");
                                task.on_done(move |_| {
                                    window.request_show("details").expect("queue the show");
                                    Ok(())
                                })
                                .expect("register the continuation");
                            }}
                        >"Start"</button>
                    </view>
                }
            })?;
            catalog.window(
                WindowSpec::new("details"),
                |_| view! { <text>"details"</text> },
            )?;
            catalog.context_menu(MAIN, context_menu_declaration())?;
            Ok(())
        })
        .expect("declare the wake host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the wake host");
    let records = Rc::new(RefCell::new(Vec::new()));
    host.set_context_menu_presenter(FakeContextMenuPresenter {
        records: records.clone(),
        result: None,
        panic_first: Rc::new(Cell::new(false)),
        during_show: Some(Box::new(|hwnd, _| {
            // 菜单自己的模态循环不返回外层消息循环；这里同步投递唤醒，
            // 重入窗口过程交付任务结果。
            // 安全：hwnd 由宿主持有；SendMessageW 在本线程同步派发。
            unsafe {
                SendMessageW(hwnd, host_message::WAKE, Some(WPARAM(0)), Some(LPARAM(0)));
            }
        })),
    });
    host.runtime.click_label("start").expect("start the task");
    host.runtime.wait_for_tasks();
    assert!(
        host.hwnd("details").is_none(),
        "the request waits for a wake delivery"
    );

    assert!(send_context_menu(&mut host, Some((30, 40))).is_none());
    assert_eq!(records.borrow().len(), 1, "the popup opened");
    assert!(
        host.hwnd("details").is_some(),
        "the wake delivered during the popup opened its window"
    );
    assert!(host.scene("details").is_some(), "the new window paints");
}

#[test]
fn closing_the_owner_during_the_open_menu_discards_the_command() {
    let ContextMenuHarness {
        mut host,
        records,
        runs,
    } = context_menu_host(
        Some("edit.copy"),
        Some(Box::new(|hwnd, _| {
            // 弹窗期间用户关闭 owner：同步派发 WM_CLOSE 重入窗口过程。
            // 安全：hwnd 由宿主持有；SendMessageW 在本线程同步派发。
            unsafe {
                SendMessageW(hwnd, WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
            }
        })),
        false,
    );
    assert!(send_context_menu(&mut host, Some((15, 25))).is_none());
    assert_eq!(records.borrow().len(), 1);
    assert_eq!(
        runs.get(),
        0,
        "a command chosen for a closed owner is discarded"
    );
    assert!(host.hwnd(MAIN).is_none(), "the owner window is gone");
    assert!(host.runtime.windows().is_empty());
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter returns even when the owner closes"
    );
}

#[test]
fn a_panicking_context_menu_presenter_is_contained_and_restored() {
    let ContextMenuHarness {
        mut host,
        records,
        runs,
    } = context_menu_host(Some("edit.copy"), None, true);
    let error = send_context_menu(&mut host, Some((5, 5)))
        .expect("the panic cannot cross the window procedure boundary");
    assert!(
        matches!(error, HostError::ContextMenuPresenter(_)),
        "{error}"
    );
    assert_eq!(runs.get(), 0);
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter returns after a contained panic"
    );

    assert!(send_context_menu(&mut host, Some((5, 5))).is_none());
    assert_eq!(
        records.borrow().len(),
        1,
        "the second open reaches the restored presenter"
    );
    assert_eq!(runs.get(), 1);
}

#[test]
fn a_panicking_command_handler_is_a_diagnostic_and_the_session_continues() {
    let runs = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), move |window| {
                let handler_runs = handler_runs.clone();
                window
                    .on_command("boom", |_| -> () { panic!("command boom") })
                    .expect("register boom");
                window
                    .on_command("ok", move |_| {
                        handler_runs.set(handler_runs.get() + 1);
                    })
                    .expect("register ok");
                view! { <view><text>"Ready"</text></view> }
            })?;
            catalog.menu(
                MAIN,
                MenuSpec::new().command("boom", "Boom").command("ok", "OK"),
            )?;
            Ok(())
        })
        .expect("declare the command window");
    let window = runtime.show(MAIN).expect("show the command window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the command host");

    host.dispatch_menu_command(window, "boom", CommandSource::MenuBar)
        .expect("a handler panic cannot end the message loop");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("command boom")),
        "the panic is surfaced: {diagnostics:?}"
    );
    host.dispatch_menu_command(window, "ok", CommandSource::MenuBar)
        .expect("the session still dispatches commands");
    assert_eq!(runs.get(), 1);
}

#[test]
fn an_undeclared_presenter_command_is_a_host_error() {
    let ContextMenuHarness {
        mut host,
        records,
        runs,
    } = context_menu_host(Some("edit.unknown"), None, false);
    let error = send_context_menu(&mut host, Some((5, 5)))
        .expect("a presenter must return a declared command id");
    assert!(
        matches!(
            error,
            HostError::Command(CommandError::UnknownCommand("edit.unknown"))
        ),
        "{error}"
    );
    assert_eq!(runs.get(), 0);
    assert_eq!(records.borrow().len(), 1, "the presenter saw the request");
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter returns after an invalid command"
    );
}

#[test]
fn context_popup_ignores_menu_bar_state_with_colliding_numeric_ids() {
    let menu_bar = MenuSpec::new()
        .command("file.clear", "Clear")
        .command("view.status", "Show status");
    let context = MenuSpec::new()
        .command("edit.copy", "Copy")
        .command("edit.paste", "Paste");
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                for id in ["file.clear", "view.status", "edit.copy", "edit.paste"] {
                    window.on_command(id, |_| {}).expect("register");
                }
                window
                    .on_menu_state(|command| match command.id() {
                        "file.clear" => MenuCommandState::new(false, false),
                        "view.status" => MenuCommandState::new(true, true),
                        _ => command.default_state(),
                    })
                    .expect("register menu state");
                view! { <view /> }
            })?;
            catalog.menu(MAIN, menu_bar)?;
            catalog.context_menu(MAIN, context)?;
            Ok(())
        })
        .expect("declare the colliding menus");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let records = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::new(Cell::new(None));
    let probe = observed.clone();
    host.set_context_menu_presenter(FakeContextMenuPresenter {
        records: records.clone(),
        result: None,
        panic_first: Rc::new(Cell::new(false)),
        during_show: Some(Box::new(move |hwnd, menu| {
            let native = NativeMenu::build_popup(menu).expect("build the popup");
            // 安全：句柄由本闭包持有；只读取菜单项状态。
            let before = unsafe {
                (
                    GetMenuState(native.handle(), 1, MF_BYCOMMAND),
                    GetMenuState(native.handle(), 2, MF_BYCOMMAND),
                )
            };
            // 原生菜单的模态循环会向 owner 发送这条初始化消息。
            // 安全：句柄由本闭包持有；SendMessageW 在本线程同步派发。
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_INITMENUPOPUP,
                    Some(WPARAM(native.handle().0 as usize)),
                    Some(LPARAM(0)),
                );
            }
            // 安全：句柄由本闭包持有；只读取菜单项状态。
            let after = unsafe {
                (
                    GetMenuState(native.handle(), 1, MF_BYCOMMAND),
                    GetMenuState(native.handle(), 2, MF_BYCOMMAND),
                )
            };
            probe.set(Some((before, after)));
        })),
    });

    assert!(send_context_menu(&mut host, Some((10, 10))).is_none());
    assert_eq!(records.borrow().len(), 1, "the popup opened once");
    let Some(((before_copy, before_paste), (after_copy, after_paste))) = observed.get() else {
        panic!("the presenter did not probe the popup");
    };
    assert_eq!(
        (before_copy, before_paste),
        (after_copy, after_paste),
        "the menu-bar state callback must not change the context popup"
    );
    assert_eq!(
        after_copy & MF_GRAYED.0,
        0,
        "popup id 1 stays enabled although menu-bar id 1 is disabled"
    );
    assert_eq!(
        after_paste & MF_CHECKED.0,
        0,
        "popup id 2 stays unchecked although menu-bar id 2 is checked"
    );
}

#[test]
fn a_hidden_window_does_not_open_the_context_menu() {
    let ContextMenuHarness {
        mut host,
        records,
        runs,
    } = context_menu_host(Some("edit.copy"), None, false);
    let window = host.windows[MAIN].ctx;
    host.runtime.hide(window).expect("hide the window");
    assert!(send_context_menu(&mut host, Some((10, 10))).is_none());
    assert!(records.borrow().is_empty(), "a hidden window opens nothing");
    assert_eq!(runs.get(), 0);
    assert!(
        host.context_menu_presenter.is_some(),
        "the presenter was never taken"
    );
}

#[test]
fn a_hidden_host_never_installs_the_native_context_menu_presenter() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                window
                    .on_command("edit.copy", |_| {})
                    .expect("register edit.copy");
                window
                    .on_command("edit.paste", |_| {})
                    .expect("register edit.paste");
                view! { <view /> }
            })?;
            catalog.context_menu(MAIN, context_menu_declaration())?;
            Ok(())
        })
        .expect("declare the hidden context menu host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    assert!(
        host.context_menu_presenter.is_none(),
        "hidden CI installs no native presenter"
    );
    assert!(send_context_menu(&mut host, Some((3, 4))).is_none());
    assert!(host.context_menu_presenter.is_none());
}

#[test]
fn a_context_menu_command_surfaces_cleanup_diagnostics_under_the_command_window() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |window| {
                let open = signal(true);
                window
                    .on_command("edit.remove", move |_| {
                        open.set(false);
                    })
                    .expect("register edit.remove");
                view! {
                    <view>
                        <Show when={open}><PublicCleanupBranch /></Show>
                    </view>
                }
            })?;
            catalog.context_menu(MAIN, MenuSpec::new().command("edit.remove", "Remove"))?;
            Ok(())
        })
        .expect("declare the context menu host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");
    host.set_context_menu_presenter(FakeContextMenuPresenter {
        records: Rc::new(RefCell::new(Vec::new())),
        result: Some("edit.remove"),
        panic_first: Rc::new(Cell::new(false)),
        during_show: None,
    });

    assert!(send_context_menu(&mut host, Some((10, 10))).is_none());
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::CleanupPanicked(panic))
                        if panic.message() == "public cleanup boom"
                )
        }),
        "the context-menu command keeps the window key: {diagnostics:?}"
    );
}

#[test]
fn a_window_without_a_context_menu_leaves_the_presenter_installed() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| view! { <view /> })?;
            Ok(())
        })
        .expect("declare the plain host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    let records = Rc::new(RefCell::new(Vec::new()));
    host.set_context_menu_presenter(FakeContextMenuPresenter {
        records: records.clone(),
        result: None,
        panic_first: Rc::new(Cell::new(false)),
        during_show: None,
    });
    assert!(send_context_menu(&mut host, Some((3, 4))).is_none());
    assert!(records.borrow().is_empty());
    assert!(
        host.context_menu_presenter.is_some(),
        "an undeclared window does not consume the presenter"
    );
}

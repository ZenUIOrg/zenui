//! 尚未归组的宿主测试（GPU、UIA、菜单/托盘、系统偏好、soak 等），留给后续拆分票。

use super::support::*;
use super::*;

#[test]
fn uia_scroll_percent_rounds_to_the_nearest_pixel_and_clamps() {
    assert_eq!(percent_offset(0.0, 101), 0);
    assert_eq!(percent_offset(50.0, 101), 51);
    assert_eq!(percent_offset(100.0, 101), 101);
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::Percent(50.0), 40, 72),
        Some(50)
    );
    assert_eq!(
        scroll_target(100, 100, ScrollCommand::Percent(100.0), 40, 72),
        None,
        "the maximum is a no-op"
    );
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::Percent(-1.0), 40, 72),
        None,
        "NoScroll is not a domain percent"
    );
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::Percent(f64::NAN), 40, 72),
        None
    );
}

#[test]
fn uia_scroll_amounts_use_page_and_line_steps_and_clamp() {
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::PageDown, 40, 72),
        Some(40)
    );
    assert_eq!(
        scroll_target(80, 100, ScrollCommand::PageDown, 40, 72),
        Some(100),
        "large increments clamp at the bottom"
    );
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::PageUp, 40, 72),
        None,
        "page up at the top is a no-op"
    );
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::LineDown, 40, 72),
        Some(72)
    );
    assert_eq!(
        scroll_target(72, 100, ScrollCommand::LineDown, 40, 72),
        Some(100)
    );
    assert_eq!(
        scroll_target(100, 100, ScrollCommand::LineDown, 40, 72),
        None
    );
    assert_eq!(
        scroll_target(0, 100, ScrollCommand::LineDown, 40, 0),
        None,
        "a disabled wheel line setting maps to no line movement"
    );
}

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
    fn add(&mut self, request: TrayIconRequest) -> Result<(), HostError> {
        self.calls.borrow_mut().adds.push((
            request.hwnd(),
            request.icon(),
            request.callback_message(),
        ));
        Ok(())
    }

    fn update(&mut self, request: TrayTooltipRequest<'_>) -> Result<(), HostError> {
        self.calls
            .borrow_mut()
            .updates
            .push((request.hwnd(), request.tooltip().to_owned()));
        Ok(())
    }

    fn remove(&mut self, hwnd: HWND) -> Result<(), HostError> {
        self.calls.borrow_mut().removes.push(hwnd);
        Ok(())
    }

    fn show_menu(
        &mut self,
        request: TrayMenuRequest<'_>,
    ) -> Result<Option<&'static str>, HostError> {
        if self.panic_first.replace(false) {
            panic!("the fake tray presenter failed");
        }
        self.calls.borrow_mut().menus.push((
            request.hwnd(),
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

#[test]
fn resizing_relayouts_the_scene_and_surface() {
    let mut host = open_host();
    host.render().expect("render");
    let before = host.scene(MAIN).expect("scene").viewport().width();

    host.resize(MAIN, 640, 480).expect("resize");
    let scene = host.scene(MAIN).expect("scene");
    let scale = scene.viewport().scale();
    assert!(
        (scene.viewport().width() - 640.0).abs() < 2.0,
        "the viewport follows the new logical width"
    );
    assert!(
        (scene.viewport().width() * scale - 640.0 * scale).abs() < 2.0,
        "logical width times scale stays the physical width"
    );
    assert_eq!(
        scene.elements()[0].rect().width,
        scene.viewport().width(),
        "the root fills the resized viewport"
    );
    assert!(before > 0.0);

    let (width, height) = client_size(host.windows[MAIN].hwnd()).expect("client size");
    let frame = host.read_frame(MAIN).expect("frame after resize");
    assert_eq!((frame.width(), frame.height()), (width, height));
}

#[test]
fn get_dpi_scaled_size_preserves_the_logical_client_size() {
    let mut host = open_host();
    host.resize(MAIN, 640, 480).expect("resize");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let new_dpi = 192;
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

    // 640×480 逻辑客户区在 192 DPI 下是 1280×960 物理像素；
    // 目标外框由系统按新 DPI 的窗口样式加出。
    let mut outer = RECT {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 960,
    };
    // 安全：outer 是本地值；样式与窗口创建时一致。
    unsafe {
        AdjustWindowRectExForDpi(
            &mut outer,
            WS_OVERLAPPEDWINDOW,
            false,
            WINDOW_EX_STYLE::default(),
            new_dpi,
        )
    }
    .expect("frame metrics");
    assert_eq!(
        (size.cx, size.cy),
        (outer.right - outer.left, outer.bottom - outer.top),
        "the candidate outer size keeps the logical client size"
    );
}

#[test]
fn resizing_to_zero_renders_nothing_and_refuses_readback() {
    let mut host = open_host();
    host.resize(MAIN, 0, 0).expect("zero resize");
    assert!(
        matches!(host.read_frame(MAIN), Err(HostError::Readback(_))),
        "a zero client area cannot be read back"
    );
    host.resize(MAIN, 320, 240).expect("restore size");
    let frame = host.read_frame(MAIN).expect("frame after restore");
    assert!(frame.width() > 0 && frame.height() > 0);
}

/// 已提交场景的粗略签名：元素几何与字形数量。
fn scene_signature(host: &Host) -> Vec<(f32, f32, f32, f32, usize)> {
    host.scene(MAIN)
        .expect("scene")
        .elements()
        .iter()
        .map(|element| {
            let rect = element.rect();
            (
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                element.text().iter().map(|run| run.glyphs().len()).sum(),
            )
        })
        .collect()
}

fn assert_skipped_present_keeps_damage(status: wgpu::CurrentSurfaceTexture) {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.render().expect("present the initial frame");
    let before = scene_signature(&host);
    let presented = host.windows.get(MAIN).expect("window").snapshot_revision;

    host.runtime
        .input("What needs to be done?", "A")
        .expect("change the snapshot");
    assert_ne!(
        host.runtime.presentation_revision(),
        presented,
        "the runtime snapshot changed"
    );

    host.forced_surface_statuses.push_back(status);
    host.render().expect("a skipped present is not an error");

    let window = host.windows.get(MAIN).expect("window");
    assert_eq!(
        window.snapshot_revision, presented,
        "the skipped render does not advance the cache revision"
    );
    assert!(window.paint_requested, "the skipped frame stays pending");
    assert_eq!(
        scene_signature(&host),
        before,
        "the presented scene stays on screen"
    );

    host.repaint_changed_windows()
        .expect("the pending paint presents the new frame");
    let window = host.windows.get(MAIN).expect("window");
    assert_eq!(
        window.snapshot_revision,
        host.runtime.presentation_revision(),
        "a successful present advances the revision"
    );
    assert!(!window.paint_requested, "a present clears the damage");
    assert_ne!(scene_signature(&host), before, "the new frame is presented");
}

#[test]
fn a_timeout_present_keeps_the_scene_and_paint_pending() {
    assert_skipped_present_keeps_damage(wgpu::CurrentSurfaceTexture::Timeout);
}

#[test]
fn an_occluded_present_keeps_the_scene_and_paint_pending() {
    assert_skipped_present_keeps_damage(wgpu::CurrentSurfaceTexture::Occluded);
}

#[test]
fn a_lost_present_rebuilds_and_presents_the_pending_frame() {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.render().expect("present the initial frame");
    let before = scene_signature(&host);
    let generation = host.device_generation;

    host.runtime
        .input("What needs to be done?", "A")
        .expect("change the snapshot");
    host.forced_surface_statuses
        .push_back(wgpu::CurrentSurfaceTexture::Lost);
    host.render()
        .expect("the lost surface recovers and presents");

    assert_eq!(host.device_generation, generation + 1);
    assert!(!host.windows.get(MAIN).expect("window").paint_requested);
    assert_ne!(
        scene_signature(&host),
        before,
        "the rebuild presents the pending frame"
    );
}

#[test]
fn a_zero_size_window_keeps_paint_pending() {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.render().expect("present the initial frame");
    let presented = host.windows.get(MAIN).expect("window").snapshot_revision;

    host.runtime
        .input("What needs to be done?", "A")
        .expect("change the snapshot");
    host.resize(MAIN, 0, 0).expect("zero resize");

    let window = host.windows.get(MAIN).expect("window");
    assert_eq!(
        window.snapshot_revision, presented,
        "no frame is presented at zero size"
    );
    assert!(window.paint_requested, "the zero-size frame stays pending");

    host.resize(MAIN, 320, 240).expect("restore the size");
    let window = host.windows.get(MAIN).expect("window");
    assert_eq!(
        window.snapshot_revision,
        host.runtime.presentation_revision(),
        "the restored window presents the pending frame"
    );
    assert!(
        !window.paint_requested,
        "the restore present clears the damage"
    );
}

#[test]
fn a_readback_does_not_consume_the_skipped_damage() {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.render().expect("present the initial frame");
    let presented = host.windows.get(MAIN).expect("window").snapshot_revision;
    host.runtime
        .input("What needs to be done?", "A")
        .expect("change the snapshot");

    host.forced_surface_statuses
        .push_back(wgpu::CurrentSurfaceTexture::Timeout);
    host.render().expect("a skipped present is not an error");
    assert_eq!(
        host.windows.get(MAIN).expect("window").snapshot_revision,
        presented
    );
    assert!(host.windows.get(MAIN).expect("window").paint_requested);

    host.read_frame(MAIN)
        .expect("read the pending frame offscreen");
    let window = host.windows.get(MAIN).expect("window");
    assert!(
        window.paint_requested,
        "an offscreen readback does not consume the damage"
    );
    assert_eq!(
        window.snapshot_revision,
        host.runtime.presentation_revision(),
        "the readback syncs the build cache"
    );

    host.repaint_changed_windows()
        .expect("the pending paint presents after the readback");
    assert!(!host.windows.get(MAIN).expect("window").paint_requested);
}

#[test]
fn a_transient_paint_survives_a_skipped_present() {
    let mut host = open_host();
    host.render().expect("present the initial frame");
    let (center, scale) = {
        let scene = host.scene(MAIN).expect("scene");
        let viewport = scene.viewport();
        (
            Point::new(viewport.width() / 2.0, viewport.height() / 2.0),
            viewport.scale(),
        )
    };
    let x = (center.x * scale) as i32;
    let y = (center.y * scale) as i32;
    let lparam = LPARAM((x as isize & 0xffff) | ((y as isize & 0xffff) << 16));

    // 消息触发的重绘正好遇到遮挡：hover 请求保留到下一次绘制。
    host.forced_surface_statuses
        .push_back(wgpu::CurrentSurfaceTexture::Occluded);
    // `send_msg` 会跑两遍重绘：窗口过程内一次，返回后再一次。
    host.forced_surface_statuses
        .push_back(wgpu::CurrentSurfaceTexture::Occluded);
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEMOVE,
            lParam: lparam,
            ..Default::default()
        },
    );
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "the skipped hover stays pending"
    );
    assert!(
        !host
            .scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .any(|element| element.hovered()),
        "the hover is not committed before a present"
    );

    host.repaint_changed_windows()
        .expect("the transient paint presents on the next pass");
    assert!(!host.windows.get(MAIN).expect("window").paint_requested);
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .any(|element| element.hovered()),
        "the hover visual is presented"
    );
}

#[test]
fn every_scene_commit_replaces_the_publication_atomically() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let first = host.accessibility_tree(MAIN).expect("tree");
    with_main(&mut host, |host, window| {
        host.explicit_scroll(window, 40);
        Ok(())
    });
    host.render().expect("scroll frame");
    let second = host.accessibility_tree(MAIN).expect("tree");
    assert!(
        !Arc::ptr_eq(&first, &second),
        "a scroll commit publishes a new immutable tree instead of mutating the old one"
    );
    let old_draft = first
        .find_name("What needs to be done?")
        .expect("the draft in the old tree");
    let new_draft = second
        .find_name("What needs to be done?")
        .expect("the draft in the new tree");
    assert_ne!(
        first.logical_rect(old_draft).y,
        second.logical_rect(new_draft).y,
        "the old publication keeps its pre-scroll geometry"
    );
}

#[test]
fn a_close_pending_window_never_publishes_or_keeps_actions() {
    let mut host = open_host();
    host.render().expect("render the window");
    let (snapshot, scene) = {
        let window = host.windows.get_mut(MAIN).expect("window");
        (
            window.last_snapshot.take().expect("the cached snapshot"),
            window.scene.take().expect("the committed scene"),
        )
    };
    let node = snapshot
        .find_label("What needs to be done?")
        .expect("the draft")
        .id();
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node })
    );
    host.windows.get_mut(MAIN).expect("window").close_requested = true;
    host.sync_accessibility();
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a closing window clears its publication"
    );
    with_main(&mut host, |host, window| {
        commit_scene(host, window, &snapshot, scene);
        Ok(())
    });
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a closing window never republishes a tree"
    );
    assert!(
        host.windows[MAIN].accessibility.take_actions().is_empty(),
        "closing clears pending provider actions"
    );
}

#[test]
fn a_zero_client_area_clears_the_publication() {
    let mut host = open_host();
    host.render().expect("render the window");
    assert!(host.accessibility_tree(MAIN).is_some());
    host.resize(MAIN, 0, 0).expect("zero resize");
    host.render().expect("zero frame");
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a zero client area publishes no tree"
    );
}

#[test]
fn a_hidden_window_never_republishes_a_tree() {
    let mut host = open_host();
    host.render().expect("render the window");
    assert!(
        host.accessibility_tree(MAIN).is_some(),
        "a visible window publishes"
    );
    let snapshot = host
        .windows
        .get_mut(MAIN)
        .expect("window")
        .last_snapshot
        .take()
        .expect("the cached snapshot");
    let scene = host
        .windows
        .get_mut(MAIN)
        .expect("window")
        .scene
        .take()
        .expect("the committed scene");
    host.hide(MAIN).expect("hide the window");
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "hiding clears the publication"
    );
    // 任何提交路径（包括缓存重绘）都不能把隐藏窗口的树重新发布。
    with_main(&mut host, |host, window| {
        commit_scene(host, window, &snapshot, scene);
        Ok(())
    });
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a hidden window never republishes a tree"
    );
}

#[test]
fn accessibility_records_the_published_snapshot_revision() {
    let mut host = open_host();
    host.render().expect("render");
    let window = host.windows.get(MAIN).expect("window");
    let published = window
        .accessibility
        .last_published_revision()
        .expect("a published revision");
    assert_eq!(
        published,
        host.runtime
            .presentation_revision_of(window.ctx)
            .expect("revision"),
        "UIA records the revision of the snapshot it published"
    );
    assert!(
        window.accessibility.tree().is_some(),
        "the published tree and its revision travel together"
    );

    host.runtime
        .input("What needs to be done?", "revision row")
        .expect("input");
    host.runtime.submit("Add task").expect("add a row");
    host.render().expect("republish");
    let window = host.windows.get(MAIN).expect("window");
    let next = window
        .accessibility
        .last_published_revision()
        .expect("the republished revision");
    assert!(next > published, "a scene commit advances the publication");
    assert_eq!(
        next,
        host.runtime
            .presentation_revision_of(window.ctx)
            .expect("revision")
    );
}

#[test]
fn accessibility_tree_maps_roles_names_and_states() {
    let mut host = open_host();
    host.render().expect("render");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert_eq!(tree.root().control_type(), ControlType::Window);
    assert_eq!(tree.root().name(), "ZenUI Todo");
    assert!(tree.root().node_id().is_none());

    let form = tree.find_name("Add task").expect("the add form");
    assert_eq!(form.control_type(), ControlType::Group);
    let input = tree
        .find_name("What needs to be done?")
        .expect("the draft input");
    assert_eq!(input.control_type(), ControlType::Edit);
    assert!(input.focusable(), "a mounted text input is focusable");

    let toolbar = tree
        .iter()
        .find(|node| node.control_type() == ControlType::ToolBar)
        .expect("a toolbar");
    assert!(
        tree.children(toolbar)
            .any(|node| node.name() == "Reverse" && node.control_type() == ControlType::Button),
        "toolbar children expose their text as names"
    );

    assert_eq!(
        tree.find_name("All").and_then(|node| node.toggle_state()),
        Some(true),
        "aria:pressed maps to the toggle state"
    );
    assert_eq!(
        tree.find_name("Active")
            .and_then(|node| node.toggle_state()),
        Some(false)
    );
    let checkbox = tree
        .find_name("Complete Write tests")
        .expect("the completed task checkbox");
    assert_eq!(checkbox.control_type(), ControlType::CheckBox);
    assert_eq!(checkbox.toggle_state(), Some(true));
    assert!(tree.find_name("Delete Write tests").is_some());
    assert_eq!(
        tree.find_name("Write tests")
            .map(|node| node.control_type()),
        Some(ControlType::Text),
        "text elements keep their own accessible node"
    );
    assert!(tree.find_name("Nothing here yet").is_none());

    let bounds = tree.bounds(form, (0, 0));
    let logical = tree.logical_rect(form);
    assert!((bounds.width - f64::from(logical.width) * f64::from(tree.scale())).abs() < 0.01);
}

#[test]
fn scrolling_updates_accessibility_bounds_and_keeps_runtime_ids() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render");
    let max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(
        max >= 100,
        "the demo content is taller than the small viewport: {max}"
    );

    let before = host.accessibility_tree(MAIN).expect("published tree");
    let form = before.find_name("Add task").expect("the add form");
    let node = form.node_id().expect("a node id");
    let runtime_id = form.runtime_id().expect("a runtime id");
    let top = before.logical_rect(form).y;

    host.windows
        .get_mut(MAIN)
        .expect("a live window")
        .scroll_offset = 100;
    host.render().expect("render after scrolling");

    let after = host.accessibility_tree(MAIN).expect("republished tree");
    let moved = after.node(node).expect("the form stays mounted");
    assert_eq!(
        moved.runtime_id(),
        Some(runtime_id),
        "runtime ids are stable"
    );
    assert!(
        (after.logical_rect(moved).y - (top - 100.0)).abs() < 0.5,
        "bounds follow the applied scroll offset"
    );
    assert!(moved.offscreen(), "the scrolled form leaves the viewport");
}

#[test]
fn scroll_pattern_reports_vertical_geometry_and_horizontal_no_scroll() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let scene = host.scene(MAIN).expect("scene");
    let max = scene.max_scroll_offset();
    let viewport = scene.viewport().height();
    let content = scene.content_extent().height;
    assert!(max >= 100, "the demo content is taller than the viewport");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let geometry = tree.scroll_geometry();
    assert_eq!(geometry.max_offset(), max);
    assert!(geometry.vertically_scrollable());
    assert_close(
        geometry.vertical_view_size(),
        f64::from(viewport) / f64::from(content) * 100.0,
    );
    assert_eq!(geometry.vertical_scroll_percent(), Some(0.0));

    let scroll = scroll_pattern(&mut host);
    assert!(
        unsafe { scroll.VerticallyScrollable() }
            .expect("vertical")
            .as_bool()
    );
    assert!(
        !unsafe { scroll.HorizontallyScrollable() }
            .expect("horizontal")
            .as_bool()
    );
    assert_eq!(
        unsafe { scroll.HorizontalScrollPercent() }.expect("horizontal percent"),
        UIA_ScrollPatternNoScroll
    );
    assert_eq!(
        unsafe { scroll.HorizontalViewSize() }.expect("horizontal view size"),
        UIA_ScrollPatternNoScroll
    );
    assert_close(
        unsafe { scroll.VerticalViewSize() }.expect("vertical view size"),
        f64::from(viewport) / f64::from(content) * 100.0,
    );
    assert_eq!(
        unsafe { scroll.VerticalScrollPercent() }.expect("vertical percent"),
        0.0
    );
}

#[test]
fn scroll_pattern_set_percent_rounds_and_clamps() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(max >= 2, "the percent mapping needs a real range");
    let scroll = scroll_pattern(&mut host);

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }.expect("queue half");
    host.pump().expect("drain the half scroll");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        percent_offset(50.0, max)
    );
    let percent = unsafe { scroll.VerticalScrollPercent() }.expect("vertical percent");
    assert_close(
        percent,
        f64::from(percent_offset(50.0, max)) / f64::from(max) * 100.0,
    );

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }.expect("queue end");
    host.pump().expect("drain the end scroll");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), max);
    let end = unsafe { scroll.VerticalScrollPercent() }.expect("vertical percent");
    assert_close(end, 100.0);
    assert!(
        host.accessibility_tree(MAIN)
            .expect("tree")
            .find_name("Add task")
            .expect("the add form")
            .offscreen(),
        "UIA bounds/IsOffscreen follow the translated scene at the end offset"
    );

    let before = host.scene(MAIN).expect("scene").scroll_offset();
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.1) }
        .expect_err("out-of-range percent");
    assert_invalid_operation(error);
    let error = unsafe { scroll.SetScrollPercent(0.0, 50.0) }.expect_err("horizontal percent");
    assert_invalid_operation(error);
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, f64::NAN) }
        .expect_err("NaN percent");
    assert_invalid_operation(error);
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        before,
        "rejected percents leave the offset untouched"
    );

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, UIA_ScrollPatternNoScroll) }
        .expect("NoScroll is a no-op");
    host.pump().expect("drain the no-op");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), max);
}

#[test]
fn scroll_pattern_revalidates_a_queued_percent_against_the_current_scene() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    let first_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(first_max > 0);
    let scroll = scroll_pattern(&mut host);
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }
        .expect("queue the end scroll");

    host.resize(MAIN, 320, 160).expect("grow the window");
    let second_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(
        second_max > 0 && second_max < first_max,
        "the scene changed before the queued action drained"
    );
    host.pump().expect("drain the queued scroll");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        second_max,
        "the UI thread remaps the percent against the current scene"
    );
}

#[test]
fn scroll_pattern_amounts_match_page_and_line_steps_and_clamp() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    host.windows.get_mut(MAIN).expect("the window").wheel = wheel(WheelLines::Lines(3));
    let scene = host.scene(MAIN).expect("scene");
    let max = scene.max_scroll_offset();
    let page = page_step(Some(scene));
    assert!(max >= page + 72, "the test needs room for both steps");
    let scroll = scroll_pattern(&mut host);

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement) }
        .expect("page down");
    host.pump().expect("drain page down");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), page);

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement) }
        .expect("line down");
    host.pump().expect("drain line down");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        page + 72,
        "the small increment uses the wheel line step"
    );

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallDecrement) }.expect("line up");
    host.pump().expect("drain line up");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        page,
        "the small decrement uses the wheel line step"
    );

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeDecrement) }.expect("page up");
    host.pump().expect("drain page up");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);

    let before = host.scene(MAIN).expect("scene").scroll_offset();
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_NoAmount) }.expect("no amount");
    host.pump().expect("drain no amount");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), before);

    let error = unsafe { scroll.Scroll(ScrollAmount_LargeIncrement, ScrollAmount_NoAmount) }
        .expect_err("horizontal scrolling is not exposed");
    assert_invalid_operation(error);
    let error = unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount(99)) }
        .expect_err("unknown vertical amount");
    assert_invalid_operation(error);

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }.expect("go to end");
    host.pump().expect("drain end scroll");
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement) }
        .expect("page down at the end");
    host.pump().expect("drain clamped page down");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        max,
        "large increments never overscroll"
    );
}

#[test]
fn scroll_pattern_changes_only_the_presentation_offset() {
    let (mut host, _probe) = open_uia_probe();
    host.resize(MAIN, 320, 100).expect("shrink the probe");
    host.render().expect("render the probe");
    assert!(
        host.scene(MAIN).expect("scene").max_scroll_offset() > 0,
        "the probe has scrollable content"
    );
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();
    host.runtime.focus_node(node).expect("focus the field");
    host.runtime
        .set_selection_node(node, 1, 2)
        .expect("place the selection");
    host.render().expect("render the focused field");
    with_main(&mut host, |host, window| {
        host.ime_start(window).expect("start the composition");
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
            .expect("preedit");
        window.reveal_requested = false;
        Ok(())
    });
    host.render().expect("render the composition");
    host.pump().expect("settle the composition");
    host.render().expect("render the settled composition");

    let before_snapshot = host.presentation(MAIN).expect("snapshot").clone();
    let builds = host.runtime.presentation_builds();
    let counters = host.runtime.counters();
    let revision = host.runtime.presentation_revision();
    let before_tree = host.accessibility_tree(MAIN).expect("tree");
    let before_node = before_tree.node(node).expect("field node");
    let runtime_id = before_node.runtime_id().expect("runtime id");
    let top = before_tree.logical_rect(before_node).y;
    let scroll = scroll_pattern(&mut host);

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 25.0) }
        .expect("queue a small scroll");
    host.pump().expect("drain the scroll");

    assert_eq!(
        host.runtime.presentation_builds(),
        builds,
        "UIA scrolling reuses the committed snapshot"
    );
    assert_eq!(
        host.runtime.counters(),
        counters,
        "UIA scrolling leaves runtime counters flat"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "UIA scrolling does not advance the presentation revision"
    );
    assert_eq!(
        host.presentation(MAIN).expect("snapshot"),
        before_snapshot,
        "focus, selection, draft and composition are unchanged"
    );
    assert!(
        !host.windows[MAIN].reveal_requested,
        "UIA scrolling does not request reveal"
    );
    let offset = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(offset > 0, "the scroll was applied");
    let after_tree = host.accessibility_tree(MAIN).expect("tree");
    let after_node = after_tree.node(node).expect("field node stays mounted");
    assert_eq!(after_node.runtime_id(), Some(runtime_id));
    assert!(
        (after_tree.logical_rect(after_node).y - (top - offset as f32)).abs() < 0.5,
        "UIA bounds follow the applied offset"
    );
}

#[test]
fn scroll_pattern_rejects_zero_maximum_hidden_and_disabled_targets() {
    let mut zero = open_two_input_host();
    zero.render().expect("render the short window");
    assert_eq!(zero.scene(MAIN).expect("scene").max_scroll_offset(), 0);
    let scroll = scroll_pattern(&mut zero);
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }
        .expect_err("zero maximum");
    assert_invalid_operation(error);
    let error = unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement) }
        .expect_err("zero maximum");
    assert_invalid_operation(error);

    let mut hidden = open_host();
    hidden.resize(MAIN, 320, 100).expect("shrink the window");
    hidden.render().expect("render the small window");
    let scroll = scroll_pattern(&mut hidden);
    hidden.hide(MAIN).expect("hide the window");
    let error = unsafe { scroll.VerticallyScrollable() }.expect_err("hidden tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }
        .expect_err("hidden window");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let mut disabled = open_host();
    disabled.resize(MAIN, 320, 100).expect("shrink the window");
    disabled.render().expect("render the small window");
    let scroll = scroll_pattern(&mut disabled);
    disabled
        .set_native_enabled(MAIN, false)
        .expect("disable the window");
    disabled.render().expect("render the disabled window");
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }
        .expect_err("disabled window");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let mut closing = open_host();
    closing.resize(MAIN, 320, 100).expect("shrink the window");
    closing.render().expect("render the small window");
    let builds = closing.runtime.presentation_builds();
    let counters = closing.runtime.counters();
    let revision = closing.runtime.presentation_revision();
    with_main(&mut closing, |host, window| {
        window.close_requested = true;
        host.apply_accessibility_scroll(window, ScrollCommand::Percent(50.0));
        Ok(())
    });
    assert_eq!(closing.scene(MAIN).expect("scene").scroll_offset(), 0);
    assert_eq!(closing.runtime.presentation_builds(), builds);
    assert_eq!(closing.runtime.counters(), counters);
    assert_eq!(closing.runtime.presentation_revision(), revision);
}

#[test]
fn scroll_pattern_is_only_exposed_on_the_window_root() {
    let mut host = open_host();
    host.render().expect("render");
    let root = root_fragment(&mut host);
    let simple: IRawElementProviderSimple = root.cast().expect("simple root");
    let _: IScrollProvider = pattern(&simple, UIA_ScrollPatternId);
    let node = provider_named(&root, "What needs to be done?");
    assert!(
        unsafe { node.GetPatternProvider(UIA_ScrollPatternId) }.is_err(),
        "nodes do not expose ScrollPattern"
    );
    assert!(
        unsafe { simple.GetPatternProvider(UIA_ScrollItemPatternId) }.is_err(),
        "ScrollItemPattern is deferred"
    );
    assert!(
        unsafe { node.GetPatternProvider(UIA_ScrollItemPatternId) }.is_err(),
        "ScrollItemPattern is deferred for nodes too"
    );
}

#[test]
fn spacer_views_are_transparent_for_accessibility() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                view! {
                    <view role="spacer">
                        <button id="inner-button" aria:label="Inner">"Go"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert!(
        tree.iter().all(|node| node.tag() != "view"),
        "spacer layout views do not become accessibility nodes"
    );
    let inner = tree.find_name("Inner").expect("the inner button");
    assert_eq!(inner.control_type(), ControlType::Button);
    assert_eq!(inner.automation_id(), "inner-button");
    assert!(
        tree.children(tree.root())
            .any(|node| node.node_id() == inner.node_id()),
        "the inner button is re-parented to the root"
    );
}

#[test]
fn details_is_an_independent_accessibility_root() {
    let mut host = open_host();
    host.render().expect("render");
    host.show(zenui_demo::DETAILS_WINDOW)
        .expect("show the details window");
    host.render().expect("render details");

    let details = host
        .accessibility_tree(zenui_demo::DETAILS_WINDOW)
        .expect("a details tree");
    assert_eq!(details.root().name(), "ZenUI Details");
    assert!(details.find_name("Details rows").is_some());
    assert_eq!(
        host.accessibility_tree(MAIN)
            .expect("a main tree")
            .root()
            .name(),
        "ZenUI Todo",
        "each window publishes its own root"
    );
}

#[test]
fn the_root_provider_reports_identity_and_rejects_stale_publications() {
    let mut host = open_host();
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let provider = host.accessibility_provider(hwnd).expect("a root provider");

    let options = unsafe { provider.ProviderOptions() }.expect("provider options");
    assert_eq!(options, ProviderOptions_ServerSideProvider);
    let name = unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }.expect("name");
    // 安全：provider 返回的 VT_BSTR 由这个 VARIANT 持有。
    let name = unsafe { &name.Anonymous.Anonymous.Anonymous.bstrVal }.to_string();
    assert_eq!(name, "ZenUI Todo");

    let fragment: IRawElementProviderFragment = provider.cast().expect("fragment");
    let child =
        unsafe { fragment.Navigate(NavigateDirection_FirstChild) }.expect("the root has children");
    let runtime = unsafe { child.GetRuntimeId() }.expect("a runtime id");
    let mut first = 0i32;
    // 安全：runtime 是 UIA 返回的两元素 SAFEARRAY。
    unsafe {
        SafeArrayGetElement(runtime, &0, (&mut first as *mut i32).cast()).expect("element");
        let _ = SafeArrayDestroy(runtime);
    }
    assert_eq!(first, UiaAppendRuntimeId as i32);

    host.hide(MAIN).expect("hide");
    let error = unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }
        .expect_err("a hidden window has no published tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
}

#[test]
fn invoke_and_toggle_patterns_enqueue_one_command_each_in_order() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let act = provider_named(&root, "Act");
    let flag = provider_named(&root, "Flag");
    let caption = provider_named(&root, "Caption");
    let invoke: IInvokeProvider = pattern(&act, UIA_InvokePatternId);
    let toggle: IToggleProvider = pattern(&flag, UIA_TogglePatternId);
    assert!(
        unsafe { caption.GetPatternProvider(UIA_InvokePatternId) }.is_err(),
        "pattern presence comes from mounted actions, not the tag"
    );
    assert!(
        unsafe { act.GetPatternProvider(UIA_TogglePatternId) }.is_err(),
        "a button without a change handler has no toggle pattern"
    );
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("initial state"),
        ToggleState_Off
    );

    unsafe { invoke.Invoke() }.expect("queue invoke");
    unsafe { toggle.Toggle() }.expect("queue toggle");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "provider calls only enqueue"
    );
    assert!(probe.changes.lock().expect("changes").is_empty());

    host.pump().expect("drain the queued actions");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        1,
        "Invoke runs the click handler once"
    );
    assert_eq!(
        *probe.changes.lock().expect("changes"),
        [true],
        "Toggle runs one change"
    );
    assert_eq!(
        *probe.events.lock().expect("events"),
        ["click", "change"],
        "actions drain in queue order"
    );
    assert_eq!(
        host.accessibility_tree(MAIN)
            .expect("published tree")
            .find_name("Flag")
            .and_then(|node| node.toggle_state()),
        Some(true)
    );
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("state after toggling"),
        ToggleState_On
    );

    unsafe { toggle.Toggle() }.expect("queue the reverse toggle");
    host.pump().expect("drain");
    assert_eq!(*probe.changes.lock().expect("changes"), [true, false]);
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("state after the reverse toggle"),
        ToggleState_Off
    );
}

#[test]
fn actions_report_unavailable_for_disabled_stale_and_hidden_targets() {
    // 静态禁用的控件：provider 在调用线程上直接报告不可用。
    let mut disabled_host = open_disabled_probe();
    let root = root_fragment(&mut disabled_host);
    let dead = provider_named(&root, "Dead");
    let invoke: IInvokeProvider = pattern(&dead, UIA_InvokePatternId);
    let error = unsafe { invoke.Invoke() }.expect_err("disabled targets are unavailable");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    let locked = provider_named(&root, "Locked");
    let value: IValueProvider = pattern(&locked, UIA_ValuePatternId);
    assert_eq!(unsafe { value.IsReadOnly() }.expect("read-only").0, 1);
    let error =
        unsafe { value.SetValue(w!("blocked")) }.expect_err("disabled inputs are read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    disabled_host.pump().expect("drain the rejected actions");

    // 先取到 provider，再让目标卸载：旧 provider 必须报告不可用。
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let ephemeral = provider_named(&root, "Ephemeral");
    let ephemeral_invoke: IInvokeProvider = pattern(&ephemeral, UIA_InvokePatternId);
    let hide = provider_named(&root, "Hide");
    let hide_invoke: IInvokeProvider = pattern(&hide, UIA_InvokePatternId);
    unsafe { hide_invoke.Invoke() }.expect("queue hiding the ephemeral button");
    host.pump().expect("drain the hide");
    assert!(
        host.accessibility_tree(MAIN)
            .expect("published tree")
            .find_name("Ephemeral")
            .is_none(),
        "the gated button is unmounted"
    );
    let error = unsafe { ephemeral_invoke.Invoke() }.expect_err("stale targets are unavailable");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let act = provider_named(&root, "Act");
    let act_invoke: IInvokeProvider = pattern(&act, UIA_InvokePatternId);
    host.pump().expect("drain the rejected actions");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "rejected actions run no handler"
    );

    host.hide(MAIN).expect("hide the window");
    let error = unsafe { act_invoke.Invoke() }.expect_err("hidden windows have no tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    host.pump().expect("drain after hiding");
    assert_eq!(probe.clicks.load(Ordering::SeqCst), 0);
}

#[test]
fn queued_actions_are_revalidated_against_the_latest_snapshot() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let act = provider_named(&root, "Act");
    let disable = provider_named(&root, "Disable");
    let act_invoke: IInvokeProvider = pattern(&act, UIA_InvokePatternId);
    let disable_invoke: IInvokeProvider = pattern(&disable, UIA_InvokePatternId);

    // provider 在入队时看到的目标仍然启用；中间的动作会禁用它。
    unsafe { act_invoke.Invoke() }.expect("queue the first click");
    unsafe { disable_invoke.Invoke() }.expect("queue disabling the button");
    unsafe { act_invoke.Invoke() }.expect("queue a click that becomes invalid");
    assert_eq!(probe.clicks.load(Ordering::SeqCst), 0);

    host.pump().expect("drain in order");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        1,
        "the UI thread drops the click queued before the disable"
    );
    assert_eq!(
        *probe.events.lock().expect("events"),
        ["click", "disable"],
        "the disabled target runs no handler"
    );
    assert!(
        !host
            .accessibility_tree(MAIN)
            .expect("published tree")
            .find_name("Act")
            .expect("the button")
            .enabled(),
        "the republished tree reports the disabled button"
    );
}

#[test]
fn value_pattern_replaces_the_draft_once_and_records_one_undo() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let value: IValueProvider = pattern(&field, UIA_ValuePatternId);
    assert_eq!(unsafe { value.Value() }.expect("value").to_string(), "old");
    assert_eq!(unsafe { value.IsReadOnly() }.expect("writable").0, 0);

    unsafe { value.SetValue(w!("new value")) }.expect("queue the replacement");
    assert!(probe.inputs.lock().expect("inputs").is_empty());
    host.pump().expect("drain the replacement");
    assert_eq!(
        *probe.inputs.lock().expect("inputs"),
        [String::from("new value")],
        "SetValue dispatches exactly one input"
    );

    let snapshot = host.presentation(MAIN).expect("snapshot");
    let input = snapshot.find_label("Field").expect("the draft input");
    assert_eq!(input.text_value(), Some("new value"));
    assert_eq!(input.edit().expect("text input").caret(), 9);
    let node = input.id();

    host.runtime.undo_node(node).expect("undo the replacement");
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .node(node)
            .expect("input")
            .text_value(),
        Some("old"),
        "one undo restores the value before the replacement"
    );
    host.runtime
        .undo_node(node)
        .expect("a second undo is a no-op");
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .node(node)
            .expect("input")
            .text_value(),
        Some("old"),
        "the replacement recorded exactly one undo entry"
    );
    assert_eq!(
        *probe.inputs.lock().expect("inputs"),
        [String::from("new value"), String::from("old")],
        "the replacement and the undo each dispatch one input"
    );

    // 组合期间：provider 仍按旧树入队，UI 线程按最新快照拒绝。
    host.runtime
        .compose_start_node(node)
        .expect("start composition");
    host.runtime
        .compose_update_node(node, "ka")
        .expect("update the preedit");
    unsafe { value.SetValue(w!("blocked")) }.expect("the stale tree looks writable");
    host.pump().expect("drain the composing action");
    assert_eq!(
        probe.inputs.lock().expect("inputs").len(),
        2,
        "no input is dispatched while composing"
    );

    host.render().expect("republish the composition");
    assert_eq!(unsafe { value.IsReadOnly() }.expect("read-only").0, 1);
    let error =
        unsafe { value.SetValue(w!("blocked")) }.expect_err("a composing input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
}

#[test]
fn set_focus_only_queues_a_focusable_target_and_never_steals_foreground() {
    let (mut host, _probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let fragment: IRawElementProviderFragment = field.cast().expect("fragment");
    assert!(host.presentation(MAIN).expect("snapshot").focus().is_none());

    unsafe { fragment.SetFocus() }.expect("queue focus for the focusable input");
    host.pump().expect("drain");
    assert!(
        host.presentation(MAIN).expect("snapshot").focus().is_none(),
        "a background window does not move runtime focus"
    );

    let caption = provider_named(&root, "Caption");
    let caption: IRawElementProviderFragment = caption.cast().expect("fragment");
    let error = unsafe { caption.SetFocus() }.expect_err("text is not focusable");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
}

#[test]
fn text_pattern_reads_the_document_and_selection_in_utf16_offsets() {
    let (mut host, _probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    assert_eq!(
        unsafe { text.SupportedTextSelection() }.expect("supported selection"),
        SupportedTextSelection_Single
    );
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert_eq!(range_text(&document), "old");
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let field_node = tree.find_name("Field").expect("the field");
    assert_range_rectangles(&host, &document, &[tree.logical_rect(field_node)]);
    assert_eq!(
        unsafe { document.GetText(2) }.expect("prefix").to_string(),
        "ol"
    );
    assert_eq!(
        unsafe { document.GetText(0) }
            .expect("empty prefix")
            .to_string(),
        ""
    );
    let visible = unsafe { text.GetVisibleRanges() }.expect("visible ranges");
    assert_eq!(range_text(&text_range_at(visible, 0)), "old");
    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let selection = text_range_at(ranges, 0);
    assert_eq!(range_text(&selection), "");
    assert!(
        rect_values(&selection).is_empty(),
        "an unfocused input has no caret geometry"
    );

    let value: IValueProvider = pattern(&field, UIA_ValuePatternId);
    unsafe { value.SetValue(w!("a中🙂e\u{301}z")) }.expect("replace the value");
    host.pump().expect("drain the replacement");
    let document = unsafe { text.DocumentRange() }.expect("new document range");
    assert_eq!(range_text(&document), "a中🙂e\u{301}z");
    let node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();

    host.runtime.focus_node(node).expect("focus the field");
    host.render().expect("render the focus");
    for (range, expected) in [
        ((0usize, 1usize), "a"),
        ((1, 2), "中"),
        ((2, 3), "🙂"),
        ((3, 5), "e\u{301}"),
    ] {
        host.runtime
            .set_selection_node(node, range.0, range.1)
            .expect("select a range");
        host.render().expect("render the selection");
        let snapshot = host.presentation(MAIN).expect("snapshot");
        let edit = snapshot
            .find_label("Field")
            .expect("the field")
            .edit()
            .expect("edit state");
        assert_eq!(edit.caret(), range.1);
        assert_eq!(edit.selection(), Some(range));
        let ranges = unsafe { text.GetSelection() }.expect("selection");
        let selected = text_range_at(ranges, 0);
        assert_eq!(
            range_text(&selected),
            expected,
            "GetSelection matches TextEditState for {range:?}"
        );
        let selections: Vec<Rect> = host
            .scene(MAIN)
            .expect("scene")
            .decorations()
            .iter()
            .filter(|decoration| {
                decoration.node() == node && decoration.kind() == DecorationKind::Selection
            })
            .map(|decoration| decoration.rect())
            .collect();
        assert!(
            !selections.is_empty(),
            "the selection has visible geometry for {range:?}"
        );
        assert_range_rectangles(&host, &selected, &selections);
    }

    host.runtime
        .set_caret_node(node, 4)
        .expect("place the caret");
    host.render().expect("render the caret");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 4);
    assert_eq!(
        edit.selection(),
        Some((4, 4)),
        "set_caret stores a collapsed selection"
    );
    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let caret = text_range_at(ranges, 0);
    assert_eq!(range_text(&caret), "");
    let caret_rect = host
        .scene(MAIN)
        .expect("scene")
        .caret(node)
        .expect("caret geometry");
    assert_range_rectangles(&host, &caret, &[caret_rect]);
}

#[test]
fn text_pattern_reports_no_visible_text_when_the_input_is_scrolled_out() {
    let mut host = open_long_text_host();
    let mut pages = 0;
    while host.scene(MAIN).expect("scene").scroll_offset()
        < host.scene(MAIN).expect("scene").max_scroll_offset()
        && pages < 40
    {
        send_msg(
            &mut host,
            MSG {
                message: WM_KEYDOWN,
                wParam: WPARAM(VK_NEXT.0 as usize),
                ..Default::default()
            },
        );
        pages += 1;
    }
    assert!(pages > 0, "the long host scrolls");
    let tree = host.accessibility_tree(MAIN).expect("tree");
    assert!(
        tree.find_name("What needs to be done?")
            .expect("the draft input")
            .offscreen(),
        "the draft is scrolled out of view"
    );

    let root = root_fragment(&mut host);
    let field = provider_named(&root, "What needs to be done?");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let visible = unsafe { text.GetVisibleRanges() }.expect("visible ranges");
    let visible = text_range_at(visible, 0);
    assert_eq!(
        range_text(&visible),
        "",
        "no visible text returns a degenerate range"
    );
    assert!(
        rect_values(&visible).is_empty(),
        "a fully offscreen range has no rectangles"
    );
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert!(
        rect_values(&document).is_empty(),
        "a fully offscreen document returns an empty array, not NULL"
    );
}

#[test]
fn text_pattern_rejects_every_unsupported_range_operation() {
    let (mut host, _probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("document range");
    let other = unsafe { document.Clone() }.expect("cloned range");
    assert_eq!(range_text(&other), "old");

    let error = unsafe { text.RangeFromPoint(UiaPoint { x: 0.0, y: 0.0 }) }
        .expect_err("RangeFromPoint is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { text.RangeFromChild(None) }
        .expect_err("RangeFromChild is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.Move(TextUnit_Character, 1) }
        .expect_err("Move is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.ExpandToEnclosingUnit(TextUnit_Character) }
        .expect_err("ExpandToEnclosingUnit is not part of this surface");
    assert_not_supported(error);
    let error =
        unsafe { document.Compare(&other) }.expect_err("Compare is not part of this surface");
    assert_not_supported(error);
    let error = unsafe {
        document.CompareEndpoints(
            TextPatternRangeEndpoint_Start,
            &other,
            TextPatternRangeEndpoint_End,
        )
    }
    .expect_err("CompareEndpoints is not part of this surface");
    assert_not_supported(error);
    let error = unsafe {
        document.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, 1)
    }
    .expect_err("MoveEndpointByUnit is not part of this surface");
    assert_not_supported(error);
    let error = unsafe {
        document.MoveEndpointByRange(
            TextPatternRangeEndpoint_Start,
            &other,
            TextPatternRangeEndpoint_End,
        )
    }
    .expect_err("MoveEndpointByRange is not part of this surface");
    assert_not_supported(error);
    let error =
        unsafe { document.FindAttribute(UIA_FontNameAttributeId, &VARIANT::default(), false) }
            .expect_err("FindAttribute is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.FindText(&BSTR::from("old"), false, false) }
        .expect_err("FindText is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.GetAttributeValue(UIA_FontNameAttributeId) }
        .expect_err("GetAttributeValue is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.ScrollIntoView(false) }
        .expect_err("ScrollIntoView is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.AddToSelection() }
        .expect_err("AddToSelection is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.RemoveFromSelection() }
        .expect_err("RemoveFromSelection is not part of this surface");
    assert_not_supported(error);
    let error =
        unsafe { document.GetChildren() }.expect_err("GetChildren is not part of this surface");
    assert_not_supported(error);

    let enclosing = unsafe { document.GetEnclosingElement() }.expect("enclosing element");
    assert_eq!(provider_name(&enclosing), "Field");
}

#[test]
fn text_pattern_select_moves_the_selection_without_dispatching_input() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();
    host.runtime.focus_node(node).expect("focus the field");
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select a range");
    host.render().expect("render the selection");

    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let selected = text_range_at(ranges, 0);
    assert_eq!(range_text(&selected), "ld");
    host.runtime
        .set_caret_node(node, 0)
        .expect("move the caret");
    host.render().expect("render the caret");
    unsafe { selected.Select() }.expect("queue the selection");
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "Select only queues a selection change"
    );
    host.pump().expect("drain the selection");
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "Select dispatches no on:input"
    );
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 3, "the caret moves to the range focus");
    assert_eq!(edit.anchor(), 1);
    assert_eq!(edit.selection(), Some((1, 3)));

    let document = unsafe { text.DocumentRange() }.expect("document range");
    unsafe { document.Select() }.expect("queue selecting the document");
    host.pump().expect("drain the selection");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.selection(), Some((0, 3)));
    assert_eq!(edit.caret(), 3);
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "selecting the document keeps on:input silent"
    );
}

#[test]
fn text_pattern_keeps_composing_disabled_and_static_inputs_read_only() {
    let (mut host, probe) = open_uia_probe();
    let node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();
    host.runtime.focus_node(node).expect("focus the field");
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select before composing");
    host.runtime
        .compose_start_node(node)
        .expect("start the composition");
    host.runtime
        .compose_update_node(node, "X")
        .expect("update the preedit");
    host.render().expect("render the composition");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 2, "the display caret follows the preedit");
    assert_eq!(edit.composition(), Some((1, 3)));
    assert_eq!(edit.selection(), None);
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let geometry = tree
        .find_name("Field")
        .expect("the field")
        .text_geometry()
        .expect("text geometry");
    assert_eq!(
        geometry.caret(),
        3,
        "the document caret is the end of the replaced range, not the display offset"
    );
    assert_eq!(geometry.selection(), None);
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert_eq!(
        range_text(&document),
        "old",
        "the document excludes the preedit"
    );
    let ranges = unsafe { text.GetSelection() }.expect("selection is readable");
    let selection = text_range_at(ranges, 0);
    assert_eq!(range_text(&selection), "");
    let error = unsafe { document.Select() }.expect_err("a composing input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    host.pump().expect("drain the rejected selection");
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "a rejected Select dispatches no on:input"
    );

    let mut disabled = open_disabled_probe();
    let root = root_fragment(&mut disabled);
    let locked = provider_named(&root, "Locked");
    let text: ITextProvider = pattern(&locked, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("a disabled document is readable");
    assert_eq!(range_text(&document), "frozen");
    let error = unsafe { document.Select() }.expect_err("a disabled input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    disabled.pump().expect("drain the rejected selection");

    let mut read_only = open_read_only_probe();
    let root = root_fragment(&mut read_only);
    let field = provider_named(&root, "Static");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("a static document is readable");
    assert_eq!(range_text(&document), "static text");
    let error = unsafe { document.Select() }.expect_err("an input without on:input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    read_only.pump().expect("drain the rejected selection");
}

#[test]
fn suspended_parent_targets_report_unavailable_and_keep_their_value() {
    let mut host = open_confirm_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].enabled, "the parent is close-suspended");

    let root = root_fragment(&mut host);
    let draft = provider_named(&root, "draft");
    let value: IValueProvider = pattern(&draft, UIA_ValuePatternId);
    let error =
        unsafe { value.SetValue(w!("blocked")) }.expect_err("a suspended parent rejects writes");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let fragment: IRawElementProviderFragment = draft.cast().expect("fragment");
    let error = unsafe { fragment.SetFocus() }.expect_err("a suspended parent rejects focus");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    host.pump().expect("drain the rejected actions");
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .find_label("draft")
            .expect("the draft input")
            .text_value(),
        Some("")
    );
}

#[test]
fn an_action_enqueued_from_another_thread_runs_only_after_pump() {
    let (mut host, probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    std::thread::spawn(move || {
        assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    })
    .join()
    .expect("the provider thread enqueues");

    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "off-thread calls only change the queue"
    );
    host.pump().expect("the wake message drains the queue");
    assert_eq!(probe.clicks.load(Ordering::SeqCst), 1);
}

#[component]
fn UiaRequestHost(window: WindowCtx, clicks: &'static AtomicUsize) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="Hide" on:click={move || {
                let _ = window.request_hide();
            }}>"Hide"</button>
            <button aria:label="Act" on:click={move || {
                clicks.fetch_add(1, Ordering::SeqCst);
            }}>"Act"</button>
            <button aria:label="Fail" on:click={move || -> Result<(), HandlerError> {
                Err(HandlerError::new("uia failed"))
            }}>"Fail"</button>
            <button aria:label="UiaPanic" on:click={move || -> () {
                panic!("uia panic");
            }}>"Panic"</button>
        </view>
    }
}

fn open_uia_request_host() -> (Host, &'static AtomicUsize) {
    let clicks = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(320, 200),
                move |window| {
                    view! { <UiaRequestHost window={window} clicks={clicks} /> }
                },
            )
        })
        .expect("declare the request window");
    runtime.show(MAIN).expect("show the request window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the request host");
    host.render().expect("render the request window");
    (host, clicks)
}

fn enqueue_named_invoke(host: &mut Host, name: &str) {
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name(name)
        .and_then(|node| node.node_id())
        .expect("the action node");
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node })
    );
}

#[test]
fn each_accessibility_action_settles_its_window_requests_first() {
    let (mut host, clicks) = open_uia_request_host();
    enqueue_named_invoke(&mut host, "Hide");
    enqueue_named_invoke(&mut host, "Act");
    let hwnd = host.hwnd(MAIN).expect("window handle");
    host.run_queued_accessibility_actions(hwnd);

    assert!(
        host.presentation(MAIN).is_err(),
        "the hide request is settled before the next action"
    );
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        0,
        "the action queued after Hide runs on a hidden window"
    );
}

#[test]
fn accessibility_action_turn_errors_surface_as_diagnostics() {
    let (mut host, _clicks) = open_uia_request_host();
    enqueue_named_invoke(&mut host, "Fail");
    enqueue_named_invoke(&mut host, "UiaPanic");
    let hwnd = host.hwnd(MAIN).expect("window handle");
    host.run_queued_accessibility_actions(hwnd);

    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("uia failed")),
        "a handler Err is surfaced: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("uia panic")),
        "a handler panic is surfaced: {diagnostics:?}"
    );
    assert!(
        host.runtime.presentation().is_ok(),
        "the session survives action errors"
    );
}

#[component]
fn UiaScrollHost() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view role="main">
            <button aria:label="Seed" on:click={move || {
                let mut transaction = Transaction::new();
                for index in 0..10 {
                    transaction = transaction.write(store.insert(format!("seed {index}")));
                }
                let _ = transaction.finish();
            }}>"Seed"</button>
            <button aria:label="Grow" on:click={move || {
                let mut transaction = Transaction::new();
                for index in 0..40 {
                    transaction = transaction.write(store.insert(format!("grown {index}")));
                }
                let _ = transaction.finish();
            }}>"Grow"</button>
            <view class="gap-0">
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("row {}", row.key().raw()))}</text>
                        </view>
                    }}
                </For>
            </view>
        </view>
    }
}

#[test]
fn an_accessibility_scroll_uses_the_scene_after_prior_actions() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! { <UiaScrollHost /> }
            })
        })
        .expect("declare the scroll window");
    runtime.show(MAIN).expect("show the scroll window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the scroll host");
    host.runtime.click_text("Seed").expect("seed rows");
    host.render().expect("render the seeded list");
    let old_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(old_max > 0, "the seeded list is scrollable");

    enqueue_named_invoke(&mut host, "Grow");
    let (runtime, activation) = host.windows[MAIN].accessibility.identity();
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue(ProviderAction::Scroll(ScrollRequest {
                runtime,
                activation,
                command: ScrollCommand::Percent(100.0),
            }))
    );
    let hwnd = host.hwnd(MAIN).expect("window handle");
    host.run_queued_accessibility_actions(hwnd);

    let scene = host.scene(MAIN).expect("grown scene");
    assert!(
        scene.max_scroll_offset() > old_max,
        "the invoke grew the scrollable content"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset,
        scene.max_scroll_offset(),
        "the scroll clamps to the new content extent, not the stale maximum"
    );
}

#[component]
fn LooseInputHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input aria:label="Loose" on:input={move |_text: String| {}} />
        </view>
    }
}

#[test]
fn a_text_input_without_a_value_binding_reaches_scene_and_uia() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! { <LooseInputHost /> }
            })
        })
        .expect("declare the loose input window");
    runtime.show(MAIN).expect("show the loose input window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the loose host");
    host.render().expect("render the empty input");
    host.runtime.focus("Loose").expect("focus the input");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Loose")
        .expect("the input")
        .id();
    host.runtime
        .set_caret_node(node, 0)
        .expect("place the caret");
    host.runtime
        .type_text_node(node, "a")
        .expect("type into the input");
    host.render().expect("render the typed input");

    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .find_label("Loose")
            .expect("the input")
            .text_value(),
        Some("a"),
        "the snapshot carries the local edit"
    );
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let edit = tree.find_name("Loose").expect("the edit node");
    assert_eq!(
        edit.value(),
        Some("a"),
        "UIA reads the committed input value"
    );
    let scene = host.scene(MAIN).expect("scene");
    let glyphs = scene
        .node(node)
        .expect("the input in the scene")
        .text()
        .iter()
        .map(|run| run.glyphs().len())
        .sum::<usize>();
    assert!(glyphs > 0, "the scene paints the typed glyph");
}

#[test]
fn an_accessibility_invoke_that_settles_focus_requests_reveal() {
    let (mut host, _probe) = open_uia_probe();
    host.runtime
        .focus("Ephemeral")
        .expect("focus the ephemeral button");
    host.render().expect("focused frame");
    with_main(&mut host, |_host, window| {
        window.reveal_requested = false;
        Ok(())
    });
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Hide")
        .and_then(|node| node.node_id())
        .expect("the hide node");
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node })
    );
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .find_label("Ephemeral")
            .is_none(),
        "the invoke unmounted the focused control"
    );
    assert!(
        host.windows[MAIN].reveal_requested,
        "the settled focus from an accessibility invoke requests reveal"
    );
}

#[test]
fn provider_actions_carry_the_injected_window_identity() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let (runtime, activation) = host.windows[MAIN].accessibility.identity();
    assert_eq!(runtime, host.windows[MAIN].ctx.runtime_id());
    assert_eq!(activation, host.windows[MAIN].ctx.activation_id());

    let root = root_fragment(&mut host);
    let checkbox = provider_named(&root, "Complete Write tests");
    let toggle: IToggleProvider = pattern(&checkbox, UIA_TogglePatternId);
    unsafe { toggle.Toggle() }.expect("queue the toggle");
    let scroll = scroll_pattern(&mut host);
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement) }
        .expect("queue the line scroll");

    let mut actions = host.windows[MAIN].accessibility.take_actions();
    assert_eq!(actions.len(), 2, "node and scroll share one FIFO");
    match actions.remove(0) {
        ProviderAction::Node(request) => {
            assert_eq!(request.runtime, runtime);
            assert_eq!(request.activation, activation);
            assert!(matches!(request.action, UiAction::Toggle { .. }));
        }
        ProviderAction::Scroll(_) => panic!("the toggle is queued first"),
    }
    match actions.remove(0) {
        ProviderAction::Scroll(request) => {
            assert_eq!(request.runtime, runtime);
            assert_eq!(request.activation, activation);
            assert_eq!(request.command, ScrollCommand::LineDown);
        }
        ProviderAction::Node(_) => panic!("the scroll is queued second"),
    }
}

#[test]
fn foreign_or_stale_action_identity_is_dropped() {
    let (mut host, probe) = open_uia_probe();
    // 让窗口真的可滚动；否则 Scroll 会被 max == 0 提前拒绝，identity 检查
    // 就没有被测试到。
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the scrollable window");
    assert!(
        host.scene(MAIN).expect("scene").max_scroll_offset() > 0,
        "the probe must be scrollable for this test to discriminate"
    );
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let (runtime, activation) = host.windows[MAIN].accessibility.identity();
    let stale = ActivationId::from_bits(activation.to_bits().wrapping_add(1));
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue(ProviderAction::Node(UiActionRequest {
        runtime: runtime + 1,
        activation,
        action: UiAction::Invoke { node },
    })));
    assert!(accessibility.enqueue(ProviderAction::Node(UiActionRequest {
        runtime,
        activation: stale,
        action: UiAction::Invoke { node },
    })));
    assert!(accessibility.enqueue(ProviderAction::Scroll(ScrollRequest {
        runtime: runtime + 1,
        activation,
        command: ScrollCommand::LineDown,
    })));
    assert!(accessibility.enqueue(ProviderAction::Scroll(ScrollRequest {
        runtime,
        activation: stale,
        command: ScrollCommand::LineDown,
    })));
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "a foreign runtime or stale activation never runs a node action"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, 0,
        "a foreign runtime or stale activation never moves the scroll offset"
    );

    // 同一份场景上，身份正确的同类请求必须生效：证明上一条断言不是因为
    // 窗口不可滚动或队列失效而恒真。
    assert!(accessibility.enqueue_scroll(ScrollCommand::LineDown));
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert!(
        host.windows[MAIN].scroll_offset > 0,
        "a request with the injected identity moves the offset"
    );
}

#[test]
fn hiding_closing_and_zero_area_clear_the_shared_queue() {
    let (mut host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    assert!(accessibility.enqueue_scroll(ScrollCommand::LineDown));
    host.hide(MAIN).expect("hide the window");
    assert!(
        accessibility.take_actions().is_empty(),
        "hiding clears node and scroll actions"
    );

    let (mut host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    host.close(MAIN).expect("close the window");
    assert!(
        accessibility.take_actions().is_empty(),
        "closing clears the shared queue"
    );

    let (mut host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue_scroll(ScrollCommand::LineDown));
    assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    host.resize(MAIN, 0, 0).expect("zero resize");
    host.render().expect("zero frame");
    assert!(
        accessibility.take_actions().is_empty(),
        "a zero client area clears the shared queue"
    );
}

#[test]
fn a_stale_accessibility_target_is_dropped() {
    let (mut host, probe) = open_uia_probe();
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let ephemeral = tree
        .find_name("Ephemeral")
        .and_then(|node| node.node_id())
        .expect("the ephemeral button");
    let hide = tree
        .find_name("Hide")
        .and_then(|node| node.node_id())
        .expect("the hide button");
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node: ephemeral })
    );
    host.runtime
        .click_node(hide)
        .expect("hide the ephemeral button");
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .find_label("Ephemeral")
            .is_none(),
        "the target unmounted while its action waited"
    );
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "a stale NodeId is dropped during revalidation"
    );
}

#[test]
fn the_accessibility_action_queue_rejects_overflow() {
    let (host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    let limit = crate::accessibility::MAX_PENDING_ACTIONS;
    for index in 0..limit {
        let accepted = if index % 2 == 0 {
            accessibility.enqueue_node(UiAction::Invoke { node })
        } else {
            accessibility.enqueue_scroll(ScrollCommand::LineDown)
        };
        assert!(
            accepted,
            "the shared queue accepts both kinds up to the limit"
        );
    }
    assert!(
        !accessibility.enqueue_node(UiAction::Invoke { node }),
        "a full queue rejects the next node action instead of growing"
    );
    assert!(
        !accessibility.enqueue_scroll(ScrollCommand::LineDown),
        "the shared limit rejects scroll actions too"
    );
    assert_eq!(accessibility.take_actions().len(), limit);
}

#[test]
fn a_paint_message_repaints_after_an_external_resize() {
    let mut host = open_host();
    host.render().expect("initial render");
    let before = host.scene(MAIN).expect("scene").viewport().width();

    // 系统的拖动/缩放循环会直接调用窗口过程；这里用 SetWindowPos + WM_PAINT
    // 复现同一路径，确认重排发生在窗口过程里而不是消息循环里。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：hwnd 有效；只改大小，不移动也不改变 Z 序。
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                640,
                480,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .expect("resize the window");
            SendMessageW(hwnd, WM_PAINT, Some(WPARAM(0)), Some(LPARAM(0)));
        }
    }

    // 窗口尺寸不是客户区尺寸；重排的目标是新的客户区。
    let (width, _) = client_size(hwnd).expect("client size after resize");
    let scene = host.scene(MAIN).expect("scene after paint");
    let scale = scene.viewport().scale();
    assert!(
        (scene.viewport().width() - width as f32 / scale).abs() < 2.0,
        "WM_PAINT relayouts at the new physical client size"
    );
    assert_ne!(scene.viewport().width(), before);
}

#[test]
fn caret_blinking_requires_focus_composition_and_foreground() {
    assert!(!blinked(true, true, false, true), "a blink hides the caret");
    assert!(blinked(false, true, false, true), "the next tick shows it");
    assert!(
        blinked(false, false, false, true),
        "no focused input keeps the caret visible"
    );
    assert!(
        blinked(false, true, true, true),
        "composition keeps the caret visible"
    );
    assert!(
        blinked(false, true, false, false),
        "a background window keeps the caret visible"
    );
}

#[test]
fn a_new_loss_prevents_clearing_the_previous_epoch() {
    let loss = DeviceLossSignal::new();
    loss.set_generation(1);
    loss.raise(1);
    let epoch = loss.epoch();
    assert!(loss.is_lost());

    loss.mark_lost();
    assert!(
        !loss.clear_if(epoch),
        "a newer loss is not cleared by the older recovery"
    );
    assert!(loss.is_lost());
    assert!(loss.clear_if(loss.epoch()));
    assert!(!loss.is_lost());
}

fn open_delivering_task_host() -> (Host, &'static AtomicUsize) {
    let completed = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(320, 240),
                move |window| {
                    let start = move || {
                        let _ = window
                            .task_scope()
                            .spawn(|_| String::from("done"))
                            .and_then(|task| {
                                task.on_done(move |_: String| {
                                    completed.fetch_add(1, Ordering::SeqCst);
                                    Ok(())
                                })
                            });
                    };
                    view! {
                        <view role="main">
                            <button on:click={move || start()}>"Start task"</button>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare the delivering task window");
    runtime.show(MAIN).expect("show the delivering task window");
    let mut host =
        Host::open(runtime, HostConfig::hidden()).expect("open the delivering task host");
    host.render().expect("render the delivering task window");
    (host, completed)
}

#[test]
fn a_surface_rebuild_preserves_focus_and_caret() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("selection");
    host.render().expect("render");
    let ids: Vec<_> = host
        .scene(MAIN)
        .expect("scene")
        .elements()
        .iter()
        .map(|element| element.id())
        .collect();
    let before = host.read_frame(MAIN).expect("frame");
    let caret_before = host
        .scene(MAIN)
        .expect("scene")
        .caret(node)
        .expect("caret")
        .x;

    host.rebuild_presentations().expect("rebuild");
    host.render().expect("render after rebuild");

    let scene = host.scene(MAIN).expect("scene after rebuild");
    assert_eq!(
        scene
            .elements()
            .iter()
            .map(|element| element.id())
            .collect::<Vec<_>>(),
        ids,
        "Node IDs survive the rebuild"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(snapshot.focus(), Some(node));
    let edit = snapshot.node(node).expect("editor").edit().expect("edit");
    assert_eq!(edit.selection(), Some((1, 3)));
    assert_eq!(edit.anchor(), 1);
    assert_eq!(edit.caret(), 3);
    let caret_after = scene.caret(node).expect("caret").x;
    assert_eq!(caret_before, caret_after);
    let after = host.read_frame(MAIN).expect("frame after rebuild");
    assert_eq!(before.pixels(), after.pixels());
}

#[test]
fn device_loss_rebuilds_every_window_surface() {
    let mut host = open_two_window_host();
    let before_main = host.read_frame("main").expect("main frame");
    let before_second = host.read_frame("second").expect("second frame");

    host.surface_lost().expect("mark loss");
    host.recover_device().expect("rebuild every surface");

    let main = host.read_frame("main").expect("main frame after");
    let second = host.read_frame("second").expect("second frame after");
    assert_eq!(main.width(), before_main.width());
    assert_eq!(second.width(), before_second.width());
    assert_eq!(main.pixels(), before_main.pixels());
    assert_eq!(second.pixels(), before_second.pixels());
    assert!(host.scene("main").is_some());
    assert!(host.scene("second").is_some());

    host.request_close("second").expect("close second");
    host.request_close("main").expect("close main");
    host.run().expect("the loop exits after the last window");
}

#[test]
fn device_loss_preserves_the_applied_scroll_offset() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    let max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(max > 0, "the seeded rows overflow the viewport");

    host.windows.get_mut(MAIN).expect("main").scroll_offset = 72;
    host.render().expect("render at the scrolled offset");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 72);

    host.surface_lost().expect("mark loss");
    host.recover_device().expect("rebuild every surface");

    assert_eq!(
        host.scene(MAIN)
            .expect("scene after recovery")
            .scroll_offset(),
        72,
        "a recreated surface keeps the applied offset"
    );
}

#[test]
fn destroyed_device_recovers_once_and_preserves_ui_state() {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.runtime
        .input("What needs to be done?", "Recovery draft")
        .expect("type the draft");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("the focused draft");
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("selection");
    host.runtime
        .set_appearance(Appearance::Dark)
        .expect("dark appearance");
    host.render().expect("render before the loss");
    let ids: Vec<_> = host
        .scene(MAIN)
        .expect("scene")
        .elements()
        .iter()
        .map(|element| element.id())
        .collect();
    let before = host.read_frame(MAIN).expect("frame before the loss");
    let generation = host.device_generation;

    host.device.destroy();
    let _ = host.device.poll(wgpu::PollType::wait_indefinitely());
    host.render().expect("render after the device is destroyed");

    assert_eq!(
        host.device_generation,
        generation + 1,
        "one device generation is created"
    );
    assert_eq!(
        host.loss_phase,
        LossPhase::Clear,
        "a successful present clears the loss"
    );
    assert!(!host.loss.is_lost(), "the loss signal is cleared");
    assert!(
        host.windows.values().all(|window| window.surface.is_some()),
        "every live window gets a surface from the new device"
    );
    let snapshot = host.runtime.presentation().expect("snapshot after");
    assert_eq!(snapshot.focus(), Some(node), "focus survives");
    let draft = snapshot.node(node).expect("draft");
    assert_eq!(draft.text_value(), Some("Recovery draft"), "draft survives");
    let edit = draft.edit().expect("edit state");
    assert_eq!(edit.selection(), Some((1, 3)), "selection survives");
    assert_eq!(edit.caret(), 3, "caret survives");
    assert_eq!(
        snapshot.appearance(),
        Appearance::Dark,
        "appearance survives"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene after")
            .elements()
            .iter()
            .map(|element| element.id())
            .collect::<Vec<_>>(),
        ids,
        "Node IDs survive"
    );
    let after = host.read_frame(MAIN).expect("frame after the recovery");
    assert_eq!(before.pixels(), after.pixels());

    host.render().expect("render again");
    assert_eq!(
        host.device_generation,
        generation + 1,
        "recovery is not re-entered"
    );

    let before_char = host.read_frame(MAIN).expect("frame before typing");
    send_msg(
        &mut host,
        MSG {
            message: WM_CHAR,
            wParam: WPARAM('X' as usize),
            ..Default::default()
        },
    );
    let after_char = host.read_frame(MAIN).expect("frame after typing");
    assert_ne!(
        before_char.pixels(),
        after_char.pixels(),
        "the rebuilt device renders a typed character"
    );
}

#[test]
fn device_destroy_posts_the_loss_message_and_recovers_on_pump() {
    let mut host = open_host();
    host.render().expect("render before the loss");
    let generation = host.device_generation;

    host.device.destroy();
    let _ = host.device.poll(wgpu::PollType::wait_indefinitely());
    host.pump().expect("pump the pending loss message");

    assert_eq!(
        host.device_generation,
        generation + 1,
        "the callback message rebuilds the device"
    );
    assert!(
        host.windows.values().all(|window| window.surface.is_some()),
        "every live window gets a surface"
    );
    let frame = host.read_frame(MAIN).expect("frame after recovery");
    assert!(!frame.pixels().is_empty());
}

#[test]
fn a_one_shot_rebuild_failure_recovers_on_the_second_attempt() {
    let mut host = open_host();
    host.render().expect("render before the loss");
    let generation = host.device_generation;

    host.injected_rebuild_failures = 1;
    host.device.destroy();
    let _ = host.device.poll(wgpu::PollType::wait_indefinitely());
    host.pump()
        .expect("the failure is retried from the message loop");

    assert!(
        host.latched_loss.is_none(),
        "one failure stays inside the bound"
    );
    assert_eq!(
        host.recovery_attempts, 0,
        "a proving present resets the attempt counter"
    );
    assert_eq!(host.device_generation, generation + 1);
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(!host.loss.is_lost());
    assert!(host.windows.values().all(|window| window.surface.is_some()));
}

#[test]
fn a_permanent_failure_latches_after_three_attempts() {
    let mut host = open_host();
    host.render().expect("render before the loss");
    let generation = host.device_generation;
    let current_adapter = host.adapter_info();

    host.injected_rebuild_failures = 99;
    host.device.destroy();
    let _ = host.device.poll(wgpu::PollType::wait_indefinitely());
    let error = host.pump().expect_err("the bounded recovery gives up");
    let HostError::DeviceLost(lost) = error else {
        panic!("the terminal error is typed: {error}");
    };
    assert_eq!(lost.attempts, 3, "exactly the bounded attempts run");
    assert_eq!(
        lost.adapter, current_adapter,
        "without an attempt adapter the terminal error falls back to the current device"
    );
    assert!(
        !lost.message.is_empty(),
        "the terminal error keeps the last failure"
    );
    assert_eq!(host.injected_rebuild_failures, 96);
    assert_eq!(
        host.device_generation, generation,
        "no failed device is published"
    );

    let error = host
        .pump()
        .expect_err("later pumps return the latched error");
    let HostError::DeviceLost(lost) = error else {
        panic!("the latched error stays typed: {error}");
    };
    assert_eq!(lost.attempts, 3);
    assert_eq!(
        host.injected_rebuild_failures, 96,
        "a latched host never attempts another rebuild"
    );
    assert!(
        matches!(host.read_frame(MAIN), Err(HostError::DeviceLost(_))),
        "readback returns the latched error"
    );
}

#[test]
fn a_failed_staging_attempt_still_posts_the_retry() {
    let mut host = open_host();
    host.render().expect("render before the loss");
    let generation = host.device_generation;

    // 安装新回调之后失败的重建：信号代际已推进到未发布的设备，
    // 宿主已发布的代际仍是旧值。
    host.loss.mark_lost();
    host.loss.set_generation(generation + 1);
    host.loss_phase = LossPhase::Pending;
    host.injected_rebuild_failures = 1;
    host.recover_device()
        .expect_err("the injected attempt fails before publishing");
    assert_eq!(
        host.device_generation, generation,
        "the failed attempt does not publish a generation"
    );
    assert!(
        matches!(host.read_frame(MAIN), Err(HostError::Surface(_))),
        "readback during a pending recovery reports the lost device"
    );

    host.pump().expect("the queued retry recovers");

    assert_eq!(host.device_generation, generation + 1);
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(!host.loss.is_lost());
}

#[test]
fn a_rejected_staging_message_reschedules_the_pending_recovery() {
    let mut host = open_host();
    host.render().expect("render before the loss");
    let generation = host.device_generation;

    // 安装回调后失败的重建：丢弃设备的回调抢占了合并标志，失败尝试自己
    // 的重试被合并掉；派发时它又因代际超前而被拒绝。
    host.loss.mark_lost();
    host.loss.set_generation(generation + 1);
    host.next_device_generation = generation + 1;
    host.loss.raise(generation + 1);
    host.loss_phase = LossPhase::Pending;
    host.recovery_attempts = 1;

    host.pump()
        .expect("the rejected message reschedules the recovery");

    assert_eq!(
        host.device_generation,
        generation + 2,
        "the retry publishes a fresh generation, not the discarded one"
    );
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(!host.loss.is_lost());
    assert_eq!(host.recovery_attempts, 0);
}

#[test]
fn readback_refuses_only_the_lost_states() {
    let mut host = open_host();
    host.render().expect("render before the loss");

    host.loss.mark_lost();
    assert!(
        matches!(host.read_frame(MAIN), Err(HostError::Surface(_))),
        "a signalled loss refuses readback before the message is dispatched"
    );

    host.loss_phase = LossPhase::AwaitingPresent;
    host.loss_epoch = 0;
    assert!(
        matches!(host.read_frame(MAIN), Err(HostError::Surface(_))),
        "a stale proving pass refuses readback"
    );

    host.loss_epoch = host.loss.epoch();
    assert!(
        host.read_frame(MAIN).is_ok(),
        "the rebuilt device still reads back while its first present is pending"
    );
}

#[test]
fn the_terminal_error_prefers_the_final_attempt_adapter() {
    let mut host = open_host();
    let final_attempt = GpuAdapterInfo {
        name: String::from("final attempt"),
        backend: String::from("Dx12"),
        device_type: String::from("Cpu"),
        driver: String::from("warp"),
        driver_info: String::new(),
        fallback: true,
    };
    host.attempt_adapter = Some(final_attempt.clone());
    host.recovery_attempts = MAX_RECOVERY_ATTEMPTS;
    let error = host.latch_device_lost(String::from("the fallback device stayed lost"));
    let HostError::DeviceLost(lost) = error else {
        panic!("the terminal error is typed: {error}");
    };
    assert_eq!(lost.attempts, MAX_RECOVERY_ATTEMPTS);
    assert_eq!(
        lost.adapter, final_attempt,
        "the terminal error reports the adapter of the final attempt"
    );
    assert!(
        lost.adapter.fallback,
        "a WARP final attempt stays observable"
    );
}

#[test]
fn a_failed_attempt_keeps_the_episode_open_for_the_next_window_action() {
    let mut host = open_two_window_host();
    host.render().expect("render both windows");
    let generation = host.device_generation;

    host.injected_rebuild_failures = 1;
    host.surface_lost().expect("mark the synthetic loss");
    host.render()
        .expect("the next window action retries the failed attempt");

    assert!(host.latched_loss.is_none());
    assert_eq!(host.recovery_attempts, 0);
    assert_eq!(host.device_generation, generation + 1);
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(host.windows.values().all(|window| window.surface.is_some()));
}

#[test]
fn adapter_info_reports_the_active_adapter() {
    let host = open_host();
    let info = host.adapter_info();
    let raw = host.adapter.get_info();
    assert!(!info.name.is_empty(), "the adapter has a name");
    assert_eq!(info.name, raw.name);
    assert_eq!(info.backend, format!("{:?}", raw.backend));
    assert_eq!(info.device_type, format!("{:?}", raw.device_type));
    assert_eq!(info.driver, raw.driver);
    assert_eq!(info.driver_info, raw.driver_info);
    assert_eq!(
        info.fallback,
        raw.device_type == wgpu::DeviceType::Cpu,
        "software fallback is observable"
    );
}

#[test]
fn synthetic_lost_rebuilds_once_and_keeps_hidden_windows_hidden() {
    let mut host = open_two_window_host();
    let second = host.windows.get("second").expect("second").ctx;
    assert!(host.runtime.window_visible(second));
    let generation = host.device_generation;
    assert!(
        host.windows.values().all(|window| !window.native.shown),
        "the hidden host starts with no shown native window"
    );

    host.surface_lost().expect("synthetic Lost status");
    assert_eq!(host.loss_phase, LossPhase::Pending);
    host.recover_device().expect("rebuild every surface");

    assert_eq!(host.device_generation, generation + 1);
    assert!(!host.show_windows, "hidden mode stays hidden");
    assert!(
        host.windows.values().all(|window| !window.native.shown),
        "recovery does not show a hidden native window"
    );
    assert!(host.runtime.window_visible(second), "visibility survives");
    assert!(
        host.windows.values().all(|window| window.surface.is_some()),
        "every live window has a new surface"
    );

    host.recover_device().expect("a second call is a no-op");
    assert_eq!(host.device_generation, generation + 1);
}

#[test]
fn a_zero_window_loss_rebuilds_the_device_before_reopening() {
    let mut host = open_host();
    host.close(MAIN).expect("close the last window");
    assert!(host.windows.is_empty());
    let generation = host.device_generation;

    host.surface_lost().expect("mark loss");
    host.recover_device()
        .expect("replace the device without a window");
    assert_eq!(host.device_generation, generation + 1);
    assert_eq!(host.loss_phase, LossPhase::AwaitingPresent);
    assert!(host.loss.is_lost(), "no present has proved the device yet");

    host.show(MAIN)
        .expect("reopen the window on the new device");
    assert!(
        host.windows.values().all(|window| window.surface.is_some()),
        "the reopened window gets a surface"
    );
    assert_eq!(
        host.loss_phase,
        LossPhase::Clear,
        "the first present clears the loss"
    );
    assert!(!host.loss.is_lost());
}

#[test]
fn a_callback_loss_without_a_target_rebuilds_before_reopening() {
    let mut host = open_host();
    host.close(MAIN).expect("close the only window");
    assert!(host.windows.is_empty());
    let generation = host.device_generation;

    host.device.destroy();
    let _ = host.device.poll(wgpu::PollType::wait_indefinitely());
    assert!(host.loss.is_lost(), "the callback sets the loss signal");
    assert_eq!(
        host.loss_phase,
        LossPhase::Clear,
        "no target can dispatch the pending message yet"
    );

    host.show(MAIN).expect("reopen the window");
    assert_eq!(
        host.device_generation,
        generation + 1,
        "the reopen replaces the lost device before creating a surface"
    );
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(!host.loss.is_lost());
    assert!(host.windows.values().all(|window| window.surface.is_some()));
}

#[test]
fn a_second_loss_after_recovery_rebuilds_before_reopening() {
    let mut host = open_host();
    host.close(MAIN).expect("close the only window");
    host.surface_lost().expect("mark loss");
    host.recover_device()
        .expect("replace the device without a window");
    assert_eq!(host.loss_phase, LossPhase::AwaitingPresent);
    let generation = host.device_generation;

    host.device.destroy();
    let _ = host.device.poll(wgpu::PollType::wait_indefinitely());
    assert!(host.loss.is_lost(), "the rebuilt device reports a loss");
    assert_eq!(
        host.loss_phase,
        LossPhase::AwaitingPresent,
        "no target promotes the phase before a show"
    );

    host.show(MAIN).expect("reopen the window");
    assert_eq!(
        host.device_generation,
        generation + 1,
        "the second loss is repaired before the surface is created"
    );
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(!host.loss.is_lost());
    assert!(host.windows.values().all(|window| window.surface.is_some()));
}

#[test]
fn validation_is_loss_only_with_the_current_signal() {
    let mut host = open_host();
    let error = host
        .validation_status()
        .expect_err("validation without a loss signal is fatal");
    assert!(matches!(error, HostError::Surface(_)));

    host.loss.mark_lost();
    host.validation_status()
        .expect("signal-set validation is treated as loss");
    assert_eq!(host.loss_phase, LossPhase::Pending);
    assert!(host.loss.is_lost());
    let generation = host.device_generation;
    host.recover_device()
        .expect("rebuild after the validation loss");
    assert_eq!(host.device_generation, generation + 1);
}

#[test]
fn an_old_device_callback_cannot_trigger_a_second_rebuild() {
    let mut host = open_host();
    let old_generation = host.device_generation;

    host.surface_lost().expect("mark loss");
    host.recover_device().expect("recover");
    let new_generation = host.device_generation;
    assert_eq!(new_generation, old_generation + 1);
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(!host.loss.is_lost());
    let phase = host.loss_phase;

    host.loss.raise(old_generation);
    assert!(
        !host.loss.is_lost(),
        "a stale callback does not set the signal"
    );
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.handle_message(
        hwnd,
        host_message::DEVICE_LOSS,
        WPARAM(old_generation as usize),
        LPARAM(0),
    );
    assert_eq!(host.device_generation, new_generation);
    assert_eq!(host.loss_phase, phase, "a stale message changes nothing");
    assert!(!host.loss.is_lost());
}

#[test]
fn recovery_keeps_worker_delivery_alive() {
    let (mut host, completed) = open_delivering_task_host();
    host.runtime
        .click_text("Start task")
        .expect("spawn a window-owned task");
    host.runtime.wait_for_tasks();

    host.surface_lost().expect("mark loss");
    host.recover_device().expect("recover");
    assert_eq!(
        completed.load(Ordering::SeqCst),
        0,
        "the result waits for the host to deliver it"
    );

    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.handle_message(hwnd, host_message::WAKE, WPARAM(0), LPARAM(0));

    assert_eq!(
        completed.load(Ordering::SeqCst),
        1,
        "the host delivers the worker result after recovery"
    );
    assert!(!host.wake.is_pending(), "delivery observes the wake");
    assert!(!host.show_windows, "the hidden window stays hidden");
    assert!(
        host.windows.values().all(|window| !window.native.shown),
        "recovery does not show the hidden native window"
    );
}

#[test]
fn sampling_system_preferences_returns_a_valid_scale() {
    let preferences = sample_system_preferences();
    assert!(
        (100..=225).contains(&preferences.text_scale_percent()),
        "the sampled scale is always in the supported range"
    );
}

#[test]
fn high_contrast_overrides_the_application_appearance() {
    let colors = HighContrastColors {
        window: [1, 2, 3, 255],
        window_text: [4, 5, 6, 255],
        button_face: [7, 8, 9, 255],
        button_highlight: [10, 11, 12, 255],
        button_shadow: [13, 14, 15, 255],
        gray_text: [16, 17, 18, 255],
        highlight: [19, 20, 21, 255],
        highlight_text: [22, 23, 24, 255],
        window_frame: [25, 26, 27, 255],
    };
    assert_eq!(
        palette_for(Appearance::Dark, SystemPreferences::new(true, 100), || {
            colors
        }),
        RenderPalette::high_contrast(colors),
        "high contrast overrides the dark appearance"
    );
    assert_eq!(
        palette_for(Appearance::Dark, SystemPreferences::new(false, 100), || {
            unreachable!("normal appearance does not sample system colors")
        }),
        RenderPalette::dark()
    );
    assert_eq!(
        palette_for(
            Appearance::Light,
            SystemPreferences::new(false, 100),
            || { unreachable!("normal appearance does not sample system colors") }
        ),
        RenderPalette::light()
    );
}

#[test]
fn system_preferences_fall_back_to_100_percent_outside_the_supported_range() {
    assert_eq!(
        SystemPreferences::new(true, 99),
        SystemPreferences::new(true, 100),
        "below the range falls back to 100%"
    );
    assert_eq!(
        SystemPreferences::new(true, 226),
        SystemPreferences::new(true, 100),
        "above the range falls back to 100%"
    );
    let preferences = SystemPreferences::new(true, 225);
    assert!(preferences.high_contrast());
    assert_eq!(preferences.text_scale_percent(), 225);
    assert_eq!(
        SystemPreferences::default(),
        SystemPreferences::new(false, 100)
    );
}

#[test]
fn injected_system_preferences_repaint_without_a_model_transaction() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    let mut host = Host::open(
        runtime,
        HostConfig::hidden().with_system_preferences(SystemPreferences::new(true, 150)),
    )
    .expect("open host");
    assert_eq!(
        host.system_preferences(),
        SystemPreferences::new(true, 150),
        "the injected startup value replaces sampling"
    );
    host.windows.get_mut(MAIN).expect("window").paint_requested = false;
    let revision = host.runtime.presentation_revision();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    assert_eq!(
        host.system_preferences(),
        SystemPreferences::new(false, 225)
    );
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "a preference change requests a repaint"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "preferences do not enter the presentation snapshot"
    );
}

#[test]
fn a_settings_broadcast_resamples_and_repaints_only_on_change() {
    let mut host = open_host();
    let current = host.system_preferences();
    host.windows.get_mut(MAIN).expect("window").paint_requested = false;
    host.settings_sample = Some(current);
    host.with_window(MAIN, |host, window| {
        host.handle_window_message(window, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0))
    })
    .expect("unchanged settings");
    assert!(
        !host.windows.get(MAIN).expect("window").paint_requested,
        "an unchanged sample does not request a repaint"
    );

    host.settings_sample = Some(SystemPreferences::new(true, 200));
    let revision = host.runtime.presentation_revision();
    host.with_window(MAIN, |host, window| {
        host.handle_window_message(window, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0))
    })
    .expect("changed settings");
    assert_eq!(host.system_preferences(), SystemPreferences::new(true, 200));
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "a changed sample requests a repaint"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "a settings change does not touch the presentation snapshot"
    );
}

#[test]
fn a_settings_broadcast_applies_a_new_text_scale() {
    let mut host = open_host();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    host.settings_sample = Some(SystemPreferences::new(false, 225));
    host.with_window(MAIN, |host, window| {
        host.handle_window_message(window, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0))
    })
    .expect("settings change");
    assert_eq!(
        host.system_preferences().text_scale_percent(),
        225,
        "the broadcast samples the injected scale"
    );
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "the broadcast requests a repaint"
    );
    assert!(
        host.windows.get(MAIN).expect("window").env_generation > env_generation,
        "the receiving window advances its environment generation"
    );
    host.render().expect("render at the new scale");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    assert!(
        (host
            .scene(MAIN)
            .expect("scene")
            .node(node)
            .expect("draft geometry")
            .resolved_style()
            .font_size()
            - 31.5)
            .abs()
            < 0.01,
        "the render uses the sampled scale"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        host.windows.get(MAIN).expect("window").env_generation,
        "the rebuilt scene carries the broadcast generation"
    );
}

#[test]
fn a_text_scale_change_rebuilds_text_and_preserves_edit_state() {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.runtime
        .input("What needs to be done?", "Scaled draft")
        .expect("type the draft");
    host.render().expect("render at 100%");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let node = snapshot
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    host.runtime
        .set_caret_node(node, 3)
        .expect("place the caret");
    host.render().expect("render the caret");
    let (base_size, base_height, base_caret) = {
        let scene = host.scene(MAIN).expect("base scene");
        let base = scene.node(node).expect("base draft");
        (
            base.resolved_style().font_size(),
            base.rect().height,
            scene.caret(node).expect("base caret"),
        )
    };
    let revision = host.runtime.presentation_revision();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let base_bounds = tree.logical_rect(tree.node(node).expect("draft node"));

    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scene = host.scene(MAIN).expect("scaled scene");
    let scaled = scene.node(node).expect("scaled draft");
    assert!((base_size - 14.0).abs() < 0.01);
    assert!(
        (scaled.resolved_style().font_size() - 31.5).abs() < 0.01,
        "225% scales the draft text"
    );
    assert!(scaled.rect().height > base_height);
    let caret = scene.caret(node).expect("scaled caret");
    assert!(caret.height > base_caret.height);
    assert_eq!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(node),
        "focus survives the rebuild"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "text scale does not enter the presentation snapshot"
    );
    assert!(
        host.windows.get(MAIN).expect("window").env_generation > env_generation,
        "text scale advances the environment generation"
    );
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let scaled_bounds = tree.logical_rect(tree.node(node).expect("draft node"));
    assert!(
        scaled_bounds.height > base_bounds.height,
        "accessibility bounds follow the scaled layout"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        host.windows.get(MAIN).expect("window").env_generation
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .and_then(|element| element.text_value()),
        Some("Scaled draft"),
        "the local edit value survives without on:input"
    );
}

#[test]
fn a_text_scale_repaint_keeps_the_mounted_row_window() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..40 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a tall host");
    host.render().expect("render at 100%");

    let mounted_before: Vec<RowId> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| item.row)
        .collect();
    assert!(mounted_before.len() < 40, "the list is windowed");
    let last = mounted_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime.focus(&label).expect("focus the row editor");
    host.runtime
        .set_caret_node(node, 0)
        .expect("place the caret");
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.render().expect("render the local edit");

    let revision = host.runtime.presentation_revision();
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");

    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "text scale must not resync the row window"
    );
    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| item.row)
            .collect::<Vec<_>>(),
        mounted_before,
        "the mounted rows and their local state survive the scale change"
    );
    let scene = host.scene(MAIN).expect("scaled scene");
    assert!(
        scene.row_bands()[0].row_height() > row_height,
        "the scene really adopted the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .find_label(&label)
            .expect("the edited row remains mounted")
            .text_value(),
        Some("local "),
        "the local edit survives the preference repaint"
    );
}

/// 未 seed 的 40 行 todo 宿主；行标题是 `Task 0..rows`。
fn windowed_todo_host(rows: usize) -> Host {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..rows {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    Host::open(runtime, HostConfig::hidden()).expect("open a tall host")
}

/// 已挂载的窗口化行编辑器，按快照先序（即行窗口顺序）返回。
fn mounted_row_editors(host: &Host) -> Vec<NodeId> {
    host.runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .filter(|element| {
            element
                .label()
                .is_some_and(|label| label.starts_with("Edit Task "))
        })
        .map(|element| element.id())
        .collect()
}

#[test]
fn a_posted_key_after_a_text_scale_repaint_keeps_the_mounted_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let rows_before: Vec<RowId> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| item.row)
        .collect();
    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);
    assert!(rows_before.len() < 40, "the list is windowed");
    assert_eq!(
        editors_before.len(),
        rows_before.len(),
        "every mounted row has an editor"
    );
    assert_eq!(
        host.scene(MAIN).expect("scene").row_bands()[0].first_row(),
        0
    );

    // 焦点留在第一行内（缩放后仍在视口顶部），这样 Tab 不会触发显露
    // 滚动；本地编辑落在最后一行，缩放后的短窗口不再覆盖它。
    let first = 0;
    let focus_label = format!("Edit Task {first}");
    let focus_node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&focus_label)
        .expect("the first mounted editor")
        .id();
    host.runtime
        .focus(&focus_label)
        .expect("focus the row editor");
    let last = rows_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    host.render().expect("render the local edit");
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));

    // 225% 重绘：场景换行高，但已挂载行窗口不变。
    let revision = host.runtime.presentation_revision();
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "text scale must not resync the row window"
    );
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert!(
        scaled_height > row_height,
        "the repaint adopts the scaled row height"
    );
    assert_eq!(
        host.scene(MAIN).expect("scene").row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );

    // 真实投递的键盘消息（不是只重绘）也必须保持同一挂载窗口。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：消息目标是宿主持有的 HWND；pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_TAB.0 as usize), LPARAM(0)) }
        .expect("post a Tab key");
    host.pump().expect("pump the posted key");
    assert!(
        host.windows.get(MAIN).expect("window").keyboard_modality,
        "the posted key reached the host"
    );
    assert_ne!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(focus_node),
        "Tab moved focus and changed the snapshot"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene after the key")
            .scroll_offset(),
        0,
        "the key did not scroll; the window stays mounted on its own"
    );

    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "mounted rows keep their RowId, instance and owner"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "mounted editors keep their Node IDs"
    );
    let scene = host.scene(MAIN).expect("scene after the key");
    assert!(
        (scene.row_bands()[0].row_height() - scaled_height).abs() < 0.01,
        "the key scene keeps the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the local edit survives the key input"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the key input"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the key input"
    );
}

#[test]
fn a_scroll_and_a_resize_after_a_text_scale_change_resync_the_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();

    // PageDown 是真实滚动：清除 defer，并按缩放后的行高重算窗口。
    send_msg(
        &mut host,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_NEXT.0 as usize),
            ..Default::default()
        },
    );
    let band = *host
        .scene(MAIN)
        .expect("scrolled scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert!(
        band.first_row() > 0,
        "the scroll resynced the mounted window"
    );
    assert_eq!(band.total_rows(), 40);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the resync keeps the scaled row height"
    );
    let scrolled = host.runtime.for_items().len();
    assert!(scrolled < 40, "the resynced window stays bounded");

    // 尺寸变化同样重新参与同步：更高的视口挂载更多行。
    host.resize(MAIN, 900, 1400).expect("resize the window");
    host.render().expect("render the resized frame");
    let band = *host
        .scene(MAIN)
        .expect("resized scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(band.total_rows(), 40);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the resize keeps the scaled row height"
    );
    assert!(
        host.runtime.for_items().len() > scrolled,
        "the resize mounts the rows the taller viewport needs"
    );
}

#[test]
fn a_row_insertion_after_a_text_scale_change_resyncs_the_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );

    // 结构变化（新增行）改变行带总数，是允许重算窗口的第三种输入。
    host.runtime
        .input("What needs to be done?", "Task 40")
        .expect("fill the draft");
    host.runtime.submit("Add task").expect("add a row");
    host.render().expect("render the structural change");
    let band = *host
        .scene(MAIN)
        .expect("resynced scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(band.total_rows(), 41, "the band reports the new row count");
    assert_eq!(band.first_row(), 0);
    assert!(
        host.runtime.for_items().len() < mounted_at_100,
        "the structural change resyncs to the scaled window"
    );
}

#[test]
fn a_resize_after_a_text_scale_change_resyncs_without_a_prior_scroll() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    let height_at_100 = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert!(mounted_at_100 < 40, "the list is windowed");

    // 225% 再回到 100%：两次偏好重绘都保持已挂载窗口。
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the 225% repaint keeps the committed window"
    );
    host.set_system_preferences(SystemPreferences::new(false, 100));
    host.render().expect("render back at 100%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the 100% repaint keeps the committed window"
    );

    // 没有滚动：公开 resize 路径自己必须结束偏好 defer。SetWindowPos 在
    // `without_routing` 里执行，WM_SIZE 不会到达 `note_window_geometry_changed`。
    host.resize(MAIN, 900, 1400)
        .expect("resize the window taller");
    let band = *host
        .scene(MAIN)
        .expect("resized scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(
        band.total_rows(),
        40,
        "the band still describes the full list"
    );
    assert_eq!(band.first_row(), 0, "the resize did not scroll");
    assert!(
        (band.row_height() - height_at_100).abs() < 0.01,
        "the resize keeps the current row height"
    );
    assert!(
        host.runtime.for_items().len() > mounted_at_100,
        "the taller viewport mounts the rows it needs"
    );

    // 下一帧仍是同一个同步后的窗口，不会再次搬动行。
    let resynced = host.runtime.for_items().len();
    host.render().expect("render the resized frame");
    assert_eq!(host.runtime.for_items().len(), resynced);
}

#[test]
fn an_offscreen_readback_does_not_swallow_a_row_band_change_during_the_defer() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );

    // defer 生效期间新增行；离屏读回先提交了新快照。读回不能把这次
    // 行带变化当作“已经见过”，否则之后的绘制看到相同快照与相同行带，
    // 结构变化永远等不到重算。
    host.runtime
        .input("What needs to be done?", "Task 40")
        .expect("fill the draft");
    host.runtime.submit("Add task").expect("add a row");
    host.read_frame(MAIN).expect("read the offscreen frame");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the readback itself does not mount rows"
    );

    host.render().expect("render after the readback");
    let band = *host
        .scene(MAIN)
        .expect("resynced scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(
        band.total_rows(),
        41,
        "the band reports the row appended during the defer"
    );
    assert_eq!(band.first_row(), 0);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the resync keeps the scaled row height"
    );
    assert!(
        host.runtime.for_items().len() < mounted_at_100,
        "the band change resyncs the window at the next render"
    );
}

#[test]
fn a_key_after_a_scale_repaint_keeps_an_unrendered_local_edit() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);
    assert!(owners_before.len() < 40, "the list is windowed");
    assert_eq!(
        editors_before.len(),
        owners_before.len(),
        "every mounted row has an editor"
    );

    // 焦点留在第一行：缩放后的 Tab 不会把焦点带出窗口。先画一帧让
    // 快照基线包含这次焦点变化，下面只看缩放本身。
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the first row editor");
    host.render().expect("render the focus change");

    // 225% 重绘：场景换行高，已挂载行窗口不变。
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scaled_height = host.scene(MAIN).expect("scaled scene").row_bands()[0].row_height();
    assert!(
        scaled_height > row_height,
        "the repaint adopts the scaled row height"
    );
    assert_eq!(
        host.runtime.for_items().len(),
        owners_before.len(),
        "the repaint keeps the committed window"
    );

    // 重绘之后、下一次绘制之前留下本地编辑：快照 revision 前进，输入的
    // `ensure_scene` 走 stale 快照分支；行带没变，输入必须保留窗口，
    // 而不是按缩放后的行高卸载窗口外行并丢掉本地编辑状态。
    let last = owners_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    let rendered_revision = host.runtime.presentation_revision();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    assert_ne!(
        host.runtime.presentation_revision(),
        rendered_revision,
        "the unrendered local edit advances the snapshot revision"
    );
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));

    // 真实投递的键盘消息（不是重绘）：输入前的场景同步看到 stale 快照。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：消息目标是宿主持有的 HWND；pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_TAB.0 as usize), LPARAM(0)) }
        .expect("post a Tab key");
    host.pump().expect("pump the posted key");
    assert!(
        host.windows.get(MAIN).expect("window").keyboard_modality,
        "the posted key reached the host"
    );

    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "the stale-snapshot input keeps the mounted rows"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "mounted editors keep their Node IDs"
    );
    let scene = host.scene(MAIN).expect("scene after the key");
    assert!(
        (scene.row_bands()[0].row_height() - scaled_height).abs() < 0.01,
        "the key scene keeps the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the unrendered local edit survives the key input"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the key input"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the key input"
    );
}

#[test]
fn a_key_after_a_row_band_change_during_the_defer_resyncs_the_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );

    // 结构变化后不重绘：下一条真实按键必须从 stale 快照比较行带，
    // 发现总数变化并重算窗口。
    host.runtime
        .input("What needs to be done?", "Task 40")
        .expect("fill the draft");
    host.runtime.submit("Add task").expect("add a row");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：消息目标是宿主持有的 HWND；pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_TAB.0 as usize), LPARAM(0)) }
        .expect("post a Tab key");
    host.pump().expect("pump the posted key");
    assert!(
        host.windows.get(MAIN).expect("window").keyboard_modality,
        "the posted key reached the host"
    );

    let band = *host
        .scene(MAIN)
        .expect("resynced scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(
        band.total_rows(),
        41,
        "the input path sees the row appended during the defer"
    );
    assert_eq!(band.first_row(), 0);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the input resync keeps the scaled row height"
    );
    assert!(
        host.runtime.for_items().len() < mounted_at_100,
        "the band change resyncs the mounted window"
    );
}

#[test]
fn a_settings_broadcast_after_a_text_scale_change_keeps_the_mounted_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);
    assert!(owners_before.len() < 40, "the list is windowed");
    assert_eq!(
        editors_before.len(),
        owners_before.len(),
        "every mounted row has an editor"
    );
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();

    // 焦点留在第一行内（缩放后仍在视口顶部），本地编辑落在最后一行。
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the first row editor");
    let last = owners_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    host.render().expect("render the local edit");
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));
    let revision = host.runtime.presentation_revision();

    // 真实广播：WM_SETTINGCHANGE 从窗口过程进入宿主，采样 225% 后立即
    // 重绘接收窗口。接收窗口在刷新期间已从映射取出，偏好副作用必须
    // 同样覆盖它，否则这次重绘会按新行高重算窗口并卸载行。
    host.settings_sample = Some(SystemPreferences::new(false, 225));
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.handle_message(hwnd, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0));

    assert_eq!(
        host.system_preferences(),
        SystemPreferences::new(false, 225),
        "the broadcast samples the injected scale"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "the broadcast repaint keeps the presented tree"
    );
    let scene = host.scene(MAIN).expect("scene after the broadcast");
    let scaled_height = scene.row_bands()[0].row_height();
    assert!(
        scaled_height > row_height,
        "the broadcast repaint adopts the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "the broadcast keeps mounted rows, instances and owners"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "the broadcast keeps the mounted editors"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the local edit survives the broadcast"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the broadcast"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the broadcast"
    );
}

#[test]
fn an_idempotent_resize_after_a_text_scale_change_keeps_the_mounted_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the 225% repaint keeps the committed window"
    );
    let scaled_height = host.scene(MAIN).expect("scaled scene").row_bands()[0].row_height();

    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);

    // 本地编辑落在最后一行：同尺寸 resize 不能借机重算窗口。
    let last = owners_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    host.render().expect("render the local edit");
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));

    // 客户区没有变化的 resize 是空操作：defer 与已挂载行窗口保持。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 在窗口条目析构前有效。
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;
    let (width, height) = client_size(hwnd).expect("client size");
    let logical_width = (width as f32 / scale).round() as u32;
    let logical_height = (height as f32 / scale).round() as u32;
    host.resize(MAIN, logical_width, logical_height)
        .expect("resize to the same size");
    assert_eq!(
        client_size(hwnd).expect("client size after the resize"),
        (width, height),
        "the same-size resize leaves the client area unchanged"
    );
    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "the same-size resize keeps mounted rows, instances and owners"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "the same-size resize keeps the mounted editors"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the local edit survives the same-size resize"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the same-size resize"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the same-size resize"
    );

    // 真正的尺寸变化仍然同步：更小的视口按缩放后的行高减少挂载行。
    // （不能假设“更高就挂载更多行”：225% 文本缩放下行高也变大，原 100%
    // 窗口留下的行数可能仍多于放大后的视口能容纳的行数。）
    let kept = host.runtime.for_items().len();
    host.resize(MAIN, logical_width, logical_height / 2)
        .expect("resize the window shorter");
    assert!(
        host.runtime.for_items().len() < kept,
        "the real resize resyncs the mounted window"
    );
    let scene = host.scene(MAIN).expect("resized scene");
    assert_eq!(
        scene.row_bands()[0].row_height(),
        scaled_height,
        "the resync keeps the scaled row height"
    );
    assert_eq!(scene.row_bands()[0].total_rows(), 40);
}

#[test]
fn a_text_scale_change_reclamps_the_scroll_offset() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..40 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a tall host");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    host.windows.get_mut(MAIN).expect("window").scroll_offset = 100_000;
    host.render().expect("clamp at 225%");
    let tall_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(tall_max > 400);
    assert_eq!(
        host.windows[MAIN].scroll_offset, tall_max,
        "the offset clamps to the scaled extent"
    );

    host.set_system_preferences(SystemPreferences::new(false, 100));
    host.render().expect("render at 100%");
    let short_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(
        short_max < tall_max,
        "the smaller text has a smaller content extent"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, short_max,
        "the stored offset is re-clamped to the smaller extent"
    );
}

#[component]
fn HoverPathHost() -> MountResult<MountPlan> {
    view! {
        <view aria:label="row" class="bg-surface hover:bg-accent">
            <text aria:label="child">"child"</text>
        </view>
    }
}

#[test]
fn a_hover_path_styles_the_ancestor_without_a_snapshot_change() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(300, 200), |_| {
                view! { <HoverPathHost /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    let revision = host
        .runtime
        .presentation_revision_of(host.windows[MAIN].ctx)
        .expect("revision");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let row = snapshot.find_label("row").expect("row").id();
    let child = snapshot.find_label("child").expect("child").id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(child)
        .expect("child geometry")
        .rect();
    host.windows.get_mut(MAIN).expect("window").pointer = Some(Point::new(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    ));
    host.render().expect("the hover frame");

    let window = host.windows.get(MAIN).expect("window");
    assert_eq!(window.hovered, Some(child), "the pointer hits the child");
    assert_eq!(
        window.interaction.hover_path(),
        [child, row].as_slice(),
        "the hover path is deepest → root"
    );
    assert!(
        window.interaction.generation() > 0,
        "a changed path advances the interaction generation"
    );
    let scene = host.scene(MAIN).expect("hover scene");
    assert_eq!(
        scene
            .node(row)
            .expect("row geometry")
            .resolved_style()
            .background(),
        Some(Color::Role(ColorRole::Accent)),
        "hover: applies to the ancestor in the path"
    );
    assert!(
        scene.node(child).expect("child geometry").hovered(),
        "the built-in hover visual stays on the deepest hit"
    );
    assert_eq!(
        host.runtime
            .presentation_revision_of(window.ctx)
            .expect("revision"),
        revision,
        "a hover path never touches the snapshot revision"
    );
    assert_eq!(
        scene.cache_key().interaction_generation(),
        window.interaction.generation()
    );
    assert_eq!(scene.cache_key().env_generation(), window.env_generation);
}

#[test]
fn keyboard_modality_advances_the_env_generation() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host.runtime.presentation_revision();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    send_msg(
        &mut host,
        MSG {
            message: WM_KEYDOWN,
            ..Default::default()
        },
    );
    let window = host.windows.get(MAIN).expect("window");
    assert!(window.keyboard_modality, "a key switches the modality");
    assert!(
        window.env_generation > env_generation,
        "focus modality advances the environment generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "modality does not touch the snapshot revision"
    );
}

#[test]
fn high_contrast_repaints_without_relayout_or_a_revision_change() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host.runtime.presentation_revision();
    let window = host.windows.get(MAIN).expect("window");
    let env_generation = window.env_generation;
    let geometry: Vec<_> = host
        .scene(MAIN)
        .expect("scene")
        .elements()
        .iter()
        .map(|element| (element.id(), element.rect()))
        .collect();
    let input = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    let before_tree = host.accessibility_tree(MAIN).expect("tree");
    let bounds = before_tree.logical_rect(before_tree.node(input).expect("input bounds"));

    host.set_system_preferences(SystemPreferences::new(true, 100));
    host.render().expect("the high-contrast frame");
    let window = host.windows.get(MAIN).expect("window");
    assert!(
        window.env_generation > env_generation,
        "high contrast advances the environment generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "high contrast does not touch the snapshot revision"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .map(|element| (element.id(), element.rect()))
            .collect::<Vec<_>>(),
        geometry,
        "high contrast does not relayout"
    );
    let tree = host.accessibility_tree(MAIN).expect("tree");
    assert_eq!(
        tree.logical_rect(tree.node(input).expect("input")),
        bounds,
        "high contrast leaves accessibility bounds unchanged"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        window.env_generation
    );
}

#[test]
fn a_dpi_scale_change_bumps_the_env_generation_without_a_revision_change() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host.runtime.presentation_revision();
    let real_scale = host.scene(MAIN).expect("scene").viewport().scale();
    // 隐藏窗口无法改变机器的真实 DPI；写入一个确定不同于真实值的上次
    // scale，让下一次构建观察到 scale 变化，无论本机 DPI 是多少。
    let fake_scale = if (real_scale - 1.0).abs() < f32::EPSILON {
        2.0
    } else {
        1.0
    };
    let window = host.windows.get_mut(MAIN).expect("window");
    let env_generation = window.env_generation;
    window.last_viewport = Some(Viewport::new(480.0, 360.0, fake_scale).expect("viewport"));
    host.render().expect("the scaled frame");
    let scene = host.scene(MAIN).expect("scene");
    let window = host.windows.get(MAIN).expect("window");
    assert!(fake_scale != real_scale, "the test forces a scale change");
    assert!(
        window.env_generation > env_generation,
        "a viewport scale change advances the environment generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "DPI does not touch the snapshot revision"
    );
    assert_eq!(
        scene.viewport().scale(),
        real_scale,
        "the scene is rebuilt at the window's true scale"
    );
    assert_eq!(
        host.accessibility_tree(MAIN).expect("tree").scale(),
        real_scale,
        "the accessibility tree publishes the rebuilt scale"
    );
    assert_eq!(scene.cache_key().env_generation(), window.env_generation);
}

#[test]
fn only_a_scale_change_in_the_viewport_advances_the_environment() {
    let base = Viewport::new(480.0, 360.0, 1.0).expect("viewport");
    assert!(
        viewport_scale_changed(None, base),
        "the first viewport establishes the scale"
    );
    assert!(
        !viewport_scale_changed(
            Some(base),
            Viewport::new(600.0, 400.0, 1.0).expect("resize")
        ),
        "a same-scale resize keeps the environment generation"
    );
    assert!(
        viewport_scale_changed(Some(base), Viewport::new(480.0, 360.0, 2.0).expect("dpi")),
        "a scale change advances the environment generation"
    );
}

#[test]
fn scrolling_advances_the_env_generation_and_the_scene_key() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host.windows.get_mut(MAIN).expect("the main window").wheel = wheel(WheelLines::Lines(3));
    let revision = host.runtime.presentation_revision();
    let base_key = host.scene(MAIN).expect("scene").cache_key();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    // 只滚几像素，停在已挂载的行内：跨行会另起结构 turn，这里的断言只
    // 针对纯平移。
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEWHEEL,
            wParam: WPARAM(((-8i16 as u16) as u32 as usize) << 16),
            ..Default::default()
        },
    );
    let scene = host.scene(MAIN).expect("scrolled scene");
    let window = host.windows.get(MAIN).expect("window");
    assert!(scene.scroll_offset() > 0, "the wheel tick really scrolled");
    assert_eq!(
        scene.scroll_offset(),
        window.scroll_offset,
        "the stored offset is the applied offset"
    );
    assert!(
        window.env_generation > env_generation,
        "a scroll advances the environment generation"
    );
    assert_ne!(
        scene.cache_key(),
        base_key,
        "the scene key tracks the translated geometry"
    );
    assert_eq!(
        scene.cache_key().env_generation(),
        window.env_generation,
        "the built scene carries the advanced generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "scrolling does not touch the snapshot revision"
    );
}

/// UIA 动作探针：每个 handler 记录自己的调用，便于断言恰好一次与顺序。
struct UiaProbe {
    clicks: &'static AtomicUsize,
    events: &'static Mutex<Vec<&'static str>>,
    changes: &'static Mutex<Vec<bool>>,
    inputs: &'static Mutex<Vec<String>>,
}

fn open_uia_probe() -> (Host, UiaProbe) {
    let clicks = leak(AtomicUsize::new(0));
    let events = leak(Mutex::new(Vec::new()));
    let changes = leak(Mutex::new(Vec::new()));
    let inputs = leak(Mutex::new(Vec::new()));

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                // 信号在挂载上下文中创建；测试通过快照与事件日志观察结果。
                let mounted = signal(true);
                let locked = signal(false);
                let checked = signal(false);
                let value = signal(String::from("old"));
                view! {
                    <view>
                        <button
                            aria:label="Act"
                            disabled={locked}
                            on:click={move || {
                                clicks.fetch_add(1, Ordering::SeqCst);
                                events.lock().expect("events").push("click");
                            }}
                        >"Act"</button>
                        <button
                            aria:label="Disable"
                            on:click={move || {
                                events.lock().expect("events").push("disable");
                                locked.set(true);
                            }}
                        >"Disable"</button>
                        <button
                            aria:label="Hide"
                            on:click={move || mounted.set(false)}
                        >"Hide"</button>
                        <Show when={memo(move || mounted.get())}>
                            <button
                                aria:label="Ephemeral"
                                on:click={move || {
                                    clicks.fetch_add(1, Ordering::SeqCst);
                                }}
                            >"Ephemeral"</button>
                        </Show>
                        <text aria:label="Caption">"Caption"</text>
                        <checkbox
                            aria:label="Flag"
                            checked={checked}
                            on:change={move |next: bool| {
                                events.lock().expect("events").push("change");
                                changes.lock().expect("changes").push(next);
                                checked.set(next);
                            }}
                        />
                        <text-input
                            aria:label="Field"
                            value={value}
                            on:input={move |next: String| {
                                events.lock().expect("events").push("input");
                                inputs.lock().expect("inputs").push(next.clone());
                                value.set(next);
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the probe window");
    runtime.show(MAIN).expect("show the probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the probe host");
    host.render().expect("render the probe window");
    (
        host,
        UiaProbe {
            clicks,
            events,
            changes,
            inputs,
        },
    )
}

/// 静态禁用的按钮与输入：任何误派发的 handler 都会让测试失败。
fn open_disabled_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view>
                        <button
                            aria:label="Dead"
                            disabled={true}
                            on:click={move || -> () {
                                panic!("a disabled Invoke ran its handler")
                            }}
                        >"Dead"</button>
                        <text-input
                            aria:label="Locked"
                            value="frozen"
                            disabled={true}
                            on:input={move |_value: String| -> () {
                                panic!("a disabled SetValue ran its handler")
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the disabled probe window");
    runtime.show(MAIN).expect("show the disabled probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the disabled host");
    host.render().expect("render the disabled probe window");
    host
}

/// 足够长的 Todo 列表：滚动到底部后草稿输入完全离开视口。
fn open_long_text_host() -> Host {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..80 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a long host");
    host.render().expect("render the long host");
    host
}

/// 没有 on:input 的静态文本输入：可读但不可选择。
fn open_read_only_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view>
                        <text-input aria:label="Static" value="static text" />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the read-only probe window");
    runtime.show(MAIN).expect("show the read-only probe window");
    let mut host =
        Host::open(runtime, HostConfig::hidden()).expect("open the read-only probe host");
    host.render().expect("render the read-only probe window");
    host
}

fn root_fragment(host: &mut Host) -> IRawElementProviderFragment {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.accessibility_provider(hwnd)
        .expect("a root provider")
        .cast()
        .expect("fragment root")
}

fn scroll_pattern(host: &mut Host) -> IScrollProvider {
    let root = root_fragment(host);
    let simple: IRawElementProviderSimple = root.cast().expect("simple root provider");
    pattern(&simple, UIA_ScrollPatternId)
}

fn provider_name(simple: &IRawElementProviderSimple) -> String {
    let variant = unsafe { simple.GetPropertyValue(UIA_NamePropertyId) }.expect("element name");
    // 安全：provider 返回的 VT_BSTR 由这个 VARIANT 持有。
    unsafe { &variant.Anonymous.Anonymous.Anonymous.bstrVal }.to_string()
}

/// 从根开始按 UIA 导航查找名称匹配的元素 provider。
fn provider_named(root: &IRawElementProviderFragment, name: &str) -> IRawElementProviderSimple {
    fn walk(
        fragment: &IRawElementProviderFragment,
        name: &str,
    ) -> Option<IRawElementProviderSimple> {
        let mut child = unsafe { fragment.Navigate(NavigateDirection_FirstChild) }.ok();
        while let Some(child_fragment) = child {
            let simple: IRawElementProviderSimple = child_fragment.cast().expect("simple provider");
            if provider_name(&simple) == name {
                return Some(simple);
            }
            if let Some(found) = walk(&child_fragment, name) {
                return Some(found);
            }
            child = unsafe { child_fragment.Navigate(NavigateDirection_NextSibling) }.ok();
        }
        None
    }
    walk(root, name).expect("a provider with the requested name")
}

/// 取出 VT_UNKNOWN SAFEARRAY 的一个元素并销毁数组。
///
/// `SafeArrayGetElement` 对接口元素调用 AddRef，取出的范围持有自己的引用。
fn text_range_at(array: *mut SAFEARRAY, index: i32) -> ITextRangeProvider {
    let mut raw: *mut c_void = std::ptr::null_mut();
    // 安全：raw 是本地输出缓冲；数组由本次调用方的 provider 创建。
    unsafe {
        SafeArrayGetElement(array, &index, (&mut raw as *mut *mut c_void).cast())
            .expect("a range element");
        let range = ITextRangeProvider::from_raw(raw);
        let _ = SafeArrayDestroy(array);
        range
    }
}

fn range_text(range: &ITextRangeProvider) -> String {
    unsafe { range.GetText(-1) }
        .expect("range text")
        .to_string()
}

/// 复制 VT_R8 SAFEARRAY 的矩形值并销毁数组。
fn rect_values(range: &ITextRangeProvider) -> Vec<f64> {
    let array = unsafe { range.GetBoundingRectangles() }.expect("rectangle array");
    assert!(
        !array.is_null(),
        "GetBoundingRectangles returns an empty array, not NULL"
    );
    let lower = unsafe { SafeArrayGetLBound(array, 1) }.expect("lower bound");
    let upper = unsafe { SafeArrayGetUBound(array, 1) }.expect("upper bound");
    let mut values = Vec::with_capacity((upper - lower + 1).max(0) as usize);
    for index in lower..=upper {
        let mut value = 0.0f64;
        // 安全：value 是本地输出缓冲；索引已由数组边界确定。
        unsafe { SafeArrayGetElement(array, &index, (&mut value as *mut f64).cast()) }
            .expect("a rectangle value");
        values.push(value);
    }
    let _ = unsafe { SafeArrayDestroy(array) };
    values
}

/// 范围矩形等于场景矩形按客户端原点和窗口 scale 翻译后的物理值。
fn assert_range_rectangles(host: &Host, range: &ITextRangeProvider, expected: &[Rect]) {
    let values = rect_values(range);
    assert_eq!(values.len(), expected.len() * 4, "one quad per rectangle");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let mut origin = POINT { x: 0, y: 0 };
    // 安全：origin 是本地输出缓冲；句柄由测试宿主持有。
    assert!(
        unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool(),
        "client origin"
    );
    let scale = f64::from(host.accessibility_tree(MAIN).expect("tree").scale());
    for (actual, rect) in values.chunks(4).zip(expected) {
        assert_close(actual[0], f64::from(origin.x) + f64::from(rect.x) * scale);
        assert_close(actual[1], f64::from(origin.y) + f64::from(rect.y) * scale);
        assert_close(actual[2], f64::from(rect.width) * scale);
        assert_close(actual[3], f64::from(rect.height) * scale);
    }
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "expected {expected}, got {actual}"
    );
}

fn assert_not_supported(error: windows::core::Error) {
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
}

fn assert_invalid_operation(error: windows::core::Error) {
    assert_eq!(error.code(), HRESULT(UIA_E_INVALIDOPERATION as i32));
}

fn pattern<T: Interface>(
    simple: &IRawElementProviderSimple,
    id: windows::Win32::UI::Accessibility::UIA_PATTERN_ID,
) -> T {
    unsafe { simple.GetPatternProvider(id) }
        .expect("a pattern provider")
        .cast()
        .expect("the requested pattern interface")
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
    fn show(&mut self, request: ContextMenuRequest) -> Result<Option<&'static str>, HostError> {
        if self.panic_first.replace(false) {
            panic!("the fake context menu presenter failed");
        }
        self.records.borrow_mut().push(ContextMenuRecord {
            window: request.window(),
            hwnd: request.hwnd(),
            point: request.point(),
            menu: request.menu().clone(),
        });
        if let Some(action) = self.during_show.as_mut() {
            action(request.hwnd(), request.menu());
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
        window.scrollbar_drag = Some(2.0);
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

/// 与原生原型共用的公有领域测试字体。
const TUFFY: &[u8] = include_bytes!("../../../../../examples/native_poc/assets/Tuffy.ttf");

#[test]
fn invalid_text_assets_fail_before_a_window_is_created() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("ZenUI Bad Assets")
                    .sized(320, 240),
                |_| view! { <text>"assets"</text> },
            )?;
            Ok(())
        })
        .expect("declare the catalog");
    let error = Host::open(
        runtime,
        HostConfig::hidden()
            .with_text_assets(TextAssets::new("Missing").with_font(FontAsset::new(b"not a font"))),
    )
    .err()
    .expect("invalid assets are a startup error");
    assert!(matches!(error, HostError::TextAssets(_)), "{error}");
    // 安全：只按标题查询本进程窗口；标题只属于这个测试。
    let found = unsafe { FindWindowW(w!("ZenUI Bad Assets"), None) };
    assert!(found.is_err(), "the failed host created no native window");
}

#[test]
fn the_configured_font_shapes_the_rendered_window() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    let mut host = Host::open(
        runtime,
        HostConfig::hidden()
            .with_text_assets(TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY))),
    )
    .expect("open the host with fixed font assets");
    host.render().expect("render the window");

    let scene = host
        .windows
        .get(&MAIN)
        .and_then(|window| window.scene.as_ref())
        .expect("the rendered scene");
    let mut runs = 0;
    for element in scene.elements() {
        for run in element.text() {
            runs += 1;
            assert_eq!(
                run.font().data.as_ref(),
                TUFFY,
                "the configured font shaped the window text"
            );
        }
    }
    assert!(runs > 0, "the demo window has text runs");
}

#[test]
fn an_idle_unfocused_window_neither_rebuilds_nor_presents() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let before = host.counters;
    std::thread::sleep(Duration::from_millis(1200));
    host.pump().expect("pump idle messages");
    assert_eq!(host.counters, before, "an idle window schedules no work");
}

#[test]
fn an_idle_focused_window_presents_only_caret_blinks() {
    let mut host = open_host();
    host.runtime.focus("What needs to be done?").expect("focus");
    with_main(&mut host, |_, window| {
        window.foreground = Some(true);
        Ok(())
    });
    host.render().expect("the first frame");
    let before = host.counters;
    std::thread::sleep(Duration::from_millis(1200));
    host.pump().expect("pump idle messages");
    let presents = host.counters.presents - before.presents;
    assert!(
        presents <= 3,
        "only caret blinks present while idle, got {presents} presents"
    );
    assert_eq!(
        host.counters.scene_builds - before.scene_builds,
        presents,
        "each caret blink builds from the cached snapshot and presents once"
    );
}

#[test]
fn a_rendered_change_rebuilds_and_presents() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let before = host.counters;
    host.runtime
        .input("What needs to be done?", "idle probe")
        .expect("type into the draft");
    host.render().expect("the changed frame");
    assert!(
        host.counters.scene_builds > before.scene_builds,
        "a changed snapshot rebuilds the scene"
    );
    assert!(
        host.counters.presents > before.presents,
        "a changed snapshot presents"
    );
}

/// 一个带行工厂计数器的窗口化列表；测试据此区分纯场景构建与结构 turn。
#[component]
fn HostScrollingRows(runs: &'static AtomicUsize) -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| {
                    runs.fetch_add(1, Ordering::SeqCst);
                    view! { <text>"row"</text> }
                }}
            </For>
        </view>
    }
}

/// 行的 blur 处理器关闭包住整个列表的 Show：blur 后第一遍场景的
/// 行带已经失效，宿主必须重建并重试，而不是把滚动变成错误。
#[component]
fn BlurClosesList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    let visible = signal(true);
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <Show when={visible}>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| view! {
                        <button
                            aria:label={once(format!("row {}", row.key().raw()))}
                            on:blur={move |_event: BlurEvent| { visible.set(false); }}
                        >"row"</button>
                    }}
                </For>
            </Show>
        </view>
    }
}

#[test]
fn a_blur_that_unmounts_the_list_retries_the_stale_row_window_batch() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <BlurClosesList /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    runtime.click_label("Seed").expect("seed one hundred rows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    let label = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snapshot")
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("row "))
                .map(str::to_owned)
        })
        .expect("a mounted row button");
    host.runtime.focus(&label).expect("focus the row");

    host.windows.get_mut(MAIN).expect("window").scroll_offset = 400;
    host.render()
        .expect("the blur-rewritten batch is retried instead of failing the frame");
    let snapshot = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snapshot");
    assert!(
        snapshot.row_bands().is_empty(),
        "the blur handler closed the Show around the windowed list"
    );
    assert!(
        snapshot.elements().all(|element| element
            .label()
            .is_none_or(|label| !label.starts_with("row "))),
        "the list rows are unmounted after the blur"
    );
}

/// 两个窗口化列表：第一个在 Show 里，行的 blur 关闭它；第二个继续存在。
#[component]
fn BlurHidesFirstList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    let first_visible = signal(true);
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <Show when={first_visible}>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| view! {
                        <button
                            aria:label={once(format!("first {}", row.key().raw()))}
                            on:blur={move |_event: BlurEvent| { first_visible.set(false); }}
                        >"first"</button>
                    }}
                </For>
            </Show>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("second {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_blur_that_removes_one_band_retries_the_surviving_band() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <BlurHidesFirstList /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    runtime.click_label("Seed").expect("seed one hundred rows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    let label = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snapshot")
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("first "))
                .map(str::to_owned)
        })
        .expect("a mounted first-list row");
    host.runtime.focus(&label).expect("focus the row");

    let before = host.counters;
    host.windows.get_mut(MAIN).expect("window").scroll_offset = 400;
    host.render()
        .expect("the surviving band applies after the stale batch is retried");
    assert_eq!(
        host.counters.scene_builds - before.scene_builds,
        3,
        "a blur rewrite rebuilds pass 1 once and then the changed pass 2"
    );
    let snapshot = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snapshot");
    assert_eq!(
        snapshot.row_bands().len(),
        1,
        "the blur handler closed the first list"
    );
    assert!(
        snapshot.row_bands()[0].first_row() > 0,
        "the retried batch applied to the surviving list"
    );
    assert!(
        snapshot.elements().all(|element| element
            .label()
            .is_none_or(|label| !label.starts_with("first "))),
        "the first list's rows are unmounted"
    );
}

/// 1001 行未声明 `row-height` 的 `For`；点击 Seed 后超过告警阈值。
#[component]
fn PublicNonWindowedList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..1_001 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("Row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn an_over_threshold_non_windowed_for_reaches_the_public_sink() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicNonWindowedList /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(
        host.take_diagnostics().is_empty(),
        "mounting an empty list is not a diagnostic"
    );

    public_click(&mut host, MAIN, "Seed");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && matches!(
                    diagnostic.runtime(),
                    Some(RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 })
                )
        }),
        "the over-threshold For is observable through the public sink: {diagnostics:?}"
    );
    let runtime_diagnostic = diagnostics
        .iter()
        .find_map(|diagnostic| diagnostic.runtime())
        .expect("the runtime diagnostic is present");
    assert_eq!(
        runtime_diagnostic.to_string(),
        "For mounted 1001 rows without a declared row-height; every row is mounted eagerly \
         (the warning threshold is 1000)",
        "the public sink exposes a displayed, self-contained developer message"
    );
    assert!(
        host.take_diagnostics().is_empty(),
        "the sink is drained explicitly; the diagnostic does not carry over"
    );
}

/// 一个卸载时 panic 的 owner cleanup。
#[component]
fn PublicCleanupBranch() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("public cleanup boom"));
    view! { <text>"payload"</text> }
}

#[component]
fn PublicCleanupHost() -> MountResult<MountPlan> {
    let open = signal(true);
    view! {
        <view>
            <button aria:label="Unmount" on:click={move || open.set(false)}>"Unmount"</button>
            <Show when={open}><PublicCleanupBranch /></Show>
        </view>
    }
}

#[test]
fn a_cleanup_panic_reaches_the_public_sink() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicCleanupHost /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty());

    public_click(&mut host, MAIN, "Unmount");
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
        "the cleanup panic is observable through the public sink: {diagnostics:?}"
    );
    assert!(
        !host
            .pump()
            .expect("the message loop survives a cleanup panic"),
        "the window stays open"
    );
    assert!(host.hwnd(MAIN).is_some(), "the native window stays alive");
}

/// 窗口化行的 blur 处理器返回 `Err`。
///
/// 使用 `&mut BlurEvent`：按值兼容适配器会执行 `HandlerOutcome`，但 payload 副本无法控制完整事件。
#[component]
fn PublicBlurFailureList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| view! {
                    <button
                        aria:label={once(format!("row {}", row.key().raw()))}
                        on:blur={move |_event: &mut BlurEvent| -> Result<(), HandlerError> {
                            Err(HandlerError::new("blur refused"))
                        }}
                    >"row"</button>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_row_window_blur_error_reaches_the_public_sink_and_the_loop_survives() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicBlurFailureList /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    public_click(&mut host, MAIN, "Seed");
    host.render().expect("render the seeded rows");
    let row_label = host
        .presentation(MAIN)
        .expect("snapshot")
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("row "))
                .map(str::to_owned)
        })
        .expect("a mounted row button");
    public_click(&mut host, MAIN, &row_label);
    // 点击按钮不一定抢占键盘焦点；只用公开 Host API 与原生消息把焦点
    // 走到这一行，确保滚动时它真的离开窗口。Tab 顺序从 Seed 开始。
    let row_node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label(&row_label)
        .expect("a mounted row button")
        .id();
    let mut tabs = 0;
    while host.presentation(MAIN).expect("snapshot").focus() != Some(row_node) {
        tabs += 1;
        assert!(
            tabs <= 32,
            "native Tab reaches the mounted row button within the window"
        );
        post_window_message(
            &host,
            MAIN,
            WM_KEYDOWN,
            WPARAM(VK_TAB.0 as usize),
            LPARAM(0),
        );
        assert!(
            !host.pump().expect("tabbing keeps the message loop alive"),
            "the window stays open"
        );
    }
    host.render().expect("render the focused row");
    assert!(
        host.take_diagnostics().is_empty(),
        "focusing a row is not a diagnostic"
    );

    // 滚出聚焦行超过一行 grace：宿主在行窗口同步前完成 blur，处理器返回 Err。
    // PageDown 的页步只取决于视口高度，不依赖系统滚轮设置。
    for _ in 0..6 {
        post_window_message(
            &host,
            MAIN,
            WM_KEYDOWN,
            WPARAM(VK_NEXT.0 as usize),
            LPARAM(0),
        );
    }
    assert!(
        !host.pump().expect("the blur error keeps the loop alive"),
        "the window stays open"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && diagnostic
                    .note()
                    .is_some_and(|message| message.contains("blur refused"))
        }),
        "the blur handler error is visible to the host: {diagnostics:?}"
    );
}

/// 条件分支持有的 signal；分支卸载后句柄仍在，槽位已经释放。
#[component]
fn PublicBlurSentinel(slot: Rc<RefCell<Option<Signal<i32>>>>) -> MountResult<MountPlan> {
    *slot.borrow_mut() = Some(signal(0));
    view! { <text>"sentinel"</text> }
}

/// 窗口化行的 blur 写入已释放的 sentinel：flush 变成 typed Context fault。
#[component]
fn PublicBlurFaultList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    let open = signal(true);
    let slot: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let sentinel_child = Rc::clone(&slot);
    let sentinel_blur = Rc::clone(&slot);
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <button
                aria:label="Drop sentinel"
                on:click={move || open.set(false)}
            >"Drop"</button>
            <Show when={open}>
                {{
                    let slot = Rc::clone(&sentinel_child);
                    ChildrenFactory::from(move || {
                        let slot = Rc::clone(&slot);
                        view! { <PublicBlurSentinel slot={slot} /> }
                    })
                }}
            </Show>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| {
                    let sentinel = Rc::clone(&sentinel_blur);
                    view! {
                        <button
                            aria:label={once(format!("row {}", row.key().raw()))}
                            on:blur={move |_event: &mut BlurEvent| {
                                if let Some(sentinel) = *sentinel.borrow() {
                                    sentinel.set(1);
                                }
                            }}
                        >"row"</button>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_row_window_blur_flush_fault_reaches_the_public_sink_and_the_loop_survives() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicBlurFaultList /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    public_click(&mut host, MAIN, "Seed");
    host.render().expect("render the seeded rows");
    public_click(&mut host, MAIN, "Drop sentinel");
    host.render().expect("render without the sentinel");
    assert!(
        host.take_diagnostics().is_empty(),
        "dropping the sentinel is not a diagnostic"
    );

    let row_label = host
        .presentation(MAIN)
        .expect("snapshot")
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("row "))
                .map(str::to_owned)
        })
        .expect("a mounted row button");
    let row_node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label(&row_label)
        .expect("a mounted row button")
        .id();
    let mut tabs = 0;
    while host.presentation(MAIN).expect("snapshot").focus() != Some(row_node) {
        tabs += 1;
        assert!(
            tabs <= 32,
            "native Tab reaches the mounted row button within the window"
        );
        post_window_message(
            &host,
            MAIN,
            WM_KEYDOWN,
            WPARAM(VK_TAB.0 as usize),
            LPARAM(0),
        );
        assert!(
            !host.pump().expect("tabbing keeps the message loop alive"),
            "the window stays open"
        );
    }
    host.render().expect("render the focused row");
    assert!(
        host.take_diagnostics().is_empty(),
        "focusing a row is not a diagnostic"
    );

    // 滚出聚焦行超过一行 grace：行窗口同步前 blur 写入已释放的 sentinel。
    // flush 必须在报告里成为带窗口键的诊断，不能让 pump 以
    // HostError::WindowState 结束消息循环。
    for _ in 0..6 {
        post_window_message(
            &host,
            MAIN,
            WM_KEYDOWN,
            WPARAM(VK_NEXT.0 as usize),
            LPARAM(0),
        );
    }
    assert!(
        !host
            .pump()
            .expect("the blur flush fault keeps the loop alive"),
        "the window stays open"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && diagnostic
                    .note()
                    .is_some_and(|message| message.contains("Signal::set"))
        }),
        "the typed blur flush error is visible to the host: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the native window stays alive");
}

/// 窗口化行的 blur 处理器 panic。
///
/// 与失败路径一样使用 `&mut BlurEvent`：panic 与 `Err` 都由 turn 报告
/// 承载；按值兼容适配器同样执行返回结果并报告 panic，`&mut` 只是当前
/// 推荐的拼写。
#[component]
fn PublicBlurPanicList() -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| view! {
                    <button
                        aria:label={once(format!("row {}", row.key().raw()))}
                        on:blur={move |_event: &mut BlurEvent| -> Result<(), HandlerError> {
                            panic!("blur panic boom")
                        }}
                    >"row"</button>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_row_window_blur_panic_reaches_the_public_sink_and_the_loop_survives() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), |_| {
                view! { <PublicBlurPanicList /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    public_click(&mut host, MAIN, "Seed");
    host.render().expect("render the seeded rows");
    let row_label = host
        .presentation(MAIN)
        .expect("snapshot")
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("row "))
                .map(str::to_owned)
        })
        .expect("a mounted row button");
    public_click(&mut host, MAIN, &row_label);
    // 与失败路径相同：只用公开 Host API 与原生消息把焦点走到这一行。
    let row_node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label(&row_label)
        .expect("a mounted row button")
        .id();
    let mut tabs = 0;
    while host.presentation(MAIN).expect("snapshot").focus() != Some(row_node) {
        tabs += 1;
        assert!(
            tabs <= 32,
            "native Tab reaches the mounted row button within the window"
        );
        post_window_message(
            &host,
            MAIN,
            WM_KEYDOWN,
            WPARAM(VK_TAB.0 as usize),
            LPARAM(0),
        );
        assert!(
            !host.pump().expect("tabbing keeps the message loop alive"),
            "the window stays open"
        );
    }
    host.render().expect("render the focused row");
    assert!(
        host.take_diagnostics().is_empty(),
        "focusing a row is not a diagnostic"
    );

    // 滚出聚焦行超过一行 grace：宿主在行窗口同步前完成 blur，处理器 panic。
    for _ in 0..6 {
        post_window_message(
            &host,
            MAIN,
            WM_KEYDOWN,
            WPARAM(VK_NEXT.0 as usize),
            LPARAM(0),
        );
    }
    assert!(
        !host.pump().expect("the blur panic keeps the loop alive"),
        "the window stays open"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.window() == Some(MAIN)
                && diagnostic.note().is_some_and(|message| {
                    message.contains("handler panicked") && message.contains("blur panic boom")
                })
        }),
        "the blur handler panic is visible to the host: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the native window stays alive");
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

/// 每次点击都返回一个不同文本的 handler 错误。
#[component]
fn PublicFailingClicks(failures: &'static AtomicUsize) -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="Fail"
            on:click={move || -> Result<(), HandlerError> {
                let run = failures.fetch_add(1, Ordering::SeqCst);
                Err(HandlerError::new(format!("boom {run}")))
            }}
        >"Fail"</button>
    }
}

#[test]
fn the_diagnostic_sink_silently_drops_the_oldest_entries_at_the_limit() {
    let failures = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), move |_| {
                view! { <PublicFailingClicks failures={failures} /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty(), "mounting is clean");

    for _ in 0..=DIAGNOSTIC_LIMIT {
        public_click(&mut host, MAIN, "Fail");
    }
    let diagnostics = host.take_diagnostics();
    assert_eq!(
        diagnostics.len(),
        DIAGNOSTIC_LIMIT,
        "the sink is bounded by DIAGNOSTIC_LIMIT"
    );
    let notes: Vec<&str> = diagnostics
        .iter()
        .filter_map(HostDiagnostic::note)
        .collect();
    assert_eq!(notes.len(), DIAGNOSTIC_LIMIT);
    assert_eq!(
        notes.first().copied(),
        Some("turn error: handler failed: boom 1"),
        "the oldest entry (boom 0) is dropped silently"
    );
    assert_eq!(
        notes.last().copied(),
        Some("turn error: handler failed: boom 32"),
        "the newest entry survives"
    );
}

/// 行工厂在 armed 时拒绝任何新挂载的行。
#[component]
fn HostFailingRows(armed: &'static AtomicBool) -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..100 {
                    transaction = transaction.write(store.insert(format!("r{index}")));
                }
                transaction.finish()
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| {
                    if armed.load(Ordering::SeqCst) {
                        return Err(MountError::Component("row boom"));
                    }
                    view! { <text>"row"</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_row_factory_failure_during_scroll_keeps_the_host_alive() {
    let armed = leak(AtomicBool::new(false));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), move |_| {
                view! { <HostFailingRows armed={armed} /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    runtime.click_label("Seed").expect("seed one hundred rows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    assert!(host.take_diagnostics().is_empty());

    armed.store(true, Ordering::SeqCst);
    host.windows.get_mut(MAIN).expect("window").scroll_offset = 400;
    host.render()
        .expect("a row factory failure stays a recoverable diagnostic");
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("row window sync failed")),
        "the failure is reported instead of killing the session: {diagnostics:?}"
    );
    let snapshot = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the runtime rolled back to the committed window"
    );
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        400,
        "the host keeps rendering at the scrolled offset"
    );

    armed.store(false, Ordering::SeqCst);
    host.render().expect("the healed factory applies");
    assert!(
        host.runtime
            .presentation_of(host.windows[MAIN].ctx)
            .expect("snapshot")
            .row_bands()[0]
            .first_row()
            > 0,
        "the next frame applies the requested window once the factory heals"
    );
}

#[test]
fn scene_building_defers_row_window_factories_to_the_structure_turn() {
    let runs = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 240), move |_| {
                view! { <HostScrollingRows runs={runs} /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    runtime.click_label("Seed").expect("seed one hundred rows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    let mounted = runs.load(Ordering::SeqCst);
    assert!(mounted > 0, "the initial window mounts rows");

    // 第一遍场景只计算目标窗口：不运行任何行 factory，也不应用请求。
    let before = host.counters;
    let (targets, first_row, pending) = host
        .with_window(MAIN, |host, window| {
            window.scroll_offset = 400;
            let pending = host.ensure_scene(window)?;
            let targets = pending
                .as_ref()
                .map(|pending| pending.row_windows.bands.len())
                .unwrap_or(0);
            let snapshot = host
                .runtime
                .presentation_of(window.ctx)
                .map_err(HostError::Snapshot)?;
            Ok((targets, snapshot.row_bands()[0].first_row(), pending))
        })
        .expect("the pure first pass");
    assert_eq!(targets, 1, "the first pass reports one pending band");
    assert_eq!(
        host.counters.scene_builds - before.scene_builds,
        1,
        "the pure first pass builds exactly one scene"
    );
    assert_eq!(
        runs.load(Ordering::SeqCst),
        mounted,
        "scene building never runs a row factory"
    );
    assert_eq!(
        first_row, 0,
        "the first pass does not apply the pending window"
    );

    // 结构 turn 在构建调用栈之外挂载进入窗口的行，并推进 revision。
    let pending = pending.expect("the first pass produced a pending scene");
    host.with_window(MAIN, |host, window| {
        host.settle_input_scene(window, pending)
    })
    .expect("the input boundary applies the batch");
    assert_eq!(
        host.counters.scene_builds - before.scene_builds,
        2,
        "a changed batch rebuilds exactly one second pass"
    );
    assert!(
        runs.load(Ordering::SeqCst) > mounted,
        "the structure turn mounts the entering rows outside scene building"
    );
    let snapshot = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("the committed snapshot");
    assert!(
        snapshot.row_bands()[0].first_row() > 0,
        "the batch applied at the input boundary"
    );
    assert_eq!(
        host.scene(MAIN).expect("the input scene").scroll_offset(),
        400,
        "the input scene follows the requested offset"
    );
}

/// 长跑的一行采样；字段与外部 GPU 采样按时间戳对齐。
#[derive(Clone, Copy, Debug)]
struct SoakSample {
    elapsed: Duration,
    working_set: usize,
    private_bytes: usize,
    handles: u32,
    scene_builds: usize,
    presents: usize,
    snapshots: u64,
    remaining: u32,
}

/// 当前进程的工作集、私有提交与句柄数；只读取，不关闭进程伪句柄。
fn soak_process_metrics() -> (usize, usize, u32) {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut memory = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    let process = unsafe { GetCurrentProcess() };
    // 安全：当前进程伪句柄无需关闭；计数结构由本栈帧独占。
    unsafe { GetProcessMemoryInfo(process, &mut memory, size) }
        .expect("read the process memory counters");
    let mut handles = 0;
    // 安全：同上。
    unsafe { GetProcessHandleCount(process, &mut handles) }.expect("read the process handle count");
    (memory.WorkingSetSize, memory.PagefileUsage, handles)
}

/// 从可访问性树读取 “N remaining”；它与画面来自同一份已提交快照。
fn soak_remaining(host: &Host) -> u32 {
    host.accessibility_tree(MAIN)
        .expect("the visible window publishes its tree")
        .iter()
        .find_map(|node| node.name().strip_suffix(" remaining")?.parse().ok())
        .expect("the remaining counter is in the tree")
}

fn soak_render_and_count(host: &mut Host) -> u32 {
    host.render().expect("render the changed window");
    soak_remaining(host)
}

fn soak_sample(host: &Host, started: Instant) -> SoakSample {
    let (working_set, private_bytes, handles) = soak_process_metrics();
    SoakSample {
        elapsed: started.elapsed(),
        working_set,
        private_bytes,
        handles,
        scene_builds: host.counters.scene_builds,
        presents: host.counters.presents,
        snapshots: host.runtime.presentation_builds(),
        remaining: soak_remaining(host),
    }
}

fn soak_print(label: &str, sample: SoakSample) {
    println!(
        "soak {label} t={:.1}s ws={}KB private={}KB handles={} scene_builds={} presents={} snapshots={} remaining={}",
        sample.elapsed.as_secs_f64(),
        sample.working_set / 1024,
        sample.private_bytes / 1024,
        sample.handles,
        sample.scene_builds,
        sample.presents,
        sample.snapshots,
        sample.remaining
    );
}

/// 设置 `ZENUI_SOAK_TRACE=1` 时逐步打印内存，定位长跑中的增长来源。
fn soak_trace(step: &str) {
    if std::env::var_os("ZENUI_SOAK_TRACE").is_none() {
        return;
    }
    let (working_set, private_bytes, handles) = soak_process_metrics();
    println!(
        "soak trace {step} ws={}KB private={}KB handles={handles}",
        working_set / 1024,
        private_bytes / 1024
    );
}

/// 等到任务结果真正投递并重绘；返回时的计数必须与预期一致。
fn soak_wait_for_remaining(host: &mut Host, expected: u32) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = soak_render_and_count(host);
        if remaining == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "a task delivery did not settle: expected {expected} remaining, saw {remaining}"
        );
        std::thread::sleep(Duration::from_millis(20));
        host.pump().expect("pump the delivery");
    }
}

/// 一个约 10 秒的脚本周期：键入、组合、添加、异步任务、主题、10k 滚动、
/// 详情窗口的创建/销毁与主窗口隐藏/显示。
///
/// 返回把本周期新增任务计入后的预期剩余数。
fn soak_cycle(host: &mut Host, cycle: u64, rows: u32, mut expected: u32) -> u32 {
    // 真实 WM_CHAR 字符走窗口过程 → 聚焦编辑器的插入路径。
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    for character in format!("Soak note {cycle}").chars() {
        send_msg(
            host,
            MSG {
                message: WM_CHAR,
                wParam: WPARAM(character as usize),
                ..Default::default()
            },
        );
    }
    // 每 4 个周期走一次 preedit → 提交；与真实 IME 共用运行时组合路径。
    if cycle % 4 == 1 {
        let node = host
            .runtime
            .presentation()
            .expect("snapshot")
            .find_label("What needs to be done?")
            .expect("draft")
            .id();
        with_main(host, |host, window| host.ime_start(window));
        with_main(host, |host, window| {
            host.apply_ime_composition(
                window,
                node,
                request(false, true),
                None,
                Some(String::from("zhong")),
            )
        });
        with_main(host, |host, window| {
            host.apply_ime_composition(
                window,
                node,
                request(true, false),
                Some(String::from("中文")),
                None,
            )
        });
    }
    if cycle % 5 == 4 {
        host.runtime.submit("Add task").expect("add the typed row");
        expected += 1;
    } else {
        host.runtime
            .input("What needs to be done?", "")
            .expect("clear the draft");
    }
    soak_trace("text");
    if cycle.is_multiple_of(2) {
        host.runtime.click_text("Theme").expect("toggle the theme");
        soak_trace("theme");
    }
    if cycle.is_multiple_of(3) {
        host.runtime
            .click_text("Load sample")
            .expect("start the sample task");
        host.runtime.wait_for_tasks();
        expected += 2;
        soak_wait_for_remaining(host, expected);
        soak_trace("task");
    }
    // 10k 行列表：UIA 跳到底部再回顶部，滚轮在两端移动虚拟化窗口。
    host.render().expect("render before scrolling");
    soak_trace("pre-scroll");
    let scroll = scroll_pattern(host);
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }
        .expect("queue the end jump");
    host.pump().expect("drain the end jump");
    soak_trace("end-jump");
    let scene = host.scene(MAIN).expect("the scrolled scene");
    assert_eq!(
        scene.scroll_offset(),
        scene.max_scroll_offset(),
        "the percent jump reaches the end of the list"
    );
    let minimum = i64::from(rows.saturating_sub(100)) * 37;
    assert!(
        i64::from(scene.scroll_offset()) >= minimum,
        "the list really holds {rows} rows: offset {} < {minimum}",
        scene.scroll_offset()
    );
    for _ in 0..3 {
        send_msg(
            host,
            MSG {
                message: WM_MOUSEWHEEL,
                wParam: WPARAM(((120i16 as u16) as usize) << 16),
                ..Default::default()
            },
        );
    }
    soak_trace("end-wheel");
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 0.0) }.expect("queue the top jump");
    host.pump().expect("drain the top jump");
    soak_trace("top-jump");
    for _ in 0..3 {
        send_msg(
            host,
            MSG {
                message: WM_MOUSEWHEEL,
                wParam: WPARAM(((-120i16 as u16) as usize) << 16),
                ..Default::default()
            },
        );
    }
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 0.0) }.expect("return to the top");
    host.pump().expect("drain the top return");
    soak_trace("top-wheel");

    if cycle % 7 == 6 {
        host.runtime
            .click_label("Open details")
            .expect("open the details window");
        // 直接运行时派发不会经过窗口过程；用真实唤醒消息结算窗口请求。
        send_msg(
            host,
            MSG {
                message: host_message::WAKE,
                ..Default::default()
            },
        );
        assert!(
            host.hwnd(zenui_demo::DETAILS_WINDOW).is_some(),
            "the details window opens"
        );
        soak_trace("details-open");
        host.render().expect("paint the details window");
        soak_trace("details-render");
        send_msg_in(
            host,
            zenui_demo::DETAILS_WINDOW,
            MSG {
                message: WM_CLOSE,
                ..Default::default()
            },
        );
        assert!(
            host.hwnd(zenui_demo::DETAILS_WINDOW).is_none(),
            "the details window closes without a prompt"
        );
        soak_trace("details-close");
    }

    if cycle % 6 == 5 {
        // 任务在可见窗口上启动，唤醒却在隐藏期间到达；隐藏窗口不再发布
        // 可访问性树，因此投递在 pump 中结算、显示后立即核对计数。
        host.runtime
            .click_text("Load sample")
            .expect("start a task before hiding");
        expected += 2;
        host.runtime.wait_for_tasks();
        host.hide(MAIN).expect("hide the window");
        host.pump().expect("pump the delivery while hidden");
        std::thread::sleep(Duration::from_millis(300));
        host.pump().expect("pump the late delivery while hidden");
        host.show(MAIN).expect("show the window");
        host.pump().expect("pump after showing");
        soak_wait_for_remaining(host, expected);
        soak_trace("hide-show");
    }

    let remaining = soak_render_and_count(host);
    assert_eq!(
        remaining, expected,
        "the model stayed consistent in cycle {cycle}"
    );
    assert!(
        host.accessibility_tree(MAIN)
            .expect("tree")
            .find_name("Error")
            .is_none(),
        "cycle {cycle} reported no task error"
    );
    expected
}

/// 30 分钟可见长跑；默认忽略，CI 不运行。
///
/// 运行方式（结果输出到文件，外部同时采样 GPU）：
///
/// ```text
/// ZENUI_SOAK_MINUTES=30 cargo test -p zenui-windows --lib -- \
///     --ignored --nocapture --test-threads=1 a_bounded_visible_soak
/// ```
///
/// 每分钟输出一行 `soak sample ...`。断言覆盖：任务计数与投递一致、
/// 散热后的静置窗口零重建、工作集/私有提交/句柄的有界增长。
#[test]
#[ignore = "a visible 30-minute soak is a local acceptance run"]
fn a_bounded_visible_soak_stays_flat() {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    /// 长跑期间保持系统与显示唤醒；退出时恢复连续状态。
    struct KeepAwake;
    impl Drop for KeepAwake {
        fn drop(&mut self) {
            // 安全：只恢复本线程的连续执行状态。
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
    }

    let minutes: u64 = std::env::var("ZENUI_SOAK_MINUTES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(30);
    let rows: u32 = std::env::var("ZENUI_SOAK_ROWS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(10_000);
    assert!(minutes >= 1, "the soak needs a minute to sample");

    // 安全：只改变本线程的执行状态；Drop 恢复。
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
    }
    let _awake = KeepAwake;

    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    zenui_demo::seed(&mut runtime).expect("seed the todo rows");
    let seeded = Instant::now();
    for index in 0..rows {
        runtime
            .input("What needs to be done?", &format!("Soak row {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
        if (index + 1) % 2_000 == 0 {
            println!(
                "soak seed {}/{} at {:.1}s",
                index + 1,
                rows,
                seeded.elapsed().as_secs_f64()
            );
        }
    }

    let mut host = Host::open(runtime, HostConfig::visible()).expect("open the visible host");
    // 种子有 2 行、其中 1 行已完成；之后每行都未完成。
    let mut expected = 1 + rows;
    host.render().expect("paint the first frame");
    println!(
        "soak start pid={} rows={} minutes={}",
        std::process::id(),
        rows,
        minutes
    );
    assert_eq!(
        soak_render_and_count(&mut host),
        expected,
        "the seeded model is on screen"
    );

    // 先排掉系统在首次显示时排队的 WM_PAINT，再记录静置基线。
    host.pump().expect("drain the startup paint");
    std::thread::sleep(Duration::from_millis(300));
    host.pump().expect("drain the late startup paint");
    host.render().expect("paint the settled frame");
    host.pump().expect("settle the repaint");
    // 启动后静置：没有焦点编辑器时不允许任何后台重建或呈现。
    let before = host.counters;
    std::thread::sleep(Duration::from_millis(1200));
    host.pump().expect("pump the idle window");
    assert_eq!(
        host.counters, before,
        "a freshly opened visible window idles without rebuilding"
    );

    let started = Instant::now();
    let total = Duration::from_secs(minutes * 60);
    let mut next_sample = Duration::from_secs(60);
    let mut cycle = 0;
    let mut samples = Vec::new();
    soak_print("sample", soak_sample(&host, started));
    while started.elapsed() < total {
        let cycle_started = Instant::now();
        expected = soak_cycle(&mut host, cycle, rows, expected);
        cycle += 1;
        let elapsed = cycle_started.elapsed();
        if elapsed < Duration::from_secs(10) {
            // 留出真实用户在两批操作之间的等待时间，也是空闲上限的探针。
            std::thread::sleep(Duration::from_secs(10) - elapsed);
            host.pump().expect("pump between cycles");
        }
        if started.elapsed() >= next_sample {
            let sample = soak_sample(&host, started);
            soak_print("sample", sample);
            samples.push(sample);
            next_sample += Duration::from_secs(60);
        }
    }

    // 收尾：移出编辑器焦点，排掉失焦帧排队的 WM_PAINT，再静置确认没有
    // 闪烁之外的后台重绘。
    host.runtime.blur().expect("blur the draft");
    host.render().expect("the settled frame");
    host.pump().expect("drain the blur paint");
    // 一次闪烁周期会呈现清除 caret 的最后一帧；之后再记录静置基线。
    std::thread::sleep(Duration::from_millis(1200));
    host.pump().expect("drain the caret erasure");
    let before = host.counters;
    let snapshots = host.runtime.presentation_builds();
    std::thread::sleep(Duration::from_millis(1500));
    host.pump().expect("pump the quiet window");
    assert_eq!(
        host.counters, before,
        "the soaked window stopped rebuilding once idle"
    );
    assert_eq!(
        host.runtime.presentation_builds(),
        snapshots,
        "no stale delivery rebuilt the presentation once idle"
    );
    let quiet = soak_sample(&host, started);
    soak_print("quiet", quiet);
    samples.push(quiet);
    assert_eq!(quiet.remaining, expected, "the final model is consistent");

    let first = samples.first().copied().expect("a start sample");
    let last = samples[samples.len() - 1];
    let middle = samples[samples.len() / 2];
    let working_growth = last.working_set.saturating_sub(first.working_set);
    let private_growth = last.private_bytes.saturating_sub(first.private_bytes);
    let handle_growth = last.handles.saturating_sub(first.handles);
    let late_growth = last.working_set.saturating_sub(middle.working_set);
    println!(
        "soak summary cycles={cycle} working_growth={}KB private_growth={}KB late_working_growth={}KB handle_growth={}",
        working_growth / 1024,
        private_growth / 1024,
        late_growth / 1024,
        handle_growth
    );
    assert!(
        working_growth <= 64 * 1024 * 1024,
        "the working set grew by {working_growth} bytes over the run"
    );
    assert!(
        private_growth <= 64 * 1024 * 1024,
        "private commit grew by {private_growth} bytes over the run"
    );
    assert!(
        late_growth <= 32 * 1024 * 1024,
        "the second half grew by {late_growth} bytes"
    );
    assert!(
        handle_growth <= 32,
        "the process gained {handle_growth} handles over the run"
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

// ---- #407 review: one downgrade policy across host entry points ----

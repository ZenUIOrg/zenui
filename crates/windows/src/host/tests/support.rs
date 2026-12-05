//! 测试模块树共享的 helper：宿主构造、消息派发与查询探针。

use super::*;
use zenui_render::{ImageAlphaMode, ImageAsset, ImageInfo};

pub(super) const MAIN: &str = "main";

/// 一个 1×1 的不透明红色图像与渲染它的窗口；用于 GPU 纹理与设备重建。
pub(super) fn open_image_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(120, 120), |_| {
                view! {
                    <view>
                        <image name="probe" class="w-10 h-10 object-fill" />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the image window");
    let image = ImageAsset::from_pixels(
        ImageInfo::new(1, 1)
            .expect("valid dimensions")
            .with_alpha(ImageAlphaMode::Straight),
        vec![255, 0, 0, 255],
    )
    .expect("valid pixels");
    let registry = ImageRegistry::new().with("probe", image);
    Host::open(runtime, HostConfig::hidden().with_images(registry)).expect("open the image host")
}

pub(super) fn wheel(lines: WheelLines) -> WheelScroll {
    WheelScroll {
        lines,
        accumulator: 0,
        anchor: 0,
    }
}

pub(super) fn open_two_window_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .titled("Main two")
                    .sized(320, 240),
                |_| view! { <text>"one"</text> },
            )?;
            catalog.window(
                WindowSpec::new("second")
                    .titled("Second two")
                    .sized(200, 120),
                |_| view! { <text>"two"</text> },
            )?;
            Ok(())
        })
        .expect("declare two windows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.show("second").expect("show second");
    host.render().expect("render both");
    host
}

pub(super) fn open_two_input_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <text-input aria:label="main-input" /> }
            })?;
            catalog.window(WindowSpec::new("second"), |_| {
                view! { <text-input aria:label="second-input" /> }
            })?;
            Ok(())
        })
        .expect("declare two input windows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.show("second").expect("show second");
    host.render().expect("render both");
    host
}

pub(super) fn open_host() -> Host {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    zenui_demo::seed(&mut runtime).expect("seed the todo rows");
    Host::open(runtime, HostConfig::hidden()).expect("open host")
}

/// 测试期记录器：`&'static` 是 Copy，事件闭包重复构造时不会把 view 的
/// factory 变成 `FnOnce`；每个探针实例各自泄漏一块极小的状态。
pub(super) fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// 一个 Confirm 主窗口与它声明的确认窗口；确认窗口用按钮回复。
pub(super) fn open_confirm_host() -> Host {
    const CONFIRM: &str = "confirm";
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window.request_show(CONFIRM).expect("show the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    let draft = signal(String::new());
                    view! {
                        <view>
                            <text-input
                                aria:label="draft"
                                value={draft}
                                on:input=move |value: String| draft.set(value)
                            />
                        </view>
                    }
                },
            )?;
            catalog.window(WindowSpec::new(CONFIRM).confirmation_for(MAIN), |window| {
                let request = window
                    .close_request()
                    .expect("read the close request")
                    .expect("a pending epoch");
                view! {
                    <view>
                        <button
                            aria:label="Allow"
                            on:click=move || request.allow().expect("allow")
                        >"Allow"</button>
                        <button
                            aria:label="Deny"
                            on:click=move || request.deny().expect("deny")
                        >"Deny"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the confirmation catalog");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the primary window");
    host
}

pub(super) fn click_label_in(host: &mut Host, key: &'static str, label: &str) {
    for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
        send_msg_in(
            host,
            key,
            MSG {
                message,
                wParam: WPARAM(0),
                lParam: label_center_lparam(host, key, label),
                ..Default::default()
            },
        );
    }
}

/// [`click_label_in`] 的错误容忍版本：返回窗口过程留下的错误而不是 panic。
pub(super) fn click_label_in_result(
    host: &mut Host,
    key: &'static str,
    label: &str,
) -> Option<HostError> {
    let lparam = label_center_lparam(host, key, label);
    let mut error = None;
    for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
        if let Some(failure) = dispatch_msg_in(
            host,
            key,
            MSG {
                message,
                wParam: WPARAM(0),
                lParam: lparam,
                ..Default::default()
            },
        ) {
            error = Some(failure);
        }
    }
    error
}

/// 标签元素中心的客户区坐标。
pub(super) fn label_center_lparam(host: &Host, key: &'static str, label: &str) -> LPARAM {
    let ctx = host.windows[key].ctx;
    let node = host
        .runtime
        .presentation_of(ctx)
        .expect("window snapshot")
        .find_label(label)
        .expect("labelled element")
        .id();
    let scene = host.scene(key).expect("a rendered scene");
    let rect = scene.node(node).expect("element").rect();
    let scale = scene.viewport().scale();
    let x = ((rect.x + rect.width / 2.0) * scale).round() as isize;
    let y = ((rect.y + rect.height / 2.0) * scale).round() as isize;
    LPARAM((x & 0xffff) | ((y & 0xffff) << 16))
}

/// 在 primary 窗口上执行需要窗口与宿主共享资源的动作。
pub(super) fn with_main<R>(
    host: &mut Host,
    action: impl FnOnce(&mut Host, &mut WindowHost) -> Result<R, HostError>,
) -> R {
    host.with_window(MAIN, action).expect("window action")
}

/// 通过真实窗口过程同步派发一条消息，验证路由而不是直接调用处理函数。
pub(super) fn send_msg(host: &mut Host, message: MSG) {
    send_msg_in(host, MAIN, message);
}

pub(super) fn send_msg_in(host: &mut Host, key: &'static str, message: MSG) {
    if let Some(error) = dispatch_msg_in(host, key, message) {
        panic!("the window procedure failed: {error}");
    }
}

/// 同步派发一条消息并返回窗口过程留下的错误，而不是 panic；用于验证
/// 错误路径上的宿主行为。
pub(super) fn dispatch_msg_in(
    host: &mut Host,
    key: &'static str,
    message: MSG,
) -> Option<HostError> {
    let hwnd = host.hwnd(key).expect("a live window");
    {
        let _pointer = HostPointer::install(host as *mut Host);
        // 安全：SendMessageW 在调用线程同步调用窗口过程；调用期间不使用 host。
        unsafe {
            SendMessageW(
                hwnd,
                message.message,
                Some(message.wParam),
                Some(message.lParam),
            );
        }
    }
    host.sync_windows().expect("sync windows");
    if let Err(error) = host.sync_deadline_timer() {
        return Some(error);
    }
    if std::mem::take(&mut host.focus_after_sync) {
        host.focus_native_focused_window()
            .expect("focus the active window");
    }
    host.repaint_changed_windows().expect("repaint");
    host.deferred_error.take()
}

pub(super) fn editor_node(host: &Host) -> NodeId {
    host.runtime
        .presentation()
        .expect("snapshot")
        .find_label("Edit Write tests")
        .expect("editor")
        .id()
}

pub(super) fn request(commit: bool, update: bool) -> ImeRequest {
    ImeRequest { commit, update }
}

pub(super) fn pointer_lparam(point: Point, scale: f32) -> LPARAM {
    let x = (point.x * scale).round() as i16;
    let y = (point.y * scale).round() as i16;
    LPARAM((x as isize & 0xffff) | ((y as isize & 0xffff) << 16))
}

/// 只用公开 Host API 与原生消息找到标签元素的中心。
pub(super) fn public_label_center(host: &Host, key: &'static str, label: &str) -> LPARAM {
    let snapshot = host.presentation(key).expect("window snapshot");
    let node = snapshot.find_label(label).expect("labelled element").id();
    let scene = host.scene(key).expect("a rendered scene");
    let rect = scene.node(node).expect("element").rect();
    let scale = scene.viewport().scale();
    let x = ((rect.x + rect.width / 2.0) * scale).round() as isize;
    let y = ((rect.y + rect.height / 2.0) * scale).round() as isize;
    LPARAM((x & 0xffff) | ((y & 0xffff) << 16))
}

/// 向公开 HWND 投递一条原生消息；由 [`Host::pump`] 统一结算。
pub(super) fn post_window_message(
    host: &Host,
    key: &'static str,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) {
    let hwnd = host.hwnd(key).expect("a live window");
    // 安全：HWND 由宿主窗口条目持有；消息只排队，pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), message, wparam, lparam) }.expect("post the message");
}

/// 只用公开 Host API 点击一个有标签的元素。
pub(super) fn public_click(host: &mut Host, key: &'static str, label: &str) {
    let lparam = public_label_center(host, key, label);
    post_window_message(host, key, WM_LBUTTONDOWN, WPARAM(0), lparam);
    post_window_message(host, key, WM_LBUTTONUP, WPARAM(0), lparam);
    host.pump().expect("pump the posted click");
}

#[component]
pub(super) fn HostFlushBomb() -> MountResult<MountPlan> {
    Err(MountError::Component("focus flush boom"))
}

pub(super) fn root_fragment(host: &mut Host) -> IRawElementProviderFragment {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.accessibility_provider(hwnd)
        .expect("a root provider")
        .cast()
        .expect("fragment root")
}

pub(super) fn scroll_pattern(host: &mut Host) -> IScrollProvider {
    let root = root_fragment(host);
    let simple: IRawElementProviderSimple = root.cast().expect("simple root provider");
    pattern(&simple, UIA_ScrollPatternId)
}

pub(super) fn pattern<T: Interface>(
    simple: &IRawElementProviderSimple,
    id: windows::Win32::UI::Accessibility::UIA_PATTERN_ID,
) -> T {
    unsafe { simple.GetPatternProvider(id) }
        .expect("a pattern provider")
        .cast()
        .expect("the requested pattern interface")
}

/// 一个卸载时 panic 的 owner cleanup。
#[component]
pub(super) fn PublicCleanupBranch() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("public cleanup boom"));
    view! { <text>"payload"</text> }
}

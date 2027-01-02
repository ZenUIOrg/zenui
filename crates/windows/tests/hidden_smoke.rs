#![cfg(windows)]
#![allow(unused_braces)]

// `zenui-macro` 展开使用 `::zenui::…` 绝对路径；把 runtime 暴露为 `zenui`。
extern crate zenui_runtime as zenui;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::rc::Rc;
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    IsWindowEnabled, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_END, VK_ESCAPE, VK_HOME, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_S, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};
use zenui_behavior::drag::{
    DragAxis, DragEvent, SliderBehavior, SliderEvent, TrackGeometry, ValueRange,
};
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, ChangeReason, Command, HostClock};
use zenui_behavior::popup::{FocusRestore, PopupConfig, PopupEvent, PopupStack, PopupUpdate};
use zenui_macro::{component, view};
use zenui_runtime::prelude::*;
use zenui_ui::{
    HoverCard, Popover, PopoverController, PopoverOpen, PopoverOptions, ScrollView,
    ScrollViewOptions, Tooltip, TooltipController, TooltipOptions,
};

use zenui_render::{DecorationKind, FontAsset, Point, SceneElement, TextAssets, Visual};
use zenui_style::theme::Theme;
use zenui_style::token::ColorToken;
use zenui_test_support::COLOR_EMOJI_COLR;
use zenui_windows::accessibility::ControlType;
use zenui_windows::{Host, HostConfig, HostError, SystemPreferences};

/// Todo demo 的 primary 目录键。
const MAIN: &str = "main";

fn open_host() -> Host {
    open_host_with(HostConfig::hidden())
}

fn open_host_with(config: HostConfig) -> Host {
    let mut runtime = zenui::Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    zenui_demo::seed(&mut runtime).expect("seed the todo rows");
    Host::open(runtime, config).expect("open a host")
}

fn open_tall_host(rows: usize) -> Host {
    let mut runtime = zenui::Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..rows {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    Host::open(runtime, HostConfig::hidden()).expect("open a tall host")
}

#[component]
fn WindowTaskProbe(window: WindowCtx) -> MountResult<MountPlan> {
    let start = move || {
        let _ = window.task_scope().spawn(|_| String::from("late"));
    };
    view! {
        <view role="main">
            <button aria:label="Start task" on:click={move || start()}>
                "Start task"
            </button>
        </view>
    }
}

fn open_task_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |window| view! { <WindowTaskProbe window={window} /> },
            )?;
            Ok(())
        })
        .expect("declare the task probe window");
    runtime.show(MAIN).expect("show the task probe window");
    Host::open(runtime, HostConfig::hidden()).expect("open the task probe host")
}

fn open_empty_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new("main").primary().sized(0, 0),
                |_| view! { <text>"empty"</text> },
            )?;
            Ok(())
        })
        .expect("declare the empty window");
    Host::open(runtime, HostConfig::hidden()).expect("open a zero-sized host")
}

/// 把 popup 模型的命令落到 overlay `open` 与元素引用上。
///
/// 生产组件把 `Open`/`Close` 落到自己的信号；探针用固定目标标签区分 overlay
/// 与 trigger，让隐藏 smoke 验证真实指针/Escape 路由与焦点恢复。
fn apply_popup(
    update: PopupUpdate<&'static str>,
    open: Signal<bool>,
    panel: ElementRef,
    trigger: ElementRef,
) {
    for command in update.into_commands() {
        match command {
            Command::Open {
                target: "panel", ..
            } => open.set(true),
            Command::Close {
                target: "panel", ..
            } => open.set(false),
            Command::Focus("panel") => {
                let _ = panel.focus();
            }
            Command::Focus("trigger") => {
                let _ = trigger.focus();
            }
            _ => {}
        }
    }
}

#[component]
fn PopupProbe() -> MountResult<MountPlan> {
    let open = signal(false);
    let trigger = element_ref();
    let panel = element_ref();
    let mut stack = PopupStack::new();
    let id = stack
        .register(
            PopupConfig::new("panel")
                .with_trigger("trigger")
                .with_initial_focus("panel")
                .with_focus_restore(FocusRestore::Trigger),
        )
        .map_err(|_| MountError::Setup("register the popup"))?;
    let behavior = Rc::new(RefCell::new(stack));
    let click_behavior = Rc::clone(&behavior);
    let key_behavior = Rc::clone(&behavior);

    view! {
        <view
            role="main"
            on:keydown={move |event: &mut KeyEvent| {
                if event.key() == Key::Escape {
                    let update = key_behavior.borrow_mut().apply(PopupEvent::Escape);
                    apply_popup(update, open, panel, trigger);
                }
            }}
        >
            <button
                ref={trigger}
                aria:label="Open popup"
                on:click={move || {
                    let update = if open.get() {
                        click_behavior.borrow_mut().apply(PopupEvent::RequestClose {
                            id,
                            reason: ChangeReason::TriggerPress,
                        })
                    } else {
                        click_behavior.borrow_mut().apply(PopupEvent::RequestOpen {
                            id,
                            reason: ChangeReason::TriggerPress,
                        })
                    };
                    apply_popup(update, open, panel, trigger);
                }}
            >"Open popup"</button>
            <overlay anchor={trigger} side="bottom" align="start" open={open} anchor-facts="none">
                <view class="p-2">
                    <text-input ref={panel} aria:label="Popup field" />
                </view>
            </overlay>
        </view>
    }
}

fn open_popup_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |_| view! { <PopupProbe /> },
            )?;
            Ok(())
        })
        .expect("declare the popup probe window");
    Host::open(runtime, HostConfig::hidden()).expect("open the popup probe host")
}

/// 真实受控 Popover + 滚动容器：锚点事实与窗口事实走同一条组件路径。
///
/// 父级像真实应用一样接受打开提案；`closes` 统计父级观察到的关闭。
#[component]
fn FactPopoverProbe(closes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let count = Rc::clone(&closes);
    let controller = PopoverController::new(
        PopoverOptions::default()
            .open(PopoverOpen::Controlled(open))
            .on_open_change(move |is_open: bool, _| {
                if is_open {
                    open.set(true);
                } else {
                    count.set(count.get().saturating_add(1));
                }
            }),
    )?;
    view! {
        <view class="w-full h-full">
            <ScrollView
                label="Scroller"
                options={ScrollViewOptions::default().max_height(px(120.0))}
            >
                <view style:height={once(px(20.0))} />
                <Popover
                    label="Settings"
                    trigger_label="Open settings"
                    controller={controller}
                    trigger={|| view! { <text>"Open settings"</text> }}
                >
                    <text aria:label="Panel body">"Panel body"</text>
                </Popover>
                <view style:height={once(px(400.0))} />
            </ScrollView>
        </view>
    }
}

fn open_fact_popover_host(closes: Rc<Cell<u32>>) -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                move |_| {
                    let closes = Rc::clone(&closes);
                    view! { <FactPopoverProbe closes={closes} /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the fact popover probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the fact popover host");
    host.render().expect("render the fact popover probe");
    host
}

/// 可滚动的窗口根 + 真实受控 Popover：验证滚动默认动作之后的事实重绘。
#[component]
fn RootFactPopoverProbe(closes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let count = Rc::clone(&closes);
    let controller = PopoverController::new(
        PopoverOptions::default()
            .open(PopoverOpen::Controlled(open))
            .on_open_change(move |is_open: bool, _| {
                if is_open {
                    open.set(true);
                } else {
                    count.set(count.get().saturating_add(1));
                }
            }),
    )?;
    view! {
        <view style:height={once(px(600.0))}>
            <view style:height={once(px(20.0))} />
            <Popover
                label="Settings"
                trigger_label="Open settings"
                controller={controller}
                trigger={|| view! { <text>"Open settings"</text> }}
            >
                <text aria:label="Panel body">"Panel body"</text>
            </Popover>
            <view style:height={once(px(500.0))} />
        </view>
    }
}

fn open_root_fact_popover_host(closes: Rc<Cell<u32>>) -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                move |_| {
                    let closes = Rc::clone(&closes);
                    view! { <RootFactPopoverProbe closes={closes} /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the root fact popover window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the root fact host");
    host.render().expect("render the root fact probe");
    host
}

fn pointer_lparam(point: Point, scale: f32) -> LPARAM {
    let x = (point.x * scale).round() as i16;
    let y = (point.y * scale).round() as i16;
    LPARAM((x as isize & 0xffff) | ((y as isize & 0xffff) << 16))
}

fn post_pointer(host: &Host, message: u32, point: Point, scale: f32) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), message, WPARAM(0), pointer_lparam(point, scale))
            .expect("post the pointer message");
    }
}

fn post_down(host: &Host, point: Point, scale: f32) {
    post_pointer(host, WM_LBUTTONDOWN, point, scale);
}

fn post_up(host: &Host, point: Point, scale: f32) {
    post_pointer(host, WM_LBUTTONUP, point, scale);
}

fn post_move(host: &Host, point: Point, scale: f32) {
    post_pointer(host, WM_MOUSEMOVE, point, scale);
}

fn post_drag_move(host: &Host, point: Point, scale: f32) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，`WPARAM(1)` 携带 `MK_LBUTTON` 表示主键按住拖选。
    unsafe {
        PostMessageW(
            Some(hwnd),
            WM_MOUSEMOVE,
            WPARAM(1),
            pointer_lparam(point, scale),
        )
        .expect("post the drag move message");
    }
}

fn post_null(host: &Host) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), 0, WPARAM(0), LPARAM(0)).expect("post WM_NULL");
    }
}

fn post_focus_lost(host: &Host) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_KILLFOCUS, WPARAM(0), LPARAM(0)).expect("post focus loss");
    }
}

fn post_leave(host: &Host) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_MOUSELEAVE, WPARAM(0), LPARAM(0)).expect("post the leave");
    }
}

fn post_click(host: &Host, point: Point, scale: f32) {
    post_down(host, point, scale);
    post_up(host, point, scale);
}

fn post_char(host: &Host, character: char) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_CHAR, WPARAM(character as usize), LPARAM(0))
            .expect("post the character");
    }
}

fn post_key(host: &Host, key: VIRTUAL_KEY) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(key.0 as usize), LPARAM(0))
            .expect("post the key");
    }
}

fn post_keyup(host: &Host, key: VIRTUAL_KEY) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_KEYUP, WPARAM(key.0 as usize), LPARAM(0))
            .expect("post the keyup");
    }
}

fn post_sys_key(host: &Host, message: u32, key: VIRTUAL_KEY) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), message, WPARAM(key.0 as usize), LPARAM(0))
            .expect("post the system key");
    }
}

fn post_wheel(host: &Host, delta: i16) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let wparam = WPARAM(((delta as u16 as u32) << 16) as usize);
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_MOUSEWHEEL, wparam, LPARAM(0)).expect("post the wheel");
    }
}

fn system_wheel_lines() -> u32 {
    let mut lines = 3u32;
    // 安全：lines 是本地输出缓冲；读取设置不改变系统状态。
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    lines
}

fn glyphs(host: &Host, id: NodeId) -> usize {
    host.scene(MAIN)
        .expect("a rendered scene")
        .node(id)
        .expect("element")
        .text()
        .iter()
        .map(|run| run.glyphs().len())
        .sum()
}

fn focused_id(host: &Host) -> Option<NodeId> {
    host.scene(MAIN)
        .expect("a rendered scene")
        .elements()
        .iter()
        .find(|element| element.focused())
        .map(SceneElement::id)
}

fn post_close(host: &Host) {
    post_close_in(host, MAIN);
}

fn post_close_in(host: &Host, key: &str) {
    let hwnd = host.hwnd(key).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).expect("post the close");
    }
}

fn first_text_glyph(host: &Host) -> u32 {
    host.scene(MAIN)
        .expect("a rendered scene")
        .elements()
        .iter()
        .find(|element| matches!(element.visual(), Visual::Text))
        .and_then(|element| element.text().first())
        .and_then(|run| run.glyphs().first())
        .expect("a text glyph")
        .id
}

fn point_in_text(host: &Host, id: NodeId, fraction: f32) -> Point {
    let scene = host.scene(MAIN).expect("a rendered scene");
    let element = scene.node(id).expect("element");
    let glyphs: Vec<_> = element.text().iter().flat_map(|run| run.glyphs()).collect();
    let start = glyphs.first().map_or(element.rect().x, |glyph| glyph.x);
    let end = glyphs.last().map_or(start, |glyph| glyph.x + glyph.advance);
    Point::new(
        start + (end - start) * fraction,
        element.rect().y + element.rect().height / 2.0,
    )
}

fn checkbox_ids(host: &Host) -> Vec<NodeId> {
    host.scene(MAIN)
        .expect("a rendered scene")
        .elements()
        .iter()
        .filter(|element| matches!(element.visual(), Visual::Checkbox { .. }))
        .map(SceneElement::id)
        .collect()
}

fn button_at(host: &Host, index: usize) -> (Point, f32) {
    let scene = host.scene(MAIN).expect("a rendered scene");
    let button = scene
        .elements()
        .iter()
        .filter(|element| matches!(element.visual(), Visual::Button { .. }))
        .nth(index)
        .expect("a button");
    let rect = button.rect();
    (
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        scene.viewport().scale(),
    )
}

/// 处理排队消息直到条件成立；超出时限说明唤醒链路没有把状态送达。
fn pump_until(host: &mut Host, mut reached: impl FnMut(&Host) -> bool) {
    for _ in 0..500 {
        if reached(host) {
            return;
        }
        assert!(
            !host.pump().expect("process queued messages"),
            "no close was posted"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(reached(host), "the expected state did not arrive");
}

fn center_of(host: &Host, predicate: impl Fn(&SceneElement) -> bool) -> (NodeId, Point, f32) {
    let scene = host.scene(MAIN).expect("a rendered scene");
    let element = scene
        .elements()
        .iter()
        .find(|element| predicate(element))
        .expect("a matching scene element");
    let rect = element.rect();
    let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    (element.id(), point, scene.viewport().scale())
}

#[test]
fn a_hidden_window_configures_a_surface_and_reads_back_a_frame() {
    let mut host = open_host();

    host.render().expect("render and present a surface frame");
    let frame = host.read_frame(MAIN).expect("render and read back a frame");

    assert!(frame.width() > 0 && frame.height() > 0);
    assert_eq!(
        frame.pixels().len(),
        (frame.width() * frame.height() * 4) as usize
    );
    assert_eq!(
        frame.pixel(4, 4),
        Some(
            Theme::light()
                .color(ColorToken::Background)
                .expect("light background")
        ),
        "the root surface paints the light background role"
    );
    let distinct: BTreeSet<[u8; 4]> = frame.pixels().as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct.len() > 3,
        "the frame contains control and text pixels, got {distinct:?}"
    );
}

fn open_color_glyph_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 160),
                |_| {
                    let value = signal(String::from("A\u{1F600}"));
                    view! {
                        <view role="main" class="flex-col p-4 gap-2">
                            <text-input
                                aria:label="Emoji"
                                value={value}
                                on:input={move |next: String| value.set(next)}
                            />
                            <text aria:label="Banner" class="text-2xl">"A\u{1F600}"</text>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare the color glyph window");
    let assets = TextAssets::new("ZenUI Color Colr").with_font(FontAsset::new(COLOR_EMOJI_COLR));
    Host::open(runtime, HostConfig::hidden().with_text_assets(assets))
        .expect("open the color glyph host")
}

#[test]
fn app_delivered_color_glyphs_render_in_the_real_host() {
    let mut host = open_color_glyph_host();
    let frame = host.read_frame(MAIN).expect("read the color frame");
    let distinct: BTreeSet<[u8; 4]> = frame.pixels().as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct.contains(&[0, 0, 255, 255]),
        "the red COLR layer reaches the real surface, got {distinct:?}"
    );
    assert!(
        distinct.contains(&[0, 255, 0, 255]),
        "the green COLR layer reaches the real surface"
    );
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let node = tree.find_name("Emoji").expect("the input is exposed");
    assert_eq!(
        node.value(),
        Some("A\u{1F600}"),
        "UIA publishes the exact scalar text regardless of color glyphs"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn system_preferences_can_be_injected_and_changed_through_the_public_api() {
    let injected = SystemPreferences::new(true, 150);
    let mut host = open_host_with(HostConfig::hidden().with_system_preferences(injected));
    assert_eq!(
        host.system_preferences(),
        injected,
        "the hidden host uses the injected preferences instead of sampling"
    );

    let changed = SystemPreferences::new(false, 225);
    host.set_system_preferences(changed);
    assert_eq!(host.system_preferences(), changed);
    host.render()
        .expect("render after the preference change without a model transaction");
}

#[test]
fn resizing_relayouts_and_reads_back_a_matching_frame() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let before = host.scene(MAIN).expect("scene").viewport().width();

    host.resize(MAIN, 640, 480).expect("resize the host");
    let scene = host.scene(MAIN).expect("scene after resize");
    let scale = scene.viewport().scale();
    assert!(
        (scene.viewport().width() - 640.0).abs() < 2.0,
        "the logical viewport follows the requested size"
    );
    assert_ne!(scene.viewport().width(), before);

    let frame = host.read_frame(MAIN).expect("frame after resize");
    let expected_width = (640.0 * scale).round() as u32;
    assert!(
        frame.width().abs_diff(expected_width) <= 1,
        "frame width {} matches the physical size {expected_width}",
        frame.width()
    );
    assert_eq!(
        frame.pixel(4, 4),
        Some(
            Theme::light()
                .color(ColorToken::Background)
                .expect("light background")
        ),
        "the resized frame paints the root background"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn closing_the_window_ends_the_loop_and_reopening_mounts_fresh() {
    let mut host = open_host();
    host.request_close(MAIN).expect("post WM_CLOSE");
    host.run().expect("the message loop exits on close");
    drop(host);

    let mut reopened = open_host();
    reopened.render().expect("render a fresh activation");
}

#[test]
fn an_empty_client_area_renders_nothing_and_refuses_readback() {
    let mut host = open_empty_host();

    host.render()
        .expect("rendering an empty client area is a no-op");
    assert!(
        matches!(host.read_frame(MAIN), Err(HostError::Readback(_))),
        "readback of an empty client area reports a readback error"
    );
}

fn open_multiline_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 160),
                |_| {
                    let body = signal(String::from("one\ntwo\nthree"));
                    let submits = signal(0_i32);
                    view! {
                        <view role="main">
                            <form on:submit={move |_event: &mut SubmitEvent| {
                                submits.set(submits.get() + 1);
                            }}>
                                <view class="h-10 flex-col">
                                    <text-input
                                        aria:label="Body"
                                        value={body}
                                        multiline={true}
                                        rows={2}
                                        on:input={move |next: String| body.set(next)}
                                    />
                                </view>
                            </form>
                            <text>{move || submits.get().to_string()}</text>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare the multiline window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the multiline host");
    host.render().expect("render the multiline window");
    host
}

#[test]
fn a_multiline_input_scrolls_internally_and_enter_inserts_a_newline() {
    let mut host = open_multiline_host();
    let (id, _, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && !element.text().is_empty()
    });
    post_click(&host, point_in_text(&host, id, 0.9), scale);
    host.pump().expect("focus the multiline input");

    // Home 到当前视觉行行首，PageUp/PageDown 按视觉行翻页；末行显露时
    // 输入自己的容器向下滚动。
    post_key(&host, VK_HOME);
    host.pump().expect("line start");
    post_key(&host, VK_PRIOR);
    host.pump().expect("page up");
    let first_line = host
        .presentation(MAIN)
        .expect("snapshot")
        .node(id)
        .and_then(|element| element.edit())
        .expect("edit state")
        .caret();
    assert_eq!(first_line, 0, "PageUp reaches the first visual line");
    let start = host.scene(MAIN).expect("scene").scroll_container(Some(id));
    assert_eq!(
        start.map(|container| container.offset().y()),
        Some(0),
        "the first line needs no internal scroll"
    );

    post_key(&host, VK_NEXT);
    host.pump().expect("page down");
    let third_line = host
        .presentation(MAIN)
        .expect("snapshot")
        .node(id)
        .and_then(|element| element.edit())
        .expect("edit state")
        .caret();
    assert!(
        third_line > first_line,
        "PageDown moves the caret downwards"
    );
    let offset = host
        .scene(MAIN)
        .expect("scene")
        .scroll_container(Some(id))
        .expect("the editor owns a scroll container")
        .offset()
        .y();
    assert!(offset > 0, "the caret reveal scrolls the editor itself");

    // Enter 插入换行，绝不提交最近的表单。
    let before = host
        .presentation(MAIN)
        .expect("snapshot")
        .node(id)
        .and_then(|element| element.text_value())
        .expect("value")
        .to_owned();
    post_key(&host, VK_RETURN);
    host.pump().expect("insert the newline");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let after = snapshot
        .node(id)
        .and_then(|element| element.text_value())
        .expect("value");
    assert_eq!(after.chars().count(), before.chars().count() + 1);
    assert_eq!(
        after.matches('\n').count(),
        before.matches('\n').count() + 1,
        "Enter inserts exactly one newline"
    );
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert!(
        tree.find_name("0").is_some(),
        "multiline Enter never submits the form"
    );

    // 上移回到前一个视觉行，保持视觉列。
    let caret = snapshot
        .node(id)
        .and_then(|element| element.edit())
        .expect("edit")
        .caret();
    post_key(&host, VK_UP);
    host.pump().expect("up");
    let up = host
        .presentation(MAIN)
        .expect("snapshot")
        .node(id)
        .and_then(|element| element.edit())
        .expect("edit state")
        .caret();
    assert!(up < caret, "Up moves to the previous visual line");

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn clicking_a_text_input_focuses_it_and_changes_the_frame() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let before = host.read_frame(MAIN).expect("baseline frame");

    let (id, _, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && !element.text().is_empty()
    });
    // 先点击靠右处聚焦，让 caret 落在文本末尾。
    post_click(&host, point_in_text(&host, id, 0.8), scale);
    assert!(
        !host.pump().expect("focus the text input"),
        "no close was posted"
    );
    let initial_caret = host.scene(MAIN).expect("scene").caret(id).expect("caret").x;

    // 再点击靠左处应把它移回文本内部。
    post_click(&host, point_in_text(&host, id, 0.2), scale);
    assert!(
        !host.pump().expect("process the click"),
        "no close was posted"
    );

    let focused = host.read_frame(MAIN).expect("frame after the click");
    assert!(
        host.scene(MAIN)
            .expect("scene after the click")
            .node(id)
            .expect("text input")
            .focused(),
        "the click focuses the text input"
    );
    let placed_caret = host.scene(MAIN).expect("scene").caret(id).expect("caret").x;
    assert!(
        placed_caret < initial_caret - 10.0,
        "the click moves the caret into the text"
    );
    assert_ne!(
        before.pixels(),
        focused.pixels(),
        "the focused caret changes the frame"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn clicking_blank_space_clears_focus() {
    let mut host = open_host();
    host.render().expect("render the initial frame");

    let (id, _, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && !element.text().is_empty()
    });
    post_click(&host, point_in_text(&host, id, 0.8), scale);
    host.pump().expect("process the focus click");
    assert!(
        host.scene(MAIN)
            .expect("scene after focus")
            .node(id)
            .expect("text input")
            .focused(),
        "the input starts focused"
    );

    // 根容器左上角的空白不是可聚焦内容，应清除焦点。
    post_click(&host, Point::new(2.0, 2.0), scale);
    host.pump().expect("process the blur click");
    assert!(
        !host
            .scene(MAIN)
            .expect("scene after blur")
            .node(id)
            .expect("text input")
            .focused(),
        "clicking non-focusable space clears focus"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn clicking_a_checkbox_toggles_its_visual_state() {
    let mut host = open_host();
    host.render().expect("render the initial frame");

    let (id, point, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::Checkbox { .. })
    });
    assert!(
        matches!(
            host.scene(MAIN)
                .expect("scene")
                .node(id)
                .expect("checkbox")
                .visual(),
            Visual::Checkbox { checked: true }
        ),
        "the first item starts completed"
    );

    let before = host.read_frame(MAIN).expect("baseline frame");
    let counter = first_text_glyph(&host);
    post_click(&host, point, scale);
    assert!(
        !host.pump().expect("process the click"),
        "no close was posted"
    );

    let after = host.read_frame(MAIN).expect("frame after the click");
    assert_ne!(
        before.pixels(),
        after.pixels(),
        "the toggled checkbox changes the frame"
    );
    assert!(
        matches!(
            host.scene(MAIN)
                .expect("scene after click")
                .node(id)
                .expect("checkbox")
                .visual(),
            Visual::Checkbox { checked: false }
        ),
        "the checkbox click toggles the Todo"
    );
    assert_ne!(
        first_text_glyph(&host),
        counter,
        "toggling the Todo updates the remaining counter"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn clicking_the_add_button_submits_the_form_once() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (_, input, scale) = center_label(&host, MAIN, "What needs to be done?");
    post_click(&host, input, scale);
    host.pump().expect("focus the draft");
    post_char(&host, 'Z');
    host.pump().expect("type into the draft");
    assert_eq!(checkbox_ids(&host).len(), 2);

    let (add, scale) = button_at(&host, 0);
    post_click(&host, add, scale);
    host.pump().expect("activate the Add submit button");
    assert_eq!(
        checkbox_ids(&host).len(),
        3,
        "the submit button adds exactly one row"
    );
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .find_label("What needs to be done?")
            .expect("draft")
            .text_value(),
        Some(""),
        "on:submit clears the draft once"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn clicking_the_active_filter_hides_completed_items() {
    let mut host = open_host();
    host.render().expect("render the initial frame");

    let (_, active, scale) = {
        let scene = host.scene(MAIN).expect("scene");
        let buttons: Vec<_> = scene
            .elements()
            .iter()
            .filter(|element| matches!(element.visual(), Visual::Button { .. }))
            .collect();
        // 前四个按钮依次是 Add、All、Active、Done。
        let button = buttons.get(2).expect("the Active filter button");
        let rect = button.rect();
        (
            button.id(),
            Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
            scene.viewport().scale(),
        )
    };
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .filter(|element| matches!(element.visual(), Visual::Checkbox { .. }))
            .count(),
        2,
        "the unfiltered list shows both items"
    );

    post_click(&host, active, scale);
    assert!(
        !host.pump().expect("process the click"),
        "the window stays live"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene after click")
            .elements()
            .iter()
            .filter(|element| matches!(element.visual(), Visual::Checkbox { .. }))
            .count(),
        1,
        "the Active filter hides the completed item"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn typing_and_enter_add_a_todo() {
    let mut host = open_host();
    host.render().expect("render the initial frame");

    let (draft, point, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && element.text().is_empty()
    });
    post_click(&host, point, scale);
    host.pump().expect("focus the draft input");
    let before = host.read_frame(MAIN).expect("focused frame");

    for character in "Read".chars() {
        post_char(&host, character);
    }
    host.pump().expect("process the typed characters");
    assert_eq!(glyphs(&host, draft), 4, "typing inserts the characters");

    let typed = host.read_frame(MAIN).expect("frame after typing");
    assert_ne!(
        before.pixels(),
        typed.pixels(),
        "typed text changes the frame"
    );

    post_key(&host, VK_RETURN);
    host.pump().expect("submit the draft");
    assert_eq!(checkbox_ids(&host).len(), 3, "Enter adds the typed Todo");
    assert_eq!(glyphs(&host, draft), 0, "submitting clears the draft");

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn backspace_delete_and_navigation_edit_the_focused_input() {
    let mut host = open_host();
    host.render().expect("render the initial frame");

    let (editor, _, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && !element.text().is_empty()
    });
    post_click(&host, point_in_text(&host, editor, 0.2), scale);
    host.pump().expect("focus the editor");
    let length = glyphs(&host, editor);
    assert!(length >= 3, "the seeded editor has text");

    post_key(&host, VK_END);
    host.pump().expect("move to the end");
    post_key(&host, VK_BACK);
    host.pump().expect("backspace");
    assert_eq!(glyphs(&host, editor), length - 1, "backspace deletes");

    post_key(&host, VK_DELETE);
    host.pump().expect("delete at the end");
    assert_eq!(
        glyphs(&host, editor),
        length - 1,
        "delete at the end changes nothing"
    );

    post_key(&host, VK_HOME);
    host.pump().expect("move to the start");
    let home = host
        .scene(MAIN)
        .expect("scene")
        .caret(editor)
        .expect("caret")
        .x;
    post_key(&host, VK_RIGHT);
    host.pump().expect("step right");
    let stepped = host
        .scene(MAIN)
        .expect("scene")
        .caret(editor)
        .expect("caret")
        .x;
    assert!(stepped > home, "right arrow moves the caret");
    assert_eq!(
        glyphs(&host, editor),
        length - 1,
        "navigation keeps the text"
    );

    post_key(&host, VK_DELETE);
    host.pump().expect("delete at the caret");
    assert_eq!(glyphs(&host, editor), length - 2, "delete removes a glyph");

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn tab_moves_focus_to_the_next_control() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (editor, _, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && !element.text().is_empty()
    });
    post_click(&host, point_in_text(&host, editor, 0.2), scale);
    host.pump().expect("focus the editor");
    assert_eq!(focused_id(&host), Some(editor));

    post_key(&host, VK_TAB);
    host.pump().expect("tab forward");
    let second = focused_id(&host).expect("a focused control");
    assert_ne!(second, editor, "Tab moves focus");

    post_key(&host, VK_TAB);
    host.pump().expect("tab forward again");
    assert_ne!(
        focused_id(&host),
        Some(second),
        "the next Tab moves focus again"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn reverse_reorders_the_native_rows() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let original = checkbox_ids(&host);
    assert_eq!(original.len(), 2);

    let (reverse, scale) = button_at(&host, 4);
    post_click(&host, reverse, scale);
    host.pump().expect("reverse the list");
    let mut expected = original;
    expected.reverse();
    assert_eq!(
        checkbox_ids(&host),
        expected,
        "Reverse reorders the native rows"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn reorder_keeps_the_editor_caret_on_the_same_column() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (editor, _, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::TextInput) && !element.text().is_empty()
    });
    post_click(&host, point_in_text(&host, editor, 0.2), scale);
    host.pump().expect("focus the editor");
    let caret = host
        .scene(MAIN)
        .expect("scene")
        .caret(editor)
        .expect("caret")
        .x;
    let caret_value = host
        .presentation(MAIN)
        .expect("snapshot")
        .node(editor)
        .expect("editor")
        .edit()
        .expect("edit")
        .caret();

    let (reverse, scale) = button_at(&host, 4);
    post_click(&host, reverse, scale);
    host.pump().expect("reverse the list");

    assert_ne!(
        focused_id(&host),
        Some(editor),
        "Press moves focus from the editor to the pressed button"
    );
    let snapshot = host.presentation(MAIN).expect("snapshot");
    assert_eq!(
        snapshot
            .node(editor)
            .expect("the editor keeps its Node ID")
            .edit()
            .expect("edit")
            .caret(),
        caret_value,
        "the editor keeps its caret value across the reorder"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .node(editor)
            .expect("editor in the scene")
            .caret_at_value(caret_value)
            .expect("caret geometry")
            .x,
        caret,
        "the caret stays in the same logical column"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn a_delivered_task_wakes_the_host_and_repaints() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let before = host.read_frame(MAIN).expect("baseline frame");
    assert_eq!(checkbox_ids(&host).len(), 2);

    let (load, scale) = button_at(&host, 6);
    post_click(&host, load, scale);
    // 不轮询任务状态：只有 worker 投递的唤醒消息会触发交付与重绘。
    pump_until(&mut host, |host| checkbox_ids(host).len() == 4);

    let after = host.read_frame(MAIN).expect("frame after delivery");
    assert_ne!(
        before.pixels(),
        after.pixels(),
        "the delivered rows repaint the native window"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn closing_while_a_task_runs_discards_the_late_wake_and_reopens_fresh() {
    let mut host = open_task_host();
    host.render().expect("render the initial frame");
    let (_, start, scale) = center_label(&host, MAIN, "Start task");
    post_click(&host, start, scale);
    host.pump().expect("start the window-owned task");
    post_close(&host);
    host.run().expect("process the close");
    // 关闭意味着 activation 结束与 HWND 销毁；迟到结果只能被丢弃。
    assert!(
        host.hwnd(MAIN).is_none(),
        "closing destroys the native window"
    );
    host.pump()
        .expect("process any late wake without repainting");
    assert!(
        host.scene(MAIN).is_none(),
        "a closed window has no scene to repaint"
    );
    drop(host);

    let mut reopened = open_task_host();
    reopened.render().expect("render the reopened window");
    assert!(
        reopened
            .presentation(MAIN)
            .expect("a window snapshot")
            .find_label("Start task")
            .is_some(),
        "reopening mounts a fresh activation"
    );
}

#[test]
fn delete_removes_a_native_row() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    assert_eq!(checkbox_ids(&host).len(), 2);

    let (_, delete, scale) = center_label(&host, MAIN, "Delete Write tests");
    post_click(&host, delete, scale);
    host.pump().expect("delete the first row");
    assert_eq!(
        checkbox_ids(&host).len(),
        1,
        "Delete removes the row from the native list"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn the_details_action_opens_the_shared_second_window() {
    let mut host = open_host();
    host.render().expect("render the primary window");
    let (_, point, scale) = center_label(&host, MAIN, "Open details");
    post_click(&host, point, scale);
    assert!(!host.pump().expect("open the details window"));
    assert_ne!(
        host.hwnd(zenui_demo::DETAILS_WINDOW)
            .expect("a details HWND"),
        host.hwnd(MAIN).expect("the primary HWND")
    );

    let details = host
        .presentation(zenui_demo::DETAILS_WINDOW)
        .expect("the details snapshot");
    assert!(
        details
            .elements()
            .any(|element| element.text() == "1 remaining"),
        "details follows the shared remaining count"
    );
    assert!(
        details
            .elements()
            .any(|element| element.text() == "Read docs"),
        "details shows the shared rows"
    );

    // 详情窗口有自己的焦点和 caret；输入不会落到主窗口的草稿。
    let (_, note_point, note_scale) =
        center_label(&host, zenui_demo::DETAILS_WINDOW, "Details note");
    post_click_in(&host, zenui_demo::DETAILS_WINDOW, note_point, note_scale);
    post_char_in(&host, zenui_demo::DETAILS_WINDOW, 'N');
    assert!(!host.pump().expect("edit the details note"));
    assert_eq!(
        host.presentation(zenui_demo::DETAILS_WINDOW)
            .expect("the details snapshot")
            .find_label("Details note")
            .expect("the note input")
            .text_value(),
        Some("N")
    );
    assert_eq!(
        host.presentation(MAIN)
            .expect("the primary snapshot")
            .find_label("What needs to be done?")
            .expect("the main draft")
            .text_value(),
        Some(""),
        "typing in details leaves the main draft alone"
    );

    // 关闭详情只销毁该窗口；主窗口与消息循环继续。
    let (_, close_point, close_scale) =
        center_label(&host, zenui_demo::DETAILS_WINDOW, "Close details");
    post_click_in(&host, zenui_demo::DETAILS_WINDOW, close_point, close_scale);
    assert!(!host.pump().expect("close the details window"));
    assert!(host.hwnd(zenui_demo::DETAILS_WINDOW).is_none());
    assert!(host.scene(zenui_demo::DETAILS_WINDOW).is_none());
    assert!(host.hwnd(MAIN).is_some());

    post_close(&host);
    host.run().expect("the last window closes the loop");
}

#[test]
fn closing_with_a_draft_prompts_and_deny_restores_the_parent() {
    let mut host = open_host();
    host.render().expect("render the primary window");
    let draft = type_main_draft(&mut host, "draft");
    let caret = host
        .scene(MAIN)
        .expect("scene")
        .caret(draft)
        .expect("caret");
    let main_hwnd = host.hwnd(MAIN).expect("the main HWND");

    post_close(&host);
    assert!(!host.pump().expect("show the close prompt"));
    let prompt = host
        .hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW)
        .expect("the confirmation HWND");
    assert_ne!(prompt, main_hwnd);
    assert!(
        !unsafe { IsWindowEnabled(main_hwnd) }.as_bool(),
        "the pending parent HWND is disabled"
    );

    // 待决期间的再次关闭只聚焦既有确认窗，不创建第二个 HWND。
    post_close(&host);
    assert!(!host.pump().expect("focus the pending prompt"));
    assert_eq!(
        host.hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW),
        Some(prompt)
    );
    assert!(!unsafe { IsWindowEnabled(main_hwnd) }.as_bool());

    // 禁用期间即使消息直接投递到父 HWND，草稿也不接受输入。
    post_char_in(&host, MAIN, 'x');
    assert!(!host.pump().expect("ignore the suspended parent input"));
    assert_eq!(
        value_in(&host, MAIN, "What needs to be done?").as_deref(),
        Some("draft")
    );

    // Continue editing 通过按钮回复 Deny，并恢复父窗编辑状态。
    let (_, continue_editing, scale) = center_label(
        &host,
        zenui_demo::CLOSE_CONFIRMATION_WINDOW,
        "Continue editing",
    );
    post_click_in(
        &host,
        zenui_demo::CLOSE_CONFIRMATION_WINDOW,
        continue_editing,
        scale,
    );
    assert!(!host.pump().expect("deny via Continue editing"));
    assert!(host.hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW).is_none());
    assert!(
        unsafe { IsWindowEnabled(main_hwnd) }.as_bool(),
        "Deny re-enables the parent HWND"
    );
    assert_eq!(
        focused_in(&host, MAIN),
        Some(draft),
        "the draft keeps focus"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .caret(draft)
            .expect("caret"),
        caret,
        "the caret is restored"
    );
    assert_eq!(
        value_in(&host, MAIN, "What needs to be done?").as_deref(),
        Some("draft")
    );

    // X 关闭提示窗同样等于 Deny。
    post_close(&host);
    assert!(!host.pump().expect("reopen the close prompt"));
    post_close_in(&host, zenui_demo::CLOSE_CONFIRMATION_WINDOW);
    assert!(!host.pump().expect("X denies the close"));
    assert!(host.hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW).is_none());
    assert!(unsafe { IsWindowEnabled(main_hwnd) }.as_bool());
    assert_eq!(
        value_in(&host, MAIN, "What needs to be done?").as_deref(),
        Some("draft")
    );

    // Escape 在提示窗上同样等于 Deny。
    post_close(&host);
    assert!(!host.pump().expect("reopen the close prompt"));
    post_key_in(&host, zenui_demo::CLOSE_CONFIRMATION_WINDOW, VK_ESCAPE);
    assert!(!host.pump().expect("escape denies the close"));
    assert!(host.hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW).is_none());
    assert!(unsafe { IsWindowEnabled(main_hwnd) }.as_bool());
    assert_eq!(
        value_in(&host, MAIN, "What needs to be done?").as_deref(),
        Some("draft")
    );
}

#[test]
fn discarding_the_draft_closes_the_group_and_ends_the_loop() {
    let mut host = open_host();
    host.render().expect("render the primary window");
    let _ = type_main_draft(&mut host, "discard me");

    post_close(&host);
    assert!(!host.pump().expect("show the close prompt"));
    let (_, discard, scale) = center_label(
        &host,
        zenui_demo::CLOSE_CONFIRMATION_WINDOW,
        "Discard draft",
    );
    post_click_in(&host, zenui_demo::CLOSE_CONFIRMATION_WINDOW, discard, scale);
    assert!(host.pump().expect("the last window closes the loop"));
    assert!(host.hwnd(MAIN).is_none());
    assert!(host.hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW).is_none());
    host.run().expect("the message loop exits");
}

#[test]
fn an_empty_draft_closes_without_a_prompt() {
    let mut host = open_host();
    host.render().expect("render the primary window");

    post_close(&host);
    assert!(host.pump().expect("the empty draft closes synchronously"));
    assert!(host.hwnd(MAIN).is_none());
    assert!(host.hwnd(zenui_demo::CLOSE_CONFIRMATION_WINDOW).is_none());
    host.run().expect("the message loop exits");
}

#[test]
fn hover_press_and_release_activate_a_filter_button_once() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (point, scale) = button_at(&host, 2);
    let id = host
        .scene(MAIN)
        .expect("scene")
        .hit_test(point)
        .expect("the Active button");
    let baseline = host.read_frame(MAIN).expect("baseline frame");

    post_move(&host, point, scale);
    host.pump().expect("process the move");
    let scene = host.scene(MAIN).expect("scene after the move");
    let element = scene.node(id).expect("Active button");
    assert!(element.hovered(), "moving over the button shows hover");
    assert!(
        matches!(element.visual(), Visual::Button { pressed: false }),
        "hover does not change aria-pressed"
    );
    assert_ne!(
        baseline.pixels(),
        host.read_frame(MAIN).expect("hovered frame").pixels(),
        "hover changes the pixels"
    );

    post_down(&host, point, scale);
    host.pump().expect("process the press");
    let scene = host.scene(MAIN).expect("scene after the press");
    let element = scene.node(id).expect("Active button");
    assert!(
        element.pointer_pressed(),
        "holding the pointer shows pressed"
    );
    assert!(
        matches!(element.visual(), Visual::Button { pressed: false }),
        "a transient press stays distinct from aria-pressed"
    );

    post_up(&host, point, scale);
    host.pump().expect("process the release");
    let scene = host.scene(MAIN).expect("scene after the release");
    let element = scene.node(id).expect("Active button");
    assert!(!element.pointer_pressed(), "release clears pressed");
    assert!(
        matches!(element.visual(), Visual::Button { pressed: true }),
        "release over the same node activates once"
    );
    assert!(element.hovered(), "the pointer is still over the button");

    post_leave(&host);
    host.pump().expect("process the leave");
    let scene = host.scene(MAIN).expect("scene after the leave");
    assert!(
        !scene.node(id).expect("Active button").hovered(),
        "leaving the client area clears hover"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn focus_loss_clears_the_pressed_visual() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (point, scale) = button_at(&host, 2);
    let id = host
        .scene(MAIN)
        .expect("scene")
        .hit_test(point)
        .expect("the Active button");

    post_down(&host, point, scale);
    host.pump().expect("process the press");
    assert!(
        host.scene(MAIN)
            .expect("scene after the press")
            .node(id)
            .expect("Active button")
            .pointer_pressed(),
        "the button is the press target"
    );
    let pressed = host.read_frame(MAIN).expect("pressed frame");

    post_focus_lost(&host);
    host.pump().expect("process focus loss");
    assert!(
        !host
            .scene(MAIN)
            .expect("scene after focus loss")
            .node(id)
            .expect("Active button")
            .pointer_pressed(),
        "focus loss clears the press target"
    );
    assert_ne!(
        pressed.pixels(),
        host.read_frame(MAIN)
            .expect("frame after focus loss")
            .pixels(),
        "focus loss repaints without the pressed state"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn dragging_off_cancels_activation() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (id, point, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::Checkbox { .. })
    });
    assert!(matches!(
        host.scene(MAIN)
            .expect("scene")
            .node(id)
            .expect("checkbox")
            .visual(),
        Visual::Checkbox { checked: true }
    ));

    post_down(&host, point, scale);
    host.pump().expect("process the press");
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .node(id)
            .expect("checkbox")
            .pointer_pressed(),
        "the checkbox is the press target"
    );

    let off = Point::new(2.0, 2.0);
    post_move(&host, off, scale);
    host.pump().expect("process the move off");
    post_up(&host, off, scale);
    host.pump().expect("process the release off the target");
    assert!(
        matches!(
            host.scene(MAIN)
                .expect("scene")
                .node(id)
                .expect("checkbox")
                .visual(),
            Visual::Checkbox { checked: true }
        ),
        "dragging off and releasing does not activate"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn hover_does_not_change_focus_or_caret() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let scene = host.scene(MAIN).expect("scene");
    let input = scene
        .elements()
        .iter()
        .find(|element| matches!(element.visual(), Visual::TextInput))
        .expect("a text input");
    let id = input.id();
    let point = point_in_text(&host, id, 0.4);
    let scale = scene.viewport().scale();
    post_click(&host, point, scale);
    host.pump().expect("focus the input");
    let focused = focused_id(&host).expect("a focused input");
    let caret = host
        .scene(MAIN)
        .expect("scene")
        .caret(focused)
        .expect("caret");

    let (button, scale) = button_at(&host, 1);
    post_move(&host, button, scale);
    host.pump().expect("hover a button");
    let scene = host.scene(MAIN).expect("scene after hover");
    assert_eq!(focused_id(&host), Some(focused), "hover keeps focus");
    assert_eq!(
        scene.caret(focused).expect("caret after hover"),
        caret,
        "hover keeps caret geometry"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn a_relayout_keeps_hover_consistent_with_the_hit_test() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let (point, scale) = button_at(&host, 7);
    post_move(&host, point, scale);
    host.pump().expect("hover the button");
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .any(SceneElement::hovered)
    );

    host.resize(MAIN, 320, 100).expect("resize the window");
    let scene = host.scene(MAIN).expect("scene after resize");
    let under = scene
        .hit_test(point)
        .filter(|node| scene.node(*node).is_some_and(|element| !element.disabled()));
    let hovered = scene
        .elements()
        .iter()
        .find(|element| element.hovered())
        .map(SceneElement::id);
    assert_eq!(
        hovered, under,
        "after a relayout the hover agrees with the new hit test"
    );
    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn focus_visible_follows_keyboard_not_pointer_modality() {
    let mut host = open_host();
    host.render().expect("render the initial frame");
    let scene = host.scene(MAIN).expect("scene");
    let input = scene
        .elements()
        .iter()
        .find(|element| matches!(element.visual(), Visual::TextInput))
        .expect("a text input");
    let id = input.id();
    let point = point_in_text(&host, id, 0.5);
    let scale = scene.viewport().scale();
    let light = Theme::light();
    let input_border = Some(Color::Literal(
        light.color(ColorToken::Input).expect("input"),
    ));
    let primary_border = Some(Color::Literal(
        light.color(ColorToken::Primary).expect("primary"),
    ));
    post_click(&host, point, scale);
    host.pump().expect("focus the input with the pointer");
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .node(id)
            .expect("input")
            .resolved_style()
            .border_color(),
        input_border,
        "pointer focus keeps the base input border instead of focus-visible"
    );

    post_key(&host, VK_RIGHT);
    host.pump().expect("use the keyboard");
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .node(id)
            .expect("input")
            .resolved_style()
            .border_color(),
        primary_border,
        "keyboard focus selects focus-visible"
    );

    post_down(&host, point, scale);
    host.pump().expect("press with the pointer");
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .node(id)
            .expect("input")
            .resolved_style()
            .border_color(),
        input_border,
        "pointer input clears focus-visible"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn high_contrast_preferences_paint_with_the_system_window_color() {
    use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, GetSysColor};

    // 安全：GetSysColor 只读取当前主题的缓存颜色。
    let window = unsafe { GetSysColor(COLOR_WINDOW) };
    let expected = [
        (window & 0xFF) as u8,
        ((window >> 8) & 0xFF) as u8,
        ((window >> 16) & 0xFF) as u8,
        255,
    ];
    let mut host = open_host_with(
        HostConfig::hidden()
            .with_appearance(Appearance::Dark)
            .with_system_preferences(SystemPreferences::new(true, 100)),
    );
    host.render().expect("render the high contrast frame");
    let frame = host.read_frame(MAIN).expect("read the high contrast frame");
    assert_eq!(
        frame.pixel(4, 4),
        Some(expected),
        "high contrast overrides the dark appearance with COLOR_WINDOW"
    );
    let scene = host.scene(MAIN).expect("scene");
    assert_eq!(
        scene.palette().background,
        expected,
        "the scene derives its palette from the high-contrast theme"
    );
    assert_eq!(
        host.presentation(MAIN).expect("snapshot").appearance(),
        Appearance::Dark,
        "the high-contrast override does not rewrite the application appearance"
    );
}

#[test]
fn a_configured_dark_appearance_paints_and_the_toggle_preserves_edit_state() {
    let mut host = open_host_with(HostConfig::hidden().with_appearance(Appearance::Dark));
    host.render().expect("render the dark frame");
    let dark = host.read_frame(MAIN).expect("dark frame");
    assert!(
        dark.pixel(4, 4).expect("dark pixel")[..3]
            .iter()
            .all(|channel| *channel < 60),
        "the configured dark appearance paints a dark surface: {:?}",
        dark.pixel(4, 4).expect("dark pixel")
    );

    let scene = host.scene(MAIN).expect("scene");
    let input = scene
        .elements()
        .iter()
        .find(|element| matches!(element.visual(), Visual::TextInput))
        .expect("a text input");
    let id = input.id();
    let point = point_in_text(&host, id, 0.6);
    let scale = scene.viewport().scale();
    post_click(&host, point, scale);
    host.pump().expect("focus the input");
    let focused = focused_id(&host).expect("focused input");
    let before_snapshot = host.presentation(MAIN).expect("snapshot");
    let before = before_snapshot.node(focused).expect("editor");
    let caret = before.edit().expect("edit").caret();
    let text = before.text_value().map(str::to_owned);

    let (toggle, scale) = button_at(&host, 8);
    post_click(&host, toggle, scale);
    host.pump().expect("toggle the theme");
    let light = host.read_frame(MAIN).expect("light frame");
    assert!(
        light.pixel(4, 4).expect("light pixel")[..3]
            .iter()
            .all(|channel| *channel > 200),
        "the toggle switches the palette back to light: {:?}",
        light.pixel(4, 4).expect("light pixel")
    );

    let snapshot = host.presentation(MAIN).expect("snapshot");
    let focused_after = snapshot.focus().and_then(|node| snapshot.node(node));
    assert_eq!(
        focused_after.and_then(|element| element.label()),
        Some("Toggle theme"),
        "Press moves focus to the theme button"
    );
    let editor = snapshot
        .node(focused)
        .expect("the editor survives the switch");
    assert_eq!(
        editor.edit().expect("edit").caret(),
        caret,
        "the editor keeps its caret across the appearance switch"
    );
    assert_eq!(
        editor.text_value().map(str::to_owned),
        text,
        "the editor keeps its value across the appearance switch"
    );

    post_close(&host);
    host.run().expect("process the close");
}

fn open_shared_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    let shared = runtime
        .setup(|| zenui::signal(String::from("start")))
        .expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                zenui::WindowSpec::new("main")
                    .primary()
                    .titled("Main shared")
                    .sized(640, 480),
                move |window| {
                    let draft = zenui::signal(String::from("main-draft"));
                    view! {
                        <view>
                            <text-input
                                class="focus-visible:border-accent"
                                aria:label="main-input"
                                value={draft}
                                on:input={move |value: String| draft.set(value)}
                            />
                            <text aria:label="main-shared">{shared}</text>
                            <button
                                aria:label="main-bump"
                                on:click={move || shared.set(format!("{}!", shared.get()))}
                            >"Bump"</button>
                            <button
                                aria:label="main-theme"
                                on:click={move || {
                                    let next = if window.appearance().is_ok_and(|value| value == Appearance::Dark) {
                                        Appearance::Light
                                    } else {
                                        Appearance::Dark
                                    };
                                    let _ = window.set_appearance(next);
                                }}
                            >"Theme"</button>
                        </view>
                    }
                },
            )?;
            catalog.window(
                zenui::WindowSpec::new("second")
                    .titled("Second shared")
                    .sized(480, 360),
                move |_window| {
                    let draft = zenui::signal(String::from("second-draft"));
                    view! {
                        <view>
                            <text-input
                                class="focus-visible:border-accent"
                                aria:label="second-input"
                                value={draft}
                                on:input={move |value: String| draft.set(value)}
                            />
                            <text aria:label="second-shared">{shared}</text>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare two windows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.show("second").expect("show the secondary window");
    host.render().expect("render both windows");
    host
}

fn post_pointer_in(host: &Host, key: &str, message: u32, point: Point, scale: f32) {
    let hwnd = host.hwnd(key).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), message, WPARAM(0), pointer_lparam(point, scale))
            .expect("post the pointer message");
    }
}

fn post_click_in(host: &Host, key: &str, point: Point, scale: f32) {
    post_pointer_in(host, key, WM_LBUTTONDOWN, point, scale);
    post_pointer_in(host, key, WM_LBUTTONUP, point, scale);
}

fn post_char_in(host: &Host, key: &str, character: char) {
    let hwnd = host.hwnd(key).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_CHAR, WPARAM(character as usize), LPARAM(0))
            .expect("post the character");
    }
}

fn post_key_in(host: &Host, key: &str, key_code: VIRTUAL_KEY) {
    let hwnd = host.hwnd(key).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(
            Some(hwnd),
            WM_KEYDOWN,
            WPARAM(key_code.0 as usize),
            LPARAM(0),
        )
        .expect("post the key");
    }
}

fn center_in(
    host: &Host,
    key: &str,
    predicate: impl Fn(&SceneElement) -> bool,
) -> (NodeId, Point, f32) {
    let scene = host.scene(key).expect("a rendered scene");
    let element = scene
        .elements()
        .iter()
        .find(|element| predicate(element))
        .expect("a matching scene element");
    let rect = element.rect();
    (
        element.id(),
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        scene.viewport().scale(),
    )
}

/// 按 `aria:label` 定位窗口内元素并取盒中心；标签变化不会移动其他按钮的序号。
fn center_label(host: &Host, key: &str, label: &str) -> (NodeId, Point, f32) {
    let id = host
        .presentation(key)
        .expect("a window snapshot")
        .find_label(label)
        .expect("a labelled element")
        .id();
    center_in(host, key, |element| element.id() == id)
}

fn input_glyphs(host: &Host, key: &str) -> usize {
    let scene = host.scene(key).expect("a rendered scene");
    scene
        .elements()
        .iter()
        .find(|element| matches!(element.visual(), Visual::TextInput))
        .map(|element| element.text().iter().map(|run| run.glyphs().len()).sum())
        .expect("a text input")
}

fn shared_glyphs(host: &Host, key: &str) -> usize {
    let scene = host.scene(key).expect("a rendered scene");
    scene
        .elements()
        .iter()
        .filter(|element| matches!(element.visual(), Visual::Text))
        .map(|element| element.text().iter().map(|run| run.glyphs().len()).sum())
        .max()
        .expect("a text element")
}

fn focused_in(host: &Host, key: &str) -> Option<NodeId> {
    host.scene(key)
        .expect("a rendered scene")
        .elements()
        .iter()
        .find(|element| element.focused())
        .map(SceneElement::id)
}

fn value_in(host: &Host, key: &str, label: &str) -> Option<String> {
    host.presentation(key)
        .expect("a window snapshot")
        .find_label(label)
        .expect("a labelled element")
        .text_value()
        .map(str::to_owned)
}

fn type_main_draft(host: &mut Host, text: &str) -> NodeId {
    let (draft, point, scale) = center_label(host, MAIN, "What needs to be done?");
    post_click_in(host, MAIN, point, scale);
    assert!(!host.pump().expect("focus the draft"));
    for character in text.chars() {
        post_char_in(host, MAIN, character);
    }
    assert!(!host.pump().expect("type the draft"));
    draft
}

fn window_title(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
    // 安全：只读取本窗口的标题；缓冲长度来自系统。
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buffer = vec![0_u16; length.max(0) as usize + 1];
    // 安全：buffer 是本地的，长度足够容纳标题与终止符。
    let written = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..written.max(0) as usize])
}

#[test]
fn two_windows_have_catalog_titles_sizes_and_independent_frames() {
    let mut host = open_shared_host();
    let main = host.hwnd("main").expect("the primary HWND");
    let second = host.hwnd("second").expect("the secondary HWND");
    assert_ne!(main, second, "each live window owns one HWND");
    assert_eq!(window_title(main), "Main shared");
    assert_eq!(window_title(second), "Second shared");

    let main_scene = host.scene("main").expect("the primary scene");
    let second_scene = host.scene("second").expect("the secondary scene");
    assert!(
        (main_scene.viewport().width() - 640.0).abs() < 2.0,
        "the primary uses its catalog logical width"
    );
    assert!(
        (second_scene.viewport().width() - 480.0).abs() < 2.0,
        "the secondary uses its catalog logical width"
    );

    let main_frame = host.read_frame("main").expect("the primary frame");
    let second_frame = host.read_frame("second").expect("the secondary frame");
    assert!(
        main_frame.width() > second_frame.width(),
        "each HWND renders its own catalog size"
    );
    assert_ne!(
        main_frame.pixels().len(),
        second_frame.pixels().len(),
        "each HWND renders its own surface size"
    );
}

#[test]
fn a_shared_model_change_repaints_both_windows() {
    let mut host = open_shared_host();
    let before_main = host.read_frame("main").expect("primary frame");
    let before_second = host.read_frame("second").expect("secondary frame");
    let before_main_text = shared_glyphs(&host, "main");
    let before_second_text = shared_glyphs(&host, "second");

    let (_, point, scale) = center_in(&host, "main", |element| {
        matches!(element.visual(), Visual::Button { .. })
    });
    post_click_in(&host, "main", point, scale);
    assert!(!host.pump().expect("deliver the click"));

    assert_eq!(
        shared_glyphs(&host, "main"),
        before_main_text + 1,
        "the primary shows the shared value"
    );
    assert_eq!(
        shared_glyphs(&host, "second"),
        before_second_text + 1,
        "the secondary follows the same model change"
    );
    let after_main = host.read_frame("main").expect("primary frame after");
    let after_second = host.read_frame("second").expect("secondary frame after");
    assert_ne!(
        before_main.pixels(),
        after_main.pixels(),
        "the primary repaints its own surface"
    );
    assert_ne!(
        before_second.pixels(),
        after_second.pixels(),
        "the secondary repaints its own surface"
    );

    host.request_close("second").expect("close the secondary");
    host.request_close("main").expect("close the primary");
    host.run().expect("the loop exits after the last window");
}

#[test]
fn focus_and_drafts_stay_per_window_and_hide_stops_input() {
    let mut host = open_shared_host();
    let (main_input, main_point, main_scale) = center_in(&host, "main", |element| {
        matches!(element.visual(), Visual::TextInput)
    });
    let (second_input, second_point, second_scale) = center_in(&host, "second", |element| {
        matches!(element.visual(), Visual::TextInput)
    });
    assert_ne!(main_input, second_input, "each window mounts its own tree");
    let before_main_edit = host.read_frame("second").expect("secondary frame");

    post_click_in(&host, "main", main_point, main_scale);
    assert!(!host.pump().expect("focus the primary input"));
    post_char_in(&host, "main", 'M');
    assert!(!host.pump().expect("edit the primary draft"));
    let after_main_edit = host.read_frame("second").expect("secondary frame after");
    assert_eq!(
        before_main_edit.pixels(),
        after_main_edit.pixels(),
        "editing the primary does not change the secondary's own frame"
    );

    post_click_in(&host, "second", second_point, second_scale);
    assert!(!host.pump().expect("focus the secondary input"));
    post_char_in(&host, "second", 'S');
    post_char_in(&host, "second", 'S');
    assert!(!host.pump().expect("edit the secondary draft"));

    assert_eq!(focused_in(&host, "main"), Some(main_input));
    assert_eq!(focused_in(&host, "second"), Some(second_input));
    assert_eq!(
        input_glyphs(&host, "main"),
        "main-draft".len() + 1,
        "the primary draft keeps its own edit"
    );
    assert_eq!(
        input_glyphs(&host, "second"),
        "second-draft".len() + 2,
        "the secondary draft keeps its own edit"
    );
    assert!(
        host.scene("main")
            .expect("primary scene")
            .caret(main_input)
            .is_some(),
        "the primary caret stays in its own scene"
    );

    // Tab 和空白点击必须使用接收消息的 HWND，而不是运行时当前的焦点窗口。
    post_key_in(&host, "main", VK_TAB);
    assert!(!host.pump().expect("tab inside the primary"));
    assert_ne!(
        focused_in(&host, "main"),
        Some(main_input),
        "Tab moves the primary's own focus order"
    );
    assert_eq!(
        focused_in(&host, "second"),
        Some(second_input),
        "Tab in the primary leaves the secondary's focus untouched"
    );

    let (_, text_point, text_scale) = center_in(&host, "main", |element| {
        matches!(element.visual(), Visual::Text)
    });
    post_click_in(&host, "main", text_point, text_scale);
    assert!(
        !host
            .pump()
            .expect("click non-focusable text in the primary")
    );
    assert_eq!(
        focused_in(&host, "main"),
        None,
        "a blank click clears the primary's focus"
    );
    assert_eq!(
        focused_in(&host, "second"),
        Some(second_input),
        "a blank click in the primary leaves the secondary's focus untouched"
    );

    host.hide("second").expect("hide the secondary");
    assert!(!host.pump().expect("process the hidden state"));
    post_char_in(&host, "second", 'X');
    assert!(!host.pump().expect("hidden input is ignored"));
    assert_eq!(
        input_glyphs(&host, "second"),
        "second-draft".len() + 2,
        "a hidden window rejects input"
    );
    assert_eq!(
        input_glyphs(&host, "main"),
        "main-draft".len() + 1,
        "hiding the secondary leaves the primary untouched"
    );

    host.show("second").expect("show the secondary again");
    assert!(!host.pump().expect("process the restore"));
    assert_eq!(
        input_glyphs(&host, "second"),
        "second-draft".len() + 2,
        "show restores the preserved draft"
    );
    post_char_in(&host, "second", 'Y');
    assert!(!host.pump().expect("edit after restore"));
    assert_eq!(
        input_glyphs(&host, "second"),
        "second-draft".len() + 3,
        "input resumes after show"
    );

    host.request_close("second").expect("close the secondary");
    host.request_close("main").expect("close the primary");
    host.run().expect("the loop exits after the last window");
}

#[test]
fn closing_the_secondary_keeps_the_primary_live() {
    let mut host = open_shared_host();
    let main = host.hwnd("main").expect("the primary HWND");
    host.request_close("second").expect("close the secondary");
    assert!(
        !host.pump().expect("process the secondary close"),
        "the primary keeps the loop alive"
    );
    assert!(host.hwnd("second").is_none(), "the secondary HWND is gone");
    assert_eq!(
        host.hwnd("main"),
        Some(main),
        "the primary HWND keeps its identity"
    );
    assert!(host.scene("main").is_some());

    host.request_close("main").expect("close the primary");
    host.run().expect("the loop exits after the last window");
    assert!(host.hwnd("main").is_none());
}

fn nth_button_in(host: &Host, key: &str, index: usize) -> (NodeId, Point, f32) {
    let scene = host.scene(key).expect("a rendered scene");
    let button = scene
        .elements()
        .iter()
        .filter(|element| matches!(element.visual(), Visual::Button { .. }))
        .nth(index)
        .expect("a button");
    let rect = button.rect();
    (
        button.id(),
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        scene.viewport().scale(),
    )
}

#[test]
fn appearance_changes_repaint_every_open_window() {
    let mut host = open_shared_host();
    let before_main = host.read_frame("main").expect("primary frame");
    let before_second = host.read_frame("second").expect("secondary frame");

    // 第二个按钮是 Theme；外观属于应用状态，不绑定某一个 HWND。
    let (_, point, scale) = nth_button_in(&host, "main", 1);
    post_click_in(&host, "main", point, scale);
    assert!(!host.pump().expect("toggle the appearance"));

    let after_main = host.read_frame("main").expect("primary dark frame");
    let after_second = host.read_frame("second").expect("secondary dark frame");
    for (name, pixel) in [
        ("primary", after_main.pixel(4, 4)),
        ("secondary", after_second.pixel(4, 4)),
    ] {
        let pixel = pixel.expect("a dark pixel");
        assert!(
            pixel[..3].iter().all(|channel| *channel < 60),
            "the {name} window follows the shared dark appearance: {pixel:?}"
        );
    }
    assert_ne!(before_main.pixels(), after_main.pixels());
    assert_ne!(before_second.pixels(), after_second.pixels());

    host.request_close("second").expect("close the secondary");
    host.request_close("main").expect("close the primary");
    host.run().expect("the loop exits after the last window");
}

#[test]
fn focus_visible_modality_stays_with_each_window() {
    let mut host = open_shared_host();
    let (main_input, main_point, main_scale) = center_in(&host, "main", |element| {
        matches!(element.visual(), Visual::TextInput)
    });
    let (second_input, second_point, second_scale) = center_in(&host, "second", |element| {
        matches!(element.visual(), Visual::TextInput)
    });

    let accent_border = Some(Color::Literal(
        Theme::light().color(ColorToken::Accent).expect("accent"),
    ));
    post_click_in(&host, "main", main_point, main_scale);
    assert!(!host.pump().expect("focus the primary input"));
    post_char_in(&host, "main", 'K');
    assert!(!host.pump().expect("use the keyboard in the primary"));
    assert_eq!(
        host.scene("main")
            .expect("primary scene")
            .node(main_input)
            .expect("primary input")
            .resolved_style()
            .border_color(),
        accent_border,
        "keyboard focus selects focus-visible in the primary"
    );

    post_click_in(&host, "second", second_point, second_scale);
    assert!(!host.pump().expect("focus the secondary input"));
    post_char_in(&host, "second", 'K');
    assert!(!host.pump().expect("use the keyboard in the secondary"));
    assert_eq!(
        host.scene("second")
            .expect("secondary scene")
            .node(second_input)
            .expect("secondary input")
            .resolved_style()
            .border_color(),
        accent_border,
        "the secondary has its own keyboard modality"
    );
    assert_eq!(
        host.scene("main")
            .expect("primary scene")
            .node(main_input)
            .expect("primary input")
            .resolved_style()
            .border_color(),
        accent_border,
        "pointer input in another window does not clear the primary modality"
    );

    post_click_in(&host, "main", main_point, main_scale);
    assert!(!host.pump().expect("use the pointer in the primary"));
    assert_eq!(
        host.scene("main")
            .expect("primary scene")
            .node(main_input)
            .expect("primary input")
            .resolved_style()
            .border_color(),
        None,
        "pointer input clears only the primary's focus-visible"
    );
    assert_eq!(
        host.scene("second")
            .expect("secondary scene")
            .node(second_input)
            .expect("secondary input")
            .resolved_style()
            .border_color(),
        accent_border,
        "the secondary keeps its keyboard modality"
    );

    host.request_close("second").expect("close the secondary");
    host.request_close("main").expect("close the primary");
    host.run().expect("the loop exits after the last window");
}

#[test]
fn wheel_and_paging_scroll_the_native_scene() {
    let mut host = open_tall_host(500);
    host.render().expect("initial render");
    let (max, page) = {
        let scene = host.scene(MAIN).expect("a rendered scene");
        assert_eq!(scene.scroll_offset(), 0);
        let max = scene.max_scroll_offset();
        assert!(max > 0, "500 rows overflow the viewport");
        (
            max,
            ((scene.viewport().height() - 24.0).floor() as i32).max(1),
        )
    };

    if system_wheel_lines() != 0 {
        // 负 delta 表示滚轮朝用户方向，内容向下滚动。
        post_wheel(&host, -120);
        host.pump().expect("one wheel notch");
        let after = host.scene(MAIN).expect("scene").scroll_offset();
        assert!(after > 0, "a notch toward the user scrolls down");

        post_wheel(&host, 120);
        host.pump().expect("reverse wheel");
        assert_eq!(
            host.scene(MAIN).expect("scene").scroll_offset(),
            0,
            "the reverse notch returns to the top"
        );
    }

    let top_frame = host.read_frame(MAIN).expect("read the top frame");
    post_key(&host, VK_NEXT);
    host.pump().expect("PageDown");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        page.min(max),
        "PageDown moves by the overlapping page step"
    );
    let scrolled_frame = host.read_frame(MAIN).expect("read the scrolled frame");
    assert_ne!(
        top_frame.pixels(),
        scrolled_frame.pixels(),
        "the painted frame moves with the offset"
    );

    post_key(&host, VK_PRIOR);
    host.pump().expect("PageUp");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);

    post_key(&host, VK_END);
    host.pump().expect("End");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        max,
        "End goes to the maximum"
    );

    if system_wheel_lines() != 0 {
        post_wheel(&host, -120);
        host.pump().expect("further down at the bottom");
        assert_eq!(
            host.scene(MAIN).expect("scene").scroll_offset(),
            max,
            "the over-scroll is discarded at the bottom"
        );
        post_wheel(&host, 120);
        host.pump().expect("reverse at the bottom");
        assert!(
            host.scene(MAIN).expect("scene").scroll_offset() < max,
            "the first reverse wheel step moves immediately"
        );
    }

    post_key(&host, VK_HOME);
    host.pump().expect("Home");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);

    if system_wheel_lines() != 0 {
        post_wheel(&host, 120);
        host.pump().expect("further up at the top");
        assert_eq!(
            host.scene(MAIN).expect("scene").scroll_offset(),
            0,
            "the over-scroll is discarded at the top"
        );
        post_wheel(&host, -120);
        host.pump().expect("reverse at the top");
        assert!(
            host.scene(MAIN).expect("scene").scroll_offset() > 0,
            "the first reverse wheel step moves immediately"
        );
    }
}

#[test]
fn scroll_only_input_moves_the_row_window_without_touching_the_model() {
    let mut host = open_tall_host(500);
    host.render().expect("initial render");
    let before = host.presentation(MAIN).expect("a committed snapshot");
    let band = before.row_bands()[0];
    assert_eq!(band.total_rows(), 500, "the whole list is declared");
    assert_eq!(band.first_row(), 0);
    assert!(
        before.elements().count() < 500,
        "only the visible window is mounted"
    );
    let draft = before
        .find_label("What needs to be done?")
        .expect("the draft input")
        .id();
    let first_row = before
        .find_label("Edit Task 0")
        .expect("the first row")
        .id();

    post_key(&host, VK_END);
    host.pump().expect("scroll to the bottom");
    let scene = host.scene(MAIN).expect("scene");
    assert!(scene.scroll_offset() > 0);

    let after = host.presentation(MAIN).expect("the committed snapshot");
    let band = after.row_bands()[0];
    assert_eq!(band.total_rows(), 500, "the declared extent stays whole");
    assert!(
        band.first_row() > 0,
        "the mounted window followed the scroll"
    );
    assert!(
        after.elements().count() < 500,
        "the mounted window stays bounded"
    );
    assert!(
        after.node(draft).is_some(),
        "the chrome outside the list stays mounted"
    );
    assert!(
        after.node(first_row).is_none(),
        "a row outside the window is unmounted"
    );
    assert!(
        scene.node(first_row).is_none(),
        "the scene is scoped to the mounted window"
    );

    post_key(&host, VK_HOME);
    host.pump().expect("scroll to the top");
    let top = host.presentation(MAIN).expect("the committed snapshot");
    assert_eq!(top.row_bands()[0].first_row(), 0);
    let remounted = top
        .find_label("Edit Task 0")
        .expect("the first row is mounted again")
        .id();
    assert_ne!(
        remounted, first_row,
        "a re-entering row mounts with a fresh NodeId"
    );
}

#[test]
fn scrolling_revalidates_hover_against_the_translated_scene() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    let (first, point, scale) = center_label(&host, MAIN, "Edit Task 0");
    post_move(&host, point, scale);
    host.pump().expect("hover the first row");
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .find(|element| element.hovered())
            .map(SceneElement::id),
        Some(first)
    );

    post_key(&host, VK_END);
    host.pump().expect("scroll to the bottom");
    let scene = host.scene(MAIN).expect("scene");
    let expected = scene
        .hit_test(point)
        .filter(|node| scene.node(*node).is_some_and(|element| !element.disabled()));
    let hovered = scene
        .elements()
        .iter()
        .find(|element| element.hovered())
        .map(SceneElement::id);
    assert_eq!(
        hovered, expected,
        "hover follows the hit test at the unchanged pointer"
    );
    assert!(hovered.is_some(), "the translated scene still has a hover");
    assert_ne!(hovered, Some(first), "the old hover node moved away");
}

#[test]
fn hide_show_keeps_the_offset_and_reopen_starts_at_zero() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    post_key(&host, VK_END);
    host.pump().expect("scroll to the bottom");
    let bottom = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(bottom > 0);

    host.hide(MAIN).expect("hide the window");
    let before_hidden_wheel = host.scene(MAIN).expect("scene").scroll_offset();
    post_wheel(&host, 120);
    host.pump().expect("wheel on a hidden window");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        before_hidden_wheel,
        "hidden windows ignore wheel input"
    );

    host.show(MAIN).expect("show the window");
    host.pump().expect("show the window");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        bottom,
        "show keeps the offset"
    );

    host.close(MAIN).expect("close the window");
    host.show(MAIN).expect("reopen the window");
    host.pump().expect("render the reopened window");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        0,
        "a new activation starts at zero"
    );
}

#[test]
fn paging_keys_leave_a_focused_editor_in_place() {
    let mut host = open_tall_host(50);
    host.render().expect("initial render");
    let (_, point, scale) = center_label(&host, MAIN, "What needs to be done?");
    post_click(&host, point, scale);
    host.pump().expect("focus the draft input");
    let input = focused_id(&host).expect("the draft input has focus");
    post_char(&host, 'a');
    post_char(&host, 'b');
    host.pump().expect("type into the draft");
    assert_eq!(glyphs(&host, input), 2, "two characters were inserted");

    post_key(&host, VK_END);
    host.pump().expect("End while editing");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        0,
        "End edits the focused input instead of scrolling"
    );
    let caret_end = host
        .scene(MAIN)
        .expect("scene")
        .caret(input)
        .expect("caret at the end")
        .x;
    assert_eq!(
        focused_id(&host),
        Some(input),
        "End keeps the editor focused"
    );

    post_key(&host, VK_HOME);
    host.pump().expect("Home while editing");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        0,
        "Home edits the focused input instead of scrolling"
    );
    let caret_home = host
        .scene(MAIN)
        .expect("scene")
        .caret(input)
        .expect("caret at the start")
        .x;
    assert!(
        caret_home < caret_end,
        "Home moved the caret to the start of the text"
    );

    post_key(&host, VK_NEXT);
    host.pump().expect("PageDown while editing");
    let page = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(page > 0, "PageDown still scrolls with a focused editor");
    assert_eq!(
        focused_id(&host),
        Some(input),
        "PageDown keeps the same editor focused"
    );

    // 第一遍 Home 已经把 caret 放在文本开头；这里用 End 让 cursor 真正移动，
    // 编辑器消费的按键只有在焦点/caret 变化时才请求显露。
    post_key(&host, VK_END);
    host.pump().expect("End while editing after paging");
    let revealed = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(
        revealed < page,
        "End edits the caret and reveals the focused input instead of paging"
    );
    assert_eq!(
        focused_id(&host),
        Some(input),
        "Home keeps the editor focused"
    );

    post_key(&host, VK_PRIOR);
    host.pump().expect("PageUp while editing");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);
    assert_eq!(
        focused_id(&host),
        Some(input),
        "PageUp keeps the same editor focused"
    );
}

#[test]
fn tab_reveals_an_offscreen_focus_target_and_restores_the_top_window() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    let header = host
        .presentation(MAIN)
        .expect("a committed snapshot")
        .find_label("What needs to be done?")
        .expect("the draft input")
        .id();

    post_key(&host, VK_END);
    host.pump().expect("scroll to the bottom");
    let bottom = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(bottom > 0);

    // 没有焦点时 Tab 聚焦第一个控件；它在视口顶部，当前已滚出视口。
    post_key(&host, VK_TAB);
    host.pump().expect("focus the first control");
    let focused = focused_id(&host).expect("a focused control");
    assert_eq!(
        focused, header,
        "Tab focuses the first control in paint order"
    );
    let scene = host.scene(MAIN).expect("scene");
    let rect = scene.node(focused).expect("focused element").rect();
    assert!(
        rect.y >= 0.0 && rect.bottom() <= scene.viewport().height(),
        "Tab reveals the focused control"
    );
    assert!(
        scene.scroll_offset() < bottom,
        "the reveal moves the offset back"
    );
    let snapshot = host.presentation(MAIN).expect("the committed snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the reveal restores the top row window"
    );
    assert!(
        snapshot.node(header).is_some(),
        "the focused chrome element survives the window change"
    );
}

#[test]
fn an_edit_after_wheel_scrolling_reveals_the_focused_input() {
    let mut host = open_tall_host(50);
    host.render().expect("initial render");
    let (_, point, scale) = center_label(&host, MAIN, "What needs to be done?");
    post_click(&host, point, scale);
    host.pump().expect("focus the draft input");
    let input = focused_id(&host).expect("the draft has focus");
    post_char(&host, 'a');
    host.pump().expect("type into the draft");

    post_wheel(&host, -600);
    host.pump().expect("scroll the draft offscreen");
    let scrolled = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(scrolled > 0);
    assert_eq!(focused_id(&host), Some(input), "the wheel keeps focus");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .node(input)
        .expect("input")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 1, "the wheel keeps the caret");

    post_char(&host, 'b');
    host.pump().expect("type after scrolling");
    let scene = host.scene(MAIN).expect("scene");
    assert!(
        scene.scroll_offset() < scrolled,
        "the edit reveals the focused input"
    );
    let rect = scene.node(input).expect("input").rect();
    assert!(
        rect.y >= 0.0 && rect.bottom() <= scene.viewport().height(),
        "the input is fully visible after the edit"
    );
    assert_eq!(glyphs(&host, input), 2, "the second character was inserted");
    assert_eq!(focused_id(&host), Some(input), "the editor keeps focus");
}

/// 两个嵌套滚动容器；深处的按钮在两层视口之外。
#[component]
fn NestedRevealSmoke() -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="reveal-start" on:click={move || {}}>"Start"</button>
            <view
                aria:label="smoke-outer"
                class="absolute left-0 top-0 overflow-y-auto"
                style:width={once(px(200.0))}
                style:height={once(px(120.0))}
            >
                <view
                    aria:label="smoke-outer-filler"
                    class="absolute left-0 top-0"
                    style:width={once(px(100.0))}
                    style:height={once(px(500.0))}
                />
                <view
                    aria:label="smoke-inner"
                    class="absolute left-0 top-24 overflow-y-auto"
                    style:width={once(px(160.0))}
                    style:height={once(px(48.0))}
                >
                    <view
                        aria:label="smoke-inner-filler"
                        class="absolute left-0 top-0"
                        style:width={once(px(100.0))}
                        style:height={once(px(300.0))}
                    />
                    <button
                        aria:label="smoke-deep"
                        class="absolute left-0 top-24"
                        on:click={move || {}}
                    >"Deep"</button>
                </view>
            </view>
        </view>
    }
}

fn open_nested_reveal_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |_| {
                    view! { <NestedRevealSmoke /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the nested reveal window");
    runtime.show(MAIN).expect("show the nested reveal window");
    Host::open(runtime, HostConfig::hidden()).expect("open the nested reveal host")
}

#[test]
fn tab_reveals_a_deep_focus_target_through_nested_containers() {
    let mut host = open_nested_reveal_host();
    host.render().expect("initial render");
    post_key(&host, VK_TAB);
    host.pump().expect("focus the first control");
    post_key(&host, VK_TAB);
    host.pump().expect("focus the deep button");

    let snapshot = host.presentation(MAIN).expect("snapshot");
    let deep = snapshot.find_label("smoke-deep").expect("deep button").id();
    let inner = snapshot.find_label("smoke-inner").expect("inner box").id();
    let outer = snapshot.find_label("smoke-outer").expect("outer box").id();
    assert_eq!(focused_id(&host), Some(deep), "Tab reaches the deep button");

    let scene = host.scene(MAIN).expect("scene");
    assert!(
        scene
            .scroll_container(Some(inner))
            .expect("inner metrics")
            .offset()
            .y()
            > 0,
        "the nearest container scrolls to the focused button"
    );
    assert!(
        scene
            .scroll_container(Some(outer))
            .expect("outer metrics")
            .offset()
            .y()
            > 0,
        "the outer container finishes the nested reveal"
    );
    assert_eq!(
        scene.scroll_offset(),
        0,
        "the window root behind the containers does not move"
    );
    let rect = scene.node(deep).expect("deep button geometry").rect();
    for container in [inner, outer] {
        let padding = scene
            .scroll_container(Some(container))
            .expect("container metrics")
            .padding_box();
        assert!(
            rect.y >= padding.y && rect.bottom() <= padding.bottom(),
            "the focused button is visible inside its container"
        );
    }
}

#[test]
fn dragging_the_scrollbar_thumb_scrolls_the_shared_offset_and_clamps() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    let scene = host.scene(MAIN).expect("scene");
    let scale = scene.viewport().scale();
    let bar = scene.scrollbar().expect("overflow has a scrollbar");
    let max = scene.max_scroll_offset();
    assert!(max > 0);

    let track = bar.track();
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width / 2.0, thumb.y + 4.0);
    post_down(&host, grab, scale);
    host.pump().expect("grab the thumb");
    let past_bottom = Point::new(grab.x, track.bottom() + 200.0);
    post_move(&host, past_bottom, scale);
    host.pump().expect("drag past the bottom");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        max,
        "the drag clamps at the maximum"
    );
    post_up(&host, past_bottom, scale);
    host.pump().expect("release at the bottom");

    let scene = host.scene(MAIN).expect("scene at max");
    let bar = scene.scrollbar().expect("scrollbar at max");
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width / 2.0, thumb.y + thumb.height / 2.0);
    post_down(&host, grab, scale);
    host.pump().expect("grab the bottom thumb");
    let past_top = Point::new(grab.x, bar.track().y - 200.0);
    post_move(&host, past_top, scale);
    host.pump().expect("drag past the top");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        0,
        "the drag clamps at zero"
    );
    post_up(&host, past_top, scale);
    host.pump().expect("release at the top");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn a_scrollbar_track_click_pages_towards_the_clicked_side() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    let scene = host.scene(MAIN).expect("scene");
    let scale = scene.viewport().scale();
    let page = ((scene.viewport().height() - 24.0).floor() as i32).max(1);
    let bar = scene.scrollbar().expect("scrollbar");
    let below = Point::new(
        bar.track().x + bar.track().width / 2.0,
        bar.thumb().bottom() + 40.0,
    );
    post_click(&host, below, scale);
    host.pump().expect("page down");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), page);

    let scene = host.scene(MAIN).expect("scene after paging");
    let bar = scene.scrollbar().expect("scrollbar");
    let above = Point::new(
        bar.track().x + bar.track().width / 2.0,
        bar.thumb().y - 40.0,
    );
    post_click(&host, above, scale);
    host.pump().expect("page up");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn the_scrollbar_wins_hit_priority_over_the_content_under_it() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    let (_, point, scale) = center_label(&host, MAIN, "What needs to be done?");
    post_click(&host, point, scale);
    host.pump().expect("focus the draft input");
    let focused = focused_id(&host).expect("a focused input");

    let scene = host.scene(MAIN).expect("scene");
    let bar = scene.scrollbar().expect("scrollbar");
    let click = Point::new(bar.track().x + 2.0, bar.thumb().bottom() + 20.0);
    assert!(
        scene.hit_test(click).is_some(),
        "content sits under the overlay"
    );
    post_click(&host, click, scale);
    host.pump().expect("click the track over content");
    assert_eq!(
        focused_id(&host),
        Some(focused),
        "the scrollbar does not blur the focused input"
    );
    assert!(
        host.scene(MAIN).expect("scene").scroll_offset() > 0,
        "the track click pages instead of activating content"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn wheel_drag_and_keys_share_one_clamped_offset_without_stale_transients() {
    let mut host = open_tall_host(100);
    host.render().expect("initial render");
    post_wheel(&host, -120);
    host.pump().expect("one wheel step");
    let scrolled = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(scrolled > 0);

    let (scale, bar) = {
        let scene = host.scene(MAIN).expect("scene");
        (
            scene.viewport().scale(),
            scene.scrollbar().expect("scrollbar"),
        )
    };
    let grab = Point::new(
        bar.thumb().x + bar.thumb().width / 2.0,
        bar.thumb().y + bar.thumb().height / 2.0,
    );
    post_down(&host, grab, scale);
    host.pump().expect("grab the thumb");
    let middle = Point::new(grab.x, bar.track().y + bar.track().height / 2.0);
    post_move(&host, middle, scale);
    host.pump().expect("drag to the middle");
    let dragged = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(
        dragged > scrolled,
        "the drag continues from the wheel offset"
    );
    post_up(&host, middle, scale);
    host.pump().expect("release the drag");

    let scene = host.scene(MAIN).expect("scene");
    let max = scene.max_scroll_offset();
    let page = ((scene.viewport().height() - 24.0).floor() as i32).max(1);
    post_key(&host, VK_END);
    host.pump().expect("End");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), max);
    post_key(&host, VK_PRIOR);
    host.pump().expect("PageUp");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        (max - page).max(0)
    );

    // 拖动结束后指针移动仍能正常 hover 内容，没有残留的按压状态。
    let scene = host.scene(MAIN).expect("scene");
    let button = scene
        .elements()
        .iter()
        .find(|element| {
            matches!(element.visual(), Visual::Button { .. })
                && element.rect().y >= 0.0
                && element.rect().bottom() <= scene.viewport().height()
        })
        .expect("a visible button");
    let id = button.id();
    let rect = button.rect();
    let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    post_move(&host, point, scale);
    host.pump().expect("hover a button after the drag");
    let node = host.scene(MAIN).expect("scene").node(id).expect("button");
    assert!(node.hovered(), "the drag leaves no stale hover block");
    assert!(!node.pointer_pressed(), "the drag leaves no pressed state");

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn accessibility_tree_mirrors_the_committed_scene_and_scroll() {
    let mut host = open_tall_host(40);
    host.render().expect("render");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert_eq!(tree.root().control_type(), ControlType::Window);
    assert_eq!(tree.root().name(), "ZenUI Todo");
    let form = tree.find_name("Add task").expect("the add form");
    assert_eq!(form.control_type(), ControlType::Group);
    let input = tree
        .find_name("What needs to be done?")
        .expect("the draft input");
    assert_eq!(input.control_type(), ControlType::Edit);
    assert!(input.focusable());
    let delete = tree
        .find_name("Delete Task 0")
        .expect("the first delete button");
    assert_eq!(delete.control_type(), ControlType::Button);
    assert_eq!(delete.automation_id(), "");

    let scene = host.scene(MAIN).expect("scene");
    let bounds = tree.root_bounds((0, 0));
    assert!(
        (bounds.width - f64::from(scene.viewport().width()) * f64::from(scene.viewport().scale()))
            .abs()
            < 0.01,
        "the root bounds use the committed viewport and scale"
    );

    let node = form.node_id().expect("a node id");
    let runtime_id = form.runtime_id().expect("a runtime id");

    let input_id = input.node_id().expect("a node id");
    let input_rect = scene.node(input_id).expect("the input scene node").rect();
    let point = Point::new(
        input_rect.x + input_rect.width / 2.0,
        input_rect.y + input_rect.height / 2.0,
    );
    let scale = scene.viewport().scale();
    post_down(&host, point, scale);
    post_up(&host, point, scale);
    host.pump().expect("focus the draft input");
    let focused = host.accessibility_tree(MAIN).expect("published tree");
    assert!(
        focused
            .find_name("What needs to be done?")
            .is_some_and(|input| input.focused()),
        "the snapshot focus is exposed on the matching node"
    );

    if system_wheel_lines() != 0 {
        post_wheel(&host, -120);
        host.pump().expect("one wheel notch");
        let after = host.accessibility_tree(MAIN).expect("republished tree");
        let moved = after.node(node).expect("the form stays mounted");
        assert_eq!(moved.runtime_id(), Some(runtime_id));
        let expected = host
            .scene(MAIN)
            .expect("scene")
            .node(node)
            .expect("the form scene node")
            .clipped_rect();
        assert_eq!(
            after.logical_rect(moved),
            expected,
            "accessibility bounds follow the applied offset and clip"
        );
    }
}

#[component]
fn TypedRoleProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
            <view role="dialog" aria:label="Dialog row" />
            <view role="tree" aria:label="Tree row">
                <view role="treeitem" aria:label="Tree row item" />
            </view>
            <view role="progressbar" aria:label="Progress row" />
            <view role="separator" aria:label="Separator row" />
            <view role="switch" aria:label="Switch row" />
        </view>
    }
}

#[test]
fn accessibility_control_types_consume_typed_roles() {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(360, 240), |_| {
                view! { <TypedRoleProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the typed role window");
    runtime.show(MAIN).expect("show the typed role window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the typed role host");
    host.render().expect("render the typed role window");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    for (name, expected) in [
        ("Dialog row", ControlType::Pane),
        ("Tree row", ControlType::Tree),
        ("Tree row item", ControlType::TreeItem),
        ("Progress row", ControlType::ProgressBar),
        ("Separator row", ControlType::Separator),
        ("Switch row", ControlType::Button),
    ] {
        assert_eq!(
            tree.find_name(name).map(|node| node.control_type()),
            Some(expected),
            "{name}"
        );
    }
}

#[test]
fn hiding_a_window_withdraws_its_accessibility_tree() {
    let mut host = open_host();
    host.render().expect("render");
    assert!(host.accessibility_tree(MAIN).is_some());

    host.hide(MAIN).expect("hide");
    assert!(host.accessibility_tree(MAIN).is_none());

    host.show(MAIN).expect("show");
    host.render().expect("render after showing");
    assert!(host.accessibility_tree(MAIN).is_some());
}

fn append_pointer_log(log: Signal<String>, text: &str) {
    let mut next = log.get();
    next.push_str(text);
    log.set(next);
}

#[component]
fn PointerProbe() -> MountResult<MountPlan> {
    let log = signal(String::new());
    let row = element_ref();
    let capture = row;
    let enter = log;
    let leave = log;
    let down = log;
    let up = log;
    let moved = log;
    let wheel = log;
    view! {
        <view role="main">
            <view
                ref={row}
                aria:label="pointer-row"
                style:height={once(px(120.0))}
                on:pointerenter={move |_event: &mut PointerEvent| {
                    append_pointer_log(enter, "enter;");
                }}
                on:pointerleave={move |_event: &mut PointerEvent| {
                    append_pointer_log(leave, "leave;");
                }}
                on:pointerdown={move |event: &mut PointerEvent| {
                    let _ = capture.capture_pointer();
                    append_pointer_log(
                        down,
                        &format!("down:{:?}:{};", event.pointer_type(), event.pointer_id()),
                    );
                }}
                on:pointerup={move |_event: &mut PointerEvent| {
                    append_pointer_log(up, "up;");
                }}
                on:pointermove={move |_event: &mut PointerEvent| {
                    append_pointer_log(moved, "move;");
                }}
                on:wheel={move |event: &mut WheelEvent| {
                    append_pointer_log(wheel, &format!("wheel:{};", event.delta().y()));
                    event.consume();
                }}
            >
                <text aria:label="pointer-log">{log}</text>
            </view>
            <view aria:label="pointer-blank" style:height={once(px(80.0))}>"Blank"</view>
        </view>
    }
}

fn open_pointer_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |_| view! { <PointerProbe /> },
            )?;
            Ok(())
        })
        .expect("declare the pointer probe window");
    Host::open(runtime, HostConfig::hidden()).expect("open the pointer probe host")
}

fn label_center(host: &Host, label: &str) -> (Point, f32) {
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let id = snapshot.find_label(label).expect("labelled element").id();
    let scene = host.scene(MAIN).expect("a rendered scene");
    let rect = scene.node(id).expect("element").rect();
    (
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        scene.viewport().scale(),
    )
}

fn pointer_log(host: &Host) -> String {
    host.presentation(MAIN)
        .expect("snapshot")
        .find_label("pointer-log")
        .map(|element| element.text())
        .unwrap_or_default()
}

fn label_text(host: &Host, label: &str) -> String {
    host.presentation(MAIN)
        .expect("snapshot")
        .find_label(label)
        .map(|element| element.text())
        .unwrap_or_default()
}

fn label_rect(host: &Host, label: &str) -> (f32, f32, f32, f32, f32) {
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let id = snapshot.find_label(label).expect("labelled element").id();
    let scene = host.scene(MAIN).expect("a rendered scene");
    let rect = scene.node(id).expect("element").rect();
    (
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        scene.viewport().scale(),
    )
}

type DragSliderHost = BehaviorHost<Command<ElementRef>, HostClock>;

fn apply_slider(
    host: &Rc<RefCell<DragSliderHost>>,
    key: &BehaviorKey<SliderBehavior<ElementRef>>,
    event: SliderEvent,
    value: Signal<String>,
    phase: Signal<String>,
) {
    let mut host = host.borrow_mut();
    let report = host.dispatch(key, event);
    if let Some(state) = host.state(key).copied() {
        value.set(format!("{:.0}", state.lower()));
        phase.set(format!("{:?}", state.drag().phase()));
    }
    for command in report.into_commands() {
        let _ = command.apply();
    }
}

#[component]
fn DragSliderProbe() -> MountResult<MountPlan> {
    let track = element_ref();
    let value = signal(String::from("0"));
    let phase = signal(String::from("Idle"));
    let mut cx = mount_cx().map_err(MountError::Creation)?;
    let mut host: DragSliderHost =
        BehaviorHost::mount(&mut cx, HostClock::new()).map_err(MountError::Creation)?;
    let key = host
        .start(SliderBehavior::single(
            track,
            ValueRange::new(0.0, 100.0, 1.0).expect("valid slider range"),
            0.0,
        ))
        .map_err(|_| MountError::Setup("start the slider behavior"))?;
    let host = Rc::new(RefCell::new(host));

    let down_host = Rc::clone(&host);
    let down_key = key.clone();
    let down_value = value;
    let down_phase = phase;
    let move_host = Rc::clone(&host);
    let move_key = key.clone();
    let move_value = value;
    let move_phase = phase;
    let up_host = Rc::clone(&host);
    let up_key = key.clone();
    let up_value = value;
    let up_phase = phase;
    let cancel_host = Rc::clone(&host);
    let cancel_key = key;
    let cancel_value = value;
    let cancel_phase = phase;

    view! {
        <view role="main">
            <view
                ref={track}
                aria:label="drag-track"
                style:height={once(px(40.0))}
                on:click={move || {}}
                on:pointerdown={move |event: &mut PointerEvent| {
                    let rect = event.target_rect();
                    apply_slider(
                        &down_host,
                        &down_key,
                        SliderEvent::SetTrack(TrackGeometry::new(
                            DragAxis::Horizontal,
                            rect.x(),
                            rect.right(),
                        )),
                        down_value,
                        down_phase,
                    );
                    apply_slider(
                        &down_host,
                        &down_key,
                        SliderEvent::Drag(DragEvent::PointerDown {
                            pointer_id: event.pointer_id(),
                            primary: event.is_primary()
                                && (event.button() == Some(MouseButton::Primary)
                                    || event.pointer_type() != PointerType::Mouse),
                            position: event.position(),
                        }),
                        down_value,
                        down_phase,
                    );
                    event.consume();
                }}
                on:pointermove={move |event: &mut PointerEvent| {
                    apply_slider(
                        &move_host,
                        &move_key,
                        SliderEvent::Drag(DragEvent::PointerMove {
                            pointer_id: event.pointer_id(),
                            position: event.position(),
                        }),
                        move_value,
                        move_phase,
                    );
                    event.consume();
                }}
                on:pointerup={move |event: &mut PointerEvent| {
                    apply_slider(
                        &up_host,
                        &up_key,
                        SliderEvent::Drag(DragEvent::PointerUp {
                            pointer_id: event.pointer_id(),
                        }),
                        up_value,
                        up_phase,
                    );
                    event.consume();
                }}
                on:pointercancel={move |event: &mut PointerEvent| {
                    apply_slider(
                        &cancel_host,
                        &cancel_key,
                        SliderEvent::Drag(DragEvent::PointerCancel {
                            pointer_id: event.pointer_id(),
                        }),
                        cancel_value,
                        cancel_phase,
                    );
                    event.consume();
                }}
            />
            <view aria:label="drag-outside" style:height={once(px(120.0))}>"Outside"</view>
            <text aria:label="drag-value">{value}</text>
            <text aria:label="drag-phase">{phase}</text>
        </view>
    }
}

fn open_drag_slider_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |_| view! { <DragSliderProbe /> },
            )?;
            Ok(())
        })
        .expect("declare the drag slider probe window");
    Host::open(runtime, HostConfig::hidden()).expect("open the drag slider probe host")
}

fn post_capture_changed(host: &Host) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_CAPTURECHANGED, WPARAM(0), LPARAM(0))
            .expect("post capture loss");
    }
}

/// 在窗口逻辑坐标处投递一个滚轮消息；WM_MOUSEWHEEL 使用屏幕坐标。
fn post_wheel_at(host: &Host, point: Point, scale: f32, delta: i16) {
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let mut screen = windows::Win32::Foundation::POINT {
        x: (point.x * scale).round() as i32,
        y: (point.y * scale).round() as i32,
    };
    // 安全：screen 是本地缓冲；HWND 由 Host 持有。
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut screen);
    }
    let packed = LPARAM((screen.x as isize & 0xffff) | ((screen.y as isize & 0xffff) << 16));
    let wparam = WPARAM(((delta as u16 as u32) << 16) as usize);
    // 安全：HWND 由 Host 持有，消息只排队，不跨线程解引用。
    unsafe {
        PostMessageW(Some(hwnd), WM_MOUSEWHEEL, wparam, packed).expect("post the wheel");
    }
}

thread_local! {
    static GESTURE_LOG: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[component]
fn GestureProbe() -> MountResult<MountPlan> {
    view! {
        <view
            aria:label="gesture-row"
            style:height={once(px(120.0))}
            on:panstart={move |_event: &mut GestureEvent| {
                GESTURE_LOG.with(|log| log.borrow_mut().push("panstart"));
            }}
            on:panmove={move |_event: &mut GestureEvent| {
                GESTURE_LOG.with(|log| log.borrow_mut().push("panmove"));
            }}
            on:panend={move |_event: &mut GestureEvent| {
                GESTURE_LOG.with(|log| log.borrow_mut().push("panend"));
            }}
            on:click={move || {
                GESTURE_LOG.with(|log| log.borrow_mut().push("click"));
            }}
        >"Gesture row"</view>
    }
}

fn open_gesture_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |_| view! { <GestureProbe /> },
            )?;
            Ok(())
        })
        .expect("declare the gesture probe window");
    Host::open(runtime, HostConfig::hidden()).expect("open the gesture probe host")
}

#[test]
fn a_mouse_drag_pans_and_never_clicks_in_a_hidden_window() {
    GESTURE_LOG.with(|log| log.borrow_mut().clear());
    let mut host = open_gesture_host();
    host.render().expect("render the gesture probe");

    let (row, scale) = label_center(&host, "gesture-row");
    post_down(&host, row, scale);
    host.pump().expect("process the down");
    let moved = Point::new(row.x + 20.0, row.y + 5.0);
    post_move(&host, moved, scale);
    host.pump().expect("process the pan move");
    let released = Point::new(row.x + 32.0, row.y + 6.0);
    post_move(&host, released, scale);
    host.pump().expect("process the second pan move");
    post_up(&host, released, scale);
    host.pump().expect("process the release");

    GESTURE_LOG.with(|log| {
        assert_eq!(
            log.borrow().as_slice(),
            ["panstart", "panmove", "panend"],
            "the mouse drag pans and does not synthesize a click"
        );
    });
}

#[test]
fn pointer_hover_wheel_and_leave_reach_element_handlers() {
    let mut host = open_pointer_host();
    host.render().expect("render the pointer probe");

    let (row, scale) = label_center(&host, "pointer-row");
    let (blank, _) = label_center(&host, "pointer-blank");

    post_move(&host, row, scale);
    host.pump().expect("process the hover move");
    let entered = pointer_log(&host);
    assert!(
        entered.contains("enter;") && entered.contains("move;"),
        "moving into the row emits enter and move: {entered}"
    );

    post_wheel_at(&host, row, scale, 120);
    host.pump().expect("process the pointer wheel");
    let wheeled = pointer_log(&host);
    assert!(
        wheeled.contains("wheel:1;"),
        "the wheel handler sees one logical tick: {wheeled}"
    );

    post_move(&host, blank, scale);
    host.pump().expect("process the leave move");
    let left = pointer_log(&host);
    assert!(
        left.contains("leave;"),
        "moving off the row emits leave: {left}"
    );
}

#[test]
fn pointer_capture_keeps_moves_on_the_pressed_row_in_a_hidden_window() {
    let mut host = open_pointer_host();
    host.render().expect("render the pointer probe");

    let (row, scale) = label_center(&host, "pointer-row");
    let (blank, _) = label_center(&host, "pointer-blank");

    post_down(&host, row, scale);
    host.pump().expect("process the captured down");
    post_move(&host, blank, scale);
    host.pump().expect("process the captured move");
    post_up(&host, blank, scale);
    host.pump().expect("process the captured up");

    let log = pointer_log(&host);
    let down = log.find("down:Mouse:1;");
    let moved = log.find("move;");
    let up = log.find("up;");
    assert!(
        down.is_some() && moved.is_some() && up.is_some(),
        "capture routes down, move and up to the row: {log}"
    );
    assert!(down < moved && moved < up, "events keep their order: {log}");
    assert!(
        !log.contains("leave;"),
        "captured moves do not send hover leave: {log}"
    );
}

#[test]
fn slider_drag_captures_maps_and_commits_in_a_hidden_window() {
    let mut host = open_drag_slider_host();
    host.render().expect("render the drag slider probe");
    let (tx, ty, tw, th, scale) = label_rect(&host, "drag-track");
    let (_, oy, _, oh, _) = label_rect(&host, "drag-outside");

    let pressed = Point::new(tx + tw * 0.25, ty + th / 2.0);
    post_down(&host, pressed, scale);
    host.pump().expect("process the slider down");
    let expected = ((pressed.x - tx) / tw * 100.0).round();
    assert_eq!(label_text(&host, "drag-value"), format!("{expected:.0}"));

    // 移出轨道、落在下方空白区域；捕获把位置继续送到滑块。
    let outside = Point::new(tx + tw * 0.75, oy + oh / 2.0);
    post_move(&host, outside, scale);
    host.pump().expect("process the captured slider move");
    let expected = ((outside.x - tx) / tw * 100.0).round();
    assert_eq!(label_text(&host, "drag-value"), format!("{expected:.0}"));
    assert_eq!(label_text(&host, "drag-phase"), "Dragging");

    post_up(&host, outside, scale);
    host.pump().expect("process the slider up");
    assert_eq!(label_text(&host, "drag-value"), format!("{expected:.0}"));
    assert_eq!(label_text(&host, "drag-phase"), "Committed");
}

#[test]
fn capture_loss_cancels_a_slider_drag_without_rolling_back_the_value() {
    let mut host = open_drag_slider_host();
    host.render().expect("render the drag slider probe");
    let (tx, ty, tw, th, scale) = label_rect(&host, "drag-track");
    let (_, oy, _, oh, _) = label_rect(&host, "drag-outside");

    post_down(&host, Point::new(tx + tw * 0.25, ty + th / 2.0), scale);
    host.pump().expect("process the slider down");
    post_move(&host, Point::new(tx + tw * 0.5, ty + th / 2.0), scale);
    host.pump().expect("process the slider move");
    assert_eq!(label_text(&host, "drag-phase"), "Dragging");
    let value = label_text(&host, "drag-value");

    post_capture_changed(&host);
    host.pump().expect("process the capture loss");
    assert_eq!(label_text(&host, "drag-phase"), "Cancelled");
    assert_eq!(
        label_text(&host, "drag-value"),
        value,
        "cancellation keeps the last mapped value"
    );

    post_move(&host, Point::new(tx + tw * 0.9, oy + oh / 2.0), scale);
    host.pump().expect("process a move after cancellation");
    assert_eq!(
        label_text(&host, "drag-value"),
        value,
        "capture is released, so later moves do not reach the slider"
    );
}

// --- 图像与 WIC -----------------------------------------------------------

/// PNG chunk：长度、类型、数据与 CRC32。
fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_bytes = Vec::with_capacity(4 + data.len());
    crc_bytes.extend_from_slice(kind);
    crc_bytes.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_bytes).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1_u32, 0_u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

/// 单块 stored-deflate zlib 流；测试只生成很小的图像。
fn zlib_stored(bytes: &[u8]) -> Vec<u8> {
    assert!(bytes.len() <= 65_535, "one stored block");
    let mut out = vec![0x78, 0x01, 0x01];
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&(!(bytes.len() as u16)).to_le_bytes());
    out.extend_from_slice(bytes);
    out.extend_from_slice(&adler32(bytes).to_be_bytes());
    out
}

/// 一个 8 位 RGBA PNG。
fn png(width: u32, height: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let mut raw = Vec::with_capacity(pixels.len() * 4 + height as usize);
    for row in pixels.chunks(width as usize) {
        raw.push(0);
        for pixel in row {
            raw.extend_from_slice(pixel);
        }
    }
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    png_chunk(&mut out, b"IHDR", &header);
    png_chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    png_chunk(&mut out, b"IEND", &[]);
    out
}

/// 一个 24bpp BI_RGB BMP；行按 4 字节对齐。
fn bmp(width: u32, height: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let row = ((width * 3 + 3) & !3) as usize;
    let pixel_bytes = row * height as usize;
    let mut out = Vec::with_capacity(54 + pixel_bytes);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + pixel_bytes) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54_u32.to_le_bytes());
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    let mut rows = vec![0_u8; pixel_bytes];
    for (index, pixel) in pixels.iter().enumerate() {
        let (x, y) = (index % width as usize, index / width as usize);
        // 正高度表示自下而上；测试图像按顶部行给出。
        let row_start = (height as usize - 1 - y) * row;
        let offset = row_start + x * 3;
        rows[offset..offset + 3].copy_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    out.extend_from_slice(&rows);
    out
}

#[test]
fn wic_decodes_png_alpha_and_bmp_pixels() {
    use zenui_render::{ImageAlphaMode, ImageColorSpace, ImageFormat};
    use zenui_windows::ImageDecodeError;

    let png = png(
        2,
        2,
        &[
            [255, 0, 0, 255],
            [0, 255, 0, 128],
            [0, 0, 255, 0],
            [10, 20, 30, 255],
        ],
    );
    let image = zenui_windows::decode_image(&png).expect("decode png");
    assert_eq!((image.width(), image.height()), (2, 2));
    assert_eq!(image.handle().format(), ImageFormat::Rgba8);
    assert_eq!(image.handle().alpha(), ImageAlphaMode::Premultiplied);
    assert_eq!(image.handle().color_space(), ImageColorSpace::Srgb);
    assert!(image.has_transparency());
    assert_eq!(
        image.pixels(),
        &[
            255, 0, 0, 255, // opaque red
            0, 128, 0, 128, // straight green at 50% premultiplied
            0, 0, 0, 0, // fully transparent
            10, 20, 30, 255,
        ],
        "WIC RGBA output is premultiplied by the asset constructor"
    );

    let bmp = bmp(2, 1, &[[255, 0, 0, 255], [0, 0, 255, 255]]);
    let image = zenui_windows::decode_image(&bmp).expect("decode bmp");
    assert_eq!((image.width(), image.height()), (2, 1));
    assert!(!image.has_transparency(), "24bpp BMP decodes opaque");
    assert_eq!(image.pixels(), &[255, 0, 0, 255, 0, 0, 255, 255]);

    assert_eq!(
        zenui_windows::decode_image(&[]),
        Err(ImageDecodeError::Empty)
    );
    assert!(
        matches!(
            zenui_windows::decode_image(&png[..24]),
            Err(ImageDecodeError::Decode { .. })
        ),
        "a truncated container is a decode error"
    );
    assert!(matches!(
        zenui_windows::decode_image_file(std::env::temp_dir().join("zenui-596-missing.png")),
        Err(ImageDecodeError::Io { .. })
    ));
}

#[test]
fn a_wic_decoded_image_renders_in_a_hidden_window() {
    let png = png(1, 1, &[[255, 0, 0, 255]]);
    let image = zenui_windows::decode_image(&png).expect("decode png");
    let registry = zenui_render::ImageRegistry::new().with("probe", image);
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(zenui::WindowSpec::new(MAIN).primary().sized(120, 120), |_| {
                view! { <image name="probe" class="w-10 h-10 object-fill" alt="Decoded probe" /> }
            })?;
            Ok(())
        })
        .expect("declare the image window");
    let mut host = Host::open(runtime, HostConfig::hidden().with_images(registry))
        .expect("open the image host");
    host.render().expect("render the decoded image");
    let scene = host.scene(MAIN).expect("scene");
    let rect = scene
        .elements()
        .iter()
        .find(|element| element.visual() == Visual::Image)
        .expect("image element")
        .rect();
    let frame = host.read_frame(MAIN).expect("frame");
    assert_eq!(
        frame.pixel(
            (rect.x + rect.width / 2.0) as u32,
            (rect.y + rect.height / 2.0) as u32
        ),
        Some([0, 0, 255, 255]),
        "the WIC-decoded red image paints through the GPU"
    );
    let tree = host.accessibility_tree(MAIN).expect("accessibility tree");
    let node = tree
        .find_name("Decoded probe")
        .expect("the alt text reaches UIA");
    assert_eq!(
        node.control_type(),
        zenui_windows::accessibility::ControlType::Image
    );
}

#[component]
fn AccessKeyProbe(clicks: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let save = Rc::clone(&clicks);
    view! {
        <view>
            <button
                aria:label="Save"
                access-key="s"
                on:click={move || save.set(save.get() + 1)}
            >"Save"</button>
        </view>
    }
}

fn open_access_key_host() -> (Host, Rc<Cell<u32>>) {
    let clicks = Rc::new(Cell::new(0));
    let mut runtime = zenui::Runtime::new();
    let probe = Rc::clone(&clicks);
    runtime
        .declare_windows(move |catalog| {
            let probe = Rc::clone(&probe);
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 160),
                move |_| {
                    let probe = Rc::clone(&probe);
                    view! { <AccessKeyProbe clicks={probe} /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the access key probe");
    runtime.show(MAIN).expect("show the access key probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the access key host");
    host.render().expect("render the access key probe");
    (host, clicks)
}

fn access_key_underlines(host: &Host) -> usize {
    host.scene(MAIN)
        .expect("scene")
        .decorations()
        .iter()
        .filter(|decoration| decoration.kind() == DecorationKind::AccessKey)
        .count()
}

#[test]
fn holding_alt_shows_access_key_underlines_and_releasing_hides_them() {
    let (mut host, _) = open_access_key_host();
    assert_eq!(access_key_underlines(&host), 0);
    let tree = host.accessibility_tree(MAIN).expect("accessibility tree");
    assert_eq!(
        tree.find_name("Save").and_then(|node| node.access_key()),
        Some('s'),
        "the published tree carries the typed access key"
    );

    post_sys_key(&host, WM_SYSKEYDOWN, VK_MENU);
    pump_until(&mut host, |host| access_key_underlines(host) > 0);
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .decorations()
            .iter()
            .any(|decoration| decoration.kind() == DecorationKind::AccessKey),
        "Alt down paints the mnemonic underline"
    );

    post_sys_key(&host, WM_SYSKEYUP, VK_MENU);
    pump_until(&mut host, |host| access_key_underlines(host) == 0);
}

#[test]
fn alt_s_activates_the_window_access_key_through_the_message_loop() {
    let (mut host, clicks) = open_access_key_host();
    post_sys_key(&host, WM_SYSKEYDOWN, VK_MENU);
    post_sys_key(&host, WM_SYSKEYDOWN, VK_S);
    pump_until(&mut host, |_| clicks.get() == 1);
    assert_eq!(clicks.get(), 1, "Alt+S reaches the button exactly once");

    post_sys_key(&host, WM_SYSKEYUP, VK_MENU);
    pump_until(&mut host, |host| access_key_underlines(host) == 0);
}

/// 场景里是否存在已放置的 overlay 根。
fn popup_visible(host: &Host) -> bool {
    host.scene(MAIN).is_some_and(|scene| {
        scene
            .elements()
            .iter()
            .any(|element| element.tag() == "overlay")
    })
}

#[test]
fn a_popup_opens_on_a_pointer_click_and_escape_restores_focus() {
    let mut host = open_popup_host();
    host.render().expect("render the popup probe window");
    let (trigger, point, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::Button { .. })
    });

    post_click(&host, point, scale);
    pump_until(&mut host, popup_visible);
    let scene = host.scene(MAIN).expect("a rendered scene");
    let overlay = scene
        .elements()
        .iter()
        .find(|element| element.tag() == "overlay")
        .expect("the overlay root");
    assert!(
        overlay.placement().is_some(),
        "the opened overlay has a resolved placement"
    );
    let field = scene
        .elements()
        .iter()
        .find(|element| element.tag() == "text-input")
        .map(SceneElement::id)
        .expect("the panel field");
    assert_eq!(
        focused_id(&host),
        Some(field),
        "opening moves initial focus into the panel"
    );

    post_key(&host, VK_ESCAPE);
    pump_until(&mut host, |host| !popup_visible(host));
    assert_eq!(
        focused_id(&host),
        Some(trigger),
        "Escape dismisses the popup and restores focus to the trigger"
    );
}

#[test]
fn a_committed_scene_closes_a_popover_whose_anchor_scrolls_out_of_its_clip() {
    let closes = Rc::new(Cell::new(0_u32));
    let mut host = open_fact_popover_host(Rc::clone(&closes));
    let (_, point, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::Button { .. })
    });
    post_click(&host, point, scale);
    pump_until(&mut host, popup_visible);
    assert_eq!(closes.get(), 0, "opening is not a lifecycle close");

    let (scroller, scroll_point, scale) = {
        let scroller = host
            .presentation(MAIN)
            .expect("a committed snapshot")
            .find_label("Scroller")
            .expect("the scroll viewport")
            .id();
        let scene = host.scene(MAIN).expect("a rendered scene");
        let rect = scene
            .node(scroller)
            .expect("the scroll viewport geometry")
            .rect();
        (
            scroller,
            Point::new(rect.right() - 8.0, rect.bottom() - 8.0),
            scene.viewport().scale(),
        )
    };
    for _ in 0..3 {
        post_wheel_at(&host, scroll_point, scale, -120);
    }
    host.pump().expect("scroll the anchor out of its clip");
    let offset = host
        .scene(MAIN)
        .and_then(|scene| scene.scroll_container(Some(scroller)))
        .map(|container| container.offset().y())
        .unwrap_or(0);
    assert!(
        offset > 40,
        "the wheel moved the anchor above the scroll clip: offset {offset}"
    );

    // 第一次绘制提交旧帧并交回锚点事实；事实处理器关闭面板后只请求下一次
    // 重绘，第二次绘制才呈现关闭结果。
    host.render().expect("commit the anchor fact");
    host.render().expect("present the closed overlay");
    assert!(
        !popup_visible(&host),
        "the committed scene closed the popover through AnchorHidden"
    );
    assert_eq!(
        closes.get(),
        1,
        "the lifecycle close reached the real Popover controller once"
    );

    host.render().expect("render after the close");
    assert_eq!(closes.get(), 1, "later commits do not replay the fact");
}

#[test]
fn a_window_root_wheel_scroll_rebuilds_the_scene_after_anchor_facts() {
    let closes = Rc::new(Cell::new(0_u32));
    let mut host = open_root_fact_popover_host(Rc::clone(&closes));
    let (_, point, scale) = center_of(&host, |element| {
        matches!(element.visual(), Visual::Button { .. })
    });
    post_click(&host, point, scale);
    pump_until(&mut host, popup_visible);
    assert_eq!(closes.get(), 0, "opening is not a lifecycle close");

    for _ in 0..12 {
        post_wheel(&host, -120);
        host.pump().expect("wheel the window root");
    }
    // 隐藏窗口没有系统 WM_PAINT；宿主的下一条普通消息驱动事实后的重建。
    post_null(&host);
    host.pump().expect("settle the fact feedback");
    pump_until(&mut host, |host| !popup_visible(host));
    assert_eq!(
        closes.get(),
        1,
        "the scroll default schedules the follow-up frame that closes the popover"
    );
}

#[test]
fn hiding_and_closing_the_window_close_a_real_popover_before_release() {
    let closes = Rc::new(Cell::new(0_u32));
    let mut host = open_fact_popover_host(Rc::clone(&closes));
    let open_popover = |host: &mut Host| {
        let (_, point, scale) = center_of(host, |element| {
            matches!(element.visual(), Visual::Button { .. })
        });
        post_click(host, point, scale);
        pump_until(host, popup_visible);
    };

    open_popover(&mut host);
    host.hide(MAIN).expect("hide the window");
    assert_eq!(
        closes.get(),
        1,
        "WindowHidden closed the popover while its nodes were alive"
    );

    host.show(MAIN).expect("show the window");
    host.render().expect("render after showing");
    assert!(
        !popup_visible(&host),
        "showing the window does not revive the hidden-close result"
    );
    assert_eq!(closes.get(), 1, "show does not replay WindowHidden");

    open_popover(&mut host);
    assert_eq!(closes.get(), 1, "reopening is not a lifecycle close");
    host.close(MAIN).expect("close the window");
    assert_eq!(
        closes.get(),
        2,
        "WindowClosed reached the popover before the tree was released"
    );
    assert!(
        host.hwnd(MAIN).is_none(),
        "the native window is gone after the final close"
    );
}

/// 词/行选择探针窗口：一个把值固定为短句的文本输入。
#[component]
fn WordProbe() -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input
                aria:label="words"
                value={once(String::from("alpha beta 你好世界"))}
            />
        </view>
    }
}

fn open_word_probe_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    // 隐藏 smoke 连续多次消息泵不依赖宿主机真实墙钟抖动，放宽时间窗口保持确定性。
    runtime.set_pointer_settings(zenui::PointerSettings::new(Duration::from_secs(30), 8.0));
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(420, 160),
                |_| {
                    view! { <WordProbe /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the word probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the word probe host");
    host.render().expect("render the word probe");
    host
}

fn words_node(host: &Host) -> NodeId {
    host.presentation(MAIN)
        .expect("window snapshot")
        .find_label("words")
        .expect("the words input")
        .id()
}

fn word_edit(host: &Host, node: NodeId) -> (usize, Option<(usize, usize)>) {
    let snapshot = host.presentation(MAIN).expect("window snapshot");
    let edit = snapshot
        .node(node)
        .expect("the words input")
        .edit()
        .expect("edit state");
    (edit.caret(), edit.selection())
}

fn point_at_value(host: &Host, node: NodeId, offset: usize) -> (Point, f32) {
    let scene = host.scene(MAIN).expect("a rendered scene");
    let caret = scene
        .node(node)
        .expect("the words input")
        .caret_at_value(offset)
        .expect("caret geometry");
    (
        Point::new(caret.x + 1.0, caret.y + caret.height / 2.0),
        scene.viewport().scale(),
    )
}

#[test]
fn double_click_selects_the_word_triple_click_the_paragraph_and_uia_sees_it() {
    let mut host = open_word_probe_host();
    let node = words_node(&host);
    let (point, scale) = point_at_value(&host, node, 2);

    post_click(&host, point, scale);
    host.pump().expect("process the first click");
    assert_eq!(word_edit(&host, node).1, Some((2, 2)));

    post_click(&host, point, scale);
    host.pump().expect("process the double click");
    assert_eq!(
        word_edit(&host, node),
        (5, Some((0, 5))),
        "double-click selects the Latin word under the pointer"
    );
    let tree = host.accessibility_tree(MAIN).expect("accessibility tree");
    let accessible = tree.find_name("words").expect("the words input");
    assert_eq!(
        accessible
            .text_geometry()
            .expect("text geometry")
            .selection(),
        Some((0, 5)),
        "the UIA text range exposes the same selection"
    );

    post_click(&host, point, scale);
    host.pump().expect("process the triple click");
    assert_eq!(
        word_edit(&host, node),
        (15, Some((0, 15))),
        "triple-click selects the whole logical paragraph"
    );

    post_close(&host);
    host.run().expect("process the close");
}

#[test]
fn double_click_uses_the_dictionary_word_boundaries_for_cjk() {
    let mut host = open_word_probe_host();
    let node = words_node(&host);
    // “你好世界”从 11 开始；点在“好”上，词边界把两个词分开。
    let (point, scale) = point_at_value(&host, node, 12);

    post_click(&host, point, scale);
    host.pump().expect("process the first click");
    post_click(&host, point, scale);
    host.pump().expect("process the double click");
    if zenui_render::has_compiled_complex_scripts() {
        assert_eq!(
            word_edit(&host, node).1,
            Some((11, 13)),
            "double-click selects 你好, not the whole CJK run"
        );
    } else {
        // 未编入内置词典时，Parley 按 WB999 将单字“好”视为独立词。
        assert_eq!(
            word_edit(&host, node).1,
            Some((12, 13)),
            "without compiled dictionaries double-click selects the single CJK character 好"
        );
    }

    post_close(&host);
    host.run().expect("process the close");
}

/// 多行拖选探针：两行高、但内容远超可见高度，拖到盒子下方需要显露滚动。
#[component]
fn LineDragProbe() -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input
                aria:label="lines"
                multiline={true}
                rows={2}
                class="max-h-16"
                value={once(String::from("one\ntwo\nthree\nfour\nfive\nsix\nseven\neight"))}
            />
        </view>
    }
}

fn open_line_drag_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 200),
                |_| {
                    view! { <LineDragProbe /> }
                },
            )?;
            Ok(())
        })
        .expect("declare the line drag window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the line drag host");
    host.render().expect("render the line drag");
    host
}

#[test]
fn dragging_a_multiline_selection_below_the_box_scrolls_to_reveal_it() {
    let mut host = open_line_drag_host();
    let node = host
        .presentation(MAIN)
        .expect("window snapshot")
        .find_label("lines")
        .expect("the lines input")
        .id();
    let (point, scale) = point_at_value(&host, node, 1);
    post_down(&host, point, scale);
    host.pump().expect("process the press");

    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(node)
        .expect("the lines input")
        .rect();
    let below = Point::new(rect.x + 8.0, rect.y + rect.height + 40.0);
    post_drag_move(&host, below, scale);
    host.pump().expect("process the drag below the box");
    post_up(&host, below, scale);
    host.pump().expect("process the release");
    // 隐藏窗口不呈现：显式重建一次场景，让待决显露按拖选终点滚动内部容器。
    host.render().expect("render the dragged selection");

    let (_, selection) = word_edit(&host, node);
    let selection = selection.expect("the drag selected text");
    assert!(
        selection.1 > 1,
        "the selection extends beyond the first line"
    );
    let offset = host
        .scene(MAIN)
        .expect("scene")
        .scroll_container(Some(node))
        .expect("the editor's internal scroll container")
        .offset()
        .y();
    assert!(
        offset > 0,
        "dragging below the box reveals the drag end inside the editor: {offset}"
    );

    post_close(&host);
    host.run().expect("process the close");
}

/// 真实 HWND 下的 tooltip / hover card 探针。
///
/// 40 毫秒打开延迟让隐藏宿主在一次 `pump_until` 预算内结算；hover card 用
/// 120 毫秒关闭宽限覆盖跨间隙移动。
#[component]
fn TooltipProbe() -> MountResult<MountPlan> {
    let tip =
        TooltipController::new(TooltipOptions::default().open_delay(Duration::from_millis(40)))?;
    let card = TooltipController::new(
        TooltipOptions::hover_card()
            .open_delay(Duration::from_millis(40))
            .close_delay(Duration::from_millis(120)),
    )?;
    let locked = TooltipController::new(
        TooltipOptions::default()
            .open_delay(Duration::from_millis(40))
            .disabled(true),
    )?;
    view! {
        <view class="flex-col gap-3 p-4">
            <Tooltip
                label="Saves the file"
                trigger_label="Save"
                controller={tip}
                trigger={move || view! { <text>"Save"</text> }}
            >
                <text>"Saves the file"</text>
            </Tooltip>
            <HoverCard
                label="Account details"
                trigger_label="Account"
                controller={card}
                trigger={move || view! { <text>"Account"</text> }}
            >
                <view class="flex-col gap-1">
                    <text>"Ada Lovelace"</text>
                    <button aria:label="Open settings">"Open settings"</button>
                </view>
            </HoverCard>
            <Tooltip
                label="Never opens"
                trigger_label="Locked"
                controller={locked}
                trigger={move || view! { <text>"Locked"</text> }}
            >
                <text>"Never opens"</text>
            </Tooltip>
            <button aria:label="Elsewhere">"Elsewhere"</button>
        </view>
    }
}

fn open_tooltip_host() -> Host {
    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                zenui::WindowSpec::new(MAIN).primary().sized(320, 240),
                |_| view! { <TooltipProbe /> },
            )?;
            Ok(())
        })
        .expect("declare the tooltip probe window");
    runtime.show(MAIN).expect("show the tooltip probe window");
    Host::open(runtime, HostConfig::hidden()).expect("open the tooltip probe host")
}

fn tooltip_published(host: &Host, name: &str) -> bool {
    host.accessibility_tree(MAIN).is_some_and(|tree| {
        tree.find_name(name)
            .is_some_and(|node| node.control_type() == ControlType::ToolTip)
    })
}

fn help_text(host: &Host, name: &str) -> Option<String> {
    host.accessibility_tree(MAIN).and_then(|tree| {
        tree.find_name(name)
            .and_then(|node| node.help_text().map(str::to_owned))
    })
}

fn labeled_point(host: &Host, label: &str) -> (Point, f32) {
    let node = host
        .presentation(MAIN)
        .expect("a committed snapshot")
        .find_label(label)
        .expect("a labelled element")
        .id();
    let scene = host.scene(MAIN).expect("a rendered scene");
    let rect = scene.node(node).expect("geometry").rect();
    (
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        scene.viewport().scale(),
    )
}

fn open_panel_point(host: &Host) -> (Point, f32) {
    let scene = host.scene(MAIN).expect("a rendered scene");
    let element = scene
        .elements()
        .iter()
        .find(|element| element.tag() == "overlay" && element.placement().is_some())
        .expect("an open overlay");
    let rect = element.rect();
    (
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
        scene.viewport().scale(),
    )
}

/// 持续处理消息一段真实时间；用于确认宽限不会提前关闭。
fn pump_for(host: &mut Host, duration: Duration) {
    let start = std::time::Instant::now();
    while start.elapsed() < duration {
        assert!(
            !host.pump().expect("process queued messages"),
            "no close was posted"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_tooltip_opens_on_focus_and_escape_withdraws_its_uia_subtree() {
    let mut host = open_tooltip_host();
    host.render().expect("render the tooltip probe");
    assert!(
        !tooltip_published(&host, "Saves the file"),
        "a closed tooltip is not in the accessibility tree"
    );
    assert_eq!(help_text(&host, "Save"), None);

    post_key(&host, VK_TAB);
    pump_until(&mut host, |host| tooltip_published(host, "Saves the file"));
    assert_eq!(
        help_text(&host, "Save").as_deref(),
        Some("Saves the file"),
        "described-by projects HelpText through the real UIA bridge"
    );
    assert!(
        host.scene(MAIN).is_some_and(|scene| scene
            .elements()
            .iter()
            .any(|element| { element.tag() == "overlay" && element.placement().is_some() })),
        "the open tooltip is placed in the committed scene"
    );

    post_key(&host, VK_ESCAPE);
    pump_until(&mut host, |host| !tooltip_published(host, "Saves the file"));
    assert_eq!(help_text(&host, "Save"), None);
    assert!(
        !host.scene(MAIN).is_some_and(|scene| scene
            .elements()
            .iter()
            .any(|element| { element.tag() == "overlay" && element.placement().is_some() })),
        "the closed tooltip subtree leaves the scene"
    );
}

#[test]
fn a_tooltip_opens_on_real_hover_and_pointer_leave_closes_it() {
    let mut host = open_tooltip_host();
    host.render().expect("render");
    let (point, scale) = labeled_point(&host, "Save");
    post_move(&host, point, scale);
    pump_until(&mut host, |host| tooltip_published(host, "Saves the file"));
    assert_eq!(help_text(&host, "Save").as_deref(), Some("Saves the file"));

    post_move(&host, Point::new(300.0, 220.0), scale);
    pump_until(&mut host, |host| !tooltip_published(host, "Saves the file"));
    assert_eq!(help_text(&host, "Save"), None);
}

#[test]
fn a_hover_card_keeps_open_when_the_pointer_crosses_into_the_content() {
    let mut host = open_tooltip_host();
    host.render().expect("render");
    let (trigger, scale) = labeled_point(&host, "Account");
    post_move(&host, trigger, scale);
    pump_until(&mut host, |host| tooltip_published(host, "Account details"));

    let (content, scale) = open_panel_point(&host);
    post_move(&host, content, scale);
    pump_for(&mut host, Duration::from_millis(250));
    assert!(
        tooltip_published(&host, "Account details"),
        "content pointer intent outlives the close grace"
    );

    post_move(&host, Point::new(300.0, 220.0), scale);
    pump_until(&mut host, |host| {
        !tooltip_published(host, "Account details")
    });
}

#[test]
fn a_disabled_trigger_never_opens_under_real_hover() {
    let mut host = open_tooltip_host();
    host.render().expect("render");
    let (point, scale) = labeled_point(&host, "Locked");
    post_move(&host, point, scale);
    pump_for(&mut host, Duration::from_millis(250));
    assert!(
        !tooltip_published(&host, "Never opens"),
        "a disabled trigger never schedules or shows a tooltip"
    );
}

#[test]
fn shadcn_button_windows_host_keyboard_active_and_accessibility_smoke() {
    use zenui_shadcn::{Button, ButtonSize, ButtonVariant};

    let enabled_clicks = Rc::new(Cell::new(0u32));
    let soft_clicks = Rc::new(Cell::new(0u32));
    let pending_clicks = Rc::new(Cell::new(0u32));

    let mut runtime = zenui::Runtime::new();
    runtime
        .declare_windows({
            let enabled_clicks = Rc::clone(&enabled_clicks);
            let soft_clicks = Rc::clone(&soft_clicks);
            let pending_clicks = Rc::clone(&pending_clicks);
            move |catalog| {
                let e_clicks = Rc::clone(&enabled_clicks);
                let s_clicks = Rc::clone(&soft_clicks);
                let p_clicks = Rc::clone(&pending_clicks);
                catalog.window(
                    zenui::WindowSpec::new(MAIN).primary().sized(420, 180),
                    move |_| {
                        let e = Rc::clone(&e_clicks);
                        let s = Rc::clone(&s_clicks);
                        let p = Rc::clone(&p_clicks);
                        view! {
                            <view class="flex flex-row gap-3 p-4 bg-background">
                                <Button
                                    variant={ButtonVariant::Default}
                                    size={ButtonSize::Default}
                                    class="transition-none"
                                    aria:label="SaveAction"
                                    on:click={move |_| e.set(e.get() + 1)}
                                >
                                    "Save"
                                </Button>
                                <Button
                                    variant={ButtonVariant::Secondary}
                                    aria:label="SoftDisabled"
                                    disabled={true}
                                    focusable_when_disabled={true}
                                    on:click={move |_| s.set(s.get() + 1)}
                                >
                                    "Locked"
                                </Button>
                                <Button
                                    variant={ButtonVariant::Outline}
                                    aria:label="PendingAction"
                                    pending={true}
                                    on:click={move |_| p.set(p.get() + 1)}
                                >
                                    "Saving"
                                </Button>
                            </view>
                        }
                    },
                )?;
                Ok(())
            }
        })
        .expect("declare button window");
    runtime.show(MAIN).expect("show button window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open hidden host");
    host.render().expect("render initial frame");

    let tree = host.accessibility_tree(MAIN).expect("published a11y tree");
    let save_node = tree.find_name("SaveAction").expect("SaveAction a11y node");
    assert_eq!(save_node.control_type(), ControlType::Button);
    assert!(save_node.enabled());
    assert!(save_node.focusable());

    let soft_node = tree
        .find_name("SoftDisabled")
        .expect("SoftDisabled a11y node");
    assert_eq!(soft_node.control_type(), ControlType::Button);
    assert!(
        !soft_node.enabled(),
        "focusable_when_disabled must report UIA IsEnabled=false"
    );
    assert!(
        soft_node.focusable(),
        "focusable_when_disabled must remain UIA IsKeyboardFocusable=true"
    );

    let pending_node = tree
        .find_name("PendingAction")
        .expect("PendingAction a11y node");
    assert_eq!(pending_node.control_type(), ControlType::Button);
    assert!(!pending_node.enabled(), "pending reports IsEnabled=false");
    assert!(pending_node.focusable(), "pending stays focusable");

    let save_id = host
        .presentation(MAIN)
        .expect("snap")
        .find_label("SaveAction")
        .expect("save")
        .id();
    let soft_id = host
        .presentation(MAIN)
        .expect("snap")
        .find_label("SoftDisabled")
        .expect("soft")
        .id();
    let pending_id = host
        .presentation(MAIN)
        .expect("snap")
        .find_label("PendingAction")
        .expect("pending")
        .id();

    let save_translate = |host: &Host| {
        host.scene(MAIN)
            .expect("published scene")
            .elements()
            .iter()
            .find(|el| el.id() == save_id)
            .expect("save element")
            .computed_style()
            .effects
            .as_deref()
            .and_then(|effects| effects.translate)
    };

    // 1. Tab 到 SaveAction 并确认初始未按压样式。
    post_key(&host, VK_TAB);
    host.pump().expect("tab to SaveAction");
    assert_eq!(
        host.presentation(MAIN).expect("snap").focus(),
        Some(save_id)
    );
    let idle_translate = save_translate(&host);

    // 2. WM_KEYDOWN(VK_SPACE) + pump()（不手调 host.render()）：宿主自动重绘并进入 shadcn :active（translate-y-px），不提前激活。
    post_key(&host, VK_SPACE);
    host.pump().expect("space down auto-repaints :active");
    assert_eq!(
        enabled_clicks.get(),
        0,
        "Win32 WM_KEYDOWN(VK_SPACE) must not activate before WM_KEYUP"
    );
    let pressed_translate = save_translate(&host);
    assert_ne!(
        pressed_translate, idle_translate,
        "WM_KEYDOWN(VK_SPACE) + pump() must automatically repaint shadcn::Button :active translate"
    );

    // 3. WM_KEYDOWN(VK_ESCAPE) + pump()：自动重绘清除 :active，随后 WM_KEYUP(VK_SPACE) 不激活。
    post_key(&host, VK_ESCAPE);
    host.pump().expect("escape auto-repaints cleared :active");
    assert_eq!(
        save_translate(&host),
        idle_translate,
        "WM_KEYDOWN(VK_ESCAPE) + pump() must clear :active translate"
    );
    post_keyup(&host, VK_SPACE);
    host.pump().expect("canceled space up");
    assert_eq!(enabled_clicks.get(), 0, "Escape cancels Space activation");

    // 4. Space 按住期间 WM_KILLFOCUS + pump()：自动重绘清除 :active，且随后 WM_KEYUP 不激活。
    post_key(&host, VK_SPACE);
    host.pump().expect("space down before killfocus");
    assert_ne!(save_translate(&host), idle_translate);
    post_focus_lost(&host);
    host.pump()
        .expect("killfocus auto-repaints cleared :active");
    assert_eq!(
        save_translate(&host),
        idle_translate,
        "WM_KILLFOCUS + pump() must clear :active translate without manual render"
    );
    post_keyup(&host, VK_SPACE);
    host.pump().expect("space up after killfocus");
    assert_eq!(
        enabled_clicks.get(),
        0,
        "WM_KILLFOCUS cancels Space activation"
    );

    // 5. 完整 Space keydown -> keyup 激活 SaveAction 一次并恢复未按压态。
    post_key(&host, VK_SPACE);
    host.pump().expect("space down for activate");
    post_keyup(&host, VK_SPACE);
    host.pump().expect("space up activates SaveAction");
    assert_eq!(
        enabled_clicks.get(),
        1,
        "real Win32 WM_KEYDOWN + WM_KEYUP Space must activate shadcn::Button once"
    );
    assert_eq!(save_translate(&host), idle_translate);

    // 6. Tab 到 SoftDisabled 验证可聚焦但 Enter / Space 都不激活。
    post_key(&host, VK_TAB);
    host.pump().expect("tab to SoftDisabled");
    assert_eq!(
        host.presentation(MAIN).expect("snap").focus(),
        Some(soft_id),
        "Tab must reach focusable_when_disabled Button"
    );
    post_key(&host, VK_RETURN);
    post_key(&host, VK_SPACE);
    post_keyup(&host, VK_SPACE);
    host.pump().expect("enter/space blocked on SoftDisabled");
    assert_eq!(soft_clicks.get(), 0);

    // 7. Tab 到 PendingAction 验证可聚焦但 Enter / Space 都不激活。
    post_key(&host, VK_TAB);
    host.pump().expect("tab to PendingAction");
    assert_eq!(
        host.presentation(MAIN).expect("snap").focus(),
        Some(pending_id),
        "Tab must reach pending Button"
    );
    post_key(&host, VK_RETURN);
    post_key(&host, VK_SPACE);
    post_keyup(&host, VK_SPACE);
    host.pump().expect("enter/space blocked on PendingAction");
    assert_eq!(pending_clicks.get(), 0);

    post_close(&host);
    host.run().expect("close host");
}

#[test]
fn shadcn_display_primitives_publish_windows_uia_and_live_regions() {
    use zenui_shadcn::{
        Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, Badge, BadgeVariant,
        Button, Card, CardContent, CardHeader, CardTitle, Kbd, KbdGroup, Label, Skeleton, Spinner,
    };
    use zenui_style::vocabulary::Role;

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("Shadcn Display Smoke")
                    .sized(640, 420),
                |_| {
                    let label_ref = element_ref();
                    view! {
                        <view class="flex flex-col gap-3 p-4 bg-background">
                            <Card>
                                <CardHeader>
                                    <CardTitle>"Overview"</CardTitle>
                                </CardHeader>
                                <CardContent class="flex flex-row items-center gap-2">
                                    <Badge aria:label="StatusBadge" variant={BadgeVariant::Secondary}>"Ready"</Badge>
                                    <KbdGroup>
                                        <Kbd>"Ctrl"</Kbd>
                                        <Kbd>"K"</Kbd>
                                    </KbdGroup>
                                    <Skeleton class="h-4 w-24 animate-none" />
                                    <Spinner />
                                    <Spinner aria:label="HiddenDecorSpinner" aria:hidden={true} />
                                </CardContent>
                            </Card>
                            <Alert variant={AlertVariant::Destructive}>
                                <icon glyph={zenui_icons_lucide::CIRCLE_ALERT} />
                                <AlertTitle>"Connection lost"</AlertTitle>
                                <AlertDescription>"Retrying shortly."</AlertDescription>
                                <AlertAction>
                                    <Button aria:label="RetryAlert">"Retry"</Button>
                                </AlertAction>
                            </Alert>
                            <Label ref={label_ref}>"Workspace Name"</Label>
                            <text-input labelled-by={label_ref} />
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare display primitives window");
    runtime.show(MAIN).expect("show window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open hidden host");
    host.render().expect("render initial frame");

    let tree = host.accessibility_tree(MAIN).expect("published a11y tree");
    let alert = tree
        .iter()
        .find(|n| n.role() == Some(Role::Alert))
        .expect("Alert node in Windows UIA tree");
    assert_eq!(alert.control_type(), ControlType::Pane);
    assert_eq!(
        format!("{:?}", alert.live_region()),
        "Some(Assertive)",
        "shadcn Alert must project Assertive live region"
    );

    let spinner = tree.find_name("Loading").expect("Spinner status node");
    assert_eq!(spinner.control_type(), ControlType::StatusBar);
    assert_eq!(format!("{:?}", spinner.live_region()), "Some(Polite)");
    assert!(
        tree.find_name("HiddenDecorSpinner").is_none(),
        "aria:hidden Spinner must not enter Windows UIA tree"
    );
    assert!(
        tree.iter().all(|n| n.role() != Some(Role::Spacer)),
        "Skeleton must not enter Windows UIA tree"
    );

    assert_eq!(
        tree.find_name("Ctrl").expect("Ctrl Kbd").control_type(),
        ControlType::Text
    );
    assert_eq!(
        tree.find_name("K").expect("K Kbd").control_type(),
        ControlType::Text
    );
    assert_eq!(
        tree.find_name("Workspace Name")
            .filter(|n| n.control_type() == ControlType::Edit)
            .or_else(|| tree
                .iter()
                .find(|n| n.name() == "Workspace Name" && n.control_type() == ControlType::Edit))
            .expect("text-input named via shadcn Label")
            .control_type(),
        ControlType::Edit
    );
    assert_eq!(
        tree.find_name("RetryAlert")
            .expect("AlertAction button")
            .control_type(),
        ControlType::Button
    );

    post_close(&host);
    host.run().expect("close host");
}

#[test]
fn shadcn_batch2_primitives_publish_windows_uia_contracts() {
    use zenui_presentation::SnapshotOrientation;
    use zenui_shadcn::{
        AspectRatio, Avatar, AvatarFallback, AvatarImage, Button, ButtonGroup,
        ButtonGroupSeparator, ButtonGroupText, Empty, EmptyHeader, EmptyTitle, Item, ItemContent,
        ItemGroup, ItemTitle, Marker, MarkerContent, MarkerIcon, MarkerVariant, Progress,
        ProgressLabel, ProgressValue, Separator,
    };
    use zenui_style::vocabulary::Role;
    use zenui_ui::{AvatarLoadingStatus, ProgressReading, SeparatorOrientation};

    let info = zenui_render::ImageInfo::new(4, 4)
        .expect("valid image")
        .with_alpha(zenui_render::ImageAlphaMode::Straight);
    let asset = zenui_render::ImageAsset::from_pixels(info, [10u8, 120, 240, 255].repeat(16))
        .expect("asset");
    let images = zenui_render::ImageRegistry::new().with("uia-avatar", asset);

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("Shadcn Batch 2 Smoke")
                    .sized(640, 480),
                |_| {
                    let det_label = element_ref();
                    let indet_label = element_ref();
                    view! {
                        <view class="flex flex-col gap-3 p-4 bg-background">
                            <Progress labelled-by={det_label} value={42.0}>
                                <ProgressLabel ref={det_label} value={42.0}>"Upload Task"</ProgressLabel>
                                <ProgressValue value={42.0} />
                            </Progress>
                            <Progress labelled-by={indet_label} value={ProgressReading::indeterminate()}>
                                <ProgressLabel ref={indet_label} value={ProgressReading::indeterminate()}>"Pending Task"</ProgressLabel>
                                <ProgressValue value={ProgressReading::indeterminate()} />
                            </Progress>
                            <Separator orientation={SeparatorOrientation::Vertical} />
                            <Separator decorative={true} />
                            <Avatar status={AvatarLoadingStatus::Loaded}>
                                <AvatarImage src="uia-avatar" alt="Ada Portrait" status={AvatarLoadingStatus::Loaded} />
                                <AvatarFallback status={AvatarLoadingStatus::Loaded}>"AL"</AvatarFallback>
                            </Avatar>
                            <ButtonGroup aria:label="Action Bar">
                                <ButtonGroupText>"Env"</ButtonGroupText>
                                <Button>"Prod"</Button>
                                <ButtonGroupSeparator decorative={true} />
                                <Button>"Stage"</Button>
                            </ButtonGroup>
                            <ItemGroup aria:label="Deploy Items">
                                <Item>
                                    <ItemContent>
                                        <ItemTitle>"Release v2"</ItemTitle>
                                    </ItemContent>
                                </Item>
                            </ItemGroup>
                            <Marker variant={MarkerVariant::Separator}>
                                <MarkerIcon aria:label="DecorMarkerIcon"><icon glyph={zenui_icons_lucide::STAR} /></MarkerIcon>
                                <MarkerContent>"Changelog"</MarkerContent>
                            </Marker>
                            <Empty>
                                <EmptyHeader>
                                    <EmptyTitle>"Empty Workspace"</EmptyTitle>
                                </EmptyHeader>
                            </Empty>
                            <AspectRatio ratio={16.0 / 9.0} class="w-40" />
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare batch2 smoke window");
    runtime.show(MAIN).expect("show window");
    let mut host =
        Host::open(runtime, HostConfig::hidden().with_images(images)).expect("open hidden host");
    host.render().expect("render batch2 frame");

    let tree = host.accessibility_tree(MAIN).expect("published a11y tree");

    // Determinate ProgressBar with read-only RangeValue; ProgressValue hidden.
    let upload = tree
        .iter()
        .find(|n| n.name() == "Upload Task" && n.control_type() == ControlType::ProgressBar)
        .expect("determinate ProgressBar in Windows UIA");
    let range = upload.range_value().expect("determinate RangeValue");
    assert_eq!(range.value(), 42.0);
    assert!(range.read_only());
    assert!(tree.find_name("42%").is_none());

    // Indeterminate ProgressBar with no RangeValue.
    let pending = tree
        .iter()
        .find(|n| n.name() == "Pending Task" && n.control_type() == ControlType::ProgressBar)
        .expect("indeterminate ProgressBar in Windows UIA");
    assert_eq!(pending.range_value(), None);
    assert_eq!(pending.indeterminate(), Some(true));

    // Semantic vertical Separator published; decorative Separators skipped.
    let seps: Vec<_> = tree
        .iter()
        .filter(|n| n.control_type() == ControlType::Separator)
        .collect();
    assert_eq!(seps.len(), 1);
    assert_eq!(seps[0].orientation(), Some(SnapshotOrientation::Vertical));
    assert!(tree.iter().all(|n| n.role() != Some(Role::Spacer)));

    // Loaded AvatarImage exposed as Image; Fallback hidden.
    let avatar_img = tree.find_name("Ada Portrait").expect("AvatarImage in UIA");
    assert_eq!(avatar_img.control_type(), ControlType::Image);
    assert!(tree.find_name("AL").is_none());

    // ButtonGroup -> Group, ItemGroup -> List, MarkerIcon skipped.
    assert_eq!(
        tree.find_name("Action Bar")
            .expect("ButtonGroup")
            .control_type(),
        ControlType::Group
    );
    assert_eq!(
        tree.find_name("Deploy Items")
            .expect("ItemGroup")
            .control_type(),
        ControlType::List
    );
    assert!(tree.find_name("DecorMarkerIcon").is_none());

    post_close(&host);
    host.run().expect("close host");
}

#[test]
fn shadcn_batch3a_selection_toggle_slider_windows_uia_smoke() {
    use zenui_presentation::SnapshotOrientation;
    use zenui_shadcn::{
        Checkbox, RadioGroup, RadioGroupItem, Slider, Switch, SwitchSize, Toggle, ToggleGroup,
        ToggleGroupItem, ToggleGroupStyle, ToggleVariant,
    };
    use zenui_ui::{
        CheckboxValue, RadioGroupContext, SliderOrientation, ToggleGroupContext, ToggleGroupValue,
    };

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("Shadcn Batch 3A Smoke")
                    .sized(640, 480),
                |_| {
                    let radio_ctx = RadioGroupContext::new("pro");
                    let tg_ctx = ToggleGroupContext::new(ToggleGroupValue::single("bold"));
                    let tg_style = ToggleGroupStyle::new()
                        .variant(ToggleVariant::Outline)
                        .spacing(0);
                    view! {
                        <view class="flex flex-col gap-3 p-4 bg-background">
                            <Checkbox aria:label="UiaCbOff" checked={false} />
                            <Checkbox aria:label="UiaCbOn" checked={true} />
                            <Checkbox aria:label="UiaCbMixed" checked={CheckboxValue::indeterminate()} />
                            <Switch aria:label="UiaSwOn" size={SwitchSize::Default} checked={true} />
                            <Switch aria:label="UiaSwOff" size={SwitchSize::Sm} checked={false} />
                            <RadioGroup aria:label="UiaRadioGroup" context={radio_ctx}>
                                <view class="flex items-center gap-2" aria:label="UiaRadioRowFree">
                                    <RadioGroupItem context={radio_ctx} value="free" aria:label="UiaRadioFree" />
                                </view>
                                <view class="flex items-center gap-2" aria:label="UiaRadioRowPro">
                                    <RadioGroupItem context={radio_ctx} value="pro" aria:label="UiaRadioPro" />
                                </view>
                            </RadioGroup>
                            <Toggle aria:label="UiaToggleOn" pressed={true}>"Pin"</Toggle>
                            <Toggle
                                aria:label="UiaToggleSoftDisabled"
                                disabled={true}
                                focusable_when_disabled={true}
                            >
                                "Locked"
                            </Toggle>
                            <ToggleGroup aria:label="UiaToggleGroup" context={tg_ctx} style_config={tg_style}>
                                <ToggleGroupItem context={tg_ctx} value="bold" style_config={tg_style} aria:label="UiaTgBold">"B"</ToggleGroupItem>
                                <ToggleGroupItem context={tg_ctx} value="italic" style_config={tg_style} aria:label="UiaTgItalic">"I"</ToggleGroupItem>
                            </ToggleGroup>
                            <Slider
                                value={45.0}
                                min={0.0}
                                max={100.0}
                                step={5.0}
                                thumb_labels={vec![String::from("UiaSliderSingle")]}
                            />
                            <Slider
                                value={(20.0, 70.0)}
                                min={0.0}
                                max={100.0}
                                step={5.0}
                                min_steps_between_thumbs={2u32}
                                aria:label="UiaSliderRange"
                                thumb_labels={vec![
                                    String::from("UiaRangeLo"),
                                    String::from("UiaRangeHi"),
                                ]}
                            />
                            <Slider
                                value={30.0}
                                min={0.0}
                                max={100.0}
                                step={1.0}
                                read_only={true}
                                orientation={SliderOrientation::Vertical}
                                thumb_labels={vec![String::from("UiaSliderReadOnly")]}
                            />
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare batch3a smoke window");
    runtime.show(MAIN).expect("show window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open hidden host");
    host.render().expect("render batch3a frame");

    let tree = host.accessibility_tree(MAIN).expect("published a11y tree");

    // 1. Checkbox 3-state TogglePattern
    let cb_off = tree.find_name("UiaCbOff").expect("UiaCbOff");
    assert_eq!(cb_off.control_type(), ControlType::CheckBox);
    assert_eq!(cb_off.toggle_state(), Some(false));
    assert_eq!(cb_off.indeterminate(), Some(false));
    assert!(cb_off.focusable());

    let cb_on = tree.find_name("UiaCbOn").expect("UiaCbOn");
    assert_eq!(cb_on.toggle_state(), Some(true));

    let cb_mixed = tree.find_name("UiaCbMixed").expect("UiaCbMixed");
    assert_eq!(cb_mixed.toggle_state(), Some(false));
    assert_eq!(cb_mixed.indeterminate(), Some(true));

    // 2. Switch 2-state TogglePattern
    let sw_on = tree.find_name("UiaSwOn").expect("UiaSwOn");
    assert_eq!(sw_on.control_type(), ControlType::Button);
    assert_eq!(sw_on.toggle_state(), Some(true));
    assert!(sw_on.focusable());
    let sw_off = tree.find_name("UiaSwOff").expect("UiaSwOff");
    assert_eq!(sw_off.toggle_state(), Some(false));

    // 3. RadioGroup Selection + RadioButton SelectionItem WITHOUT spurious TogglePattern
    //    (even when wrapped inside intermediate layout `<view>` rows).
    let rg = tree.find_name("UiaRadioGroup").expect("UiaRadioGroup");
    assert_eq!(rg.control_type(), ControlType::Group);
    assert!(
        rg.is_selection_container(),
        "RadioGroup must expose Selection even when radios are wrapped in layout views"
    );
    assert!(
        !tree
            .find_name("UiaRadioRowFree")
            .expect("UiaRadioRowFree")
            .is_selection_container(),
        "layout wrapper row must not steal Selection container from RadioGroup"
    );
    assert!(
        !tree
            .find_name("UiaRadioRowPro")
            .expect("UiaRadioRowPro")
            .is_selection_container(),
        "layout wrapper row must not steal Selection container from RadioGroup"
    );
    assert_eq!(rg.multi_selectable(), None);
    let r_free = tree.find_name("UiaRadioFree").expect("UiaRadioFree");
    let r_pro = tree.find_name("UiaRadioPro").expect("UiaRadioPro");
    assert_eq!(r_free.control_type(), ControlType::RadioButton);
    assert_eq!(r_pro.control_type(), ControlType::RadioButton);
    assert!(r_pro.is_selection_item());
    assert_eq!(r_pro.selected(), Some(true));
    assert_eq!(r_free.selected(), Some(false));
    assert_eq!(
        r_pro.toggle_state(),
        None,
        "RadioButton must not falsely expose TogglePattern"
    );

    // 4. Toggle & ToggleGroup TogglePattern + soft-disabled discoverability
    let t_on = tree.find_name("UiaToggleOn").expect("UiaToggleOn");
    assert_eq!(t_on.control_type(), ControlType::Button);
    assert_eq!(t_on.toggle_state(), Some(true));
    let t_soft = tree
        .find_name("UiaToggleSoftDisabled")
        .expect("UiaToggleSoftDisabled");
    assert!(!t_soft.enabled());
    assert!(t_soft.focusable());
    assert_eq!(
        tree.find_name("UiaTgBold")
            .expect("UiaTgBold")
            .toggle_state(),
        Some(true)
    );
    assert_eq!(
        tree.find_name("UiaTgItalic")
            .expect("UiaTgItalic")
            .toggle_state(),
        Some(false)
    );

    // 5. Slider single, neighbor-bounded range (min_steps_between_thumbs=2), and vertical read-only
    let s_single = tree.find_name("UiaSliderSingle").expect("UiaSliderSingle");
    assert_eq!(s_single.control_type(), ControlType::Slider);
    let r_single = s_single.range_value().expect("single range");
    assert_eq!(
        (
            r_single.value(),
            r_single.min(),
            r_single.max(),
            r_single.step()
        ),
        (45.0, 0.0, 100.0, Some(5.0))
    );

    let s_lo = tree.find_name("UiaRangeLo").expect("UiaRangeLo");
    let s_hi = tree.find_name("UiaRangeHi").expect("UiaRangeHi");
    let r_lo = s_lo.range_value().expect("lo range");
    let r_hi = s_hi.range_value().expect("hi range");
    assert_eq!(
        (r_lo.value(), r_lo.min(), r_lo.max()),
        (20.0, 0.0, 60.0),
        "lower thumb UIA max respects neighbor - min_gap (70 - 10 = 60)"
    );
    assert_eq!(
        (r_hi.value(), r_hi.min(), r_hi.max()),
        (70.0, 30.0, 100.0),
        "upper thumb UIA min respects neighbor + min_gap (20 + 10 = 30)"
    );

    let s_ro = tree
        .find_name("UiaSliderReadOnly")
        .expect("UiaSliderReadOnly");
    assert_eq!(s_ro.orientation(), Some(SnapshotOrientation::Vertical));
    assert!(s_ro.focusable());
    assert!(s_ro.range_value().expect("ro range").read_only());

    post_close(&host);
    host.run().expect("close host");
}

#[test]
fn shadcn_batch3b_inputs_field_and_native_select_windows_uia_smoke() {
    use zenui_shadcn::{
        Field, FieldDescription, FieldError, FieldGroup, FieldLabel, Input, InputGroup,
        InputGroupAddon, InputGroupAddonAlign, InputGroupInput, InputGroupText, NativeSelect,
        NativeSelectOptGroup, NativeSelectOption, NativeSelectSize, Textarea,
    };
    use zenui_ui::NativeSelectContext;

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("Shadcn Batch 3B Smoke")
                    .sized(640, 520),
                |_| {
                    let sel_ctx = NativeSelectContext::builder("doing")
                        .aria_label("UiaNativeSelect")
                        .open(true)
                        .build();
                    let email_lbl = element_ref();
                    view! {
                        <view class="flex flex-col gap-3 p-4 bg-background">
                            <FieldGroup>
                                <Field invalid={true}>
                                    <FieldLabel ref={email_lbl}>"UiaEmailLabel"</FieldLabel>
                                    <Input
                                        aria:label="UiaEmailInput"
                                        labelled-by={email_lbl}
                                        value="bad@"
                                        required={true}
                                        invalid={true}
                                    />
                                    <FieldDescription>"Helper text"</FieldDescription>
                                    <FieldError aria:label="UiaFieldError" errors={vec!["Invalid domain"]} />
                                </Field>
                                <Input
                                    aria:label="UiaPasswordInput"
                                    value="secret"
                                    password={true}
                                />
                                <Textarea
                                    aria:label="UiaTextarea"
                                    value="Line 1\nLine 2"
                                    rows={3u16}
                                />
                                <InputGroup aria:label="UiaInputGroup">
                                    <InputGroupAddon align={InputGroupAddonAlign::InlineStart}>
                                        <InputGroupText>"https://"</InputGroupText>
                                    </InputGroupAddon>
                                    <InputGroupInput aria:label="UiaGroupInput" value="zenui.dev" />
                                </InputGroup>
                                <NativeSelect context={sel_ctx} size={NativeSelectSize::Default} class="w-48">
                                    <NativeSelectOption context={sel_ctx} value="todo" label="UiaOptTodo" />
                                    <NativeSelectOptGroup label="Active">
                                        <NativeSelectOption context={sel_ctx} value="doing" label="UiaOptDoing" />
                                    </NativeSelectOptGroup>
                                </NativeSelect>
                            </FieldGroup>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare batch3b smoke window");
    runtime.show(MAIN).expect("show window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open hidden host");
    host.render().expect("render batch3b frame");

    let tree = host.accessibility_tree(MAIN).expect("published a11y tree");

    // 1. Input: Edit + Value + Required + Invalid + Password
    let email = tree.find_name("UiaEmailInput").expect("UiaEmailInput");
    assert_eq!(email.control_type(), ControlType::Edit);
    assert_eq!(email.value(), Some("bad@"));
    assert!(email.required());
    assert_eq!(email.invalid(), Some(true));

    let pwd = tree
        .find_name("UiaPasswordInput")
        .expect("UiaPasswordInput");
    assert_eq!(pwd.control_type(), ControlType::Edit);
    assert!(pwd.is_password());

    // 2. Textarea: multiline Edit
    let area = tree.find_name("UiaTextarea").expect("UiaTextarea");
    assert_eq!(area.control_type(), ControlType::Edit);
    assert_eq!(area.value(), Some("Line 1\nLine 2"));

    // 3. InputGroup + inner control + FieldError alert
    let grp = tree.find_name("UiaInputGroup").expect("UiaInputGroup");
    assert_eq!(grp.control_type(), ControlType::Group);
    let grp_in = tree.find_name("UiaGroupInput").expect("UiaGroupInput");
    assert_eq!(grp_in.control_type(), ControlType::Edit);
    assert_eq!(grp_in.value(), Some("zenui.dev"));

    let alert = tree.find_name("UiaFieldError").expect("UiaFieldError");
    assert_eq!(alert.role(), Some(zenui_style::vocabulary::Role::Alert));

    // 4. NativeSelect: ComboBox + ExpandCollapse + Value + open SelectionItem options
    let sel = tree.find_name("UiaNativeSelect").expect("UiaNativeSelect");
    assert_eq!(sel.control_type(), ControlType::ComboBox);
    assert_eq!(sel.expanded(), Some(true));
    assert_eq!(sel.value(), Some("UiaOptDoing"));

    let opt_todo = tree
        .iter()
        .find(|n| n.control_type() == ControlType::ListItem && n.name() == "UiaOptTodo")
        .expect("UiaOptTodo option");
    let opt_doing = tree
        .iter()
        .find(|n| n.control_type() == ControlType::ListItem && n.name() == "UiaOptDoing")
        .expect("UiaOptDoing option");
    assert_eq!(opt_todo.selected(), Some(false));
    assert_eq!(opt_doing.selected(), Some(true));
    assert!(opt_todo.is_selection_item() && opt_doing.is_selection_item());

    post_close(&host);
    host.run().expect("close host");
}

#[test]
fn multiline_textarea_click_below_last_line_and_four_click_paragraph_cycle() {
    let text = "Ship Batch controls across soft wrapped line\nTail.";
    let total_len = text.chars().count();
    let para1_end = text.find('\n').expect("newline");

    let mut runtime = zenui::Runtime::new();
    // 隐藏 smoke 连续四次消息泵不依赖真实宿主机墙钟抖动，放宽时间窗口保持确定性。
    runtime.set_pointer_settings(zenui::PointerSettings::new(Duration::from_secs(30), 8.0));
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(360, 260), move |_| {
                let value = signal(String::from(text));
                view! {
                    <view style="width: 340px; padding: 12px">
                        <text-input
                            aria:label="bio"
                            multiline={true}
                            rows={5}
                            style="width: 200px; height: 150px; padding: 8px; font-size: 14px"
                            value={value}
                            on:input={move |next: String| value.set(next)}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare multiline smoke window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open multiline smoke host");
    host.render().expect("render multiline smoke");

    let snap = host.presentation(MAIN).expect("snap");
    let id = snap.find_label("bio").expect("bio").id();
    let (scale, box_r, p_right_half) = {
        let scene = host.scene(MAIN).expect("scene");
        let scale = scene.viewport().scale();
        let el = scene.node(id).expect("bio element");
        let box_r = el.rect();
        assert!(
            scene
                .caret_motion(id, 0, zenui_render::CaretMotion::Down)
                .is_some_and(|next| next < para1_end),
            "first paragraph must soft-wrap onto >= 2 visual lines"
        );
        let p_left = el.caret_at_value(3).expect("before p");
        let p_right = el.caret_at_value(4).expect("after p");
        let p_right_half = Point::new(
            p_left.x + (p_right.x - p_left.x) * 0.8,
            p_left.y + p_left.height * 0.5,
        );
        (scale, box_r, p_right_half)
    };

    // 1. 点击最末行下方的空白区域（水平位置对齐第 1 行右侧）：必须落到文档末尾而非跳回第 1 行。
    let below_last = Point::new(box_r.right() - 20.0, box_r.bottom() - 10.0);
    post_click(&host, below_last, scale);
    host.pump().expect("click below last line");
    assert_eq!(
        word_edit(&host, id),
        (total_len, Some((total_len, total_len))),
        "clicking blank space below last line must land at EOF"
    );

    // 2. 点击 `"Ship"` 末字母 `'p'` 的右半边：第 1 击落在 `'p'` 后，第 2 击精确选 `"Ship"`，
    //    第 3 击选中整个软换行段落，第 4 击循环回折叠单点光标。

    post_click(&host, p_right_half, scale);
    host.pump().expect("click 1 on right half of p");
    assert_eq!(word_edit(&host, id), (4, Some((4, 4))));

    post_click(&host, p_right_half, scale);
    host.pump().expect("click 2 selects Ship");
    assert_eq!(
        word_edit(&host, id),
        (4, Some((0, 4))),
        "double-click on right half of 'p' must select 'Ship', not 'Batch'"
    );

    post_click(&host, p_right_half, scale);
    host.pump()
        .expect("click 3 selects entire soft-wrapped paragraph");
    assert_eq!(
        word_edit(&host, id),
        (para1_end, Some((0, para1_end))),
        "triple-click must select entire soft-wrapped logical paragraph"
    );

    post_click(&host, p_right_half, scale);
    host.pump().expect("click 4 cycles back to caret");
    assert_eq!(
        word_edit(&host, id),
        (4, Some((4, 4))),
        "fourth rapid click must cycle back to single caret"
    );

    post_close(&host);
    host.run().expect("close multiline smoke host");
}

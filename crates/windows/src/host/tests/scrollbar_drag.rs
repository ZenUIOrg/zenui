//! 滚动条快速拖动管线、批处理调度、悬停/光标隔离、UIA 延后与 `WM_POINTER*` 协议回归测试。

use super::support::*;
use super::*;
use crate::host::window::{take_def_wndproc_messages, try_coalesce_message};
use windows::Win32::UI::WindowsAndMessaging::{
    PM_NOREMOVE, PeekMessageW, WM_MOUSEFIRST, WM_MOUSELAST, WM_NCPOINTERDOWN, WM_POINTERACTIVATE,
};

fn icons_like_card(index: usize) -> MountResult<MountPlan> {
    let label = format!("icon-card-{index}");
    let title = format!("icon-{index}");
    view! {
        <button
            aria:label={once(label)}
            class="flex flex-col items-center justify-center gap-1 rounded-md border p-3 cursor-pointer hover:bg-accent"
            style:width={once(px(140.0))}
            style:height={once(px(88.0))}
        >
            <icon glyph={zenui_icons_lucide::CHECK} class="size-6" />
            <text class="text-xs">{once(title)}</text>
        </button>
    }
}

#[component]
fn IconsLikePage(card_count: usize) -> MountResult<MountPlan> {
    let mut flat = Vec::with_capacity(card_count);
    for i in 0..card_count {
        let card = icons_like_card(i)?;
        flat.extend(card.into_nodes());
    }
    let grid = zenui_runtime::Children::from(move || Ok(MountPlan::new(flat)));
    view! {
        <view
            class="flex flex-col overflow-hidden"
            style:width={once(px(800.0))}
            style:height={once(px(560.0))}
        >
            <view class="h-12 shrink-0 border-b px-4 flex items-center">
                <text>"Gallery Icons Probe"</text>
            </view>
            <view
                aria:label="scroll-body"
                class="flex-1 min-h-0 overflow-y-auto p-4"
            >
                <view class="flex flex-row flex-wrap gap-3">
                    {grid}
                </view>
            </view>
        </view>
    }
}

/// 构造贴近长列表卡片网格的滚动宿主，卡片带 `hover:bg-accent cursor-pointer`。
/// 窗口尺寸 `800×560` 在任意桌面与 CI `1024×768` 虚拟分辨率下均不触发系统夹窄。
fn open_icons_like_scroll_host(card_count: usize) -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(800, 560),
                move |_| view! { <IconsLikePage card_count={card_count} /> },
            )?;
            Ok(())
        })
        .expect("declare icons-like scroll host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");
    host
}

fn find_scroll_body_bar(host: &Host) -> (NodeId, zenui_render::Scrollbar) {
    let snap = host.presentation(MAIN).expect("snapshot");
    let body = snap.find_label("scroll-body").expect("scroll-body").id();
    let scene = host.scene(MAIN).expect("scene");
    let bar = *scene
        .scrollbars()
        .iter()
        .find(|b| b.container() == Some(body) && b.axis() == ScrollAxis::Vertical)
        .expect("vertical scrollbar on scroll-body");
    (body, bar)
}

fn lparam_for(point: Point, scale: f32) -> LPARAM {
    LPARAM(
        (((point.y * scale).round() as i32 as u16 as isize) << 16)
            | ((point.x * scale).round() as i32 as u16 as isize),
    )
}

fn set_test_pointer_on_main(
    host: &mut Host,
    pointer_type: PointerType,
    physical: (i32, i32),
    buttons: PointerButtons,
    button: Option<MouseButton>,
) {
    host.windows
        .get_mut(MAIN)
        .expect("main window")
        .test_pointer = Some(TestPointer {
        pointer_type,
        primary: true,
        physical_x: physical.0,
        physical_y: physical.1,
        buttons,
        button,
        pressure: if buttons.is_empty() { 0.0 } else { 1.0 },
    });
}

fn send_win_msg(host: &mut Host, message: u32, wparam: WPARAM, lparam: LPARAM) {
    send_msg(
        host,
        MSG {
            message,
            wParam: wparam,
            lParam: lparam,
            ..Default::default()
        },
    );
}

fn send_raw_msg(host: &mut Host, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let _pointer = HostPointer::install(host as *mut Host);
    // 安全：SendMessageW 在调用线程同步进入窗口过程，调用期间不借用 host。
    unsafe { SendMessageW(hwnd, message, Some(wparam), Some(lparam)) }
}

#[test]
fn fast_scrollbar_drag_batch_skips_throwaway_rebuilds_and_isolates_hover_and_cursor() {
    let mut host = open_icons_like_scroll_host(220);
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5);

    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab, scale),
    );
    assert!(
        host.windows[MAIN].scrollbar_drag.is_some(),
        "thumb press must start scrollbar_drag"
    );

    // 1. 真实批内（in_message_batch = true）：32 条横向偏离到可悬停卡片上的快速拖动消息。
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    host.counters = RenderCounters::default();
    host.in_message_batch = true;
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        for step in 1..=32 {
            let y = (grab.y + (step as f32) * 10.0).min(bar.track().bottom() - 4.0);
            let lp = lparam_for(Point::new(300.0, y), scale);
            // 安全：SendMessageW 在调用线程同步进入窗口过程，调用期间不借用 host。
            unsafe {
                let _ = SendMessageW(hwnd, WM_MOUSEMOVE, Some(WPARAM(1)), Some(lp));
            }
        }
    }
    assert_eq!(
        host.counters.scene_builds, 0,
        "scrollbar drag batch must execute zero throwaway CPU scene rebuilds before presenting"
    );
    assert_eq!(
        host.counters.presents, 0,
        "batch must not present before leaving batch"
    );
    assert!(
        host.has_dirty_scrollbar_drag(),
        "dirty scrollbar drag must signal run_loop to break batch and present immediately"
    );
    assert!(
        host.windows[MAIN].hovered.is_none(),
        "hovered must remain None during batch drag over hoverable cards"
    );
    assert_eq!(
        host.windows[MAIN].cursor,
        zenui_render::Cursor::Default,
        "cursor must remain Default during batch drag over pointer cards"
    );

    // 批次末呈现：只执行一次单遍 build_scene，不触发 HoverConvergence 二遍重建。
    host.in_message_batch = false;
    host.repaint_changed_windows().expect("batch end present");
    assert_eq!(
        host.counters.scene_builds, 1,
        "batch-end present must build scene exactly once without HoverConvergence 2nd pass"
    );
    assert_eq!(host.counters.presents, 1);
    assert!(
        host.windows[MAIN]
            .container_offsets
            .get(&body)
            .copied()
            .unwrap_or(ScrollOffset::ZERO)
            .y()
            > 500,
        "drag batch must advance scroll offset to the latest dragged position"
    );
    assert!(host.windows[MAIN].hovered.is_none());
    assert_eq!(host.windows[MAIN].cursor, zenui_render::Cursor::Default);

    // 2. 逐帧 off-track 拖动：每次呈现严格对应单遍 build_scene，绝不回弹悬停或闪烁光标。
    host.counters = RenderCounters::default();
    for step in (20..32).rev() {
        let y = (grab.y + (step as f32) * 10.0).min(bar.track().bottom() - 4.0);
        send_win_msg(
            &mut host,
            WM_MOUSEMOVE,
            WPARAM(1),
            lparam_for(Point::new(300.0, y), scale),
        );
        assert!(
            host.windows[MAIN].hovered.is_none(),
            "hovered must stay None on every drag frame"
        );
        assert_eq!(
            host.windows[MAIN].cursor,
            zenui_render::Cursor::Default,
            "cursor must stay Default on every drag frame"
        );
    }
    assert_eq!(
        host.counters.scene_builds, host.counters.presents,
        "every presented drag frame must perform a single scene build"
    );
    assert!(host.counters.presents >= 1);

    // 3. 松开按键后立即恢复指针下方卡片的悬停与手型光标。
    let snap = host.presentation(MAIN).expect("snapshot");
    let visible_card_point = {
        let scene = host.scene(MAIN).expect("scene");
        let body_rect = scene.node(body).expect("body").rect();
        (0..220)
            .find_map(|i| {
                let id = snap.find_label(&format!("icon-card-{i}"))?.id();
                let rect = scene.node(id)?.rect();
                let center = Point::new(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                (center.y > body_rect.y + 8.0 && center.y < body_rect.bottom() - 8.0)
                    .then_some(center)
            })
            .expect("at least one visible card inside scrolled viewport")
    };
    send_win_msg(
        &mut host,
        WM_LBUTTONUP,
        WPARAM(0),
        lparam_for(visible_card_point, scale),
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
    assert!(
        host.windows[MAIN].hovered.is_some(),
        "releasing scrollbar drag over a card must restore hover"
    );
    assert_eq!(
        host.windows[MAIN].cursor,
        zenui_render::Cursor::Pointer,
        "releasing scrollbar drag over a pointer card must restore Pointer cursor"
    );
}

#[test]
fn run_loop_coalesces_scrollbar_drag_stream_and_presents_without_starvation() {
    let last_scroll_top = Rc::new(Cell::new(0.0_f32));
    let scrollend_count = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let last_scroll_top = Rc::clone(&last_scroll_top);
            let scrollend_count = Rc::clone(&scrollend_count);
            move |catalog| {
                let last_scroll_top = Rc::clone(&last_scroll_top);
                let scrollend_count = Rc::clone(&scrollend_count);
                catalog.window(WindowSpec::new(MAIN).primary().sized(800, 560), move |_| {
                    let last_scroll_top = Rc::clone(&last_scroll_top);
                    let scrollend_count = Rc::clone(&scrollend_count);
                    let mut flat = Vec::with_capacity(80);
                    for i in 0..80 {
                        let card = icons_like_card(i)?;
                        flat.extend(card.into_nodes());
                    }
                    let grid = zenui_runtime::Children::from(move || Ok(MountPlan::new(flat)));
                    view! {
                        <view
                            class="flex flex-col overflow-hidden"
                            style:width={once(px(800.0))}
                            style:height={once(px(560.0))}
                        >
                            <view
                                aria:label="scroll-body"
                                class="flex-1 min-h-0 overflow-y-auto p-4"
                                on:scroll={move |ev: &mut ScrollEvent| {
                                    last_scroll_top.set(ev.scroll_y());
                                }}
                                on:scrollend={move |_: &mut ScrollEvent| {
                                    scrollend_count.set(scrollend_count.get() + 1);
                                }}
                            >
                                <view class="flex flex-row flex-wrap gap-3">
                                    {grid}
                                </view>
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare run_loop scrollbar drag host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");
    let (body, bar) = find_scroll_body_bar(&host);
    let max_y = host
        .scene(MAIN)
        .expect("scene")
        .scroll_container(Some(body))
        .expect("scroll container")
        .max_offset()
        .y();
    assert!(
        max_y > 100,
        "test grid must overflow vertically (got {max_y})"
    );
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5);

    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab, scale),
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_some());

    // 连续投递 24 条 off-track WM_MOUSEMOVE + 抬起 + 关闭，走真实 run_loop 合并与呈现代价。
    host.counters = RenderCounters::default();
    for step in 1..=24 {
        let y = (grab.y + (step as f32) * 14.0).min(bar.track().bottom() - 4.0);
        post_window_message(
            &host,
            MAIN,
            WM_MOUSEMOVE,
            WPARAM(1),
            lparam_for(Point::new(300.0, y), scale),
        );
    }
    let end_y = (grab.y + 24.0 * 14.0).min(bar.track().bottom() - 4.0);
    post_window_message(
        &host,
        MAIN,
        WM_LBUTTONUP,
        WPARAM(0),
        lparam_for(Point::new(300.0, end_y), scale),
    );
    post_window_message(&host, MAIN, WM_CLOSE, WPARAM(0), LPARAM(0));

    let result = host.run();
    assert!(result.is_ok(), "run_loop must exit cleanly: {result:?}");
    assert!(
        last_scroll_top.get() >= (max_y as f32) * 0.5,
        "coalesced run_loop scrollbar drag must apply the dragged offset (got {}, max_y={max_y})",
        last_scroll_top.get()
    );
    assert_eq!(
        scrollend_count.get(),
        1,
        "releasing dragged scrollbar in run_loop must dispatch scrollend once"
    );
    // 24 条连续 WM_MOUSEMOVE 合并成 1 次派发 + 1 次单遍呈现，加上 WM_LBUTTONUP 最多再建 1-2 次，
    // 绝不出现 24+ 次无谓场景重建。
    assert!(
        host.counters.scene_builds <= 3,
        "24 coalesced WM_MOUSEMOVE + WM_LBUTTONUP must not trigger per-message scene rebuilds (got {})",
        host.counters.scene_builds
    );
    assert!(
        host.counters.presents >= 1,
        "coalesced scrollbar drag stream must present before closing"
    );
}

#[test]
fn wndproc_consumes_client_wm_pointer_without_mouse_promotion_and_preserves_pointer_activate() {
    let mut host = open_icons_like_scroll_host(8);
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let pt = Point::new(80.0, 80.0);
    let physical = ((pt.x * scale).round() as i32, (pt.y * scale).round() as i32);

    // 清空测试线程上可能残留的鼠标消息，避免干扰判定。
    let mut drain = MSG::default();
    // 安全：本线程队列只读/清理已入队消息，窗口由 Host 持有。
    while unsafe {
        PeekMessageW(
            &mut drain,
            Some(hwnd),
            WM_MOUSEFIRST,
            WM_MOUSELAST,
            PM_REMOVE,
        )
    }
    .as_bool()
    {}

    let client_messages = [
        (WM_POINTERENTER, WPARAM(1)),
        (WM_POINTERDOWN, WPARAM(1)),
        (WM_POINTERUPDATE, WPARAM(1)),
        (WM_POINTERWHEEL, WPARAM(((120u16 as usize) << 16) | 1)),
        (WM_POINTERHWHEEL, WPARAM(((120u16 as usize) << 16) | 1)),
        (WM_POINTERUP, WPARAM(1)),
        (WM_POINTERCAPTURECHANGED, WPARAM(1)),
        (WM_POINTERLEAVE, WPARAM(1)),
    ];

    set_test_pointer_on_main(
        &mut host,
        PointerType::Mouse,
        physical,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        let _ = take_def_wndproc_messages();
        for (message, wparam) in client_messages {
            // 安全：SendMessageW 在调用线程同步进入 wndproc，调用期间不借用 host。
            let lres =
                unsafe { SendMessageW(hwnd, message, Some(wparam), Some(lparam_for(pt, scale))) };
            assert_eq!(
                lres,
                LRESULT(0),
                "client WM_POINTER message {message:#x} must be consumed returning 0"
            );
        }
        let forwarded_client = take_def_wndproc_messages();
        let forwarded_pointer: Vec<u32> = forwarded_client
            .into_iter()
            .filter(|msg| client_messages.iter().any(|(m, _)| m == msg))
            .collect();
        assert!(
            forwarded_pointer.is_empty(),
            "client WM_POINTER* messages must NOT be forwarded to DefWindowProcW (got {forwarded_pointer:#x?})"
        );

        // `WM_POINTERACTIVATE` 与非客户区 `WM_NCPOINTERDOWN` 仍交由 `DefWindowProcW` 处理。
        // 安全：DefWindowProcW/SendMessageW 在调用线程同步运行，调用期间不借用 host。
        let expected_activate =
            unsafe { DefWindowProcW(hwnd, WM_POINTERACTIVATE, WPARAM(1), LPARAM(0)) };
        let activate =
            unsafe { SendMessageW(hwnd, WM_POINTERACTIVATE, Some(WPARAM(1)), Some(LPARAM(0))) };
        assert_eq!(
            activate, expected_activate,
            "WM_POINTERACTIVATE must remain delegated to DefWindowProcW"
        );
        // 安全：SendMessageW 在调用线程同步进入 wndproc，调用期间不借用 host。
        let _ = unsafe { SendMessageW(hwnd, WM_NCPOINTERDOWN, Some(WPARAM(1)), Some(LPARAM(0))) };
        let forwarded_system = take_def_wndproc_messages();
        assert!(
            forwarded_system.contains(&WM_POINTERACTIVATE)
                && forwarded_system.contains(&WM_NCPOINTERDOWN),
            "WM_POINTERACTIVATE and WM_NCPOINTERDOWN must still invoke DefWindowProcW (got {forwarded_system:#x?})"
        );
    }

    let mut promoted = MSG::default();
    // 安全：只预览本窗口的传统鼠标消息区间，验证消费 WM_POINTER* 后未升格出重复鼠标消息。
    let has_promoted_mouse = unsafe {
        PeekMessageW(
            &mut promoted,
            Some(hwnd),
            WM_MOUSEFIRST,
            WM_MOUSELAST,
            PM_NOREMOVE,
        )
    }
    .as_bool();
    assert!(
        !has_promoted_mouse,
        "consuming client WM_POINTER* must not promote legacy mouse messages (got {:#x})",
        promoted.message
    );
}

#[test]
fn try_coalesce_message_handles_pointer_wheel_and_pointer_update_guards() {
    let hwnd = HWND(0x1234 as *mut std::ffi::c_void);
    let make = |message: u32, wparam: usize, lparam: isize| MSG {
        hwnd,
        message,
        wParam: WPARAM(wparam),
        lParam: LPARAM(lparam),
        time: 10,
        pt: POINT { x: 100, y: 200 },
    };

    // 1. WM_POINTERWHEEL / WM_POINTERHWHEEL：同 pointer_id、同坐标、同符号累加 delta。
    for msg_id in [WM_POINTERWHEEL, WM_POINTERHWHEEL] {
        let mut pending = make(msg_id, ((120u16 as usize) << 16) | 7, 0x0020_0010);
        let same = make(msg_id, ((120u16 as usize) << 16) | 7, 0x0020_0010);
        assert!(try_coalesce_message(&mut pending, &same));
        assert_eq!(((pending.wParam.0 >> 16) as u16) as i16, 240);
        assert_eq!(pending.wParam.0 & 0xFFFF, 7);

        let diff_pointer = make(msg_id, ((120u16 as usize) << 16) | 8, 0x0020_0010);
        assert!(!try_coalesce_message(&mut pending, &diff_pointer));

        let diff_pos = make(msg_id, ((120u16 as usize) << 16) | 7, 0x0030_0010);
        assert!(!try_coalesce_message(&mut pending, &diff_pos));

        let opposite_sign = make(msg_id, (((-120i16) as u16 as usize) << 16) | 7, 0x0020_0010);
        assert!(!try_coalesce_message(&mut pending, &opposite_sign));

        let mut near_max = make(msg_id, ((32760u16 as usize) << 16) | 7, 0x0020_0010);
        let overflow = make(msg_id, ((120u16 as usize) << 16) | 7, 0x0020_0010);
        assert!(!try_coalesce_message(&mut near_max, &overflow));

        let mut neg = make(msg_id, (((-120i16) as u16 as usize) << 16) | 3, 0x0020_0010);
        let neg2 = make(msg_id, (((-60i16) as u16 as usize) << 16) | 3, 0x0020_0010);
        assert!(try_coalesce_message(&mut neg, &neg2));
        assert_eq!(((neg.wParam.0 >> 16) as u16) as i16, -180);
        assert_eq!(neg.wParam.0 & 0xFFFF, 3);
    }

    // 2. WM_POINTERUPDATE：稳定拖动标志合并；CANCELED 或按键/接触跃迁拒绝合并。
    let steady_flags = (0x2016usize << 16) | 1;
    let mut upd = make(WM_POINTERUPDATE, steady_flags, 0x0010_0010);
    let upd2 = make(WM_POINTERUPDATE, steady_flags, 0x0040_0010);
    assert!(try_coalesce_message(&mut upd, &upd2));
    assert_eq!(upd.lParam, LPARAM(0x0040_0010));

    let canceled = make(WM_POINTERUPDATE, (0x8000usize << 16) | 1, 0x0050_0010);
    assert!(!try_coalesce_message(&mut upd, &canceled));

    let button_transition = make(WM_POINTERUPDATE, (0x2036usize << 16) | 1, 0x0060_0010);
    assert!(!try_coalesce_message(&mut upd, &button_transition));

    let mut canceled_pending = canceled;
    assert!(!try_coalesce_message(&mut canceled_pending, &canceled));
}

#[test]
fn scrollbar_drag_defers_uia_publish_and_flushes_on_release_cancelmode_and_disable() {
    let mut host = open_icons_like_scroll_host(220);
    host.windows.get_mut(MAIN).expect("main").uia_active = true;
    host.render().expect("initial uia publish");
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5);

    let published_gen = |host: &Host| {
        host.windows[MAIN]
            .a11y_published_meta
            .borrow()
            .as_ref()
            .map(|(build_id, generation, enabled, _)| (*build_id, *generation, *enabled))
    };

    // 1. 拖动期间渲染提交跳过 UIA 发布；松开时在重绘之前就立即经 flush_deferred_accessibility 补发。
    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab, scale),
    );
    let before_drag_meta = published_gen(&host);
    let mid_pt = Point::new(300.0, grab.y + 60.0);
    send_win_msg(
        &mut host,
        WM_MOUSEMOVE,
        WPARAM(1),
        lparam_for(mid_pt, scale),
    );
    let off1 = host.windows[MAIN]
        .container_offsets
        .get(&body)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
        .y();
    assert!(off1 > 0, "first drag must advance offset");
    assert_eq!(
        published_gen(&host),
        before_drag_meta,
        "commit_scene must defer UIA publish while scrollbar_drag is active"
    );
    // 用 in_message_batch=true 抑制 handle_message 内的同步重绘，直接验证 end_scrollbar_drag 立即补发 UIA。
    host.in_message_batch = true;
    let _ = send_raw_msg(
        &mut host,
        WM_LBUTTONUP,
        WPARAM(0),
        lparam_for(mid_pt, scale),
    );
    host.in_message_batch = false;
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
    assert!(
        !host.windows[MAIN].release_capture,
        "WM_LBUTTONUP wndproc must drain release_capture"
    );
    let after_release_meta = published_gen(&host);
    assert_ne!(
        after_release_meta, before_drag_meta,
        "end_scrollbar_drag must flush the deferred UIA tree immediately before repaint"
    );
    host.repaint_changed_windows()
        .expect("repaint after release");

    // 2. WM_CANCELMODE 中止拖动时立即清状态、排空 release_capture 并在重绘前补发 UIA。
    let (_, bar2) = find_scroll_body_bar(&host);
    let grab2 = Point::new(
        bar2.thumb().x + bar2.thumb().width * 0.5,
        bar2.thumb().y + bar2.thumb().height * 0.5,
    );
    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab2, scale),
    );
    let before_cancel_meta = published_gen(&host);
    send_win_msg(
        &mut host,
        WM_MOUSEMOVE,
        WPARAM(1),
        lparam_for(Point::new(300.0, grab2.y + 60.0), scale),
    );
    let off2 = host.windows[MAIN]
        .container_offsets
        .get(&body)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
        .y();
    assert!(
        off2 > off1,
        "second drag must advance offset before WM_CANCELMODE"
    );
    assert_eq!(published_gen(&host), before_cancel_meta);

    // 先在无路由状态下释放 OS 捕获，确保 DefWindowProcW(WM_CANCELMODE) 不会经 WM_CAPTURECHANGED 掩盖本路径：
    // 只有 cancel_mode 与 WM_CANCELMODE 分支自身排空 release_capture、清零 pointer_buttons 才能通过断言。
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    host.without_routing(None, |_| {
        // 安全：释放测试线程的捕获以便独立验证无 OS 捕获下的 WM_CANCELMODE 收口。
        unsafe {
            let _ = ReleaseCapture();
        }
    });
    assert_ne!(
        // 安全：只读查询本线程当前捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "precondition: OS capture must not be held before sending WM_CANCELMODE"
    );
    host.in_message_batch = true;
    host.windows.get_mut(MAIN).expect("main").pointer_buttons =
        PointerButtons::new(true, false, false);
    let _ = send_raw_msg(&mut host, WM_CANCELMODE, WPARAM(0), LPARAM(0));
    host.in_message_batch = false;
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
    assert!(
        !host.windows[MAIN].release_capture,
        "WM_CANCELMODE must drain release_capture so the next press does not kill its own capture"
    );
    assert_eq!(
        host.windows[MAIN].pointer_buttons,
        PointerButtons::NONE,
        "WM_CANCELMODE must clear pointer_buttons even when OS capture is not held"
    );
    assert_ne!(
        published_gen(&host),
        before_cancel_meta,
        "WM_CANCELMODE must abort scrollbar_drag and flush deferred UIA immediately before repaint"
    );
    host.repaint_changed_windows()
        .expect("repaint after cancelmode");

    // 3. WM_CANCELMODE 之后立刻发起新拖动不被残留 release_capture 破坏；模态禁用窗口时按 enabled=false 补发 UIA。
    let (_, bar3) = find_scroll_body_bar(&host);
    let grab3 = Point::new(
        bar3.thumb().x + bar3.thumb().width * 0.5,
        bar3.thumb().y + bar3.thumb().height * 0.5,
    );
    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab3, scale),
    );
    assert!(
        host.windows[MAIN].scrollbar_drag.is_some(),
        "new scrollbar drag after WM_CANCELMODE must stay active"
    );
    send_win_msg(
        &mut host,
        WM_MOUSEMOVE,
        WPARAM(1),
        lparam_for(Point::new(300.0, grab3.y + 60.0), scale),
    );
    host.set_native_enabled(MAIN, false)
        .expect("disable window mid-drag");
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
    assert_eq!(
        published_gen(&host).map(|(_, _, enabled)| enabled),
        Some(false),
        "disabling a window mid-drag must flush deferred UIA with enabled=false"
    );
}

#[test]
fn scrollbar_drag_refreshes_input_scene_when_snapshot_or_env_changes_mid_drag() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(640, 480), move |_| {
                let tall = signal(false);
                view! {
                    <view
                        class="flex flex-col overflow-hidden"
                        style:width={once(px(640.0))}
                        style:height={once(px(480.0))}
                    >
                        <button
                            aria:label="expand"
                            class="h-8 shrink-0"
                            on:click={move || tall.set(true)}
                        >"Expand"</button>
                        <view
                            aria:label="scroll-body"
                            class="flex-1 min-h-0 overflow-y-auto"
                        >
                            <view
                                style:height={move || px(if tall.get() { 2400.0 } else { 1200.0 })}
                            >
                                <text>"content"</text>
                            </view>
                        </view>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare dynamic scroll height host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");

    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let grab = Point::new(
        bar.thumb().x + bar.thumb().width * 0.5,
        bar.thumb().y + bar.thumb().height * 0.5,
    );
    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab, scale),
    );
    let hwnd = host.hwnd(MAIN).expect("hwnd");

    // 1. 稳定拖动：批内不重建场景。
    host.counters = RenderCounters::default();
    host.in_message_batch = true;
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：SendMessageW 在调用线程同步进入窗口过程，调用期间不借用 host。
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(1)),
                Some(lparam_for(Point::new(200.0, grab.y + 40.0), scale)),
            );
        }
    }
    assert_eq!(host.counters.scene_builds, 0);

    // 2. 拖动中途外部推进 env_generation：下一次 WM_MOUSEMOVE 必须同步一次场景，
    // 随后重新对齐 drag_env_generation 恢复零重建快路径。
    {
        let win = host.windows.get_mut(MAIN).expect("main");
        win.env_generation = win.env_generation.wrapping_add(1);
    }
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：SendMessageW 在调用线程同步进入窗口过程，调用期间不借用 host。
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(1)),
                Some(lparam_for(Point::new(200.0, grab.y + 80.0), scale)),
            );
        }
    }
    assert_eq!(
        host.counters.scene_builds, 1,
        "external env_generation bump mid-drag must trigger one input scene refresh"
    );
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：SendMessageW 在调用线程同步进入窗口过程，调用期间不借用 host。
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(1)),
                Some(lparam_for(Point::new(200.0, grab.y + 120.0), scale)),
            );
        }
    }
    assert_eq!(
        host.counters.scene_builds, 1,
        "after re-syncing drag_env_generation, subsequent moves must skip input scene refresh again"
    );

    // 3. 拖动中途 DOM 内容高度变化（presentation_revision 前进）：下一次 WM_MOUSEMOVE 必须刷新场景拿到新 max_offset。
    let expand_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("expand")
        .expect("expand button")
        .id();
    host.runtime
        .dispatch_intent(Intent::click(expand_id))
        .expect("expand content mid-drag");
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        // 安全：SendMessageW 在调用线程同步进入窗口过程，调用期间不借用 host。
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_MOUSEMOVE,
                Some(WPARAM(1)),
                Some(lparam_for(Point::new(200.0, bar.track().bottom()), scale)),
            );
        }
    }
    host.in_message_batch = false;
    assert_eq!(
        host.counters.scene_builds, 2,
        "snapshot_revision change mid-drag must refresh input scene for updated track/max_offset"
    );
    let offset = host.windows[MAIN]
        .container_offsets
        .get(&body)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
        .y();
    assert!(
        offset > 1500,
        "drag must use the newly expanded 2400px content max_offset (got {offset})"
    );
}

#[test]
fn scrollbar_drag_does_not_trust_uncommitted_occluded_build_after_external_env_bump() {
    let mut host = open_icons_like_scroll_host(120);
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let grab = Point::new(
        bar.thumb().x + bar.thumb().width * 0.5,
        bar.thumb().y + bar.thumb().height * 0.5,
    );
    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab, scale),
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_some());

    // 外部产生可见滚动偏移与 env_generation 变化后，surface 返回 Occluded：
    // build_scene 运行产生非空 damage，但未进入 commit_scene。
    {
        let win = host.windows.get_mut(MAIN).expect("main");
        win.container_offsets
            .insert(body, ScrollOffset::new(0, 120));
        win.env_generation = win.env_generation.wrapping_add(1);
        win.paint_requested = true;
    }
    host.forced_surface_statuses
        .push_back(zenui_gpu::AcquireStatus::Occluded);
    host.with_window(MAIN, |h, w| h.render_cached(w))
        .expect("occluded render_cached");
    assert!(
        host.forced_surface_statuses.is_empty(),
        "occluded status must be consumed by render_snapshot (non-empty damage)"
    );

    // 未提交的构建不得推进 drag_env_generation：下一条批内 WM_MOUSEMOVE 仍必须刷新一次输入场景。
    host.counters = RenderCounters::default();
    host.in_message_batch = true;
    let _ = send_raw_msg(
        &mut host,
        WM_MOUSEMOVE,
        WPARAM(1),
        lparam_for(Point::new(200.0, grab.y + 40.0), scale),
    );
    assert_eq!(
        host.counters.scene_builds, 1,
        "uncommitted occluded build must not advance drag_env_generation or skip refresh_input_scene"
    );

    // 刷新并提交后，后续稳定移动恢复零重建快路径。
    let _ = send_raw_msg(
        &mut host,
        WM_MOUSEMOVE,
        WPARAM(1),
        lparam_for(Point::new(200.0, grab.y + 80.0), scale),
    );
    host.in_message_batch = false;
    assert_eq!(
        host.counters.scene_builds, 1,
        "once committed via refresh_input_scene, subsequent moves must skip rebuilds again"
    );
}

#[test]
fn scrollbar_drag_ends_cleanly_on_mouse_chord_pen_barrel_and_canceled_leave() {
    let content_downs = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let content_downs = Rc::clone(&content_downs);
            move |catalog| {
                let content_downs = Rc::clone(&content_downs);
                catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                    let content_downs = Rc::clone(&content_downs);
                    view! {
                        <view
                            class="flex flex-col overflow-hidden"
                            style:width={once(px(480.0))}
                            style:height={once(px(360.0))}
                        >
                            <button aria:label="focus-btn" class="h-10 shrink-0">"Focus"</button>
                            <view
                                aria:label="scroll-body"
                                class="flex-1 min-h-0 overflow-y-auto"
                                on:pointerdown={move |_: &mut PointerEvent| {
                                    content_downs.set(content_downs.get() + 1);
                                }}
                            >
                                <view style:height={once(px(1600.0))}>
                                    <text>"tall"</text>
                                </view>
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare chord test host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let grab = Point::new(
        bar.thumb().x + bar.thumb().width * 0.5,
        bar.thumb().y + bar.thumb().height * 0.5,
    );
    let grab_phys = (
        (grab.x * scale).round() as i32,
        (grab.y * scale).round() as i32,
    );

    // 1. 次键 / 侧键按在滚动条覆盖层上既不启动拖动也不穿透到底下内容。
    for btn in [MouseButton::Secondary, MouseButton::Other] {
        set_test_pointer_on_main(
            &mut host,
            PointerType::Mouse,
            grab_phys,
            PointerButtons::new(false, btn == MouseButton::Secondary, false),
            Some(btn),
        );
        send_win_msg(&mut host, WM_POINTERDOWN, WPARAM(1), LPARAM(0));
        assert!(host.windows[MAIN].scrollbar_drag.is_none());
        assert_eq!(
            content_downs.get(),
            0,
            "non-primary click over overlay scrollbar must not fall through to underlying content"
        );
    }

    // 2. 鼠标组合按键（EnableMouseInPointer）：LDown -> RDown -> LUp(WM_POINTERUPDATE !primary) -> RUp(WM_POINTERUP Secondary)。
    set_test_pointer_on_main(
        &mut host,
        PointerType::Mouse,
        grab_phys,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    send_win_msg(&mut host, WM_POINTERDOWN, WPARAM(1), LPARAM(0));
    assert!(host.windows[MAIN].scrollbar_drag.is_some());

    let step_pt = Point::new(200.0, grab.y + 40.0);
    let step_phys = (
        (step_pt.x * scale).round() as i32,
        (step_pt.y * scale).round() as i32,
    );
    set_test_pointer_on_main(
        &mut host,
        PointerType::Mouse,
        step_phys,
        PointerButtons::new(true, true, false),
        Some(MouseButton::Secondary),
    );
    send_win_msg(&mut host, WM_POINTERUPDATE, WPARAM(1), LPARAM(0));
    assert!(
        host.windows[MAIN].scrollbar_drag.is_some(),
        "adding secondary button while primary is still held must keep dragging"
    );
    let dragged_offset = host.windows[MAIN]
        .container_offsets
        .get(&body)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
        .y();
    assert!(dragged_offset > 0);

    // 松开左键同时仍按住右键：WM_POINTERUPDATE 携带 primary=false，立即结束拖动。
    set_test_pointer_on_main(
        &mut host,
        PointerType::Mouse,
        step_phys,
        PointerButtons::new(false, true, false),
        Some(MouseButton::Primary),
    );
    send_win_msg(&mut host, WM_POINTERUPDATE, WPARAM(1), LPARAM(0));
    assert!(
        host.windows[MAIN].scrollbar_drag.is_none(),
        "releasing primary mouse button during chorded WM_POINTERUPDATE must immediately end scrollbar drag"
    );
    // 随后松开最后一个按键（右键）：WM_POINTERUP 携带 Secondary 且 buttons=NONE，拖动保持结束态不滞留。
    set_test_pointer_on_main(
        &mut host,
        PointerType::Mouse,
        step_phys,
        PointerButtons::NONE,
        Some(MouseButton::Secondary),
    );
    send_win_msg(&mut host, WM_POINTERUP, WPARAM(1), LPARAM(0));
    assert!(host.windows[MAIN].scrollbar_drag.is_none());

    // 3. 笔侧键抬起（WM_POINTERUP 携带 Secondary 且 buttons=NONE）：仍必须正常结束拖动。
    let (_, bar2) = find_scroll_body_bar(&host);
    let grab2 = Point::new(
        bar2.thumb().x + bar2.thumb().width * 0.5,
        bar2.thumb().y + bar2.thumb().height * 0.5,
    );
    let grab2_phys = (
        (grab2.x * scale).round() as i32,
        (grab2.y * scale).round() as i32,
    );
    set_test_pointer_on_main(
        &mut host,
        PointerType::Pen,
        grab2_phys,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    send_win_msg(&mut host, WM_POINTERDOWN, WPARAM(7), LPARAM(0));
    assert!(host.windows[MAIN].scrollbar_drag.is_some());
    set_test_pointer_on_main(
        &mut host,
        PointerType::Pen,
        grab2_phys,
        PointerButtons::NONE,
        Some(MouseButton::Secondary),
    );
    send_win_msg(&mut host, WM_POINTERUP, WPARAM(7), LPARAM(0));
    assert!(
        host.windows[MAIN].scrollbar_drag.is_none(),
        "WM_POINTERUP on dragging pointer_id must always end scrollbar drag even when button is Secondary"
    );

    // 4. 带 POINTER_MESSAGE_FLAG_CANCELED 的 WM_POINTERLEAVE 中止活动拖动并清空指针与离开瞬态，
    // 即使先前已拖过可悬停按钮，重绘后也不得留下幽灵 :hover、残留按键或错误光标。
    set_test_pointer_on_main(
        &mut host,
        PointerType::Touch,
        grab2_phys,
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    send_win_msg(&mut host, WM_POINTERDOWN, WPARAM(9), LPARAM(0));
    assert!(host.windows[MAIN].scrollbar_drag.is_some());
    let hover_lp = public_label_center(&host, MAIN, "focus-btn");
    let hover_phys = crate::host::input::lparam_point(hover_lp);
    set_test_pointer_on_main(
        &mut host,
        PointerType::Touch,
        hover_phys,
        PointerButtons::new(true, false, false),
        None,
    );
    host.windows.get_mut(MAIN).expect("main").tracking_leave = true;
    send_win_msg(&mut host, WM_POINTERUPDATE, WPARAM(9), LPARAM(0));
    // 提前在无路由状态下释放 OS 捕获，防止 ReleaseCapture -> WM_CAPTURECHANGED -> capture_lost 掩盖本分支清理。
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    host.without_routing(None, |_| {
        // 安全：释放测试线程的捕获以便独立验证无 OS 捕获下的取消型 WM_POINTERLEAVE 收口。
        unsafe {
            let _ = ReleaseCapture();
        }
    });
    assert_ne!(
        // 安全：只读查询本线程当前捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "precondition: OS capture must not be held before canceled WM_POINTERLEAVE"
    );
    send_win_msg(
        &mut host,
        WM_POINTERLEAVE,
        WPARAM((0x8000usize << 16) | 9),
        LPARAM(0),
    );
    assert!(
        host.windows[MAIN].scrollbar_drag.is_none(),
        "canceled WM_POINTERLEAVE for dragging pointer_id must abort scrollbar drag"
    );
    assert!(
        !host.windows[MAIN].release_capture,
        "WM_POINTERLEAVE wndproc arm must drain release_capture"
    );
    assert!(
        host.windows[MAIN].pointer.is_none(),
        "canceled WM_POINTERLEAVE must clear window.pointer to prevent ghost hover"
    );
    assert_eq!(
        host.windows[MAIN].pointer_buttons,
        PointerButtons::NONE,
        "canceled WM_POINTERLEAVE must clear window.pointer_buttons"
    );
    assert!(
        !host.windows[MAIN].tracking_leave,
        "canceled WM_POINTERLEAVE must reset tracking_leave so future entry re-arms TME_LEAVE"
    );
    assert!(
        host.windows[MAIN].hovered.is_none(),
        "canceled WM_POINTERLEAVE must not restore ghost :hover after repaint"
    );
    assert_eq!(
        host.windows[MAIN].cursor,
        zenui_render::Cursor::Default,
        "canceled WM_POINTERLEAVE must keep cursor at Default"
    );
}

#[test]
fn scrollbar_drag_ignores_foreign_pointers_secondary_buttons_and_leave() {
    let leaves = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let leaves = Rc::clone(&leaves);
            move |catalog| {
                let leaves = Rc::clone(&leaves);
                catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                    let leaves = Rc::clone(&leaves);
                    view! {
                        <view
                            class="flex flex-col overflow-hidden"
                            style:width={once(px(480.0))}
                            style:height={once(px(360.0))}
                            on:pointerleave={move |_: &mut PointerEvent| {
                                leaves.set(leaves.get() + 1);
                            }}
                        >
                            <button aria:label="focus-btn" class="h-10 shrink-0">"Focus"</button>
                            <view
                                aria:label="scroll-body"
                                class="flex-1 min-h-0 overflow-y-auto"
                            >
                                <view style:height={once(px(1600.0))}>
                                    <text>"tall"</text>
                                </view>
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare multi-pointer scroll host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");

    // 1. 次键与侧键 WM_POINTERDOWN 不得抢占焦点（与鼠标回退路径一致）。
    let btn_lp = public_label_center(&host, MAIN, "focus-btn");
    let btn_phys = crate::host::input::lparam_point(btn_lp);
    for btn in [MouseButton::Secondary, MouseButton::Other] {
        set_test_pointer_on_main(
            &mut host,
            PointerType::Mouse,
            btn_phys,
            PointerButtons::new(false, btn == MouseButton::Secondary, false),
            Some(btn),
        );
        send_win_msg(&mut host, WM_POINTERDOWN, WPARAM(1), LPARAM(0));
        assert!(
            host.presentation(MAIN).expect("snap").focus().is_none(),
            "non-primary WM_POINTERDOWN ({btn:?}) must not move focus"
        );
        send_win_msg(&mut host, WM_POINTERUP, WPARAM(1), LPARAM(0));
    }

    // 2. 用 pointer_id = 1 主指针开始滚动条拖动。
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let grab = Point::new(
        bar.thumb().x + bar.thumb().width * 0.5,
        bar.thumb().y + bar.thumb().height * 0.5,
    );
    set_test_pointer_on_main(
        &mut host,
        PointerType::Touch,
        (
            (grab.x * scale).round() as i32,
            (grab.y * scale).round() as i32,
        ),
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    send_win_msg(&mut host, WM_POINTERDOWN, WPARAM(1), LPARAM(0));
    assert!(host.windows[MAIN].scrollbar_drag.is_some());

    // 用 pointer_id = 1 拖动一小段。
    let step1 = Point::new(200.0, grab.y + 40.0);
    set_test_pointer_on_main(
        &mut host,
        PointerType::Touch,
        (
            (step1.x * scale).round() as i32,
            (step1.y * scale).round() as i32,
        ),
        PointerButtons::new(true, false, false),
        None,
    );
    send_win_msg(&mut host, WM_POINTERUPDATE, WPARAM(1), LPARAM(0));
    let offset_after_p1 = host.windows[MAIN]
        .container_offsets
        .get(&body)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
        .y();
    assert!(offset_after_p1 > 0);

    // 3. 其它指针（pointer_id = 2）的 Down/Update/Up/CaptureChanged、传统鼠标右键与非取消 Leave 全部被隔离。
    let bottom = Point::new(200.0, bar.track().bottom());
    set_test_pointer_on_main(
        &mut host,
        PointerType::Touch,
        (
            (bottom.x * scale).round() as i32,
            (bottom.y * scale).round() as i32,
        ),
        PointerButtons::new(true, false, false),
        Some(MouseButton::Primary),
    );
    for msg in [
        WM_POINTERDOWN,
        WM_POINTERUPDATE,
        WM_POINTERUP,
        WM_POINTERCAPTURECHANGED,
    ] {
        send_win_msg(&mut host, msg, WPARAM(2), LPARAM(0));
    }
    send_win_msg(
        &mut host,
        WM_RBUTTONDOWN,
        WPARAM(0),
        lparam_for(bottom, scale),
    );
    send_win_msg(
        &mut host,
        WM_RBUTTONUP,
        WPARAM(0),
        lparam_for(bottom, scale),
    );
    send_win_msg(&mut host, WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
    send_win_msg(&mut host, WM_POINTERLEAVE, WPARAM(1), LPARAM(0));

    assert!(
        host.windows[MAIN].scrollbar_drag.is_some(),
        "foreign pointer, legacy secondary button, and non-canceled leave must not abort active scrollbar drag"
    );
    assert_eq!(
        host.windows[MAIN]
            .container_offsets
            .get(&body)
            .copied()
            .unwrap_or(ScrollOffset::ZERO)
            .y(),
        offset_after_p1,
        "foreign pointer updates must not hijack active scrollbar drag offset"
    );
    assert_eq!(
        leaves.get(),
        0,
        "leave messages during active scrollbar drag must not dispatch pointerleave to content"
    );

    // 4. 发起指针（pointer_id = 1）抬起正常结束拖动。
    set_test_pointer_on_main(
        &mut host,
        PointerType::Touch,
        (
            (step1.x * scale).round() as i32,
            (step1.y * scale).round() as i32,
        ),
        PointerButtons::NONE,
        Some(MouseButton::Primary),
    );
    send_win_msg(&mut host, WM_POINTERUP, WPARAM(1), LPARAM(0));
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
}

#[test]
fn scrollbar_drag_hide_mid_drag_clears_transients_without_leaking_scrollend_on_reshow() {
    let scrollend_count = Rc::new(Cell::new(0usize));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let scrollend_count = Rc::clone(&scrollend_count);
            move |catalog| {
                let scrollend_count = Rc::clone(&scrollend_count);
                catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                    let scrollend_count = Rc::clone(&scrollend_count);
                    view! {
                        <view
                            class="flex flex-col overflow-hidden"
                            style:width={once(px(480.0))}
                            style:height={once(px(360.0))}
                        >
                            <view
                                aria:label="scroll-body"
                                class="flex-1 min-h-0 overflow-y-auto"
                                on:scrollend={move |_: &mut ScrollEvent| {
                                    scrollend_count.set(scrollend_count.get() + 1);
                                }}
                            >
                                <view style:height={once(px(1600.0))}>
                                    <text>"tall"</text>
                                </view>
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare hide-mid-drag scroll host");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let grab = Point::new(
        bar.thumb().x + bar.thumb().width * 0.5,
        bar.thumb().y + bar.thumb().height * 0.5,
    );

    send_win_msg(
        &mut host,
        WM_LBUTTONDOWN,
        WPARAM(1),
        lparam_for(grab, scale),
    );
    send_win_msg(
        &mut host,
        WM_MOUSEMOVE,
        WPARAM(1),
        lparam_for(Point::new(200.0, grab.y + 60.0), scale),
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_some());
    assert!(
        host.windows[MAIN]
            .container_offsets
            .get(&body)
            .copied()
            .unwrap_or(ScrollOffset::ZERO)
            .y()
            > 0
    );

    // 拖动中途隐藏窗口：清空拖动瞬态、待派发滚动事件与无障碍树，不排入或触发 scrollend。
    host.hide(MAIN).expect("hide mid-drag");
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
    assert!(
        host.windows[MAIN].pending_scroll_events.is_empty(),
        "hiding mid-drag must not leave queued scrollend in pending_scroll_events"
    );
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "hiding mid-drag must clear accessibility publication instead of flushing"
    );
    assert_eq!(scrollend_count.get(), 0);

    // 重新显示窗口：首帧提交不得补发隐藏前残留的 scrollend。
    host.show(MAIN).expect("show after hide");
    host.render().expect("render after show");
    assert_eq!(
        scrollend_count.get(),
        0,
        "re-showing after hiding mid-drag must not spuriously emit scrollend"
    );
}

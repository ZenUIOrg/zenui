//! 滚动条快速拖动管线、批处理调度、悬停/光标隔离、UIA 延后与 `WM_POINTER*` 协议回归测试。

use super::support::*;
use super::*;
use crate::host::window::try_coalesce_message;
use windows::Win32::UI::WindowsAndMessaging::{
    PM_NOREMOVE, PeekMessageW, WM_MOUSEFIRST, WM_MOUSELAST, WM_POINTERACTIVATE,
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
            <icon name="check" class="size-6" />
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
            style:width={once(px(1280.0))}
            style:height={once(px(840.0))}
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
fn open_icons_like_scroll_host(card_count: usize) -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(1280, 840),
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

#[test]
fn fast_scrollbar_drag_batch_skips_throwaway_rebuilds_and_isolates_hover_and_cursor() {
    let mut host = open_icons_like_scroll_host(220);
    let (body, bar) = find_scroll_body_bar(&host);
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width * 0.5, thumb.y + thumb.height * 0.5);

    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: lparam_for(grab, scale),
            ..Default::default()
        },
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
            let y = (grab.y + (step as f32) * 14.0).min(bar.track().bottom() - 4.0);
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
        let y = (grab.y + (step as f32) * 14.0).min(bar.track().bottom() - 4.0);
        send_msg(
            &mut host,
            MSG {
                message: WM_MOUSEMOVE,
                wParam: WPARAM(1),
                lParam: lparam_for(Point::new(300.0, y), scale),
                ..Default::default()
            },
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
    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONUP,
            wParam: WPARAM(0),
            lParam: lparam_for(visible_card_point, scale),
            ..Default::default()
        },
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
                catalog.window(
                    WindowSpec::new(MAIN).primary().sized(1280, 840),
                    move |_| {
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
                                style:width={once(px(1280.0))}
                                style:height={once(px(840.0))}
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
                    },
                )?;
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

    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: lparam_for(grab, scale),
            ..Default::default()
        },
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_some());

    // 连续投递 24 条 off-track WM_MOUSEMOVE + 抬起 + 关闭，走真实 run_loop 合并与呈现代价。
    host.counters = RenderCounters::default();
    for step in 1..=24 {
        let y = (grab.y + (step as f32) * 16.0).min(bar.track().bottom() - 4.0);
        post_window_message(
            &host,
            MAIN,
            WM_MOUSEMOVE,
            WPARAM(1),
            lparam_for(Point::new(300.0, y), scale),
        );
    }
    let end_y = (grab.y + 24.0 * 16.0).min(bar.track().bottom() - 4.0);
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
        // `WM_POINTERACTIVATE` 仍交由 `DefWindowProcW` 仲裁窗口激活。
        // 安全：SendMessageW 在调用线程同步进入 wndproc，调用期间不借用 host。
        // 安全：DefWindowProcW/SendMessageW 在调用线程同步运行，调用期间不借用 host。
        let expected_activate =
            unsafe { DefWindowProcW(hwnd, WM_POINTERACTIVATE, WPARAM(1), LPARAM(0)) };
        let activate =
            unsafe { SendMessageW(hwnd, WM_POINTERACTIVATE, Some(WPARAM(1)), Some(LPARAM(0))) };
        assert_ne!(
            expected_activate,
            LRESULT(0),
            "DefWindowProcW for WM_POINTERACTIVATE must be distinguishable from consumed LRESULT(0)"
        );
        assert_eq!(
            activate, expected_activate,
            "WM_POINTERACTIVATE must remain delegated to DefWindowProcW"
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

    // 1. 拖动期间渲染提交跳过 UIA 发布，松开时立刻补发。
    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: lparam_for(grab, scale),
            ..Default::default()
        },
    );
    let before_drag_meta = published_gen(&host);
    let mid_pt = Point::new(300.0, grab.y + 80.0);
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEMOVE,
            wParam: WPARAM(1),
            lParam: lparam_for(mid_pt, scale),
            ..Default::default()
        },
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
    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONUP,
            wParam: WPARAM(0),
            lParam: lparam_for(mid_pt, scale),
            ..Default::default()
        },
    );
    let after_release_meta = published_gen(&host);
    assert_ne!(
        after_release_meta, before_drag_meta,
        "releasing scrollbar drag must flush the deferred UIA tree"
    );

    // 2. WM_CANCELMODE 中止拖动时立即清状态并补发 UIA。
    let (_, bar2) = find_scroll_body_bar(&host);
    let grab2 = Point::new(
        bar2.thumb().x + bar2.thumb().width * 0.5,
        bar2.thumb().y + bar2.thumb().height * 0.5,
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: lparam_for(grab2, scale),
            ..Default::default()
        },
    );
    let before_cancel_meta = published_gen(&host);
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEMOVE,
            wParam: WPARAM(1),
            lParam: lparam_for(Point::new(300.0, grab2.y + 80.0), scale),
            ..Default::default()
        },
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
    send_msg(
        &mut host,
        MSG {
            message: WM_CANCELMODE,
            ..Default::default()
        },
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
    assert_ne!(
        published_gen(&host),
        before_cancel_meta,
        "WM_CANCELMODE must abort scrollbar_drag and flush deferred UIA"
    );

    // 3. 模态禁用窗口（set_native_enabled(false)）中止拖动并按 enabled=false 补发 UIA。
    let (_, bar3) = find_scroll_body_bar(&host);
    let grab3 = Point::new(
        bar3.thumb().x + bar3.thumb().width * 0.5,
        bar3.thumb().y + bar3.thumb().height * 0.5,
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: lparam_for(grab3, scale),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEMOVE,
            wParam: WPARAM(1),
            lParam: lparam_for(Point::new(300.0, grab3.y + 60.0), scale),
            ..Default::default()
        },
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
    send_msg(
        &mut host,
        MSG {
            message: WM_LBUTTONDOWN,
            wParam: WPARAM(1),
            lParam: lparam_for(grab, scale),
            ..Default::default()
        },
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

    // 2. 拖动中途外部推进 env_generation（例如偏好/滚轮/程序化偏移）：下一次 WM_MOUSEMOVE 必须同步一次场景，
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

    // 1. 次键 WM_POINTERDOWN 不得抢占焦点（与鼠标回退路径一致）。
    let btn_lp = public_label_center(&host, MAIN, "focus-btn");
    let btn_phys = crate::host::input::lparam_point(btn_lp);
    set_test_pointer_on_main(
        &mut host,
        PointerType::Mouse,
        btn_phys,
        PointerButtons::new(false, true, false),
        Some(MouseButton::Secondary),
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERDOWN,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );
    assert!(
        host.presentation(MAIN).expect("snap").focus().is_none(),
        "secondary WM_POINTERDOWN must not move focus"
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERUP,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );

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
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERDOWN,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );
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
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERUPDATE,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );
    let offset_after_p1 = host.windows[MAIN]
        .container_offsets
        .get(&body)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
        .y();
    assert!(offset_after_p1 > 0);

    // 3. 其它指针（pointer_id = 2）的 Down/Update/Up/CaptureChanged、鼠标右键与 Leave 全部被隔离。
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
        send_msg(
            &mut host,
            MSG {
                message: msg,
                wParam: WPARAM(2),
                ..Default::default()
            },
        );
    }
    send_msg(
        &mut host,
        MSG {
            message: WM_RBUTTONDOWN,
            lParam: lparam_for(bottom, scale),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_RBUTTONUP,
            lParam: lparam_for(bottom, scale),
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSELEAVE,
            ..Default::default()
        },
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERLEAVE,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );

    assert!(
        host.windows[MAIN].scrollbar_drag.is_some(),
        "foreign pointer, secondary button, and leave must not abort active scrollbar drag"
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
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERUP,
            wParam: WPARAM(1),
            ..Default::default()
        },
    );
    assert!(host.windows[MAIN].scrollbar_drag.is_none());
}

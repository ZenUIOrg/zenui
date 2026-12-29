//! GPU 与呈现：device-loss 恢复、surface/resize/readback/present、场景构建、字体资产与 DPI 几何。

use zenui_gpu::RenderDevice;

use super::support::*;
use super::*;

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

fn assert_skipped_present_keeps_damage(status: zenui_gpu::AcquireStatus) {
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
    assert_skipped_present_keeps_damage(zenui_gpu::AcquireStatus::Timeout);
}

#[test]
fn an_occluded_present_keeps_the_scene_and_paint_pending() {
    assert_skipped_present_keeps_damage(zenui_gpu::AcquireStatus::Occluded);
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
        .push_back(zenui_gpu::AcquireStatus::DeviceLost);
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
        .push_back(zenui_gpu::AcquireStatus::Timeout);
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
        let rect = scene.elements()[0].rect();
        (
            Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
            scene.viewport().scale(),
        )
    };
    let x = (center.x * scale) as i32;
    let y = (center.y * scale) as i32;
    let lparam = LPARAM((x as isize & 0xffff) | ((y as isize & 0xffff) << 16));

    // 消息触发的重绘正好遇到遮挡：hover 请求保留到下一次绘制。
    host.forced_surface_statuses
        .push_back(zenui_gpu::AcquireStatus::Occluded);
    // `send_msg` 会跑两遍重绘：窗口过程内一次，返回后再一次。
    host.forced_surface_statuses
        .push_back(zenui_gpu::AcquireStatus::Occluded);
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
        !blinked(true, false, false, true),
        "no focused editable input hides the caret"
    );
    assert!(
        !blinked(true, true, true, true),
        "composition hides the caret"
    );
    assert!(
        !blinked(true, true, false, false),
        "a background window hides the caret instead of freezing it visible"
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

    host.device.notify_device_lost("simulated device loss");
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

    host.device.notify_device_lost("simulated device loss");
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
    host.device.notify_device_lost("simulated device loss");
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
    host.device.notify_device_lost("simulated device loss");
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
    let raw = host.device.adapter_info();
    assert!(!info.name.is_empty(), "the adapter has a name");
    assert_eq!(info.backend, "Dx12", "Windows host runs natively on Dx12");
    assert_eq!(&info, raw);
    assert_eq!(
        info.fallback, host.adapter_is_warp,
        "software fallback is observable"
    );
    assert_eq!(
        info.name.contains("Basic Render Driver"),
        info.fallback,
        "WARP Basic Render Driver must match the fallback flag"
    );
    let clock_mode: crate::CompositorClockMode = host.compositor_clock_mode();
    assert!(matches!(
        clock_mode,
        crate::CompositorClockMode::Win11CompositorClock
            | crate::CompositorClockMode::Win10DwmFlushThread
    ));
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

    host.device.notify_device_lost("simulated device loss");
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

    host.device.notify_device_lost("simulated device loss");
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

/// 与 renderer 测试共用的公有领域测试字体。
const TUFFY: &[u8] = zenui_test_support::TUFFY;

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

#[test]
fn an_unchanged_frame_skips_the_present() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let before = host.counters;
    host.render().expect("the idle frame");
    assert!(
        host.counters.scene_builds > before.scene_builds,
        "the scene is rebuilt from the cached snapshot"
    );
    assert_eq!(
        host.counters.presents, before.presents,
        "an unchanged frame rebuilds no records and presents nothing"
    );
    assert!(
        !host.windows.get(MAIN).expect("window").paint_requested,
        "the idle frame leaves no pending paint"
    );
}

#[test]
fn damage_marks_and_clears_the_system_update_region() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    assert!(
        !host.windows.get(MAIN).expect("window").paint_region,
        "a presented frame leaves no pending mark"
    );

    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.runtime
        .input("What needs to be done?", "A")
        .expect("type into the draft");
    // 被跳过的呈现保留 damage，并按 damage 标记系统更新区域。隐藏窗口
    // 不维护可读的系统更新区域，测试读取宿主交给 `InvalidateRect` 的矩形。
    host.forced_surface_statuses
        .push_back(zenui_gpu::AcquireStatus::Timeout);
    host.render().expect("a skipped present is not an error");
    let window = host.windows.get(MAIN).expect("window");
    let marked = window
        .last_paint_region
        .expect("the skipped frame marks the damage region");
    assert!(
        marked.right > marked.left && marked.bottom > marked.top,
        "the marked region is non-empty: {marked:?}"
    );
    let (width, height) = client_size(hwnd).expect("client size");
    assert!(
        marked.right - marked.left < width as i32 || marked.bottom - marked.top < height as i32,
        "a local edit does not mark the whole client: {marked:?}"
    );
    assert!(window.paint_region && window.paint_requested);

    // 重试成功呈现当前完整帧，并清除标记的区域。
    host.render().expect("the retry presents the pending frame");
    let window = host.windows.get(MAIN).expect("window");
    assert!(!window.paint_region, "a successful present clears the mark");
    assert!(!window.paint_requested);
}

#[test]
fn device_loss_rebuilds_image_textures_in_a_new_epoch() {
    let mut host = open_image_host();
    host.render().expect("render the image window");
    let before = host.renderer.image_texture_stats();
    assert_eq!(before.uploads(), 1, "the first frame uploads the image");
    assert_eq!(before.resident(), 1);
    let scene = host.scene(MAIN).expect("image scene");
    let rect = scene
        .elements()
        .iter()
        .find(|element| element.visual() == Visual::Image)
        .expect("image element")
        .rect();
    let center = (
        (rect.x + rect.width / 2.0) as u32,
        (rect.y + rect.height / 2.0) as u32,
    );
    let frame = host.read_frame(MAIN).expect("frame before the loss");
    assert_eq!(
        frame.pixel(center.0, center.1),
        Some([0, 0, 255, 255]),
        "the red image paints in BGRA"
    );

    host.surface_lost().expect("mark the loss");
    host.recover_device().expect("rebuild device and surfaces");
    host.render().expect("render after the rebuilt device");
    let after = host.renderer.image_texture_stats();
    assert_ne!(
        after.epoch(),
        before.epoch(),
        "the rebuilt renderer owns a new device epoch"
    );
    assert_eq!(
        after.uploads(),
        1,
        "the new epoch uploads its own texture attachment"
    );
    let frame = host.read_frame(MAIN).expect("frame after recovery");
    assert_eq!(
        frame.pixel(center.0, center.1),
        Some([0, 0, 255, 255]),
        "the image survives device recovery"
    );
}

#[test]
fn s07_host_persistent_target_tracks_generation_and_recovers_on_resize_and_loss() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("S07 Persistent")
                    .sized(320, 200),
                |_| {
                    view! {
                        <view class="p-[12px]">
                            <button
                                aria:label="hover-btn"
                                class="w-[100px] h-[32px] bg-[#2060c0] hover:bg-[#e03030]"
                            >"Hover"</button>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("first render");

    let g1 = host.windows[MAIN].persistent_target.generation();
    assert!(
        host.windows[MAIN].persistent_target.is_valid(),
        "first successful present commits persistent target"
    );
    assert!(g1 >= 1);

    // 纯绘制悬停复用持久目标，不递增 generation 且无未提交脏区。
    let lparam = label_center_lparam(&host, MAIN, "hover-btn");
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEMOVE,
            wParam: WPARAM(0),
            lParam: lparam,
            ..Default::default()
        },
    );
    host.render().expect("hover render");
    assert_eq!(
        host.windows[MAIN].persistent_target.generation(),
        g1,
        "hover partial encode reuses persistent target generation"
    );
    assert!(host.windows[MAIN].persistent_target.is_valid());
    assert!(!host.windows[MAIN].persistent_target.has_uncommitted_dirty());

    // Resize 必须递增 generation 并重建持久目标。
    host.resize(MAIN, 420, 260).expect("resize");
    let g2 = host.windows[MAIN].persistent_target.generation();
    assert!(
        g2 > g1 && host.windows[MAIN].persistent_target.is_valid(),
        "resize must advance persistent target generation"
    );

    // 设备丢失与恢复必须释放并重建持久目标，递增 generation 且正常读回帧。
    host.surface_lost().expect("mark loss");
    host.recover_device().expect("recover device");
    host.render().expect("render after recovery");
    let g3 = host.windows[MAIN].persistent_target.generation();
    assert!(
        g3 > g2 && host.windows[MAIN].persistent_target.is_valid(),
        "device recovery must rebuild persistent target with a new generation"
    );
    let frame = host.read_frame(MAIN).expect("readback after recovery");
    assert!(frame.width() > 0 && frame.height() > 0);
}

#[test]
fn dcomp_bucket_512_avoids_reconfigure_in_size_move_and_shrinks_on_exit() {
    let mut host = open_host();
    // 从精确小尺寸起步，确保首次拖拽增长必然触发一次 512px 分桶扩容。
    host.resize(MAIN, 320, 240).expect("initial exact resize");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let (init_cw, init_ch) = client_size(hwnd).expect("initial client size");
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let max_dim = host.device.capabilities().max_texture_dimension_2d;
    assert_eq!(
        (
            host.windows[MAIN].surface_config.width,
            host.windows[MAIN].surface_config.height,
        ),
        (init_cw, init_ch),
        "steady-state swapchain must match exact physical client size"
    );
    let palette_bg = host.scene(MAIN).expect("scene").palette().background;
    assert_eq!(
        host.windows[MAIN].backdrop_color,
        Some(palette_bg),
        "4x4 DComp backdrop must sync to initial scene palette background"
    );
    assert!(
        host.windows[MAIN].dcomp.is_some(),
        "host must own DCompWindowState for each window"
    );

    // 进入模态拖拽缩放：首次扩出初始尺寸时按 512px 桶一次性扩容，后续同桶内连续拖拽零重配。
    send_msg(
        &mut host,
        MSG {
            message: WM_ENTERSIZEMOVE,
            ..Default::default()
        },
    );
    assert!(host.windows[MAIN].in_size_move);
    host.counters.resize_reconfigures = 0;

    // 第一步拉大超过 init_cw/init_ch：必然触发恰好 1 次扩容到 bucket_512。
    host.resize(MAIN, 360, 270).expect("first bucket growth");
    let (cw1, ch1) = client_size(hwnd).expect("client size after first growth");
    assert!(cw1 > init_cw && ch1 > init_ch);
    assert_eq!(
        host.counters.resize_reconfigures, 1,
        "first drag growth beyond exact swapchain must trigger exactly one bucketed configure"
    );
    let bucket_w = host.windows[MAIN].surface_config.width;
    let bucket_h = host.windows[MAIN].surface_config.height;
    assert_eq!(bucket_w, crate::host::gpu::bucket_512(cw1, max_dim));
    assert_eq!(bucket_h, crate::host::gpu::bucket_512(ch1, max_dim));
    assert!(
        bucket_w > cw1 && bucket_h > ch1,
        "bucket must leave headroom"
    );

    // 桶内连续拖拽 5 步：严格留在当前桶内，0 次 surface.configure。
    for step in 1..=5 {
        let w = 360 + step * 16;
        let h = 270 + step * 8;
        host.resize(MAIN, w, h).expect("in-bucket drag resize");
        let (cw, ch) = client_size(hwnd).expect("client size");
        assert!(
            cw <= bucket_w && ch <= bucket_h,
            "step {step}: test step ({cw}x{ch}) must stay inside first bucket ({bucket_w}x{bucket_h})"
        );
        assert_eq!(
            host.counters.resize_reconfigures, 1,
            "step {step}: in-bucket drag must trigger zero surface.configure"
        );
        assert_eq!(
            host.windows[MAIN]
                .dcomp
                .as_ref()
                .expect("dcomp")
                .clipped_size(),
            (cw, ch),
            "step {step}: DComp rectangle clip must track exact physical client size"
        );
        assert!(
            !host.windows[MAIN].persistent_target.is_valid(),
            "step {step}: direct-to-bucket resize must not falsely validate PersistentTarget"
        );
    }

    // 跨越当前宽桶边界：恰好再触发 1 次扩容到下一个 512px 桶。
    let cross_logical_w = ((bucket_w as f32 / scale).ceil() as u32) + 32;
    host.resize(MAIN, cross_logical_w, 310)
        .expect("cross-bucket drag growth");
    let (cw_cross, _) = client_size(hwnd).expect("client size after cross-bucket growth");
    assert!(cw_cross > bucket_w);
    assert_eq!(
        host.counters.resize_reconfigures, 2,
        "crossing bucket ceiling must trigger exactly one more bucketed configure"
    );
    assert_eq!(
        host.windows[MAIN].surface_config.width,
        crate::host::gpu::bucket_512(cw_cross, max_dim)
    );

    // 退出模态缩放：一次性收缩回精确客户区尺寸，强制呈现到新交换链并恢复 PersistentTarget。
    host.counters.presents = 0;
    send_msg(
        &mut host,
        MSG {
            message: WM_EXITSIZEMOVE,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].in_size_move);
    assert_eq!(
        host.counters.resize_reconfigures, 3,
        "WM_EXITSIZEMOVE must perform one exact shrink configure"
    );
    assert_eq!(
        host.counters.presents, 1,
        "WM_EXITSIZEMOVE shrink must present to the freshly configured swapchain (never idle-skip blank surface)"
    );
    let (final_w, final_h) = client_size(hwnd).expect("final client size");
    assert_eq!(
        (
            host.windows[MAIN].surface_config.width,
            host.windows[MAIN].surface_config.height,
        ),
        (final_w, final_h),
        "WM_EXITSIZEMOVE must shrink bucketed swapchain back to exact client dimensions"
    );
    assert_eq!(
        host.windows[MAIN]
            .dcomp
            .as_ref()
            .expect("dcomp")
            .clipped_size(),
        (final_w, final_h)
    );
    assert!(
        host.windows[MAIN].persistent_target.is_valid(),
        "post-drag shrink frame must restore valid PersistentTarget for steady-state partial encode"
    );
}

#[test]
fn two_phase_resize_sets_swp_nocopybits_commits_once_and_dedupes_wm_size() {
    let mut host = open_host();
    host.render().expect("initial render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");

    // 1. WM_WINDOWPOSCHANGING：尺寸变化时自动附加 SWP_NOCOPYBITS，纯移动（SWP_NOSIZE）不附加。
    let mut wp_size = WINDOWPOS {
        hwnd,
        flags: SWP_NOMOVE | SWP_NOZORDER,
        ..Default::default()
    };
    send_msg(
        &mut host,
        MSG {
            message: WM_WINDOWPOSCHANGING,
            lParam: LPARAM((&mut wp_size as *mut WINDOWPOS) as isize),
            ..Default::default()
        },
    );
    assert!(
        wp_size.flags.contains(SWP_NOCOPYBITS),
        "WM_WINDOWPOSCHANGING without SWP_NOSIZE must add SWP_NOCOPYBITS"
    );

    let mut wp_move = WINDOWPOS {
        hwnd,
        flags: SWP_NOSIZE | SWP_NOZORDER,
        ..Default::default()
    };
    send_msg(
        &mut host,
        MSG {
            message: WM_WINDOWPOSCHANGING,
            lParam: LPARAM((&mut wp_move as *mut WINDOWPOS) as isize),
            ..Default::default()
        },
    );
    assert!(
        !wp_move.flags.contains(SWP_NOCOPYBITS),
        "move-only WM_WINDOWPOSCHANGING must not set SWP_NOCOPYBITS"
    );

    // 2. 两阶段预渲染 + 提交 + WM_SIZE 去重（仅对非 WARP 硬件适配器开启 Phase 1）。
    if !host.adapter_is_warp {
        let (cw, ch) = client_size(hwnd).expect("client size");
        // 模拟可见窗口并清除已呈现几何基线以触发 Phase 1。
        host.windows.get_mut(MAIN).expect("window").native.shown = true;
        host.windows
            .get_mut(MAIN)
            .expect("window")
            .last_presented_geom = None;
        host.counters.presents = 0;
        host.counters.two_phase_commits = 0;

        host.pre_render_resize(hwnd, cw, ch);
        assert!(
            host.windows[MAIN].staged_resize_frame.is_some(),
            "Phase 1 must stage a ready GPU frame before win32k commits titlebar"
        );
        assert_eq!(
            host.counters.presents, 0,
            "Phase 1 must not present before WM_WINDOWPOSCHANGED"
        );

        host.commit_staged_resize(hwnd);
        assert!(host.windows[MAIN].staged_resize_frame.is_none());
        assert_eq!(host.counters.two_phase_commits, 1);
        assert_eq!(host.counters.presents, 1);

        // 紧随其后的同尺寸 WM_SIZE 必须完全去重，不产生第二次 Present。
        host.handle_wm_size(hwnd);
        assert_eq!(
            host.counters.presents, 1,
            "WM_SIZE immediately following WM_WINDOWPOSCHANGED at identical (w, h, dpi) must dedupe"
        );

        // 若系统钩子改写尺寸导致实际客户区与暂存尺寸不符：不手动清空 last_presented_geom，
        // 验证 Phase 2 自身丢弃暂存帧并清理去重基线，使后续 WM_SIZE 必然按真实尺寸重绘。
        host.pre_render_resize(hwnd, cw + 17, ch + 9);
        assert!(host.windows[MAIN].staged_resize_frame.is_some());
        host.commit_staged_resize(hwnd);
        assert!(host.windows[MAIN].staged_resize_frame.is_none());
        assert_eq!(
            host.counters.presents, 1,
            "mismatched staged size must be discarded without presenting"
        );
        host.handle_wm_size(hwnd);
        assert_eq!(
            host.counters.presents, 2,
            "WM_SIZE must render the actual client size after staged mismatch without manual reset"
        );
        host.windows.get_mut(MAIN).expect("window").native.shown = false;
    }
}

#[test]
fn phase_one_stage_resize_syncs_windowed_for_row_windows_at_target_size() {
    let mut host = open_host();
    for index in 0..80 {
        host.runtime
            .input("What needs to be done?", &format!("Row {index}"))
            .expect("fill draft");
        host.runtime.submit("Add task").expect("add row");
    }
    host.resize(MAIN, 420, 220).expect("initial short render");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let (cw, ch_small) = client_size(hwnd).expect("small client size");
    let initial_mounted = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snap")
        .row_bands()[0]
        .mounted_rows();
    // 安全：`hwnd` 由本窗口持有。
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;

    // 保持 HWND 实际 `GetClientRect` 仍是较矮的 `(cw, ch_small)`（模拟 `WM_NCCALCSIZE` 尚未提交新尺寸），
    // 直接以更高的目标尺寸 `(cw, ch_small + 480)` 跑 Phase 1 预渲染：
    // 行窗口与第二遍场景必须按目标高度重建，而不是回退读取陈旧的 `GetClientRect`。
    let target_h = ch_small + 480;
    host.with_window(MAIN, |host, window| {
        host.stage_resize_frame(window, cw, target_h, dpi)
    })
    .expect("stage resize frame");
    let staged = host
        .windows
        .get_mut(MAIN)
        .expect("window")
        .staged_resize_frame
        .take()
        .expect("staged resize frame");
    let after_mounted = staged.snapshot.row_bands()[0].mounted_rows();
    assert!(
        after_mounted > initial_mounted,
        "taller Phase 1 target must expand windowed For mounted rows ({after_mounted} > {initial_mounted})"
    );
    let expected_logical_h = target_h as f32 / scale;
    assert!(
        (staged.scene.viewport().height() - expected_logical_h).abs() < 1.0,
        "second-pass scene after apply_row_windows must use target height {expected_logical_h}, not stale GetClientRect"
    );
}

#[test]
fn in_size_move_suppresses_hover_pass2_and_motion_timers_then_resumes_on_cancel_capture_or_focus_loss()
 {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("Spin Resize")
                    .sized(360, 240),
                |_| {
                    // 按钮靠右对齐：窗口拉宽时按钮向右移动并离开静止指针，
                    // 非拖拽模式必走两遍悬停收敛（Pass 1 旧 hover -> Pass 2 清 hover），
                    // 拖拽模式下被抑制为单遍构建。
                    view! {
                        <view class="flex flex-col p-[12px] bg-[#ffffff]">
                            <icon name="loader-2" class="w-[16px] h-[16px] animate-spin" />
                            <view class="flex justify-end w-full">
                                <button aria:label="hover-box" class="w-[80px] h-[32px] hover:bg-[#cccccc] bg-[#dddddd]">"Hit"</button>
                            </view>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    host.render().expect("initial render");
    assert!(
        host.windows[MAIN].is_motion_scheduled(),
        "animate-spin must schedule motion before drag"
    );

    // 1. 先在正常模式（非 in_size_move）验证悬停按钮被 resize 移走时确实会触发两遍构建。
    let btn_id = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snap")
        .find_label("hover-box")
        .expect("hover-box")
        .id();
    let btn_center = {
        let rect = host
            .scene(MAIN)
            .expect("scene")
            .node(btn_id)
            .expect("hover-box")
            .rect();
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };
    host.windows.get_mut(MAIN).expect("w").pointer = Some(btn_center);
    host.render().expect("establish hover on button");
    assert_eq!(
        host.windows[MAIN].hovered,
        Some(btn_id),
        "pointer over right-aligned button must establish hover on button"
    );

    host.counters.scene_builds = 0;
    host.resize(MAIN, 520, 240)
        .expect("non-drag resize shifts button away from pointer");
    assert!(
        host.counters.scene_builds >= 2,
        "outside in_size_move, resize shifting hovered button must run hover-convergence Pass 2 (got {})",
        host.counters.scene_builds
    );
    assert_ne!(
        host.windows[MAIN].hovered,
        Some(btn_id),
        "outside in_size_move, hover must converge off the button after it moves away"
    );

    // 2. 重新把指针移到按钮上，进入 WM_ENTERSIZEMOVE：暂停独立定时器，保留 motion_clock，
    //    且缩放不再触发两遍悬停试探（精确 1 次 scene_build）。
    let btn_center_2 = {
        let rect = host
            .scene(MAIN)
            .expect("scene")
            .node(btn_id)
            .expect("hover-box")
            .rect();
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };
    host.windows.get_mut(MAIN).expect("w").pointer = Some(btn_center_2);
    host.render().expect("re-establish hover on button");
    assert!(host.windows[MAIN].hovered.is_some());

    send_msg(
        &mut host,
        MSG {
            message: WM_ENTERSIZEMOVE,
            ..Default::default()
        },
    );
    assert!(
        !host.windows[MAIN].is_motion_scheduled(),
        "WM_ENTERSIZEMOVE must suppress standalone motion timers / VBlank"
    );
    assert!(
        host.windows[MAIN].motion_clock.is_some(),
        "motion_clock must remain armed so animations advance smoothly inside resize frames"
    );

    host.counters.scene_builds = 0;
    host.resize(MAIN, 680, 260).expect("drag resize");
    assert_eq!(
        host.counters.scene_builds, 1,
        "in_size_move must skip hover-convergence Pass 2 and build scene exactly once"
    );
    assert!(
        !host.windows[MAIN].is_motion_scheduled(),
        "resize frame during in_size_move must not re-arm standalone timer"
    );

    // 3. WM_CANCELMODE 退出模态缩放：收缩分桶并恢复动画调度。
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    send_msg(
        &mut host,
        MSG {
            message: WM_CANCELMODE,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].in_size_move);
    let (cw, ch) = client_size(hwnd).expect("client size");
    assert_eq!(
        (
            host.windows[MAIN].surface_config.width,
            host.windows[MAIN].surface_config.height,
        ),
        (cw, ch),
        "WM_CANCELMODE must shrink oversized bucket back to exact client size"
    );
    assert!(
        host.windows[MAIN].is_motion_scheduled(),
        "WM_CANCELMODE exiting size-move must re-arm motion scheduling for active animation"
    );

    // 4. WM_CAPTURECHANGED 提前结束拖拽：同样必须收缩分桶并重臂动效节拍。
    send_msg(
        &mut host,
        MSG {
            message: WM_ENTERSIZEMOVE,
            ..Default::default()
        },
    );
    host.resize(MAIN, 740, 280).expect("grow bucket");
    let (cw2, ch2) = client_size(hwnd).expect("client size");
    assert!(host.windows[MAIN].surface_config.width > cw2);
    send_msg(
        &mut host,
        MSG {
            message: WM_CAPTURECHANGED,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].in_size_move);
    assert_eq!(
        (
            host.windows[MAIN].surface_config.width,
            host.windows[MAIN].surface_config.height,
        ),
        (cw2, ch2),
        "WM_CAPTURECHANGED must shrink oversized bucket back to exact client size"
    );
    assert!(
        host.windows[MAIN].is_motion_scheduled(),
        "WM_CAPTURECHANGED exiting size-move must re-arm motion scheduling"
    );

    // 5. WM_KILLFOCUS 提前结束拖拽：同样必须收缩分桶并重臂动效节拍。
    send_msg(
        &mut host,
        MSG {
            message: WM_ENTERSIZEMOVE,
            ..Default::default()
        },
    );
    host.resize(MAIN, 800, 300).expect("grow bucket again");
    let (cw3, ch3) = client_size(hwnd).expect("client size");
    assert!(host.windows[MAIN].surface_config.width > cw3);
    send_msg(
        &mut host,
        MSG {
            message: WM_KILLFOCUS,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].in_size_move);
    assert_eq!(
        (
            host.windows[MAIN].surface_config.width,
            host.windows[MAIN].surface_config.height,
        ),
        (cw3, ch3),
        "WM_KILLFOCUS must shrink oversized bucket back to exact client size"
    );
    assert!(
        host.windows[MAIN].is_motion_scheduled(),
        "WM_KILLFOCUS exiting size-move must re-arm motion scheduling"
    );
}

#[test]
fn device_loss_rebuilds_dcomp_visual_tree_backdrop_and_fence_without_collision() {
    let mut host = open_host();
    host.render().expect("render before loss");
    assert!(host.windows[MAIN].dcomp.is_some());
    assert!(host.windows[MAIN].backdrop_surface.is_some());
    assert!(
        host.device
            .signal_and_wait_fence(1_000)
            .expect("dx12 fence before loss"),
        "native DX12 device must support bounded queue fence waits"
    );

    host.surface_lost().expect("mark loss");
    host.recover_device().expect("recover device");
    host.render().expect("render after loss");

    assert!(host.windows[MAIN].dcomp.is_some());
    assert!(host.windows[MAIN].backdrop_surface.is_some());
    assert!(
        host.device
            .signal_and_wait_fence(1_000)
            .expect("dx12 fence after recovery"),
        "device recovery must restore queue fence waits on the new DX12 device"
    );
    assert_eq!(
        host.windows[MAIN].backdrop_color,
        Some(host.scene(MAIN).expect("scene").palette().background)
    );

    // 恢复后的缩放仍须正确更新 DComp Clip 并读回非零帧。
    host.resize(MAIN, 480, 320).expect("resize after recovery");
    let hwnd = host.hwnd(MAIN).expect("hwnd");
    let (cw, ch) = client_size(hwnd).expect("client size");
    assert_eq!(
        host.windows[MAIN]
            .dcomp
            .as_ref()
            .expect("dcomp")
            .clipped_size(),
        (cw, ch)
    );
    let frame = host.read_frame(MAIN).expect("readback");
    assert_eq!((frame.width(), frame.height()), (cw, ch));
}

#[test]
fn deferred_present_keeps_paint_awaiting_present_and_retries_cleanly() {
    let mut host = open_host();
    host.render().expect("initial render");
    let baseline_presents = host.counters.presents;
    let baseline_geom = host.windows[MAIN].last_presented_geom;

    // 1. 常规脏帧遭遇 `PresentOutcome::Deferred`：不得提交 paint/几何基线或递增 presents，
    //    且表面保留 `uncommitted_dirty` 以防 idle-skip 吞掉后续重试。
    host.windows
        .get_mut(MAIN)
        .expect("main")
        .surface_needs_present = true;
    host.forced_present_outcomes
        .push_back(zenui_dx12::PresentOutcome::Deferred);
    host.render().expect("deferred render returns Ok");
    assert_eq!(
        host.counters.presents, baseline_presents,
        "deferred present must not increment counters.presents"
    );
    assert!(
        host.windows[MAIN].surface_needs_present,
        "deferred present must preserve surface_needs_present"
    );
    assert!(
        host.windows[MAIN].paint_requested,
        "deferred present must keep paint_requested armed for retry"
    );
    assert_eq!(
        host.windows[MAIN].last_presented_geom, baseline_geom,
        "deferred present must not advance last_presented_geom"
    );
    assert!(
        !host.windows[MAIN]
            .surface
            .as_ref()
            .expect("surface")
            .damage_tracker()
            .uncommitted_dirty()
            .is_empty(),
        "deferred present must record uncommitted_dirty on the surface tracker"
    );

    // 即使 `surface_needs_present` 与 `paint_region` 被清掉，仅凭表面未提交脏区也必须阻断 idle-skip 并重呈。
    let win = host.windows.get_mut(MAIN).expect("main");
    win.surface_needs_present = false;
    win.paint_region = false;
    host.render().expect("retry render succeeds");
    assert_eq!(
        host.counters.presents,
        baseline_presents + 1,
        "retry render must complete the real present"
    );
    assert!(
        host.windows[MAIN]
            .surface
            .as_ref()
            .expect("surface")
            .damage_tracker()
            .uncommitted_dirty()
            .is_empty(),
        "real present must clear uncommitted_dirty"
    );

    // 2. `LossPhase::AwaitingPresent` 下遭遇 `PresentOutcome::Deferred`：不得提前证明恢复完成。
    host.surface_lost().expect("mark loss");
    host.loss_phase = LossPhase::AwaitingPresent;
    host.loss_epoch = host.loss.epoch();
    host.recovery_attempts = 1;
    host.presented_since_rebuild = false;
    host.forced_present_outcomes
        .push_back(zenui_dx12::PresentOutcome::Deferred);
    host.render().expect("deferred proving present");
    assert_eq!(
        host.loss_phase,
        LossPhase::AwaitingPresent,
        "deferred present must NOT clear LossPhase::AwaitingPresent"
    );
    assert_eq!(
        host.recovery_attempts, 1,
        "deferred present must NOT reset recovery_attempts"
    );
    assert!(
        !host.presented_since_rebuild,
        "deferred present must NOT mark presented_since_rebuild"
    );

    host.render().expect("subsequent proving present succeeds");
    assert_eq!(
        host.loss_phase,
        LossPhase::Clear,
        "real proving present must clear LossPhase::AwaitingPresent"
    );
    assert_eq!(host.recovery_attempts, 0);
    assert!(host.presented_since_rebuild);
}

#[test]
fn resize_device_lost_recovers_via_adr0017_instead_of_fatal_surface_error() {
    let mut host = open_host();
    host.render().expect("initial render");
    let gen_before = host.device_generation;

    // 1. 直接验证 `ensure_surface_for_size` 在 `configure` 遭遇 `GpuError::DeviceLost` 时
    //    返回 `Ok(false)` 并转入 `LossPhase::Pending`，而不是返回致命 `Err(HostError::Surface)`。
    let (cur_w, cur_h) = client_size(host.windows[MAIN].hwnd()).expect("client size");
    host.device
        .notify_device_lost("synthetic resize configure device loss");
    let mut win = host.windows.remove(MAIN).expect("main");
    let ready = host
        .ensure_surface_for_size(&mut win, cur_w.saturating_add(64), cur_h.saturating_add(32))
        .expect("ensure_surface_for_size must return Ok(false) on DeviceLost, not fatal Err");
    assert!(!ready, "DeviceLost during configure must report not ready");
    assert!(win.paint_requested);
    assert_eq!(host.loss_phase, LossPhase::Pending);
    // 同理在 `surface == None` 且 `!can_create_surface()` 挂起恢复期间也返回 `Ok(false)` 而非致命错误。
    win.surface = None;
    let ready_pending = host
        .ensure_surface_for_size(&mut win, cur_w, cur_h)
        .expect("ensure_surface_for_size during pending loss must return Ok(false)");
    assert!(!ready_pending);
    host.windows.insert(MAIN, win);

    // 2. 端到端通过 `Host::resize`（内部走 `with_window` -> `recover_device()`）自动恢复并完成新尺寸呈现。
    host.resize(MAIN, 520, 340)
        .expect("resize must recover from DeviceLost via ADR-0017 instead of aborting");
    assert_eq!(host.device_generation, gen_before + 1);
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(host.windows[MAIN].surface.is_some());
    let (new_w, new_h) = client_size(host.windows[MAIN].hwnd()).expect("resized client size");
    let frame = host
        .read_frame(MAIN)
        .expect("readback after resize recovery");
    assert_eq!((frame.width(), frame.height()), (new_w, new_h));
}

#[test]
fn add_window_device_loss_drives_recovery_and_latches_at_attempt_limit() {
    // 1. 零窗口 `AwaitingPresent` 重开直接命中 `create_window_surfaces -> DeviceLost`：
    //    `add_window` 必须释放未入表资源、立即驱动 `recover_device()` 并在新设备上重试建窗成功。
    let mut host = open_host();
    host.close(MAIN).expect("close MAIN");
    assert!(host.windows.is_empty());
    let gen0 = host.device_generation;
    host.device
        .notify_device_lost("synthetic zero-window add_window loss");
    host.loss_phase = LossPhase::AwaitingPresent;
    host.loss_epoch = host.loss.epoch();
    assert!(
        host.can_create_surface(),
        "pre-check must be bypassed so create_window_surfaces hits DeviceLost directly"
    );
    host.show(MAIN)
        .expect("reopening MAIN after add_window DeviceLost must recover and succeed");
    assert_eq!(host.device_generation, gen0 + 1);
    assert_eq!(host.loss_phase, LossPhase::Clear);
    assert!(host.hwnd(MAIN).is_some());
    assert!(host.windows[MAIN].surface.is_some());

    // 2. 多窗口宿主在现有窗口干净无脏区时打开第二窗口命中 `create_window_surfaces -> DeviceLost`：
    //    同样必须立即恢复并创建第二窗口，不得将 `LossPhase::Pending` 滞留在空闲循环中。
    let mut two = open_two_window_host();
    two.close("second").expect("close second");
    two.render().expect("keep MAIN clean");
    let gen_two = two.device_generation;
    two.device
        .notify_device_lost("synthetic multi-window add_window loss");
    two.loss_phase = LossPhase::AwaitingPresent;
    two.loss_epoch = two.loss.epoch();
    two.show("second")
        .expect("opening second window after add_window DeviceLost must recover");
    assert_eq!(two.device_generation, gen_two + 1);
    assert_eq!(two.loss_phase, LossPhase::Clear);
    assert!(two.hwnd("second").is_some());
    assert!(two.windows["second"].surface.is_some());

    // 3. 处于同一丢失序号的 `LossPhase::AwaitingPresent` 时，重复投递当前代际 `DEVICE_LOSS`
    //    不得误触发二次重建或消耗恢复配额。
    host.close(MAIN)
        .expect("close MAIN for awaiting-present check");
    host.surface_lost().expect("mark loss for awaiting-present");
    host.recover_device()
        .expect("zero-window rebuild enters AwaitingPresent");
    assert_eq!(host.loss_phase, LossPhase::AwaitingPresent);
    let gen_await = host.device_generation;
    let attempts_await = host.recovery_attempts;
    host.handle_device_loss(WPARAM(gen_await as usize));
    assert_eq!(host.device_generation, gen_await);
    assert_eq!(host.recovery_attempts, attempts_await);
    assert_eq!(host.loss_phase, LossPhase::AwaitingPresent);
    assert!(host.latched_loss.is_none());

    // 4. 达到 `MAX_RECOVERY_ATTEMPTS` 上限时，`add_window` 必须锁存 `HostError::DeviceLost`
    //    而绝不静默返回 `Ok` 且遗留 `hwnd == None`。
    host.device
        .notify_device_lost("synthetic exhausted add_window loss");
    host.loss_phase = LossPhase::AwaitingPresent;
    host.loss_epoch = host.loss.epoch();
    host.recovery_attempts = MAX_RECOVERY_ATTEMPTS;
    let err = host
        .show(MAIN)
        .expect_err("exhausted attempts during add_window must latch HostError::DeviceLost");
    assert!(matches!(err, HostError::DeviceLost(_)));
    assert!(host.latched_loss.is_some());

    // 5. 多窗口宿主下即使已有窗口 `MAIN` 每次恢复都能完成证明呈现并清零 `recovery_attempts`，
    //    `add_window` 反复遭遇 `SurfaceInitError::DeviceLost` 也必须严格在 `MAX_RECOVERY_ATTEMPTS`
    //    次重建后终止并锁存 `HostError::DeviceLost`，绝不陷入同步无限循环。
    two.close("second").expect("close second for storm test");
    two.render().expect("keep MAIN presentable");
    let gen_storm = two.device_generation;
    two.injected_surface_init_losses = usize::from(MAX_RECOVERY_ATTEMPTS as u8) + 2;
    let storm_err = two
        .show("second")
        .expect_err("repeated add_window DeviceLost on multi-window host must bound & latch");
    assert!(matches!(storm_err, HostError::DeviceLost(_)));
    assert!(two.latched_loss.is_some());
    assert_eq!(
        two.device_generation,
        gen_storm + u64::from(MAX_RECOVERY_ATTEMPTS),
        "must stop strictly after MAX_RECOVERY_ATTEMPTS rebuilds without spinning"
    );
}

#[test]
fn caret_blink_timer_lifecycle_mouse_move_isolation_and_window_focus() {
    use crate::host::preferences::caret_blink_ms_from_raw;
    use crate::host::window::CARET_BLINK_MS;

    // 1. Windows `GetCaretBlinkTime()` 映射：INFINITE -> None（0 Hz 常亮）、0 -> 默认、其余夹取。
    assert_eq!(caret_blink_ms_from_raw(u32::MAX), None);
    assert_eq!(caret_blink_ms_from_raw(0), Some(CARET_BLINK_MS));
    assert_eq!(caret_blink_ms_from_raw(50), Some(100));
    assert_eq!(caret_blink_ms_from_raw(530), Some(530));
    assert_eq!(caret_blink_ms_from_raw(9_000), Some(5_000));

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! {
                    <view>
                        <text-input aria:label="editable" value="hello world" />
                        <text-input aria:label="readonly" value="fixed note" read-only={true} />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare caret lifecycle window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open caret lifecycle host");
    host.render().expect("initial render");
    let hwnd = host.hwnd(MAIN).expect("main hwnd");
    let snap0 = host.presentation(MAIN).expect("snap0");
    let edit_id = snap0.find_label("editable").unwrap().id();
    let ro_id = snap0.find_label("readonly").unwrap().id();
    host.windows.get_mut(MAIN).unwrap().foreground = Some(true);

    // 2. 聚焦可编辑折叠输入：启用闪烁定时器且光标可见；翻转到隐藏态后 `WM_MOUSEMOVE` 绝不唤醒。
    host.runtime.focus_node(edit_id).expect("focus editable");
    host.runtime
        .set_caret_node(edit_id, 3)
        .expect("collapsed caret");
    host.render().expect("render focused editable");
    assert!(
        host.windows[MAIN].blink_timer.is_some(),
        "focused collapsed editable input must arm caret blink timer"
    );
    assert!(host.windows[MAIN].caret_visible);

    host.with_window(MAIN, |host, window| host.blink_caret(window))
        .expect("blink off");
    assert!(
        !host.windows[MAIN].caret_visible,
        "blink tick hides caret in foreground focused window"
    );

    host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(0), LPARAM(0));
    assert!(
        !host.windows[MAIN].caret_visible,
        "WM_MOUSEMOVE must never wake hidden caret or reset blink phase"
    );

    // 真实键盘输入立即令光标恢复常亮并重设闪烁相位。
    host.handle_message(hwnd, WM_KEYDOWN, WPARAM(usize::from(VK_RIGHT.0)), LPARAM(0));
    assert!(
        host.windows[MAIN].caret_visible,
        "WM_KEYDOWN must immediately show caret"
    );

    // 3. 选中文本时停用闪烁定时器（0 Hz 空闲）；折叠回单点后重新武装。
    host.runtime.select_all_node(edit_id).expect("select all");
    host.render().expect("render selected");
    assert!(
        host.windows[MAIN].blink_timer.is_none(),
        "non-empty selection must disarm caret blink timer"
    );
    host.runtime
        .set_caret_node(edit_id, 2)
        .expect("collapse selection");
    host.render().expect("render collapsed again");
    assert!(host.windows[MAIN].blink_timer.is_some());

    // 4. `WM_KILLFOCUS` 立即置 `window_focused = false`、隐藏光标并停止定时器；`WM_SETFOCUS` 恢复。
    host.handle_message(hwnd, WM_KILLFOCUS, WPARAM(0), LPARAM(0));
    assert!(!host.windows[MAIN].window_focused);
    assert!(!host.windows[MAIN].caret_visible);
    assert!(host.windows[MAIN].blink_timer.is_none());
    host.with_window(MAIN, |host, window| host.blink_caret(window))
        .expect("blink while unfocused");
    assert!(
        !host.windows[MAIN].caret_visible,
        "blink_caret must stay hidden while window_focused is false"
    );

    host.handle_message(hwnd, WM_SETFOCUS, WPARAM(0), LPARAM(0));
    assert!(host.windows[MAIN].window_focused);
    assert!(host.windows[MAIN].caret_visible);
    host.render().expect("render after WM_SETFOCUS");
    assert!(host.windows[MAIN].blink_timer.is_some());

    // 5. 系统设置禁用闪烁（`caret_blink_ms == None`）：常亮且 0 Hz 无定时器。
    host.caret_blink_ms = None;
    host.render().expect("render with blink disabled");
    assert!(host.windows[MAIN].caret_visible);
    assert!(
        host.windows[MAIN].blink_timer.is_none(),
        "INFINITE caret blink setting must keep caret visible with zero timer wakeups"
    );
    host.caret_blink_ms = Some(CARET_BLINK_MS);

    // 6. 聚焦只读输入：停用闪烁定时器，但仍完整保留 Ctrl+A、Ctrl+C、Ctrl+Right 与多行方向/Home 导航。
    #[derive(Default)]
    struct LocalClip {
        writes: Arc<Mutex<Vec<String>>>,
    }
    impl ClipboardProvider for LocalClip {
        fn read_text(&mut self) -> Result<Option<String>, ClipboardError> {
            Ok(None)
        }
        fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
            self.writes.lock().expect("writes").push(text.to_owned());
            Ok(())
        }
    }
    let writes = Arc::new(Mutex::new(Vec::new()));
    host.set_clipboard_provider(LocalClip {
        writes: Arc::clone(&writes),
    });

    host.runtime.focus_node(ro_id).expect("focus readonly");
    host.render().expect("render readonly");
    assert!(
        host.windows[MAIN].blink_timer.is_none(),
        "read-only focused input must never arm caret blink timer"
    );
    host.with_window(MAIN, |host, window| {
        host.key_down_with(window, VK_A, false, true)?;
        host.key_down_with(window, VK_C, false, true)
    })
    .expect("Ctrl+A and Ctrl+C on read-only input");
    assert_eq!(
        host.presentation(MAIN)
            .unwrap()
            .node(ro_id)
            .unwrap()
            .edit()
            .unwrap()
            .selection(),
        Some((0, 10)),
        "Ctrl+A must select all inside focused read-only input"
    );
    assert_eq!(
        writes.lock().unwrap().as_slice(),
        &[String::from("fixed note")],
        "Ctrl+C must copy selection from focused read-only input"
    );
    // 聚焦到另一只读/可编辑或回到 editable：先切到隐藏闪烁态，再验证跨输入切换与 INFINITE 立刻在同一帧可见！
    host.runtime
        .focus_node(edit_id)
        .expect("focus editable again");
    host.runtime.set_caret_node(edit_id, 1).expect("collapse");
    host.render().expect("render editable again");
    host.with_window(MAIN, |host, window| host.blink_caret(window))
        .expect("blink off before INFINITE");
    assert!(!host.windows[MAIN].caret_visible);
    host.caret_blink_ms = None;
    host.render()
        .expect("render after switching to INFINITE blink");
    assert!(
        host.scene(MAIN).expect("scene").caret_visible(),
        "switching to INFINITE blink from hidden phase must make caret visible on the very same frame"
    );
    host.with_window(MAIN, |host, window| host.blink_caret(window))
        .expect("blink_caret under INFINITE stays solid");
    assert!(host.windows[MAIN].caret_visible);
    host.caret_blink_ms = Some(CARET_BLINK_MS);

    // 7. 禁用窗口与 `!window_accepts_input` 期间到达 `WM_KILLFOCUS`、`SW_SHOWNA` 均必须清焦点与定时器。
    host.render().expect("re-arm blink timer");
    assert!(host.windows[MAIN].blink_timer.is_some());
    host.set_native_enabled(MAIN, false)
        .expect("disable main window");
    assert!(!host.windows[MAIN].window_focused);
    assert!(!host.windows[MAIN].caret_visible);
    assert!(host.windows[MAIN].blink_timer.is_none());
    host.set_native_enabled(MAIN, true)
        .expect("re-enable main window");
    assert!(
        host.windows[MAIN].window_focused,
        "re-enabling a hidden host focused window must restore window_focused"
    );

    // `close_requested == true`（`!window_accepts_input`）期间 `WM_KILLFOCUS` 仍清除激活态，
    // 且迟到的 `WM_TIMER(blink_timer)` 也必须主动撤销定时器避免泄漏。
    host.render().expect("re-arm timer before close gate");
    assert!(host.windows[MAIN].blink_timer.is_some());
    let late_timer = host.windows[MAIN].blink_timer.unwrap();
    host.windows.get_mut(MAIN).unwrap().window_focused = true;
    host.windows.get_mut(MAIN).unwrap().caret_visible = true;
    host.windows.get_mut(MAIN).unwrap().close_requested = true;
    host.handle_message(hwnd, WM_TIMER, WPARAM(late_timer), LPARAM(0));
    assert!(
        host.windows[MAIN].blink_timer.is_none(),
        "late blink WM_TIMER while close_requested must kill blink_timer"
    );
    host.handle_message(hwnd, WM_KILLFOCUS, WPARAM(0), LPARAM(0));
    assert!(
        !host.windows[MAIN].window_focused && !host.windows[MAIN].caret_visible,
        "WM_KILLFOCUS must still clear window_focused while close_requested is set"
    );
    host.windows.get_mut(MAIN).unwrap().close_requested = false;
}

#[test]
fn text_drag_clears_across_focus_capture_menu_cancel_disable_and_buttonless_hover() {
    let mut runtime = Runtime::new();
    let injected_settings = zenui_runtime::PointerSettings::new(Duration::from_secs(30), 8.0);
    runtime.set_pointer_settings(injected_settings);
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 180), |_| {
                view! {
                    <view style="padding: 12px">
                        <text-input
                            aria:label="plain"
                            style="width: 240px; height: 32px; padding: 4px 8px"
                            value="alpha beta gamma"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare plain input window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    assert_eq!(
        host.runtime.pointer_settings(),
        injected_settings,
        "Host::open(HostConfig::hidden()) must preserve caller-injected PointerSettings instead of overwriting with live OS metrics"
    );
    host.render().expect("initial render");
    let hwnd = host.windows[MAIN].hwnd();
    let id = host
        .presentation(MAIN)
        .unwrap()
        .find_label("plain")
        .unwrap()
        .id();
    let (scale, pt0, pt_mid, pt_end) = {
        let scene = host.scene(MAIN).expect("scene");
        let scale = scene.viewport().scale();
        let el = scene.node(id).expect("plain element");
        let c1 = el.caret_at_value(1).expect("c1");
        let c6 = el.caret_at_value(6).expect("c6");
        let c14 = el.caret_at_value(14).expect("c14");
        let pack = |c: Rect| {
            let x = ((c.x + 1.0) * scale).round() as i16 as u16 as isize;
            let y = ((c.y + c.height * 0.5) * scale).round() as i16 as u16 as isize;
            LPARAM((y << 16) | x)
        };
        (scale, pack(c1), pack(c6), pack(c14))
    };
    let _ = scale;
    let selection_of = |host: &Host| {
        host.presentation(MAIN)
            .unwrap()
            .node(id)
            .unwrap()
            .edit()
            .unwrap()
            .selection()
    };

    // 针对无 `on:click` 的普通 `<text-input>`（`window.pressed == None`），逐一验证 6 种中止路径：
    for abort_case in 0..6 {
        host.handle_message(hwnd, WM_LBUTTONDOWN, WPARAM(1), pt0);
        assert!(
            host.windows[MAIN].text_drag.is_some(),
            "case {abort_case}: press on text-input must arm text_drag"
        );
        assert!(
            host.windows[MAIN].pressed.is_none(),
            "plain text-input has no click target so pressed is None"
        );
        host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_mid);
        let dragged_sel = selection_of(&host);
        assert!(
            dragged_sel.is_some_and(|(a, b)| a < b),
            "case {abort_case}: primary-held drag must select text"
        );

        match abort_case {
            0 => host.handle_message(hwnd, WM_KILLFOCUS, WPARAM(0), LPARAM(0)),
            1 => host.handle_message(hwnd, WM_CAPTURECHANGED, WPARAM(0), LPARAM(0)),
            2 => host.handle_message(hwnd, WM_ENTERMENULOOP, WPARAM(0), LPARAM(0)),
            3 => host.cancel_mode(hwnd),
            4 => {
                host.set_native_enabled(MAIN, false)
                    .expect("disable during drag");
                host.set_native_enabled(MAIN, true)
                    .expect("re-enable after drag");
            }
            5 => {
                // 无主键按下标志的 WM_MOUSEMOVE 必须立刻清除残留 text_drag 且不扩选。
                host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(0), pt_end);
            }
            _ => unreachable!(),
        }
        assert!(
            host.windows[MAIN].text_drag.is_none(),
            "case {abort_case}: text_drag must be cleared"
        );
        // 恢复窗口激活后再发无键悬停移动，绝不得修改选区。
        host.handle_message(hwnd, WM_SETFOCUS, WPARAM(0), LPARAM(0));
        host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(0), pt_end);
        assert_eq!(
            selection_of(&host),
            dragged_sel,
            "case {abort_case}: buttonless hover move after drag abort must not alter selection"
        );
    }

    // 7. 并发非主指针（pointer_id = 2, primary = false）的 WM_POINTERDOWN / WM_POINTERUP
    //    绝不清除第一指针（pointer_id = 1）的 `TextDrag`，后续主指针拖动继续扩选至末尾。
    host.handle_message(hwnd, WM_LBUTTONDOWN, WPARAM(1), pt0);
    host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_mid);
    let mid_sel = selection_of(&host).expect("mid drag selection");
    assert!(mid_sel.1 > mid_sel.0);
    host.windows.get_mut(MAIN).unwrap().test_pointer = Some(TestPointer {
        pointer_type: zenui_runtime::PointerType::Touch,
        primary: false,
        physical_x: (pt_mid.0 & 0xFFFF) as i16 as i32,
        physical_y: ((pt_mid.0 >> 16) & 0xFFFF) as i16 as i32,
        buttons: zenui_runtime::PointerButtons::NONE,
        button: None,
        pressure: 0.8,
    });
    host.handle_message(hwnd, WM_POINTERDOWN, WPARAM(2), LPARAM(0));
    host.handle_message(hwnd, WM_POINTERUP, WPARAM(2), LPARAM(0));
    host.windows.get_mut(MAIN).unwrap().test_pointer = None;
    assert_eq!(
        host.windows[MAIN].text_drag.map(|d| d.pointer_id),
        Some(1),
        "non-primary second pointer down/up must not clear pointer 1's TextDrag"
    );
    host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_end);
    let end_sel = selection_of(&host).expect("end drag selection");
    assert_eq!(
        end_sel.0, mid_sel.0,
        "pointer 1 drag anchor must remain unchanged after second pointer down/up"
    );
    assert!(
        end_sel.1 > mid_sel.1,
        "pointer 1 drag must still extend after second pointer down/up: mid={mid_sel:?}, end={end_sel:?}"
    );
    host.handle_message(hwnd, WM_LBUTTONUP, WPARAM(0), pt_end);
    assert!(host.windows[MAIN].text_drag.is_none());

    // 8. 并发另一设备的 primary 触控（pointer_id = 2, primary = true）在鼠标拖选期间按下/移动/抬起
    //    （分别命中输入框内与输入框外空白区）绝不得造成 Host/Runtime 分裂或取消输入焦点。
    for outside in [false, true] {
        host.handle_message(hwnd, WM_LBUTTONDOWN, WPARAM(1), pt0);
        host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_mid);
        let mid = selection_of(&host).expect("mid drag selection");
        assert!(mid.1 > mid.0);
        let (px, py) = if outside {
            (280, 150)
        } else {
            (
                (pt_mid.0 & 0xFFFF) as i16 as i32,
                ((pt_mid.0 >> 16) & 0xFFFF) as i16 as i32,
            )
        };
        host.windows.get_mut(MAIN).unwrap().test_pointer = Some(TestPointer {
            pointer_type: zenui_runtime::PointerType::Touch,
            primary: true,
            physical_x: px,
            physical_y: py,
            buttons: zenui_runtime::PointerButtons::NONE,
            button: None,
            pressure: 0.8,
        });
        host.handle_message(hwnd, WM_POINTERDOWN, WPARAM(2), LPARAM(0));
        host.handle_message(hwnd, WM_POINTERUPDATE, WPARAM(2), LPARAM(0));
        host.handle_message(hwnd, WM_POINTERUP, WPARAM(2), LPARAM(0));
        host.handle_message(hwnd, WM_POINTERLEAVE, WPARAM(2), LPARAM(0));
        host.windows.get_mut(MAIN).unwrap().test_pointer = None;
        assert_eq!(
            host.windows[MAIN].text_drag.map(|d| d.pointer_id),
            Some(1),
            "concurrent primary touch (outside={outside}) must not overwrite pointer 1's TextDrag"
        );
        assert!(
            host.windows[MAIN].pointer_buttons.primary(),
            "concurrent primary touch leave (outside={outside}) must not clear pointer 1's buttons"
        );
        assert!(
            !host.windows[MAIN].release_capture,
            "concurrent primary touch up (outside={outside}) must not schedule ReleaseCapture"
        );
        host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_end);
        let extended = selection_of(&host).expect("extended drag selection");
        assert_eq!(extended.0, mid.0);
        assert!(
            extended.1 > mid.1,
            "pointer 1 drag must still extend after concurrent primary touch (outside={outside}): mid={mid:?}, end={extended:?}"
        );
        host.handle_message(hwnd, WM_LBUTTONUP, WPARAM(0), pt_end);
    }

    // 9. 并发异指针收到 `POINTER_MESSAGE_FLAG_CANCELED` 取消消息（含 primary = false / true）
    //    绝不得设置 `release_capture = true` 经 `ReleaseCapture -> WM_CAPTURECHANGED` 杀掉第一指针拖选。
    const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
    for primary in [false, true] {
        host.handle_message(hwnd, WM_LBUTTONDOWN, WPARAM(1), pt0);
        host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_mid);
        let mid = selection_of(&host).expect("mid drag selection");
        host.windows.get_mut(MAIN).unwrap().test_pointer = Some(TestPointer {
            pointer_type: zenui_runtime::PointerType::Touch,
            primary,
            physical_x: (pt_mid.0 & 0xFFFF) as i16 as i32,
            physical_y: ((pt_mid.0 >> 16) & 0xFFFF) as i16 as i32,
            buttons: zenui_runtime::PointerButtons::NONE,
            button: None,
            pressure: 0.0,
        });
        host.handle_message(
            hwnd,
            WM_POINTERUP,
            WPARAM(POINTER_MSG_FLAG_CANCELED | 2),
            LPARAM(0),
        );
        host.handle_message(
            hwnd,
            WM_POINTERLEAVE,
            WPARAM(POINTER_MSG_FLAG_CANCELED | 2),
            LPARAM(0),
        );
        host.windows.get_mut(MAIN).unwrap().test_pointer = None;
        assert!(
            !host.windows[MAIN].release_capture,
            "cancelled non-owner pointer (primary={primary}) must never request ReleaseCapture"
        );
        assert_eq!(
            host.windows[MAIN].text_drag.map(|d| d.pointer_id),
            Some(1),
            "cancelled non-owner pointer (primary={primary}) must preserve pointer 1's TextDrag"
        );
        host.handle_message(hwnd, WM_MOUSEMOVE, WPARAM(1), pt_end);
        let extended = selection_of(&host).expect("extended after cancel");
        assert!(
            extended.1 > mid.1,
            "pointer 1 drag must still extend after pointer 2 cancel (primary={primary})"
        );
        host.handle_message(hwnd, WM_LBUTTONUP, WPARAM(0), pt_end);
    }

    // 10. 孤立非主触点（`primary = false`）按下后抬起不得建立或滞留 OS 捕获。
    assert!(host.windows[MAIN].text_drag.is_none());
    host.without_routing(None, |_| {
        // 安全：清空先前 `handle_message` 直调遗留的测试线程捕获，验证孤立非主触点自身不建立捕获。
        unsafe {
            let _ = ReleaseCapture();
        }
    });
    host.windows.get_mut(MAIN).unwrap().release_capture = false;
    assert_ne!(
        // 安全：只读查询测试线程当前捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "precondition: OS capture must not be held before lone non-primary touch"
    );
    host.windows.get_mut(MAIN).unwrap().test_pointer = Some(TestPointer {
        pointer_type: zenui_runtime::PointerType::Touch,
        primary: false,
        physical_x: 20,
        physical_y: 20,
        buttons: zenui_runtime::PointerButtons::NONE,
        button: None,
        pressure: 0.5,
    });
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERDOWN,
            wParam: WPARAM(2),
            ..Default::default()
        },
    );
    assert_ne!(
        // 安全：只读查询测试线程当前捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "lone non-primary touch down must not acquire Win32 SetCapture"
    );
    assert!(
        host.windows[MAIN].active_pointer.is_none(),
        "lone non-primary touch down must not take active_pointer"
    );
    send_msg(
        &mut host,
        MSG {
            message: WM_POINTERUP,
            wParam: WPARAM(2),
            ..Default::default()
        },
    );
    host.windows.get_mut(MAIN).unwrap().test_pointer = None;
    assert_ne!(
        // 安全：只读查询测试线程当前捕获窗口。
        unsafe { GetCapture() },
        hwnd,
        "lone non-primary touch up must keep OS capture unheld"
    );
    assert!(
        !host.windows[MAIN].release_capture,
        "lone non-primary touch must never trigger asymmetric capture acquisition/release"
    );
}

#[test]
fn read_only_multiline_input_keeps_visual_line_and_word_keyboard_navigation() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! {
                    <view>
                        <text-input
                            aria:label="ro_multi"
                            multiline={true}
                            rows={3}
                            read-only={true}
                            value="alpha beta\ngamma delta"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare readonly multiline window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open readonly multiline host");
    host.render().expect("initial render");
    let ro_id = host
        .presentation(MAIN)
        .unwrap()
        .find_label("ro_multi")
        .unwrap()
        .id();
    host.runtime.focus_node(ro_id).expect("focus ro_multi");
    host.runtime.set_caret_node(ro_id, 0).expect("caret 0");
    host.render().expect("render focused ro_multi");
    assert!(host.windows[MAIN].blink_timer.is_none());

    host.with_window(MAIN, |host, window| {
        host.key_down_with(window, VK_RIGHT, false, true)
    })
    .expect("Ctrl+Right word jump");
    assert_eq!(
        host.presentation(MAIN)
            .unwrap()
            .node(ro_id)
            .unwrap()
            .edit()
            .unwrap()
            .caret(),
        5,
        "Ctrl+Right must jump to word end in read-only multiline input"
    );

    host.with_window(MAIN, |host, window| {
        host.key_down_with(window, VK_DOWN, false, false)
    })
    .expect("ArrowDown line move");
    let after_down = host
        .presentation(MAIN)
        .unwrap()
        .node(ro_id)
        .unwrap()
        .edit()
        .unwrap()
        .caret();
    assert!(
        after_down >= 11,
        "ArrowDown must move to line 2 in read-only multiline input, got {after_down}"
    );

    host.with_window(MAIN, |host, window| {
        host.key_down_with(window, VK_HOME, false, false)
    })
    .expect("Home to line 2 start");
    assert_eq!(
        host.presentation(MAIN)
            .unwrap()
            .node(ro_id)
            .unwrap()
            .edit()
            .unwrap()
            .caret(),
        11,
        "Home must move to visual line 2 start in read-only multiline input"
    );
}

//! 输入路径：指针、键盘、滚轮、焦点、按压、文本编辑与剪贴板。

use super::support::*;
use super::*;

#[test]
fn wheel_sub_notches_accumulate_without_drift() {
    // 高分辨率滚轮：每个事件 24 单位（1/5 notch），3 行 × 24 px = 72 px/notch。
    // 逐事件截断会得到 5 × 14 = 70 px；累积器必须得到 14,14,15,14,15 = 72。
    let mut forward = wheel(WheelLines::Lines(3));
    let steps: Vec<i32> = (0..5).map(|_| forward.step(24, 100)).collect();
    assert_eq!(steps, [14, 14, 15, 14, 15], "sub-notch residue is carried");
    assert_eq!(steps.iter().sum::<i32>(), 72, "five fifths make one notch");

    let mut backward = wheel(WheelLines::Lines(3));
    let steps: Vec<i32> = (0..5).map(|_| backward.step(-24, 100)).collect();
    assert_eq!(steps, [-14, -14, -15, -14, -15]);
    assert_eq!(steps.iter().sum::<i32>(), -72);

    let mut whole = wheel(WheelLines::Lines(3));
    assert_eq!(whole.step(120, 100), 72, "one notch is three lines");
    assert_eq!(whole.step(-120, 100), -72);
}

#[test]
fn wheel_page_and_disabled_settings_map_to_fixed_steps() {
    assert_eq!(wheel_lines_from(0), WheelLines::Disabled);
    assert_eq!(wheel_lines_from(WHEEL_PAGESCROLL), WheelLines::Page);
    assert_eq!(wheel_lines_from(1), WheelLines::Lines(1));
    assert_eq!(wheel_lines_from(3), WheelLines::Lines(3));

    let mut page = wheel(WheelLines::Page);
    assert_eq!(page.step(120, 500), 500);
    assert_eq!(page.step(-120, 500), -500);

    let mut disabled = wheel(WheelLines::Disabled);
    assert_eq!(disabled.step(120, 500), 0);
    let mut zero_lines = wheel(WheelLines::Lines(0));
    assert_eq!(zero_lines.step(120, 500), 0);
}

#[test]
fn wheel_line_changes_discard_unapplied_residue() {
    let mut wheel = wheel(WheelLines::Lines(3));
    // 1 单位在 3 行设置下只有 0.6 px，留下 residue。
    assert_eq!(wheel.step(1, 100), 0);
    wheel.set_lines(WheelLines::Lines(2));
    assert_eq!(
        wheel.step(1, 100),
        0,
        "the pre-change residue cannot add a phantom pixel"
    );
    assert_eq!(wheel.step(120, 100), 48, "the new line count applies");
}

#[test]
fn wheel_extreme_deltas_stay_representable() {
    let mut wheel = wheel(WheelLines::Lines(1));
    let up = wheel.step(i32::MAX, 100);
    assert!(up > 0);
    let down = wheel.step(i32::MIN, 100);
    assert!(down < 0);
}

#[test]
fn scrollbar_drag_offsets_follow_the_pointer_and_clamp() {
    let track = Rect::new(888.0, 4.0, 8.0, 692.0);
    let thumb = Rect::new(888.0, 4.0, 8.0, 100.0);
    // 抓在 thumb 顶部下方 10 像素，指针落在轨道行程的中点。
    let travel = track.height - thumb.height;
    let middle = track.y + travel / 2.0 + 10.0;
    assert_eq!(
        scrollbar_drag_offset(track, thumb, 10.0, middle, 1000, ScrollAxis::Vertical),
        Some(500)
    );
    assert_eq!(
        scrollbar_drag_offset(track, thumb, 10.0, -1000.0, 1000, ScrollAxis::Vertical),
        Some(0)
    );
    assert_eq!(
        scrollbar_drag_offset(track, thumb, 10.0, 10_000.0, 1000, ScrollAxis::Vertical),
        Some(1000)
    );
    // 轨道高度等于 thumb 时没有行程；不可滚动的场景没有可拖的偏移。
    // 两者都返回 None，调用方保持现有偏移不动。
    assert_eq!(
        scrollbar_drag_offset(track, track, 0.0, 320.0, 1000, ScrollAxis::Vertical),
        None
    );
    assert_eq!(
        scrollbar_drag_offset(track, thumb, 0.0, 320.0, 0, ScrollAxis::Vertical),
        None
    );
}

#[test]
fn pointer_points_scale_from_physical_to_logical() {
    let lparam = LPARAM((100isize << 16) | 200);
    assert_eq!(pointer_point(lparam, 2.0), Point::new(100.0, 50.0));
}

#[test]
fn pointer_points_preserve_negative_coordinates() {
    let packed = (-5isize & 0xffff) | ((-9isize & 0xffff) << 16);
    assert_eq!(pointer_point(LPARAM(packed), 1.0), Point::new(-5.0, -9.0));
}

fn tall_host(tasks: usize) -> Host {
    let mut host = open_host();
    for index in 0..tasks {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host
}

/// 按下指定标签的行复选框，返回它的 NodeId；调用后 press 目标已建立。
fn press_label(host: &mut Host, label: &str) -> NodeId {
    let scene = host.scene(MAIN).expect("scene");
    let id = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the labelled checkbox")
        .id();
    let rect = scene.node(id).expect("checkbox geometry").rect();
    let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    send_msg(
        host,
        MSG {
            message: WM_LBUTTONDOWN,
            lParam: pointer_lparam(point, scene.viewport().scale()),
            ..Default::default()
        },
    );
    id
}

#[test]
fn input_scene_follows_the_committed_revision_without_a_render() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host
        .runtime
        .presentation_revision_of(host.windows[MAIN].ctx)
        .expect("revision");
    host.runtime
        .input("What needs to be done?", "changed")
        .expect("commit a draft change");
    let committed = host
        .runtime
        .presentation_revision_of(host.windows[MAIN].ctx)
        .expect("revision");
    assert!(
        committed > revision,
        "the draft change commits a new revision"
    );
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .snapshot_revision()
            < committed,
        "the rendered scene predates the commit"
    );

    host.with_window(MAIN, |host, window| host.refresh_input_scene(window))
        .expect("refresh the input scene");
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .snapshot_revision(),
        committed,
        "input uses the committed snapshot, not the rendered one"
    );
}

#[test]
fn input_scene_follows_the_environment_generation_without_a_render() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    let generation = host.windows.get(MAIN).expect("window").env_generation;
    assert_ne!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        generation,
        "the rendered scene predates the preference change"
    );

    host.with_window(MAIN, |host, window| host.refresh_input_scene(window))
        .expect("refresh the input scene");
    let scene = host.scene(MAIN).expect("scaled scene");
    assert_eq!(scene.cache_key().env_generation(), generation);
    assert!(
        (scene
            .node(node)
            .expect("draft geometry")
            .resolved_style()
            .font_size()
            - 36.0)
            .abs()
            < 0.01,
        "input hit testing uses the scaled scene"
    );
}

#[test]
fn a_scroll_that_unmounts_the_pressed_row_clears_press() {
    let mut host = tall_host(100);
    host.windows.get_mut(MAIN).expect("window").wheel = wheel(WheelLines::Lines(3));
    let pressed = press_label(&mut host, "Complete Task 5");
    assert_eq!(host.windows[MAIN].pressed, Some(pressed));
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEWHEEL,
            wParam: WPARAM(((-2400i16 as u16) as u32 as usize) << 16),
            ..Default::default()
        },
    );
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(pressed)
            .is_none(),
        "the pressed row left the mounted window"
    );
    assert_eq!(
        host.windows[MAIN].pressed, None,
        "a press target gone from the scene is cleared even by a scroll rebuild"
    );
}

#[test]
fn a_scroll_that_keeps_the_pressed_row_preserves_press() {
    let mut host = tall_host(100);
    host.windows.get_mut(MAIN).expect("window").wheel = wheel(WheelLines::Lines(3));
    let pressed = press_label(&mut host, "Complete Task 5");
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEWHEEL,
            wParam: WPARAM(((-8i16 as u16) as u32 as usize) << 16),
            ..Default::default()
        },
    );
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(pressed)
            .is_some(),
        "the pressed row is still mounted"
    );
    assert_eq!(
        host.windows[MAIN].pressed,
        Some(pressed),
        "capture-based press survives scrolling"
    );
}

#[test]
fn a_row_window_turn_keeps_a_press_that_is_still_mounted() {
    let mut host = tall_host(100);
    host.windows.get_mut(MAIN).expect("window").wheel = wheel(WheelLines::Lines(3));
    let pressed = press_label(&mut host, "Complete Task 5");
    assert_eq!(host.windows[MAIN].pressed, Some(pressed));
    let first_row = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Complete Write tests")
        .expect("the first seeded row")
        .id();
    let (band_top, row_height) = {
        let scene = host.scene(MAIN).expect("scene");
        let band = scene.row_bands().first().expect("the todo list band");
        (band.top(), band.row_height())
    };
    // 前进至少一行：行窗口首行离开 0，结构 turn 必然重建第二遍场景。
    let notches = (((band_top + row_height) / 72.0).ceil() as i32).max(1);
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEWHEEL,
            wParam: WPARAM((((-120 * notches) as i16 as u16) as u32 as usize) << 16),
            ..Default::default()
        },
    );
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .row_bands()
            .first()
            .expect("the todo list band")
            .first_row()
            > 0,
        "the scroll advanced the mounted row window"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert!(
        snapshot.node(first_row).is_none(),
        "the row above the new window unmounted"
    );
    assert!(
        snapshot.node(pressed).is_some(),
        "the pressed row is still inside the new window"
    );
    assert_eq!(
        host.windows[MAIN].pressed,
        Some(pressed),
        "the second build of a scroll frame keeps a still-mounted press"
    );
}

#[test]
fn an_explicit_scroll_keeps_a_press_that_is_still_mounted() {
    let mut host = tall_host(100);
    let pressed = press_label(&mut host, "Complete Task 5");
    assert_eq!(host.windows[MAIN].pressed, Some(pressed));
    let target = {
        let scene = host.scene(MAIN).expect("scene");
        let band = scene.row_bands().first().expect("the todo list band");
        (band.top() + 2.0 * band.row_height()).ceil() as i32
    };
    with_main(&mut host, |host, window| {
        host.explicit_scroll(window, target);
        Ok(())
    });
    host.render().expect("explicit-scroll frame");
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .row_bands()
            .first()
            .expect("the todo list band")
            .first_row()
            > 0,
        "the explicit scroll advanced the mounted row window"
    );
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(pressed)
            .is_some(),
        "the pressed row is still inside the new window"
    );
    assert_eq!(
        host.windows[MAIN].pressed,
        Some(pressed),
        "explicit scrolling keeps a press whose target is still mounted"
    );
}

#[test]
fn a_preserved_press_clears_when_its_target_leaves_the_scene() {
    let mut host = tall_host(40);
    let pressed = press_label(&mut host, "Complete Task 5");
    assert_eq!(host.windows[MAIN].pressed, Some(pressed));
    let mut other = Runtime::new();
    other
        .mount(|| view! { <view /> })
        .expect("mount an unrelated tree");
    let foreign = Scene::build(
        &other.presentation().expect("snapshot"),
        Viewport::new(400.0, 300.0, 1.0).expect("viewport"),
    )
    .expect("foreign scene");
    host.with_window(MAIN, |host, window| {
        assert!(
            host.revalidate_pointer(window, &foreign, false),
            "the missing target triggers a rebuild"
        );
        Ok(())
    })
    .expect("revalidate the pointer");
    assert_eq!(
        host.windows[MAIN].pressed, None,
        "a preserved press whose target left the scene is cleared"
    );
}

#[test]
fn capture_loss_clears_press() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let pressed = press_label(&mut host, "Complete Write tests");
    assert_eq!(host.windows[MAIN].pressed, Some(pressed));
    send_msg(
        &mut host,
        MSG {
            message: WM_CAPTURECHANGED,
            ..Default::default()
        },
    );
    assert_eq!(
        host.windows[MAIN].pressed, None,
        "capture loss clears the press target"
    );
}

#[test]
fn hiding_the_window_clears_press() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let pressed = press_label(&mut host, "Complete Write tests");
    assert_eq!(host.windows[MAIN].pressed, Some(pressed));
    host.hide(MAIN).expect("hide the window");
    assert_eq!(
        host.windows[MAIN].pressed, None,
        "hiding the window clears the press target"
    );
}

#[test]
fn a_stale_hover_is_rehit_before_the_scene_build() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let draft = snapshot
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    let target = snapshot
        .find_label("Toggle theme")
        .expect("theme button")
        .id();
    let scene = host.scene(MAIN).expect("scene");
    let rect = scene.node(target).expect("button geometry").rect();
    let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let hit = scene.hit_test(point).expect("the point hits an element");
    assert_eq!(hit, target, "the point hits the theme button");
    assert_ne!(hit, draft, "the stale hover names another element");
    let window = host.windows.get_mut(MAIN).expect("window");
    window.pointer = Some(point);
    window.hovered = Some(draft);
    window.paint_requested = true;

    let before = host.counters.scene_builds;
    host.render().expect("render");
    assert_eq!(
        host.counters.scene_builds - before,
        1,
        "the pre-build re-hit corrects hover without a second build"
    );
    assert_eq!(host.windows[MAIN].hovered, Some(hit));
    assert!(
        host.scene(MAIN)
            .expect("scene")
            .node(hit)
            .expect("hit element")
            .hovered(),
        "the built scene styles the real pointer target"
    );
}

#[test]
fn a_key_without_a_reveal_target_keeps_the_scroll_offset() {
    let mut host = tall_host(40);
    press_label(&mut host, "What needs to be done?");
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM('a' as usize), LPARAM(0))
    });
    // 键入本身请求过显露；先结算掉，再滚到真正离屏的位置。
    with_main(&mut host, |_host, window| {
        window.reveal_requested = false;
        Ok(())
    });
    host.windows.get_mut(MAIN).expect("window").scroll_offset = i32::MAX;
    host.render().expect("bottom frame");
    let bottom = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(bottom > 0, "the draft is offscreen");

    send_msg(
        &mut host,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_SHIFT.0 as usize),
            ..Default::default()
        },
    );
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        bottom,
        "a key that moves no focus or caret does not reveal"
    );

    send_msg(
        &mut host,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_LEFT.0 as usize),
            ..Default::default()
        },
    );
    assert!(
        host.scene(MAIN).expect("scene").scroll_offset() < bottom,
        "a caret move still reveals the focused input"
    );
}

#[test]
fn an_undo_without_history_keeps_the_scroll_offset() {
    let mut host = tall_host(40);
    press_label(&mut host, "What needs to be done?");
    // 按压本身申请过显露；先结算掉，再滚到真正离屏的位置。
    with_main(&mut host, |_host, window| {
        window.reveal_requested = false;
        Ok(())
    });
    host.windows.get_mut(MAIN).expect("window").scroll_offset = i32::MAX;
    host.render().expect("bottom frame");
    let bottom = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(bottom > 0, "the draft is offscreen");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    assert!(
        !host.windows[MAIN].reveal_requested,
        "an editor shortcut without a change does not request reveal"
    );
    host.render().expect("settled frame");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        bottom,
        "the empty-history undo keeps the user's scroll position"
    );
}

#[test]
fn explicit_scroll_clears_a_pending_reveal() {
    let mut host = tall_host(40);
    host.windows.get_mut(MAIN).expect("window").reveal_requested = true;
    host.with_window(MAIN, |host, window| {
        host.explicit_scroll(window, 40);
        Ok(())
    })
    .expect("explicit scroll");
    assert!(
        !host.windows[MAIN].reveal_requested,
        "explicit scrolling clears the pending reveal"
    );
    assert_eq!(host.windows[MAIN].scroll_offset, 40);
}

#[test]
fn a_reveal_settles_without_repeating() {
    let mut host = tall_host(60);
    host.windows.get_mut(MAIN).expect("window").scroll_offset = i32::MAX;
    host.render().expect("bottom frame");
    let bottom = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(bottom > 0, "the tall content scrolls");

    let reveal_builds = host.counters.scene_builds;
    send_msg(
        &mut host,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_TAB.0 as usize),
            ..Default::default()
        },
    );
    // ADR-0010 的 reveal 预算与 ADR-0011 的行窗口 pass 2 相加；
    // 这两个分账预算已修正，不再要求全局两遍/顺延计数器。
    assert!(
        host.counters.scene_builds - reveal_builds <= 4,
        "a reveal frame is bounded: pass one, at most two reveal passes and one row-window build"
    );
    let revealed = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(revealed < bottom, "Tab reveals the first control");
    assert!(
        !host.windows[MAIN].reveal_requested,
        "the reveal request is consumed"
    );

    let builds = host.counters.scene_builds;
    host.render().expect("settled frame");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        revealed,
        "the settled frame does not move the offset again"
    );
    assert!(
        host.counters.scene_builds - builds <= 2,
        "a settled frame is bounded"
    );
}

/// 点击后卸载自身所在分支的按钮：焦点必须在 activation 内结算。
fn focus_settling_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                let shown = signal(true);
                let draft = signal(String::from("ab"));
                view! {
                    <view>
                        <Show
                            when={memo(move || shown.get())}
                            fallback={|| view! { <text>"gone"</text> }}
                        >
                            <view>
                                <text-input aria:label="draft" value={draft} />
                                <button
                                    aria:label="remove"
                                    on:click={move || shown.set(false)}
                                >
                                    "Remove"
                                </button>
                            </view>
                        </Show>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the focus-settling window");
    Host::open(runtime, HostConfig::hidden()).expect("open the focus-settling host")
}

#[test]
fn a_pointer_activation_reports_the_focus_it_settles() {
    let mut host = focus_settling_host();
    host.render().expect("first frame");
    let (remove, point, scale) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let scene = host.scene(MAIN).expect("scene");
        let remove = snapshot.find_label("remove").expect("remove button").id();
        let rect = scene.node(remove).expect("button geometry").rect();
        let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        (remove, point, scene.viewport().scale())
    };
    let lparam = pointer_lparam(point, scale);
    with_main(&mut host, |host, window| {
        host.pointer_pressed(window, lparam)
    });
    host.render().expect("pressed frame");
    with_main(&mut host, |_host, window| {
        window.reveal_requested = false;
        Ok(())
    });
    assert_eq!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(remove),
        "the press focused the button"
    );

    with_main(&mut host, |host, window| {
        host.pointer_released(window, lparam)
    });
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(remove)
            .is_none(),
        "the click handler unmounted the focused button"
    );
    assert!(
        host.windows[MAIN].reveal_requested,
        "the activation's settled focus requests reveal"
    );
}

#[component]
fn PanicOnShow() -> MountResult<MountPlan> {
    panic!("show branch boom")
}

#[test]
fn a_factory_panic_during_input_is_a_diagnostic_and_the_loop_continues() {
    let runs = Rc::new(Cell::new(0));
    let breaks = Rc::new(Cell::new(0));
    let handler_runs = runs.clone();
    let break_runs = breaks.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            let handler_runs = handler_runs.clone();
            let break_runs = break_runs.clone();
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                let handler_runs = handler_runs.clone();
                let break_runs = break_runs.clone();
                let open = signal(false);
                let when = memo(move || open.get());
                view! {
                    <view>
                        <button
                            aria:label="break"
                            on:click={move || {
                                break_runs.set(break_runs.get() + 1);
                                open.set(true);
                            }}
                        >"Break"</button>
                        <button
                            aria:label="ok"
                            on:click={move || {
                                handler_runs.set(handler_runs.get() + 1);
                            }}
                        >"OK"</button>
                        <Show when={when}>
                            <PanicOnShow />
                        </Show>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the failing branch window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");
    host.runtime.focus("break").expect("focus the button");

    let result = host.with_window(MAIN, |host, window| {
        host.key_down(window, WPARAM(VK_RETURN.0 as usize), LPARAM(0x1C << 16))
    });
    assert!(
        result.is_ok(),
        "the factory panic cannot end the message loop: {result:?}"
    );
    assert_eq!(breaks.get(), 1, "the keydown activates the button");

    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("show branch boom")),
        "the factory panic is surfaced: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
    host.runtime
        .click_label("ok")
        .expect("the runtime still dispatches");
    assert_eq!(runs.get(), 1);
}

#[component]
fn HostFieldBinding(store: TodoStore, id: RowId) -> MountResult<MountPlan> {
    view! { <view aria:label="bound"><text>{store.title(id)}</text></view> }
}

#[component]
fn HostFieldFaultWindow() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let target: Signal<Option<RowId>> = signal(None);
    let ready = signal(false);
    let seed_store = store.clone();
    let delete_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                let (_key, id) = seed_store.insert("row")?;
                target.set(Some(id));
                Ok(())
            }}>"Seed"</button>
            <button aria:label="bind" on:click={move || ready.set(true)}>"Bind"</button>
            <button aria:label="delete" on:click={move || -> Result<(), WriteError> {
                let id = target.get().expect("seeded");
                delete_store.remove(id)?;
                Ok(())
            }}>"Delete"</button>
            <Show when={ready}>
                {{
                    let store = store.clone();
                    ChildrenFactory::from(move || {
                        let store = store.clone();
                        view! { <HostFieldBinding store={store} id={target.get().expect("seeded")} /> }
                    })
                }}
            </Show>
        </view>
    }
}

#[test]
fn turn_field_faults_surface_as_diagnostics_and_the_loop_continues() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! { <HostFieldFaultWindow /> }
            })?;
            Ok(())
        })
        .expect("declare the field fault window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");
    host.runtime.click_label("seed").expect("seed");
    host.runtime.click_label("bind").expect("bind");
    host.runtime
        .focus("delete")
        .expect("focus the delete button");

    let result = host.with_window(MAIN, |host, window| {
        host.key_down(window, WPARAM(VK_RETURN.0 as usize), LPARAM(0x1C << 16))
    });
    assert!(
        result.is_ok(),
        "a field fault cannot end the message loop: {result:?}"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("field read failed")),
        "the turn's FieldFault is surfaced: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
    host.runtime
        .click_label("bind")
        .expect("the runtime still dispatches");
}

#[component]
fn HostCleanupBranch(survivor: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    on_cleanup({
        let survivor = survivor.clone();
        // 先登记的回调后执行；panic 之后的 cleanup 仍然运行。
        move || survivor.set(true)
    });
    on_cleanup(move || panic!("host cleanup boom"));
    view! { <text>"branch"</text> }
}

#[component]
fn HostShow(when: Memo<bool>, then: ChildrenFactory) -> MountResult<MountPlan> {
    Ok(MountPlan::new(vec![zenui_runtime::view::show(
        when, then, None,
    )]))
}

#[component]
fn HostCleanupPanicWindow(survivor: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let open = signal(true);
    let branch: ChildrenFactory = {
        let survivor = survivor.clone();
        ChildrenFactory::from(move || {
            let survivor = survivor.clone();
            view! { <HostCleanupBranch survivor={survivor} /> }
        })
    };
    view! {
        <view>
            <button aria:label="close" on:click={move || open.set(false)}>"Close"</button>
            <HostShow when={memo(move || open.get())} then={branch} />
        </view>
    }
}

#[test]
fn turn_cleanup_panics_surface_as_diagnostics_and_later_cleanups_run() {
    let survivor = Rc::new(Cell::new(false));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let survivor = survivor.clone();
            move |catalog| {
                let survivor = survivor.clone();
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                    let survivor = survivor.clone();
                    view! { <HostCleanupPanicWindow survivor={survivor} /> }
                })?;
                Ok(())
            }
        })
        .expect("declare the cleanup window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");
    host.runtime.focus("close").expect("focus the close button");

    let result = host.with_window(MAIN, |host, window| {
        host.key_down(window, WPARAM(VK_RETURN.0 as usize), LPARAM(0x1C << 16))
    });
    assert!(
        result.is_ok(),
        "a cleanup panic cannot end the message loop: {result:?}"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("cleanup panicked")),
        "the turn's CleanupPanicked is surfaced: {diagnostics:?}"
    );
    assert!(survivor.get(), "the later cleanup still ran");
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
}

#[component]
fn HostStagingWriteWindow() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let seed_store = store.clone();
    let grow_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"Seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"Arm"</button>
            <button aria:label="grow" on:click={move || -> Result<(), WriteError> {
                grow_store.insert("c")?;
                Ok(())
            }}>"Grow"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    if armed.get() {
                        let first = row_store.ids()[0];
                        let _ = row_store.remove(first);
                    }
                    view! { <text>{once(row.key().raw().to_string())}</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn turn_structure_write_rejections_surface_as_diagnostics_and_the_loop_continues() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! { <HostStagingWriteWindow /> }
            })?;
            Ok(())
        })
        .expect("declare the staging write window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");
    host.runtime.click_label("seed").expect("seed");
    host.runtime.click_label("arm").expect("arm");
    host.runtime.focus("grow").expect("focus the grow button");

    let result = host.with_window(MAIN, |host, window| {
        host.key_down(window, WPARAM(VK_RETURN.0 as usize), LPARAM(0x1C << 16))
    });
    assert!(
        result.is_ok(),
        "a structure write rejection cannot end the message loop: {result:?}"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("structure turn rejected a UI write")),
        "the turn's StructureWriteRejected is surfaced: {diagnostics:?}"
    );
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
    host.runtime
        .click_label("arm")
        .expect("the runtime still dispatches");
}

#[test]
fn a_posted_double_click_message_carries_click_count_two_and_runs_dblclick() {
    let counts: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let double_counts: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let doubles = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let counts = counts.clone();
            let double_counts = double_counts.clone();
            let doubles = doubles.clone();
            move |catalog| {
                let counts = counts.clone();
                let double_counts = double_counts.clone();
                let doubles = doubles.clone();
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let counts = counts.clone();
                    let double_counts = double_counts.clone();
                    let doubles = doubles.clone();
                    view! {
                        <view>
                            <button
                                aria:label="twice"
                                on:click={move |event: &mut ClickEvent| {
                                    counts.borrow_mut().push(event.click_count());
                                }}
                                on:dblclick={move |event: &mut ClickEvent| {
                                    doubles.set(doubles.get() + 1);
                                    double_counts.borrow_mut().push(event.click_count());
                                }}
                            >"Twice"</button>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the double-click window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
    host.render().expect("first frame");

    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：查询本宿主窗口已注册的类样式。
    let class_style = unsafe { GetClassLongPtrW(hwnd, GCL_STYLE) } as u32;
    assert_ne!(
        class_style & CS_DBLCLKS.0,
        0,
        "the window class opts into WM_LBUTTONDBLCLK delivery"
    );

    let lparam = public_label_center(&host, MAIN, "twice");
    post_window_message(&host, MAIN, WM_LBUTTONDOWN, WPARAM(0), lparam);
    post_window_message(&host, MAIN, WM_LBUTTONUP, WPARAM(0), lparam);
    post_window_message(&host, MAIN, WM_LBUTTONDBLCLK, WPARAM(0), lparam);
    post_window_message(&host, MAIN, WM_LBUTTONUP, WPARAM(0), lparam);
    host.pump().expect("pump the posted double click");

    assert_eq!(
        counts.borrow().as_slice(),
        [1, 2],
        "the posted messages produce one single and one double click"
    );
    assert_eq!(
        double_counts.borrow().as_slice(),
        [2],
        "the dblclick payload carries the double-click count"
    );
    assert_eq!(doubles.get(), 1, "the nearest dblclick handler runs once");
}

#[test]
fn a_posted_double_click_reaches_a_plain_view_with_only_a_dblclick_handler() {
    let doubles = Rc::new(Cell::new(0));
    let counts: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let doubles = doubles.clone();
            let counts = counts.clone();
            move |catalog| {
                let doubles = doubles.clone();
                let counts = counts.clone();
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let doubles = doubles.clone();
                    let counts = counts.clone();
                    view! {
                        <view>
                            <view
                                aria:label="plain-target"
                                style:height={once(px(80.0))}
                                on:dblclick={move |event: &mut ClickEvent| {
                                    doubles.set(doubles.get() + 1);
                                    counts.borrow_mut().push(event.click_count());
                                }}
                            >
                                <text>"Plain"</text>
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the plain dblclick window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
    host.render().expect("first frame");

    let lparam = public_label_center(&host, MAIN, "plain-target");
    post_window_message(&host, MAIN, WM_LBUTTONDOWN, WPARAM(0), lparam);
    post_window_message(&host, MAIN, WM_LBUTTONUP, WPARAM(0), lparam);
    post_window_message(&host, MAIN, WM_LBUTTONDBLCLK, WPARAM(0), lparam);
    post_window_message(&host, MAIN, WM_LBUTTONUP, WPARAM(0), lparam);
    host.pump().expect("pump the posted double click");

    assert_eq!(
        doubles.get(),
        1,
        "a plain view with only on:dblclick receives the posted double click once"
    );
    assert_eq!(
        counts.borrow().as_slice(),
        [2],
        "only the second release dispatches, and it carries click_count 2"
    );
}

#[test]
fn a_posted_double_click_on_interactive_controls_does_not_cross_to_a_plain_view() {
    let row_doubles = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let row_doubles = row_doubles.clone();
            move |catalog| {
                let row_doubles = row_doubles.clone();
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let row_doubles = row_doubles.clone();
                    view! {
                        <view>
                            <view
                                aria:label="plain-row"
                                style:height={once(px(160.0))}
                                on:dblclick={move |_event: &mut ClickEvent| {
                                    row_doubles.set(row_doubles.get() + 1);
                                }}
                            >
                                <button aria:label="plain-button">"Button"</button>
                                <text-input
                                    aria:label="plain-field"
                                    value={once("abc")}
                                />
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the nested-control window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
    host.render().expect("first frame");

    for label in ["plain-button", "plain-field"] {
        let lparam = public_label_center(&host, MAIN, label);
        post_window_message(&host, MAIN, WM_LBUTTONDOWN, WPARAM(0), lparam);
        post_window_message(&host, MAIN, WM_LBUTTONUP, WPARAM(0), lparam);
        post_window_message(&host, MAIN, WM_LBUTTONDBLCLK, WPARAM(0), lparam);
        post_window_message(&host, MAIN, WM_LBUTTONUP, WPARAM(0), lparam);
        host.pump().expect("pump the posted double click");
    }

    assert_eq!(
        row_doubles.get(),
        0,
        "a button or text input without its own dblclick stops closest-wins"
    );
}

#[test]
fn a_pointer_click_reaches_a_clickable_view_and_blocks_disabled_subtrees() {
    let row_clicks = Rc::new(Cell::new(0));
    let nested_clicks = Rc::new(Cell::new(0));
    let blocked_clicks = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows({
            let row_clicks = row_clicks.clone();
            let nested_clicks = nested_clicks.clone();
            let blocked_clicks = blocked_clicks.clone();
            move |catalog| {
                let row_clicks = row_clicks.clone();
                let nested_clicks = nested_clicks.clone();
                let blocked_clicks = blocked_clicks.clone();
                catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                    let row_clicks = row_clicks.clone();
                    let nested_clicks = nested_clicks.clone();
                    let blocked_clicks = blocked_clicks.clone();
                    view! {
                        <view>
                            <view
                                aria:label="row"
                                style:height={once(px(80.0))}
                                on:click={move || row_clicks.set(row_clicks.get() + 1)}
                            >
                                <button
                                    aria:label="nested"
                                    on:click={move || {
                                        nested_clicks.set(nested_clicks.get() + 1)
                                    }}
                                >"Nested"</button>
                            </view>
                            <view aria:label="locked" disabled={once(true)} style:height={once(px(80.0))}>
                                <button
                                    aria:label="blocked"
                                    on:click={move || {
                                        blocked_clicks.set(blocked_clicks.get() + 1)
                                    }}
                                >"Blocked"</button>
                            </view>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare the click-routing window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
    host.render().expect("first frame");

    let (row, nested, blocked, scale) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let scene = host.scene(MAIN).expect("scene");
        let rect = |label: &str| {
            let id = snapshot.find_label(label).expect("element label").id();
            scene.node(id).expect("scene node").rect()
        };
        (
            rect("row"),
            rect("nested"),
            rect("blocked"),
            scene.viewport().scale(),
        )
    };
    let click = |host: &mut Host, point: Point| {
        let lparam = pointer_lparam(point, scale);
        with_main(host, |host, window| host.pointer_pressed(window, lparam));
        with_main(host, |host, window| host.pointer_released(window, lparam));
        host.render().expect("render after the click");
    };

    click(&mut host, Point::new(row.x + 8.0, row.y + row.height - 4.0));
    assert_eq!(row_clicks.get(), 1, "the row view receives the click");
    assert_eq!(nested_clicks.get(), 0);

    click(
        &mut host,
        Point::new(
            nested.x + nested.width / 2.0,
            nested.y + nested.height / 2.0,
        ),
    );
    assert_eq!(nested_clicks.get(), 1);
    assert_eq!(
        row_clicks.get(),
        1,
        "the nested button stops closest-wins propagation"
    );

    click(
        &mut host,
        Point::new(
            blocked.x + blocked.width / 2.0,
            blocked.y + blocked.height / 2.0,
        ),
    );
    assert_eq!(
        blocked_clicks.get(),
        0,
        "a disabled ancestor blocks native activation"
    );
}

/// 聚焦输入在 PageDown 时被 handler 卸载且不消费按键：焦点结算到顶部输入。
fn paging_settling_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                let shown = signal(true);
                let top = signal(String::from("top"));
                let draft = signal(String::from("ab"));
                view! {
                    <view>
                        <text-input aria:label="top" value={top} />
                        <view style:height={once(px(1600.0))} />
                        <Show
                            when={memo(move || shown.get())}
                            fallback={|| view! { <text>"gone"</text> }}
                        >
                            <text-input
                                aria:label="draft"
                                value={draft}
                                on:keydown={move |_event: &mut KeyEvent| {
                                    shown.set(false);
                                }}
                            />
                        </Show>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the paging window");
    Host::open(runtime, HostConfig::hidden()).expect("open the paging host")
}

#[test]
fn paging_from_a_settled_focus_pages_from_the_user_offset() {
    let mut host = paging_settling_host();
    host.runtime.focus("draft").expect("focus the draft");
    host.windows.get_mut(MAIN).expect("window").scroll_offset = i32::MAX;
    host.render().expect("bottom frame");
    let (before, viewport_height) = {
        let scene = host.scene(MAIN).expect("scene");
        (scene.scroll_offset(), scene.viewport().height())
    };
    assert!(before > 0, "the content scrolls");
    let page = ((viewport_height - 24.0).floor() as i32).max(1);
    assert!(before > page, "a page step fits above the bottom");
    with_main(&mut host, |_host, window| {
        window.reveal_requested = false;
        Ok(())
    });

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_PRIOR, false, false)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert!(
        snapshot.find_label("draft").is_none(),
        "the handler unmounted the focused input"
    );
    assert!(
        snapshot
            .find_label("top")
            .is_some_and(|top| snapshot.focus() == Some(top.id())),
        "focus settled on the top input"
    );
    // 卸载草稿缩小了内容：刷新后的偏移先重新夹取，再从该用户偏移翻页。
    let refreshed = host
        .scene(MAIN)
        .expect("scene after the unmount")
        .max_scroll_offset();
    let expected = before.min(refreshed) - page;
    assert!(expected > 0, "the page step stays above the top");
    assert_eq!(
        host.windows[MAIN].scroll_offset, expected,
        "explicit paging wins over the turn's reveal and starts from the user offset"
    );
    host.render().expect("paged frame");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        expected,
        "the paged frame keeps the page step, not the reveal"
    );
}

/// 聚焦输入的 keydown handler 卸载自身分支：Escape 与翻页键都会结算焦点。
fn key_settling_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                let shown = signal(true);
                let draft = signal(String::from("ab"));
                view! {
                    <view>
                        <Show
                            when={memo(move || shown.get())}
                            fallback={|| view! { <text>"gone"</text> }}
                        >
                            <text-input
                                aria:label="draft"
                                value={draft}
                                on:keydown={move |event: &mut KeyEvent| {
                                    if matches!(event.key(), Key::Escape | Key::PageDown) {
                                        shown.set(false);
                                        event.consume();
                                    }
                                }}
                            />
                        </Show>
                        <button aria:label="tail">"Tail"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the key-settling window");
    Host::open(runtime, HostConfig::hidden()).expect("open the key-settling host")
}

#[test]
fn a_key_turn_that_settles_focus_requests_reveal() {
    for key in [VK_ESCAPE, VK_NEXT] {
        let mut host = key_settling_host();
        host.runtime.focus("draft").expect("focus the draft");
        host.render().expect("focused frame");
        let tail = host
            .runtime
            .presentation()
            .expect("snapshot")
            .find_label("tail")
            .expect("tail button")
            .id();
        with_main(&mut host, |_host, window| {
            window.reveal_requested = false;
            Ok(())
        });
        with_main(&mut host, |host, window| {
            host.key_down_with(window, key, false, false)
        });
        let snapshot = host.runtime.presentation().expect("snapshot");
        assert!(
            snapshot.find_label("draft").is_none(),
            "the handler unmounted the focused input"
        );
        assert_eq!(
            snapshot.focus(),
            Some(tail),
            "focus settles on the surviving button"
        );
        assert!(
            host.windows[MAIN].reveal_requested,
            "the settled focus requests reveal"
        );
    }
}

#[test]
fn ctrl_a_selects_all_and_shift_left_shrinks_from_the_right() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_A, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let edit = snapshot.node(node).expect("editor").edit().expect("edit");
    assert_eq!(edit.selection(), Some((0, 11)));
    assert_eq!(edit.anchor(), 0);
    assert_eq!(edit.caret(), 11);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_LEFT, true, false)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let edit = snapshot.node(node).expect("editor").edit().expect("edit");
    assert_eq!(edit.selection(), Some((0, 10)));
    assert_eq!(edit.anchor(), 0);
    assert_eq!(edit.caret(), 10);
}

#[test]
fn ctrl_word_motion_and_deletion_use_the_committed_scene_segmentation() {
    let mut host = open_host();
    host.render().expect("render the editor");
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);

    // 文档 "Write tests"：词区间 [0,5) 与 [6,11)。
    host.runtime.set_caret_node(node, 11).expect("caret at end");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_LEFT, false, true)
    });
    let edit = |host: &Host| {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot.node(node).expect("editor").edit().expect("edit");
        (edit.caret(), edit.selection())
    };
    assert_eq!(edit(&host), (6, None), "Ctrl+Left enters the word");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_LEFT, false, true)
    });
    assert_eq!(edit(&host), (0, None), "Ctrl+Left reaches the start");

    // Ctrl+Shift+Right 选到词尾；Ctrl+Backspace 从词尾删除整个词。
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_RIGHT, true, true)
    });
    assert_eq!(
        edit(&host),
        (5, Some((0, 5))),
        "Ctrl+Shift+Right extends by word"
    );
    host.runtime.set_caret_node(node, 11).expect("caret at end");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_BACK, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write "));
    assert_eq!(element.edit().expect("edit").caret(), 6);
}

#[test]
fn typing_replaces_the_selection() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_A, false, true)
    });
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM('X' as usize), LPARAM(0))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("X"));
    let edit = element.edit().expect("edit");
    assert_eq!(edit.caret(), 1);
    assert_eq!(edit.selection(), None, "typing collapses the selection");
}

/// 撤销/重做探针：一个记录每次 `on:input` 的输入，以及一个不抢焦点的禁用按钮。
fn open_history_probe() -> (Host, &'static Mutex<Vec<String>>) {
    let inputs = leak(Mutex::new(Vec::new()));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                let value = signal(String::from("old"));
                let locked = signal(false);
                view! {
                    <view>
                        <button
                            aria:label="Lock"
                            on:click={move || locked.set(true)}
                        >"Lock"</button>
                        <text-input
                            aria:label="Field"
                            value={value}
                            disabled={locked}
                            on:input={move |next: String| {
                                inputs.lock().expect("inputs").push(next.clone());
                                value.set(next);
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the history probe window");
    runtime.show(MAIN).expect("show the history probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the history host");
    host.render().expect("render the history probe window");
    (host, inputs)
}

fn history_node(host: &Host) -> NodeId {
    host.runtime
        .presentation()
        .expect("snapshot")
        .find_label("Field")
        .expect("field")
        .id()
}

/// 内存剪贴板探针：记录读取次数与写入内容，供宿主路由测试注入。
#[derive(Clone, Default)]
struct ClipboardProbe(Rc<RefCell<ClipboardProbeState>>);

#[derive(Default)]
struct ClipboardProbeState {
    text: Option<String>,
    reads: usize,
    writes: Vec<String>,
    fail_read: bool,
    fail_write: bool,
}

impl ClipboardProbe {
    fn install(host: &mut Host) -> Self {
        let probe = Self::default();
        host.set_clipboard_provider(MemoryClipboard(probe.clone()));
        probe
    }

    fn set_text(&self, text: Option<&str>) {
        self.0.borrow_mut().text = text.map(str::to_owned);
    }

    fn text(&self) -> Option<String> {
        self.0.borrow().text.clone()
    }

    fn reads(&self) -> usize {
        self.0.borrow().reads
    }

    fn writes(&self) -> Vec<String> {
        self.0.borrow().writes.clone()
    }

    fn fail_reads(&self) {
        self.0.borrow_mut().fail_read = true;
    }

    fn fail_writes(&self) {
        self.0.borrow_mut().fail_write = true;
    }
}

struct MemoryClipboard(ClipboardProbe);

impl ClipboardProvider for MemoryClipboard {
    fn read_text(&mut self) -> Result<Option<String>, ClipboardError> {
        let mut state = self.0.0.borrow_mut();
        state.reads += 1;
        if state.fail_read {
            return Err(ClipboardError::new("clipboard read failed"));
        }
        Ok(state.text.clone())
    }

    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        let mut state = self.0.0.borrow_mut();
        state.writes.push(text.to_owned());
        if state.fail_write {
            return Err(ClipboardError::new("clipboard write failed"));
        }
        state.text = Some(text.to_owned());
        Ok(())
    }
}

#[test]
fn ctrl_z_undoes_and_ctrl_y_redoes_value_caret_and_selection_once() {
    let (mut host, inputs) = open_history_probe();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select the middle");
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM('X' as usize), LPARAM(0))
    });
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("oX"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (2, 2));
        assert_eq!(edit.selection(), None, "typing collapses the selection");
    }
    assert_eq!(*inputs.lock().expect("inputs"), ["oX"]);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("old"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (1, 3));
        assert_eq!(
            edit.selection(),
            Some((1, 3)),
            "undo restores the pre-edit selection"
        );
    }
    assert_eq!(
        *inputs.lock().expect("inputs"),
        ["oX", "old"],
        "one on:input per undo"
    );

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Y, false, true)
    });
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("oX"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (2, 2));
        assert_eq!(edit.selection(), None);
    }
    assert_eq!(
        *inputs.lock().expect("inputs"),
        ["oX", "old", "oX"],
        "one on:input per redo"
    );
}

#[test]
fn typing_after_undo_clears_the_redo_stack() {
    let (mut host, inputs) = open_history_probe();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime.set_caret_node(node, 3).expect("caret at end");
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM('X' as usize), LPARAM(0))
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM('Y' as usize), LPARAM(0))
    });

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Y, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(node).expect("field").text_value(),
        Some("oldY")
    );
    assert_eq!(
        *inputs.lock().expect("inputs"),
        ["oldX", "old", "oldY"],
        "the stale redo dispatches nothing"
    );
}

#[test]
fn undo_and_redo_without_a_focused_input_are_consumed_no_ops() {
    let (mut host, inputs) = open_history_probe();
    let focus_before = host.runtime.presentation().expect("snapshot").focus();
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Y, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(snapshot.focus(), focus_before, "focus does not move");
    assert_eq!(
        snapshot.find_label("Field").expect("field").text_value(),
        Some("old")
    );
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn undo_and_redo_during_composition_are_consumed_no_ops() {
    let (mut host, inputs) = open_history_probe();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime.compose_start_node(node).expect("start");
    host.runtime
        .compose_update_node(node, "ni")
        .expect("update");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Y, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("old"));
    assert!(
        element.edit().expect("edit").composition().is_some(),
        "the composition survives"
    );
    assert_eq!(element.edit().expect("edit").preedit(), Some("ni"));
    assert_eq!(snapshot.focus(), Some(node));
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn undo_and_redo_after_the_focused_input_is_disabled_are_consumed_no_ops() {
    let (mut host, inputs) = open_history_probe();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    let lock = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Lock")
        .expect("lock")
        .id();
    host.runtime.click_node(lock).expect("disable the field");
    let focus_after_disable = host.runtime.presentation().expect("snapshot").focus();
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("field")
            .disabled(),
        "the field is disabled"
    );
    assert_ne!(
        focus_after_disable,
        Some(node),
        "disabling the field moves focus away from it"
    );

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Y, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        focus_after_disable,
        "the keys do not move focus"
    );
    assert_eq!(
        snapshot.node(node).expect("field").text_value(),
        Some("old")
    );
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn ctrl_c_writes_the_exact_selection_and_dispatches_no_input() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    assert_eq!(clipboard.writes(), ["ol"]);
    assert_eq!(clipboard.text().as_deref(), Some("ol"));
    assert!(inputs.lock().expect("inputs").is_empty());

    host.runtime.set_caret_node(node, 2).expect("collapse");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    assert_eq!(
        clipboard.writes(),
        ["ol"],
        "a collapsed selection copies nothing"
    );

    let lock = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Lock")
        .expect("lock")
        .id();
    host.runtime.click_node(lock).expect("disable the field");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    assert_eq!(
        clipboard.writes(),
        ["ol"],
        "a disabled field copies nothing"
    );
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn ctrl_c_and_ctrl_v_preserve_surrogate_pairs() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 3)
        .expect("select all");
    host.runtime
        .insert_text_node(node, "a🙂b")
        .expect("replace the value");
    host.runtime
        .set_selection_node(node, 1, 2)
        .expect("select the emoji");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    assert_eq!(
        clipboard.writes(),
        ["🙂"],
        "copy slices scalars, not UTF-16 units"
    );

    clipboard.set_text(Some("🙂你好"));
    host.runtime
        .set_selection_node(node, 0, 3)
        .expect("select all");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("🙂你好"));
    let edit = element.edit().expect("edit");
    assert_eq!((edit.anchor(), edit.caret()), (3, 3));
    assert_eq!(edit.selection(), None);
    assert_eq!(*inputs.lock().expect("inputs"), ["a🙂b", "🙂你好"]);
}

#[test]
fn ctrl_v_inserts_at_the_caret_once_and_undoes_as_one_edit() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    clipboard.set_text(Some("ink"));
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_caret_node(node, 1)
        .expect("place the caret");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("oinkld"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (4, 4));
        assert_eq!(edit.selection(), None);
    }
    assert_eq!(*inputs.lock().expect("inputs"), ["oinkld"]);
    assert_eq!(clipboard.reads(), 1);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("old"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (1, 1));
    }
    assert_eq!(*inputs.lock().expect("inputs"), ["oinkld", "old"]);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Y, false, true)
    });
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("field")
            .text_value(),
        Some("oinkld")
    );
}

#[test]
fn ctrl_v_replaces_a_selection_filters_controls_and_never_deletes_on_failure() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    clipboard.set_text(Some("a\r\nb\0c\td"));
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(
            element.text_value(),
            Some("abcdd"),
            "controls are stripped and the selection is replaced"
        );
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (4, 4));
    }
    assert_eq!(*inputs.lock().expect("inputs"), ["abcdd"]);
    assert_eq!(clipboard.reads(), 1);

    clipboard.set_text(Some("\r\n\0\t"));
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select again");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("abcdd"));
    assert_eq!(
        element.edit().expect("edit").selection(),
        Some((1, 3)),
        "an empty clipboard keeps the selection"
    );
    assert_eq!(*inputs.lock().expect("inputs"), ["abcdd"]);
    assert_eq!(clipboard.reads(), 2);

    clipboard.set_text(None);
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("field")
            .edit()
            .expect("edit")
            .selection(),
        Some((1, 3)),
        "a non-text clipboard keeps the selection"
    );
    assert_eq!(clipboard.reads(), 3);

    clipboard.fail_reads();
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("field")
            .edit()
            .expect("edit")
            .selection(),
        Some((1, 3)),
        "a failed read keeps the selection"
    );
    assert_eq!(*inputs.lock().expect("inputs"), ["abcdd"]);
    assert_eq!(clipboard.reads(), 4);
}

#[test]
fn ctrl_x_writes_then_deletes_the_selection_once() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select the suffix");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert_eq!(clipboard.writes(), ["ld"]);
    assert_eq!(clipboard.text().as_deref(), Some("ld"));
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("o"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (1, 1));
        assert_eq!(edit.selection(), None);
        assert_eq!(snapshot.focus(), Some(node), "cut keeps focus");
    }
    assert_eq!(*inputs.lock().expect("inputs"), ["o"]);

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("old"));
    let edit = element.edit().expect("edit");
    assert_eq!((edit.anchor(), edit.caret()), (1, 3));
    assert_eq!(edit.selection(), Some((1, 3)));
}

#[test]
fn ctrl_x_keeps_text_when_the_write_fails_or_no_provider_exists() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    clipboard.fail_writes();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select the suffix");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert_eq!(clipboard.writes(), ["ld"], "the write was attempted");
    assert_eq!(clipboard.text(), None, "the failed write changed nothing");
    assert!(inputs.lock().expect("inputs").is_empty());
    {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let element = snapshot.node(node).expect("field");
        assert_eq!(element.text_value(), Some("old"));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (1, 3));
        assert_eq!(edit.selection(), Some((1, 3)));
        assert_eq!(snapshot.focus(), Some(node));
    }

    let (mut host, inputs) = open_history_probe();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("old"));
    assert_eq!(
        element.edit().expect("edit").selection(),
        Some((0, 2)),
        "a missing provider leaves the selection intact"
    );
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn ctrl_x_is_a_no_op_without_a_selection_or_while_composing_or_disabled() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime.set_caret_node(node, 1).expect("collapse");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert!(clipboard.writes().is_empty());

    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    let lock = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Lock")
        .expect("lock")
        .id();
    host.runtime.click_node(lock).expect("disable the field");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert!(clipboard.writes().is_empty(), "disabled input cuts nothing");
    assert!(inputs.lock().expect("inputs").is_empty());

    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    host.runtime.compose_start_node(node).expect("start");
    host.runtime
        .compose_update_node(node, "ni")
        .expect("update");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert!(clipboard.writes().is_empty(), "composition cuts nothing");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("old"));
    assert_eq!(element.edit().expect("edit").preedit(), Some("ni"));
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn cut_and_paste_route_between_windows_without_moving_focus() {
    let mut host = open_host();
    host.render().expect("render the primary window");
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    let draft = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    host.runtime
        .insert_text_node(draft, "shared")
        .expect("type the draft");
    host.runtime
        .set_selection_node(draft, 0, 6)
        .expect("select the draft");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert_eq!(clipboard.writes(), ["shared"]);
    {
        let snapshot = host.presentation(MAIN).expect("main snapshot");
        let element = snapshot.node(draft).expect("draft");
        assert_eq!(element.text_value(), Some(""));
        let edit = element.edit().expect("edit");
        assert_eq!((edit.anchor(), edit.caret()), (0, 0));
        assert_eq!(snapshot.focus(), Some(draft), "cut keeps focus");
    }

    host.show(zenui_demo::DETAILS_WINDOW)
        .expect("show the details window");
    host.runtime
        .focus("Details note")
        .expect("focus the details note");
    let note = host
        .presentation(zenui_demo::DETAILS_WINDOW)
        .expect("details snapshot")
        .find_label("Details note")
        .expect("note")
        .id();
    host.with_window(zenui_demo::DETAILS_WINDOW, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    })
    .expect("paste into the details note");
    {
        let snapshot = host
            .presentation(zenui_demo::DETAILS_WINDOW)
            .expect("details snapshot");
        let element = snapshot.node(note).expect("note");
        assert_eq!(element.text_value(), Some("shared"));
        assert_eq!(element.edit().expect("edit").caret(), 6);
        assert_eq!(snapshot.focus(), Some(note), "paste keeps focus");
    }

    host.runtime
        .set_selection_node(note, 0, 6)
        .expect("select the note");
    host.with_window(zenui_demo::DETAILS_WINDOW, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    })
    .expect("cut from the details note");
    assert_eq!(clipboard.writes(), ["shared", "shared"]);
    {
        let snapshot = host
            .presentation(zenui_demo::DETAILS_WINDOW)
            .expect("details snapshot");
        let element = snapshot.node(note).expect("note");
        assert_eq!(element.text_value(), Some(""));
        assert_eq!(snapshot.focus(), Some(note), "cut keeps focus");
    }
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    {
        let snapshot = host.presentation(MAIN).expect("main snapshot");
        let element = snapshot.node(draft).expect("draft");
        assert_eq!(element.text_value(), Some("shared"));
        assert_eq!(element.edit().expect("edit").caret(), 6);
        assert_eq!(snapshot.focus(), Some(draft), "paste keeps focus");
    }
}

#[test]
fn clipboard_shortcuts_are_no_ops_while_composing() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    host.runtime.compose_start_node(node).expect("start");
    host.runtime
        .compose_update_node(node, "ni")
        .expect("update");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    assert!(clipboard.writes().is_empty());
    assert_eq!(clipboard.reads(), 0);
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("old"));
    assert_eq!(element.edit().expect("edit").preedit(), Some("ni"));
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn clipboard_shortcuts_without_a_focused_input_are_no_ops() {
    let (mut host, inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    let lock = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Lock")
        .expect("lock")
        .id();
    host.runtime.click_node(lock).expect("disable the field");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    assert!(clipboard.writes().is_empty());
    assert_eq!(clipboard.reads(), 0);
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .expect("field")
            .text_value(),
        Some("old")
    );
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn a_hidden_host_without_a_provider_drives_no_clipboard_io() {
    let (mut host, inputs) = open_history_probe();
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(node).expect("field").text_value(),
        Some("old")
    );
    assert_eq!(
        snapshot
            .node(node)
            .expect("field")
            .edit()
            .expect("edit")
            .selection(),
        Some((0, 2))
    );
    assert!(inputs.lock().expect("inputs").is_empty());
}

#[test]
fn a_hidden_host_never_registers_a_drop_target_or_initializes_ole() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |window| {
                window
                    .on_drop(|drop| {
                        let _ = drop.into_paths();
                    })
                    .expect("register the drop handler");
                view! { <view /> }
            })
        })
        .expect("declare the drop window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.sync_windows().expect("sync the hidden host");
    let ctx = host.windows[MAIN].ctx;
    assert!(
        host.runtime.window_has_drop_handler(ctx),
        "the runtime still exposes the registered handler"
    );
    assert!(
        host.windows[MAIN].drop_target.is_none(),
        "a hidden host registers no drop target"
    );
    assert!(host.ole.is_none(), "a hidden host initializes no OLE");
}

#[test]
fn altgr_does_not_trigger_copy_or_paste() {
    let (mut host, _inputs) = open_history_probe();
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime.focus("Field").expect("focus");
    let node = history_node(&host);
    host.runtime
        .set_selection_node(node, 0, 2)
        .expect("select the prefix");
    let hwnd = host.hwnd(MAIN).expect("a live window");

    let _altgr = AltGrPressed::press();
    // AltGr 在 Windows 上是 Ctrl+Alt；两个快捷键都必须让位给字符输入。
    // 安全：消息目标是宿主持有的 HWND。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_C.0 as usize), LPARAM(0)) }
        .expect("post AltGr+C");
    host.pump().expect("pump AltGr+C");
    assert!(
        clipboard.writes().is_empty(),
        "AltGr+C is not a copy shortcut"
    );
    // 安全：消息目标是宿主持有的 HWND。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_V.0 as usize), LPARAM(0)) }
        .expect("post AltGr+V");
    host.pump().expect("pump AltGr+V");
    assert_eq!(clipboard.reads(), 0, "AltGr+V is not a paste shortcut");
}

#[test]
fn copy_and_paste_route_between_windows_through_one_provider() {
    let mut host = open_host();
    host.render().expect("render the primary window");
    let clipboard = ClipboardProbe::install(&mut host);
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    let draft = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    host.runtime
        .insert_text_node(draft, "shared")
        .expect("type the draft");
    host.runtime
        .set_selection_node(draft, 0, 6)
        .expect("select the draft");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    assert_eq!(clipboard.writes(), ["shared"]);

    host.show(zenui_demo::DETAILS_WINDOW)
        .expect("show the details window");
    host.runtime
        .focus("Details note")
        .expect("focus the details note");
    let note = host
        .presentation(zenui_demo::DETAILS_WINDOW)
        .expect("details snapshot")
        .find_label("Details note")
        .expect("note")
        .id();
    assert_eq!(
        host.presentation(zenui_demo::DETAILS_WINDOW)
            .expect("details snapshot")
            .node(note)
            .expect("note")
            .text_value(),
        Some("")
    );
    host.with_window(zenui_demo::DETAILS_WINDOW, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    })
    .expect("paste into the details note");
    let details = host
        .presentation(zenui_demo::DETAILS_WINDOW)
        .expect("details snapshot");
    let element = details.node(note).expect("note");
    assert_eq!(element.text_value(), Some("shared"));
    assert_eq!(element.edit().expect("edit").caret(), 6);
    assert_eq!(
        host.presentation(MAIN)
            .expect("main snapshot")
            .find_label("What needs to be done?")
            .expect("draft")
            .text_value(),
        Some("shared"),
        "pasting into details does not touch the main draft"
    );

    host.with_window(zenui_demo::DETAILS_WINDOW, |host, window| {
        host.key_down_with(window, VK_Z, false, true)
    })
    .expect("undo in the details note");
    assert_eq!(
        host.presentation(zenui_demo::DETAILS_WINDOW)
            .expect("details snapshot")
            .node(note)
            .expect("note")
            .text_value(),
        Some("")
    );
    assert_eq!(
        host.presentation(MAIN)
            .expect("main snapshot")
            .find_label("What needs to be done?")
            .expect("draft")
            .text_value(),
        Some("shared"),
        "undo in details leaves the main draft alone"
    );
}

/// 100 行待办窗口；`consume` 为真时窗口根 keydown 吃掉 PageDown。
fn scrolling_keydown_host(consume: bool) -> Host {
    use zenui_demo::{TodoApp, TodoState};

    let mut runtime = Runtime::new();
    let state = runtime.setup(TodoState::new).expect("todo state");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(900, 700),
                move |window| {
                    window
                        .on_keydown(move |event: &mut KeyEvent| {
                            if consume && event.key() == Key::PageDown {
                                event.consume();
                            }
                            HandlerOutcome::Ok
                        })
                        .map_err(|_| MountError::Component("register window keydown"))?;
                    let state = state.clone();
                    view! { <TodoApp window={window} state={state} /> }
                },
            )
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host
}

#[test]
fn a_consumed_keydown_blocks_the_host_scroll_default() {
    let mut host = scrolling_keydown_host(true);
    let (before, after) = with_main(&mut host, |host, window| {
        let before = window.scroll_offset;
        host.key_down_with(window, VK_NEXT, false, false)
            .expect("page down");
        Ok((before, window.scroll_offset))
    });
    assert_eq!(after, before, "a consumed PageDown does not scroll");

    let mut host = scrolling_keydown_host(false);
    let (before, after) = with_main(&mut host, |host, window| {
        let before = window.scroll_offset;
        host.key_down_with(window, VK_NEXT, false, false)
            .expect("page down");
        Ok((before, window.scroll_offset))
    });
    assert!(
        after > before,
        "an unhandled PageDown still reaches the host scroll default"
    );
}

#[test]
fn pointer_press_focuses_a_checkbox_through_the_press_intent() {
    let mut host = open_host();
    host.render().expect("render the todo window");
    let button = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Complete Write tests")
        .expect("the checkbox")
        .id();
    let (point, scale, hit) = {
        let scene = host.scene(MAIN).expect("scene");
        let rect = scene.node(button).expect("scene button").rect();
        let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        eprintln!(
            "button rect {rect:?} point {point:?} hit rect {:?}",
            scene
                .hit_test(point)
                .and_then(|id| scene.node(id))
                .map(|e| e.rect())
        );
        (point, scene.viewport().scale(), scene.hit_test(point))
    };
    assert_eq!(hit, Some(button), "the test point hits the button");
    with_main(&mut host, |host, window| {
        host.pointer_pressed(window, pointer_lparam(point, scale))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let focused = snapshot
        .focus()
        .and_then(|node| snapshot.node(node))
        .map(|element| (element.tag(), element.label()));
    assert_eq!(
        focused,
        Some(("checkbox", Some("Complete Write tests"))),
        "the host press path focuses the pressed checkbox"
    );
}

#[component]
fn CharProbe(calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let value = signal(String::new());
    view! {
        <text-input
            aria:label="char-probe"
            value={value}
            on:input={move |next: String| {
                calls.set(calls.get() + 1);
                value.set(next);
            }}
            on:keydown={move |event: &mut KeyEvent| {
                if matches!(event.key(), Key::Character(_) | Key::Other) {
                    event.consume();
                }
            }}
        />
    }
}

/// 一个聚焦输入，其 keydown handler 消费所有可打印键。
fn suppression_host() -> (Host, Rc<Cell<u32>>) {
    let calls = Rc::new(Cell::new(0));
    let probe_calls = calls.clone();
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(400, 300), move |_| {
                let calls = probe_calls.clone();
                view! { <CharProbe calls={calls} /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render the window");
    host.runtime.focus("char-probe").expect("focus the input");
    (host, calls)
}

#[test]
fn a_consumed_keydown_suppresses_the_matching_char() {
    let (mut host, calls) = suppression_host();
    let scan = (0x1e_i32 << 16) as isize;
    with_main(&mut host, |host, window| {
        host.key_down(window, WPARAM(VK_A.0 as usize), LPARAM(scan))
            .expect("keydown");
        host.char_typed(window, WPARAM('a' as usize), LPARAM(scan))
            .expect("suppressed char");
        Ok(())
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot
            .find_label("char-probe")
            .expect("input")
            .text_value(),
        Some(""),
        "the consumed keydown drops its WM_CHAR"
    );
    assert_eq!(calls.get(), 0, "the suppressed char runs no on:input");

    with_main(&mut host, |host, window| {
        host.char_typed(
            window,
            WPARAM('b' as usize),
            LPARAM((0x30_i32 << 16) as isize),
        )
        .expect("a later char");
        Ok(())
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot
            .find_label("char-probe")
            .expect("input")
            .text_value(),
        Some("b"),
        "the token is single-use"
    );
    assert_eq!(calls.get(), 1);
}

#[test]
fn shift_tab_moves_focus_backward() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let before = host.runtime.presentation().expect("snapshot").focus();
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_TAB, true, false)
    });
    let after = host.runtime.presentation().expect("snapshot").focus();
    assert!(after.is_some());
    assert_ne!(after, before, "Shift+Tab walks the focus order backwards");
}

#[test]
fn control_characters_and_stray_surrogates_do_not_insert() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);

    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM(0x0009), LPARAM(0))
    });
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM(0xDC00), LPARAM(0))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(node).expect("editor").text_value(),
        Some("Write tests"),
        "control characters and stray surrogates are ignored"
    );
}

#[test]
fn surrogate_pairs_insert_one_non_bmp_character() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);

    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM(0xD83D), LPARAM(0))
    });
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM(0xDE42), LPARAM(0))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert!(
        snapshot
            .node(node)
            .expect("editor")
            .text_value()
            .expect("value")
            .ends_with('🙂'),
        "the surrogate pair becomes one character"
    );
}

#[test]
fn a_reveal_that_moves_the_offset_resets_the_wheel_residue() {
    let mut host = open_host();
    for index in 0..40 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host.windows.get_mut(MAIN).expect("the main window").wheel = wheel(WheelLines::Lines(3));
    let sub_notch = WPARAM((((-24i16) as u16 as u32) << 16) as usize);
    with_main(&mut host, |host, window| {
        host.wheel_scrolled(window, sub_notch, LPARAM(0))
            .expect("apply a sub-notch wheel step");
        assert_eq!(window.scroll_offset, 14, "the sub-notch step applies");
        assert_ne!(
            window.wheel.accumulator, 0,
            "the sub-notch residue is retained"
        );
        Ok(())
    });

    // 把草稿输入滚出视口后再聚焦：显露会把它拉回顶部并改变偏移。
    // 这里直接置位宿主标志，
    // 验证两遍协议本身。
    with_main(&mut host, |_host, window| {
        window.scroll_offset = 400;
        Ok(())
    });
    host.render().expect("render the scrolled window");
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the offscreen draft");
    with_main(&mut host, |_host, window| {
        window.reveal_requested = true;
        Ok(())
    });
    host.render().expect("reveal the draft");

    let window = &host.windows[MAIN];
    assert!(
        window.scroll_offset < 400,
        "the reveal really moved the offset"
    );
    assert_eq!(
        window.wheel.accumulator, 0,
        "a reveal that moves the offset discards the wheel residue"
    );
    assert_eq!(window.wheel.anchor, 0);
}

#[test]
fn wheel_and_pointer_ticks_reuse_the_runtime_snapshot() {
    let mut host = open_host();
    for index in 0..1000 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    // 测试不依赖机器的滚轮设置：固定为一个 notch 三行。
    host.windows.get_mut(MAIN).expect("the main window").wheel = wheel(WheelLines::Lines(3));
    assert_eq!(
        host.windows[MAIN].snapshot_revision,
        host.runtime.presentation_revision(),
        "the render stores the current presentation revision"
    );
    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let point = Point::new(200.0, 200.0);
    let lparam = pointer_lparam(point, scale);
    let blank = pointer_lparam(Point::new(5.0, 5.0), scale);
    // 第一次空白按压把焦点窗口切到 main，这是运行时变化，允许一次重建。
    for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
        send_msg(
            &mut host,
            MSG {
                message,
                lParam: blank,
                ..Default::default()
            },
        );
    }
    assert_eq!(
        host.windows[MAIN].snapshot_revision,
        host.runtime.presentation_revision(),
        "the warm-up press leaves a current cached snapshot"
    );
    let before: Vec<NodeId> = host
        .runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .map(SnapshotElement::id)
        .collect();
    let builds = host.runtime.presentation_builds();
    let counters = (
        host.runtime.binding_evaluations(),
        host.runtime.memo_recomputes(),
    );
    // 不移动滚动偏移的瞬态输入完全复用快照；每次 tick 都不构建。
    for step in 0..30 {
        send_msg(
            &mut host,
            MSG {
                message: WM_MOUSEMOVE,
                lParam: lparam,
                ..Default::default()
            },
        );
        for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            send_msg(
                &mut host,
                MSG {
                    message,
                    lParam: blank,
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            host.runtime.presentation_builds(),
            builds,
            "snapshot rebuilt after pointer tick {step}"
        );
        with_main(&mut host, |host, window| host.blink_caret(window));
        assert_eq!(
            host.runtime.presentation_builds(),
            builds,
            "snapshot rebuilt after blink {step}"
        );
    }
    assert_eq!(
        (
            host.runtime.binding_evaluations(),
            host.runtime.memo_recomputes(),
        ),
        counters,
        "pointer and blink ticks inside the same row window leave runtime counters flat"
    );
    // 滚轮跨过行边界时窗口推进；每次事件至多重建一次快照（一帧两遍场景）。
    let before_wheel = host.runtime.presentation_builds();
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEWHEEL,
            wParam: WPARAM(((-120i16 as u16) as usize) << 16),
            ..Default::default()
        },
    );
    assert!(
        host.scene(MAIN).expect("scene").scroll_offset() > 0,
        "the wheel tick really scrolled"
    );
    let builds = host.runtime.presentation_builds();
    assert!(
        builds <= before_wheel + 1,
        "crossing a row boundary rebuilds the snapshot at most once"
    );
    let post_wheel_counters = (
        host.runtime.binding_evaluations(),
        host.runtime.memo_recomputes(),
    );
    // 新窗口内继续指针/闪烁瞬态：再次完全复用快照。
    for step in 0..10 {
        send_msg(
            &mut host,
            MSG {
                message: WM_MOUSEMOVE,
                lParam: lparam,
                ..Default::default()
            },
        );
        for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
            send_msg(
                &mut host,
                MSG {
                    message,
                    lParam: blank,
                    ..Default::default()
                },
            );
        }
        with_main(&mut host, |host, window| host.blink_caret(window));
        assert_eq!(
            host.runtime.presentation_builds(),
            builds,
            "the new row window reuses its snapshot after tick {step}"
        );
    }
    assert_eq!(
        (
            host.runtime.binding_evaluations(),
            host.runtime.memo_recomputes(),
        ),
        post_wheel_counters,
        "post-wheel pointer and blink ticks leave runtime counters flat"
    );
    let after: Vec<NodeId> = host
        .runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .map(SnapshotElement::id)
        .collect();
    assert_ne!(
        before, after,
        "crossing a row boundary remounts the visible rows"
    );
}

/// 测试线程按住 Ctrl+Alt（AltGr 在 Windows 上的表现），析构时恢复。
struct AltGrPressed {
    previous: [u8; 256],
}

impl AltGrPressed {
    fn press() -> Self {
        let mut previous = [0u8; 256];
        // 安全：缓冲区由本地数组提供。
        unsafe { GetKeyboardState(&mut previous) }.expect("save the keyboard state");
        let mut pressed = [0u8; 256];
        pressed[VK_CONTROL.0 as usize] = 0x80;
        pressed[VK_MENU.0 as usize] = 0x80;
        // 安全：缓冲区由本地数组提供；测试线程与消息循环同一线程。
        unsafe { SetKeyboardState(&pressed) }.expect("press AltGr");
        Self { previous }
    }
}

impl Drop for AltGrPressed {
    fn drop(&mut self) {
        // 安全：恢复测试线程自己的键盘状态。
        let _ = unsafe { SetKeyboardState(&self.previous) };
    }
}

#[component]
fn HostFocusFlushWindow(runs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="victim"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >"Victim"</button>
            <button aria:label="ok" on:click={move || runs.set(runs.get() + 1)}>"OK"</button>
            <Show when={when}><HostFlushBomb /></Show>
        </view>
    }
}

fn focus_flush_host(runs: &Rc<Cell<u32>>) -> Host {
    let mut runtime = Runtime::new();
    let runs = Rc::clone(runs);
    runtime
        .declare_windows(move |catalog| {
            let runs = Rc::clone(&runs);
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                let runs = Rc::clone(&runs);
                view! { <HostFocusFlushWindow runs={runs} /> }
            })?;
            catalog.window(WindowSpec::new("second"), |_| {
                view! { <text>"second"</text> }
            })?;
            Ok(())
        })
        .expect("declare the focus flush windows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.show("second").expect("show the second window");
    host.render().expect("render the first frame");
    host
}

fn flush_failure_diagnostic(host: &mut Host, wanted: &str) -> bool {
    host.take_diagnostics()
        .iter()
        .filter_map(HostDiagnostic::note)
        .any(|message| message.contains("factory failed") && message.contains(wanted))
}

#[test]
fn a_focus_turn_flush_failure_is_a_diagnostic_and_the_loop_continues() {
    let runs = Rc::new(Cell::new(0));
    let mut host = focus_flush_host(&runs);

    let failure = dispatch_msg_in(
        &mut host,
        MAIN,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_TAB.0 as usize),
            lParam: LPARAM(0),
            ..Default::default()
        },
    );
    assert!(
        failure.is_none(),
        "the focus flush failure cannot end the message loop: {failure:?}"
    );
    assert!(
        flush_failure_diagnostic(&mut host, "focus flush boom"),
        "the focus turn failure is surfaced as a diagnostic"
    );

    // 同一循环继续处理下一条消息：焦点移到 OK 并按 Enter 激活它。
    host.runtime.focus("ok").expect("focus the next target");
    let failure = dispatch_msg_in(
        &mut host,
        MAIN,
        MSG {
            message: WM_KEYDOWN,
            wParam: WPARAM(VK_RETURN.0 as usize),
            lParam: LPARAM(0x1C << 16),
            ..Default::default()
        },
    );
    assert!(
        failure.is_none(),
        "the next keydown is processed: {failure:?}"
    );
    assert_eq!(runs.get(), 1, "the next message reaches its handler");
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
    assert!(
        host.hwnd("second").is_some(),
        "the other window stays alive"
    );
}

#[component]
fn HostBlurFlushWindow(runs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="victim"
                on:blur={move |_event: BlurEvent| open.set(true)}
            >"Victim"</button>
            <button
                aria:label="other"
                on:click={move || runs.set(runs.get() + 1)}
            >"Other"</button>
            <Show when={when}><HostFlushBomb /></Show>
        </view>
    }
}

#[test]
fn a_blur_turn_flush_failure_is_a_diagnostic_and_the_loop_continues() {
    let runs = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    let run_count = Rc::clone(&runs);
    runtime
        .declare_windows(move |catalog| {
            let runs = Rc::clone(&run_count);
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                let runs = Rc::clone(&runs);
                view! { <HostBlurFlushWindow runs={runs} /> }
            })?;
            Ok(())
        })
        .expect("declare the blur flush window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");
    host.runtime.focus("victim").expect("focus the victim");

    let failure = click_label_in_result(&mut host, MAIN, "other");
    assert!(
        failure.is_none(),
        "the blur flush failure cannot end the message loop: {failure:?}"
    );
    assert!(
        flush_failure_diagnostic(&mut host, "focus flush boom"),
        "the blur turn failure is surfaced as a diagnostic"
    );
    assert_eq!(
        runs.get(),
        1,
        "the press continues to its click after the contained blur failure"
    );
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
}

#[component]
fn HostPressFlushWindow(runs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <view
                aria:label="row"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >
                <view aria:label="child"><text>"Child"</text></view>
            </view>
            <button aria:label="ok" on:click={move || runs.set(runs.get() + 1)}>"OK"</button>
            <Show when={when}><HostFlushBomb /></Show>
        </view>
    }
}

#[component]
fn AccessKeyProbe(clicks: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let save = Rc::clone(&clicks);
    let open = Rc::clone(&clicks);
    view! {
        <view>
            <button
                aria:label="Save"
                access-key="s"
                on:click={move || save.set(save.get() + 1)}
            >"Save"</button>
            <button
                aria:label="Open"
                access-key="o"
                on:click={move || open.set(open.get() + 1)}
            >"Open"</button>
        </view>
    }
}

fn open_access_key_probe() -> (Host, Rc<Cell<u32>>) {
    let clicks = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    let probe = Rc::clone(&clicks);
    runtime
        .declare_windows(move |catalog| {
            let probe = Rc::clone(&probe);
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 160), move |_| {
                let probe = Rc::clone(&probe);
                view! { <AccessKeyProbe clicks={probe} /> }
            })?;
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

fn send_menu_key(host: &mut Host, message: u32, key: VIRTUAL_KEY) {
    send_msg(
        host,
        MSG {
            message,
            wParam: WPARAM(key.0 as usize),
            ..Default::default()
        },
    );
}

#[test]
fn alt_shows_and_hides_access_key_underlines_and_focus_loss_hides_them() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_MENU as ALTMENU;
    let (mut host, _) = open_access_key_probe();
    assert_eq!(access_key_underlines(&host), 0);

    send_menu_key(&mut host, WM_SYSKEYDOWN, ALTMENU);
    host.render().expect("alt-down frame");
    assert!(
        access_key_underlines(&host) >= 2,
        "both declared access keys underline while Alt is held"
    );
    assert!(host.windows[MAIN].access_keys_visible);

    send_menu_key(&mut host, WM_SYSKEYUP, ALTMENU);
    host.render().expect("alt-up frame");
    assert_eq!(access_key_underlines(&host), 0);
    assert!(!host.windows[MAIN].access_keys_visible);

    send_menu_key(&mut host, WM_SYSKEYDOWN, ALTMENU);
    host.render().expect("alt-down frame");
    assert!(host.windows[MAIN].access_keys_visible);
    send_msg(
        &mut host,
        MSG {
            message: WM_KILLFOCUS,
            ..Default::default()
        },
    );
    host.render().expect("focus-loss frame");
    assert!(
        !host.windows[MAIN].access_keys_visible,
        "window blur ends the mnemonic display"
    );
    assert_eq!(access_key_underlines(&host), 0);
}

#[test]
fn alt_letter_activates_a_window_access_key_through_the_keydown_path() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_MENU as ALTMENU, VK_S as SYS_S};
    let (mut host, clicks) = open_access_key_probe();
    send_menu_key(&mut host, WM_SYSKEYDOWN, ALTMENU);
    send_menu_key(&mut host, WM_SYSKEYDOWN, SYS_S);
    assert_eq!(clicks.get(), 1, "Alt+S activates the Save button");
    send_menu_key(&mut host, WM_SYSKEYUP, ALTMENU);
    host.render().expect("settled frame");
    assert_eq!(access_key_underlines(&host), 0);
}

#[test]
fn a_native_menu_window_leaves_alt_to_the_os() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_MENU as ALTMENU;
    let clicks = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    let probe = Rc::clone(&clicks);
    runtime
        .declare_windows(move |catalog| {
            let probe = Rc::clone(&probe);
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(320, 160),
                move |window| {
                    window.on_command("noop", |_| {}).expect("register noop");
                    let probe = Rc::clone(&probe);
                    view! { <AccessKeyProbe clicks={probe} /> }
                },
            )?;
            catalog.menu(MAIN, MenuSpec::new().command("noop", "Noop"))?;
            Ok(())
        })
        .expect("declare the menu probe");
    runtime.show(MAIN).expect("show the menu probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the menu host");
    host.render().expect("render the menu probe");

    let hwnd = host.hwnd(MAIN).expect("a live window");
    assert!(
        !host.claims_system_key(hwnd, WM_SYSKEYDOWN, WPARAM(ALTMENU.0 as usize)),
        "a native menu owns Alt"
    );
    with_main(&mut host, |host, window| {
        host.system_key_down_full(window, ALTMENU, false, false, false)?;
        host.system_key_down_full(window, VK_S, false, false, false)?;
        Ok(())
    });
    assert!(
        !host.windows[MAIN].access_keys_visible,
        "native menu windows do not show in-window mnemonics"
    );
    assert_eq!(clicks.get(), 0, "the native menu owns the Alt combination");
}

#[test]
fn a_pointer_press_focus_flush_failure_is_a_diagnostic_and_the_loop_continues() {
    let runs = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    let run_count = Rc::clone(&runs);
    runtime
        .declare_windows(move |catalog| {
            let runs = Rc::clone(&run_count);
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                let runs = Rc::clone(&runs);
                view! { <HostPressFlushWindow runs={runs} /> }
            })?;
            Ok(())
        })
        .expect("declare the press flush window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");

    let failure = click_label_in_result(&mut host, MAIN, "child");
    assert!(
        failure.is_none(),
        "the press focus failure cannot end the message loop: {failure:?}"
    );
    assert!(
        flush_failure_diagnostic(&mut host, "focus flush boom"),
        "the press turn failure is surfaced as a diagnostic"
    );

    let failure = click_label_in_result(&mut host, MAIN, "ok");
    assert!(
        failure.is_none(),
        "the next click is processed: {failure:?}"
    );
    assert_eq!(runs.get(), 1, "the next message reaches its handler");
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
}

#[component]
fn DragOverTarget() -> MountResult<MountPlan> {
    view! {
        <view
            aria:label="zone"
            class="bg-surface data-drag-over:bg-primary"
            style:width={once(px(160.0))}
            style:height={once(px(80.0))}
        />
    }
}

#[test]
fn ole_drag_hover_marks_the_hit_element_and_expires() {
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(300, 200), |_| {
                view! { <DragOverTarget /> }
            })?;
            Ok(())
        })
        .expect("declare the drag-over window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    let zone = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("zone")
        .expect("zone")
        .id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(zone)
        .expect("zone geometry")
        .rect();
    let mut point = POINT {
        x: (rect.x + rect.width / 2.0) as i32,
        y: (rect.y + rect.height / 2.0) as i32,
    };
    let hwnd = host.hwnd(MAIN).expect("window handle");
    assert!(
        unsafe { ClientToScreen(hwnd, &mut point) }.as_bool(),
        "client point converts to screen coordinates"
    );

    {
        let window = host.windows.get_mut(MAIN).expect("window");
        crate::host::input::apply_drag_hover(window, Some((point.x, point.y)));
        assert_eq!(window.drag_over, Some(zone), "the OLE point hits the zone");
    }
    host.render().expect("the drag-over frame");
    let accent = Theme::light()
        .color(ColorToken::Primary)
        .expect("primary token");
    assert_eq!(
        host.scene(MAIN)
            .expect("drag-over scene")
            .node(zone)
            .expect("zone")
            .resolved_style()
            .background(),
        Some(Color::Literal(accent)),
        "drag-over: styles the hit element"
    );

    {
        let window = host.windows.get_mut(MAIN).expect("window");
        crate::host::input::apply_drag_hover(window, None);
        assert_eq!(window.drag_over, None, "leaving clears the transient");
    }
    host.render().expect("the cleared frame");
    let surface = Theme::light()
        .color(ColorToken::Surface)
        .expect("surface token");
    assert_eq!(
        host.scene(MAIN)
            .expect("cleared scene")
            .node(zone)
            .expect("zone")
            .resolved_style()
            .background(),
        Some(Color::Literal(surface)),
        "clearing the transient restores the base paint"
    );
}

/// 触发器打开一个带进入过渡的锚定 overlay。
#[component]
fn OverlaySettleProbe() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button aria:label="Trigger" on:click={move || open.set(true)}>"Trigger"</button>
            <overlay
                class="transition duration-150"
                side="bottom"
                open={memo(move || open.get())}
            >
                <view
                    class="p-2 bg-surface"
                    style:width={once(px(80.0))}
                    style:height={once(px(40.0))}
                >
                    <text class="text-sm">"Menu"</text>
                </view>
            </overlay>
        </view>
    }
}

#[test]
fn an_open_overlay_settles_while_the_pointer_rests_on_its_trigger() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <OverlaySettleProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the overlay settle window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");

    click_label_in(&mut host, MAIN, "Trigger");
    // 进入动画在点击被处理时的那一帧开始计时，宿主按真实经过时间推进动画时钟；
    // 慢机器上这一帧可能已越过 100ms 的进入过渡，断言要观察的是过渡已经开始。
    host.windows.get_mut(MAIN).expect("window").motion_clock = None;
    host.render().expect("render the opened overlay");
    assert!(
        host.scene(MAIN).expect("scene").is_animating(),
        "opening an overlay starts its enter transition"
    );

    // 指针停在触发器上：悬停目标每帧重命中，进入过渡不得因此反复重启。
    let trigger = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Trigger")
        .expect("trigger")
        .id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(trigger)
        .expect("trigger geometry")
        .rect();
    let point = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let window = host.windows.get_mut(MAIN).expect("window");
    window.pointer = Some(point);
    window.hovered = Some(trigger);
    window.paint_requested = true;

    let mut settled = false;
    for _ in 0..20 {
        host.windows
            .get_mut(MAIN)
            .expect("window")
            .scene_cache
            .advance(Duration::from_millis(50));
        host.render().expect("render a motion frame");
        if !host.scene(MAIN).expect("scene").is_animating() {
            settled = true;
            break;
        }
    }
    assert!(
        settled,
        "the enter transition settles while the pointer rests on the trigger"
    );
}

#[test]
fn stationary_hover_layout_oscillation_locks_and_surfaces_host_diagnostic_once() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(400, 200), |_| {
                view! {
                    <view class="flex flex-col">
                        <view
                            aria:label="EscapingHover"
                            class="w-[100px] h-[40px] bg-[#112233] hover:w-[10px] hover:bg-[#ff0000]"
                        />
                        <view
                            aria:label="StableHover"
                            class="w-[100px] h-[40px] bg-[#223344] hover:bg-[#00ff00]"
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare oscillation window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial frame");
    let _ = host.take_diagnostics();

    let snap = host.runtime.presentation().expect("snapshot");
    let esc_id = snap.find_label("EscapingHover").expect("esc").id();
    let stable_id = snap.find_label("StableHover").expect("stable").id();
    let scene0 = host.scene(MAIN).expect("scene0");
    let esc_rect = scene0.node(esc_id).expect("esc rect").rect();
    let stable_rect = scene0.node(stable_id).expect("stable rect").rect();
    let esc_pt = Point::new(esc_rect.x + 60.0, esc_rect.y + 20.0);
    let stable_pt = Point::new(stable_rect.x + 20.0, stable_rect.y + 20.0);

    let root_id = snap.roots()[0].id().expect("root element");
    // 1. 移入逃逸元素并渲染：两遍收敛检测到振荡 -> 锁定 hover 并记录 1 条 HostDiagnosticKind::HoverOscillation。
    {
        let window = host.windows.get_mut(MAIN).expect("window");
        window.pointer = Some(esc_pt);
        window.hovered = Some(esc_id);
        window.paint_requested = true;
    }
    host.render().expect("render oscillation frame");
    assert_eq!(
        host.windows[MAIN].hovered,
        Some(root_id),
        "oscillating hover must lock stably off the escaping element"
    );
    let diags = host.take_diagnostics();
    assert_eq!(
        diags.len(),
        1,
        "first oscillation must surface exactly one host diagnostic, got {diags:?}"
    );
    assert_eq!(diags[0].window(), Some(MAIN));
    let osc = diags[0]
        .hover_oscillation()
        .expect("diagnostic must be HoverOscillation");
    assert_eq!(osc.initial_candidate(), Some(esc_id));
    assert_eq!(osc.locked_hover(), Some(root_id));

    // 2. 静止指针强制重绘：保持锁定，0 次翻转，不重复发诊断。
    host.windows.get_mut(MAIN).expect("window").paint_requested = true;
    host.render().expect("repeat stationary render");
    assert_eq!(host.windows[MAIN].hovered, Some(root_id));
    assert!(
        host.take_diagnostics().is_empty(),
        "stationary repaint must not emit duplicate hover oscillation diagnostics"
    );

    // 3. 指针移动到稳定目标：自动解锁并正常激活 :hover。
    {
        let window = host.windows.get_mut(MAIN).expect("window");
        window.pointer = Some(stable_pt);
        window.hovered = Some(stable_id);
        window.paint_requested = true;
    }
    host.render().expect("render moved pointer");
    assert_eq!(
        host.windows[MAIN].hovered,
        Some(stable_id),
        "moving pointer unlocks and activates stable hover target"
    );
    assert!(host.take_diagnostics().is_empty());

    // 4. 指针从振荡点移到空白根区域（命中同一 locked_hover=root）再回到振荡点：必须自动解锁并重新检测。
    let root_pt = Point::new(esc_rect.x + 180.0, esc_rect.y + 20.0);
    {
        let window = host.windows.get_mut(MAIN).expect("window");
        window.pointer = Some(esc_pt);
        window.hovered = Some(esc_id);
        window.paint_requested = true;
    }
    host.render().expect("re-lock oscillation");
    assert_eq!(host.take_diagnostics().len(), 1);
    assert!(host.windows[MAIN].hover_convergence.is_locked());

    let scale = host.scene(MAIN).expect("scene").viewport().scale();
    let pack = |p: Point| {
        let px = (p.x * scale).round() as i16 as u16 as isize;
        let py = (p.y * scale).round() as i16 as u16 as isize;
        LPARAM((py << 16) | px)
    };
    let mut moved_win = host.windows.remove(MAIN).expect("remove main");
    let move_res = host.pointer_moved(&mut moved_win, WPARAM(0), pack(root_pt));
    host.windows.insert(MAIN, moved_win);
    move_res.expect("pointer_moved to root area");
    assert!(
        !host.windows[MAIN].hover_convergence.is_locked(),
        "moving pointer to another coordinate on the same locked target must unlock immediately"
    );

    let mut back_win = host.windows.remove(MAIN).expect("remove main");
    let back_res = host.pointer_moved(&mut back_win, WPARAM(0), pack(esc_pt));
    host.windows.insert(MAIN, back_win);
    back_res.expect("pointer_moved back to escaping box");
    assert!(
        host.windows[MAIN].paint_requested,
        "returning to oscillating box after unlock must schedule repaint"
    );
    host.render().expect("re-enter oscillation frame");
    assert_eq!(
        host.take_diagnostics().len(),
        1,
        "re-entering oscillating box after unlock must surface a fresh diagnostic"
    );
}

#[test]
fn pass2_hover_layout_shift_clears_stale_press_and_resyncs_hover() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(400, 200), |_| {
                view! {
                    <view class="flex flex-row w-[400px] h-[200px]">
                        <view
                            aria:label="ParentP"
                            class="group flex flex-row h-[40px] bg-[#111111]"
                            on:click={|| {}}
                        >
                            // 初始宽 10px（指针在 x=60 命中 ParentP 其余区域）；
                            // Pass 1（ParentP 悬停）经 group-hover 展开到 100px 使指针落到 ChildC（click_target 仍为 ParentP）；
                            // Pass 2（ChildC 自身悬停）经 hover:w-[10px] 收缩，使外部 TargetD 滑到 x=60 指针下。
                            <view
                                aria:label="ChildC"
                                class="w-[10px] h-[40px] group-hover:w-[100px] hover:w-[10px]"
                            />
                            <view
                                aria:label="TailP"
                                class="w-[90px] h-[40px] group-hover:w-[0px]"
                            />
                        </view>
                        <button
                            aria:label="TargetD"
                            class="w-[100px] h-[40px] bg-[#223344] hover:bg-[#00ff00]"
                            on:click={|| {}}
                        >"D"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare pass2 press window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial frame");

    let snap = host.runtime.presentation().expect("snapshot");
    let parent_p = snap.find_label("ParentP").expect("P").id();
    let tail_p = snap.find_label("TailP").expect("TailP").id();
    let target_d = snap.find_label("TargetD").expect("D").id();
    let scene0 = host.scene(MAIN).expect("scene0");
    let p_rect = scene0.node(parent_p).expect("P rect").rect();
    // 指针位于 x=60：帧 0 命中 TailP（ParentP 后代，click_target = ParentP）。
    let pt = Point::new(p_rect.x + 60.0, p_rect.y + 20.0);
    assert_eq!(host.hover_hit_at(scene0, pt), Some(tail_p));

    {
        let window = host.windows.get_mut(MAIN).expect("window");
        window.pointer = Some(pt);
        window.hovered = Some(parent_p);
        window.pressed = Some(parent_p);
        window.paint_requested = true;
    }
    host.render().expect("render pass2 press revalidation");

    let win = &host.windows[MAIN];
    let final_scene = host.scene(MAIN).expect("final scene");
    assert_eq!(
        win.pressed, None,
        "stale press must be cleared when pass-2 hover layout shift moves {target_d:?} under pointer"
    );
    let final_hit = host.hover_hit_at(final_scene, pt);
    if !win.hover_convergence.is_locked() {
        assert_eq!(
            win.hovered, final_hit,
            "converged hovered state must strictly match final committed scene hit target"
        );
    }
}

#[test]
fn fast_node_path_preserves_dom_ancestors_across_lifted_overlay_root() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("Overlay Path")
                    .sized(320, 240),
                |_| {
                    view! {
                        <view aria:label="HostRoot" class="w-[320px] h-[240px]">
                            <view aria:label="OverlayOwner" class="group w-[200px] h-[100px]">
                                <overlay aria:label="LiftedPopup" open={true}>
                                    <button
                                        aria:label="PopupAction"
                                        class="w-[80px] h-[32px]"
                                        on:click={|| {}}
                                    >"Go"</button>
                                </overlay>
                            </view>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare overlay path window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("render overlay scene");

    let snap = host.runtime.presentation().expect("snapshot");
    let root_id = snap.find_label("HostRoot").expect("root").id();
    let owner_id = snap.find_label("OverlayOwner").expect("owner").id();
    let popup_id = snap.find_label("LiftedPopup").expect("popup").id();
    let action_id = snap.find_label("PopupAction").expect("action").id();

    let scene = host.scene(MAIN).expect("committed scene");
    assert_eq!(
        scene
            .node(popup_id)
            .and_then(zenui_render::SceneElement::parent),
        None,
        "lifted <overlay> root has parent() == None in Scene"
    );

    with_main(&mut host, |_host, window| {
        window.hovered = Some(action_id);
        window.last_interaction_key = None;
        crate::host::input::refresh_interaction_paths(&snap, window, None);
        Ok(())
    });

    let hover_path = host.windows[MAIN].interaction.hover_path();
    assert_eq!(
        hover_path,
        &[action_id, popup_id, owner_id, root_id],
        "fast_node_path must append DOM ancestors above lifted overlay root"
    );
}

#[test]
fn host_window_ex_style_preserves_redirection_bitmap_for_menu_bar_windows() {
    assert_eq!(
        crate::host::window::host_window_ex_style(false),
        WS_EX_NOREDIRECTIONBITMAP
    );
    assert_eq!(
        crate::host::window::host_window_ex_style(true),
        WINDOW_EX_STYLE(0)
    );
}

#[test]
fn ime_point_cache_resets_on_composition_start_and_cancel() {
    let mut host = open_host();
    host.render().expect("render host");
    with_main(&mut host, |host, window| {
        window.last_ime_point = Some(POINT { x: 42, y: 18 });
        host.ime_start(window)?;
        assert_eq!(
            window.last_ime_point, None,
            "ime_start must clear cached IME anchor for new composition sessions"
        );
        window.last_ime_point = Some(POINT { x: 42, y: 18 });
        host.ime_cancel(window)?;
        assert_eq!(
            window.last_ime_point, None,
            "ime_cancel must unconditionally clear cached IME anchor"
        );
        Ok(())
    });
}

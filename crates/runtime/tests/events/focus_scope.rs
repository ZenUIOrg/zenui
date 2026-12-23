#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

thread_local! {
    /// 每个测试线程自己的事件日志；处理器不捕获任何外部状态。
    static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn push(entry: &'static str) {
    LOG.with(|log| log.borrow_mut().push(entry));
}

fn take_log() -> Vec<&'static str> {
    LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

fn label_id(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn focused_label(app: &Runtime) -> Option<String> {
    app.focused().and_then(|info| info.label)
}

fn enter(app: &mut Runtime, node: NodeId) -> TurnReport {
    app.dispatch_intent(Intent::keydown(node, Key::Enter, Modifiers::default()))
        .expect("enter turn")
}

fn tab(app: &mut Runtime, node: NodeId, shift: bool) -> TurnReport {
    app.dispatch_intent(Intent::keydown(
        node,
        Key::Tab,
        Modifiers::new(shift, false, false, false),
    ))
    .expect("tab turn")
}

fn show_window(app: &mut Runtime) -> WindowCtx {
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <ModalApp /> }
        })?;
        Ok(())
    })
    .expect("declare the modal window");
    app.show("main").expect("show the modal window")
}

/// 背景按钮、触发按钮与一个模态 dialog。
#[component]
fn ModalApp() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button
                aria:label="trigger"
                on:focus={move |_event: FocusEvent| push("trigger-focus")}
                on:click={move || open.set(true)}
            >"Open"</button>
            <button
                aria:label="background"
                on:click={move || push("background-click")}
                on:wheel={move |_event: &mut WheelEvent| push("background-wheel")}
            >"Background"</button>
            <Show when={open}>
                <ModalDialog open={open} />
            </Show>
        </view>
    }
}

#[component]
fn ModalDialog(open: Signal<bool>) -> MountResult<MountPlan> {
    view! {
        <view role="dialog" modal={true} aria:label="dialog">
            <button
                aria:label="first"
                on:focus={move |_event: FocusEvent| push("first-focus")}
            >"First"</button>
            <button aria:label="second">"Second"</button>
            <button
                aria:label="close"
                on:blur={move |_event: BlurEvent| push("close-blur")}
                on:click={move || open.set(false)}
            >"Close"</button>
        </view>
    }
}

fn open_modal(app: &mut Runtime) {
    let trigger = label_id(app, "trigger");
    app.focus_node(trigger).expect("focus the trigger");
    enter(app, trigger);
    assert_eq!(
        focused_label(app).as_deref(),
        Some("first"),
        "opening the modal moves focus to the first focusable element"
    );
}

#[test]
fn opening_a_modal_moves_focus_and_closing_restores_the_trigger() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let _window = show_window(&mut app);

    open_modal(&mut app);
    assert_eq!(take_log(), ["trigger-focus", "first-focus"]);

    // Tab 只在 topmost 作用域内循环：first -> second -> close -> first。
    let first = label_id(&app, "first");
    tab(&mut app, first, false);
    assert_eq!(focused_label(&app).as_deref(), Some("second"));
    let second = label_id(&app, "second");
    tab(&mut app, second, false);
    assert_eq!(focused_label(&app).as_deref(), Some("close"));
    let close = label_id(&app, "close");
    tab(&mut app, close, false);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("first"),
        "Tab wraps inside the modal scope and never reaches the background"
    );
    tab(&mut app, first, true);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("close"),
        "Shift+Tab wraps backwards inside the scope"
    );

    let _ = take_log();
    let close = label_id(&app, "close");
    enter(&mut app, close);
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("dialog")
            .is_none()
    );
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("trigger"),
        "closing restores the focus that opened the scope"
    );
    assert_eq!(
        take_log(),
        ["trigger-focus"],
        "the unmounted dialog does not receive a blur; only the restored trigger is focused"
    );
}

#[test]
fn the_modal_background_is_inert_for_focus_pointer_and_uia_actions() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = show_window(&mut app);
    open_modal(&mut app);
    let _ = take_log();
    assert!(app.has_modal_scope());
    let target = WindowTarget::new(window.runtime_id(), window.activation_id());

    let background = label_id(&app, "background");
    assert_eq!(
        app.focus_node(background),
        Err(DispatchError::Inert(background)),
        "focus cannot escape to the background"
    );
    assert_eq!(
        app.click_node(background),
        Err(DispatchError::Inert(background)),
        "UIA/direct actions on the background are rejected"
    );
    assert_eq!(
        app.set_active_descendant_node(background, None),
        Err(DispatchError::Inert(background))
    );
    assert_eq!(
        app.keydown_node(background, Key::Character('a')),
        Err(DispatchError::Inert(background)),
        "keyboard dispatch cannot target the background"
    );
    assert_eq!(
        app.change_node(background, true),
        Err(DispatchError::Inert(background))
    );

    // 指针命中背景不派发任何事件。
    let rect = Rect::new(0.0, 0.0, 100.0, 30.0);
    let path = HitPath::new(vec![HitLevel::new(background, rect)]);
    let down = PointerInput::new(
        PointerEventKind::Down,
        1,
        PointerType::Mouse,
        Point::new(10.0, 10.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_buttons(PointerButtons::new(true, false, false))
    .with_hit_path(Some(path.clone()));
    app.dispatch_pointer(down).expect("inert pointer down");
    let up = PointerInput::new(
        PointerEventKind::Up,
        1,
        PointerType::Mouse,
        Point::new(10.0, 10.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_hit_path(Some(path));
    app.dispatch_pointer(up).expect("inert pointer up");
    assert!(take_log().is_empty(), "the background handlers never run");

    // 背景与模态内的滚轮都阻止窗口滚动默认。
    let wheel = WheelInput::new(WheelDelta::new(0.0, -1.0), Point::new(10.0, 10.0))
        .with_window(target)
        .with_hit_path(Some(HitPath::new(vec![HitLevel::new(background, rect)])));
    let report = app.dispatch_wheel(wheel).expect("inert wheel");
    assert!(report.outcome().prevent_default());
    let first = label_id(&app, "first");
    let wheel = WheelInput::new(WheelDelta::new(0.0, -1.0), Point::new(10.0, 10.0))
        .with_window(target)
        .with_hit_path(Some(HitPath::new(vec![HitLevel::new(first, rect)])));
    let report = app.dispatch_wheel(wheel).expect("modal wheel");
    assert!(
        report.outcome().prevent_default(),
        "the modal locks the window scroll default"
    );
    assert!(
        take_log().is_empty(),
        "wheel handlers in the background never run"
    );

    // 滚动键同样被默认动作阻止。
    let report = app
        .dispatch_intent(Intent::keydown(first, Key::PageDown, Modifiers::default()))
        .expect("page down turn");
    assert!(report.outcome().prevent_default());
}

#[test]
fn tab_index_orders_tab_stops_and_skip_keeps_programmatic_focus() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <button aria:label="natural">"Natural"</button>
                    <button aria:label="third" tab-index="3">"Third"</button>
                    <button aria:label="second" tab-index="2">"Second"</button>
                    <button aria:label="skipped" tab-index="-1">"Skipped"</button>
                    <button aria:label="bool-skip" tab-index={false}>"Bool skip"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the tab order window");
    app.show("main").expect("show the tab order window");

    let natural = label_id(&app, "natural");
    app.focus_node(natural).expect("focus natural");
    tab(&mut app, natural, false);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("second"),
        "positive tab-index comes before the natural order"
    );
    let second = label_id(&app, "second");
    tab(&mut app, second, false);
    assert_eq!(focused_label(&app).as_deref(), Some("third"));
    let third = label_id(&app, "third");
    tab(&mut app, third, false);
    assert_eq!(focused_label(&app).as_deref(), Some("natural"));

    let skipped = label_id(&app, "skipped");
    app.focus_node(skipped)
        .expect("a skipped element is still programmatically focusable");
    assert_eq!(focused_label(&app).as_deref(), Some("skipped"));
    tab(&mut app, skipped, false);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("second"),
        "a skipped element does not participate in Tab traversal"
    );

    let bool_skip = label_id(&app, "bool-skip");
    assert!(app.focus_node(bool_skip).is_ok());
    tab(&mut app, bool_skip, false);
    assert_eq!(focused_label(&app).as_deref(), Some("second"));
}

/// 外层 scope 里再打开内层 scope。
#[component]
fn NestedApp() -> MountResult<MountPlan> {
    let outer = signal(false);
    let inner = signal(false);
    view! {
        <view>
            <button aria:label="launch" on:click={move || outer.set(true)}>"Launch"</button>
            <Show when={outer}>
                <OuterDialog outer={outer} inner={inner} />
            </Show>
        </view>
    }
}

#[component]
fn OuterDialog(outer: Signal<bool>, inner: Signal<bool>) -> MountResult<MountPlan> {
    view! {
        <view role="dialog" modal={true} aria:label="outer-dialog">
            <button aria:label="outer-first">"Outer first"</button>
            <button aria:label="open-inner" on:click={move || inner.set(true)}>"Open inner"</button>
            <button aria:label="outer-last">"Outer last"</button>
            <button aria:label="close-outer" on:click={move || outer.set(false)}>"Close outer"</button>
            <Show when={inner}>
                <InnerDialog inner={inner} />
            </Show>
        </view>
    }
}

#[component]
fn InnerDialog(inner: Signal<bool>) -> MountResult<MountPlan> {
    view! {
        <view role="dialog" modal={true} aria:label="inner-dialog">
            <button aria:label="inner-first">"Inner first"</button>
            <button aria:label="inner-close" on:click={move || inner.set(false)}>"Close inner"</button>
        </view>
    }
}

#[test]
fn nested_scopes_lock_traversal_to_the_topmost_and_restore_in_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <NestedApp /> }
        })?;
        Ok(())
    })
    .expect("declare the nested window");
    let window = app.show("main").expect("show the nested window");

    let launch = label_id(&app, "launch");
    app.focus_node(launch).expect("focus launch");
    enter(&mut app, launch);
    assert_eq!(focused_label(&app).as_deref(), Some("outer-first"));
    assert_eq!(
        app.topmost_modal_root_in(window).expect("the outer scope"),
        Some(label_id(&app, "outer-dialog")),
        "the outer dialog is the topmost root while it is the only scope"
    );

    let outer_first = label_id(&app, "outer-first");
    tab(&mut app, outer_first, false);
    assert_eq!(focused_label(&app).as_deref(), Some("open-inner"));
    let open_inner = label_id(&app, "open-inner");
    enter(&mut app, open_inner);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("inner-first"),
        "the inner modal takes focus"
    );
    assert_eq!(
        app.topmost_modal_root_in(window).expect("the inner scope"),
        Some(label_id(&app, "inner-dialog")),
        "nested scopes expose the last opened root to host reveal"
    );

    let inner_first = label_id(&app, "inner-first");
    tab(&mut app, inner_first, false);
    assert_eq!(focused_label(&app).as_deref(), Some("inner-close"));
    let inner_close = label_id(&app, "inner-close");
    tab(&mut app, inner_close, false);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("inner-first"),
        "Tab wraps inside the inner scope only"
    );

    enter(&mut app, inner_close);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("open-inner"),
        "closing the inner scope restores its trigger inside the outer scope"
    );
    let open_inner = label_id(&app, "open-inner");
    tab(&mut app, open_inner, false);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("outer-last"),
        "the outer scope traversal resumes after the inner one closes"
    );

    let close_outer = label_id(&app, "close-outer");
    app.focus_node(close_outer).expect("focus close outer");
    enter(&mut app, close_outer);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("launch"),
        "closing the outer scope restores the background trigger"
    );
}

/// 打开 dialog 的同一个处理器卸载触发按钮：关闭时恢复目标是失效引用。
#[component]
fn StaleTriggerApp() -> MountResult<MountPlan> {
    let open = signal(false);
    let trigger_visible = signal(true);
    view! {
        <view>
            <Show when={trigger_visible}>
                <button
                    aria:label="launch"
                    on:click={move || {
                        trigger_visible.set(false);
                        open.set(true);
                    }}
                >"Launch"</button>
            </Show>
            <button aria:label="other">"Other"</button>
            <Show when={open}>
                <view role="dialog" modal={true} aria:label="dialog">
                    <button aria:label="first">"First"</button>
                    <button
                        aria:label="close"
                        on:click={move || open.set(false)}
                    >"Close"</button>
                </view>
            </Show>
        </view>
    }
}

#[test]
fn a_stale_restore_target_is_an_explicit_diagnostic_without_fallback() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StaleTriggerApp /> })
        .expect("mount the stale trigger app");
    let launch = label_id(&app, "launch");
    app.focus_node(launch).expect("focus launch");
    enter(&mut app, launch);
    assert_eq!(focused_label(&app).as_deref(), Some("first"));

    let close = label_id(&app, "close");
    enter(&mut app, close);
    assert_eq!(
        app.focused(),
        None,
        "focus is not restored to a neighbouring element"
    );
    let diagnostics = app.take_diagnostics();
    assert_eq!(
        diagnostics,
        [RuntimeDiagnostic::FocusRestoreStale { node: launch }],
        "the stale trigger is reported explicitly"
    );
}

/// 可见焦点日志：验证窗口关闭不向已卸载 UI 派发焦点事件。
#[component]
fn WindowModal() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button aria:label="launch" on:click={move || open.set(true)}>"Launch"</button>
            <Show when={open}>
                <WindowDialog />
            </Show>
        </view>
    }
}

#[component]
fn WindowDialog() -> MountResult<MountPlan> {
    view! {
        <view role="dialog" modal={true} aria:label="dialog">
            <button
                aria:label="first"
                on:focus={move |_event: FocusEvent| push("first-focus")}
                on:blur={move |_event: BlurEvent| push("first-blur")}
            >"First"</button>
        </view>
    }
}

#[test]
fn closing_a_window_with_an_open_scope_drops_focus_without_events() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <WindowModal /> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let launch = label_id(&app, "launch");
    app.focus_node(launch).expect("focus launch");
    enter(&mut app, launch);
    assert_eq!(focused_label(&app).as_deref(), Some("first"));
    assert!(app.has_modal_scope_in(window).expect("modal query"));
    assert_eq!(take_log(), ["first-focus"]);

    // 隐藏窗口保留树与焦点，但不呈现焦点、不派发事件；重新显示后恢复。
    app.hide(window).expect("hide the window");
    assert_eq!(app.focused(), None);
    assert!(take_log().is_empty());
    let window = app.show("main").expect("show the window again");
    assert_eq!(focused_label(&app).as_deref(), Some("first"));

    app.close_window(window).expect("close the window");
    assert_eq!(app.focused(), None);
    assert_eq!(app.focused_window(), None);
    assert!(
        take_log().is_empty(),
        "closing drops the scope without focus/blur events to unmounted UI"
    );
    assert!(app.take_diagnostics().is_empty());
}

/// combobox 保持焦点，用动态 active descendant 暴露活动项。
#[component]
fn Combo() -> MountResult<MountPlan> {
    let input = element_ref();
    let option_a = element_ref();
    let option_b = element_ref();
    let choose_b = move |_event: &mut ClickEvent| {
        let _ = input.set_active_descendant(option_b);
    };
    let clear = move |_event: &mut ClickEvent| {
        let _ = input.clear_active_descendant();
    };
    view! {
        <view>
            <text-input
                ref={input}
                role="combobox"
                aria:label="combo"
                active-descendant={option_a}
            />
            <view role="list">
                <view ref={option_a} role="listitem" aria:label="option-a">"A"</view>
                <view ref={option_b} role="listitem" aria:label="option-b">"B"</view>
            </view>
            <button aria:label="choose-b" on:click={choose_b}>"B"</button>
            <button aria:label="clear" on:click={clear}>"Clear"</button>
        </view>
    }
}

fn active_descendant(app: &Runtime, label: &str) -> Option<NodeId> {
    let node = label_id(app, label);
    let snapshot = app.presentation().expect("snapshot");
    snapshot
        .node(node)
        .expect("combo node")
        .semantics()
        .relations()
        .and_then(|relations| relations.active_descendant())
}

#[test]
fn active_descendant_is_published_in_the_snapshot_semantics() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Combo /> }).expect("mount the combo");

    let combo = label_id(&app, "combo");
    let option_a = label_id(&app, "option-a");
    let option_b = label_id(&app, "option-b");
    let choose_b = label_id(&app, "choose-b");
    assert_eq!(
        active_descendant(&app, "combo"),
        Some(option_a),
        "the static relation is the initial active descendant"
    );
    app.focus_node(combo).expect("focus the combo");
    app.click_node(choose_b).expect("choose option B");
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("combo"),
        "the active descendant does not move focus"
    );
    assert_eq!(
        active_descendant(&app, "combo"),
        Some(option_b),
        "the dynamic relation is the one UIA and screen readers read"
    );

    let clear = label_id(&app, "clear");
    app.click_node(clear).expect("clear the active descendant");
    assert_eq!(
        active_descendant(&app, "combo"),
        None,
        "once the capability owns the field, clearing does not fall back to the static relation"
    );
}

/// 已挂载但关闭的 overlay 不构成作用域；打开后才锁住背景。
#[component]
fn OverlayModal() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button aria:label="launch" on:click={move || open.set(true)}>"Launch"</button>
            <button aria:label="other">"Other"</button>
            <overlay open={open}>
                <view role="dialog" modal={true} aria:label="dialog">
                    <button aria:label="first">"First"</button>
                    <button
                        aria:label="close"
                        on:click={move || open.set(false)}
                    >"Close"</button>
                </view>
            </overlay>
        </view>
    }
}

#[test]
fn a_closed_overlay_opens_no_scope_and_restores_when_it_closes() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <OverlayModal /> })
        .expect("mount the overlay modal");

    let launch = label_id(&app, "launch");
    app.focus_node(launch).expect("focus launch");
    assert!(!app.has_modal_scope(), "the closed overlay is not a scope");
    enter(&mut app, launch);
    assert!(app.has_modal_scope(), "opening the overlay opens the scope");
    assert_eq!(focused_label(&app).as_deref(), Some("first"));

    let close = label_id(&app, "close");
    enter(&mut app, close);
    assert!(
        !app.has_modal_scope(),
        "closing the overlay closes the scope without unmounting it"
    );
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("launch"),
        "the trigger regains focus"
    );
}

#[test]
fn a_scope_without_focusable_content_clears_the_background_focus() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let open = signal(false);
        view! {
            <view>
                <button aria:label="background">"Background"</button>
                <button aria:label="launch" on:click={move || open.set(true)}>"Launch"</button>
                <Show when={open}>
                    <view role="dialog" modal={true} aria:label="dialog">"Read only"</view>
                </Show>
            </view>
        }
    })
    .expect("mount");

    let launch = label_id(&app, "launch");
    app.focus_node(launch).expect("focus launch");
    enter(&mut app, launch);
    assert_eq!(
        app.focused(),
        None,
        "focus does not stay on the inert background when the scope has no stop"
    );
}

#[test]
fn same_turn_modal_handoff_preserves_original_trigger_even_when_focus_enters_new_modal() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let step = signal(0u8);
        let modal_b_btn = element_ref();
        let show_a = memo(move || step.get() == 1);
        let show_b = memo(move || step.get() == 2);
        view! {
            <view>
                <button aria:label="trigger" on:click={move || step.set(1)}>"Trigger"</button>
                <overlay open={show_a}>
                    <view role="dialog" modal={true} aria:label="modal-a">
                        <button
                            aria:label="handoff"
                            on:click={move || {
                                // 同轮从 modal-a 切换到 modal-b，并在结算前显式聚焦到 modal-b 内部按钮。
                                step.set(2);
                                let _ = modal_b_btn.focus();
                            }}
                        >"Handoff"</button>
                    </view>
                </overlay>
                <overlay open={show_b}>
                    <view role="dialog" modal={true} aria:label="modal-b">
                        <button
                            ref={modal_b_btn}
                            aria:label="close-b"
                            on:click={move || step.set(0)}
                        >"Close B"</button>
                    </view>
                </overlay>
            </view>
        }
    })
    .expect("mount modal handoff");

    let trigger = label_id(&app, "trigger");
    app.focus_node(trigger).expect("focus trigger");
    enter(&mut app, trigger);
    assert_eq!(focused_label(&app).as_deref(), Some("handoff"));

    let handoff = label_id(&app, "handoff");
    enter(&mut app, handoff);
    assert_eq!(focused_label(&app).as_deref(), Some("close-b"));

    let close_b = label_id(&app, "close-b");
    enter(&mut app, close_b);
    assert_eq!(
        focused_label(&app).as_deref(),
        Some("trigger"),
        "modal-b must inherit trigger from modal-a even when focus was already inside modal-b"
    );
}

#[test]
fn focusin_focusout_related_target_and_focus_visible_track_focus_modality() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::new();
    let log_root_in = Rc::clone(&log);
    let log_root_out = Rc::clone(&log);
    let log_a_blur = Rc::clone(&log);
    let log_b_focus = Rc::clone(&log);
    app.mount(move || {
        let log_root_in = Rc::clone(&log_root_in);
        let log_root_out = Rc::clone(&log_root_out);
        let log_a_blur = Rc::clone(&log_a_blur);
        let log_b_focus = Rc::clone(&log_b_focus);
        view! {
            <view
                aria:label="root"
                on:focusin={move |e: &mut FocusEvent| {
                    log_root_in.borrow_mut().push(format!(
                        "focusin:{:?}:{:?}",
                        e.target().slot(),
                        e.related_target().map(|n| n.slot())
                    ));
                }}
                on:focusout={move |e: &mut BlurEvent| {
                    log_root_out.borrow_mut().push(format!(
                        "focusout:{:?}:{:?}",
                        e.target().slot(),
                        e.related_target().map(|n| n.slot())
                    ));
                }}
            >
                <button
                    aria:label="a"
                    on:blur={move |e: &mut BlurEvent| {
                        log_a_blur.borrow_mut().push(format!(
                            "blur:{:?}",
                            e.related_target().map(|n| n.slot())
                        ));
                    }}
                >"A"</button>
                <button
                    aria:label="b"
                    on:focus={move |e: &mut FocusEvent| {
                        log_b_focus.borrow_mut().push(format!(
                            "focus:{:?}",
                            e.related_target().map(|n| n.slot())
                        ));
                    }}
                >"B"</button>
            </view>
        }
    })
    .expect("mount focusin/focusout");

    let a = label_id(&app, "a");
    let b = label_id(&app, "b");

    assert!(!app.focus_visible());
    app.focus_node_with_origin(a, FocusOrigin::Keyboard)
        .expect("keyboard focus a");
    assert!(app.focus_visible(), "keyboard focus enables focus-visible");

    app.focus_node_with_origin(b, FocusOrigin::Pointer(Some(PointerType::Mouse)))
        .expect("pointer focus b");
    assert!(!app.focus_visible(), "pointer focus clears focus-visible");

    let events = log.borrow().clone();
    assert_eq!(
        events,
        vec![
            format!("focusin:{}:None", a.slot()),
            format!("blur:Some({})", b.slot()),
            format!("focusout:{}:Some({})", a.slot(), b.slot()),
            format!("focus:Some({})", a.slot()),
            format!("focusin:{}:Some({})", b.slot(), a.slot()),
        ]
    );
}

#[test]
fn inert_persistent_and_split_modal_modes_work_orthogonally() {
    let outside_clicks = Rc::new(Cell::new(0usize));
    let persistent_clicks = Rc::new(Cell::new(0usize));
    let mut app = Runtime::new();
    let mode = app.setup(|| signal(0u8)).expect("setup");

    let oc = Rc::clone(&outside_clicks);
    let pc = Rc::clone(&persistent_clicks);
    app.declare_windows(move |catalog| {
        let oc = Rc::clone(&oc);
        let pc = Rc::clone(&pc);
        catalog.window(WindowSpec::new("main").primary(), move |_win| {
            let show_full = memo(move || mode.get() == 1);
            let show_trap = memo(move || mode.get() == 2);
            let show_ptr = memo(move || mode.get() == 3);
            let oc = Rc::clone(&oc);
            let pc = Rc::clone(&pc);
            view! {
                <view>
                    <button aria:label="outside" on:click={move || oc.set(oc.get() + 1)}>"Outside"</button>
                    <button aria:label="open-full" on:click={move || mode.set(1)}>"OpenFull"</button>
                    <view inert>
                        <button aria:label="inert-btn">"Inert"</button>
                    </view>
                    <button aria:label="aria-disabled-btn" aria:disabled={true}>"AriaDisabled"</button>
                    <overlay open={show_full}>
                        <view role="dialog" modal={true} aria:label="full-modal">
                            <button aria:label="full-inside" on:click={move || mode.set(2)}>"FullInside"</button>
                        </view>
                    </overlay>
                    <overlay open={show_trap}>
                        <view role="dialog" modal="trap-focus" aria:label="trap-modal">
                            <button aria:label="trap-inside" on:click={move || mode.set(3)}>"TrapInside"</button>
                        </view>
                    </overlay>
                    <overlay open={show_ptr}>
                        <view role="dialog" modal="pointer" aria:label="ptr-modal">
                            <button aria:label="ptr-inside">"PtrInside"</button>
                        </view>
                    </overlay>
                    <overlay open={true} persistent>
                        <button aria:label="toast-undo" on:click={move || pc.set(pc.get() + 1)}>"Undo"</button>
                    </overlay>
                </view>
            }
        })
    })
    .expect("declare");
    let win = app.show("main").expect("show");

    // 1. General `inert` blocks focus & click; `aria:disabled` stays focusable.
    let inert_btn = label_id(&app, "inert-btn");
    assert!(matches!(
        app.focus_node(inert_btn),
        Err(DispatchError::Inert(_))
    ));
    let aria_dis = label_id(&app, "aria-disabled-btn");
    app.focus_node(aria_dis)
        .expect("aria-disabled preserves keyboard focusability");
    assert_eq!(focused_label(&app).as_deref(), Some("aria-disabled-btn"));

    // 2. Full modal makes outside inert, but `persistent` toast remains interactive.
    let open_full = label_id(&app, "open-full");
    app.click_node(open_full).expect("open full modal");
    let outside = label_id(&app, "outside");
    let toast = label_id(&app, "toast-undo");
    assert!(matches!(
        app.click_node(outside),
        Err(DispatchError::Inert(_))
    ));
    app.click_node(toast)
        .expect("persistent overlay stays clickable behind full modal");
    assert_eq!(persistent_clicks.get(), 1);

    // 3. `modal="trap-focus"` traps Tab inside dialog while allowing outside pointer clicks.
    let full_inside = label_id(&app, "full-inside");
    app.click_node(full_inside).expect("switch to trap-focus");
    assert_eq!(focused_label(&app).as_deref(), Some("trap-inside"));
    app.focus_next_in(win).expect("tab inside trap-focus");
    assert_eq!(focused_label(&app).as_deref(), Some("trap-inside"));
    app.click_node(outside)
        .expect("outside click allowed under trap-focus modal");
    assert_eq!(outside_clicks.get(), 1);

    // 4. `modal="pointer"` blocks outside pointer/wheel without forcing focus trap.
    let trap_inside = label_id(&app, "trap-inside");
    app.click_node(trap_inside)
        .expect("switch to pointer modal");
    let down = PointerInput::new(
        PointerEventKind::Down,
        1,
        PointerType::Mouse,
        Point::new(5.0, 5.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_buttons(PointerButtons::new(true, false, false))
    .with_hit_path(Some(HitPath::new(vec![HitLevel::new(
        outside,
        Rect::new(0.0, 0.0, 40.0, 20.0),
    )])));
    app.dispatch_pointer(down).expect("pointer down outside");
    let up = PointerInput::new(
        PointerEventKind::Up,
        1,
        PointerType::Mouse,
        Point::new(5.0, 5.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_hit_path(Some(HitPath::new(vec![HitLevel::new(
        outside,
        Rect::new(0.0, 0.0, 40.0, 20.0),
    )])));
    app.dispatch_pointer(up).expect("pointer up outside");
    assert_eq!(
        outside_clicks.get(),
        1,
        "pointer modal blocks outside pointer synthesis"
    );
    app.focus_node(outside)
        .expect("pointer modal does not trap programmatic focus");
}

#[test]
fn new_events_reset_keyup_lostcapture_beforeinput_clipboard_selection_scroll_resize_and_geometry() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let box_ref: Rc<Cell<Option<ElementRef>>> = Rc::new(Cell::new(None));
    let input_ref: Rc<Cell<Option<ElementRef>>> = Rc::new(Cell::new(None));
    let block_x = Rc::new(Cell::new(true));

    let geom_ok = Rc::new(Cell::new(false));
    let mut app = Runtime::new();

    let log_c = Rc::clone(&log);
    let box_ref_c = Rc::clone(&box_ref);
    let input_ref_c = Rc::clone(&input_ref);
    let block_x_c = Rc::clone(&block_x);
    let geom_ok_c = Rc::clone(&geom_ok);
    app.mount(move || {
        let text = signal(String::from("hello"));
        let b_ref = element_ref();
        let i_ref = element_ref();
        box_ref_c.set(Some(b_ref));
        input_ref_c.set(Some(i_ref));
        let l1 = Rc::clone(&log_c);
        let l2 = Rc::clone(&log_c);
        let l3 = Rc::clone(&log_c);
        let l4 = Rc::clone(&log_c);
        let l5 = Rc::clone(&log_c);
        let l6 = Rc::clone(&log_c);
        let l7 = Rc::clone(&log_c);
        let l8 = Rc::clone(&log_c);
        let l9 = Rc::clone(&log_c);
        let l10 = Rc::clone(&log_c);
        let l11 = Rc::clone(&log_c);
        let bx = Rc::clone(&block_x_c);
        let gok = Rc::clone(&geom_ok_c);
        view! {
            <form
                aria:label="my-form"
                on:reset={move |e: &mut ResetEvent| {
                    l1.borrow_mut().push(format!("reset:{:?}", e.source()));
                }}
                on:keyup_bubble={move |e: &mut KeyEvent| {
                    l2.borrow_mut().push(format!("keyup_bubble:{:?}:comp={}", e.key(), e.is_composing()));
                }}
            >
                <button type="reset" aria:label="reset-btn">"Reset"</button>
                <button
                    aria:label="read-geom"
                    on:click={move || {
                        assert_eq!(b_ref.rect().unwrap(), Some(Rect::new(10.0, 20.0, 120.0, 60.0)));
                        assert_eq!(b_ref.scroll_offset().unwrap(), Some((0.0, 42.0)));
                        assert_eq!(b_ref.scroll_size().unwrap(), Some((100.0, 500.0)));
                        assert_eq!(b_ref.client_size().unwrap(), Some((116.0, 56.0)));
                        assert_eq!(i_ref.caret_offset().unwrap(), Some(2));
                        assert_eq!(i_ref.selection_range().unwrap(), None);
                        gok.set(true);
                    }}
                >"ReadGeom"</button>
                <view
                    ref={b_ref}
                    aria:label="box"
                    on:pointerdown={move |e: &mut PointerEvent| {
                        l3.borrow_mut().push(format!("pdown:ts={}", e.timestamp_ms()));
                        let _ = b_ref.capture_pointer();
                    }}
                    on:lostpointercapture={move |e: &mut PointerEvent| {
                        l4.borrow_mut().push(format!("lostcapture:{:?}", e.kind()));
                    }}
                    on:scroll={move |e: &mut ScrollEvent| {
                        l5.borrow_mut().push(format!("scroll:{},{}", e.scroll_x(), e.scroll_y()));
                    }}
                    on:scrollend={move |e: &mut ScrollEvent| {
                        l6.borrow_mut().push(format!("scrollend:{}", e.scroll_y()));
                    }}
                    on:resize={move |e: &mut ResizeEvent| {
                        l7.borrow_mut().push(format!("resize:{}x{}", e.width(), e.height()));
                    }}
                />
                <text-input
                    ref={i_ref}
                    aria:label="field"
                    value={text}
                    on:beforeinput={move |e: &mut BeforeInputEvent| {
                        l8.borrow_mut().push(format!("beforeinput:{}:{:?}", e.input_type(), e.data()));
                        if bx.get() && e.data() == Some("x") {
                            e.prevent_default();
                        }
                    }}
                    on:input={move |e: &mut InputEvent| text.set(e.value().to_owned())}
                    on:selectionchange={move |e: &mut SelectionChangeEvent| {
                        l9.borrow_mut().push(format!("sel:{}:{:?}", e.caret(), e.selection()));
                    }}
                    on:copy={move |e: &mut ClipboardEvent| {
                        l10.borrow_mut().push(format!("copy:{:?}", e.text()));
                    }}
                    on:paste={move |e: &mut ClipboardEvent| {
                        l11.borrow_mut().push(format!("paste:{:?}", e.text()));
                        e.set_text("!");
                    }}
                    on:keyup={move |_e: &mut KeyEvent| {}}
                />
            </form>
        }
    })
    .expect("mount events");

    let reset_btn = label_id(&app, "reset-btn");
    let box_id = label_id(&app, "box");
    let field_id = label_id(&app, "field");

    // 1. `<button type="reset">` triggers `<form on:reset>`.
    app.click_node(reset_btn).expect("click reset button");

    // 2. `keyup` bubbles with `is_composing`.
    app.dispatch_keyup_node(
        field_id,
        Key::Character('a'),
        Code::Key('a'),
        Modifiers::default(),
    )
    .expect("keyup");

    // 3. `PointerEvent::timestamp_ms` + `lostpointercapture` on PointerUp.
    let hit_box = Some(HitPath::new(vec![HitLevel::new(
        box_id,
        Rect::new(0.0, 0.0, 100.0, 50.0),
    )]));
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Down,
            1,
            PointerType::Mouse,
            Point::new(10.0, 10.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(hit_box.clone())
        .with_timestamp_ms(1234),
    )
    .expect("pdown");
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Up,
            1,
            PointerType::Mouse,
            Point::new(10.0, 10.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_hit_path(hit_box)
        .with_timestamp_ms(1250),
    )
    .expect("pup");

    // 4. `beforeinput` cancels "x", allows "y", and `selectionchange` fires.
    app.set_selection_node(field_id, 1, 4).expect("select ell");
    app.type_text_node(field_id, "x").expect("blocked x");
    assert_eq!(
        app.presentation()
            .unwrap()
            .find_label("field")
            .unwrap()
            .text_value(),
        Some("hello"),
        "beforeinput prevented x"
    );

    // 5. `copy` returns selected text ("ell"), `paste` modifies payload to "!" and inserts it.
    let (_rep, copied) = app
        .dispatch_clipboard_node(field_id, ClipboardAction::Copy, None)
        .expect("copy");
    assert_eq!(copied.as_deref(), Some("ell"));
    let (_rep, pasted) = app
        .dispatch_clipboard_node(field_id, ClipboardAction::Paste, Some("RAW"))
        .expect("paste");
    assert_eq!(pasted.as_deref(), Some("!"));
    assert_eq!(
        app.presentation()
            .unwrap()
            .find_label("field")
            .unwrap()
            .text_value(),
        Some("h!o")
    );

    // 6. `scroll`, `scrollend`, `sync_element_geometries` (`on:resize`), and `ElementRef` readback!
    app.dispatch_scroll_node(box_id, 0.0, 42.0, 100.0, 500.0, 100.0, 50.0, false)
        .expect("scroll");
    app.dispatch_scroll_node(box_id, 0.0, 42.0, 100.0, 500.0, 100.0, 50.0, true)
        .expect("scrollend");
    let geom = ElementGeometry {
        rect: Rect::new(10.0, 20.0, 120.0, 60.0),
        content_rect: Rect::new(12.0, 22.0, 116.0, 56.0),
        scroll_offset: (0.0, 42.0),
        scroll_size: (100.0, 500.0),
        client_size: (116.0, 56.0),
    };
    app.sync_element_geometries([(box_id, geom)])
        .expect("sync geometry");

    // Verify `ElementRef` geometry + caret/selection readback inside a click handler.
    let read_geom = label_id(&app, "read-geom");
    app.click_node(read_geom).expect("read geometry");
    assert!(
        geom_ok.get(),
        "ElementRef geometry & caret readback succeeded"
    );
    let _ = (box_ref.get(), input_ref.get());

    let events = log.borrow().clone();
    assert!(events.iter().any(|e| e == "reset:Accessibility"));
    assert!(
        events
            .iter()
            .any(|e| e == "keyup_bubble:Character('a'):comp=false")
    );
    assert!(events.iter().any(|e| e == "pdown:ts=1234"));
    assert!(events.iter().any(|e| e == "lostcapture:LostCapture"));
    assert!(
        events
            .iter()
            .any(|e| e == "beforeinput:insertText:Some(\"x\")")
    );
    assert!(events.iter().any(|e| e == "copy:Some(\"ell\")"));
    assert!(events.iter().any(|e| e == "paste:Some(\"RAW\")"));
    assert!(events.iter().any(|e| e == "sel:4:Some((1, 4))"));
    assert!(events.iter().any(|e| e == "scroll:0,42"));
    assert!(events.iter().any(|e| e == "scrollend:42"));
    assert!(events.iter().any(|e| e == "resize:120x60"));
}

#[test]
fn full_modal_keeps_background_inert_under_upper_pointer_or_trap_focus_modal() {
    use zenui_presentation::SnapshotModalMode;

    let mut app = Runtime::with_clock(FakeClock::new());
    let bg_clicks = Rc::new(Cell::new(0usize));
    let upper_clicks = Rc::new(Cell::new(0usize));
    let trap_pointer_downs = Rc::new(Cell::new(0usize));
    let bg_c = Rc::clone(&bg_clicks);
    let bg_pointer_downs = Rc::new(Cell::new(0usize));
    let bg_p = Rc::clone(&bg_pointer_downs);
    let up_c = Rc::clone(&upper_clicks);
    let trap_p = Rc::clone(&trap_pointer_downs);

    app.mount(move || {
        let upper_kind = signal(1u8); // 1 = pointer, 2 = Trap-Focus
        let bg_c = Rc::clone(&bg_c);
        let bg_p = Rc::clone(&bg_p);
        let up_c = Rc::clone(&up_c);
        let trap_p = Rc::clone(&trap_p);
        view! {
            <view>
                <button
                    aria:label="bg-btn"
                    on:pointerdown={move |_: &mut PointerEvent| bg_p.set(bg_p.get() + 1)}
                    on:click={move || bg_c.set(bg_c.get() + 1)}
                >"BG"</button>
                <view role="dialog" modal="full" aria:label="full-dlg">
                    <button aria:label="dlg-btn" on:click={move || upper_kind.set(2)}>"SwitchUpper"</button>
                </view>
                <Show when={move || upper_kind.get() == 1}>
                    <view role="dialog" modal="pointer" aria:label="pointer-upper">
                        <button
                            aria:label="pointer-btn"
                            on:click={
                                let up_c = Rc::clone(&up_c);
                                move || up_c.set(up_c.get() + 1)
                            }
                        >"InPointer"</button>
                    </view>
                </Show>
                <Show when={move || upper_kind.get() == 2}>
                    <view role="dialog" modal="Trap-Focus" aria:label="trap-upper">
                        <button
                            aria:label="trap-btn"
                            on:pointerdown={
                                let trap_p = Rc::clone(&trap_p);
                                move |_: &mut PointerEvent| trap_p.set(trap_p.get() + 1)
                            }
                            on:click={|| {}}
                        >"InTrap"</button>
                    </view>
                </Show>
            </view>
        }
    })
    .expect("mount");

    let snap = app.presentation().expect("snap");
    assert_eq!(
        snap.find_label("full-dlg")
            .unwrap()
            .semantics()
            .modal_mode(),
        Some(SnapshotModalMode::Full)
    );
    assert_eq!(
        snap.find_label("pointer-upper")
            .unwrap()
            .semantics()
            .modal_mode(),
        Some(SnapshotModalMode::Pointer)
    );

    let bg_btn = label_id(&app, "bg-btn");
    let dlg_btn = label_id(&app, "dlg-btn");
    let pointer_btn = label_id(&app, "pointer-btn");

    // 1. Background MUST stay inert when a `pointer` modal sits above a `full` modal!
    assert!(matches!(
        app.focus_node(bg_btn),
        Err(DispatchError::Inert(_))
    ));
    assert!(matches!(
        app.click_node(bg_btn),
        Err(DispatchError::Inert(_))
    ));
    // Upper portal `pointer` modal button itself MUST stay live and interactive!
    app.click_node(pointer_btn)
        .expect("upper pointer portal button stays interactive");
    assert_eq!(upper_clicks.get(), 1);
    assert_eq!(bg_clicks.get(), 0);

    // 2. Switch upper modal to `modal="Trap-Focus"` (mixed case): snapshot & runtime agree,
    //    and background STILL stays inert!
    app.click_node(dlg_btn).expect("switch upper to Trap-Focus");
    let snap2 = app.presentation().expect("snap2");
    assert_eq!(
        snap2
            .find_label("trap-upper")
            .unwrap()
            .semantics()
            .modal_mode(),
        Some(SnapshotModalMode::TrapFocus)
    );
    assert!(matches!(
        app.focus_node(bg_btn),
        Err(DispatchError::Inert(_))
    ));
    assert!(matches!(
        app.click_node(bg_btn),
        Err(DispatchError::Inert(_))
    ));
    // Higher sibling `Trap-Focus` portal above `Full` modal MUST remain pointer-interactive!
    let trap_btn = label_id(&app, "trap-btn");
    let ptr_hit = |target: NodeId| {
        PointerInput::new(
            PointerEventKind::Down,
            1,
            PointerType::Mouse,
            Point::new(10.0, 10.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![HitLevel::new(
            target,
            Rect::new(0.0, 0.0, 40.0, 24.0),
        )])))
    };
    app.dispatch_pointer(ptr_hit(trap_btn))
        .expect("pointer down on higher Trap-Focus portal must succeed");
    assert_eq!(
        trap_pointer_downs.get(),
        1,
        "pointer input on Trap-Focus portal above Full modal must not be dropped as pointer-inert"
    );
    app.dispatch_pointer(ptr_hit(bg_btn))
        .expect("pointer down on inert background is silently dropped");
    assert_eq!(bg_pointer_downs.get(), 0);
    assert_eq!(bg_clicks.get(), 0);
}

#[test]
fn release_pointer_capability_commits_lostpointercapture_writes_and_preserves_metadata() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let observed = Rc::new(RefCell::new(None::<(PointerType, Point, bool)>));
    let obs = Rc::clone(&observed);

    app.mount(move || {
        let status = signal(String::from("idle"));
        let box_ref = element_ref();
        let obs = Rc::clone(&obs);
        view! {
            <view>
                <text aria:label="status">{status}</text>
                <view
                    ref={box_ref}
                    aria:label="pad"
                    on:pointerdown={move |_: &mut PointerEvent| {
                        let _ = box_ref.capture_pointer();
                    }}
                    on:pointermove={move |_: &mut PointerEvent| {
                        let _ = box_ref.release_pointer();
                    }}
                    on:lostpointercapture={move |e: &mut PointerEvent| {
                        *obs.borrow_mut() = Some((
                            e.pointer_type(),
                            e.position(),
                            e.modifiers().shift(),
                        ));
                        status.set(String::from("released"));
                    }}
                />
            </view>
        }
    })
    .expect("mount");

    let pad_id = label_id(&app, "pad");
    let hit_pad = Some(HitPath::new(vec![HitLevel::new(
        pad_id,
        Rect::new(10.0, 20.0, 100.0, 80.0),
    )]));
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Down,
            7,
            PointerType::Touch,
            Point::new(30.0, 40.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_buttons(PointerButtons::new(true, false, false))
        .with_modifiers(Modifiers::new(true, false, false, false))
        .with_hit_path(hit_pad.clone()),
    )
    .expect("pointerdown");

    let move_report = app
        .dispatch_pointer(
            PointerInput::new(
                PointerEventKind::Move,
                7,
                PointerType::Touch,
                Point::new(55.0, 62.0),
            )
            .with_buttons(PointerButtons::new(true, false, false))
            .with_modifiers(Modifiers::new(true, false, false, false))
            .with_hit_path(hit_pad),
        )
        .expect("pointermove releases capture");

    assert!(
        move_report.changed(),
        "ReleasePointer's on:lostpointercapture signal write must commit and set report.changed()"
    );
    assert_eq!(
        *observed.borrow(),
        Some((PointerType::Touch, Point::new(55.0, 62.0), true)),
        "lostpointercapture must carry originating Touch type, coordinates, and modifiers"
    );
    let snap = app.presentation().expect("snap");
    let status_el = snap.find_label("status").expect("status");
    let text = match status_el.children().next() {
        Some(zenui_presentation::SnapshotNode::Text(t)) => t.text(),
        other => panic!("expected text child, got {other:?}"),
    };
    assert_eq!(
        text, "released",
        "signal write inside ReleasePointer's lostpointercapture must be committed immediately"
    );
}

#[test]
fn text_caret_arrow_key_propagates_selectionchange_handler_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let val = signal(String::from("abc"));
        view! {
            <text-input
                aria:label="editor"
                value={val}
                on:input={move |e: &mut InputEvent| val.set(e.value().to_owned())}
                on:selectionchange={|_: &mut SelectionChangeEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("selection-boom"))
                }}
            />
        }
    })
    .expect("mount");

    let editor = label_id(&app, "editor");
    app.focus_node(editor).expect("focus");
    app.set_caret_node(editor, 0).expect("caret 0");
    let report = app
        .dispatch_intent(Intent::keydown(
            editor,
            Key::ArrowRight,
            Modifiers::default(),
        ))
        .expect("arrow right");
    assert!(
        !report.is_ok(),
        "on:selectionchange handler error during caret ArrowRight must propagate into TurnReport"
    );
    assert!(
        report
            .errors()
            .iter()
            .any(|e| e.to_string().contains("selection-boom")),
        "expected selection-boom in {:?}",
        report.errors()
    );
}

#![allow(unused_braces)]

use std::cell::RefCell;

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

//! 菜单组件经 facade 公共路径挂载的结构与语义。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::menu::{
    DropdownMenu, DropdownMenuOptions, Menu, MenuCheckboxItem, MenuChecked, MenuEntry, MenuHandle,
    MenuItem, MenuOptions, MenuRadioItem, MenuSelection, MenuSubmenu,
};

fn entries() -> Vec<MenuEntry> {
    vec![
        MenuEntry::action(MenuItem::new("new", "New").shortcut("Ctrl+N")),
        MenuEntry::checkbox(MenuCheckboxItem::new("wrap", "Word wrap", true)),
        MenuEntry::radio(MenuRadioItem::new("left", "Left", "align", true)),
        MenuEntry::radio(MenuRadioItem::new("right", "Right", "align", false)),
        MenuEntry::separator(),
        MenuEntry::submenu(MenuSubmenu::new(
            "format",
            "Format",
            [MenuEntry::action(MenuItem::new("bold", "Bold"))],
        )),
    ]
}

#[test]
fn a_menu_panel_mounts_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Menu
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={MenuOptions::new().label("Actions")}
                />
            }
        })
        .expect("mount the menu panel");

    let snapshot = runtime.presentation().expect("snapshot");
    let menu = snapshot
        .elements()
        .find(|element| element.label() == Some("Actions"))
        .expect("the menu is named");
    assert_eq!(
        menu.semantics().role(),
        Some(zenui::style::vocabulary::Role::Menu)
    );
    for label in ["New", "Word wrap", "Left", "Right", "Format"] {
        assert!(
            snapshot
                .elements()
                .any(|element| element.label() == Some(label)),
            "{label} is published"
        );
    }
    let wrap = snapshot
        .elements()
        .find(|element| element.label() == Some("Word wrap"))
        .expect("checkable item");
    assert_eq!(
        wrap.attr("checked").and_then(|value| value.as_bool()),
        Some(true)
    );
    let left = snapshot
        .elements()
        .find(|element| element.label() == Some("Left"))
        .expect("radio item");
    assert_eq!(
        left.semantics()
            .state(zenui::presentation::SnapshotState::Selected),
        Some(true)
    );
    let format = snapshot
        .elements()
        .find(|element| element.label() == Some("Format"))
        .expect("submenu item");
    assert_eq!(
        format
            .semantics()
            .state(zenui::presentation::SnapshotState::Expanded),
        Some(false)
    );
}

#[test]
fn a_dropdown_menu_mounts_closed_with_an_expandable_trigger() {
    let handle = MenuHandle::new();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let handle = handle.clone();
            move || {
                view! {
                    <DropdownMenu
                        trigger="Actions"
                        items={entries()}
                        on_select={move |_selection: MenuSelection| {}}
                        options={DropdownMenuOptions::new().label("Actions menu")}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount the dropdown");

    let snapshot = runtime.presentation().expect("snapshot");
    let trigger = snapshot
        .elements()
        .find(|element| element.label() == Some("Actions"))
        .expect("trigger");
    assert_eq!(trigger.tag(), "button");
    assert_eq!(
        trigger
            .semantics()
            .state(zenui::presentation::SnapshotState::Expanded),
        Some(false)
    );
    assert!(!handle.is_open(), "the dropdown starts closed");
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the dropdown owns an overlay");
    assert!(
        overlay.styles().iter().any(|declaration| {
            declaration.property() == zenui::style::Property::Transition
                && matches!(
                    declaration.value(),
                    zenui::style::StyleValue::Transition(transition)
                        if transition.duration() == zenui::style::token::MotionDurationToken::Fast
                )
        }),
        "the menu root declares the shared fast overlay transition"
    );
    let menu = snapshot
        .elements()
        .find(|element| element.label() == Some("Actions menu"))
        .expect("the menu panel is mounted under the closed overlay");
    assert_eq!(
        menu.semantics().role(),
        Some(zenui::style::vocabulary::Role::Menu)
    );
}

#[test]
fn key_repeat_never_activates_a_menu_item_twice() {
    let count = Rc::new(Cell::new(0u32));
    let handle = MenuHandle::new();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let count = Rc::clone(&count);
            let handle = handle.clone();
            move || {
                view! {
                    <DropdownMenu
                        trigger="Actions"
                        items={entries()}
                        on_select={move |_selection: MenuSelection| {
                            count.set(count.get() + 1);
                        }}
                        options={DropdownMenuOptions::new().label("Actions menu")}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount the dropdown");

    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.label() == Some("Actions"))
        .expect("trigger")
        .id();
    runtime.click_node(trigger).expect("open the menu");
    let focus = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("the first item owns focus");
    let modifiers = Modifiers::new(false, false, false, false);
    runtime
        .dispatch_intent(Intent::keydown_with(
            focus,
            Key::Enter,
            Code::Other(0),
            modifiers,
            true,
        ))
        .expect("held key");
    assert_eq!(count.get(), 0, "key repeat is consumed but not activated");
    runtime
        .dispatch_intent(Intent::keydown_with(
            focus,
            Key::Enter,
            Code::Other(0),
            modifiers,
            false,
        ))
        .expect("activate");
    assert_eq!(count.get(), 1, "one gesture activates exactly once");
}

fn press_pointer(runtime: &mut Runtime, node: NodeId, pointer_type: PointerType) {
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
    let path = HitPath::new(vec![HitLevel::new(node, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, pointer_type, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("pointer turn");
    }
}

#[test]
fn menu_checked_change_details_report_reason_source_and_honour_cancel() {
    type CheckedLog = Rc<RefCell<Vec<(Vec<String>, ChangeReason, ChangeSource)>>>;
    let seen: CheckedLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <Menu
                        items={entries()}
                        on_select={move |_selection: MenuSelection| {}}
                        options={MenuOptions::new()
                            .label("Actions")
                            .on_checked(move |keys: Vec<String>, details: ChangeDetails| {
                                seen.borrow_mut()
                                    .push((keys, details.reason(), details.source()));
                                if cancel_next.get() {
                                    details.cancel();
                                }
                            })}
                    />
                }
            }
        })
        .expect("mount menu");

    let wrap = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Word wrap")
        .expect("wrap")
        .id();
    press_pointer(&mut runtime, wrap, PointerType::Touch);
    // 用方向键把活动项从 Word wrap 移到 Left 再移到 Right，然后 Enter 选中 Right。
    runtime.keydown_node(wrap, Key::ArrowDown).expect("to left");
    let left = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Left")
        .expect("left")
        .id();
    runtime
        .keydown_node(left, Key::ArrowDown)
        .expect("to right");
    let right = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Right")
        .expect("right")
        .id();
    runtime
        .keydown_node(right, Key::Enter)
        .expect("enter right");
    runtime.change_node(wrap, true).expect("uia check wrap");

    cancel_next.set(true);
    let left = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Left")
        .expect("left")
        .id();
    press_pointer(&mut runtime, left, PointerType::Mouse);
    assert_eq!(
        *seen.borrow(),
        vec![
            (
                vec!["left".into()],
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                vec!["right".into()],
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
            (
                vec!["wrap".into(), "right".into()],
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
            (
                vec!["wrap".into(), "left".into()],
                ChangeReason::ItemPress,
                ChangeSource::Mouse
            ),
        ]
    );
    let snap = runtime.presentation().expect("snapshot");
    assert_eq!(
        snap.find_label("Right")
            .expect("Right")
            .semantics()
            .state(zenui::presentation::SnapshotState::Selected),
        Some(true),
        "canceled radio change keeps Right selected"
    );

    // 受控模式：cancel() 仅阻止本次提案，父级信号写入可正常生效。
    let controlled_seen: CheckedLog = Rc::new(RefCell::new(Vec::new()));
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let seen = Rc::clone(&controlled_seen);
            move || {
                let checked = signal(vec![String::from("left")]);
                let write = checked;
                view! {
                    <view>
                        <Menu
                            items={entries()}
                            on_select={move |_selection: MenuSelection| {}}
                            options={MenuOptions::new()
                                .label("Actions")
                                .checked(MenuChecked::Controlled(checked))
                                .on_checked(move |keys: Vec<String>, details: ChangeDetails| {
                                    seen.borrow_mut()
                                        .push((keys, details.reason(), details.source()));
                                    details.cancel();
                                })}
                        />
                        <button aria:label="Force right" on:click={move || write.set(vec![String::from("right")])}>"Force"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled menu");
    let right = controlled_rt
        .presentation()
        .expect("snapshot")
        .find_label("Right")
        .expect("Right")
        .id();
    press_pointer(&mut controlled_rt, right, PointerType::Pen);
    assert_eq!(
        *controlled_seen.borrow(),
        vec![(
            vec!["right".into()],
            ChangeReason::ItemPress,
            ChangeSource::Pen
        )]
    );
    assert_eq!(
        controlled_rt
            .presentation()
            .expect("snapshot")
            .find_label("Left")
            .expect("Left")
            .semantics()
            .state(zenui::presentation::SnapshotState::Selected),
        Some(true)
    );
    controlled_rt
        .click_label("Force right")
        .expect("parent sets right");
    // 受控勾选在下一个组件事件边界收敛：移动一次焦点同步父级新值。
    let left = controlled_rt
        .presentation()
        .expect("snapshot")
        .find_label("Left")
        .expect("Left")
        .id();
    controlled_rt
        .keydown_node(left, Key::ArrowDown)
        .expect("converge controlled checked");
    assert_eq!(
        controlled_rt
            .presentation()
            .expect("snapshot")
            .find_label("Right")
            .expect("Right")
            .semantics()
            .state(zenui::presentation::SnapshotState::Selected),
        Some(true)
    );
}

#[test]
fn dropdown_menu_open_change_details_item_press_sources_and_cancel() {
    type OpenLog = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;
    let seen: OpenLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_close = Rc::new(Cell::new(false));
    let handle = MenuHandle::new();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_close = Rc::clone(&cancel_close);
            let handle = handle.clone();
            move || {
                view! {
                    <DropdownMenu
                        trigger="Actions"
                        items={entries()}
                        on_select={move |_selection: MenuSelection| {}}
                        options={DropdownMenuOptions::new()
                            .label("Actions menu")
                            .on_open_change(move |open: bool, details: ChangeDetails| {
                                seen.borrow_mut()
                                    .push((open, details.reason(), details.source()));
                                if !open && cancel_close.get() {
                                    details.cancel();
                                }
                            })}
                        handle={handle}
                    />
                }
            }
        })
        .expect("mount dropdown menu");

    // 1. 触控点击触发器打开 -> (true, TriggerPress, Touch)；
    //    鼠标点击菜单项激活后根关闭 -> (false, ItemPress, Mouse)。
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Actions")
        .expect("trigger")
        .id();
    press_pointer(&mut runtime, trigger, PointerType::Touch);
    assert!(handle.is_open());

    // 先取消一次项激活根关闭：菜单保持打开，并且下一次激活仍能关闭。
    cancel_close.set(true);
    let new_item = runtime
        .presentation()
        .expect("snapshot")
        .find_label("New")
        .expect("New")
        .id();
    press_pointer(&mut runtime, new_item, PointerType::Mouse);
    assert!(
        handle.is_open(),
        "canceled ItemPress root close must keep the dropdown open"
    );

    cancel_close.set(false);
    press_pointer(&mut runtime, new_item, PointerType::Mouse);
    assert!(!handle.is_open());

    // 2. 键盘打开 + Enter 激活项关闭 -> (true, TriggerPress, Keyboard) / (false, ItemPress, Keyboard)。
    runtime.focus_node(trigger).expect("focus trigger");
    runtime
        .keydown_node(trigger, Key::ArrowDown)
        .expect("open via arrow");
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("focused item");
    runtime
        .keydown_node(focused, Key::Enter)
        .expect("enter item");
    assert!(!handle.is_open());

    // 3. 键盘打开 + UIA 勾选激活项关闭 -> (false, ItemPress, Virtual)。
    runtime.focus_node(trigger).expect("focus trigger");
    runtime
        .keydown_node(trigger, Key::Enter)
        .expect("open via enter");
    let wrap = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Word wrap")
        .expect("wrap")
        .id();
    runtime.change_node(wrap, false).expect("uia toggle item");
    assert!(!handle.is_open());

    // 4. 键盘打开 + Escape 关闭 -> (false, EscapeKey, Keyboard)。
    runtime.focus_node(trigger).expect("focus trigger");
    runtime
        .keydown_node(trigger, Key::Space)
        .expect("open via space");
    let focused = runtime
        .presentation()
        .expect("snapshot")
        .focus()
        .expect("focused item");
    runtime.keydown_node(focused, Key::Escape).expect("escape");
    assert!(!handle.is_open());

    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::TriggerPress, ChangeSource::Touch),
            (false, ChangeReason::ItemPress, ChangeSource::Mouse),
            (false, ChangeReason::ItemPress, ChangeSource::Mouse),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::ItemPress, ChangeSource::Keyboard),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::ItemPress, ChangeSource::Virtual),
            (true, ChangeReason::TriggerPress, ChangeSource::Keyboard),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
        ]
    );

    // 受控模式：cancel() 撤回打开提案，外部 signal 写入 + settle_observations 仍收敛。
    let controlled_seen: OpenLog = Rc::new(RefCell::new(Vec::new()));
    let controlled_handle = MenuHandle::new();
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let seen = Rc::clone(&controlled_seen);
            let handle = controlled_handle.clone();
            move || {
                let open_sig = signal(false);
                let write = open_sig;
                view! {
                    <view>
                        <DropdownMenu
                            trigger="Actions"
                            items={entries()}
                            on_select={move |_selection: MenuSelection| {}}
                            options={DropdownMenuOptions::new()
                                .label("Actions menu")
                                .open(open_sig)
                                .on_open_change(move |open: bool, details: ChangeDetails| {
                                    seen.borrow_mut().push((
                                        open,
                                        details.reason(),
                                        details.source(),
                                    ));
                                    details.cancel();
                                })}
                            handle={handle}
                        />
                        <button aria:label="Force open" on:click={move || write.set(true)}>"Force"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled menu");
    let trigger = controlled_rt
        .presentation()
        .expect("snapshot")
        .find_label("Actions")
        .expect("trigger")
        .id();
    press_pointer(&mut controlled_rt, trigger, PointerType::Pen);
    assert!(!controlled_handle.is_open());
    controlled_rt.click_label("Force open").expect("force open");
    controlled_rt
        .settle_observations()
        .expect("settle controlled menu open");
    assert!(controlled_handle.is_open());
    assert_eq!(
        *controlled_seen.borrow(),
        vec![(true, ChangeReason::TriggerPress, ChangeSource::Pen)]
    );
}

#[test]
fn controlled_dropdown_menu_ignored_escape_keeps_menu_open_and_focus_inside_without_bounce() {
    type OpenLog = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;
    let seen: OpenLog = Rc::new(RefCell::new(Vec::new()));
    let handle = MenuHandle::new();
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let seen = Rc::clone(&seen);
        let handle = handle.clone();
        move || {
            let open_sig = signal(true);
            let close_sig = open_sig;
            view! {
                <view>
                    <DropdownMenu
                        trigger="Actions"
                        items={entries()}
                        on_select={move |_selection: MenuSelection| {}}
                        options={DropdownMenuOptions::new()
                            .label("Actions menu")
                            .open(open_sig)
                            .on_open_change(move |open: bool, details: ChangeDetails| {
                                // 受控父级既不 cancel 也不修改 signal（模拟拒绝/忽略关闭请求）。
                                seen.borrow_mut().push((
                                    open,
                                    details.reason(),
                                    details.source(),
                                ));
                            })}
                        handle={handle}
                    />
                    <button aria:label="Close parent" on:click={move || close_sig.set(false)}>"Close"</button>
                </view>
            }
        }
    })
    .expect("mount controlled menu");

    assert!(handle.is_open());
    let new_item = rt
        .presentation()
        .expect("snapshot")
        .find_label("New")
        .expect("New")
        .id();
    rt.focus_node(new_item).expect("focus New");

    // 第一次按 Escape：父级忽略，菜单必须维持打开，且焦点留在菜单项 New 上（不弹回触发器）。
    rt.keydown_node(new_item, Key::Escape)
        .expect("escape ignored by parent");
    assert!(handle.is_open());
    assert_eq!(rt.presentation().expect("snapshot").focus(), Some(new_item));
    assert_eq!(
        *seen.borrow(),
        vec![(false, ChangeReason::EscapeKey, ChangeSource::Keyboard)]
    );

    // 第二次按 Escape：仍可再次收到关闭提案（未卡死）。
    rt.keydown_node(new_item, Key::Escape)
        .expect("second escape");
    assert!(handle.is_open());
    assert_eq!(rt.presentation().expect("snapshot").focus(), Some(new_item));
    assert_eq!(seen.borrow().len(), 2);

    // 父级最终同意关闭：菜单关闭。
    rt.click_label("Close parent").expect("parent closes");
    rt.settle_observations().expect("settle close");
    assert!(!handle.is_open());
}

#[test]
fn controlled_menu_noop_close_and_lifecycle_callback_ordering() {
    // 1. 受控下拉菜单已处于关闭态：调用 `close()` 不得触发 `on_open_change(false)`；
    //    在 `on_open_change(true)` 内重入调用 `close()` 也不得再次触发回调，且必须取代外层打开提案。
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let reenter_close = Rc::new(Cell::new(false));
    let handle = MenuHandle::new();
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let seen = Rc::clone(&seen);
        let reenter_close = Rc::clone(&reenter_close);
        let handle = handle.clone();
        move || {
            let open_sig = signal(false);
            let re_handle = handle.clone();
            view! {
                <DropdownMenu
                    trigger="Actions"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("Actions")
                        .open(open_sig)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            seen.borrow_mut().push((open, details.reason()));
                            if open && reenter_close.get() {
                                re_handle.close();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount closed controlled dropdown");

    let scope = rt.task_scope();
    let t_close = rt.spawn_task(scope, |_| ()).expect("spawn noop close");
    rt.task_done(t_close, {
        let handle = handle.clone();
        move |_| {
            handle.close();
            Ok(())
        }
    })
    .expect("task noop close");
    rt.settle_tasks().expect("settle noop close");
    assert!(
        seen.borrow().is_empty(),
        "idempotent close on closed controlled menu must not fire on_open_change: {:?}",
        seen.borrow()
    );

    reenter_close.set(true);
    let t_re = rt.spawn_task(scope, |_| ()).expect("spawn reenter");
    rt.task_done(t_re, {
        let handle = handle.clone();
        move |_| {
            handle.open();
            Ok(())
        }
    })
    .expect("task reenter");
    rt.settle_tasks().expect("settle reenter");
    assert_eq!(
        *seen.borrow(),
        vec![(true, ChangeReason::Imperative)],
        "re-entrant close inside on_open_change(true) on closed controlled menu must not fire second callback"
    );

    // 2. 生命周期强制关闭（WindowHidden）：`on_open_change(false)` 回调内 `handle.is_open()` 必须已是 `false`。
    let is_open_inside_cb = Rc::new(Cell::new(None));
    let handle2 = MenuHandle::new();
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let is_open_inside_cb = Rc::clone(&is_open_inside_cb);
        let handle = handle2.clone();
        move || {
            let check_handle = handle.clone();
            view! {
                <DropdownMenu
                    trigger="LifecycleMenu"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("LifecycleMenu")
                        .open(true)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            if !open && details.reason() == ChangeReason::WindowHidden {
                                is_open_inside_cb.set(Some(check_handle.is_open()));
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount lifecycle menu");
    assert!(handle2.is_open());

    let scope2 = rt2.task_scope();
    let t_hide = rt2.spawn_task(scope2, |_| ()).expect("spawn hide");
    rt2.task_done(t_hide, {
        let handle = handle2.clone();
        move |_| {
            handle.window_hidden();
            Ok(())
        }
    })
    .expect("task hide");
    rt2.settle_tasks().expect("settle hide");
    assert_eq!(
        is_open_inside_cb.get(),
        Some(false),
        "MenuHandle::is_open() must already be false inside lifecycle on_open_change(false)"
    );
    assert!(!handle2.is_open());

    // 3. 受控 `open=true` 时关闭回调内反向调用 `handle.open()`：必须交付内层回调且无 RefCell panic。
    let handle3 = MenuHandle::new();
    let seen3: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let handle = handle3.clone();
        let seen = Rc::clone(&seen3);
        move || {
            let open_sig = signal(true);
            let re_handle = handle.clone();
            let log = Rc::clone(&seen);
            view! {
                <DropdownMenu
                    trigger="OppositeMenu"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("OppositeMenu")
                        .open(open_sig)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            log.borrow_mut().push((open, details.reason()));
                            if !open {
                                re_handle.open();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount opposite menu");

    let scope3 = rt3.task_scope();
    let t3 = rt3.spawn_task(scope3, |_| ()).expect("spawn close");
    rt3.task_done(t3, {
        let handle = handle3.clone();
        move |_| {
            handle.close();
            Ok(())
        }
    })
    .expect("task close");
    rt3.settle_tasks().expect("settle close");
    assert_eq!(
        *seen3.borrow(),
        vec![
            (false, ChangeReason::Imperative),
            (true, ChangeReason::Imperative),
        ],
        "opposite-target controlled re-entry in Menu must deliver nested callback without RefCell panic"
    );

    // 4. 锚点不可见时调用 `handle.open()` 不得触发 `on_open_change(true)`。
    let handle4 = MenuHandle::new();
    let seen4: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt4 = Runtime::with_clock(FakeClock::new());
    rt4.mount({
        let handle = handle4.clone();
        let seen = Rc::clone(&seen4);
        move || {
            let log = Rc::clone(&seen);
            view! {
                <DropdownMenu
                    trigger="HiddenAnchorMenu"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("HiddenAnchorMenu")
                        .open(false)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            log.borrow_mut().push((open, details.reason()));
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount hidden anchor menu");

    let scope4 = rt4.task_scope();
    let t4 = rt4.spawn_task(scope4, |_| ()).expect("spawn hide anchor");
    rt4.task_done(t4, {
        let handle = handle4.clone();
        move |_| {
            handle.anchor_visibility(false);
            handle.open();
            Ok(())
        }
    })
    .expect("task hide anchor");
    rt4.settle_tasks().expect("settle hide anchor");
    assert!(!handle4.is_open());
    assert!(
        seen4.borrow().is_empty(),
        "opening a menu while its anchor is hidden must not fire on_open_change(true): {:?}",
        seen4.borrow()
    );
}

#[test]
fn controlled_menu_presyncs_before_close_and_callback_writeback_reentry() {
    let handle = MenuHandle::new();
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let veto_open = Rc::new(Cell::new(false));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let handle = handle.clone();
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        let veto_open = Rc::clone(&veto_open);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let re_handle = handle.clone();
            let seen_cb = Rc::clone(&seen);
            let veto_cb = Rc::clone(&veto_open);
            view! {
                <DropdownMenu
                    trigger="SyncMenu"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("SyncMenu")
                        .open(open_sig)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            open_sig.set(open);
                            if open && veto_cb.get() {
                                re_handle.close();
                            }
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount sync controlled menu");

    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();

    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn 1a");
    rt.task_done(t1, {
        let h = handle.clone();
        move |_| {
            open_sig.set(true);
            h.close();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1a");
    rt.settle_tasks().expect("settle 1a");
    rt.settle_observations().expect("obs 1a");
    assert!(!handle.is_open());
    assert_eq!(*seen.borrow(), vec![(false, ChangeReason::Imperative)]);

    seen.borrow_mut().clear();
    veto_open.set(true);
    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn 1b");
    rt.task_done(t2, {
        let h = handle.clone();
        move |_| {
            h.open();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1b");
    rt.settle_tasks().expect("settle 1b");
    rt.settle_observations().expect("obs 1b");
    assert!(!handle.is_open());
    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::Imperative),
            (false, ChangeReason::Imperative),
        ]
    );
}

#[test]
fn controlled_menu_trigger_arrow_up_respects_preemption_and_async_open() {
    // 1. 预同步订阅者抢占：`open_sig` 置 true 后直接对 trigger 派发 ArrowUp，订阅者调用 `close()`；
    //    外层陈旧 ArrowUp 必须被放弃，不得在菜单已关闭时再派发 `Key::End` 或陈旧打开回调。
    let handle1 = MenuHandle::new();
    let sig1_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen1: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt1 = Runtime::with_clock(FakeClock::new());
    rt1.mount({
        let handle = handle1.clone();
        let sig_slot = Rc::clone(&sig1_slot);
        let seen = Rc::clone(&seen1);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let seen_cb = Rc::clone(&seen);
            view! {
                <DropdownMenu
                    trigger="PreemptArrowUp"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("PreemptArrowUp")
                        .open(open_sig)
                        .on_open_change(move |open: bool, details: ChangeDetails| {
                            seen_cb.borrow_mut().push((open, details.reason()));
                            open_sig.set(open);
                        })}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount preempt arrow-up menu");

    let open_sig1 = sig1_slot.borrow().expect("open_sig1");
    let preempted = Rc::new(Cell::new(false));
    let _sub1 = handle1.subscribe({
        let h = handle1.clone();
        let preempted = Rc::clone(&preempted);
        move || {
            if h.is_open() && !preempted.replace(true) {
                h.close();
            }
        }
    });
    let trigger1 = rt1
        .presentation()
        .expect("snapshot")
        .find_label("PreemptArrowUp")
        .expect("trigger1")
        .id();
    let scope1 = rt1.task_scope();
    let t_open = rt1.spawn_task(scope1, |_| ()).expect("spawn open sig");
    rt1.task_done(t_open, move |_| {
        open_sig1.set(true);
        Ok(())
    })
    .expect("task open sig");
    rt1.settle_tasks().expect("settle open sig");
    // 不调用 settle_observations，直接向 trigger 发送 ArrowUp。
    rt1.focus_node(trigger1).expect("focus trigger1");
    rt1.keydown_node(trigger1, Key::ArrowUp)
        .expect("preempted arrow up");
    rt1.settle_observations().expect("obs 1");
    assert!(preempted.get());
    assert!(!handle1.is_open());
    assert_eq!(handle1.active_key(), None);
    assert_eq!(
        *seen1.borrow(),
        vec![(false, ChangeReason::Imperative)],
        "preempted trigger ArrowUp must not fire stale open or Key::End"
    );

    // 2. 异步受控打开：关闭态 trigger ArrowUp 后父级异步写回 `open_sig = true` -> 活动项落到末项 `"format"`。
    let handle2 = MenuHandle::new();
    let sig2_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let handle = handle2.clone();
        let sig_slot = Rc::clone(&sig2_slot);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            view! {
                <DropdownMenu
                    trigger="AsyncArrowUpMenu"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("AsyncArrowUpMenu")
                        .open(open_sig)
                        .on_open_change(|_open: bool, _details: ChangeDetails| {})}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount async arrow-up menu");

    let open_sig2 = sig2_slot.borrow().expect("open_sig2");
    let trigger2 = rt2
        .presentation()
        .expect("snapshot")
        .find_label("AsyncArrowUpMenu")
        .expect("trigger2")
        .id();
    rt2.focus_node(trigger2).expect("focus trigger2");
    rt2.keydown_node(trigger2, Key::ArrowUp)
        .expect("arrow up 2");
    assert!(!handle2.is_open());

    let scope2 = rt2.task_scope();
    let t_wb = rt2.spawn_task(scope2, |_| ()).expect("spawn wb");
    rt2.task_done(t_wb, move |_| {
        open_sig2.set(true);
        Ok(())
    })
    .expect("task wb");
    rt2.settle_tasks().expect("settle wb");
    rt2.settle_observations().expect("obs 2");
    assert!(handle2.is_open());
    assert_eq!(
        handle2.active_key().as_deref(),
        Some("format"),
        "controlled DropdownMenu opened asynchronously via ArrowUp must activate last item"
    );

    // 3. 受控拒绝 ArrowUp（父级保持 open=false 跨过观察结算）后再由父级被动置 open=true：
    //    不得残留上次 ArrowUp 的末项定位意图，活动项应从首项 `"open"` 开始。
    let handle3 = MenuHandle::new();
    let sig3_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount({
        let handle = handle3.clone();
        let sig_slot = Rc::clone(&sig3_slot);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            view! {
                <DropdownMenu
                    trigger="RefusedArrowUpMenu"
                    items={entries()}
                    on_select={move |_selection: MenuSelection| {}}
                    options={DropdownMenuOptions::new()
                        .label("RefusedArrowUpMenu")
                        .open(open_sig)
                        .on_open_change(|_open: bool, _details: ChangeDetails| {})}
                    handle={handle}
                />
            }
        }
    })
    .expect("mount refused arrow-up menu");

    let open_sig3 = sig3_slot.borrow().expect("open_sig3");
    let trigger3 = rt3
        .presentation()
        .expect("snapshot")
        .find_label("RefusedArrowUpMenu")
        .expect("trigger3")
        .id();
    rt3.focus_node(trigger3).expect("focus trigger3");
    rt3.keydown_node(trigger3, Key::ArrowUp)
        .expect("refused arrow up 3");
    rt3.settle_observations()
        .expect("settle refused arrow up 3");
    assert!(!handle3.is_open());

    let scope3 = rt3.task_scope();
    let t_passive = rt3.spawn_task(scope3, |_| ()).expect("spawn passive open");
    rt3.task_done(t_passive, move |_| {
        open_sig3.set(true);
        Ok(())
    })
    .expect("task passive open");
    rt3.settle_tasks().expect("settle passive open");
    rt3.settle_observations().expect("obs passive open");
    assert!(handle3.is_open());
    assert_eq!(
        handle3.active_key().as_deref(),
        Some("new"),
        "refused controlled ArrowUp must not leak end-item positioning into a later passive open"
    );

    // 4. 受控打开态收到 OutsidePress 等待异步关闭期间，被动悬停菜单项不得抹掉 OutsidePress 原因：
    //    延迟写回 open=false 后不得把焦点误拉回 trigger。
    let handle4 = MenuHandle::new();
    let sig4_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut rt4 = Runtime::with_clock(FakeClock::new());
    rt4.mount({
        let handle = handle4.clone();
        let sig_slot = Rc::clone(&sig4_slot);
        move || {
            let open_sig = signal(true);
            *sig_slot.borrow_mut() = Some(open_sig);
            view! {
                <view>
                    <button aria:label="MenuOutside">"Outside"</button>
                    <DropdownMenu
                        trigger="PassiveHoverMenu"
                        items={entries()}
                        on_select={move |_selection: MenuSelection| {}}
                        options={DropdownMenuOptions::new()
                            .label("PassiveHoverMenu")
                            .open(open_sig)
                            .on_open_change(|_open: bool, _details: ChangeDetails| {})}
                        handle={handle}
                    />
                </view>
            }
        }
    })
    .expect("mount passive hover menu");

    let open_sig4 = sig4_slot.borrow().expect("open_sig4");
    let trigger4 = rt4
        .presentation()
        .expect("snapshot")
        .find_label("PassiveHoverMenu")
        .expect("trigger4")
        .id();
    let outside4 = rt4
        .presentation()
        .expect("snapshot")
        .find_label("MenuOutside")
        .expect("outside4")
        .id();
    let wrap_item = rt4
        .presentation()
        .expect("snapshot")
        .find_label("Word wrap")
        .expect("Word wrap item")
        .id();
    rt4.focus_node(outside4).expect("focus outside4");
    let scope4 = rt4.task_scope();
    let t_out4 = rt4.spawn_task(scope4, |_| ()).expect("spawn outside 4");
    rt4.task_done(t_out4, {
        let h = handle4.clone();
        move |_| {
            h.outside_press_with_source(ChangeSource::Mouse);
            Ok(())
        }
    })
    .expect("task outside 4");
    rt4.settle_tasks().expect("settle outside 4");

    // 指针被动悬停到菜单项上。
    let rect = Rect::new(0.0, 0.0, 120.0, 32.0);
    let path = HitPath::new(vec![HitLevel::new(wrap_item, rect)]);
    rt4.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            1,
            PointerType::Mouse,
            Point::new(10.0, 10.0),
        )
        .with_hit_path(Some(path)),
    )
    .expect("hover menu item");

    let t_wb4 = rt4.spawn_task(scope4, |_| ()).expect("spawn wb 4");
    rt4.task_done(t_wb4, move |_| {
        open_sig4.set(false);
        Ok(())
    })
    .expect("task wb 4");
    rt4.settle_tasks().expect("settle wb 4");
    rt4.settle_observations().expect("obs wb 4");
    assert!(!handle4.is_open());
    assert_ne!(
        rt4.presentation().expect("snapshot").focus(),
        Some(trigger4),
        "passive menu item hover during pending async OutsidePress must not restore focus to trigger"
    );

    // 5. 关闭态 ArrowUp 后窗口隐藏再被动写回 `open=true`：
    //    `window_hidden()` 必须清掉在途 `pending_open_end`，后续被动打开应停在首项 `"new"`。
    rt4.focus_node(trigger4).expect("focus trigger4 again");
    rt4.keydown_node(trigger4, Key::ArrowUp)
        .expect("arrow up on closed menu");
    let t_hide4 = rt4.spawn_task(scope4, |_| ()).expect("spawn hide 4");
    rt4.task_done(t_hide4, {
        let h = handle4.clone();
        move |_| {
            h.window_hidden();
            open_sig4.set(true);
            Ok(())
        }
    })
    .expect("task hide 4");
    rt4.settle_tasks().expect("settle hide 4");
    rt4.settle_observations().expect("obs hide 4");
    assert!(handle4.is_open());
    assert_eq!(
        handle4.active_key().as_deref(),
        Some("new"),
        "window_hidden on closed menu must clear pending_open_end before a later open"
    );

    // 关闭态 `ArrowUp` 后收到 `anchor_visibility(false)`：同样必须清除 `pending_open_end`。
    let t_close4 = rt4.spawn_task(scope4, |_| ()).expect("spawn close 4");
    rt4.task_done(t_close4, move |_| {
        open_sig4.set(false);
        Ok(())
    })
    .expect("task close 4");
    rt4.settle_tasks().expect("settle close 4");
    rt4.settle_observations().expect("obs close 4");
    rt4.focus_node(trigger4)
        .expect("focus trigger4 for anchor hidden");
    rt4.keydown_node(trigger4, Key::ArrowUp)
        .expect("arrow up before menu anchor hidden");
    let t_anchor_hide4 = rt4.spawn_task(scope4, |_| ()).expect("spawn anchor hide 4");
    rt4.task_done(t_anchor_hide4, {
        let h = handle4.clone();
        move |_| {
            h.anchor_visibility(false);
            h.anchor_visibility(true);
            open_sig4.set(true);
            Ok(())
        }
    })
    .expect("task anchor hide 4");
    rt4.settle_tasks().expect("settle anchor hide 4");
    rt4.settle_observations().expect("obs anchor hide 4");
    assert!(handle4.is_open());
    assert_eq!(
        handle4.active_key().as_deref(),
        Some("new"),
        "closed anchor_visibility(false) on menu must clear pending_open_end before a later imperative open"
    );
}

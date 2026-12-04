//! 菜单组件经 facade 公共路径挂载的结构与语义。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::ui::menu::{
    DropdownMenu, DropdownMenuOptions, Menu, MenuCheckboxItem, MenuEntry, MenuHandle, MenuItem,
    MenuOptions, MenuRadioItem, MenuSelection, MenuSubmenu,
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

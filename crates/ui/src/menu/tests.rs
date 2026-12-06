//! 菜单根关闭派发的原因：经 `test_seam` 观察，不改变公开回调。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_macro::view;
use zenui_runtime::{Intent, Runtime};

use super::*;

#[test]
fn activating_an_item_closes_the_root_with_an_item_press_reason() {
    crate::test_seam::take();
    let selected: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&selected);
    let handle = MenuHandle::new();
    let captured = handle.clone();
    let opener = handle.clone();
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            view! {
                root = ::zenui_runtime;
                <view>
                <button aria:label="Open menu" on:click={move |_| opener.open()}>"O"</button>
                <DropdownMenu
                    trigger="Actions"
                    items={vec![MenuEntry::Action(MenuItem::new("new", "New"))]}
                    on_select={move |selection: MenuSelection| {
                        record.borrow_mut().push(selection.key().to_owned());
                    }}
                    options={DropdownMenuOptions::new().label("Actions")}
                    handle={captured}
                />
                </view>
            }
        })
        .expect("mount the dropdown menu");

    runtime.click_label("Open menu").expect("open");
    crate::test_seam::take();

    let item = runtime
        .presentation()
        .expect("snapshot")
        .find_label("New")
        .expect("the menu item")
        .id();
    runtime
        .dispatch_intent(Intent::click(item))
        .expect("activate the item");

    assert_eq!(*selected.borrow(), ["new"]);
    assert!(
        crate::test_seam::saw_reason(ChangeReason::ItemPress),
        "the root close after an item activation must keep the item's reason"
    );
    assert!(!handle.is_open());
}

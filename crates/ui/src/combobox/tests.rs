//! 组合框控制器派发的原因：经 `test_seam` 观察，不改变公开回调。

#![allow(unused_braces)]

use zenui_behavior::kernel::ChangeReason;
use zenui_macro::view;
use zenui_runtime::{Intent, Key, Modifiers, Runtime};

use super::*;

/// Alt 修饰键：`Modifiers::new(control, shift, alt, meta)`。
fn alt() -> Modifiers {
    Modifiers::new(false, false, true, false)
}

#[test]
fn alt_arrow_up_closes_with_an_escape_key_reason() {
    crate::test_seam::take();
    let handle = ComboboxHandle::new();
    let mut runtime = Runtime::new();
    let captured = handle.clone();
    let opener = handle.clone();
    runtime
        .mount(move || {
            view! {
                root = ::zenui_runtime;
                <view>
                <button aria:label="Open combobox" on:click={move |_| opener.open()}>"O"</button>
                <Combobox
                    label="Fruit"
                    value={ComboboxText::Uncontrolled(String::new())}
                    selected={ListSelection::from(Vec::<String>::new())}
                    items={vec![ListEntry::Option(ListOption::new("apple", "Apple"))]}
                    on_input={|_text: String| {}}
                    on_select={|_key: Option<String>, _| {}}
                    options={ComboboxOptions::default()}
                    handle={captured}
                />
                </view>
            }
        })
        .expect("mount the combobox");

    runtime.click_label("Open combobox").expect("open");
    assert!(handle.is_open(), "the combobox opens before the close key");
    crate::test_seam::take();

    let input = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("the combobox input")
        .id();
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::ArrowUp,
            zenui_runtime::Code::Other(0),
            alt(),
            false,
        ))
        .expect("alt+arrow up");

    assert!(
        crate::test_seam::saw_closed(ChangeReason::EscapeKey),
        "Alt+ArrowUp is the combobox close key and must report `escape-key`"
    );
    assert!(!handle.is_open());
}

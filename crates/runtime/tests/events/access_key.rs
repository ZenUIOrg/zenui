//! access key 与 Alt 助记符：显示瞬态由宿主/`SceneEnv` 承担，本组用例覆盖
//! runtime 的解析、冲突、作用域与激活路由。
#![allow(unused_braces)]

use std::cell::RefCell;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

thread_local! {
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

fn alt() -> Modifiers {
    Modifiers::new(false, false, true, false)
}

/// 向节点派发一次 Alt+字符 keydown；节点只决定路由起点，助记符在整棵树
/// 或 topmost 作用域内解析。
fn alt_press(app: &mut Runtime, target: NodeId, key: char) -> TurnReport {
    app.dispatch_intent(Intent::keydown_with(
        target,
        Key::Character(key),
        Code::Key(key),
        alt(),
        false,
    ))
    .expect("access-key turn")
}

fn alt_repeat(app: &mut Runtime, target: NodeId, key: char) -> TurnReport {
    app.dispatch_intent(Intent::keydown_with(
        target,
        Key::Character(key),
        Code::Key(key),
        alt(),
        true,
    ))
    .expect("repeated access-key turn")
}

#[component]
fn AccessApp() -> MountResult<MountPlan> {
    view! {
        <view>
            <button
                aria:label="save"
                access-key="s"
                on:click={|| push("save")}
            >"Save"</button>
            <button
                aria:label="open"
                access-key="o"
                on:click={|| push("open")}
            >"Open"</button>
        </view>
    }
}

fn mount_access_app() -> Runtime {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <AccessApp /> }).expect("mount");
    app
}

#[test]
fn alt_letter_activates_the_declared_access_key_without_focus() {
    let mut app = mount_access_app();
    let save = label_id(&app, "save");
    assert!(app.focused().is_none(), "activation does not require focus");

    alt_press(&mut app, save, 's');
    assert_eq!(take_log(), ["save"]);

    alt_press(&mut app, save, 'O');
    assert_eq!(
        take_log(),
        ["open"],
        "ASCII access keys match case-insensitively"
    );
    assert!(
        app.focused().is_none(),
        "a mnemonic activates without moving focus"
    );
}

#[test]
fn a_non_matching_or_modified_key_does_not_activate() {
    let mut app = mount_access_app();
    let save = label_id(&app, "save");

    alt_press(&mut app, save, 'x');
    assert!(take_log().is_empty(), "unknown keys have no target");

    app.dispatch_intent(Intent::keydown_with(
        save,
        Key::Character('s'),
        Code::Key('s'),
        Modifiers::new(false, true, true, false),
        false,
    ))
    .expect("control+alt turn");
    assert!(take_log().is_empty(), "Ctrl+Alt is AltGr, not a mnemonic");

    let report = app
        .dispatch_intent(Intent::keydown_with(
            save,
            Key::Character('s'),
            Code::Key('s'),
            Modifiers::default(),
            false,
        ))
        .expect("plain character turn");
    assert!(report.is_ok());
    assert!(take_log().is_empty(), "a plain character is not a mnemonic");
}

#[test]
fn repeated_alt_letter_activates_only_once() {
    let mut app = mount_access_app();
    let save = label_id(&app, "save");

    alt_repeat(&mut app, save, 's');
    assert!(take_log().is_empty(), "auto-repeat is not an activation");
    alt_press(&mut app, save, 's');
    assert_eq!(take_log(), ["save"]);
}

#[component]
fn ConflictApp() -> MountResult<MountPlan> {
    view! {
        <view>
            <button
                aria:label="first"
                access-key="x"
                on:click={|| push("first")}
            >"First"</button>
            <button
                aria:label="second"
                access-key="x"
                on:click={|| push("second")}
            >"Second"</button>
        </view>
    }
}

#[test]
fn duplicate_access_keys_resolve_to_the_first_registered_element() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ConflictApp /> }).expect("mount");
    let second = label_id(&app, "second");

    alt_press(&mut app, second, 'x');
    assert_eq!(
        take_log(),
        ["first"],
        "registration order wins regardless of dispatch target"
    );
    alt_press(&mut app, second, 'x');
    assert_eq!(take_log(), ["first"], "the winner is stable");
}

#[component]
fn DisabledApp() -> MountResult<MountPlan> {
    view! {
        <view>
            <button
                aria:label="disabled"
                access-key="x"
                disabled={true}
                on:click={|| push("disabled")}
            >"Disabled"</button>
            <button
                aria:label="enabled"
                access-key="x"
                on:click={|| push("enabled")}
            >"Enabled"</button>
            <view access-key="g" disabled={true}>
                <button
                    aria:label="nested"
                    access-key="n"
                    on:click={|| push("nested")}
                >"Nested"</button>
            </view>
        </view>
    }
}

#[test]
fn disabled_elements_and_their_subtrees_are_skipped() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <DisabledApp /> }).expect("mount");
    let enabled = label_id(&app, "enabled");

    alt_press(&mut app, enabled, 'x');
    assert_eq!(
        take_log(),
        ["enabled"],
        "a disabled duplicate does not own the key"
    );
    alt_press(&mut app, enabled, 'n');
    assert!(
        take_log().is_empty(),
        "a disabled ancestor disables its whole subtree"
    );
}

#[component]
fn ScopeApp() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button
                aria:label="launch"
                access-key="l"
                on:click={move || open.set(true)}
            >"Launch"</button>
            <button
                aria:label="background"
                access-key="b"
                on:click={|| push("background")}
            >"Background"</button>
            <overlay open={open}>
                <view role="dialog" modal={true} aria:label="dialog">
                    <button
                        aria:label="dialog-save"
                        access-key="b"
                        on:click={|| push("dialog-b")}
                    >"Save"</button>
                    <button
                        aria:label="dialog-close"
                        access-key="i"
                        on:click={move || open.set(false)}
                    >"Close"</button>
                </view>
            </overlay>
        </view>
    }
}

#[test]
fn access_keys_resolve_inside_the_topmost_modal_scope() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ScopeApp /> }).expect("mount");
    let launch = label_id(&app, "launch");

    // 关闭的 overlay 子树不参与助记符；背景正常可见。
    alt_press(&mut app, launch, 'b');
    assert_eq!(take_log(), ["background"]);
    alt_press(&mut app, launch, 'i');
    assert!(
        take_log().is_empty(),
        "a closed overlay subtree has no reachable access keys"
    );
    assert!(!app.has_modal_scope(), "the closed overlay is not a scope");

    app.click_node(launch).expect("open the modal");
    assert!(app.has_modal_scope(), "the overlay opened the scope");

    // 背景的 access key 不可达；同键在作用域内解析到 dialog 控件。
    let close = label_id(&app, "dialog-close");
    alt_press(&mut app, close, 'b');
    assert_eq!(
        take_log(),
        ["dialog-b"],
        "the topmost scope owns the key; the background is inert"
    );

    // 作用域内的关闭按钮正常工作，关闭后背景助记符恢复。
    alt_press(&mut app, close, 'i');
    assert!(!app.has_modal_scope(), "the dialog closed");
    alt_press(&mut app, launch, 'b');
    assert_eq!(take_log(), ["background"]);
}

#[test]
fn a_consuming_keydown_handler_wins_over_the_mnemonic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <view>
                <button
                    aria:label="guard"
                    access-key="g"
                    on:keydown={|event: &mut KeyEvent| {
                        event.consume();
                        push("guard-keydown");
                    }}
                    on:click={|| push("guard-click")}
                >"Guard"</button>
            </view>
        }
    })
    .expect("mount");
    let guard = label_id(&app, "guard");
    app.focus_node(guard).expect("focus the guard");

    alt_press(&mut app, guard, 'g');
    assert_eq!(
        take_log(),
        ["guard-keydown"],
        "an explicit consume stops the mnemonic default"
    );
}

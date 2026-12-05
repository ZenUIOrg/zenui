//! `Button` 与 `IconButton` 的指针、键盘、助记符、禁用/加载与语义矩阵。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotNode;
use zenui::style::token::{ColorToken, TokenId};
use zenui::style::{Condition, Property, StyleValue};
use zenui::ui::{Button, ButtonOptions, ButtonSize, ButtonVariant, IconButton, IconButtonOptions};

use super::support::{
    alt_key, click_pointer, hit, label_id, mirrors_rtl, mouse, repeat_key, snapshot,
};

fn counting_button(
    label: &'static str,
    options: ButtonOptions,
) -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let count = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let count = Rc::clone(&count);
            move || {
                view! {
                    <Button
                        label={label}
                        on_click={move || count.set(count.get() + 1)}
                        options={options}
                    />
                }
            }
        })
        .expect("mount");
    let node = label_id(&runtime, label);
    (runtime, count, node)
}

#[test]
fn a_pointer_press_focuses_and_releases_into_exactly_one_activation() {
    let (mut runtime, count, node) = counting_button(
        "Save",
        ButtonOptions::default().variant(ButtonVariant::Primary),
    );

    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 0);
    assert_eq!(count.get(), 0, "the press alone never activates");
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.tag),
        Some("button"),
        "pressing focuses the button"
    );

    mouse(&mut runtime, PointerEventKind::Up, Some(hit(node)), 100);
    assert_eq!(count.get(), 1, "one click is one activation");

    // 抬起落在目标之外：捕获只收束按压，不合成 click。
    mouse(&mut runtime, PointerEventKind::Down, Some(hit(node)), 200);
    mouse(&mut runtime, PointerEventKind::Up, None, 300);
    assert_eq!(count.get(), 1, "releasing outside does not activate");

    click_pointer(&mut runtime, node, 400);
    assert_eq!(count.get(), 2);
}

#[test]
fn enter_space_and_key_repeat_never_double_activate() {
    let (mut runtime, count, node) = counting_button("Save", ButtonOptions::default());

    runtime.keydown_node(node, Key::Enter).expect("enter");
    assert_eq!(count.get(), 1);

    repeat_key(&mut runtime, node, Key::Enter);
    assert_eq!(count.get(), 1, "key repeat is not a new activation");

    runtime.keydown_node(node, Key::Space).expect("space");
    assert_eq!(
        count.get(),
        2,
        "the consumed key never reaches a native default"
    );
}

#[test]
fn access_keys_activate_once_and_resolve_conflicts_by_mount_order() {
    let save = Rc::new(Cell::new(0u32));
    let open = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let save = Rc::clone(&save);
            let open = Rc::clone(&open);
            move || {
                view! {
                    <view>
                        <Button
                            label="Save"
                            on_click={move || save.set(save.get() + 1)}
                            options={ButtonOptions::default().access_key('s')}
                        />
                        <Button
                            label="Open"
                            on_click={move || open.set(open.get() + 1)}
                            options={ButtonOptions::default().access_key('o')}
                        />
                    </view>
                }
            }
        })
        .expect("mount");
    let save_node = label_id(&runtime, "Save");
    let open_node = label_id(&runtime, "Open");

    alt_key(&mut runtime, open_node, 's');
    assert_eq!((save.get(), open.get()), (1, 0), "the declared key wins");

    alt_key(&mut runtime, save_node, 'O');
    assert_eq!(
        (save.get(), open.get()),
        (1, 1),
        "ASCII access keys match case-insensitively"
    );
    assert!(
        runtime.focused().is_none(),
        "mnemonic activation does not move focus"
    );

    // 冲突：前序注册的第一个元素拥有该键。
    let first = Rc::new(Cell::new(0u32));
    let second = Rc::new(Cell::new(0u32));
    let mut conflicted = Runtime::with_clock(FakeClock::new());
    conflicted
        .mount({
            let first = Rc::clone(&first);
            let second = Rc::clone(&second);
            move || {
                view! {
                    <view>
                        <Button
                            label="First"
                            on_click={move || first.set(first.get() + 1)}
                            options={ButtonOptions::default().access_key('k')}
                        />
                        <Button
                            label="Second"
                            on_click={move || second.set(second.get() + 1)}
                            options={ButtonOptions::default().access_key('k')}
                        />
                    </view>
                }
            }
        })
        .expect("mount");
    let first_node = label_id(&conflicted, "First");
    alt_key(&mut conflicted, first_node, 'k');
    assert_eq!((first.get(), second.get()), (1, 0));
}

/// 内部持有加载 signal 的挂载单元；switch 按钮在同一棵树里切换它。
#[component]
fn LoadingButton(count: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let loading = signal(false);
    view! {
        <view>
            <Button
                label="Run"
                on_click={move || count.set(count.get() + 1)}
                options={ButtonOptions::default()
                    .loading(loading)
                    .access_key('r')}
            />
            <button
                aria:label="toggle-loading"
                on:click={move || loading.set(!loading.get())}
            >"L"</button>
        </view>
    }
}

#[test]
fn loading_reuses_disabled_semantics_and_blocks_a_mid_press_activation() {
    let count = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let count = Rc::clone(&count);
            move || view! { <LoadingButton count={count} /> }
        })
        .expect("mount");
    let run = label_id(&runtime, "Run");
    let toggle = label_id(&runtime, "toggle-loading");

    // 按下之后、抬起之前进入加载：禁用门必须在同一序列里挡住 click。
    mouse(&mut runtime, PointerEventKind::Down, Some(hit(run)), 0);
    runtime.click_node(toggle).expect("toggle loading");
    let presenting = snapshot(&runtime);
    assert!(
        presenting.find_label("Run").expect("button").disabled(),
        "loading publishes disabled semantics"
    );

    mouse(&mut runtime, PointerEventKind::Up, Some(hit(run)), 100);
    assert_eq!(
        count.get(),
        0,
        "a mid-press loading transition suppresses activation"
    );

    let _ = runtime.click_node(run);
    runtime.keydown_node(run, Key::Enter).expect("enter");
    alt_key(&mut runtime, run, 'r');
    assert_eq!(
        count.get(),
        0,
        "disabled rejects pointer, keyboard and mnemonic paths"
    );

    runtime.click_node(toggle).expect("stop loading");
    click_pointer(&mut runtime, run, 200);
    assert_eq!(
        count.get(),
        1,
        "re-enabling restores the same single activation path"
    );
}

#[test]
fn variants_select_tokenized_backgrounds_and_sizes_keep_their_own_classes() {
    let expected = [
        (ButtonVariant::Primary, ColorToken::Primary),
        (ButtonVariant::Secondary, ColorToken::Muted),
        (ButtonVariant::Ghost, ColorToken::Surface),
        (ButtonVariant::Destructive, ColorToken::Destructive),
    ];
    for (variant, token) in expected {
        for size in [ButtonSize::Small, ButtonSize::Medium, ButtonSize::Large] {
            let (runtime, _count, _node) = counting_button(
                "Variant",
                ButtonOptions::default().variant(variant).size(size),
            );
            let presenting = snapshot(&runtime);
            let element = presenting.find_label("Variant").expect("button");
            let background = element
                .styles()
                .iter()
                .find(|declaration| {
                    declaration.property() == Property::Background
                        && declaration.condition() == Condition::BASE
                })
                .map(|declaration| declaration.value());
            assert_eq!(
                background,
                Some(StyleValue::Token(TokenId::Color(token))),
                "{variant:?}/{size:?} selects a theme token"
            );
        }
    }
}

#[test]
fn icon_placement_is_logical_and_directional_glyphs_mirror_in_rtl() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Button
                        label="Next"
                        on_click={|| {}}
                        options={ButtonOptions::default()
                            .icon("chevron-right")
                            .variant(ButtonVariant::Ghost)}
                    />
                    <Button
                        label="Back"
                        on_click={|| {}}
                        options={ButtonOptions::default()
                            .icon("chevron-right")
                            .icon_position(zenui::ui::IconPosition::Trailing)
                            .variant(ButtonVariant::Ghost)}
                    />
                    <Button
                        label="Plain"
                        on_click={|| {}}
                        options={ButtonOptions::default().icon("check")}
                    />
                </view>
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);

    let leading = presenting.find_label("Next").expect("leading button");
    assert!(
        matches!(leading.children().next(), Some(SnapshotNode::Element(icon)) if mirrors_rtl(icon)),
        "a leading directional icon is first and mirrors in RTL"
    );
    assert!(
        matches!(leading.children().last(), Some(SnapshotNode::Text(text)) if text.text() == "Next"),
        "the label follows the leading icon"
    );

    let trailing = presenting.find_label("Back").expect("trailing button");
    assert!(
        matches!(trailing.children().next(), Some(SnapshotNode::Text(text)) if text.text() == "Back"),
        "a trailing icon leaves the label first"
    );
    assert!(
        matches!(trailing.children().last(), Some(SnapshotNode::Element(icon)) if icon.tag() == "icon"),
        "the trailing icon is the last child"
    );

    let plain = presenting.find_label("Plain").expect("plain button");
    let icon = plain
        .children()
        .find_map(|child| match child {
            SnapshotNode::Element(element) if element.tag() == "icon" => Some(element),
            _ => None,
        })
        .expect("decorative icon");
    assert!(
        !mirrors_rtl(icon),
        "only directional glyphs opt into RTL mirroring"
    );
}

#[test]
fn an_empty_label_is_rejected_before_an_unnamed_control_is_published() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <IconButton
                    label=""
                    icon="x"
                    on_click={|| {}}
                    options={IconButtonOptions::default()}
                />
            }
        })
        .expect_err("an icon button without a name is a mount error");
    assert!(
        matches!(error, MountError::Component("IconButton")),
        "{error:?}"
    );

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Button
                    label="   "
                    on_click={|| {}}
                    options={ButtonOptions::default()}
                />
            }
        })
        .expect_err("whitespace is not an accessible name");
    assert!(
        matches!(error, MountError::Component("Button")),
        "{error:?}"
    );

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Button
                    label="Save"
                    on_click={|| {}}
                    options={ButtonOptions::default().icon("")}
                />
            }
        })
        .expect_err("an empty icon name is not a scene key");
    assert!(
        matches!(error, MountError::Component("Button")),
        "{error:?}"
    );

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Button
                    label="Save"
                    on_click={|| {}}
                    options={ButtonOptions::default().access_key(' ')}
                />
            }
        })
        .expect_err("whitespace is not an activatable mnemonic");
    assert!(
        matches!(error, MountError::Component("Button")),
        "{error:?}"
    );
}

#[test]
fn icon_button_keeps_a_required_name_and_a_decorative_icon() {
    let count = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let count = Rc::clone(&count);
            move || {
                view! {
                    <IconButton
                        label="Close"
                        icon="x"
                        on_click={move || count.set(count.get() + 1)}
                        options={IconButtonOptions::default()}
                    />
                }
            }
        })
        .expect("mount");
    let node = label_id(&runtime, "Close");
    let presenting = snapshot(&runtime);
    let button = presenting.find_label("Close").expect("button");
    assert_eq!(button.tag(), "button");
    assert_eq!(
        button.label(),
        Some("Close"),
        "the icon-only button keeps its name"
    );
    assert!(button.semantics().has_action(SnapshotAction::Click));
    assert!(!button.semantics().has_action(SnapshotAction::Change));

    let icon = button
        .children()
        .find_map(|child| match child {
            SnapshotNode::Element(element) if element.tag() == "icon" => Some(element),
            _ => None,
        })
        .expect("icon leaf");
    assert_eq!(
        icon.attr("name").and_then(|value| value.as_text()),
        Some("x")
    );
    assert_eq!(icon.label(), None, "the icon is decorative");
    assert!(!icon.semantics().has_action(SnapshotAction::Click));

    click_pointer(&mut runtime, node, 0);
    assert_eq!(count.get(), 1);
}

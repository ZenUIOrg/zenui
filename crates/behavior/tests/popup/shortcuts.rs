//! A10-8 分层快捷键测试：键与修饰键解析、命名 scope、层序与 LIFO、阻塞暂停、
//! 输入焦点门、重复按键门与 Escape 让位。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::popup::PopupEvent;
use zenui_behavior::shortcuts::{
    AllowInInput, ShortcutInput, ShortcutLayer, ShortcutOptions, ShortcutPlatform,
    ShortcutRegistry, ShortcutSpec,
};
use zenui_view::{Key, Modifiers};

use crate::support::{panel, register, request_close, request_open, stack};

fn mods(shift: bool, control: bool, alt: bool, meta: bool) -> Modifiers {
    Modifiers::new(shift, control, alt, meta)
}

fn plain() -> Modifiers {
    mods(false, false, false, false)
}

#[test]
fn chord_parsing_resolves_platform_mod_multi_chords_and_rejects_invalid() {
    let spec = ShortcutSpec::parse("$mod+shift+z mod+y").expect("parse multi-chord");
    assert_eq!(spec.chords().len(), 2);
    assert_eq!(spec.hint(ShortcutPlatform::Standard), "Ctrl+Shift+Z");
    assert_eq!(spec.hint(ShortcutPlatform::Apple), "⇧⌘Z");
    assert_eq!(
        spec.aria_keyshortcuts(ShortcutPlatform::Standard),
        "Control+Shift+Z Control+Y"
    );
    assert_eq!(
        spec.aria_keyshortcuts(ShortcutPlatform::Apple),
        "Shift+Meta+Z Meta+Y"
    );
    assert!(
        spec.matched(
            Key::Character('Z'),
            mods(true, true, false, false),
            ShortcutPlatform::Standard
        )
        .is_some()
    );
    assert!(
        spec.matched(
            Key::Character('y'),
            mods(false, false, false, true),
            ShortcutPlatform::Apple
        )
        .is_some()
    );
    assert!(
        spec.matched(
            Key::Character('y'),
            mods(false, true, false, false),
            ShortcutPlatform::Apple
        )
        .is_none()
    );

    assert!(ShortcutSpec::parse("").is_err());
    assert!(ShortcutSpec::parse("ctrl+ctrl+k").is_err());
    assert!(ShortcutSpec::parse("hyper+k").is_err());
    assert!(ShortcutSpec::parse("mod+unknownkey").is_err());
}

#[test]
fn layer_order_wins_and_same_layer_uses_lifo_with_duplicate_diagnostic() {
    let mut stack = stack();
    let lower = register(&mut stack, panel("lower"));
    let upper = register(&mut stack, panel("upper"));

    let registry = ShortcutRegistry::new();
    let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));

    let push_handler = |tag: &'static str| {
        let log = Rc::clone(&log);
        move |_input: ShortcutInput| log.borrow_mut().push(tag)
    };

    let page_first = registry
        .register("mod+k", ShortcutOptions::new(), push_handler("page-1"))
        .expect("page-1");
    let page_second = registry
        .register("mod+k", ShortcutOptions::new(), push_handler("page-2"))
        .expect("page-2");
    assert_eq!(
        registry.take_diagnostics().len(),
        1,
        "duplicate same-layer registration records a diagnostic"
    );

    let _lower_id = registry
        .register(
            "mod+k",
            ShortcutOptions::new().with_layer(ShortcutLayer::Popup(lower)),
            push_handler("lower"),
        )
        .expect("lower");
    let _upper_id = registry
        .register(
            "mod+k",
            ShortcutOptions::new().with_layer(ShortcutLayer::Popup(upper)),
            push_handler("upper"),
        )
        .expect("upper");

    let ctrl_k = ShortcutInput::new(Key::Character('k'), mods(false, true, false, false));

    // 无弹层打开时：同层后注册者（page-2）胜出。
    assert_eq!(registry.dispatch(&ctrl_k, &stack), Some(page_second));

    // 注销 page-2 后回落到 page-1。
    assert!(registry.unregister(page_second));
    assert_eq!(registry.dispatch(&ctrl_k, &stack), Some(page_first));

    // 打开 lower 后，lower 层序高于 Page 胜出。
    request_open(&mut stack, lower);
    registry.dispatch(&ctrl_k, &stack);

    // 打开 upper 后，upper 层序高于 lower 胜出。
    request_open(&mut stack, upper);
    registry.dispatch(&ctrl_k, &stack);

    // 关闭 upper 后回到 lower。
    request_close(&mut stack, upper);
    registry.dispatch(&ctrl_k, &stack);

    assert_eq!(
        *log.borrow(),
        vec!["page-2", "page-1", "lower", "upper", "lower"]
    );
}

#[test]
fn blocking_layer_pauses_lower_shortcuts_while_self_higher_and_persistent_run() {
    let mut stack = stack();
    let toast = stack.bind_persistent_layer("toast").expect("persistent");
    let below = register(&mut stack, panel("below"));
    let modal = register(&mut stack, panel("modal").with_modal(true));
    let child = register(&mut stack, panel("child").with_parent(modal));
    request_open(&mut stack, below);

    let registry = ShortcutRegistry::new();
    let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let push = |tag: &'static str| {
        let log = Rc::clone(&log);
        move |_input: ShortcutInput| log.borrow_mut().push(tag)
    };

    registry
        .register(
            "mod+1",
            ShortcutOptions::new().with_description("Page"),
            push("page"),
        )
        .expect("page");
    registry
        .register(
            "mod+2",
            ShortcutOptions::new()
                .with_layer(ShortcutLayer::Popup(below))
                .with_description("Below"),
            push("below"),
        )
        .expect("below");
    registry
        .register(
            "mod+3",
            ShortcutOptions::new()
                .with_layer(ShortcutLayer::Popup(modal))
                .with_description("Modal"),
            push("modal"),
        )
        .expect("modal");
    registry
        .register(
            "mod+4",
            ShortcutOptions::new()
                .with_layer(ShortcutLayer::Popup(child))
                .with_description("Child"),
            push("child"),
        )
        .expect("child");
    registry
        .register(
            "mod+5",
            ShortcutOptions::new()
                .with_layer(ShortcutLayer::Popup(toast.id()))
                .with_description("Toast"),
            push("toast"),
        )
        .expect("toast");
    registry
        .register(
            "mod+6",
            ShortcutOptions::new().with_layer(ShortcutLayer::Persistent),
            push("persistent"),
        )
        .expect("persistent");

    // 打开模态阻塞层与其子层：页面与 below 被暂停；modal、child 与持久层继续运行。
    request_open(&mut stack, modal);
    request_open(&mut stack, child);

    let ctrl = mods(false, true, false, false);
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('1'), ctrl), &stack)
            .is_none()
    );
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('2'), ctrl), &stack)
            .is_none()
    );
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('3'), ctrl), &stack)
            .is_some()
    );
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('4'), ctrl), &stack)
            .is_some()
    );
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('5'), ctrl), &stack)
            .is_some()
    );
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('6'), ctrl), &stack)
            .is_some()
    );

    let listed: Vec<String> = registry
        .list(&stack)
        .into_iter()
        .map(|info| info.keys)
        .collect();
    assert_eq!(listed, vec!["mod+3", "mod+4", "mod+5", "mod+6"]);
    assert_eq!(*log.borrow(), vec!["modal", "child", "toast", "persistent"]);

    // 关闭模态阻塞后，页面与 below 恢复可运行。
    request_close(&mut stack, modal);
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('1'), ctrl), &stack)
            .is_some()
    );
    assert!(
        registry
            .dispatch(&ShortcutInput::new(Key::Character('2'), ctrl), &stack)
            .is_some()
    );
}

#[test]
fn input_focus_gate_repeat_gate_scopes_composing_and_escape_yielding() {
    let mut stack = stack();
    let registry = ShortcutRegistry::new();
    let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let push = |tag: &'static str| {
        let log = Rc::clone(&log);
        move |_input: ShortcutInput| log.borrow_mut().push(tag)
    };

    // 输入焦点门：默认 Modifier 只在带命令修饰键时放行。
    registry
        .register("j", ShortcutOptions::new(), push("j-default"))
        .expect("j");
    registry
        .register("mod+k", ShortcutOptions::new(), push("mod-k-default"))
        .expect("mod+k");
    registry
        .register(
            "mod+z",
            ShortcutOptions::new().with_allow_in_input(AllowInInput::Never),
            push("mod-z-never"),
        )
        .expect("mod+z");
    registry
        .register(
            "f1",
            ShortcutOptions::new().with_allow_in_input(AllowInInput::Always),
            push("f1-always"),
        )
        .expect("f1");

    // 焦点在输入框内：plain `j` 与 `AllowInInput::Never` 的 `mod+z` 均被拦截；`mod+k` 与 `Always` 的 `f1` 放行。
    let typing_j = ShortcutInput::new(Key::Character('j'), plain()).with_typing_in_input(true);
    let typing_mod_k = ShortcutInput::new(Key::Character('k'), mods(false, true, false, false))
        .with_typing_in_input(true);
    let typing_mod_z = ShortcutInput::new(Key::Character('z'), mods(false, true, false, false))
        .with_typing_in_input(true);
    let typing_f1 = ShortcutInput::new(Key::Function(1), plain()).with_typing_in_input(true);

    assert!(registry.dispatch(&typing_j, &stack).is_none());
    assert!(registry.dispatch(&typing_mod_k, &stack).is_some());
    assert!(registry.dispatch(&typing_mod_z, &stack).is_none());
    assert!(registry.dispatch(&typing_f1, &stack).is_some());

    // 重复按键门：下层允许 repeat，但上层（同层后注册）不允许 repeat 时，胜者拦住重复且不穿透。
    registry
        .register(
            "r",
            ShortcutOptions::new().with_repeat(true),
            push("r-repeat"),
        )
        .expect("r-repeat");
    registry
        .register(
            "r",
            ShortcutOptions::new().with_repeat(false),
            push("r-once"),
        )
        .expect("r-once");
    let r_once = ShortcutInput::new(Key::Character('r'), plain());
    let r_repeat = r_once.with_repeat(true);
    assert!(registry.dispatch(&r_once, &stack).is_some());
    assert!(registry.dispatch(&r_repeat, &stack).is_none());

    // 允许重复的快捷键在 repeat 时照常运行。
    registry
        .register(
            "n",
            ShortcutOptions::new().with_repeat(true),
            push("n-repeat"),
        )
        .expect("n");
    assert!(
        registry
            .dispatch(
                &ShortcutInput::new(Key::Character('n'), plain()).with_repeat(true),
                &stack
            )
            .is_some()
    );

    // IME 组合态与已消费事件不触发任何快捷键。
    assert!(
        registry
            .dispatch(&r_once.with_composing(true), &stack)
            .is_none()
    );
    assert!(
        registry
            .dispatch(&r_once.with_default_prevented(true), &stack)
            .is_none()
    );

    // 命名 scope 门控。
    registry
        .register(
            "e",
            ShortcutOptions::new().with_scope("editor"),
            push("editor-e"),
        )
        .expect("editor-e");
    let press_e = ShortcutInput::new(Key::Character('e'), plain());
    assert!(!registry.is_scope_active("editor"));
    assert!(registry.dispatch(&press_e, &stack).is_none());
    registry.set_scope("editor", true);
    assert!(registry.is_scope_active("editor"));
    assert!(registry.dispatch(&press_e, &stack).is_some());
    registry.set_scope("editor", false);
    assert!(registry.dispatch(&press_e, &stack).is_none());

    // Escape 让位给更高打开层。
    registry
        .register("escape", ShortcutOptions::new(), push("page-esc"))
        .expect("page-esc");
    let tip = register(&mut stack, panel("tooltip"));
    request_open(&mut stack, tip);
    let esc = ShortcutInput::new(Key::Escape, plain());
    assert!(
        registry.dispatch(&esc, &stack).is_none(),
        "Escape must yield to the open layer above the page"
    );
    // 弹层收到 Escape 关闭后，页面 Escape 恢复生效。
    stack.apply(PopupEvent::Escape);
    assert!(registry.dispatch(&esc, &stack).is_some());

    assert_eq!(
        *log.borrow(),
        vec![
            "mod-k-default",
            "f1-always",
            "r-once",
            "n-repeat",
            "editor-e",
            "page-esc",
        ]
    );
}

//! 分层快捷键测试：键与修饰键解析、命名 scope、层序与 LIFO、阻塞暂停、
//! 输入焦点门、重复按键门、物理键回落、动态声明与 Escape 让位。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_behavior::popup::PopupEvent;
use zenui_behavior::shortcuts::{
    AllowInInput, ShortcutInput, ShortcutLayer, ShortcutOptions, ShortcutPlatform,
    ShortcutRegistry, ShortcutSpec,
};
use zenui_view::{Code, Key, Modifiers};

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
    assert!(ShortcutSpec::parse("+k").is_err());
    assert!(ShortcutSpec::parse("++").is_err());
    assert!(ShortcutSpec::parse("ctrl+ctrl+k").is_err());
    assert!(ShortcutSpec::parse("hyper+k").is_err());
    assert!(ShortcutSpec::parse("mod+unknownkey").is_err());
    assert!(ShortcutSpec::parse("+").is_ok());
    assert!(ShortcutSpec::parse("mod++").is_ok());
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

#[test]
fn physical_code_fallback_symbol_shift_ctrl_escape_reentrant_when_platform_dup_and_dynamic_keys() {
    let mut stack = stack();

    // 1. Apple Option+N（`Key::Character('˜')` + `Code::Key('n')`）通过物理键匹配 `alt+n`；
    //    而不同键盘布局的另一个拉丁字母（`Key::Character('b')` + `Code::Key('n')`）不误匹配。
    let alt_n = ShortcutSpec::parse("alt+n").expect("alt+n");
    assert!(
        alt_n
            .matched_with_code(
                Key::Character('˜'),
                Some(Code::Key('n')),
                mods(false, false, true, false),
                ShortcutPlatform::Apple,
            )
            .is_some()
    );
    assert!(
        alt_n
            .matched_with_code(
                Key::Character('b'),
                Some(Code::Key('n')),
                mods(false, false, true, false),
                ShortcutPlatform::Apple,
            )
            .is_none()
    );

    // 2. 未显式声明 Shift 的符号快捷键（如 `?`）允许布局输入该符号附带的 Shift。
    let help = ShortcutSpec::parse("?").expect("?");
    assert!(
        help.matched_with_code(
            Key::Character('?'),
            None,
            mods(true, false, false, false),
            ShortcutPlatform::Standard,
        )
        .is_some()
    );
    assert!(
        help.matched_with_code(
            Key::Character('?'),
            None,
            mods(true, true, false, false),
            ShortcutPlatform::Standard,
        )
        .is_none()
    );

    // 3. `Ctrl+Escape` 不是裸 Escape，不被打开的弹层抢占。
    let reg = ShortcutRegistry::new();
    let hit_ctrl_esc = Rc::new(Cell::new(false));
    reg.register("ctrl+escape", ShortcutOptions::new(), {
        let hit = Rc::clone(&hit_ctrl_esc);
        move |_| hit.set(true)
    })
    .expect("ctrl+escape");
    let tip = register(&mut stack, panel("tip"));
    request_open(&mut stack, tip);
    assert!(
        reg.dispatch(
            &ShortcutInput::new(Key::Escape, mods(false, true, false, false)),
            &stack
        )
        .is_some()
    );
    assert!(hit_ctrl_esc.get());

    // 4. `when()` 守卫内部重入读取注册表不触发 RefCell borrow panic。
    let reg_for_when = reg.clone();
    let reentrant_hits = Rc::new(Cell::new(0usize));
    reg.register(
        "mod+j",
        ShortcutOptions::new().with_when(move || {
            let _ = reg_for_when.is_scope_active("any");
            true
        }),
        {
            let hits = Rc::clone(&reentrant_hits);
            move |_| hits.set(hits.get() + 1)
        },
    )
    .expect("reentrant");
    assert!(
        reg.dispatch(
            &ShortcutInput::new(Key::Character('j'), mods(false, true, false, false)),
            &stack
        )
        .is_some()
    );
    assert_eq!(reentrant_hits.get(), 1);

    // 5. Apple 平台上 `mod+k` 与 `meta+k` 冲突记录诊断，而 `mod+k` 与 `ctrl+k` 不冲突。
    let apple = ShortcutRegistry::for_platform(ShortcutPlatform::Apple);
    apple
        .register("mod+k", ShortcutOptions::new(), |_| {})
        .expect("mod+k");
    apple
        .register("ctrl+k", ShortcutOptions::new(), |_| {})
        .expect("ctrl+k");
    assert!(apple.take_diagnostics().is_empty());
    apple
        .register("meta+k", ShortcutOptions::new(), |_| {})
        .expect("meta+k");
    assert_eq!(apple.take_diagnostics().len(), 1);

    // 6. 动态按键声明（`register_dynamic`）在每次 `dispatch()` / `list()` 时动态求值。
    let active_key = Rc::new(RefCell::new(Some("mod+p".to_owned())));
    let dyn_hits = Rc::new(Cell::new(0usize));
    reg.register_dynamic(
        {
            let active_key = Rc::clone(&active_key);
            move || active_key.borrow().clone()
        },
        ShortcutOptions::new(),
        {
            let hits = Rc::clone(&dyn_hits);
            move |_| hits.set(hits.get() + 1)
        },
    );
    assert!(
        reg.dispatch(
            &ShortcutInput::new(Key::Character('p'), mods(false, true, false, false)),
            &stack
        )
        .is_some()
    );
    *active_key.borrow_mut() = Some("mod+o".to_owned());
    assert!(
        reg.dispatch(
            &ShortcutInput::new(Key::Character('p'), mods(false, true, false, false)),
            &stack
        )
        .is_none()
    );
    assert!(
        reg.dispatch(
            &ShortcutInput::new(Key::Character('o'), mods(false, true, false, false)),
            &stack
        )
        .is_some()
    );
    assert_eq!(dyn_hits.get(), 2);
}

#[test]
fn shortcut_unregister_and_clear_drop_handlers_outside_borrow() {
    struct DropUnregister {
        registry: ShortcutRegistry,
        other_id: Rc<Cell<Option<zenui_behavior::shortcuts::ShortcutId>>>,
        dropped: Rc<Cell<usize>>,
    }
    impl Drop for DropUnregister {
        fn drop(&mut self) {
            let _ = self.registry.is_scope_active("any");
            if let Some(id) = self.other_id.take() {
                let _ = self.registry.unregister(id);
            }
            self.dropped.set(self.dropped.get() + 1);
        }
    }

    let registry = ShortcutRegistry::new();
    let other_id = Rc::new(Cell::new(None));
    let dropped = Rc::new(Cell::new(0usize));
    let guard = DropUnregister {
        registry: registry.clone(),
        other_id: Rc::clone(&other_id),
        dropped: Rc::clone(&dropped),
    };
    let id_a = registry
        .register("mod+1", ShortcutOptions::new(), move |_| {
            let _keep = &guard;
        })
        .expect("register a");
    let id_b = registry
        .register("mod+2", ShortcutOptions::new(), |_| {})
        .expect("register b");
    other_id.set(Some(id_b));

    assert!(registry.unregister(id_a));
    assert_eq!(dropped.get(), 1);
    // B 已在 A 的 Drop 内注销，再次注销返回 false。
    assert!(!registry.unregister(id_b));

    // `clear()` 同样在释放借用后析构闭包。
    let clear_guard = DropUnregister {
        registry: registry.clone(),
        other_id: Rc::new(Cell::new(None)),
        dropped: Rc::clone(&dropped),
    };
    registry
        .register("mod+3", ShortcutOptions::new(), move |_| {
            let _keep = &clear_guard;
        })
        .expect("register c");
    registry.clear();
    assert_eq!(dropped.get(), 2);

    // 非 ASCII Unicode 字母大小写不敏感匹配（`É` <-> `'é'`）。
    let unicode = ShortcutSpec::parse("mod+É").expect("parse mod+É");
    assert!(
        unicode
            .matched_with_code(
                Key::Character('é'),
                None,
                mods(false, true, false, false),
                ShortcutPlatform::Standard,
            )
            .is_some()
    );
    assert!(
        unicode
            .matched_with_code(
                Key::Character('É'),
                None,
                mods(false, true, false, false),
                ShortcutPlatform::Standard,
            )
            .is_some()
    );
}

#[test]
fn shortcut_when_guard_unregistering_another_entry_prevents_unregistered_winner() {
    let stack = stack();
    let input = ShortcutInput::new(Key::Character('k'), mods(false, true, false, false));

    // 1. 先注册 A 再注册更高优先级 B：A 的 `when` 守卫注销 B 并返回 true，最终执行 A 且绝不执行已注销的 B。
    let reg = ShortcutRegistry::new();
    let id_b_slot: Rc<Cell<Option<zenui_behavior::shortcuts::ShortcutId>>> =
        Rc::new(Cell::new(None));
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let id_a = reg
        .register(
            "mod+k",
            ShortcutOptions::new().with_when({
                let reg = reg.clone();
                let id_b_slot = Rc::clone(&id_b_slot);
                move || {
                    if let Some(id_b) = id_b_slot.take() {
                        reg.unregister(id_b);
                    }
                    true
                }
            }),
            {
                let log = Rc::clone(&log);
                move |_| log.borrow_mut().push("A")
            },
        )
        .expect("register A");
    let id_b = reg
        .register("mod+k", ShortcutOptions::new(), {
            let log = Rc::clone(&log);
            move |_| log.borrow_mut().push("B")
        })
        .expect("register B");
    id_b_slot.set(Some(id_b));

    let fired = reg.dispatch(&input, &stack);
    assert_eq!(fired, Some(id_a));
    assert_eq!(*log.borrow(), vec!["A"]);

    // 2. 反序场景：先注册高优先级（Persistent 层）B，再注册低优先级（Page 层）A；
    //    B 先被选为临时胜出者，随后 A 的 `when` 注销 B 并返回 true -> 重试后改由存活的 A 胜出。
    let reg2 = ShortcutRegistry::new();
    let id_b2_slot: Rc<Cell<Option<zenui_behavior::shortcuts::ShortcutId>>> =
        Rc::new(Cell::new(None));
    let log2: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let id_b2 = reg2
        .register(
            "mod+k",
            ShortcutOptions::new().with_layer(ShortcutLayer::Persistent),
            {
                let log = Rc::clone(&log2);
                move |_| log.borrow_mut().push("B2")
            },
        )
        .expect("register B2");
    let id_a2 = reg2
        .register(
            "mod+k",
            ShortcutOptions::new().with_when({
                let reg = reg2.clone();
                let id_b2_slot = Rc::clone(&id_b2_slot);
                move || {
                    if let Some(id) = id_b2_slot.take() {
                        reg.unregister(id);
                    }
                    true
                }
            }),
            {
                let log = Rc::clone(&log2);
                move |_| log.borrow_mut().push("A2")
            },
        )
        .expect("register A2");
    id_b2_slot.set(Some(id_b2));

    let fired2 = reg2.dispatch(&input, &stack);
    assert_eq!(fired2, Some(id_a2));
    assert_eq!(*log2.borrow(), vec!["A2"]);
}

#[test]
fn shortcut_resolution_revalidates_scopes_dynamic_keys_and_guards_after_side_effects() {
    let stack = stack();
    let input = ShortcutInput::new(Key::Character('k'), mods(false, true, false, false));

    // 1. A 在 Persistent 层且属于 `"editor"` scope；后注册的 Page 层 B 在 `when` 中停用 `"editor"` 并返回 false。
    //    不得执行已失效的 A。
    let reg1 = ShortcutRegistry::new();
    reg1.set_scope("editor", true);
    let log1: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    reg1.register(
        "mod+k",
        ShortcutOptions::new()
            .with_layer(ShortcutLayer::Persistent)
            .with_scope("editor"),
        {
            let log = Rc::clone(&log1);
            move |_| log.borrow_mut().push("A")
        },
    )
    .expect("register A");
    reg1.register(
        "mod+k",
        ShortcutOptions::new().with_when({
            let reg = reg1.clone();
            move || {
                reg.set_scope("editor", false);
                false
            }
        }),
        {
            let log = Rc::clone(&log1);
            move |_| log.borrow_mut().push("B")
        },
    )
    .expect("register B");
    assert_eq!(reg1.dispatch(&input, &stack), None);
    assert!(log1.borrow().is_empty());

    // 2. 动态键提供器停用 A 的 scope：不得执行 A。
    let reg2 = ShortcutRegistry::new();
    reg2.set_scope("editor", true);
    let log2: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    reg2.register(
        "mod+k",
        ShortcutOptions::new()
            .with_layer(ShortcutLayer::Persistent)
            .with_scope("editor"),
        {
            let log = Rc::clone(&log2);
            move |_| log.borrow_mut().push("A")
        },
    )
    .expect("register A2");
    reg2.register_dynamic(
        {
            let reg = reg2.clone();
            move || {
                reg.set_scope("editor", false);
                None
            }
        },
        ShortcutOptions::new(),
        {
            let log = Rc::clone(&log2);
            move |_| log.borrow_mut().push("B")
        },
    );
    assert_eq!(reg2.dispatch(&input, &stack), None);
    assert!(log2.borrow().is_empty());

    // 3. 条目自身的 `when` 停用自己的 scope 后返回 true：不得执行自身。
    let reg3 = ShortcutRegistry::new();
    reg3.set_scope("self_scope", true);
    let log3: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    reg3.register(
        "mod+k",
        ShortcutOptions::new().with_scope("self_scope").with_when({
            let reg = reg3.clone();
            move || {
                reg.set_scope("self_scope", false);
                true
            }
        }),
        {
            let log = Rc::clone(&log3);
            move |_| log.borrow_mut().push("Self")
        },
    )
    .expect("register Self");
    assert_eq!(reg3.dispatch(&input, &stack), None);
    assert!(log3.borrow().is_empty());

    // 4. 外部共享状态变更：高优先级 A 依赖 `flag`，后扫描的 B 在 `when` 中把 `flag` 置 false；
    //    派发前必须复验胜出者 A 的 `when` 与动态键，不得执行已失效的 A。
    let reg4 = ShortcutRegistry::new();
    let flag = Rc::new(Cell::new(true));
    let log4: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    reg4.register(
        "mod+k",
        ShortcutOptions::new()
            .with_layer(ShortcutLayer::Persistent)
            .with_when({
                let flag = Rc::clone(&flag);
                move || flag.get()
            }),
        {
            let log = Rc::clone(&log4);
            move |_| log.borrow_mut().push("A")
        },
    )
    .expect("register A4");
    reg4.register(
        "mod+k",
        ShortcutOptions::new().with_when({
            let flag = Rc::clone(&flag);
            move || {
                flag.set(false);
                false
            }
        }),
        {
            let log = Rc::clone(&log4);
            move |_| log.borrow_mut().push("B")
        },
    )
    .expect("register B4");
    assert_eq!(reg4.dispatch(&input, &stack), None);
    assert!(log4.borrow().is_empty());

    // 5. `list()` 期间动态键回调注销或停用其他条目的 scope 时，返回快照不得包含已失效条目。
    let reg5 = ShortcutRegistry::new();
    reg5.set_scope("scoped", true);
    let id_unreg = reg5
        .register("mod+a", ShortcutOptions::new(), |_| {})
        .expect("register unreg target");
    let id_scoped = reg5
        .register("mod+b", ShortcutOptions::new().with_scope("scoped"), |_| {})
        .expect("register scoped target");
    let id_mutator = reg5.register_dynamic(
        {
            let reg = reg5.clone();
            move || {
                reg.unregister(id_unreg);
                reg.set_scope("scoped", false);
                Some("mod+c".to_owned())
            }
        },
        ShortcutOptions::new(),
        |_| {},
    );
    let listed: Vec<_> = reg5.list(&stack).into_iter().map(|info| info.id).collect();
    assert_eq!(listed, vec![id_mutator]);
    assert!(!listed.contains(&id_unreg));
    assert!(!listed.contains(&id_scoped));
}

#[test]
fn shortcut_resolution_and_list_reconsider_external_state_enables_and_disables() {
    let stack = stack();
    let input = ShortcutInput::new(Key::Character('k'), mods(false, true, false, false));

    // 1. 后扫描的 Page 条目把共享 flag 置为 true 且自身返回 false：
    //    必须重新考虑先前跳过的更高层 Persistent 条目 A，不能返回 None。
    let reg1 = ShortcutRegistry::new();
    let flag1 = Rc::new(Cell::new(false));
    let log1: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let id_a1 = reg1
        .register(
            "mod+k",
            ShortcutOptions::new()
                .with_layer(ShortcutLayer::Persistent)
                .with_when({
                    let flag = Rc::clone(&flag1);
                    move || flag.get()
                }),
            {
                let log = Rc::clone(&log1);
                move |_| log.borrow_mut().push("A")
            },
        )
        .expect("register A1");
    reg1.register(
        "mod+k",
        ShortcutOptions::new().with_when({
            let flag = Rc::clone(&flag1);
            move || {
                flag.set(true);
                false
            }
        }),
        {
            let log = Rc::clone(&log1);
            move |_| log.borrow_mut().push("B")
        },
    )
    .expect("register B1");
    assert_eq!(reg1.dispatch(&input, &stack), Some(id_a1));
    assert_eq!(*log1.borrow(), vec!["A"]);

    // 2. 后扫描的 Page 条目把共享 flag 置为 true 且自身返回 true：
    //    更高层的 Persistent 条目 A 现已可运行，必须由 A 胜出而非 B。
    let reg2 = ShortcutRegistry::new();
    let flag2 = Rc::new(Cell::new(false));
    let log2: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let id_a2 = reg2
        .register(
            "mod+k",
            ShortcutOptions::new()
                .with_layer(ShortcutLayer::Persistent)
                .with_when({
                    let flag = Rc::clone(&flag2);
                    move || flag.get()
                }),
            {
                let log = Rc::clone(&log2);
                move |_| log.borrow_mut().push("A")
            },
        )
        .expect("register A2");
    reg2.register(
        "mod+k",
        ShortcutOptions::new().with_when({
            let flag = Rc::clone(&flag2);
            move || {
                flag.set(true);
                true
            }
        }),
        {
            let log = Rc::clone(&log2);
            move |_| log.borrow_mut().push("B")
        },
    )
    .expect("register B2");
    assert_eq!(reg2.resolve(&input, &stack), Some(id_a2));
    flag2.set(false);
    assert_eq!(reg2.dispatch(&input, &stack), Some(id_a2));
    assert_eq!(*log2.borrow(), vec!["A"]);

    // 3. `list()` 中条目自身的动态键回调把自己的 `when` 守卫置为 false：
    //    `list()` 先求值动态键再求值 `when`（与 `dispatch()` 一致），不得返回已不可运行的条目。
    let reg3 = ShortcutRegistry::new();
    let flag3 = Rc::new(Cell::new(true));
    reg3.register_dynamic(
        {
            let flag = Rc::clone(&flag3);
            move || {
                flag.set(false);
                Some("mod+k".to_owned())
            }
        },
        ShortcutOptions::new().with_when({
            let flag = Rc::clone(&flag3);
            move || flag.get()
        }),
        |_| {},
    );
    assert!(reg3.list(&stack).is_empty());
    flag3.set(true);
    assert_eq!(reg3.resolve(&input, &stack), None);

    // 4. `list()` 中后扫描条目 B 的 `when` 停用先收录条目 A 的外部 `when` 守卫：
    //    `list()` 稳定重跑后不得返回已失效的 A。
    let reg4 = ShortcutRegistry::new();
    let flag4 = Rc::new(Cell::new(true));
    let id_a4 = reg4
        .register(
            "mod+a",
            ShortcutOptions::new().with_when({
                let flag = Rc::clone(&flag4);
                move || flag.get()
            }),
            |_| {},
        )
        .expect("register A4");
    let id_b4 = reg4
        .register(
            "mod+b",
            ShortcutOptions::new().with_when({
                let flag = Rc::clone(&flag4);
                move || {
                    flag.set(false);
                    true
                }
            }),
            |_| {},
        )
        .expect("register B4");
    let listed4: Vec<_> = reg4.list(&stack).into_iter().map(|info| info.id).collect();
    assert_eq!(listed4, vec![id_b4]);
    assert!(!listed4.contains(&id_a4));

    // 5. 单条静态快捷键自身的 `when` 守卫在返回 `true` 的同时把外部条件置为 `false`：
    //    `resolve()`、`dispatch()` 与 `list()` 都必须经稳定校验识别其已失效，不执行也不列出。
    let reg5 = ShortcutRegistry::new();
    let enabled5 = Rc::new(Cell::new(true));
    let log5: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    reg5.register(
        "mod+k",
        ShortcutOptions::new().with_when({
            let enabled = Rc::clone(&enabled5);
            move || enabled.replace(false)
        }),
        {
            let log = Rc::clone(&log5);
            move |_| log.borrow_mut().push("Lone")
        },
    )
    .expect("register lone");
    assert_eq!(reg5.resolve(&input, &stack), None);
    enabled5.set(true);
    assert_eq!(reg5.dispatch(&input, &stack), None);
    assert!(log5.borrow().is_empty());
    enabled5.set(true);
    assert!(reg5.list(&stack).is_empty());
}

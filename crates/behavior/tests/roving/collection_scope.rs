//! roving `collection` 纯函数与跨原语 `RovingScope` 测试。

use std::cell::Cell;
use std::rc::Rc;

use zenui_behavior::roving::{
    CollectionStep, FieldCaret, RovingAxis, RovingCandidate, RovingDirection, RovingMember,
    RovingScope, field_keeps_key, in_order, move_grid, move_index, radio_step, roving_stop,
    scroll_to_show, step_for,
};
use zenui_view::Key;

#[test]
fn collection_step_for_radio_step_and_move_index_respect_axis_rtl_and_loop() {
    assert_eq!(
        step_for(Key::ArrowRight, RovingAxis::Horizontal, false),
        Some(CollectionStep::Delta(1))
    );
    assert_eq!(
        step_for(Key::ArrowRight, RovingAxis::Horizontal, true),
        Some(CollectionStep::Delta(-1))
    );
    assert_eq!(
        step_for(Key::ArrowDown, RovingAxis::Horizontal, false),
        None
    );
    assert_eq!(
        step_for(Key::ArrowDown, RovingAxis::Vertical, false),
        Some(CollectionStep::Delta(1))
    );
    assert_eq!(step_for(Key::ArrowLeft, RovingAxis::Vertical, false), None);
    assert_eq!(
        step_for(Key::Home, RovingAxis::Both, true),
        Some(CollectionStep::First)
    );
    assert_eq!(
        step_for(Key::End, RovingAxis::Both, true),
        Some(CollectionStep::Last)
    );
    assert_eq!(radio_step(Key::ArrowDown, false), Some(1));
    assert_eq!(radio_step(Key::ArrowLeft, true), Some(1));
    assert_eq!(radio_step(Key::ArrowRight, true), Some(-1));

    // move_index：循环与截断语义。
    assert_eq!(move_index(0, CollectionStep::Delta(-1), 4, true), Some(3));
    assert_eq!(move_index(3, CollectionStep::Delta(1), 4, true), Some(0));
    assert_eq!(move_index(0, CollectionStep::Delta(-1), 4, false), Some(0));
    assert_eq!(move_index(3, CollectionStep::Delta(1), 4, false), Some(3));
    assert_eq!(move_index(2, CollectionStep::First, 4, false), Some(0));
    assert_eq!(move_index(2, CollectionStep::Last, 4, false), Some(3));
    assert_eq!(move_index(0, CollectionStep::Delta(1), 0, true), None);

    // 2D 网格移动（3 列 7 项）。
    assert_eq!(move_grid(1, Key::ArrowDown, 3, 7, false, false), Some(4));
    // 第 2 行第 2 列（下标 5）向下越界（5+3=8>=7）：不循环时停在原位。
    assert_eq!(move_grid(5, Key::ArrowDown, 3, 7, false, false), Some(5));
    assert_eq!(move_grid(4, Key::ArrowUp, 3, 7, false, false), Some(1));
    assert_eq!(move_grid(2, Key::ArrowLeft, 3, 7, true, false), Some(3));
}

#[test]
fn collection_roving_stop_field_keeps_key_in_order_and_scroll_to_show() {
    let candidates = vec![
        RovingCandidate::new("a").disabled(true),
        RovingCandidate::new("b"),
        RovingCandidate::new("c").preferred(true),
        RovingCandidate::new("d").focusable(false).preferred(true),
    ];
    // 无记忆时选首个启用首选项 c；记忆项可聚焦时优先返回记忆项。
    assert_eq!(roving_stop(&candidates, None), Some("c"));
    assert_eq!(roving_stop(&candidates, Some("b")), Some("b"));
    assert_eq!(roving_stop(&candidates, Some("d")), Some("c"));
    // 全部禁用但仍可聚焦时回退到首个可聚焦项。
    let all_disabled = vec![
        RovingCandidate::new("x").disabled(true).focusable(false),
        RovingCandidate::new("y").disabled(true).focusable(true),
    ];
    assert_eq!(roving_stop(&all_disabled, None), Some("y"));

    // field_keeps_key：Home/End 保留；左右在边界释放给外层 roving；有选区时保留。
    let mid = FieldCaret {
        start: Some(2),
        end: Some(2),
        len: 5,
        rtl: false,
        uses_up_down: false,
    };
    assert!(field_keeps_key(Key::Home, mid));
    assert!(field_keeps_key(Key::ArrowLeft, mid));
    assert!(field_keeps_key(Key::ArrowRight, mid));
    assert!(!field_keeps_key(Key::ArrowDown, mid));
    let at_end = FieldCaret {
        start: Some(5),
        end: Some(5),
        ..mid
    };
    assert!(!field_keeps_key(Key::ArrowRight, at_end));
    assert!(field_keeps_key(Key::ArrowLeft, at_end));
    let selected = FieldCaret {
        start: Some(0),
        end: Some(5),
        ..mid
    };
    assert!(field_keeps_key(Key::ArrowRight, selected));
    let checkbox = FieldCaret {
        start: None,
        end: None,
        len: 0,
        rtl: false,
        uses_up_down: false,
    };
    assert!(!field_keeps_key(Key::ArrowRight, checkbox));

    // in_order 与 scroll_to_show。
    assert_eq!(
        in_order(&["c", "z", "a", "x"], &["a", "b", "c"]),
        vec!["a", "c", "z", "x"]
    );
    assert_eq!(scroll_to_show(100.0, 200.0, 150.0, 40.0, 8.0, 8.0), 100.0);
    assert_eq!(scroll_to_show(100.0, 200.0, 80.0, 40.0, 8.0, 8.0), 72.0);
    assert_eq!(scroll_to_show(100.0, 200.0, 280.0, 40.0, 8.0, 8.0), 128.0);
}

#[test]
fn roving_scope_coordinates_cross_primitive_members_and_notifies_selectively() {
    let scope = RovingScope::new(RovingAxis::Horizontal, RovingDirection::Ltr, true);
    assert_eq!(scope.stop(), None);

    // 注册前 claim 判断资格。
    let bold = RovingMember::new("bold");
    let italic = RovingMember::new("italic").disabled(true);
    let underline = RovingMember::new("underline").preferred(true);
    assert!(scope.claim(&bold));
    assert!(!scope.claim(&italic));

    let g_bold = scope.register(bold);
    let _g_italic = scope.register(italic);
    let _g_underline = scope.register(underline);
    assert_eq!(scope.stop().as_deref(), Some("underline"));

    // 为三个成员分别安装 selective follower（对应 UI SDK followStop）。
    let bold_hits = Rc::new(Cell::new(0usize));
    let italic_hits = Rc::new(Cell::new(0usize));
    let underline_hits = Rc::new(Cell::new(0usize));
    let _s1 = scope.follow("bold", {
        let hits = Rc::clone(&bold_hits);
        move || hits.set(hits.get() + 1)
    });
    let _s2 = scope.follow("italic", {
        let hits = Rc::clone(&italic_hits);
        move || hits.set(hits.get() + 1)
    });
    let _s3 = scope.follow("underline", {
        let hits = Rc::clone(&underline_hits);
        move || hits.set(hits.get() + 1)
    });

    // 从 underline 按 ArrowRight：循环跳过禁用的 italic，落到 bold；
    // 只通知 underline（失去 stop）与 bold（获得 stop），italic 不被唤醒！
    assert_eq!(
        scope.handle_key(Key::ArrowRight, "underline").as_deref(),
        Some("bold")
    );
    assert_eq!(scope.stop().as_deref(), Some("bold"));
    assert_eq!(bold_hits.get(), 1);
    assert_eq!(underline_hits.get(), 1);
    assert_eq!(italic_hits.get(), 0);

    // 整组禁用变化通知全部关注者，并阻止按键移动。
    scope.set_disabled(true);
    assert_eq!(bold_hits.get(), 2);
    assert_eq!(underline_hits.get(), 2);
    assert_eq!(italic_hits.get(), 1);
    assert_eq!(scope.handle_key(Key::ArrowRight, "bold"), None);

    // 释放 bold 守卫后成员自动退出，stop 回落到 underline。
    scope.set_disabled(false);
    g_bold.unregister();
    assert_eq!(scope.member_count(), 2);
    assert_eq!(scope.stop().as_deref(), Some("underline"));
}

#[test]
fn roving_scope_and_collection_edge_cases_cover_grid_wrap_in_order_claim_and_stale_guard() {
    // 1. 不齐尾行 2D 网格（3 列 5 项）：第 3 列仅下标 2，按 ArrowDown / ArrowUp 在同列回环到 2，
    //    第 1 列（0, 3）按 ArrowUp 从 0 回环到 3、按 ArrowDown 从 3 回环到 0。
    assert_eq!(move_grid(2, Key::ArrowDown, 3, 5, false, true), Some(2));
    assert_eq!(move_grid(2, Key::ArrowUp, 3, 5, false, true), Some(2));
    assert_eq!(move_grid(0, Key::ArrowUp, 3, 5, false, true), Some(3));
    assert_eq!(move_grid(3, Key::ArrowDown, 3, 5, false, true), Some(0));

    // 2. `in_order` 遇到重复参考键时保留首次出现的位次。
    assert_eq!(in_order(&["b", "a"], &["a", "b", "a"]), vec!["a", "b"]);

    // 3. `claim` 对首个合格未注册成员锁存互斥资格，后续竞争者返回 false。
    let scope = RovingScope::new(RovingAxis::Horizontal, RovingDirection::Ltr, true);
    let a = RovingMember::new("a");
    let b = RovingMember::new("b");
    assert!(scope.claim(&a));
    assert!(scope.claim(&a));
    assert!(!scope.claim(&b));

    // 4. 同键重新注册后，旧守卫释放不会误删新注册的成员。
    let g_a_old = scope.register(a.clone());
    let _g_a_new = scope.register(a);
    g_a_old.unregister();
    assert_eq!(scope.member_count(), 1);
    assert_eq!(scope.stop().as_deref(), Some("a"));

    // 5. `update_member` 修改成员元数据（即使 tab stop 键未变）也会通知关注者。
    let _g_b = scope.register(b);
    let b_hits = Rc::new(Cell::new(0usize));
    let _sub_b = scope.follow("b", {
        let hits = Rc::clone(&b_hits);
        move || hits.set(hits.get() + 1)
    });
    scope.update_member(RovingMember::new("b").disabled(true));
    assert_eq!(b_hits.get(), 1);

    // 6. 关注者在注册通知期间 panic 时，成员守卫不会泄露（已创建后才通知）。
    let panic_scope = RovingScope::new(RovingAxis::Horizontal, RovingDirection::Ltr, true);
    let _sub_panic = panic_scope.follow("x", || panic!("follower boom"));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = panic_scope.register(RovingMember::new("x"));
    }));
    assert!(caught.is_err());
    assert_eq!(panic_scope.member_count(), 0);

    // 7. 禁用但标记 preferred 的成员在注册前不得通过 `claim` 抢占首个启用成员的暂领资格。
    let claim_scope = RovingScope::new(RovingAxis::Horizontal, RovingDirection::Ltr, true);
    let disabled_pref = RovingMember::new("disabled-pref")
        .disabled(true)
        .preferred(true);
    let enabled = RovingMember::new("enabled");
    assert!(!claim_scope.claim(&disabled_pref));
    assert!(claim_scope.claim(&enabled));

    // 8. 关注者退订时在借用之外析构闭包，捕获值的 Drop 可安全重入退订其他关注者。
    struct DropFollower {
        scope: RovingScope,
        other: Rc<std::cell::RefCell<Option<zenui_behavior::roving::RovingScopeSubscription>>>,
        dropped: Rc<Cell<bool>>,
    }
    impl Drop for DropFollower {
        fn drop(&mut self) {
            let _ = self.scope.is_disabled();
            if let Some(sub) = self.other.borrow_mut().take() {
                sub.unsubscribe();
            }
            self.dropped.set(true);
        }
    }
    let other_sub: Rc<std::cell::RefCell<Option<zenui_behavior::roving::RovingScopeSubscription>>> =
        Rc::new(std::cell::RefCell::new(None));
    let other_hits = Rc::new(Cell::new(0usize));
    let dropped = Rc::new(Cell::new(false));
    *other_sub.borrow_mut() = Some(claim_scope.follow("enabled", {
        let hits = Rc::clone(&other_hits);
        move || hits.set(hits.get() + 1)
    }));
    let drop_guard = DropFollower {
        scope: claim_scope.clone(),
        other: Rc::clone(&other_sub),
        dropped: Rc::clone(&dropped),
    };
    let sub_a = claim_scope.follow("enabled", move || {
        let _keep = &drop_guard;
    });
    sub_a.unsubscribe();
    assert!(dropped.get());
    claim_scope.set_disabled(true);
    assert_eq!(other_hits.get(), 0);

    // 9. `RovingScope::handle_key` 从“禁用但仍可聚焦”的成员 B 出发：按原始顺序向左右导航到 C / A。
    let disabled_focus_scope =
        RovingScope::new(RovingAxis::Horizontal, RovingDirection::Ltr, false);
    let _ga = disabled_focus_scope.register(RovingMember::new("a"));
    let _gb = disabled_focus_scope.register(RovingMember::new("b").disabled(true).focusable(true));
    let _gc = disabled_focus_scope.register(RovingMember::new("c"));
    assert!(disabled_focus_scope.focus("b"));
    assert_eq!(
        disabled_focus_scope
            .handle_key(Key::ArrowRight, "b")
            .as_deref(),
        Some("c")
    );
    assert!(disabled_focus_scope.focus("b"));
    assert_eq!(
        disabled_focus_scope
            .handle_key(Key::ArrowLeft, "b")
            .as_deref(),
        Some("a")
    );

    // 10. `move_index` 遇到极端 `isize::MAX` / `isize::MIN` 步进不溢出不 panic。
    assert!(move_index(1, CollectionStep::Delta(isize::MAX), 4, true).is_some());
    assert_eq!(
        move_index(1, CollectionStep::Delta(isize::MAX), 4, false),
        Some(3)
    );
    assert_eq!(
        move_index(1, CollectionStep::Delta(isize::MIN), 4, false),
        Some(0)
    );
}

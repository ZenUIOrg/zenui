//! live props（不推进快照 revision 的写入通道）测试。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use zenui_behavior::kernel::{LiveAttrMap, LiveProp, LiveTarget};
use zenui_macro::view;
use zenui_runtime::{Runtime, mount_cx};

#[test]
fn writing_live_prop_never_advances_presentation_snapshot_revision() {
    let highlighted: Rc<RefCell<Option<LiveProp<Option<String>>>>> = Rc::new(RefCell::new(None));
    let observed = Rc::new(RefCell::new(Vec::<Option<String>>::new()));
    let mut runtime = Runtime::new();
    runtime
        .mount({
            let highlighted = Rc::clone(&highlighted);
            let observed = Rc::clone(&observed);
            move || {
                let mut cx = mount_cx()?;
                let live = LiveProp::mount(&mut cx, None::<String>)?;
                let binding = live.bind({
                    let observed = Rc::clone(&observed);
                    move |val| observed.borrow_mut().push(val.clone())
                });
                // 保持绑定在组件挂载期间存活，卸载时自动解绑。
                cx.on_cleanup(move || drop(binding))?;
                *highlighted.borrow_mut() = Some(live.clone());
                let click_live = live.clone();
                view! {
                    root = ::zenui_runtime;
                    <view>
                        <button
                            aria:label="Hover Item"
                            on:click={move || {
                                click_live.set(Some("item-1".to_owned()));
                            }}
                        >"Hover Item"</button>
                    </view>
                }
            }
        })
        .expect("mount");

    let rev_before = runtime.presentation().expect("snapshot").revision();
    let live = highlighted.borrow().clone().expect("live mounted");
    assert_eq!(live.get(), None);
    assert_eq!(*observed.borrow(), vec![None]);

    // 连续高频写入 100 次：本地版本推进、按需读取最新值，但呈现快照 revision 纹丝不动。
    for idx in 0..100 {
        assert!(live.set(Some(format!("row-{idx}"))));
    }
    assert_eq!(live.version(), 100);
    assert_eq!(live.get(), Some("row-99".to_owned()));
    assert_eq!(
        runtime.presentation().expect("snapshot").revision(),
        rev_before,
        "LiveProp writes must never advance PresentationSnapshot::revision()"
    );

    // 即使在事件处理器内写入 LiveProp，只要没有改动 Signal，快照 revision 仍不推进。
    runtime.click_label("Hover Item").expect("click");
    assert_eq!(live.get(), Some("item-1".to_owned()));
    assert_eq!(
        runtime.presentation().expect("snapshot").revision(),
        rev_before
    );
    assert_eq!(
        observed.borrow().last().cloned(),
        Some(Some("item-1".to_owned()))
    );
}

#[test]
fn unbinding_and_owner_unmount_stop_further_writes_and_run_release() {
    let live_slot: Rc<RefCell<Option<LiveProp<i32>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::new();
    runtime
        .mount({
            let live_slot = Rc::clone(&live_slot);
            move || {
                let mut cx = mount_cx()?;
                let prop = LiveProp::mount(&mut cx, 10_i32)?;
                *live_slot.borrow_mut() = Some(prop);
                view! {
                    root = ::zenui_runtime;
                    <text>"live"</text>
                }
            }
        })
        .expect("mount");

    let prop = live_slot.borrow().clone().expect("mounted prop");
    let sink_a = Rc::new(RefCell::new(Vec::<i32>::new()));
    let released_a = Rc::new(Cell::new(0usize));
    let binding_a = prop.bind_with_release(
        {
            let sink_a = Rc::clone(&sink_a);
            move |v| sink_a.borrow_mut().push(*v)
        },
        {
            let released_a = Rc::clone(&released_a);
            move || released_a.set(released_a.get() + 1)
        },
    );
    let sink_b = Rc::new(RefCell::new(Vec::<i32>::new()));
    let released_b = Rc::new(Cell::new(0usize));
    let _binding_b = prop.bind_with_release(
        {
            let sink_b = Rc::clone(&sink_b);
            move |v| sink_b.borrow_mut().push(*v)
        },
        {
            let released_b = Rc::clone(&released_b);
            move || released_b.set(released_b.get() + 1)
        },
    );

    assert_eq!(*sink_a.borrow(), vec![10]);
    assert_eq!(*sink_b.borrow(), vec![10]);
    assert!(prop.set(20));
    // 相同值不重复投递。
    assert!(!prop.set(20));
    assert_eq!(*sink_a.borrow(), vec![10, 20]);
    assert_eq!(*sink_b.borrow(), vec![10, 20]);

    // 解除单个目标绑定后，该目标立即停止接收后续写入并运行一次释放钩子。
    binding_a.unbind();
    assert_eq!(released_a.get(), 1);
    assert!(prop.set(30));
    assert_eq!(*sink_a.borrow(), vec![10, 20]);
    assert_eq!(*sink_b.borrow(), vec![10, 20, 30]);

    // owner 卸载后：释放剩余活动绑定、通道标记为不存活、之后所有写入被忽略。
    runtime.quit().expect("quit");
    assert!(!prop.is_alive());
    assert_eq!(released_b.get(), 1);
    assert!(!prop.set(40));
    assert_eq!(prop.get(), 30);
    assert_eq!(*sink_b.borrow(), vec![10, 20, 30]);

    // 已释放通道上新建的绑定处于非活动状态，不会写入。
    let dead_sink = Rc::new(Cell::new(0usize));
    let dead_binding = prop.bind({
        let dead_sink = Rc::clone(&dead_sink);
        move |_| dead_sink.set(dead_sink.get() + 1)
    });
    assert!(!dead_binding.is_active());
    assert_eq!(dead_sink.get(), 0);
}

#[test]
fn live_target_isolates_channels_and_restores_base_attrs_on_release() {
    let target = LiveTarget::new();
    target.set_base_attr("data-state", Some("idle".to_owned()));
    assert_eq!(target.attr("data-state").as_deref(), Some("idle"));

    let mut ch1_init: LiveAttrMap = BTreeMap::new();
    ch1_init.insert("data-highlighted".to_owned(), Some(String::new()));
    ch1_init.insert("data-state".to_owned(), Some("hover".to_owned()));
    let ch1 = LiveProp::new(ch1_init);

    let mut ch2_init: LiveAttrMap = BTreeMap::new();
    ch2_init.insert("data-state".to_owned(), Some("pressed".to_owned()));
    let ch2 = LiveProp::new(ch2_init);

    let b1 = target.attach(&ch1);
    assert_eq!(target.attr("data-highlighted").as_deref(), Some(""));
    assert_eq!(target.attr("data-state").as_deref(), Some("hover"));

    // 第二个通道附着后只覆盖自己写入的键，不破坏第一个通道的其它键。
    let b2 = target.attach(&ch2);
    assert_eq!(target.attr("data-highlighted").as_deref(), Some(""));
    assert_eq!(target.attr("data-state").as_deref(), Some("pressed"));

    // 第二个通道解绑后自动退回到第一个通道的值，而不是丢失。
    b2.unbind();
    assert_eq!(target.attr("data-state").as_deref(), Some("hover"));

    // 第一个通道解绑后清除其写入并还原作者基准属性。
    b1.unbind();
    assert_eq!(target.attr("data-highlighted"), None);
    assert_eq!(target.attr("data-state").as_deref(), Some("idle"));
}

#[test]
fn unbinding_self_or_sibling_during_fanout_never_panics_and_skips_unbound_sibling() {
    let prop = LiveProp::new(0_i32);
    let self_binding: Rc<RefCell<Option<zenui_behavior::kernel::LiveBinding>>> =
        Rc::new(RefCell::new(None));
    let sibling_binding: Rc<RefCell<Option<zenui_behavior::kernel::LiveBinding>>> =
        Rc::new(RefCell::new(None));
    let sibling_seen = Rc::new(RefCell::new(Vec::<i32>::new()));

    // 绑定 A 在写入值 == 1 时同时解绑自身与兄弟绑定 B。
    let a = prop.bind({
        let self_binding = Rc::clone(&self_binding);
        let sibling_binding = Rc::clone(&sibling_binding);
        move |val| {
            if *val == 1 {
                if let Some(b) = sibling_binding.borrow_mut().take() {
                    b.unbind();
                }
                if let Some(a) = self_binding.borrow_mut().take() {
                    a.unbind();
                }
            }
        }
    });
    *self_binding.borrow_mut() = Some(a);

    let b = prop.bind({
        let sibling_seen = Rc::clone(&sibling_seen);
        move |val| sibling_seen.borrow_mut().push(*val)
    });
    *sibling_binding.borrow_mut() = Some(b);
    assert_eq!(*sibling_seen.borrow(), vec![0]);

    // 写入 1：A 回调内解绑 B 与自身不触发 RefCell 借用冲突，且 B 本轮不得再收到 1。
    assert!(prop.set(1));
    assert_eq!(*sibling_seen.borrow(), vec![0]);
    assert_eq!(prop.binding_count(), 0);

    // 已释放通道附着到 LiveTarget 返回非活动绑定且不覆写/泄漏目标属性。
    let dead = LiveProp::new(BTreeMap::from([(
        "data-x".to_owned(),
        Some("1".to_owned()),
    )]));
    dead.dispose();
    let target = LiveTarget::new();
    target.set_base_attr("data-x", Some("base".to_owned()));
    let binding = target.attach(&dead);
    assert!(!binding.is_active());
    assert_eq!(target.attr("data-x").as_deref(), Some("base"));
}

#[test]
fn live_prop_drops_bindings_outside_borrow_and_reflects_disposed_in_is_active() {
    struct DropReenter {
        prop: LiveProp<i32>,
        sibling: Rc<RefCell<Option<zenui_behavior::kernel::LiveBinding>>>,
        observed_alive: Rc<Cell<Option<bool>>>,
    }
    impl Drop for DropReenter {
        fn drop(&mut self) {
            // 在 `write` 闭包释放时重入查询 `prop.is_alive()` 并解绑兄弟绑定，不能触发 RefCell borrow panic。
            self.observed_alive.set(Some(self.prop.is_alive()));
            if let Some(sibling) = self.sibling.borrow_mut().take() {
                sibling.unbind();
            }
        }
    }

    let prop = LiveProp::new(1_i32);
    let sibling_slot: Rc<RefCell<Option<zenui_behavior::kernel::LiveBinding>>> =
        Rc::new(RefCell::new(None));
    let observed_alive = Rc::new(Cell::new(None));
    let guard = DropReenter {
        prop: prop.clone(),
        sibling: Rc::clone(&sibling_slot),
        observed_alive: Rc::clone(&observed_alive),
    };
    let binding_a = prop.bind(move |_v| {
        let _keep = &guard;
    });
    *sibling_slot.borrow_mut() = Some(prop.bind(|_| {}));
    assert_eq!(prop.binding_count(), 2);

    // 显式解绑 A 触发 A 的 `write` 捕获值析构，后者安全解绑兄弟绑定。
    binding_a.unbind();
    assert_eq!(observed_alive.get(), Some(true));
    assert_eq!(prop.binding_count(), 0);

    // `dispose()` 后原 `LiveBinding::is_active()` 立即反映为 `false`，且析构仍在借用之外运行。
    let dispose_observed = Rc::new(Cell::new(None));
    let dispose_guard = DropReenter {
        prop: prop.clone(),
        sibling: Rc::new(RefCell::new(None)),
        observed_alive: Rc::clone(&dispose_observed),
    };
    let surviving_handle = prop.bind(move |_| {
        let _keep = &dispose_guard;
    });
    assert!(surviving_handle.is_active());
    prop.dispose();
    assert!(!surviving_handle.is_active());
    assert_eq!(dispose_observed.get(), Some(false));

    // 若首次同步 `write` 回调内调用了 `dispose()`，返回的 `LiveBinding::is_active()` 立即为 `false`。
    let self_dispose_prop = LiveProp::new(42_i32);
    let b = self_dispose_prop.bind({
        let p = self_dispose_prop.clone();
        move |_| p.dispose()
    });
    assert!(!b.is_active());
}

#[test]
fn reentrant_set_stops_stale_outer_fanout_and_release_runs_even_if_dropped_while_borrowed() {
    // 1. 绑定 A 收到 `1` 时重入写入 `2`：内层扇出先向 B 交付 `2`，外层必须立即终止，
    //    绝不能再把过期的 `1` 回写给 B。
    let prop = LiveProp::new(0_i32);
    let b_seen = Rc::new(RefCell::new(Vec::<i32>::new()));
    let _a = prop.bind({
        let prop = prop.clone();
        move |v| {
            if *v == 1 {
                prop.set(2);
            }
        }
    });
    let _b = prop.bind({
        let seen = Rc::clone(&b_seen);
        move |v| seen.borrow_mut().push(*v)
    });
    assert_eq!(*b_seen.borrow(), vec![0]);
    assert!(prop.set(1));
    assert_eq!(prop.get(), 2);
    assert_eq!(
        *b_seen.borrow(),
        vec![0, 2],
        "outer fanout must not deliver stale value 1 after re-entrant set(2)"
    );

    // 2. 在 `prop.with(...)` 持借用期间释放 `LiveBinding`：
    //    `on_release` 仍恰好执行一次，且 `LiveTarget` 通道属性立即清理。
    let released = Rc::new(Cell::new(0usize));
    let binding = Some(prop.bind_with_release(|_| {}, {
        let released = Rc::clone(&released);
        move || released.set(released.get() + 1)
    }));
    prop.with(|_| {
        drop(binding);
    });
    assert_eq!(released.get(), 1);
    prop.dispose();
    assert_eq!(released.get(), 1, "on_release must run at most once");
}

#[test]
fn live_prop_on_release_dropping_binding_does_not_reenter_refcell() {
    let prop = LiveProp::new(10_i32);
    let binding_slot: Rc<RefCell<Option<zenui_behavior::kernel::LiveBinding>>> =
        Rc::new(RefCell::new(None));
    let releases = Rc::new(Cell::new(0usize));

    // `on_release` 回调内主动释放同一 `LiveBinding`：外层 `dispose()` 已释放 `RefMut`，
    // 不得触发同一释放槽的 `RefCell` 二次借用 panic，且回调恰好执行一次。
    let b = prop.bind_with_release(|_| {}, {
        let slot = Rc::clone(&binding_slot);
        let releases = Rc::clone(&releases);
        move || {
            releases.set(releases.get() + 1);
            drop(slot.borrow_mut().take());
        }
    });
    *binding_slot.borrow_mut() = Some(b);
    let second_releases = Rc::new(Cell::new(0usize));
    let _b2 = prop.bind_with_release(|_| {}, {
        let second_releases = Rc::clone(&second_releases);
        move || second_releases.set(second_releases.get() + 1)
    });

    prop.dispose();
    assert_eq!(releases.get(), 1);
    assert_eq!(second_releases.get(), 1);

    // 2. 第一条 `on_release` 发生 panic 时，剩余绑定的 `on_release` 仍须全部执行，再向上恢复 panic。
    let prop2 = LiveProp::new(1_i32);
    let second_hook_ran = Rc::new(Cell::new(false));
    let _p1 = prop2.bind_with_release(|_| {}, || panic!("first release hook panic"));
    let _p2 = prop2.bind_with_release(|_| {}, {
        let ran = Rc::clone(&second_hook_ran);
        move || ran.set(true)
    });
    let dispose_panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prop2.dispose();
    }));
    assert!(dispose_panic.is_err());
    assert!(
        second_hook_ran.get(),
        "remaining release hooks must still run when an earlier release hook panics"
    );

    // 3. 在已 `dispose()` 的 `LiveProp` 上调用 `bind_with_release`：`on_release` 立即执行恰好一次。
    let disposed_release = Rc::new(Cell::new(0usize));
    let inactive = prop2.bind_with_release(|_| {}, {
        let count = Rc::clone(&disposed_release);
        move || count.set(count.get() + 1)
    });
    assert!(!inactive.is_active());
    assert_eq!(disposed_release.get(), 1);
    inactive.unbind();
    assert_eq!(disposed_release.get(), 1);
}

#[test]
fn live_prop_update_panic_and_old_value_drop_panic_keep_bindings_consistent() {
    // 1. `update` 闭包在修改副本后 panic：已提交值、版本号与绑定视图均不得被半变更污染。
    let prop = LiveProp::new(10_i32);
    let seen = Rc::new(RefCell::new(Vec::<i32>::new()));
    let _b = prop.bind({
        let seen = Rc::clone(&seen);
        move |v| seen.borrow_mut().push(*v)
    });
    let v_before = prop.version();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = prop.update(|v| {
            *v = 99;
            panic!("boom inside update");
        });
    }));
    assert!(panicked.is_err());
    assert_eq!(prop.get(), 10);
    assert_eq!(prop.version(), v_before);
    assert_eq!(*seen.borrow(), vec![10]);
    assert!(prop.set(99));
    assert_eq!(*seen.borrow(), vec![10, 99]);

    // 2. `set` / `set_unchecked` 替换旧值时旧值 `Drop` panic：全部活动绑定仍先收到新值，不会跳过扇出。
    struct PanicDropVal {
        id: i32,
        should_panic: bool,
    }
    impl PartialEq for PanicDropVal {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }
    impl Drop for PanicDropVal {
        fn drop(&mut self) {
            if self.should_panic {
                panic!("boom in old value drop");
            }
        }
    }

    let prop2 = LiveProp::new(PanicDropVal {
        id: 1,
        should_panic: true,
    });
    let seen2 = Rc::new(RefCell::new(Vec::<i32>::new()));
    let _b2 = prop2.bind({
        let seen2 = Rc::clone(&seen2);
        move |v| seen2.borrow_mut().push(v.id)
    });
    let set_panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = prop2.set(PanicDropVal {
            id: 2,
            should_panic: false,
        });
    }));
    assert!(set_panicked.is_err());
    assert_eq!(
        *seen2.borrow(),
        vec![1, 2],
        "fanout to bindings must complete before dropping the old value"
    );
}

#[test]
fn live_prop_set_partial_eq_and_with_reentry_do_not_borrow_conflict() {
    #[derive(Clone, Debug)]
    struct ReentrantEqVal {
        id: u32,
        prop: Rc<RefCell<Option<LiveProp<ReentrantEqVal>>>>,
        eq_reads: Rc<Cell<usize>>,
        reenter_set_once: Rc<Cell<bool>>,
    }
    impl PartialEq for ReentrantEqVal {
        fn eq(&self, other: &Self) -> bool {
            if let Some(prop) = self.prop.borrow().as_ref() {
                let _ = prop.version();
                self.eq_reads.set(self.eq_reads.get() + 1);
                if self.reenter_set_once.replace(false) {
                    let _ = prop.set(ReentrantEqVal {
                        id: 99,
                        prop: Rc::clone(&self.prop),
                        eq_reads: Rc::clone(&self.eq_reads),
                        reenter_set_once: Rc::clone(&self.reenter_set_once),
                    });
                }
            }
            self.id == other.id
        }
    }

    let prop_slot: Rc<RefCell<Option<LiveProp<ReentrantEqVal>>>> = Rc::new(RefCell::new(None));
    let eq_reads = Rc::new(Cell::new(0usize));
    let reenter_set_once = Rc::new(Cell::new(false));
    let mk = |id: u32| ReentrantEqVal {
        id,
        prop: Rc::clone(&prop_slot),
        eq_reads: Rc::clone(&eq_reads),
        reenter_set_once: Rc::clone(&reenter_set_once),
    };

    let prop = LiveProp::new(mk(1));
    *prop_slot.borrow_mut() = Some(prop.clone());

    // 1. `PartialEq` 内重入读取 `version()` 并触发嵌套 `set(99)`：外层重试后仍正常收敛到 `2`。
    reenter_set_once.set(true);
    assert!(prop.set(mk(2)));
    assert_eq!(prop.get().id, 2);
    assert!(eq_reads.get() >= 2);

    // 2. `with()` 回调内重入 `set()` 不得触发 `BorrowMutError`。
    let seen_in_with = prop.with(|v| {
        assert!(prop.set(mk(3)));
        v.id
    });
    assert_eq!(seen_in_with, 2);
    assert_eq!(prop.get().id, 3);
    *prop_slot.borrow_mut() = None;
}

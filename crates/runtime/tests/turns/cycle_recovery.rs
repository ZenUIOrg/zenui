#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::view;
use zenui_runtime::prelude::*;

type ReadResult = Result<i32, ReadFault>;
type PairProbe = Rc<RefCell<Option<(ReadResult, ReadResult)>>>;
type TripleProbe = Rc<RefCell<Option<(ReadResult, ReadResult, ReadResult)>>>;
type MemoSlot = Rc<RefCell<Option<Memo<i32>>>>;

#[test]
fn breaking_cycle_with_unchanged_catching_fallback_recovers_peer_and_reverts_hits_computing() {
    // 场景 A：新成环被 m_b 用不变兜底值捕获后，m_b 断环且值不变时 m_a 必须恢复。
    let probe: PairProbe = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let probe = Rc::clone(&probe);
        move || {
            let s_b = signal(0_u8);
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || {
                    if s_b.get() == 0 {
                        10
                    } else {
                        a_slot.borrow().expect("a").try_get().unwrap_or(10)
                    }
                })
            };
            let m_a = memo(move || m_b.get() + 32);
            *a_slot.borrow_mut() = Some(m_a);
            let m_d = memo(move || m_a.try_get().unwrap_or(-1));
            let txt = memo(move || format!("b={:?},d={}", m_b.try_get(), m_d.get()));
            let out = Rc::clone(&probe);
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || s_b.set(1)}>"Close"</button>
                    <button aria:label="break" on:click={move || s_b.set(0)}>"Break"</button>
                    <button aria:label="probe" on:click={move || {
                        *out.borrow_mut() = Some((m_a.try_get_once(), m_d.try_get_once()));
                    }}>"Probe"</button>
                </view>
            }
        }
    })
    .expect("mount fresh catching cycle");

    assert!(app.texts().iter().any(|t| t == "b=Ok(10),d=42"));
    app.click_label("close").expect("close cycle");
    assert!(app.texts().iter().any(|t| t == "b=Err(GraphCycle),d=-1"));
    app.click_label("break").expect("break cycle");
    app.click_label("probe").expect("probe after break");
    assert_eq!(*probe.borrow(), Some((Ok(42), Ok(42))));
    assert!(
        app.texts().iter().any(|t| t == "b=Ok(10),d=42"),
        "expected b=Ok(10),d=42 after break, got {:?}",
        app.texts()
    );

    // 场景 B：普通毒化经 HitsComputing 升级为 cycle=true 后断环，保持普通毒化再彻底恢复。
    let revert_probe: TripleProbe = Rc::new(RefCell::new(None));
    let mut rev_app = Runtime::with_clock(FakeClock::new());
    rev_app
        .mount({
            let revert_probe = Rc::clone(&revert_probe);
            move || {
                let s_a = signal(0_u8);
                let s_b = signal(0_u8);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            a_slot.borrow().expect("a").try_get().unwrap_or(10)
                        }
                    })
                };
                let m_a = memo(move || {
                    let _ = m_b.get();
                    if s_a.get() == 0 {
                        42
                    } else {
                        panic!("ordinary poison a")
                    }
                });
                *a_slot.borrow_mut() = Some(m_a);
                let m_d = memo(move || match m_a.try_get() {
                    Ok(v) => v,
                    Err(ReadFault::ComputedPanicked) => -2,
                    Err(ReadFault::GraphCycle) => -1,
                    Err(_) => -9,
                });
                let txt = memo(move || format!("d={}", m_d.get()));
                let out = Rc::clone(&revert_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="poison-a" on:click={move || s_a.set(1)}>"PoisonA"</button>
                        <button aria:label="heal-a" on:click={move || s_a.set(0)}>"HealA"</button>
                        <button aria:label="close" on:click={move || s_b.set(1)}>"Close"</button>
                        <button aria:label="break" on:click={move || s_b.set(0)}>"Break"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((
                                Ok(m_a.get()),
                                m_a.try_get_once(),
                                m_d.try_get_once(),
                            ));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount hits_computing revert");

    rev_app.click_label("poison-a").expect("poison a");
    assert!(rev_app.texts().iter().any(|t| t == "d=-2"));
    rev_app.click_label("close").expect("close cycle");
    assert!(rev_app.texts().iter().any(|t| t == "d=-1"));
    rev_app.click_label("break").expect("break cycle");
    rev_app.click_label("probe").expect("probe after revert");
    assert_eq!(
        *revert_probe.borrow(),
        Some((Ok(42), Err(ReadFault::ComputedPanicked), Ok(-2))),
        "breaking cycle while s_a stays panicking must revert m_a to ordinary poison and restore m_d"
    );
    assert!(rev_app.texts().iter().any(|t| t == "d=-2"));

    rev_app.click_label("heal-a").expect("heal a");
    rev_app.click_label("probe").expect("probe after heal");
    assert_eq!(*revert_probe.borrow(), Some((Ok(42), Ok(42), Ok(42))));
}

#[test]
fn hits_computing_marks_intermediate_poisoned_ring_members_without_tainting_unrelated_siblings() {
    // 3 节点环 m_b -> m_a -> m_c -> m_b，外加无关毒化旁支 m_a -> m_u。
    let probe: TripleProbe = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let probe = Rc::clone(&probe);
        move || {
            let s_a = signal(0_u8);
            let s_b = signal(0_u8);
            let s_c = signal(0_u8);
            let s_u = signal(0_u8);
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_u = memo(move || {
                if s_u.get() == 0 {
                    77
                } else {
                    panic!("unrelated poison u")
                }
            });
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || {
                    if s_b.get() == 0 {
                        10
                    } else {
                        a_slot.borrow().expect("a").try_get().unwrap_or(10)
                    }
                })
            };
            let m_c = memo(move || {
                let _ = m_b.get();
                if s_c.get() == 0 {
                    100
                } else {
                    panic!("ordinary poison c")
                }
            });
            let m_a = memo(move || {
                let _ = m_c.get();
                let _ = m_u.try_get();
                if s_a.get() == 0 {
                    42
                } else {
                    panic!("ordinary poison a")
                }
            });
            *a_slot.borrow_mut() = Some(m_a);
            let classify = |res: Result<i32, ReadFault>| match res {
                Ok(v) => v,
                Err(ReadFault::ComputedPanicked) => -2,
                Err(ReadFault::GraphCycle) => -1,
                Err(_) => -9,
            };
            let m_dc = memo(move || classify(m_c.try_get()));
            let m_da = memo(move || classify(m_a.try_get()));
            let m_du = memo(move || classify(m_u.try_get()));
            let txt =
                memo(move || format!("dc={},da={},du={}", m_dc.get(), m_da.get(), m_du.get()));
            let out = Rc::clone(&probe);
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="poison-all" on:click={move || {
                        s_u.set(1);
                        s_c.set(1);
                        s_a.set(1);
                    }}>"PoisonAll"</button>
                    <button aria:label="close" on:click={move || s_b.set(1)}>"Close"</button>
                    <button aria:label="probe" on:click={move || {
                        *out.borrow_mut() = Some((
                            m_a.try_get_once(),
                            m_c.try_get_once(),
                            m_u.try_get_once(),
                        ));
                    }}>"Probe"</button>
                </view>
            }
        }
    })
    .expect("mount 3-node ring");

    assert!(app.texts().iter().any(|t| t == "dc=100,da=42,du=77"));
    app.click_label("poison-all").expect("poison all");
    assert!(app.texts().iter().any(|t| t == "dc=-2,da=-2,du=-2"));
    app.click_label("close").expect("close 3-node cycle");
    app.click_label("probe").expect("probe 3-node cycle");
    assert_eq!(
        *probe.borrow(),
        Some((
            Err(ReadFault::GraphCycle),
            Err(ReadFault::GraphCycle),
            Err(ReadFault::ComputedPanicked),
        )),
        "both m_a and intermediate m_c must become GraphCycle while unrelated m_u stays ComputedPanicked"
    );
    assert!(
        app.texts().iter().any(|t| t == "dc=-1,da=-1,du=-2"),
        "expected dc=-1,da=-1,du=77, got {:?}",
        app.texts()
    );

    // 变体：m_c 的 ID 更低且 m_b 直接调用 m_a.get() panic，不能让高 ID KeySelector 冻结。
    let mut panic_ring = Runtime::with_clock(FakeClock::new());
    panic_ring
        .mount(move || {
            let s_a = signal(0_u8);
            let s_b = signal(0_u8);
            let s_c = signal(0_u8);
            let choice = signal("x");
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_c = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    let _ = b_slot.borrow().expect("b").get();
                    if s_c.get() == 0 {
                        100
                    } else {
                        panic!("poison c")
                    }
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || {
                    if s_b.get() == 0 {
                        10
                    } else {
                        a_slot.borrow().expect("a").get()
                    }
                })
            };
            let m_a = memo(move || {
                let _ = m_c.get();
                if s_a.get() == 0 {
                    42
                } else {
                    panic!("poison a")
                }
            });
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);
            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_y = sel.watch("y");
            let a_label = memo(move || format!("a={:?}", m_a.try_get()));
            let label = memo(move || format!("y={}", is_y.get()));
            view! {
                <view>
                    <text>{a_label}</text>
                    <text>{label}</text>
                    <button aria:label="poison" on:click={move || {
                        s_c.set(1);
                        s_a.set(1);
                    }}>"Poison"</button>
                    <button aria:label="close-and-select" on:click={move || {
                        s_b.set(1);
                        choice.set("y");
                    }}>"CloseAndSelect"</button>
                </view>
            }
        })
        .expect("mount panicking 3-node ring");

    panic_ring.click_label("poison").expect("poison c and a");
    panic_ring
        .click_label("close-and-select")
        .expect("close ring and select y");
    assert!(
        panic_ring.texts().iter().any(|t| t == "y=true"),
        "higher-ID KeySelector must not freeze when 3-node HitsComputing cycle closes: {:?}",
        panic_ring.texts()
    );
}

#[test]
fn changed_fallback_catching_cycle_never_oscillates_or_freezes_key_selector_in_either_id_order() {
    for swap_ids in [false, true] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount(move || {
            let s_a = signal(0_u8);
            let s_b = signal(0_u8);
            let choice = signal("a");
            let unrelated = signal(0_u32);
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));
            let (m_a, m_b) = if !swap_ids {
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            a_slot.borrow().expect("a").try_get().unwrap_or(99)
                        }
                    })
                };
                let m_a = memo(move || {
                    let _ = s_a.get();
                    m_b.get() + 1
                });
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);
                (m_a, m_b)
            } else {
                let m_a = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        let _ = s_a.get();
                        b_slot.borrow().expect("b").get() + 1
                    })
                };
                let m_b = memo(move || {
                    if s_b.get() == 0 {
                        10
                    } else {
                        m_a.try_get().unwrap_or(99)
                    }
                });
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);
                (m_a, m_b)
            };
            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_b = sel.watch("b");
            let summary = memo(move || {
                let a = match m_a.try_get() {
                    Ok(v) => format!("{v}"),
                    Err(f) => format!("{f:?}"),
                };
                let b = match m_b.try_get() {
                    Ok(v) => format!("{v}"),
                    Err(f) => format!("{f:?}"),
                };
                format!("b={b},a={a},sel={},u={}", is_b.get(), unrelated.get())
            });
            view! {
                <view>
                    <text>{summary}</text>
                    <button aria:label="close" on:click={move || {
                        s_a.set(1);
                        s_b.set(1);
                        choice.set("b");
                    }}>"Close"</button>
                    <button aria:label="tick" on:click={move || unrelated.set(1)}>"Tick"</button>
                    <button aria:label="break" on:click={move || s_b.set(0)}>"Break"</button>
                </view>
            }
        })
        .expect("mount changed-fallback cycle");

        assert!(app.texts().iter().any(|t| t == "b=10,a=11,sel=false,u=0"));
        app.click_label("close")
            .expect("close with changed fallback");
        assert!(
            app.texts()
                .iter()
                .any(|t| t == "b=GraphCycle,a=GraphCycle,sel=true,u=0"),
            "swap_ids={swap_ids}: atomic SCC must settle both members to GraphCycle without stalling KeySelector: {:?}",
            app.texts()
        );
        // 无关 turn 不得让环成员震荡。
        app.click_label("tick").expect("unrelated turn");
        assert!(
            app.texts()
                .iter()
                .any(|t| t == "b=GraphCycle,a=GraphCycle,sel=true,u=1"),
            "swap_ids={swap_ids}: cycle must not oscillate across unrelated turns: {:?}",
            app.texts()
        );
        app.click_label("break").expect("break cycle");
        assert!(
            app.texts().iter().any(|t| t == "b=10,a=11,sel=true,u=1"),
            "swap_ids={swap_ids}: breaking cycle must heal both peers cleanly: {:?}",
            app.texts()
        );
    }
}

#[test]
fn mixed_poisoned_and_clean_four_node_ring_converges_and_recovers_on_unchanged_break() {
    // 4 节点混合环：m_b -> m_a (poisoned) -> m_clean (clean) -> m_c (poisoned) -> m_b。
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let s_a = signal(0_u8);
        let s_b = signal(0_u8);
        let s_c = signal(0_u8);
        let choice = signal("a");
        let a_slot: MemoSlot = Rc::new(RefCell::new(None));
        let m_b = {
            let a_slot = Rc::clone(&a_slot);
            memo(move || {
                if s_b.get() == 0 {
                    10
                } else {
                    a_slot.borrow().expect("a").try_get().unwrap_or(10)
                }
            })
        };
        let m_c = memo(move || {
            let _ = m_b.get();
            if s_c.get() == 0 {
                100
            } else {
                panic!("poison c")
            }
        });
        let m_clean = memo(move || match m_c.try_get() {
            Ok(v) => v,
            Err(ReadFault::ComputedPanicked) => -2,
            Err(ReadFault::GraphCycle) => -1,
            Err(_) => -9,
        });
        let m_a = memo(move || {
            let _ = m_clean.get();
            if s_a.get() == 0 {
                42
            } else {
                panic!("poison a")
            }
        });
        *a_slot.borrow_mut() = Some(m_a);
        let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
        let is_b = sel.watch("b");
        let txt = memo(move || format!("clean={:?},sel={}", m_clean.try_get(), is_b.get()));
        view! {
            <view>
                <text>{txt}</text>
                <button aria:label="poison" on:click={move || {
                    s_c.set(1);
                    s_a.set(1);
                }}>"Poison"</button>
                <button aria:label="close" on:click={move || {
                    s_b.set(1);
                    choice.set("b");
                }}>"Close"</button>
                <button aria:label="break" on:click={move || s_b.set(0)}>"Break"</button>
            </view>
        }
    })
    .expect("mount 4-node mixed ring");

    assert!(app.texts().iter().any(|t| t == "clean=Ok(100),sel=false"));
    app.click_label("poison").expect("poison c and a");
    app.click_label("close").expect("close mixed ring");
    assert!(
        app.texts()
            .iter()
            .any(|t| t == "clean=Err(GraphCycle),sel=true"),
        "closing 4-node mixed ring must atomically settle m_clean to GraphCycle without freezing KeySelector: {:?}",
        app.texts()
    );
    app.click_label("break").expect("break mixed ring");
    assert!(
        app.texts().iter().any(|t| t == "clean=Ok(-2),sel=true"),
        "unchanged break must wake m_c back to ComputedPanicked and restore m_clean to -2: {:?}",
        app.texts()
    );
}

#[test]
fn abort_memo_and_disposal_edge_removals_wake_broken_cycle_peers() {
    // 1. abort_memo 普通 panic 经过干净桥 m_w1 / m_w2 断环。
    let mut abort_bridge = Runtime::with_clock(FakeClock::new());
    abort_bridge
        .mount(move || {
            let mode = signal(0_u8);
            let w1_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_b = {
                let w1_slot = Rc::clone(&w1_slot);
                memo(move || match mode.get() {
                    0 => 10,
                    1 => w1_slot.borrow().expect("w1").try_get().unwrap_or(10),
                    _ => panic!("ordinary abort"),
                })
            };
            let m_w2 = memo(move || m_b.try_get().unwrap_or(10) + 1);
            let m_a = memo(move || m_w2.get() + 30);
            let m_w1 = memo(move || m_a.get());
            *w1_slot.borrow_mut() = Some(m_w1);
            let txt = memo(move || match m_a.try_get() {
                Ok(v) => format!("a={v}"),
                Err(f) => format!("a={f:?}"),
            });
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || mode.set(1)}>"Close"</button>
                    <button aria:label="panic-b" on:click={move || mode.set(2)}>"PanicB"</button>
                </view>
            }
        })
        .expect("mount abort bridge");

    assert!(abort_bridge.texts().iter().any(|t| t == "a=41"));
    abort_bridge
        .click_label("close")
        .expect("close bridge cycle");
    assert!(abort_bridge.texts().iter().any(|t| t == "a=GraphCycle"));
    abort_bridge.click_label("panic-b").expect("abort m_b");
    assert!(
        abort_bridge.texts().iter().any(|t| t == "a=41"),
        "ordinary abort dropping m_w1 must wake m_a even though m_w2 keeps value 11: {:?}",
        abort_bridge.texts()
    );

    // 2. abort_memo 切换环路 m_b <-> m_a 到 m_b <-> m_z：m_a 必须脱离 GraphCycle，m_z 保持 GraphCycle。
    let mut switch_cycle = Runtime::with_clock(FakeClock::new());
    switch_cycle
        .mount(move || {
            let mode = signal(0_u8);
            let s_a = signal(0_u8);
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let z_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                let z_slot = Rc::clone(&z_slot);
                memo(move || match mode.get() {
                    0 => 10,
                    1 => a_slot.borrow().expect("a").get(),
                    _ => z_slot.borrow().expect("z").get(),
                })
            };
            let m_w = memo(move || m_b.try_get().unwrap_or(10) + 1);
            let m_a = memo(move || {
                let v = m_w.get();
                if s_a.get() == 0 {
                    v + 30
                } else {
                    panic!("ordinary a")
                }
            });
            let m_z = memo(move || m_b.get() + 2);
            *a_slot.borrow_mut() = Some(m_a);
            *z_slot.borrow_mut() = Some(m_z);
            let txt = memo(move || {
                let a = match m_a.try_get() {
                    Ok(v) => format!("{v}"),
                    Err(f) => format!("{f:?}"),
                };
                let z = match m_z.try_get() {
                    Ok(v) => format!("{v}"),
                    Err(f) => format!("{f:?}"),
                };
                format!("a={a},z={z}")
            });
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="poison-a" on:click={move || s_a.set(1)}>"PoisonA"</button>
                    <button aria:label="cycle-a" on:click={move || mode.set(1)}>"CycleA"</button>
                    <button aria:label="cycle-z" on:click={move || mode.set(2)}>"CycleZ"</button>
                </view>
            }
        })
        .expect("mount cycle switch");

    assert!(switch_cycle.texts().iter().any(|t| t == "a=41,z=12"));
    switch_cycle.click_label("poison-a").expect("poison a");
    assert!(
        switch_cycle
            .texts()
            .iter()
            .any(|t| t == "a=ComputedPanicked,z=12"),
        "ordinary poison on m_a must report ComputedPanicked via try_get: {:?}",
        switch_cycle.texts()
    );
    switch_cycle
        .click_label("cycle-a")
        .expect("enter m_b <-> m_a");
    assert!(
        switch_cycle
            .texts()
            .iter()
            .any(|t| t == "a=GraphCycle,z=ComputedPanicked"),
        "during m_b<->m_a, m_a must be GraphCycle while non-cyclic m_z panics on m_b.get() as ComputedPanicked: {:?}",
        switch_cycle.texts()
    );
    switch_cycle
        .click_label("cycle-z")
        .expect("switch to m_b <-> m_z");
    assert!(
        switch_cycle
            .texts()
            .iter()
            .any(|t| t == "a=ComputedPanicked,z=GraphCycle"),
        "switching cycle away from m_a must revert m_a to ComputedPanicked while m_z transitions to GraphCycle: {:?}",
        switch_cycle.texts()
    );

    // 3. <Show> 销毁环中节点 m_b，幸存桥 m_w2 对 Disposed 返回相同兜底值 11，m_a 必须恢复。
    let mut disposal_break = Runtime::with_clock(FakeClock::new());
    disposal_break
        .mount(move || {
            let hide_b = signal(false);
            let close = signal(false);
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_w2 = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    b_slot
                        .borrow()
                        .and_then(|m| m.try_get().ok())
                        .unwrap_or(10)
                        + 1
                })
            };
            let m_a = memo(move || m_w2.get() + 30);
            let txt = memo(move || match m_a.try_get() {
                Ok(v) => format!("a={v}"),
                Err(f) => format!("a={f:?}"),
            });
            let b_slot_child = Rc::clone(&b_slot);
            view! {
                <view>
                    <Show
                        when={move || hide_b.get()}
                        fallback={move || {
                            let m_b = memo(move || {
                                if close.get() {
                                    m_a.try_get().unwrap_or(10)
                                } else {
                                    10
                                }
                            });
                            *b_slot_child.borrow_mut() = Some(m_b);
                            view! { <text>{memo(move || format!("b={}", m_b.get()))}</text> }
                        }}
                    >
                        <text>"gone"</text>
                    </Show>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || close.set(true)}>"Close"</button>
                    <button aria:label="unmount-b" on:click={move || hide_b.set(true)}>"UnmountB"</button>
                </view>
            }
        })
        .expect("mount disposal cycle break");

    assert!(disposal_break.texts().iter().any(|t| t == "a=41"));
    disposal_break
        .click_label("close")
        .expect("close cycle with child m_b");
    assert!(disposal_break.texts().iter().any(|t| t == "a=GraphCycle"));
    disposal_break
        .click_label("unmount-b")
        .expect("dispose child m_b");
    assert!(
        disposal_break.texts().iter().any(|t| t == "a=41"),
        "disposing m_b in <Show> must wake m_a even when m_w2 returns unchanged 11: {:?}",
        disposal_break.texts()
    );
}

#[test]
fn partial_cycle_breaks_preserve_remaining_chord_second_cycle_and_self_cycle_without_looping() {
    // 1. 带弦环 m_b -> m_a -> m_c -> m_b 且有弦 m_b -> m_c：撤掉 m_a 只唤醒 m_a，不唤醒 m_c。
    let mut chord_app = Runtime::with_clock(FakeClock::new());
    chord_app
        .mount(move || {
            let mode = signal(0_u8);
            let choice = signal("x");
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let c_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                let c_slot = Rc::clone(&c_slot);
                memo(move || match mode.get() {
                    0 => 10,
                    1 => {
                        let _ = c_slot.borrow().expect("c").try_get();
                        a_slot.borrow().expect("a").try_get().unwrap_or(10)
                    }
                    _ => c_slot.borrow().expect("c").try_get().unwrap_or(10),
                })
            };
            let m_c = memo(move || m_b.get() + 100);
            let m_a = memo(move || m_c.try_get().unwrap_or(0) + 1);
            *a_slot.borrow_mut() = Some(m_a);
            *c_slot.borrow_mut() = Some(m_c);
            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_y = sel.watch("y");
            let txt = memo(move || {
                let a = match m_a.try_get() {
                    Ok(v) => format!("{v}"),
                    Err(f) => format!("{f:?}"),
                };
                let c = match m_c.try_get() {
                    Ok(v) => format!("{v}"),
                    Err(f) => format!("{f:?}"),
                };
                format!("a={a},c={c},y={}", is_y.get())
            });
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="both" on:click={move || mode.set(1)}>"Both"</button>
                    <button aria:label="drop-a" on:click={move || {
                        mode.set(2);
                        choice.set("y");
                    }}>"DropA"</button>
                </view>
            }
        })
        .expect("mount chorded cycle");

    chord_app.click_label("both").expect("close both cycles");
    chord_app
        .click_label("drop-a")
        .expect("drop outer m_a while keeping chord m_b<->m_c");
    assert!(
        chord_app
            .texts()
            .iter()
            .any(|t| t == "a=1,c=GraphCycle,y=true"),
        "dropping m_a must recover m_a while keeping chord m_c cyclic and KeySelector live: {:?}",
        chord_app.texts()
    );

    // 2. 独立第二环 m_a <-> m_x 与自环 m_self -> m_self：先建立内环再合上 m_b，
    // 随后 m_b 撤掉边时 m_a 因仍在活跃第二环中不得被无谓重算，且 KeySelector 不冻结。
    let a_runs = Rc::new(Cell::new(0_u32));
    let mut self_and_second = Runtime::with_clock(FakeClock::new());
    self_and_second
        .mount({
            let a_runs = Rc::clone(&a_runs);
            move || {
                let b_close = signal(false);
                let self_loop = signal(false);
                let x_close = signal(false);
                let choice = signal("x");
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let s_slot: MemoSlot = Rc::new(RefCell::new(None));
                let x_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    let s_slot = Rc::clone(&s_slot);
                    memo(move || {
                        if b_close.get() {
                            let _ = a_slot.borrow().expect("a").try_get();
                            let _ = s_slot.borrow().expect("s").try_get();
                        }
                        10
                    })
                };
                let m_x = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if x_close.get() {
                            a_slot.borrow().expect("a").try_get().unwrap_or(5)
                        } else {
                            5
                        }
                    })
                };
                let m_a = {
                    let x_slot = Rc::clone(&x_slot);
                    let a_runs = Rc::clone(&a_runs);
                    memo(move || {
                        a_runs.set(a_runs.get() + 1);
                        m_b.get() + x_slot.borrow().expect("x").get()
                    })
                };
                let m_self = {
                    let s_slot = Rc::clone(&s_slot);
                    memo(move || {
                        let v = m_b.get();
                        if self_loop.get() {
                            s_slot.borrow().expect("s").get()
                        } else {
                            v
                        }
                    })
                };
                *a_slot.borrow_mut() = Some(m_a);
                *s_slot.borrow_mut() = Some(m_self);
                *x_slot.borrow_mut() = Some(m_x);
                let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
                let is_y = sel.watch("y");
                let txt = memo(move || {
                    format!(
                        "a={:?},s={:?},y={}",
                        m_a.try_get(),
                        m_self.try_get(),
                        is_y.get()
                    )
                });
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="close-inner" on:click={move || {
                            x_close.set(true);
                            self_loop.set(true);
                        }}>"CloseInner"</button>
                        <button aria:label="close-b" on:click={move || b_close.set(true)}>"CloseB"</button>
                        <button aria:label="drop-b" on:click={move || {
                            b_close.set(false);
                            choice.set("y");
                        }}>"DropB"</button>
                    </view>
                }
            }
        })
        .expect("mount second-cycle and self-cycle");

    self_and_second
        .click_label("close-inner")
        .expect("pre-establish m_a<->m_x and m_self->m_self");
    assert!(
        self_and_second
            .texts()
            .iter()
            .any(|t| t == "a=Err(GraphCycle),s=Err(GraphCycle),y=false"),
        "expected inner cycles established first: {:?}",
        self_and_second.texts()
    );
    self_and_second
        .click_label("close-b")
        .expect("close outer m_b edges");
    let runs_before_drop = a_runs.get();
    self_and_second
        .click_label("drop-b")
        .expect("drop b while keeping m_a<->m_x and m_self->m_self");
    assert!(
        a_runs.get() <= runs_before_drop + 1,
        "m_a stays in live second cycle m_a<->m_x and must converge in at most one re-verification: before={runs_before_drop}, after={}",
        a_runs.get()
    );
    assert!(
        self_and_second
            .texts()
            .iter()
            .any(|t| t == "a=Err(GraphCycle),s=Err(GraphCycle),y=true"),
        "expected both remaining cycles to stay GraphCycle without stalling KeySelector: {:?}",
        self_and_second.texts()
    );
}

#[test]
fn untracked_try_get_once_does_not_taint_poisoned_peer_and_settled_virgin_poison_does_not_recompute()
 {
    // 1. try_get_once 命中已毒化上游不建立依赖边，不得把上游永久粘在 cycle=true。
    let probe: PairProbe = Rc::new(RefCell::new(None));
    let mut untracked_app = Runtime::with_clock(FakeClock::new());
    untracked_app
        .mount({
            let probe = Rc::clone(&probe);
            move || {
                let s_a = signal(0_u8);
                let s_b = signal(0_u8);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            a_slot.borrow().expect("a").try_get_once().unwrap_or(10)
                        }
                    })
                };
                let m_a = memo(move || {
                    let _ = m_b.get();
                    if s_a.get() == 0 {
                        42
                    } else {
                        panic!("ordinary poison a")
                    }
                });
                *a_slot.borrow_mut() = Some(m_a);
                let out = Rc::clone(&probe);
                view! {
                    <view>
                        <text>{memo(move || format!("b={}", m_b.get()))}</text>
                        <text>{memo(move || format!("a={}", m_a.try_get().unwrap_or(-1)))}</text>
                        <button aria:label="poison" on:click={move || s_a.set(1)}>"Poison"</button>
                        <button aria:label="peek" on:click={move || s_b.set(1)}>"Peek"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((Ok(m_a.get()), m_a.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount untracked peek");

    untracked_app.click_label("poison").expect("poison a");
    untracked_app
        .click_label("probe")
        .expect("probe poisoned a before peek");
    assert_eq!(
        *probe.borrow(),
        Some((Ok(42), Err(ReadFault::ComputedPanicked)))
    );
    untracked_app.click_label("peek").expect("untracked peek a");
    untracked_app.click_label("probe").expect("probe a");
    assert_eq!(
        *probe.borrow(),
        Some((Ok(42), Err(ReadFault::ComputedPanicked))),
        "untracked try_get_once must not permanently taint m_a with cycle=true"
    );

    // 2. 首次计算即毒化（value=None）且已稳态时，下游安全包装 memo 在无关刷新中不得反复重算。
    let safe_runs = Rc::new(Cell::new(0_u32));
    let mut virgin_app = Runtime::with_clock(FakeClock::new());
    virgin_app
        .mount({
            let safe_runs = Rc::clone(&safe_runs);
            move || {
                let fail = signal(true);
                let tick = signal(0_u32);
                let virgin_poison = memo(move || {
                    if fail.get() {
                        panic!("virgin poison");
                    }
                    99
                });
                let safe = {
                    let safe_runs = Rc::clone(&safe_runs);
                    memo(move || {
                        safe_runs.set(safe_runs.get() + 1);
                        virgin_poison.try_get().unwrap_or(0)
                    })
                };
                view! {
                    <view>
                        <text>{memo(move || format!("safe={},t={}", safe.get(), tick.get()))}</text>
                        <button aria:label="tick" on:click={move || tick.set(tick.get() + 1)}>"Tick"</button>
                        <button aria:label="heal" on:click={move || fail.set(false)}>"Heal"</button>
                    </view>
                }
            }
        })
        .expect("mount virgin poison");

    let baseline_runs = safe_runs.get();
    virgin_app.click_label("tick").expect("unrelated tick 1");
    virgin_app.click_label("tick").expect("unrelated tick 2");
    assert_eq!(
        safe_runs.get(),
        baseline_runs,
        "settled virgin-poisoned upstream must not force redundant recomputes of clean downstream safe memo"
    );
    virgin_app.click_label("heal").expect("heal virgin poison");
    assert!(virgin_app.texts().iter().any(|t| t == "safe=99,t=2"));
}

#[test]
fn retry_precedes_hits_computing_when_dirty_upstream_breaks_cycle_in_same_turn() {
    // 必须先分配 m_b 再分配 m_x（id(m_b) < id(m_x)），保证同 turn 内 m_b 先进入计算，
    // 读取 m_a 时真正命中 poison_deps_state(m_a) 同时可见 dirty m_x 与 computing m_b 的分支。
    let order: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let order = Rc::clone(&order);
        move || {
            let s_x = signal(true);
            let s_b = signal(0_u8);
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                let order = Rc::clone(&order);
                memo(move || {
                    order.borrow_mut().push("m_b");
                    let mode = s_b.get();
                    if mode == 0 {
                        10
                    } else {
                        a_slot.borrow().expect("a").try_get().unwrap_or(10)
                    }
                })
            };
            let m_x = {
                let order = Rc::clone(&order);
                memo(move || {
                    order.borrow_mut().push("m_x");
                    s_x.get()
                })
            };
            let m_a = {
                let order = Rc::clone(&order);
                memo(move || {
                    order.borrow_mut().push("m_a");
                    if m_x.get() { m_b.get() + 5 } else { 77 }
                })
            };
            *a_slot.borrow_mut() = Some(m_a);
            let txt = memo(move || format!("b={:?},a={:?}", m_b.try_get(), m_a.try_get()));
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || s_b.set(1)}>"Close"</button>
                    <button aria:label="break-via-x" on:click={move || {
                        s_b.set(2);
                        s_x.set(false);
                    }}>"BreakViaX"</button>
                </view>
            }
        }
    })
    .expect("mount retry precedence");

    assert!(app.texts().iter().any(|t| t == "b=Ok(10),a=Ok(15)"));
    app.click_label("close").expect("close cycle");
    assert!(
        app.texts()
            .iter()
            .any(|t| t == "b=Err(GraphCycle),a=Err(GraphCycle)")
    );
    order.borrow_mut().clear();
    app.click_label("break-via-x")
        .expect("dirty m_x breaks cycle while m_b computes first");
    let seq = order.borrow().clone();
    let pos_b = seq.iter().position(|&k| k == "m_b").expect("m_b ran");
    let pos_x = seq.iter().position(|&k| k == "m_x").expect("m_x ran");
    assert!(
        pos_b < pos_x,
        "m_b must enter computation before m_x so Verify resolves dirty m_x before closing cycle; got {seq:?}"
    );
    assert!(
        app.texts().iter().any(|t| t == "b=Ok(77),a=Ok(77)"),
        "dirty upstream m_x must break cycle so m_a and m_b settle cleanly in one turn: {:?}",
        app.texts()
    );
}

#[test]
fn untracked_try_get_once_across_clean_bridge_and_dirty_peer_never_locks_graph_cycle() {
    // 1. 两个干净 memo：m_b 用 try_get_once 窥探干净 m_a，m_a 不得被重算或锁死为 GraphCycle。
    let clean_probe: PairProbe = Rc::new(RefCell::new(None));
    let mut clean_app = Runtime::with_clock(FakeClock::new());
    clean_app
        .mount({
            let clean_probe = Rc::clone(&clean_probe);
            move || {
                let s_b = signal(0_u8);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            a_slot.borrow().expect("a").try_get_once().unwrap_or(10)
                        }
                    })
                };
                let m_a = memo(move || m_b.get() + 32);
                *a_slot.borrow_mut() = Some(m_a);
                let txt = memo(move || format!("b={},a={:?}", m_b.get(), m_a.try_get()));
                let out = Rc::clone(&clean_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="peek" on:click={move || s_b.set(1)}>"Peek"</button>
                        <button aria:label="unpeek" on:click={move || s_b.set(0)}>"Unpeek"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((Ok(m_a.get()), m_a.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount clean untracked peek");

    assert!(clean_app.texts().iter().any(|t| t == "b=10,a=Ok(42)"));
    clean_app.click_label("peek").expect("peek clean m_a");
    assert!(
        clean_app.texts().iter().any(|t| t == "b=10,a=Ok(42)"),
        "untracked peek into clean m_a must not poison m_a: {:?}",
        clean_app.texts()
    );
    clean_app.click_label("unpeek").expect("unpeek clean m_a");
    clean_app.click_label("probe").expect("probe clean m_a");
    assert_eq!(*clean_probe.borrow(), Some((Ok(42), Ok(42))));

    // 2. 经由干净桥 m_a 窥探普通毒化 m_c：m_c 不得被粘成 GraphCycle，m_a 不得覆写为兜底值 0。
    let bridge_probe: TripleProbe = Rc::new(RefCell::new(None));
    let mut bridge_app = Runtime::with_clock(FakeClock::new());
    bridge_app
        .mount({
            let bridge_probe = Rc::clone(&bridge_probe);
            move || {
                let s_b = signal(0_u8);
                let s_c = signal(0_u8);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            let _ = a_slot.borrow().expect("a").try_get_once();
                            10
                        }
                    })
                };
                let m_c = memo(move || {
                    let _ = m_b.get();
                    if s_c.get() == 0 {
                        100
                    } else {
                        panic!("ordinary poison c")
                    }
                });
                let m_a = memo(move || match m_c.try_get() {
                    Ok(v) => v + 1,
                    Err(ReadFault::ComputedPanicked) => 101,
                    Err(_) => 0,
                });
                *a_slot.borrow_mut() = Some(m_a);
                let txt = memo(move || format!("b={},a={}", m_b.get(), m_a.get()));
                let out = Rc::clone(&bridge_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="poison-c" on:click={move || s_c.set(1)}>"PoisonC"</button>
                        <button aria:label="peek" on:click={move || s_b.set(1)}>"Peek"</button>
                        <button aria:label="unpeek" on:click={move || s_b.set(0)}>"Unpeek"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((
                                Ok(m_c.get()),
                                m_c.try_get_once(),
                                m_a.try_get_once(),
                            ));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount clean-bridge untracked peek");

    bridge_app.click_label("poison-c").expect("poison c");
    bridge_app.click_label("peek").expect("peek clean bridge");
    bridge_app
        .click_label("unpeek")
        .expect("unpeek clean bridge");
    bridge_app.click_label("probe").expect("probe bridge");
    assert_eq!(
        *bridge_probe.borrow(),
        Some((Ok(100), Err(ReadFault::ComputedPanicked), Ok(101))),
        "untracked try_get_once through clean bridge must not taint m_c or corrupt m_a"
    );

    // 3. 脏目标（panic 型与兜底捕获型）跨 try_get_once 边界执行后，祖先退出即在同一 turn 收敛到真值；
    //    同时验证祖先在捕获 try_get_once 的 GraphCycle 后再触发无关 panic 时按 ComputedPanicked 归类。
    let dirty_probe: TripleProbe = Rc::new(RefCell::new(None));
    let mut dirty_app = Runtime::with_clock(FakeClock::new());
    dirty_app
        .mount({
            let dirty_probe = Rc::clone(&dirty_probe);
            move || {
                let s_b = signal(0_u8);
                let s_bump = signal(0_i32);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let d_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    let d_slot = Rc::clone(&d_slot);
                    memo(move || match s_b.get() {
                        0 => 10,
                        1 => {
                            let _ = a_slot.borrow().expect("a").try_get_once();
                            let _ = d_slot.borrow().expect("d").try_get_once();
                            10
                        }
                        _ => {
                            let _ = a_slot.borrow().expect("a").try_get_once();
                            panic!("unrelated after untracked peek")
                        }
                    })
                };
                let m_a = memo(move || m_b.get() + s_bump.get() + 30);
                let m_d = memo(move || m_b.try_get().unwrap_or(-99) + s_bump.get() + 1);
                *a_slot.borrow_mut() = Some(m_a);
                *d_slot.borrow_mut() = Some(m_d);
                // 按测试意图令 m_b 成为最外层入口，驱动 m_b ->(once) m_a ->(once) m_d -> m_b 调用链。
                let txt = memo(move || {
                    let _ = m_b.try_get();
                    format!("a={:?},d={:?}", m_a.try_get(), m_d.try_get())
                });
                let out = Rc::clone(&dirty_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="dirty-peek" on:click={move || {
                            s_b.set(1);
                            s_bump.set(5);
                        }}>"DirtyPeek"</button>
                        <button aria:label="unrelated-panic" on:click={move || s_b.set(2)}>"UnrelatedPanic"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((
                                m_a.try_get_once(),
                                m_d.try_get_once(),
                                m_b.try_get_once(),
                            ));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount dirty untracked peek");

    dirty_app
        .click_label("dirty-peek")
        .expect("peek dirty m_a and m_d");
    assert!(
        dirty_app.texts().iter().any(|t| t == "a=Ok(45),d=Ok(16)"),
        "dirty peers peeked across try_get_once must settle to true values once m_b exits: {:?}",
        dirty_app.texts()
    );
    dirty_app
        .click_label("unrelated-panic")
        .expect("unrelated panic after caught untracked peek");
    dirty_app.click_label("probe").expect("probe after panic");
    assert_eq!(
        *dirty_probe.borrow(),
        Some((Ok(45), Ok(-93), Err(ReadFault::ComputedPanicked))),
        "unrelated panic after caught untracked try_get_once must be ComputedPanicked (m_d observes strict fallback -93), not GraphCycle"
    );
}

#[test]
fn abort_memo_with_empty_captured_deps_prunes_stale_cyclic_edges() {
    // 1. 纯 <Show> 销毁 Signal(mode) 导致 m_b 在捕获任何依赖前即 panic：
    //    必须裁剪 m_b 残留的旧环路边 Memo(m_a)，避免后续读取 m_b 触发幽灵 HitsComputing。
    let direct_probe: TripleProbe = Rc::new(RefCell::new(None));
    let mut direct_app = Runtime::with_clock(FakeClock::new());
    direct_app
        .mount({
            let direct_probe = Rc::clone(&direct_probe);
            move || {
                let hide_mode = signal(false);
                let mode_slot: Rc<RefCell<Option<Signal<u8>>>> = Rc::new(RefCell::new(None));
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let mode_slot = Rc::clone(&mode_slot);
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if mode_slot.borrow().expect("mode").get() == 0 {
                            10
                        } else {
                            a_slot.borrow().expect("a").try_get().unwrap_or(10)
                        }
                    })
                };
                let m_a = memo(move || m_b.get() + 30);
                *a_slot.borrow_mut() = Some(m_a);
                let txt = memo(move || format!("b={:?},a={:?}", m_b.try_get(), m_a.try_get()));
                let mode_slot_child = Rc::clone(&mode_slot);
                let out = Rc::clone(&direct_probe);
                view! {
                    <view>
                        <Show
                            when={move || hide_mode.get()}
                            fallback={move || {
                                let mode = signal(0_u8);
                                *mode_slot_child.borrow_mut() = Some(mode);
                                view! {
                                    <button aria:label="close" on:click={move || mode.set(1)}>"Close"</button>
                                }
                            }}
                        >
                            <text>"gone"</text>
                        </Show>
                        <text>{txt}</text>
                        <button aria:label="unmount" on:click={move || hide_mode.set(true)}>"Unmount"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((
                                Ok(m_b.get()),
                                m_b.try_get_once(),
                                m_a.try_get_once(),
                            ));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount disposed-signal cycle");

    assert!(direct_app.texts().iter().any(|t| t == "b=Ok(10),a=Ok(40)"));
    direct_app.click_label("close").expect("close cycle");
    assert!(
        direct_app
            .texts()
            .iter()
            .any(|t| t == "b=Err(GraphCycle),a=Err(GraphCycle)")
    );
    direct_app
        .click_label("unmount")
        .expect("dispose mode signal");
    direct_app
        .click_label("probe")
        .expect("probe after mode disposal");
    assert_eq!(
        *direct_probe.borrow(),
        Some((Ok(10), Err(ReadFault::ComputedPanicked), Ok(40))),
        "disposed-signal abort with empty captured_deps must prune stale Memo(m_a) edge and recover m_a"
    );
    assert!(
        direct_app
            .texts()
            .iter()
            .any(|t| t == "b=Err(ComputedPanicked),a=Ok(40)"),
        "expected b=Err(ComputedPanicked),a=Ok(40) after pruning stale cyclic edge, got {:?}",
        direct_app.texts()
    );

    // 2. 干净桥 m_b -> m_a -> m_w2 -> m_b 下，<Show> 销毁 Signal(mode) 使 m_b 在捕获任何依赖前即 panic：
    //    裁剪旧环路边仍须触发 wake_broken_cycle_peers，即使 m_w2 维持不变值 11，m_a 也要恢复 41。
    let mut bridge_app = Runtime::with_clock(FakeClock::new());
    bridge_app
        .mount(move || {
            let hide_mode = signal(false);
            let mode_slot: Rc<RefCell<Option<Signal<u8>>>> = Rc::new(RefCell::new(None));
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_b = {
                let mode_slot = Rc::clone(&mode_slot);
                let a_slot = Rc::clone(&a_slot);
                memo(move || {
                    if mode_slot.borrow().expect("mode").get() == 0 {
                        10
                    } else {
                        a_slot.borrow().expect("a").try_get().unwrap_or(10)
                    }
                })
            };
            let m_w2 = memo(move || m_b.try_get().unwrap_or(10) + 1);
            let m_a = memo(move || m_w2.get() + 30);
            *a_slot.borrow_mut() = Some(m_a);
            let txt = memo(move || format!("a={:?}", m_a.try_get()));
            let mode_slot_child = Rc::clone(&mode_slot);
            view! {
                <view>
                    <Show
                        when={move || hide_mode.get()}
                        fallback={move || {
                            let mode = signal(0_u8);
                            *mode_slot_child.borrow_mut() = Some(mode);
                            view! {
                                <button aria:label="close" on:click={move || mode.set(1)}>"Close"</button>
                            }
                        }}
                    >
                        <text>"gone"</text>
                    </Show>
                    <text>{txt}</text>
                    <button aria:label="unmount" on:click={move || hide_mode.set(true)}>"Unmount"</button>
                </view>
            }
        })
        .expect("mount clean-bridge disposed-signal cycle");

    assert!(bridge_app.texts().iter().any(|t| t == "a=Ok(41)"));
    bridge_app.click_label("close").expect("close bridge cycle");
    assert!(bridge_app.texts().iter().any(|t| t == "a=Err(GraphCycle)"));
    bridge_app
        .click_label("unmount")
        .expect("dispose mode signal behind clean bridge");
    assert!(
        bridge_app.texts().iter().any(|t| t == "a=Ok(41)"),
        "pruning stale cyclic edge on empty captured_deps must wake m_a behind unchanged m_w2: {:?}",
        bridge_app.texts()
    );
}

#[test]
fn nested_untracked_boundaries_and_transient_cycle_taint_rollback_never_corrupt_acyclic_peers() {
    // 1. 嵌套两层 try_get_once：m_b ->(once) m_a ->(once) m_d -> m_b（外层 m_a 与内层 m_d 均为脏）。
    //    命中 m_b 时必须从最外层未追踪边界 m_a 起标为瞬态，不得把兜底值 -59 永久提交给 m_a。
    let nested_probe: PairProbe = Rc::new(RefCell::new(None));
    let mut nested_app = Runtime::with_clock(FakeClock::new());
    nested_app
        .mount({
            let nested_probe = Rc::clone(&nested_probe);
            move || {
                let s_b = signal(0_u8);
                let s_bump = signal(0_i32);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let d_slot: MemoSlot = Rc::new(RefCell::new(None));
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if s_b.get() == 1 {
                            let _ = a_slot.borrow().expect("a").try_get_once();
                        }
                        10
                    })
                };
                let m_a = {
                    let d_slot = Rc::clone(&d_slot);
                    memo(move || {
                        d_slot.borrow().expect("d").try_get_once().unwrap_or(-99)
                            + s_bump.get()
                            + 30
                    })
                };
                let m_d = memo(move || m_b.try_get().unwrap_or(-100) + s_bump.get() + 1);
                *a_slot.borrow_mut() = Some(m_a);
                *d_slot.borrow_mut() = Some(m_d);
                // 按测试意图令 m_b 成为最外层入口，驱动 m_b ->(once) m_a ->(once) m_d -> m_b 调用链。
                let txt = memo(move || {
                    let _ = m_b.try_get();
                    format!("a={:?},d={:?}", m_a.try_get(), m_d.try_get())
                });
                let out = Rc::clone(&nested_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="dirty" on:click={move || {
                            s_b.set(1);
                            s_bump.set(5);
                        }}>"Dirty"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((m_a.try_get_once(), m_d.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount nested untracked peek");

    assert!(nested_app.texts().iter().any(|t| t == "a=Ok(41),d=Ok(11)"));
    nested_app.click_label("dirty").expect("dirty nested turn");
    assert!(
        nested_app.texts().iter().any(|t| t == "a=Ok(51),d=Ok(16)"),
        "outer untracked frame m_a must stay transient and converge to 51: {:?}",
        nested_app.texts()
    );
    nested_app.click_label("probe").expect("probe nested");
    assert_eq!(*nested_probe.borrow(), Some((Ok(51), Ok(16))));

    // 2A. 帧内先命中跨未追踪环（m_0）再落入兜底分支调用内层 m_1.get()：
    //     top_tainted 必须阻止持久写 cycle=true，m_1/m_2 暂态退避后恢复真值 11。
    let mut after_taint_app = Runtime::with_clock(FakeClock::new());
    after_taint_app
        .mount(move || {
            let s_0 = signal(0_u8);
            let s_1 = signal(0_u8);
            let m1_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m2_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_0 = {
                let m1_slot = Rc::clone(&m1_slot);
                memo(move || {
                    if s_0.get() == 1 {
                        let _ = m1_slot.borrow().expect("m1").try_get_once();
                    }
                    10
                })
            };
            let m_1 = {
                let m2_slot = Rc::clone(&m2_slot);
                memo(move || {
                    let _ = s_1.get();
                    m2_slot.borrow().expect("m2").try_get().unwrap_or(-1)
                })
            };
            let m_2 = {
                let m1_slot = Rc::clone(&m1_slot);
                memo(move || {
                    let _ = s_1.get();
                    match m_0.try_get() {
                        Ok(v) => v + 1,
                        Err(_) => m1_slot.borrow().expect("m1").get() + 1,
                    }
                })
            };
            *m1_slot.borrow_mut() = Some(m_1);
            *m2_slot.borrow_mut() = Some(m_2);
            let txt = memo(move || format!("m1={:?},m2={:?}", m_1.try_get(), m_2.try_get()));
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="go" on:click={move || {
                        s_0.set(1);
                        s_1.set(1);
                    }}>"Go"</button>
                    <button aria:label="stop" on:click={move || s_0.set(0)}>"Stop"</button>
                </view>
            }
        })
        .expect("mount tainted fallback inner cycle");

    assert!(
        after_taint_app
            .texts()
            .iter()
            .any(|t| t == "m1=Ok(11),m2=Ok(11)")
    );
    after_taint_app.click_label("go").expect("tainted fallback");
    after_taint_app.click_label("stop").expect("stop peek");
    assert!(
        after_taint_app
            .texts()
            .iter()
            .any(|t| t == "m1=Ok(11),m2=Ok(11)"),
        "fallback inner cycle inside already-tainted frame must not lock m1/m2: {:?}",
        after_taint_app.texts()
    );

    // 2B. 帧内先捕获内层追踪环（将 m_b/m_a 置 cycle=true）再命中外层未追踪边界 m_outer.get() panic：
    //     abort_memo_checked 必须无条件暂态退避，祖先退出后无环收敛到 b=Ok(15),a=Ok(10)。
    let mut inner_abort_app = Runtime::with_clock(FakeClock::new());
    inner_abort_app
        .mount(move || {
            let s_outer = signal(0_u8);
            let s_bump = signal(0_i32);
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let step = Rc::new(Cell::new(0_u8));
            let m_outer = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    if s_outer.get() == 1 {
                        let _ = b_slot.borrow().expect("b").try_get_once();
                    }
                    10
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || a_slot.borrow().expect("a").get() + s_bump.get())
            };
            let m_a = {
                let step = Rc::clone(&step);
                memo(move || {
                    if s_bump.get() > 0 && step.get() == 0 {
                        step.set(1);
                        let _ = m_b.try_get();
                    }
                    m_outer.get()
                })
            };
            *b_slot.borrow_mut() = Some(m_b);
            *a_slot.borrow_mut() = Some(m_a);
            let outer_txt = memo(move || format!("o={}", m_outer.get()));
            let txt = memo(move || format!("b={:?},a={:?}", m_b.try_get(), m_a.try_get()));
            view! {
                <view>
                    <text>{outer_txt}</text>
                    <text>{txt}</text>
                    <button aria:label="go" on:click={move || {
                        s_outer.set(1);
                        s_bump.set(5);
                    }}>"Go"</button>
                </view>
            }
        })
        .expect("mount inner tracked catch + untracked abort");

    assert!(
        inner_abort_app
            .texts()
            .iter()
            .any(|t| t == "b=Ok(10),a=Ok(10)"),
        "expected initial mount b=Ok(10),a=Ok(10), got {:?}",
        inner_abort_app.texts()
    );
    inner_abort_app
        .click_label("go")
        .expect("trigger untracked abort after caught inner cycle");
    assert!(
        inner_abort_app
            .texts()
            .iter()
            .any(|t| t == "b=Ok(15),a=Ok(10)"),
        "transient abort must not permanently lock catching tracked peers into GraphCycle: {:?}",
        inner_abort_app.texts()
    );

    // 3. 瞬态帧内读写普通毒化同伴 m_p（两种顺序：先命中未追踪环再读 m_p，以及先读 m_p 后命中未追踪环），
    //    以及先让子帧 m_c 因内环毒化后再命中未追踪环：回滚后 m_p 保持普通毒化 Ok(5)/ComputedPanicked，
    //    m_c 脱离 GraphCycle 正常恢复。
    for read_p_before_untracked in [false, true] {
        let taint_probe: TripleProbe = Rc::new(RefCell::new(None));
        let mut taint_app = Runtime::with_clock(FakeClock::new());
        taint_app
            .mount({
                let taint_probe = Rc::clone(&taint_probe);
                move || {
                    let s_a = signal(false);
                    let s_b = signal(0_u8);
                    let s_p = signal(false);
                    let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                    let b_slot: MemoSlot = Rc::new(RefCell::new(None));
                    let p_slot: MemoSlot = Rc::new(RefCell::new(None));
                    let c_slot: MemoSlot = Rc::new(RefCell::new(None));
                    let m_a = {
                        let b_slot = Rc::clone(&b_slot);
                        memo(move || {
                            if s_a.get() {
                                b_slot.borrow().expect("b").try_get_once().unwrap_or(0)
                            } else {
                                100
                            }
                        })
                    };
                    let m_b = if read_p_before_untracked {
                        let a_slot = Rc::clone(&a_slot);
                        let p_slot = Rc::clone(&p_slot);
                        let c_slot = Rc::clone(&c_slot);
                        let step = Rc::new(Cell::new(0_u8));
                        memo(move || {
                            if s_b.get() == 0 {
                                10
                            } else if step.get() == 0 {
                                step.set(1);
                                let _ = p_slot.borrow().expect("p").try_get();
                                let _ = c_slot.borrow().expect("c").try_get();
                                let _ = a_slot.borrow().expect("a").try_get_once();
                                0
                            } else {
                                10
                            }
                        })
                    } else {
                        let a_slot = Rc::clone(&a_slot);
                        let p_slot = Rc::clone(&p_slot);
                        let c_slot = Rc::clone(&c_slot);
                        memo(move || {
                            if s_b.get() == 0 {
                                10
                            } else {
                                let a = a_slot.borrow().expect("a").try_get_once().unwrap_or(-1);
                                if a == -1 {
                                    let _ = c_slot.borrow().expect("c").try_get();
                                    p_slot.borrow().expect("p").try_get().unwrap_or(0)
                                } else {
                                    10
                                }
                            }
                        })
                    };
                    let m_p = {
                        let b_slot = Rc::clone(&b_slot);
                        memo(move || {
                            let _ = b_slot.borrow().expect("b").get();
                            if s_p.get() {
                                panic!("ordinary poison p")
                            } else {
                                5
                            }
                        })
                    };
                    let m_c = {
                        let b_slot = Rc::clone(&b_slot);
                        memo(move || b_slot.borrow().expect("b").get() + 20)
                    };
                    *a_slot.borrow_mut() = Some(m_a);
                    *b_slot.borrow_mut() = Some(m_b);
                    *p_slot.borrow_mut() = Some(m_p);
                    *c_slot.borrow_mut() = Some(m_c);
                    let txt = memo(move || {
                        format!(
                            "a={:?},p={:?},c={:?}",
                            m_a.try_get(),
                            m_p.try_get(),
                            m_c.try_get()
                        )
                    });
                    let out = Rc::clone(&taint_probe);
                    view! {
                        <view>
                            <text>{txt}</text>
                            <button aria:label="poison-p" on:click={move || s_p.set(true)}>"PoisonP"</button>
                            <button aria:label="close" on:click={move || {
                                s_a.set(true);
                                s_b.set(1);
                            }}>"Close"</button>
                            <button aria:label="probe" on:click={move || {
                                *out.borrow_mut() = Some((
                                    Ok(m_p.get()),
                                    m_p.try_get_once(),
                                    m_c.try_get_once(),
                                ));
                            }}>"Probe"</button>
                        </view>
                    }
                }
            })
            .expect("mount transient taint rollback");

        taint_app.click_label("poison-p").expect("poison p");
        taint_app
            .click_label("close")
            .expect("close transient taint");
        taint_app
            .click_label("probe")
            .expect("probe after rollback");
        assert_eq!(
            *taint_probe.borrow(),
            Some((Ok(5), Err(ReadFault::ComputedPanicked), Ok(30))),
            "read_p_before_untracked={read_p_before_untracked}: transient frame rollback must restore m_p to ordinary poison and recover m_c"
        );
        assert!(
            taint_app
                .texts()
                .iter()
                .any(|t| t == "a=Ok(0),p=Err(ComputedPanicked),c=Ok(30)"),
            "read_p_before_untracked={read_p_before_untracked}: expected a=Ok(0),p=Err(ComputedPanicked),c=Ok(30), got {:?}",
            taint_app.texts()
        );
    }

    // 4. 已受污染父帧沿兜底分支进入跟踪子帧 `m_c` 时，`m_c` 命中 `m_a`（直接或经毒化 `m_p`）
    //    也须把 `m_c` 标为瞬态并跳过持久化，不能让 `m_p` 被推成 `GraphCycle` 或 `m_c` 锁死兜底值。
    type ChildTaintProbe = Rc<RefCell<Option<(Result<i32, ReadFault>, Result<i32, ReadFault>)>>>;
    let child_taint_probe: ChildTaintProbe = Rc::new(RefCell::new(None));
    let mut child_taint_app = Runtime::with_clock(FakeClock::new());
    child_taint_app
        .mount({
            let child_taint_probe = Rc::clone(&child_taint_probe);
            move || {
                let s_a = signal(false);
                let s_b = signal(0_u8);
                let s_p = signal(false);
                let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let c_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let p_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));

                let m_a = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        if s_a.get() {
                            let _ = b_slot.borrow().expect("b").try_get_once();
                        }
                        0
                    })
                };
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    let c_slot = Rc::clone(&c_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            // 先命中 `m_a`（跨未追踪边界使 `m_b` 标为瞬态），再沿兜底分支调 `m_c`。
                            match a_slot.borrow().expect("a").try_get() {
                                Ok(v) => v + 10,
                                Err(_) => c_slot.borrow().expect("c").try_get().unwrap_or(0),
                            }
                        }
                    })
                };
                let m_p = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        let _ = b_slot.borrow().expect("b").get();
                        if s_p.get() {
                            panic!("ordinary poison p child")
                        } else {
                            5
                        }
                    })
                };
                let m_c = {
                    let b_slot = Rc::clone(&b_slot);
                    let p_slot = Rc::clone(&p_slot);
                    memo(move || {
                        let _ = s_b.get();
                        let p = match p_slot.borrow().expect("p").try_get() {
                            Ok(v) => v,
                            Err(ReadFault::ComputedPanicked) => 5,
                            Err(_) => -1,
                        };
                        let b = b_slot.borrow().expect("b").try_get().unwrap_or(-2);
                        p + b
                    })
                };
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);
                *c_slot.borrow_mut() = Some(m_c);
                *p_slot.borrow_mut() = Some(m_p);
                let txt = memo(move || {
                    format!(
                        "a={:?},b={:?},c={:?},p={:?}",
                        m_a.try_get(),
                        m_b.try_get(),
                        m_c.try_get(),
                        m_p.try_get()
                    )
                });
                let out = Rc::clone(&child_taint_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="poison-p" on:click={move || s_p.set(true)}>"PoisonP"</button>
                        <button aria:label="trigger" on:click={move || {
                            s_a.set(true);
                            s_b.set(1);
                        }}>"Trigger"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((m_p.try_get_once(), m_c.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount tainted child rollback");
    child_taint_app.click_label("poison-p").expect("poison p");
    child_taint_app
        .click_label("trigger")
        .expect("trigger tainted child");
    child_taint_app
        .click_label("probe")
        .expect("probe tainted child");
    assert_eq!(
        *child_taint_probe.borrow(),
        Some((Err(ReadFault::ComputedPanicked), Ok(15))),
        "tracked child invoked from already-tainted parent must remain transient and keep m_p at ordinary poison"
    );

    // 5. 捕获 `GraphCycle` 后提交干净兜底值的同伴：
    //    (A) 外层瞬态帧回滚且 `m_b` 重算值不变（10 == 10）时，`m_c` 仍须从兜底 999 恢复到 10；
    //    (B) 纯追踪环断环且断环方重算值不变（10 == 10）时，捕获 `GraphCycle` 的同伴同样须恢复。
    let mut caught_transient_app = Runtime::with_clock(FakeClock::new());
    caught_transient_app
        .mount(move || {
            let s_a = signal(false);
            let s_b = signal(0_u8);
            let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let c_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));

            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    if s_a.get() {
                        let _ = b_slot.borrow().expect("b").try_get_once();
                    }
                    0
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                let c_slot = Rc::clone(&c_slot);
                let step = Rc::new(Cell::new(0_u8));
                memo(move || {
                    if s_b.get() == 0 {
                        10
                    } else if step.get() == 0 {
                        step.set(1);
                        // 瞬态首算先调 `m_c`（`m_c` 命中 `m_b` 并捕获 `GraphCycle` 提交 999），
                        // 再命中 `m_a` 转为瞬态退出（不提交对 `m_c` 的依赖边）；
                        // `m_a` 结算后 `m_b` 重算回 10（与原缓存相等），仅靠瞬态回滚唤醒 `m_c`。
                        let _ = c_slot.borrow().expect("c").try_get();
                        let _ = a_slot.borrow().expect("a").try_get();
                        0
                    } else {
                        10
                    }
                })
            };
            let m_c = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || b_slot.borrow().expect("b").try_get().unwrap_or(999))
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);
            *c_slot.borrow_mut() = Some(m_c);
            let txt = memo(move || format!("a={},b={},c={}", m_a.get(), m_b.get(), m_c.get()));
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="trigger" on:click={move || {
                        s_a.set(true);
                        s_b.set(1);
                    }}>"Trigger"</button>
                </view>
            }
        })
        .expect("mount caught transient rollback");
    assert!(
        caught_transient_app
            .texts()
            .iter()
            .any(|t| t == "a=0,b=10,c=10")
    );
    caught_transient_app
        .click_label("trigger")
        .expect("trigger caught transient");
    assert!(
        caught_transient_app
            .texts()
            .iter()
            .any(|t| t == "a=0,b=10,c=10"),
        "caught-cycle peer m_c must wake from fallback 999 after m_b transient rollback even when m_b stays 10; got {:?}",
        caught_transient_app.texts()
    );

    let mut caught_break_app = Runtime::with_clock(FakeClock::new());
    caught_break_app
        .mount(move || {
            let gate = signal(false);
            let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));

            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    if gate.get() {
                        let _ = b_slot.borrow().expect("b").try_get();
                    }
                    10
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || a_slot.borrow().expect("a").try_get().unwrap_or(999))
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);
            let txt = memo(move || format!("a={:?},b={:?}", m_a.try_get(), m_b.try_get()));
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || gate.set(true)}>"Close"</button>
                    <button aria:label="open" on:click={move || gate.set(false)}>"Open"</button>
                </view>
            }
        })
        .expect("mount caught tracked break");
    assert!(
        caught_break_app
            .texts()
            .iter()
            .any(|t| t == "a=Ok(10),b=Ok(10)")
    );
    caught_break_app
        .click_label("close")
        .expect("close caught cycle");
    assert!(
        caught_break_app
            .texts()
            .iter()
            .any(|t| t == "a=Err(GraphCycle),b=Err(GraphCycle)"),
        "atomic SCC must settle both cycle peers to GraphCycle, got {:?}",
        caught_break_app.texts()
    );
    caught_break_app
        .click_label("open")
        .expect("break caught cycle");
    assert!(
        caught_break_app
            .texts()
            .iter()
            .any(|t| t == "a=Ok(10),b=Ok(10)"),
        "caught-cycle peer m_b must recover back to Ok(10) even when cycle-breaker m_a stays 10; got {:?}",
        caught_break_app.texts()
    );
}

#[test]
fn clean_caught_cycle_value_change_converges_without_freezing_key_selector_and_recovers_on_break() {
    for reverse_ids in [false, true] {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount(move || {
            let gate = signal(false);
            let val = signal(20_i32);
            let choice = signal("a");
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));

            let make_a = {
                let b_slot = Rc::clone(&b_slot);
                move || {
                    memo(move || {
                        if gate.get() {
                            let _ = b_slot.borrow().expect("b").try_get();
                            val.get()
                        } else {
                            10
                        }
                    })
                }
            };
            let make_b = {
                let a_slot = Rc::clone(&a_slot);
                move || {
                    memo(move || {
                        let _ = gate.get();
                        a_slot.borrow().expect("a").try_get().unwrap_or(999)
                    })
                }
            };

            let (m_a, m_b) = if reverse_ids {
                let m_b = make_b();
                let m_a = make_a();
                (m_a, m_b)
            } else {
                let m_a = make_a();
                let m_b = make_b();
                (m_a, m_b)
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);

            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_b = sel.watch("b");
            let is_c = sel.watch("c");
            let txt = memo(move || {
                format!(
                    "a={:?},b={:?},is_b={},is_c={}",
                    m_a.try_get(),
                    m_b.try_get(),
                    is_b.get(),
                    is_c.get()
                )
            });

            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || {
                        gate.set(true);
                        choice.set("b");
                    }}>"Close"</button>
                    <button aria:label="bump" on:click={move || {
                        val.set(30);
                        choice.set("c");
                    }}>"Bump"</button>
                    <button aria:label="open" on:click={move || {
                        gate.set(false);
                        choice.set("a");
                    }}>"Open"</button>
                </view>
            }
        })
        .expect("mount clean caught-cycle value change");

        assert!(
            app.texts()
                .iter()
                .any(|t| t == "a=Ok(10),b=Ok(10),is_b=false,is_c=false")
        );

        let r1 = app.click_label("close").expect("close caught cycle");
        assert!(
            r1.errors().is_empty(),
            "reverse_ids={reverse_ids}: close must not emit spurious errors: {:?}",
            r1.errors()
        );
        // 原子 SCC 结算保证正反 ID 顺序结果 100% 完全一致（ID-order confluence）。
        assert!(
            app.texts()
                .iter()
                .any(|t| t == "a=Err(GraphCycle),b=Err(GraphCycle),is_b=true,is_c=false"),
            "reverse_ids={reverse_ids}: expected atomic GraphCycle with is_b=true, got {:?}",
            app.texts()
        );

        let r2 = app
            .click_label("bump")
            .expect("bump value while caught cycle closed");
        assert!(
            r2.errors().is_empty(),
            "reverse_ids={reverse_ids}: bump while closed must not emit spurious errors: {:?}",
            r2.errors()
        );
        assert!(
            app.texts()
                .iter()
                .any(|t| t == "a=Err(GraphCycle),b=Err(GraphCycle),is_b=false,is_c=true"),
            "reverse_ids={reverse_ids}: expected stable atomic GraphCycle with is_c=true, got {:?}",
            app.texts()
        );

        let r3 = app.click_label("open").expect("open caught cycle");
        assert!(
            r3.errors().is_empty(),
            "reverse_ids={reverse_ids}: open must converge cleanly: {:?}",
            r3.errors()
        );
        assert!(
            app.texts()
                .iter()
                .any(|t| t == "a=Ok(10),b=Ok(10),is_b=false,is_c=false"),
            "reverse_ids={reverse_ids}: expected full recovery a=Ok(10),b=Ok(10), got {:?}",
            app.texts()
        );
    }

    // 额外覆盖低 ID 无环下游 `m_d` 先于捕获环求值：环路收敛唤醒 `m_d` 时不得误报 GraphCycle 或冻结选择器。
    let mut low_id_downstream = Runtime::with_clock(FakeClock::new());
    low_id_downstream
        .mount(move || {
            let s_d = signal(0_i32);
            let s_a = signal(0_u8);
            let s_b = signal(0_u8);
            let choice = signal("a");
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));

            let m_d = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || s_d.get() + a_slot.borrow().expect("a").try_get().unwrap_or(0))
            };
            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    let _ = s_a.get();
                    b_slot.borrow().expect("b").get() + 1
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || {
                    if s_b.get() == 0 {
                        10
                    } else {
                        a_slot.borrow().expect("a").try_get().unwrap_or(99)
                    }
                })
            };
            *a_slot.borrow_mut() = Some(m_a);
            *b_slot.borrow_mut() = Some(m_b);

            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_b = sel.watch("b");
            let txt =
                memo(move || format!("d={},b={:?},sel={}", m_d.get(), m_b.try_get(), is_b.get()));
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="close" on:click={move || {
                        s_d.set(1);
                        s_a.set(1);
                        s_b.set(1);
                        choice.set("b");
                    }}>"Close"</button>
                </view>
            }
        })
        .expect("mount low-id acyclic downstream");
    assert!(
        low_id_downstream
            .texts()
            .iter()
            .any(|t| t == "d=11,b=Ok(10),sel=false")
    );
    let r = low_id_downstream
        .click_label("close")
        .expect("close with low-id acyclic downstream");
    assert!(r.errors().is_empty(), "errors: {:?}", r.errors());
    assert!(
        low_id_downstream
            .texts()
            .iter()
            .any(|t| t == "d=1,b=Err(GraphCycle),sel=true"),
        "low-id acyclic downstream m_d must re-settle to 1 and KeySelector must flip to true: {:?}",
        low_id_downstream.texts()
    );
}

#[test]
fn tainted_parent_tracked_child_with_nested_try_get_once_stays_transient_for_direct_poisoned_and_clean_hits()
 {
    #[derive(Clone, Copy)]
    enum HitKind {
        Direct,
        PoisonedBridge,
        CleanBridge,
    }

    for kind in [
        HitKind::Direct,
        HitKind::PoisonedBridge,
        HitKind::CleanBridge,
    ] {
        let probe: PairProbe = Rc::new(RefCell::new(None));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let probe = Rc::clone(&probe);
            move || {
                let s_a = signal(false);
                let s_b = signal(0_u8);
                let s_p = signal(false);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let b_slot: MemoSlot = Rc::new(RefCell::new(None));
                let c_slot: MemoSlot = Rc::new(RefCell::new(None));
                let d_slot: MemoSlot = Rc::new(RefCell::new(None));
                let bridge_slot: MemoSlot = Rc::new(RefCell::new(None));

                let m_a = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        if s_a.get() {
                            let _ = b_slot.borrow().expect("b").try_get_once();
                        }
                        0
                    })
                };
                let m_b = {
                    let a_slot = Rc::clone(&a_slot);
                    let c_slot = Rc::clone(&c_slot);
                    memo(move || {
                        if s_b.get() == 0 {
                            10
                        } else {
                            match a_slot.borrow().expect("a").try_get() {
                                Ok(v) => v + 10,
                                Err(_) => c_slot.borrow().expect("c").try_get().unwrap_or(0),
                            }
                        }
                    })
                };
                let m_c = {
                    let d_slot = Rc::clone(&d_slot);
                    memo(move || {
                        let _ = s_b.get();
                        d_slot.borrow().expect("d").try_get_once().unwrap_or(-99) + 1
                    })
                };
                let m_bridge = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        let v = b_slot.borrow().expect("b").get();
                        if matches!(kind, HitKind::PoisonedBridge) && s_p.get() {
                            panic!("ordinary poisoned bridge")
                        } else {
                            v
                        }
                    })
                };
                let m_d = {
                    let b_slot = Rc::clone(&b_slot);
                    let bridge_slot = Rc::clone(&bridge_slot);
                    memo(move || {
                        let _ = s_b.get();
                        let base = match kind {
                            HitKind::Direct => {
                                b_slot.borrow().expect("b").try_get().unwrap_or(-100)
                            }
                            HitKind::PoisonedBridge | HitKind::CleanBridge => {
                                match bridge_slot.borrow().expect("bridge").try_get() {
                                    Ok(v) => v,
                                    Err(ReadFault::ComputedPanicked) => 10,
                                    Err(_) => -100,
                                }
                            }
                        };
                        base + 1
                    })
                };
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);
                *c_slot.borrow_mut() = Some(m_c);
                *d_slot.borrow_mut() = Some(m_d);
                *bridge_slot.borrow_mut() = Some(m_bridge);

                let txt = memo(move || {
                    format!(
                        "a={},b={},c={},d={}",
                        m_a.get(),
                        m_b.get(),
                        m_c.get(),
                        m_d.get()
                    )
                });
                let out = Rc::clone(&probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="poison" on:click={move || s_p.set(true)}>"Poison"</button>
                        <button aria:label="trigger" on:click={move || {
                            s_a.set(true);
                            s_b.set(1);
                        }}>"Trigger"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((m_c.try_get_once(), m_bridge.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount nested try_get_once under tainted parent");

        assert!(app.texts().iter().any(|t| t == "a=0,b=10,c=12,d=11"));
        if matches!(kind, HitKind::PoisonedBridge) {
            app.click_label("poison").expect("poison bridge");
        }
        let report = app
            .click_label("trigger")
            .expect("trigger nested untracked under tainted parent");
        assert!(report.errors().is_empty(), "errors: {:?}", report.errors());
        assert!(
            app.texts().iter().any(|t| t == "a=0,b=10,c=12,d=11"),
            "m_c must stay transient and converge to 12 rather than -98; got {:?}",
            app.texts()
        );
        app.click_label("probe").expect("probe m_c");
        let expected_bridge = if matches!(kind, HitKind::PoisonedBridge) {
            Err(ReadFault::ComputedPanicked)
        } else {
            Ok(10)
        };
        assert_eq!(*probe.borrow(), Some((Ok(12), expected_bridge)));
    }
}

#[test]
fn low_id_acyclic_downstream_revisits_cleanly_when_caught_cycle_resolves_mid_wave() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let step = Rc::new(Cell::new(false));
        let s_d = signal(0_i32);
        let s_b = signal(0_u8);
        let choice = signal("a");
        let a_slot: MemoSlot = Rc::new(RefCell::new(None));
        let b_slot: MemoSlot = Rc::new(RefCell::new(None));

        let m_d = {
            let a_slot = Rc::clone(&a_slot);
            memo(move || s_d.get() + a_slot.borrow().expect("a").try_get().unwrap_or(0))
        };
        let m_a = {
            let b_slot = Rc::clone(&b_slot);
            let step = Rc::clone(&step);
            memo(move || {
                if s_b.get() == 0 {
                    b_slot.borrow().expect("b").get() + 1
                } else if step.get() {
                    5
                } else {
                    step.set(true);
                    b_slot.borrow().expect("b").get() + 1
                }
            })
        };
        let m_b = {
            let a_slot = Rc::clone(&a_slot);
            memo(move || {
                if s_b.get() == 0 {
                    10
                } else {
                    a_slot.borrow().expect("a").try_get().unwrap_or(99)
                }
            })
        };
        *a_slot.borrow_mut() = Some(m_a);
        *b_slot.borrow_mut() = Some(m_b);

        let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
        let is_b = sel.watch("b");
        let txt = memo(move || format!("d={},b={:?},sel={}", m_d.get(), m_b.try_get(), is_b.get()));
        view! {
            <view>
                <text>{txt}</text>
                <button aria:label="go" on:click={move || {
                    s_d.set(1);
                    s_b.set(1);
                    choice.set("b");
                }}>"Go"</button>
                <button aria:label="heal" on:click={move || s_b.set(2)}>"Heal"</button>
            </view>
        }
    })
    .expect("mount mid-wave resolving cycle");

    assert!(app.texts().iter().any(|t| t == "d=11,b=Ok(10),sel=false"));
    let report = app.click_label("go").expect("atomic cycle detection click");
    assert!(
        report.errors().is_empty(),
        "atomic SCC cycle detection must not leak turn errors: {:?}",
        report.errors()
    );
    assert!(
        app.texts()
            .iter()
            .any(|t| t == "d=1,b=Err(GraphCycle),sel=true"),
        "expected d=1,b=Err(GraphCycle),sel=true, got {:?}",
        app.texts()
    );
    let heal_report = app.click_label("heal").expect("follow-up recovery click");
    assert!(heal_report.errors().is_empty());
    assert!(
        app.texts().iter().any(|t| t == "d=6,b=Ok(5),sel=true"),
        "expected d=6,b=Ok(5),sel=true after recovery, got {:?}",
        app.texts()
    );
}

#[test]
fn low_id_acyclic_wrappers_over_oscillating_caught_cycle_converge_without_freezing_key_selector() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let gate = signal(false);
        let choice = signal("a");
        let unrelated = signal(0_i32);
        let a_slot: MemoSlot = Rc::new(RefCell::new(None));
        let b_slot: MemoSlot = Rc::new(RefCell::new(None));

        let m_x = {
            let a_slot = Rc::clone(&a_slot);
            memo(move || {
                if gate.get() {
                    a_slot.borrow().expect("a").try_get()
                } else {
                    Ok(0)
                }
            })
        };
        let m_y = {
            let b_slot = Rc::clone(&b_slot);
            memo(move || {
                if gate.get() {
                    b_slot.borrow().expect("b").try_get()
                } else {
                    Ok(0)
                }
            })
        };
        let m_a = {
            let b_slot = Rc::clone(&b_slot);
            memo(move || {
                if gate.get() {
                    b_slot.borrow().expect("b").try_get().unwrap_or(0) + 1
                } else {
                    10
                }
            })
        };
        let m_b = {
            let a_slot = Rc::clone(&a_slot);
            memo(move || {
                if gate.get() {
                    a_slot.borrow().expect("a").try_get().unwrap_or(999)
                } else {
                    10
                }
            })
        };
        *a_slot.borrow_mut() = Some(m_a);
        *b_slot.borrow_mut() = Some(m_b);

        let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
        let is_b = sel.watch("b");
        let is_c = sel.watch("c");
        let txt = memo(move || {
            format!(
                "x={:?},y={:?},b={},c={},u={}",
                m_x.get(),
                m_y.get(),
                is_b.get(),
                is_c.get(),
                unrelated.get()
            )
        });
        view! {
            <view>
                <text>{txt}</text>
                <button aria:label="close" on:click={move || {
                    gate.set(true);
                    choice.set("b");
                }}>"Close"</button>
                <button aria:label="other" on:click={move || {
                    choice.set("c");
                    unrelated.set(1);
                }}>"Other"</button>
                <button aria:label="open" on:click={move || {
                    gate.set(false);
                    choice.set("a");
                }}>"Open"</button>
            </view>
        }
    })
    .expect("mount low-id wrappers over oscillating caught cycle");

    assert!(
        app.texts()
            .iter()
            .any(|t| t == "x=Ok(0),y=Ok(0),b=false,c=false,u=0")
    );
    let r1 = app.click_label("close").expect("close oscillating cycle");
    assert!(
        r1.errors().is_empty(),
        "atomic SCC settlement must prevent ping-pong abort: {:?}",
        r1.errors()
    );
    assert!(
        app.texts()
            .iter()
            .any(|t| t == "x=Err(GraphCycle),y=Err(GraphCycle),b=true,c=false,u=0"),
        "expected atomic GraphCycle with b=true, got {:?}",
        app.texts()
    );

    let r2 = app.click_label("other").expect("follow-up selector turn");
    assert!(
        r2.errors().is_empty(),
        "subsequent turn must not see leftover dirty ping-pong: {:?}",
        r2.errors()
    );
    assert!(
        app.texts()
            .iter()
            .any(|t| t == "x=Err(GraphCycle),y=Err(GraphCycle),b=false,c=true,u=1"),
        "expected stable GraphCycle with c=true,u=1, got {:?}",
        app.texts()
    );

    let r3 = app.click_label("open").expect("open oscillating cycle");
    assert!(r3.errors().is_empty(), "open errors: {:?}", r3.errors());
    assert!(
        app.texts()
            .iter()
            .any(|t| t == "x=Ok(0),y=Ok(0),b=false,c=false,u=1"),
        "expected clean recovery after breaking cycle: {:?}",
        app.texts()
    );
}

#[test]
fn cycle_abort_wakes_settled_clean_dependents_fail_closed_and_propagates_through_catching_bridge() {
    #[derive(Clone, Copy)]
    enum DependentMode {
        StrictFailClosed,
        CatchingFallback,
        TwoHopCatchingBridge,
    }

    for mode in [
        DependentMode::StrictFailClosed,
        DependentMode::CatchingFallback,
        DependentMode::TwoHopCatchingBridge,
    ] {
        let probe: PairProbe = Rc::new(RefCell::new(None));
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount({
            let probe = Rc::clone(&probe);
            move || {
                let gate = signal(false);
                let d_slot: MemoSlot = Rc::new(RefCell::new(None));
                let c_slot: MemoSlot = Rc::new(RefCell::new(None));
                let p_slot: MemoSlot = Rc::new(RefCell::new(None));
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let b_slot: MemoSlot = Rc::new(RefCell::new(None));

                // 在 TwoHopCatchingBridge 下由 m_d -> m_c -> m_b -> m_p -> m_d 构成二跳干净链，
                // 其余模式下由 m_c -> m_b -> m_p -> m_c 构成单跳依赖。
                let m_d = {
                    let c_slot = Rc::clone(&c_slot);
                    memo(move || {
                        if gate.get() {
                            c_slot.borrow().expect("c").get()
                        } else {
                            10
                        }
                    })
                };
                let m_c = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        if !gate.get() {
                            10
                        } else if matches!(mode, DependentMode::StrictFailClosed) {
                            b_slot.borrow().expect("b").get()
                        } else {
                            b_slot.borrow().expect("b").try_get().unwrap_or(555)
                        }
                    })
                };
                let m_p = {
                    let d_slot = Rc::clone(&d_slot);
                    let c_slot = Rc::clone(&c_slot);
                    memo(move || {
                        if gate.get() {
                            if matches!(mode, DependentMode::TwoHopCatchingBridge) {
                                let _ = d_slot.borrow().expect("d").try_get();
                            } else {
                                let _ = c_slot.borrow().expect("c").try_get();
                            }
                            panic!("p boom")
                        } else {
                            1
                        }
                    })
                };
                let m_a = {
                    let b_slot = Rc::clone(&b_slot);
                    memo(move || {
                        if gate.get() {
                            b_slot.borrow().expect("b").try_get().unwrap_or(999)
                        } else {
                            10
                        }
                    })
                };
                let m_b = {
                    let p_slot = Rc::clone(&p_slot);
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if gate.get() {
                            let _ = p_slot.borrow().expect("p").try_get();
                            a_slot.borrow().expect("a").get() + 1
                        } else {
                            10
                        }
                    })
                };
                *d_slot.borrow_mut() = Some(m_d);
                *c_slot.borrow_mut() = Some(m_c);
                *p_slot.borrow_mut() = Some(m_p);
                *a_slot.borrow_mut() = Some(m_a);
                *b_slot.borrow_mut() = Some(m_b);

                let txt = memo(move || {
                    if matches!(mode, DependentMode::TwoHopCatchingBridge) {
                        format!("d={:?},c={:?},b={:?}", m_d.try_get(), m_c.try_get(), m_b.try_get())
                    } else {
                        format!("c={:?},b={:?}", m_c.try_get(), m_b.try_get())
                    }
                });
                let out = Rc::clone(&probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="close" on:click={move || gate.set(true)}>"Close"</button>
                        <button aria:label="probe" on:click={move || {
                            let first = if matches!(mode, DependentMode::TwoHopCatchingBridge) {
                                m_d.try_get_once()
                            } else {
                                m_c.try_get_once()
                            };
                            *out.borrow_mut() = Some((first, m_b.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount cycle abort clean dependent wake");

        let close_report = app.click_label("close").expect("close cycle abort");
        assert!(
            close_report.errors().is_empty(),
            "cycle abort turn should not leak settle errors: {:?}",
            close_report.errors()
        );
        app.click_label("probe").expect("probe after cycle abort");
        match mode {
            DependentMode::StrictFailClosed => {
                assert_eq!(
                    *probe.borrow(),
                    Some((Err(ReadFault::GraphCycle), Err(ReadFault::GraphCycle))),
                    "strict dependent m_c must fail closed with GraphCycle, not stay stale at 1000"
                );
                assert!(
                    app.texts()
                        .iter()
                        .any(|t| t == "c=Err(GraphCycle),b=Err(GraphCycle)"),
                    "got {:?}",
                    app.texts()
                );
            }
            DependentMode::CatchingFallback => {
                // `m_c -> m_b -> m_p -> m_c` 构成 3 节点强连通环，原子 SCC 结算使环内所有节点统一为 GraphCycle。
                assert_eq!(
                    *probe.borrow(),
                    Some((Err(ReadFault::GraphCycle), Err(ReadFault::GraphCycle))),
                    "in-cycle catching member m_c must atomically settle to GraphCycle"
                );
                assert!(
                    app.texts()
                        .iter()
                        .any(|t| t == "c=Err(GraphCycle),b=Err(GraphCycle)"),
                    "got {:?}",
                    app.texts()
                );
            }
            DependentMode::TwoHopCatchingBridge => {
                // `m_d -> m_c -> m_b -> m_p -> m_d` 构成 4 节点强连通环，原子 SCC 统一为 GraphCycle。
                assert_eq!(
                    *probe.borrow(),
                    Some((Err(ReadFault::GraphCycle), Err(ReadFault::GraphCycle))),
                    "4-node SCC member m_d must atomically settle to GraphCycle"
                );
                assert!(
                    app.texts()
                        .iter()
                        .any(|t| t == "d=Err(GraphCycle),c=Err(GraphCycle),b=Err(GraphCycle)"),
                    "got {:?}",
                    app.texts()
                );
            }
        }
    }
}

#[test]
fn acyclic_mid_wave_panic_before_read_recovery_and_stale_wave_cycle_roots_cleanup_never_spurious_cycle()
 {
    // 1. 100% 无环图：低 ID 下游 `m_low` 先读 `m_x`（`m_x` 首算 panic-before-read 保留旧依赖 `m_src`），
    //    随后 `m_src` 结算唤醒 `m_x` 恢复并再次唤醒 `m_low`；`enter_wave_memo` 不得误报 GraphCycle 或冻结 KeySelector。
    let mut acyclic_app = Runtime::with_clock(FakeClock::new());
    acyclic_app
        .mount(move || {
            let gate = signal(false);
            let choice = signal("a");
            let fail_once = Rc::new(Cell::new(false));
            let x_slot: MemoSlot = Rc::new(RefCell::new(None));

            let m_low = {
                let x_slot = Rc::clone(&x_slot);
                memo(move || {
                    let _ = gate.get();
                    x_slot.borrow().expect("x").try_get().unwrap_or(999)
                })
            };
            let m_src = memo(move || if gate.get() { 42 } else { 0 });
            let m_x = {
                let fail_once = Rc::clone(&fail_once);
                memo(move || {
                    if fail_once.replace(false) {
                        panic!("boom before read");
                    }
                    m_src.get() + 10
                })
            };
            *x_slot.borrow_mut() = Some(m_x);

            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_b = sel.watch("b");
            let txt = memo(move || format!("low={},sel={}", m_low.get(), is_b.get()));
            let fail_click = Rc::clone(&fail_once);
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="go" on:click={move || {
                        fail_click.set(true);
                        gate.set(true);
                        choice.set("b");
                    }}>"Go"</button>
                </view>
            }
        })
        .expect("mount acyclic mid-wave panic recovery");
    assert!(acyclic_app.texts().iter().any(|t| t == "low=10,sel=false"));
    let r_acyclic = acyclic_app
        .click_label("go")
        .expect("acyclic mid-wave recovery click");
    assert!(
        r_acyclic.errors().is_empty(),
        "100% acyclic mid-wave panic-before-read recovery must not emit GraphCycle: {:?}",
        r_acyclic.errors()
    );
    assert!(
        acyclic_app.texts().iter().any(|t| t == "low=999,sel=true"),
        "glitch-free Verify settles m_src before running m_x once (panics -> low=999, sel=true), got {:?}",
        acyclic_app.texts()
    );

    // 2. 混合 try_get_once + 追踪环路在同一 turn 内原子收敛且不冻结 KeySelector。
    let mut transient_root_app = Runtime::with_clock(FakeClock::new());
    transient_root_app
        .mount(move || {
            let gate = signal(false);
            let choice = signal("a");
            let a_slot: MemoSlot = Rc::new(RefCell::new(None));
            let m_slot: MemoSlot = Rc::new(RefCell::new(None));
            let b_slot: MemoSlot = Rc::new(RefCell::new(None));

            let m_a = {
                let b_slot = Rc::clone(&b_slot);
                memo(move || {
                    if gate.get() {
                        b_slot.borrow().expect("b").try_get().unwrap_or(0) + 1
                    } else {
                        10
                    }
                })
            };
            let m_m = {
                let a_slot = Rc::clone(&a_slot);
                memo(move || {
                    if gate.get() {
                        a_slot
                            .borrow()
                            .expect("a")
                            .try_get_once()
                            .unwrap_or_else(|_| a_slot.borrow().expect("a").try_get().unwrap_or(0))
                    } else {
                        10
                    }
                })
            };
            let m_b = {
                let a_slot = Rc::clone(&a_slot);
                let m_slot = Rc::clone(&m_slot);
                memo(move || {
                    if gate.get() {
                        a_slot.borrow().expect("a").try_get().unwrap_or(999)
                            + m_slot.borrow().expect("m").try_get().unwrap_or(0)
                    } else {
                        10
                    }
                })
            };
            *a_slot.borrow_mut() = Some(m_a);
            *m_slot.borrow_mut() = Some(m_m);
            *b_slot.borrow_mut() = Some(m_b);

            let sel = zenui_runtime::key_selector(memo(move || Some(choice.get())));
            let is_b = sel.watch("b");
            let txt = memo(move || {
                format!(
                    "a={:?},m={:?},b={:?},sel={}",
                    m_a.try_get(),
                    m_m.try_get(),
                    m_b.try_get(),
                    is_b.get()
                )
            });
            view! {
                <view>
                    <text>{txt}</text>
                    <button aria:label="go" on:click={move || {
                        gate.set(true);
                        choice.set("b");
                    }}>"Go"</button>
                </view>
            }
        })
        .expect("mount stale wave_cycle_roots transient rollback");
    assert!(
        transient_root_app
            .texts()
            .iter()
            .any(|t| t == "a=Ok(10),m=Ok(10),b=Ok(10),sel=false")
    );
    let r_transient = transient_root_app
        .click_label("go")
        .expect("transient rollback on prior wave_cycle_root");
    assert!(
        r_transient.errors().is_empty(),
        "mixed untracked/tracked cycle must settle cleanly without turn errors: {:?}",
        r_transient.errors()
    );
    assert!(
        transient_root_app
            .texts()
            .iter()
            .any(|t| t.ends_with(",sel=true")),
        "KeySelector must flip to sel=true without freezing, got {:?}",
        transient_root_app.texts()
    );

    // 3. 动态切换进入新严格环 `m_d -> m_a -> m_d`：两个成员均须原子结算为 `Err(GraphCycle)`。
    let strict_probe: PairProbe = Rc::new(RefCell::new(None));
    let mut switched_strict_app = Runtime::with_clock(FakeClock::new());
    switched_strict_app
        .mount({
            let strict_probe = Rc::clone(&strict_probe);
            move || {
                let gate = signal(false);
                let a_slot: MemoSlot = Rc::new(RefCell::new(None));
                let d_slot: MemoSlot = Rc::new(RefCell::new(None));

                let m_a = {
                    let d_slot = Rc::clone(&d_slot);
                    memo(move || {
                        if gate.get() {
                            d_slot.borrow().expect("d").try_get().unwrap_or(777)
                        } else {
                            10
                        }
                    })
                };
                let m_d = {
                    let a_slot = Rc::clone(&a_slot);
                    memo(move || {
                        if gate.get() {
                            a_slot.borrow().expect("a").get() + 1
                        } else {
                            5
                        }
                    })
                };
                *a_slot.borrow_mut() = Some(m_a);
                *d_slot.borrow_mut() = Some(m_d);

                let txt = memo(move || format!("d={:?},a={:?}", m_d.try_get(), m_a.try_get()));
                let out = Rc::clone(&strict_probe);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="go" on:click={move || gate.set(true)}>"Go"</button>
                        <button aria:label="probe" on:click={move || {
                            *out.borrow_mut() = Some((m_d.try_get_once(), m_a.try_get_once()));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount switched strict cycle");
    let r_switch = switched_strict_app
        .click_label("go")
        .expect("switch to strict cycle");
    assert!(
        r_switch.errors().is_empty(),
        "switched strict cycle turn errors: {:?}",
        r_switch.errors()
    );
    switched_strict_app
        .click_label("probe")
        .expect("probe switched strict cycle");
    assert_eq!(
        *strict_probe.borrow(),
        Some((Err(ReadFault::GraphCycle), Err(ReadFault::GraphCycle))),
        "both members of strict cycle m_d <-> m_a must atomically settle to GraphCycle"
    );
    assert!(
        switched_strict_app
            .texts()
            .iter()
            .any(|t| t == "d=Err(GraphCycle),a=Err(GraphCycle)"),
        "expected d=Err(GraphCycle),a=Err(GraphCycle), got {:?}",
        switched_strict_app.texts()
    );
}

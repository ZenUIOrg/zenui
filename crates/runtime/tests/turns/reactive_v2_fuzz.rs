#![allow(unused_braces)]

//! Runtime 2.0 公共 SDK 契约、深链 $O(1)$ 栈深验证与 2,048 种子随机动态图双序合流模糊测试。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui_macro::view;

/// 确定性 Xorshift64 伪随机数生成器（零外部依赖）。
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A_1234_5678 | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

/// 计数克隆类型：用于静态断言 `Signal::with` / `try_with` 与 `Memo::with` / `try_with` 零深克隆。
struct CountedPayload {
    value: i32,
    clones: Rc<Cell<u32>>,
}

impl Clone for CountedPayload {
    fn clone(&self) -> Self {
        self.clones.set(self.clones.get() + 1);
        Self {
            value: self.value,
            clones: Rc::clone(&self.clones),
        }
    }
}

impl PartialEq for CountedPayload {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

#[test]
fn sdk_zero_copy_with_update_and_read_contract() {
    let clones = Rc::new(Cell::new(0_u32));
    let memo_runs = Rc::new(Cell::new(0_u32));
    let panic_flag = Rc::new(Cell::new(false));
    let forbidden_update_ran = Rc::new(Cell::new(false));
    let probe: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clones = Rc::clone(&clones);
        let memo_runs = Rc::clone(&memo_runs);
        let panic_flag = Rc::clone(&panic_flag);
        let forbidden_update_ran = Rc::clone(&forbidden_update_ran);
        let probe = Rc::clone(&probe);
        move || {
            let boxed_sig = signal(CountedPayload {
                value: 10,
                clones: Rc::clone(&clones),
            });
            let inline_sig = signal(1_i32);
            let vec_sig = signal(vec![1_i32, 2]);
            let show_branch = signal(true);
            let branch_sig_slot: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
            let branch_memo_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));

            // Setup 期禁止 `Signal::update`（不触发闭包且记录 fault，先用合法 memo 验证 `with` 零克隆）。
            let derived_payload = {
                let clones = Rc::clone(&clones);
                let panic_flag = Rc::clone(&panic_flag);
                let memo_runs = Rc::clone(&memo_runs);
                memo(move || {
                    memo_runs.set(memo_runs.get() + 1);
                    let base = boxed_sig.with(|p| p.value);
                    let extra = inline_sig.get();
                    if panic_flag.get() {
                        panic!("derived payload boom");
                    }
                    CountedPayload {
                        value: base + extra,
                        clones: Rc::clone(&clones),
                    }
                })
            };

            let summary = memo(move || {
                let len = vec_sig.try_with(Vec::len).unwrap_or(0);
                let val = derived_payload.with(|p| p.value);
                let strict_ok = derived_payload.try_with(|p| p.value).is_ok();
                format!("val={val},strict={strict_ok},len={len}")
            });

            // 验证 Read::is_static 与 `&self` 借用读无需 `.clone()`。
            let r_static = Read::Static(true);
            let r_once = Read::from(once(true));
            let r_dyn = Read::from(inline_sig);
            assert!(r_static.is_static());
            assert!(r_once.is_static());
            assert!(!r_dyn.is_static());
            assert_eq!(r_static.read_once(), Ok(true));
            assert_eq!(r_static.read_tracked(), Ok(true));
            assert_eq!(r_dyn.read_once(), Ok(1));
            assert_eq!(r_dyn.read_once(), Ok(1));

            let read_text = memo(move || format!("r={}", r_dyn.read_tracked().unwrap_or(-1)));

            let branch_sig_child = Rc::clone(&branch_sig_slot);
            let branch_memo_child = Rc::clone(&branch_memo_slot);
            let panic_flag_btn = Rc::clone(&panic_flag);
            let forbidden_btn = Rc::clone(&forbidden_update_ran);
            let probe_btn = Rc::clone(&probe);
            view! {
                <view>
                    <text>{summary}</text>
                    <text>{read_text}</text>
                    <Show
                        when={move || !show_branch.get()}
                        fallback={move || {
                            let s = signal(7_i32);
                            let m = memo(move || s.get() * 2);
                            *branch_sig_child.borrow_mut() = Some(s);
                            *branch_memo_child.borrow_mut() = Some(m);
                            view! { <text>"alive"</text> }
                        }}
                    >
                        <text>"hidden"</text>
                    </Show>
                    <button aria:label="read-with" on:click={move || {
                        let a = boxed_sig.with(|p| p.value);
                        let b = boxed_sig.try_with(|p| p.value).unwrap();
                        let c = derived_payload.with(|p| p.value);
                        let d = derived_payload.try_with(|p| p.value).unwrap();
                        probe_btn.borrow_mut().push(format!("with={a},{b},{c},{d}"));
                    }}>"ReadWith"</button>
                    <button aria:label="update-equal" on:click={move || {
                        inline_sig.update(|v| { *v += 0; });
                        vec_sig.update(|v| { if v.len() > 100 { v.pop(); } });
                    }}>"UpdateEqual"</button>
                    <button aria:label="update-change" on:click={move || {
                        inline_sig.update(|v| *v += 4);
                        vec_sig.update(|v| v.push(3));
                    }}>"UpdateChange"</button>
                    <button aria:label="update-panic" on:click={move || {
                        vec_sig.update(|v| {
                            v.push(999);
                            panic!("mid-update panic");
                        });
                    }}>"UpdatePanic"</button>
                    <button aria:label="update-reenter" on:click={move || {
                        vec_sig.update(|v| {
                            // ReadOnlyGuard 必须拦截内部嵌套 set 且不破坏外层 update。
                            inline_sig.set(999);
                            v.push(4);
                        });
                    }}>"UpdateReenter"</button>
                    <button aria:label="poison-memo" on:click={move || {
                        panic_flag_btn.set(true);
                        inline_sig.update(|v| *v += 1);
                    }}>"PoisonMemo"</button>
                    <button aria:label="hide-branch" on:click={move || show_branch.set(false)}>"Hide"</button>
                    <button aria:label="probe-disposed" on:click={move || {
                        let s = branch_sig_slot.borrow().expect("s");
                        let m = branch_memo_slot.borrow().expect("m");
                        assert_eq!(s.try_with(|v| *v), Err(ReadFault::Disposed));
                        assert_eq!(m.try_with(|v| *v), Err(ReadFault::Disposed));
                        s.update(|_| {
                            forbidden_btn.set(true);
                        });
                    }}>"ProbeDisposed"</button>
                </view>
            }
        }
    })
    .expect("mount sdk contract");

    assert!(app.texts().iter().any(|t| t == "val=11,strict=true,len=2"));
    assert!(app.texts().iter().any(|t| t == "r=1"));
    assert_eq!(
        clones.get(),
        0,
        "mount using Signal::with + Memo::with must perform zero T::clone calls"
    );

    app.click_label("read-with").expect("read-with");
    assert_eq!(
        probe.borrow().last().map(String::as_str),
        Some("with=10,10,11,11")
    );
    assert_eq!(
        clones.get(),
        0,
        "Signal::with/try_with and Memo::with/try_with must not clone Boxed values"
    );

    // 相等 update 不得推进树版本或重算下游 memo。
    let runs_before = memo_runs.get();
    let eq_rep = app.click_label("update-equal").expect("update-equal");
    assert!(eq_rep.errors().is_empty(), "{:?}", eq_rep.errors());
    assert!(
        !eq_rep.changed(),
        "equal Signal::update must report no change"
    );
    assert_eq!(
        memo_runs.get(),
        runs_before,
        "equal Signal::update must not invalidate downstream memos"
    );

    // 实际变更 update 正确更新下游。
    let ch_rep = app.click_label("update-change").expect("update-change");
    assert!(ch_rep.errors().is_empty(), "{:?}", ch_rep.errors());
    assert!(ch_rep.changed());
    assert!(app.texts().iter().any(|t| t == "val=15,strict=true,len=3"));
    assert!(app.texts().iter().any(|t| t == "r=5"));

    // update 闭包中途 panic 必须保持强异常安全（原 Vec 长度仍为 3，不损坏信号）。
    let panic_rep = app.click_label("update-panic").expect("update-panic");
    assert!(!panic_rep.errors().is_empty());
    assert!(
        app.texts().iter().any(|t| t == "val=15,strict=true,len=3"),
        "panicking Signal::update must preserve pre-update value: {:?}",
        app.texts()
    );

    // update 内部嵌套写入被 ReadOnlyGuard 拒绝并报告 turn Context 错误，
    // 外层 update 仍提交到信号，下一次干净刷新发布 len=4 且 inline_sig 维持 5。
    let reenter_rep = app.click_label("update-reenter").expect("update-reenter");
    assert!(!reenter_rep.errors().is_empty());
    app.refresh().expect("refresh after rejected nested set");
    assert!(
        app.texts().iter().any(|t| t == "val=15,strict=true,len=4"),
        "nested set inside Signal::update must be rejected while outer update commits: {:?}",
        app.texts()
    );
    assert!(app.texts().iter().any(|t| t == "r=5"));

    // 毒化后：Memo::with 借用最后值（15），Memo::try_with 严格返回 Err(ComputedPanicked)！
    app.click_label("poison-memo").expect("poison-memo");
    assert!(
        app.texts().iter().any(|t| t == "val=15,strict=false,len=4"),
        "Memo::with retains last_good while Memo::try_with returns Err on Panicked: {:?}",
        app.texts()
    );
    assert_eq!(clones.get(), 0, "still zero clones of CountedPayload");

    // 释放后：try_with 返回 Disposed，Signal::update 不执行闭包并记录 fault。
    app.click_label("hide-branch").expect("hide branch");
    let disp_rep = app.click_label("probe-disposed").expect("probe disposed");
    assert!(!disp_rep.errors().is_empty());
    assert!(
        !forbidden_update_ran.get(),
        "Signal::update on a disposed handle must reject before invoking closure"
    );
}

#[test]
fn deep_clean_and_check_chains_o1_stack_depth() {
    const CHECK_DEPTH: usize = 3_000;
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let src = signal(0_u64);
        let gate = memo(move || (src.get() / 1_000_000) as i64);
        let mut prev = gate;
        let _ = prev.try_get_once();
        for _ in 0..CHECK_DEPTH {
            let up = prev;
            prev = memo(move || up.get() + 1);
            // 自底向上预热避免首次计算递归 3,000 层闭包帧；随后 cutoff 触发 3,000 层迭代 Check Verify。
            let _ = prev.try_get_once();
        }
        let tail = prev;
        let display = memo(move || tail.get().to_string());
        view! {
            <view>
                <text>{display}</text>
                <button aria:label="cutoff" on:click={move || src.set(src.get() + 1)}>"Cutoff"</button>
            </view>
        }
    })
    .expect("mount 3000-deep chain");

    assert!(app.texts().iter().any(|t| t == "3000"));
    let recomputes_before = app.memo_recomputes();
    let bindings_before = app.binding_evaluations();
    let rep = app.click_label("cutoff").expect("cutoff bump");
    assert!(rep.errors().is_empty(), "{:?}", rep.errors());
    assert!(!rep.changed());
    assert_eq!(
        app.memo_recomputes() - recomputes_before,
        1,
        "3000-deep Check chain behind early-cutoff gate must recompute strictly 1 memo"
    );
    assert_eq!(
        app.binding_evaluations() - bindings_before,
        0,
        "early-cutoff gate must evaluate 0 bindings"
    );
    assert!(app.texts().iter().any(|t| t == "3000"));
}

#[derive(Clone, Copy)]
enum TrackedRule {
    Const(i32),
    Sig(usize),
    ReadTryCatch { target: usize, fallback: i32 },
    ReadStrictGet { target: usize },
    CombineTry { a: usize, b: usize },
    PanicAfterSig { sig: usize },
    PanicBeforeRead { sig: usize, target: usize },
    ReadBranchSig { fallback: i32 },
}

#[derive(Clone)]
struct TrackedGraphSpec {
    rules: [[TrackedRule; 4]; 6],
    mode_sig: [usize; 6],
}

fn gen_tracked_graph(rng: &mut Rng) -> TrackedGraphSpec {
    let mut rules = [[TrackedRule::Const(0); 4]; 6];
    let mut mode_sig = [0usize; 6];
    for i in 0..6 {
        mode_sig[i] = rng.below(4);
        for rule in &mut rules[i] {
            *rule = match rng.below(10) {
                0 => TrackedRule::Const((rng.below(17) as i32) - 4),
                1 => TrackedRule::Sig(rng.below(4)),
                2 | 3 => TrackedRule::ReadTryCatch {
                    target: rng.below(6),
                    fallback: (rng.below(9) as i32) - 2,
                },
                4 | 5 => TrackedRule::ReadStrictGet {
                    target: rng.below(6),
                },
                6 | 7 => TrackedRule::CombineTry {
                    a: rng.below(6),
                    b: rng.below(6),
                },
                8 => {
                    if rng.below(2) == 0 {
                        TrackedRule::PanicAfterSig { sig: rng.below(4) }
                    } else {
                        TrackedRule::PanicBeforeRead {
                            sig: rng.below(4),
                            target: rng.below(6),
                        }
                    }
                }
                _ => TrackedRule::ReadBranchSig {
                    fallback: (rng.below(5) as i32) + 100,
                },
            };
        }
    }
    TrackedGraphSpec { rules, mode_sig }
}

#[derive(Clone, Copy)]
enum FuzzEvent {
    SetSig(usize, u8),
    ToggleBranch(bool),
    ToggleChoice(u8),
}

type SettledSnapshot = (Vec<Result<i32, ReadFault>>, bool);

fn run_tracked_graph(
    spec: &TrackedGraphSpec,
    events: &[FuzzEvent],
    reverse_order: bool,
) -> Vec<SettledSnapshot> {
    let mut app = Runtime::with_clock(FakeClock::new());
    let pending_event: Rc<RefCell<Option<FuzzEvent>>> = Rc::new(RefCell::new(None));
    let probed: Rc<RefCell<Option<SettledSnapshot>>> = Rc::new(RefCell::new(None));

    app.mount({
        let spec = spec.clone();
        let pending_event = Rc::clone(&pending_event);
        let probed = Rc::clone(&probed);
        move || {
            let sigs = [signal(0_u8), signal(0_u8), signal(0_u8), signal(0_u8)];
            let show_branch = signal(true);
            let choice = signal(0_u8);
            let branch_sig: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
            let memo_slots: Rc<RefCell<[Option<Memo<i32>>; 6]>> =
                Rc::new(RefCell::new([None; 6]));

            let make_memo = |idx: usize| {
                let rules = spec.rules[idx];
                let msig = sigs[spec.mode_sig[idx]];
                let memo_slots = Rc::clone(&memo_slots);
                let branch_sig = Rc::clone(&branch_sig);
                memo(move || {
                    let mode = (msig.get() as usize) & 3;
                    match rules[mode] {
                        TrackedRule::Const(c) => c,
                        TrackedRule::Sig(k) => sigs[k].get() as i32,
                        TrackedRule::ReadTryCatch { target, fallback } => {
                            let m = memo_slots.borrow()[target].expect("memo");
                            match m.try_get() {
                                Ok(v) => v.wrapping_add(1),
                                Err(ReadFault::GraphCycle) => fallback,
                                Err(ReadFault::ComputedPanicked) => fallback.wrapping_sub(10),
                                Err(_) => fallback.wrapping_add(50),
                            }
                        }
                        TrackedRule::ReadStrictGet { target } => {
                            let m = memo_slots.borrow()[target].expect("memo");
                            m.get().wrapping_add(2)
                        }
                        TrackedRule::CombineTry { a, b } => {
                            let ma = memo_slots.borrow()[a].expect("a");
                            let mb = memo_slots.borrow()[b].expect("b");
                            let va = ma.try_get().unwrap_or(-3);
                            let vb = mb.try_get().unwrap_or(-5);
                            va.wrapping_add(vb)
                        }
                        TrackedRule::PanicAfterSig { sig } => {
                            let _ = sigs[sig].get();
                            panic!("fuzz ordinary panic");
                        }
                        TrackedRule::PanicBeforeRead { sig, target } => {
                            if sigs[sig].try_get_once().unwrap_or(0) & 1 == 1 {
                                panic!("fuzz panic before read");
                            }
                            let m = memo_slots.borrow()[target].expect("target");
                            m.try_get().unwrap_or(7)
                        }
                        TrackedRule::ReadBranchSig { fallback } => branch_sig
                            .borrow()
                            .and_then(|s| s.try_get().ok())
                            .unwrap_or(fallback),
                    }
                })
            };

            let indices: [usize; 6] = if reverse_order {
                [5, 4, 3, 2, 1, 0]
            } else {
                [0, 1, 2, 3, 4, 5]
            };
            let mut created = [None; 6];
            for idx in indices {
                created[idx] = Some(make_memo(idx));
            }
            *memo_slots.borrow_mut() = created;
            let memos: [Memo<i32>; 6] = created.map(|m| m.expect("memo"));

            let sel = key_selector(memo(move || Some(choice.get())));
            let is_one = sel.watch(1_u8);

            // 按正向或逆向顺序拉取全部 6 个 memo，检验消费根顺序无关性。
            let root_txt = memo(move || {
                let mut acc = 0_i32;
                for idx in indices {
                    acc = acc.wrapping_add(memos[idx].try_get().unwrap_or(-99));
                }
                format!("acc={acc},sel={}", is_one.get())
            });

            let branch_child = Rc::clone(&branch_sig);
            let pending = Rc::clone(&pending_event);
            let probe_out = Rc::clone(&probed);
            view! {
                <view>
                    <Show
                        when={move || !show_branch.get()}
                        fallback={move || {
                            let s = signal(42_i32);
                            *branch_child.borrow_mut() = Some(s);
                            view! { <text>"branch"</text> }
                        }}
                    >
                        <text>"hidden"</text>
                    </Show>
                    <text>{root_txt}</text>
                    <button aria:label="step" on:click={move || {
                        if let Some(ev) = pending.borrow_mut().take() {
                            match ev {
                                FuzzEvent::SetSig(k, v) => sigs[k].set(v),
                                FuzzEvent::ToggleBranch(v) => show_branch.set(v),
                                FuzzEvent::ToggleChoice(v) => choice.set(v),
                            }
                        }
                    }}>"Step"</button>
                    <button aria:label="probe" on:click={move || {
                        let vals: Vec<Result<i32, ReadFault>> =
                            memos.iter().map(|m| m.try_get_once()).collect();
                        *probe_out.borrow_mut() = Some((vals, is_one.try_get_once().unwrap_or(false)));
                    }}>"Probe"</button>
                </view>
            }
        }
    })
    .expect("mount fuzz graph");

    let mut history = Vec::with_capacity(events.len() + 1);
    app.click_label("probe").expect("initial probe");
    history.push(probed.borrow_mut().take().expect("initial snapshot"));

    for &ev in events {
        *pending_event.borrow_mut() = Some(ev);
        let rep = app.click_label("step").expect("step");
        assert!(
            rep.errors().is_empty(),
            "root catching binding must never emit spurious turn errors: {:?}",
            rep.errors()
        );
        app.click_label("probe").expect("probe");
        history.push(probed.borrow_mut().take().expect("step snapshot"));
    }
    history
}

#[test]
fn randomized_dynamic_graph_dual_order_confluence_1536_seeds() {
    for seed in 0..1_536_u64 {
        let mut rng = Rng::new(seed.wrapping_add(1));
        let spec = gen_tracked_graph(&mut rng);
        let mut events = Vec::with_capacity(10);
        let mut expected_choice = 0_u8;
        let mut expected_choices = vec![false];
        for _ in 0..10 {
            let ev = match rng.below(6) {
                0..=3 => FuzzEvent::SetSig(rng.below(4), rng.below(4) as u8),
                4 => FuzzEvent::ToggleBranch(rng.below(2) == 1),
                _ => {
                    expected_choice = (expected_choice + 1) & 1;
                    FuzzEvent::ToggleChoice(expected_choice)
                }
            };
            events.push(ev);
            expected_choices.push(expected_choice == 1);
        }

        let fwd = run_tracked_graph(&spec, &events, false);
        let rev = run_tracked_graph(&spec, &events, true);
        assert_eq!(fwd.len(), rev.len());
        for (turn, ((f_vals, f_sel), (r_vals, r_sel))) in fwd.iter().zip(rev.iter()).enumerate() {
            assert_eq!(
                *f_sel, expected_choices[turn],
                "seed={seed} turn={turn}: forward KeySelector froze or diverged"
            );
            assert_eq!(
                *r_sel, expected_choices[turn],
                "seed={seed} turn={turn}: reversed KeySelector froze or diverged"
            );
            assert_eq!(
                f_vals, r_vals,
                "seed={seed} turn={turn}: dual-order confluence violated!\n  fwd={f_vals:?}\n  rev={r_vals:?}"
            );
        }
    }
}

#[test]
fn randomized_mixed_untracked_boundaries_and_acyclic_recovery_512_seeds() {
    for seed in 0..512_u64 {
        let mut rng = Rng::new(seed.wrapping_add(0xBEEF));
        let mut modes = [[0usize; 3]; 5];
        let mut targets = [[0usize; 3]; 5];
        for i in 0..5 {
            for m in 0..3 {
                modes[i][m] = rng.below(6);
                targets[i][m] = rng.below(5);
            }
        }

        let mut app = Runtime::with_clock(FakeClock::new());
        let step_cmd: Rc<RefCell<(u8, u8, i32)>> = Rc::new(RefCell::new((0, 0, 1)));
        let probed: Rc<RefCell<Option<SettledSnapshot>>> = Rc::new(RefCell::new(None));

        app.mount({
            let step_cmd = Rc::clone(&step_cmd);
            let probed = Rc::clone(&probed);
            move || {
                let phase = signal(0_u8);
                let choice = signal(0_u8);
                let base = signal(1_i32);
                let slots: Rc<RefCell<[Option<Memo<i32>>; 5]>> = Rc::new(RefCell::new([None; 5]));
                let mut created = [None; 5];
                for i in 0..5 {
                    let row_modes = modes[i];
                    let row_targets = targets[i];
                    let slots = Rc::clone(&slots);
                    created[i] = Some(memo(move || {
                        let p = phase.get();
                        if p == 3 {
                            // 干净无环回归阶段：精确拓扑链 m_0 = base, m_i = m_{i-1} + 1。
                            if i == 0 {
                                return base.get();
                            }
                            return slots.borrow()[i - 1].expect("prev").get() + 1;
                        }
                        let m = (p as usize) % 3;
                        let target = row_targets[m];
                        match row_modes[m] {
                            0 => base.get() + i as i32,
                            // 跨未追踪边界窥探（可与其它节点组成多层嵌套 try_get_once 环）
                            1 => {
                                let t = slots.borrow()[target].expect("t");
                                t.try_get_once().unwrap_or(-11) + 1
                            }
                            // 追踪捕获
                            2 => {
                                let t = slots.borrow()[target].expect("t");
                                t.try_get().unwrap_or(-22) + 2
                            }
                            // 混合：先未追踪窥探再追踪读取
                            3 => {
                                let t1 = slots.borrow()[target].expect("t1");
                                let t2 = slots.borrow()[(target + 1) % 5].expect("t2");
                                let _ = t1.try_get_once();
                                t2.try_get().unwrap_or(-33)
                            }
                            // 普通 panic
                            4 => panic!("mixed untracked panic"),
                            // 严格追踪读取
                            _ => slots.borrow()[target].expect("t").get(),
                        }
                    }));
                }
                *slots.borrow_mut() = created;
                let memos: [Memo<i32>; 5] = created.map(|m| m.expect("memo"));
                let sel = key_selector(memo(move || Some(choice.get())));
                let is_one = sel.watch(1_u8);
                let txt = memo(move || {
                    let sum: i32 = memos
                        .iter()
                        .map(|m| m.try_get().unwrap_or(-77))
                        .fold(0_i32, i32::wrapping_add);
                    format!("sum={sum},sel={}", is_one.get())
                });
                let cmd = Rc::clone(&step_cmd);
                let out = Rc::clone(&probed);
                view! {
                    <view>
                        <text>{txt}</text>
                        <button aria:label="apply" on:click={move || {
                            let (p, c, b) = *cmd.borrow();
                            phase.set(p);
                            choice.set(c);
                            base.set(b);
                        }}>"Apply"</button>
                        <button aria:label="probe" on:click={move || {
                            let vals = memos.iter().map(|m| m.try_get_once()).collect();
                            *out.borrow_mut() = Some((vals, is_one.try_get_once().unwrap_or(false)));
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount mixed untracked fuzz");

        // 8 轮混沌（嵌套 try_get_once + 环 + panic），每轮校验 KeySelector 不冻结且无错误。
        for t in 0..8_u8 {
            let p = (rng.below(3)) as u8;
            let c = t & 1;
            let b = (rng.below(50) as i32) + 1;
            *step_cmd.borrow_mut() = (p, c, b);
            let rep = app.click_label("apply").expect("chaos step");
            assert!(
                rep.errors().is_empty(),
                "seed={seed} chaos={t}: unexpected errors {:?}",
                rep.errors()
            );
            app.click_label("probe").expect("chaos probe");
            let (_, sel_val) = probed.borrow_mut().take().expect("probe");
            assert_eq!(
                sel_val,
                c == 1,
                "seed={seed} chaos={t}: KeySelector froze during mixed untracked chaos"
            );
        }

        // 切回干净无环链（phase=3, base=100 与 base=200）：5 个 memo 必须 100% 脱离环/毒化并收敛真值！
        for (idx, b) in [100_i32, 200_i32].into_iter().enumerate() {
            let c = idx as u8;
            *step_cmd.borrow_mut() = (3, c, b);
            let rep = app.click_label("apply").expect("recovery step");
            assert!(rep.errors().is_empty(), "seed={seed}: {:?}", rep.errors());
            app.click_label("probe").expect("recovery probe");
            let (vals, sel_val) = probed.borrow_mut().take().expect("recovery snapshot");
            assert_eq!(sel_val, c == 1);
            let expected: Vec<Result<i32, ReadFault>> = (0..5).map(|i| Ok(b + i)).collect();
            assert_eq!(
                vals, expected,
                "seed={seed} base={b}: mixed untracked chaos left stale poison/cycle after acyclic recovery"
            );
        }
    }
}

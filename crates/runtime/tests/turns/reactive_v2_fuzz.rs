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
                    let peek_mode = (msig.try_get_once().unwrap_or(0) as usize) & 3;
                    if let TrackedRule::PanicBeforeRead { sig, .. } = rules[peek_mode]
                        && sigs[sig].try_get_once().unwrap_or(0) & 1 == 1
                    {
                        // 真正的空捕获 panic-before-read，使双序模糊测试覆盖 `clean_frontier_lift`。
                        panic!("fuzz panic before read");
                    }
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
                        TrackedRule::PanicBeforeRead { target, .. } => {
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

#[test]
fn nested_high_fanin_eval_preserves_dedup_and_dependencies() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let observed = Rc::new(Cell::new(0_i32));
    app.mount({
        let observed = Rc::clone(&observed);
        move || {
            let s: Vec<Signal<i32>> = (0..18).map(signal).collect();
            let t: Vec<Signal<i32>> = (0..18).map(|_| signal(0_i32)).collect();
            let t_b = t.clone();
            let b = memo(move || {
                let _sum: i32 = t_b.iter().map(|sig| sig.get()).sum();
                0_i32
            });
            let s_a = s.clone();
            let t0 = t[0];
            let a = memo(move || {
                let mut acc: i32 = s_a.iter().map(|sig| sig.get()).sum();
                acc += b.get();
                // `t0` 已被内层 `b` 记入去重集，外层必须独立捕获；`s_a[0]` 已被外层读过，必须去重。
                acc + t0.get() + s_a[0].get()
            });
            let out = memo(move || a.get().to_string());
            let t0_btn = t[0];
            let s0_btn = s[0];
            view! {
                <view>
                    <text aria:label="out">{out}</text>
                    <button aria:label="bump_t0" on:click={move || {
                        t0_btn.set(t0_btn.get() + 100);
                        observed.set(a.get());
                    }}>"T0"</button>
                    <button aria:label="bump_s0" on:click={move || {
                        s0_btn.set(s0_btn.get() + 1);
                    }}>"S0"</button>
                </view>
            }
        }
    })
    .expect("mount high fan-in nested eval");

    // 初始：`s[0..18]` 之和为 153，t0=0，s[0]=0 → 153。
    let initial_links = app.storage_report().memo_deps_live;
    // b(18) + a(18 s + b + t0 = 20) + out(1) = 39 条唯一边，严禁重复 `Link32`。
    assert_eq!(
        initial_links, 39,
        "duplicate Link32 edges leaked on nested >16-dep eval"
    );

    let rep = app.click_label("bump_t0").expect("bump t0");
    assert!(rep.errors().is_empty(), "{:?}", rep.errors());
    assert_eq!(
        observed.get(),
        253,
        "outer memo lost dependency on t[0] after nested >16-dep eval"
    );

    for _ in 0..4 {
        let rep = app.click_label("bump_s0").expect("bump s0");
        assert!(rep.errors().is_empty(), "{:?}", rep.errors());
    }
    assert_eq!(
        app.storage_report().memo_deps_live,
        39,
        "repeated >16-dep recomputes must not accumulate duplicate Link32 entries"
    );
}

#[test]
fn nested_field_unlink_defers_reclaim_until_quiescent_and_avoids_aba() {
    use zenui_runtime::model::{FieldDef, FieldId, Row, SchemaBuilder};

    #[derive(Clone, Debug, PartialEq)]
    struct PairRow {
        key: u32,
        text: String,
        other: String,
    }
    impl Row for PairRow {
        type Key = u32;
        fn key(&self) -> u32 {
            self.key
        }
    }

    const TEXT: FieldId = FieldId::new(0);
    const OTHER: FieldId = FieldId::new(1);

    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |r: &PairRow| &r.text))
        .field(FieldDef::comparing(OTHER, |r: &PairRow| &r.other))
        .build()
        .expect("build schema");
    let store = RowStore::new(schema);
    let (r1, _) = store
        .insert(PairRow {
            key: 1,
            text: String::from("alpha"),
            other: String::from("omega"),
        })
        .expect("insert r1");
    let (r2, _) = store
        .insert(PairRow {
            key: 2,
            text: String::from("transient"),
            other: String::from("unused"),
        })
        .expect("insert r2");

    let mut app = Runtime::with_clock(FakeClock::new());
    let probed = Rc::new(RefCell::new(String::new()));
    let store_m = store.clone();
    app.mount({
        let probed = Rc::clone(&probed);
        move || {
            let text1 = store_m.field::<String>(r1, TEXT);
            let other1 = store_m.field::<String>(r1, OTHER);
            let text2 = store_m.field::<String>(r2, TEXT);
            let gate = signal(true);

            // `b` 先持有 `Field(r1, TEXT)` 边，关闭 `gate` 后解绑 `TEXT` 并驻留 `OTHER`。
            let b = memo(move || {
                if gate.get() {
                    text1.get().unwrap_or_default()
                } else {
                    other1.get().unwrap_or_default()
                }
            });
            assert_eq!(b.get(), "alpha");

            // `a` 尚未初始化：先读 `text1`（暂存进 `eval_deps_buf`），再读脏 `b`。
            let a = memo(move || format!("{}:{}", text1.get().unwrap_or_default(), b.get()));

            // 构造跨未追踪边界中止的瞬态读，验证瞬态截断不会永久泄漏已驻留 `text2` 槽。
            let cyc_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let cyc_peer = Rc::clone(&cyc_slot);
            let cyc_inner = memo(move || {
                let _ = text2.get();
                let _ = cyc_peer.borrow().expect("cyc").try_get_once();
                0_i32
            });
            let cyc_outer = memo(move || cyc_inner.try_get_once().unwrap_or(1));
            *cyc_slot.borrow_mut() = Some(cyc_outer);

            let probed_sw = Rc::clone(&probed);
            view! {
                <view>
                    <button aria:label="switch" on:click={move || {
                        gate.set(false);
                        *probed_sw.borrow_mut() = a.get();
                        let _ = cyc_outer.try_get_once();
                    }}>"Switch"</button>
                    <button aria:label="read_a" on:click={move || {
                        *probed.borrow_mut() = a.get();
                    }}>"Read"</button>
                </view>
            }
        }
    })
    .expect("mount nested field reclaim");

    app.click_label("switch").expect("switch");
    assert_eq!(*probed.borrow(), "alpha:omega");

    // 若 `b` 卸载 `TEXT` 时提前回收字段槽（甚至被 `OTHER` 复用导致 ABA），`a` 将丢失对 `r1.text` 的订阅。
    store
        .update(r1, |row| row.text = String::from("beta"))
        .expect("update r1.text");
    app.refresh().expect("refresh after update");
    app.click_label("read_a").expect("read a");
    assert_eq!(
        *probed.borrow(),
        "beta:omega",
        "outer memo lost or aliased Field dependency after nested unlink"
    );
}

#[test]
fn drain_disposals_defers_pending_drops_while_reactive_stack_is_active() {
    use zenui_runtime::{element_ref_in, mount_cx};

    struct DropProbe {
        val: i32,
        on_drop: Option<Rc<dyn Fn()>>,
    }
    impl Clone for DropProbe {
        fn clone(&self) -> Self {
            Self {
                val: self.val,
                on_drop: None,
            }
        }
    }
    impl PartialEq for DropProbe {
        fn eq(&self, other: &Self) -> bool {
            self.val == other.val
        }
    }
    impl Drop for DropProbe {
        fn drop(&mut self) {
            if let Some(cb) = self.on_drop.take() {
                cb();
            }
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    let outer_runs = Rc::new(Cell::new(0_u32));
    let drop_ran = Rc::new(Cell::new(false));
    let test_active = Rc::new(Cell::new(true));
    let probed: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));

    app.mount({
        let outer_runs = Rc::clone(&outer_runs);
        let drop_ran = Rc::clone(&drop_ran);
        let test_active = Rc::clone(&test_active);
        let probed = Rc::clone(&probed);
        move || {
            let app_owner = mount_cx().expect("mount cx").owner();
            let trigger = signal(0_i32);
            let ghost = signal(10_i32);
            let outer_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));

            let inner = memo({
                let outer_slot = Rc::clone(&outer_slot);
                let drop_ran = Rc::clone(&drop_ran);
                let test_active = Rc::clone(&test_active);
                move || {
                    let v = trigger.get();
                    let slot = Rc::clone(&outer_slot);
                    let flag = Rc::clone(&drop_ran);
                    let active = Rc::clone(&test_active);
                    DropProbe {
                        val: v,
                        on_drop: Some(Rc::new(move || {
                            if !active.get() {
                                return;
                            }
                            flag.set(true);
                            let _ = ghost.get();
                            if let Some(m) = *slot.borrow() {
                                let _ = m.try_get();
                            }
                        })),
                    }
                }
            });

            let outer = memo({
                let outer_runs = Rc::clone(&outer_runs);
                move || {
                    outer_runs.set(outer_runs.get() + 1);
                    let v = inner.with(|d| d.val);
                    // `element_ref_in` 合法运行于 `Phase::Memo`，不得在栈非空时排空 `pending_value_drops`。
                    let _ = element_ref_in(app_owner);
                    v
                }
            });
            *outer_slot.borrow_mut() = Some(outer);

            let text = memo(move || format!("{:?}", outer.try_get()));
            view! {
                <view>
                    <text aria:label="out">{text}</text>
                    <button aria:label="bump" on:click={move || {
                        trigger.set(1);
                        *probed.borrow_mut() = Some(outer.try_get());
                    }}>"Bump"</button>
                    <button aria:label="bump_ghost" on:click={move || {
                        ghost.set(99);
                    }}>"Ghost"</button>
                </view>
            }
        }
    })
    .expect("mount deferred drop test");

    let rep = app.click_label("bump").expect("bump");
    assert!(rep.errors().is_empty(), "{:?}", rep.errors());
    assert!(
        drop_ran.get(),
        "deferred Drop must still run once reactive stack empties"
    );
    assert_eq!(
        *probed.borrow(),
        Some(Ok(1)),
        "premature Drop inside Phase::Memo must not poison acyclic memo as GraphCycle"
    );

    let runs_before_ghost = outer_runs.get();
    let rep = app.click_label("bump_ghost").expect("bump ghost");
    assert!(rep.errors().is_empty(), "{:?}", rep.errors());
    assert_eq!(
        outer_runs.get(),
        runs_before_ghost,
        "deferred Drop read must not inject ghost dependency into outer memo"
    );
    test_active.set(false);
}

#[test]
fn signal_update_boxed_defers_replaced_value_drop_and_contains_panic() {
    use zenui_runtime::TurnError;

    struct DropBoom {
        val: i32,
        arm_drop: bool,
        other: Option<Signal<i32>>,
        active: Rc<Cell<bool>>,
    }
    impl Clone for DropBoom {
        fn clone(&self) -> Self {
            Self {
                val: self.val,
                arm_drop: false,
                other: self.other,
                active: Rc::clone(&self.active),
            }
        }
    }
    impl PartialEq for DropBoom {
        fn eq(&self, other: &Self) -> bool {
            self.val == other.val
        }
    }
    impl Drop for DropBoom {
        fn drop(&mut self) {
            if !self.active.get() {
                return;
            }
            if let Some(sig) = self.other {
                // `DisposingGuard` 激活期间禁止写入其它信号。
                sig.set(999);
            }
            if self.arm_drop {
                panic!("old update drop boom");
            }
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    let after_ran = Rc::new(Cell::new(false));
    let observed = Rc::new(Cell::new((0_i32, 0_i32)));
    let test_active = Rc::new(Cell::new(true));

    app.mount({
        let after_ran = Rc::clone(&after_ran);
        let observed = Rc::clone(&observed);
        let test_active = Rc::clone(&test_active);
        move || {
            let other = signal(0_i32);
            let sig = signal(DropBoom {
                val: 1,
                arm_drop: true,
                other: Some(other),
                active: Rc::clone(&test_active),
            });
            view! {
                <view>
                    <button aria:label="diff_update" on:click={move || {
                        sig.update(|v| {
                            v.val = 2;
                            v.arm_drop = false;
                        });
                        after_ran.set(true);
                        observed.set((sig.with(|v| v.val), other.get()));
                    }}>"Diff"</button>
                    <button aria:label="eq_update" on:click={move || {
                        sig.update(|v| {
                            // 保持 `val == 2` 等值，但在临时副本上武装 drop panic。
                            v.arm_drop = true;
                        });
                    }}>"Eq"</button>
                </view>
            }
        }
    })
    .expect("mount boxed update drop test");

    let rep = app.click_label("diff_update").expect("diff update");
    assert!(
        after_ran.get(),
        "Drop panic from replaced Signal::update value must be contained without unwinding handler"
    );
    assert_eq!(
        observed.get(),
        (2, 0),
        "new value must commit and Drop's signal write must be rejected under DisposingGuard"
    );
    assert!(
        rep.errors().iter().any(|e| matches!(
            e,
            TurnError::CleanupPanicked(info) if info.message().contains("old update drop boom")
        )),
        "expected CleanupPanicked, got {:?}",
        rep.errors()
    );
    assert!(
        !rep.errors()
            .iter()
            .any(|e| matches!(e, TurnError::HandlerPanicked(_))),
        "must not leak as HandlerPanicked: {:?}",
        rep.errors()
    );

    let rep_eq = app.click_label("eq_update").expect("equal update");
    assert!(
        rep_eq.errors().iter().any(|e| matches!(
            e,
            TurnError::CleanupPanicked(info) if info.message().contains("old update drop boom")
        )),
        "equal update drop panic must also be contained as CleanupPanicked: {:?}",
        rep_eq.errors()
    );
    test_active.set(false);
}

#[test]
fn structure_source_ensure_clean_inside_guard_avoids_duplicate_factory_and_fault_eval() {
    use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, Row, SchemaBuilder};
    use zenui_runtime::{MountError, TurnError};

    #[derive(Clone, Debug, PartialEq)]
    struct GuardRow {
        key: u32,
        title: String,
    }
    impl Row for GuardRow {
        type Key = u32;
        fn key(&self) -> u32 {
            self.key
        }
    }
    const TITLE: FieldId = FieldId::new(0);
    const ALL: FilterId = FilterId::new(0);
    struct AllGuardRows;
    impl FilterSpec<GuardRow> for AllGuardRows {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [FieldId] {
            &[]
        }
        fn matches(&self, _row: &GuardRow) -> bool {
            true
        }
    }

    // 子用例 1：隔离 `<For>` 行内脏 `<Show>` 失败 factory 与新挂载故障 `<Show>`。
    {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(TITLE, |r: &GuardRow| &r.title))
            .filter(AllGuardRows)
            .build()
            .expect("schema");
        let store = RowStore::new(schema);
        store
            .insert(GuardRow {
                key: 1,
                title: String::from("r1"),
            })
            .expect("seed r1");

        let mut app = Runtime::with_clock(FakeClock::new());
        let show_calls = Rc::new(Cell::new(0_u32));
        let fault_evals = Rc::new(Cell::new(0_u32));
        let store_m = store.clone();

        app.mount({
            let show_calls = Rc::clone(&show_calls);
            let fault_evals = Rc::clone(&fault_evals);
            move || {
                let flag = signal(false);
                let outer_show = signal(false);
                let rows_all = store_m.rows(AllGuardRows).expect("rows");
                let store_btn = store_m.clone();
                let show_calls_row = Rc::clone(&show_calls);
                let fault_evals_inner = Rc::clone(&fault_evals);

                let outer_host = ChildrenFactory::from(move || {
                    let evals = Rc::clone(&fault_evals_inner);
                    Ok(MountPlan::new(vec![zenui_runtime::view::show(
                        outer_show,
                        ChildrenFactory::from(move || {
                            let evals = Rc::clone(&evals);
                            let faulty = memo(move || {
                                evals.set(evals.get() + 1);
                                panic!("inner show fault");
                            });
                            Ok(MountPlan::new(vec![zenui_runtime::view::show(
                                faulty,
                                ChildrenFactory::from(|| view! { <text>"never"</text> }),
                                None,
                            )]))
                        }),
                        None,
                    )]))
                });

                view! {
                    <view>
                        <button aria:label="trip_show" on:click={move || {
                            flag.set(true);
                            store_btn
                                .insert(GuardRow {
                                    key: 2,
                                    title: String::from("r2"),
                                })
                                .expect("insert r2");
                        }}>"Trip"</button>
                        <button aria:label="open_outer" on:click={move || {
                            outer_show.set(true);
                        }}>"Open"</button>
                        <For each={rows_all} key={|row: &GuardRow| row.key}>
                            {move |row: RowView<GuardRow>| {
                                if row.get().title == "r1" {
                                    let cond = memo(move || flag.get());
                                    let show_calls_f = Rc::clone(&show_calls_row);
                                    let show_host = ChildrenFactory::from(move || {
                                        let calls = Rc::clone(&show_calls_f);
                                        Ok(MountPlan::new(vec![zenui_runtime::view::show(
                                            cond,
                                            ChildrenFactory::from(move || {
                                                calls.set(calls.get() + 1);
                                                Err(MountError::Component("show boom"))
                                            }),
                                            None,
                                        )]))
                                    });
                                    view! { <view>{show_host}</view> }
                                } else {
                                    view! { <text>"r2"</text> }
                                }
                            }}
                        </For>
                        {outer_host}
                    </view>
                }
            }
        })
        .expect("mount show guard test");

        let rep = app.click_label("trip_show").expect("trip show");
        assert_eq!(
            show_calls.get(),
            1,
            "failing Show factory inside quarantined row must run once per turn"
        );
        let show_errs = rep
            .errors()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    TurnError::FactoryFailed(MountError::Component("show boom"))
                )
            })
            .count();
        assert_eq!(
            show_errs,
            1,
            "duplicate Show error emitted in one turn: {:?}",
            rep.errors()
        );

        let rep_outer = app.click_label("open_outer").expect("open outer");
        assert_eq!(
            fault_evals.get(),
            1,
            "newly mounted faulting inner Show memo must evaluate once, not twice"
        );
        assert!(
            rep_outer
                .errors()
                .iter()
                .any(|e| matches!(e, TurnError::FieldFault(ReadFault::ComputedPanicked))),
            "expected ComputedPanicked fault: {:?}",
            rep_outer.errors()
        );
    }

    // 子用例 2：隔离 `<For>` 行内脏嵌套 `<For each={memo}>` 失败 factory。
    {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(TITLE, |r: &GuardRow| &r.title))
            .filter(AllGuardRows)
            .build()
            .expect("schema");
        let store = RowStore::new(schema);
        let (r1_id, _) = store
            .insert(GuardRow {
                key: 1,
                title: String::from("r1"),
            })
            .expect("seed r1");
        let r2_slot: Rc<Cell<Option<RowId>>> = Rc::new(Cell::new(None));

        let mut app = Runtime::with_clock(FakeClock::new());
        let for_calls = Rc::new(Cell::new(0_u32));
        let store_m = store.clone();

        app.mount({
            let for_calls = Rc::clone(&for_calls);
            let r2_slot = Rc::clone(&r2_slot);
            move || {
                let flag = signal(false);
                let rows_all = store_m.rows(AllGuardRows).expect("rows");
                let store_btn = store_m.clone();
                let store_row = store_m.clone();
                let r2_btn = Rc::clone(&r2_slot);
                let r2_row = Rc::clone(&r2_slot);
                let for_calls_row = Rc::clone(&for_calls);

                view! {
                    <view>
                        <button aria:label="trip_for" on:click={move || {
                            flag.set(true);
                            let (r2, _) = store_btn
                                .insert(GuardRow {
                                    key: 2,
                                    title: String::from("r2"),
                                })
                                .expect("insert r2");
                            r2_btn.set(Some(r2));
                        }}>"TripFor"</button>
                        <For each={rows_all} key={|row: &GuardRow| row.key}>
                            {move |row: RowView<GuardRow>| {
                                if row.get().title == "r1" {
                                    let sub_store = store_row.clone();
                                    let r2_for_memo = Rc::clone(&r2_row);
                                    let sub_memo = memo(move || {
                                        if flag.get() {
                                            let mut ids = vec![r1_id];
                                            if let Some(r2) = r2_for_memo.get() {
                                                ids.push(r2);
                                            }
                                            sub_store.rowset(ids)
                                        } else {
                                            sub_store.rowset([r1_id])
                                        }
                                    });
                                    let for_calls_f = Rc::clone(&for_calls_row);
                                    view! {
                                        <For each={sub_memo} store={store_row.clone()} key={|r: &GuardRow| r.key}>
                                            {move |r: RowView<GuardRow>| {
                                                if r.get().title == "r2" {
                                                    for_calls_f.set(for_calls_f.get() + 1);
                                                    return Err(MountError::Component("for boom"));
                                                }
                                                view! { <text>"ok"</text> }
                                            }}
                                        </For>
                                    }
                                } else {
                                    view! { <text>"r2"</text> }
                                }
                            }}
                        </For>
                    </view>
                }
            }
        })
        .expect("mount for guard test");

        let rep = app.click_label("trip_for").expect("trip for");
        assert_eq!(
            for_calls.get(),
            1,
            "failing For row factory inside quarantined row must run once per turn"
        );
        let for_errs = rep
            .errors()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    TurnError::FactoryFailed(MountError::Component("for boom"))
                )
            })
            .count();
        assert_eq!(
            for_errs,
            1,
            "duplicate For error emitted in one turn: {:?}",
            rep.errors()
        );
    }
}

#[test]
fn boxed_eq_transient_abort_rolls_back_without_committing_stale_or_poisoned_state() {
    #[derive(Clone)]
    struct BoxedProbe {
        val: i32,
        panic_on_hit: bool,
        outer: Rc<RefCell<Option<Memo<i32>>>>,
    }
    impl PartialEq for BoxedProbe {
        fn eq(&self, other: &Self) -> bool {
            if let Some(o) = *self.outer.borrow() {
                if self.panic_on_hit {
                    // 变体 A：在 `PartialEq::eq` 中读活跃外层触发 panic，应走瞬态回滚而非毒化。
                    let _ = o.get();
                } else if o.try_get().is_err() {
                    // 变体 B：捕获错误并假装相等，应走瞬态回滚而非提交陈旧 `last_good`。
                    return true;
                }
            }
            self.val == other.val
        }
    }

    for panic_on_hit in [true, false] {
        let mut app = Runtime::with_clock(FakeClock::new());
        let after = Rc::new(RefCell::new(None::<Result<i32, ReadFault>>));
        app.mount({
            let after = Rc::clone(&after);
            move || {
                let s = signal(1_i32);
                let trig = signal(0_i32);
                let outer_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let m = memo({
                    let outer_slot = Rc::clone(&outer_slot);
                    move || BoxedProbe {
                        val: s.get(),
                        panic_on_hit,
                        outer: Rc::clone(&outer_slot),
                    }
                });
                assert_eq!(m.with(|p| p.val), 1);

                let outer = memo(move || {
                    let _ = trig.get();
                    let _ = m.try_get_once();
                    10_i32
                });
                *outer_slot.borrow_mut() = Some(outer);
                assert_eq!(outer.get(), 10);

                view! {
                    <view>
                        <button aria:label="step" on:click={move || {
                            s.set(2);
                            trig.set(1);
                            assert_eq!(outer.try_get(), Ok(10));
                            *after.borrow_mut() = Some(m.try_get().map(|p| p.val));
                        }}>"Step"</button>
                    </view>
                }
            }
        })
        .expect("mount boxed eq transient test");

        let rep = app.click_label("step").expect("step");
        assert!(rep.errors().is_empty(), "{:?}", rep.errors());
        assert_eq!(
            *after.borrow(),
            Some(Ok(2)),
            "panic_on_hit={panic_on_hit}: PartialEq::eq transient abort must roll back cleanly instead of committing poisoned/stale cache"
        );
    }
}

#[test]
fn clean_frontier_lift_expands_through_cyclic_and_active_old_edges_with_dual_order_confluence() {
    type PairProbe = (Result<i32, ReadFault>, Result<i32, ReadFault>);
    for reverse_order in [false, true] {
        let mut app = Runtime::with_clock(FakeClock::new());
        let probed: Rc<RefCell<Vec<PairProbe>>> = Rc::new(RefCell::new(Vec::new()));
        app.mount({
            let probed = Rc::clone(&probed);
            move || {
                let gate = signal(0_i32);
                let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let b_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));

                let a = memo({
                    let b_slot = Rc::clone(&b_slot);
                    move || {
                        let g = gate.get();
                        if g == 0 {
                            b_slot.borrow().expect("b").try_get().unwrap_or(0)
                        } else {
                            g
                        }
                    }
                });
                let b = memo({
                    let a_slot = Rc::clone(&a_slot);
                    move || {
                        if gate.try_get_once().unwrap_or(0) == 1 {
                            panic!("panic before read");
                        }
                        a_slot.borrow().expect("a").get()
                    }
                });
                *a_slot.borrow_mut() = Some(a);
                *b_slot.borrow_mut() = Some(b);

                // Turn 0：成环，`a.deps = [Signal(gate), Memo(b)]`, `b.deps = [Memo(a)]`。
                let _ = (a.try_get_once(), b.try_get_once());

                let probed_1 = Rc::clone(&probed);
                view! {
                    <view>
                        <button aria:label="step1" on:click={move || {
                            gate.set(1);
                            let res = if reverse_order {
                                let rb = b.try_get();
                                let ra = a.try_get();
                                (ra, rb)
                            } else {
                                let ra = a.try_get();
                                let rb = b.try_get();
                                (ra, rb)
                            };
                            probed_1.borrow_mut().push(res);
                        }}>"Step1"</button>
                        <button aria:label="step2" on:click={move || {
                            gate.set(2);
                            let res = if reverse_order {
                                let rb = b.try_get();
                                let ra = a.try_get();
                                (ra, rb)
                            } else {
                                let ra = a.try_get();
                                let rb = b.try_get();
                                (ra, rb)
                            };
                            probed.borrow_mut().push(res);
                        }}>"Step2"</button>
                    </view>
                }
            }
        })
        .expect("mount clean frontier lift test");

        app.click_label("step1").expect("step1");
        app.click_label("step2").expect("step2");
        let results = probed.borrow();
        assert_eq!(
            results[0],
            (Ok(1), Err(ReadFault::ComputedPanicked)),
            "reverse_order={reverse_order}: Turn 1 mismatch"
        );
        assert_eq!(
            results[1],
            (Ok(2), Ok(2)),
            "reverse_order={reverse_order}: Turn 2 must wake b via lifted Signal(gate) edge in both orders"
        );
    }

    // 额外覆盖：活跃 `Evaluating` 祖先 `a` 调用 `b`，`b` 空捕获 panic 时必须沿 `a` 完整旧链提升 `Signal(gate)`。
    let mut app = Runtime::with_clock(FakeClock::new());
    let active_res = Rc::new(RefCell::new(None::<Result<i32, ReadFault>>));
    app.mount({
        let active_res = Rc::clone(&active_res);
        move || {
            let gate = signal(0_i32);
            let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
            let b = memo({
                let a_slot = Rc::clone(&a_slot);
                move || {
                    let g = gate.try_get_once().unwrap_or(0);
                    if g == 1 {
                        panic!("panic before read under active ancestor");
                    }
                    if g == 0 {
                        a_slot.borrow().expect("a").try_get().unwrap_or(0)
                    } else {
                        g * 10
                    }
                }
            });
            let a = memo(move || {
                let g = gate.get();
                b.try_get().unwrap_or(g)
            });
            *a_slot.borrow_mut() = Some(a);

            // Turn 0：成环 `a <-> b` 且 `a` 挂有 `Signal(gate)`。
            let _ = a.try_get_once();

            view! {
                <view>
                    <button aria:label="t1" on:click={move || {
                        gate.set(1);
                        // 先读 `a`：`a` 处于 `Evaluating` 并调用 `b`，`b` 空捕获 panic；
                        // `clean_frontier_lift(b)` 须穿过活跃 `a` 的旧链提升 `Signal(gate)`。
                        assert_eq!(a.try_get(), Ok(1));
                        assert_eq!(b.try_get(), Err(ReadFault::ComputedPanicked));
                    }}>"T1"</button>
                    <button aria:label="t2" on:click={move || {
                        gate.set(2);
                        *active_res.borrow_mut() = Some(b.try_get());
                    }}>"T2"</button>
                </view>
            }
        }
    })
    .expect("mount active ancestor frontier lift");

    app.click_label("t1").expect("t1");
    app.click_label("t2").expect("t2");
    assert_eq!(
        *active_res.borrow(),
        Some(Ok(20)),
        "b must recover via lifted Signal(gate) through active Evaluating ancestor"
    );
}

#[test]
fn clean_frontier_lift_settles_dirty_branch_switching_upstream_confluently() {
    type PairProbe = (Result<i32, ReadFault>, Result<i32, ReadFault>);

    // 1) 上游 `a` 在当轮动态切换依赖（s1 -> s2），正反读取顺序下 `m` 必须合流恢复。
    for reverse_order in [false, true] {
        let mut app = Runtime::with_clock(FakeClock::new());
        let probed: Rc<RefCell<Vec<PairProbe>>> = Rc::new(RefCell::new(Vec::new()));
        app.mount({
            let probed = Rc::clone(&probed);
            move || {
                let mode = signal(0_u8);
                let s1 = signal(0_u8);
                let s2 = signal(0_u8);

                let a = memo(move || {
                    if mode.get() == 0 {
                        s1.get() as i32
                    } else {
                        s2.get() as i32
                    }
                });
                let m = memo(move || {
                    if mode.try_get_once().unwrap_or(0) == 1
                        && (s2.try_get_once().unwrap_or(0) & 1) == 1
                    {
                        panic!("panic before read");
                    }
                    let _ = mode.get();
                    a.try_get().unwrap_or(7)
                });

                assert_eq!(a.try_get_once(), Ok(0));
                assert_eq!(m.try_get_once(), Ok(0));

                let probed_t2 = Rc::clone(&probed);
                let probed_t3 = Rc::clone(&probed);
                view! {
                    <view>
                        <button aria:label="t1" on:click={move || s2.set(1)}>"T1"</button>
                        <button aria:label="t2" on:click={move || {
                            mode.set(1);
                            let pair = if reverse_order {
                                let rm = m.try_get();
                                let ra = a.try_get();
                                (ra, rm)
                            } else {
                                let ra = a.try_get();
                                let rm = m.try_get();
                                (ra, rm)
                            };
                            probed_t2.borrow_mut().push(pair);
                        }}>"T2"</button>
                        <button aria:label="t3" on:click={move || {
                            s2.set(2);
                            let pair = if reverse_order {
                                let rm = m.try_get();
                                let ra = a.try_get();
                                (ra, rm)
                            } else {
                                let ra = a.try_get();
                                let rm = m.try_get();
                                (ra, rm)
                            };
                            probed_t3.borrow_mut().push(pair);
                        }}>"T3"</button>
                    </view>
                }
            }
        })
        .expect("mount branch switching frontier lift");

        app.click_label("t1").expect("t1");
        app.click_label("t2").expect("t2");
        app.click_label("t3").expect("t3");
        let results = probed.borrow();
        assert_eq!(
            results[0],
            (Ok(1), Err(ReadFault::ComputedPanicked)),
            "reverse_order={reverse_order}: Turn 2 mismatch"
        );
        assert_eq!(
            results[1],
            (Ok(2), Ok(2)),
            "reverse_order={reverse_order}: Turn 3 must wake m via a's current-turn s2 dependency"
        );
    }

    // 2) 传递级联空捕获 panic（m -> a -> c），当轮 `c` 切换至 `s2`，正反序均须在 `s2` 变化时全链恢复。
    for reverse_order in [false, true] {
        let mut app = Runtime::with_clock(FakeClock::new());
        let final_m: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));
        app.mount({
            let final_m = Rc::clone(&final_m);
            move || {
                let mode = signal(0_u8);
                let s1 = signal(0_u8);
                let s2 = signal(0_u8);

                let c = memo(move || {
                    if mode.get() == 0 {
                        s1.get() as i32
                    } else {
                        s2.get() as i32
                    }
                });
                let a = memo(move || {
                    if mode.try_get_once().unwrap_or(0) == 1
                        && (s2.try_get_once().unwrap_or(0) & 1) == 1
                    {
                        panic!("a panic before read");
                    }
                    let _ = mode.get();
                    c.try_get().unwrap_or(-1)
                });
                let m = memo(move || {
                    if mode.try_get_once().unwrap_or(0) == 1
                        && (s2.try_get_once().unwrap_or(0) & 1) == 1
                    {
                        panic!("m panic before read");
                    }
                    let _ = mode.get();
                    a.try_get().unwrap_or(-2)
                });

                assert_eq!(m.try_get_once(), Ok(0));
                view! {
                    <view>
                        <button aria:label="p1" on:click={move || {
                            s2.set(1);
                            mode.set(1);
                            if reverse_order {
                                assert_eq!(m.try_get(), Err(ReadFault::ComputedPanicked));
                                assert_eq!(a.try_get(), Err(ReadFault::ComputedPanicked));
                                assert_eq!(c.try_get(), Ok(1));
                            } else {
                                assert_eq!(c.try_get(), Ok(1));
                                assert_eq!(a.try_get(), Err(ReadFault::ComputedPanicked));
                                assert_eq!(m.try_get(), Err(ReadFault::ComputedPanicked));
                            }
                        }}>"P1"</button>
                        <button aria:label="p2" on:click={move || {
                            s2.set(4);
                            *final_m.borrow_mut() = Some(m.try_get());
                        }}>"P2"</button>
                    </view>
                }
            }
        })
        .expect("mount transitive panic lift");

        app.click_label("p1").expect("p1");
        app.click_label("p2").expect("p2");
        assert_eq!(
            *final_m.borrow(),
            Some(Ok(4)),
            "reverse_order={reverse_order}: transitive double panic-before-read must converge to Ok(4)"
        );
    }

    // 3) 干净早停桥（`a` 恒返 0）下的空捕获 panic 恢复：即使 `a` 重算等值截断，`s2` 仍直接唤醒 `m`。
    let mut app = Runtime::with_clock(FakeClock::new());
    let early_res: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));
    app.mount({
        let early_res = Rc::clone(&early_res);
        move || {
            let trigger = signal(0_u8);
            let s2 = signal(0_u8);
            let a = memo(move || {
                let _ = s2.get();
                0_i32
            });
            let m = memo(move || {
                if (s2.try_get_once().unwrap_or(0) & 1) == 1 {
                    panic!("early cutoff panic before read");
                }
                let _ = trigger.get();
                a.get() + 5
            });
            assert_eq!(m.try_get_once(), Ok(5));
            view! {
                <view>
                    <button aria:label="trip" on:click={move || {
                        s2.set(1);
                        assert_eq!(a.try_get(), Ok(0));
                        trigger.set(1);
                        assert_eq!(m.try_get(), Err(ReadFault::ComputedPanicked));
                    }}>"Trip"</button>
                    <button aria:label="heal" on:click={move || {
                        s2.set(2);
                        *early_res.borrow_mut() = Some(m.try_get());
                    }}>"Heal"</button>
                </view>
            }
        }
    })
    .expect("mount clean early cutoff");
    app.click_label("trip").expect("trip");
    app.click_label("heal").expect("heal");
    assert_eq!(
        *early_res.borrow(),
        Some(Ok(5)),
        "Clean memo expansion must lift s2 directly so early-cutoff a does not starve m"
    );

    // 4) 外层 `Eval(P)` 内先使 `a` 进入待复提、再令 `x` 干净读 `a`、再令 `m` 经 `x` 空捕获 panic：
    //    `m` 必须识别传递待复提节点 `a`，待栈排空后把 `c` 当轮新依赖 `s2` 复提到 `m` 与 `a`。
    let mut app = Runtime::with_clock(FakeClock::new());
    let nested_res: Rc<RefCell<Option<Result<i32, ReadFault>>>> = Rc::new(RefCell::new(None));
    app.mount({
        let nested_res = Rc::clone(&nested_res);
        move || {
            let mode = signal(0_u8);
            let s1 = signal(0_u8);
            let s2 = signal(0_u8);

            let c = memo(move || {
                if mode.get() == 0 {
                    s1.get() as i32
                } else {
                    s2.get() as i32
                }
            });
            let a = memo(move || {
                if mode.try_get_once().unwrap_or(0) == 1
                    && (s2.try_get_once().unwrap_or(0) & 1) == 1
                {
                    panic!("a panic before read inside outer");
                }
                let _ = mode.get();
                c.try_get().unwrap_or(-1)
            });
            let x = memo(move || {
                let _ = mode.get();
                let _ = a.try_get();
                // 恒返 0 以制造早停桥，确保 `m` 只能通过复提到的 `s2`（或 `a`）唤醒。
                0_i32
            });
            let m = memo(move || {
                if mode.try_get_once().unwrap_or(0) == 1
                    && (s2.try_get_once().unwrap_or(0) & 1) == 1
                {
                    panic!("m panic before read inside outer");
                }
                let _ = mode.get();
                x.get() + 10
            });
            let p = memo(move || {
                let _ = mode.get();
                let _ = a.try_get();
                let _ = x.try_get();
                let _ = m.try_get();
                1_i32
            });
            assert_eq!(p.try_get_once(), Ok(1));
            view! {
                <view>
                    <button aria:label="run_p" on:click={move || {
                        s2.set(1);
                        mode.set(1);
                        assert_eq!(p.try_get(), Ok(1));
                        assert_eq!(a.try_get(), Err(ReadFault::ComputedPanicked));
                        assert_eq!(m.try_get(), Err(ReadFault::ComputedPanicked));
                    }}>"RunP"</button>
                    <button aria:label="wake_s2" on:click={move || {
                        s2.set(2);
                        *nested_res.borrow_mut() = Some(m.try_get());
                    }}>"WakeS2"</button>
                </view>
            }
        }
    })
    .expect("mount nested pending panic lift through clean bridge");
    app.click_label("run_p").expect("run_p");
    app.click_label("wake_s2").expect("wake_s2");
    assert_eq!(
        *nested_res.borrow(),
        Some(Ok(10)),
        "m must detect pending panic lift a through clean bridge x and lift c's current-turn s2"
    );
}

#[test]
fn clean_frontier_lift_preserves_cross_subtree_disposal_wakeup_in_both_orders() {
    for reverse_order in [false, true] {
        let mut app = Runtime::with_clock(FakeClock::new());
        let after_dispose: Rc<RefCell<Option<Result<i32, ReadFault>>>> =
            Rc::new(RefCell::new(None));
        app.mount({
            let after_dispose = Rc::clone(&after_dispose);
            move || {
                let gate = signal(0_i32);
                let show_branch = signal(true);
                let a_slot: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
                let a_slot_show = Rc::clone(&a_slot);
                let a_slot_b = Rc::clone(&a_slot);
                let a_slot_btn = Rc::clone(&a_slot);

                let branch_host = ChildrenFactory::from(move || {
                    let slot = Rc::clone(&a_slot_show);
                    Ok(MountPlan::new(vec![zenui_runtime::view::show(
                        show_branch,
                        ChildrenFactory::from(move || {
                            let a = memo(move || gate.get() + 10);
                            *slot.borrow_mut() = Some(a);
                            view! { <text>"branch"</text> }
                        }),
                        None,
                    )]))
                });

                let b = memo(move || {
                    if gate.try_get_once().unwrap_or(0) == 1
                        && show_branch.try_get_once().unwrap_or(false)
                    {
                        panic!("panic before read");
                    }
                    let g = gate.get();
                    a_slot_b
                        .borrow()
                        .and_then(|a| a.try_get().ok())
                        .unwrap_or(-1)
                        + g
                });

                view! {
                    <view>
                        {branch_host}
                        <text aria:label="out">{memo(move || format!("{:?}", b.try_get()))}</text>
                        <button aria:label="t1" on:click={move || {
                            gate.set(1);
                            let a = a_slot_btn.borrow().expect("a mounted");
                            if reverse_order {
                                assert_eq!(b.try_get(), Err(ReadFault::ComputedPanicked));
                                assert_eq!(a.try_get(), Ok(11));
                            } else {
                                assert_eq!(a.try_get(), Ok(11));
                                assert_eq!(b.try_get(), Err(ReadFault::ComputedPanicked));
                            }
                        }}>"T1"</button>
                        <button aria:label="t2" on:click={move || {
                            show_branch.set(false);
                        }}>"T2"</button>
                        <button aria:label="probe" on:click={move || {
                            *after_dispose.borrow_mut() = Some(b.try_get());
                        }}>"Probe"</button>
                    </view>
                }
            }
        })
        .expect("mount cross-subtree disposal lift");

        app.click_label("t1").expect("t1");
        app.click_label("t2").expect("t2");
        app.click_label("probe").expect("probe");
        assert_eq!(
            *after_dispose.borrow(),
            Some(Ok(0)),
            "reverse_order={reverse_order}: disposing upstream Show-owned memo must wake b in both orders"
        );
    }
}

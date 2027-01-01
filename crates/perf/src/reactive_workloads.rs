//! 响应式内核高压微基准（ADR-0099）。
//!
//! 覆盖 4 类核心热路径与退化边界：
//! - `memo_clean_chain_1k`：1,000 层干净 Memo 链静默读取（验证 $O(N^2) \to O(N)$）；
//! - `diamond_early_cutoff_1k`：1,000 节点深菱形深度-1 相等截断（1 次重算、0 绑定求值）；
//! - `slider_drag_120hz`：`Signal<f64>` → 3 层 Memo → 3 个动态绑定 120 帧连续拖拽；
//! - `shared_signal_10k_churn`：10,000 行共享单一 Signal 的挂载 → 等值写 → 卸载全周期。

#![allow(unused_braces)]

use std::collections::BTreeMap;
use std::time::Instant;

use zenui_macro::{component, view};

use crate::alloc;
use crate::harness::{
    Counters, PerfResult, SampleSet, TurnSample, WindowHarness, clock_probe, duration_ns, fail,
    put, refresh_clean, repeat,
};
use crate::workloads::Measurement;
use crate::zenui::prelude::*;

fn limits(entries: &[(&str, u64)]) -> BTreeMap<String, u64> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), *value))
        .collect()
}

const CHAIN_DEPTH: usize = 1_000;
const DIAMOND_LAYERS: usize = 100;
const DIAMOND_WIDTH: usize = 10;
const SLIDER_FRAMES: usize = 120;
const CHURN_ROWS: usize = 10_000;

#[component]
fn CleanChainBench() -> MountResult<MountPlan> {
    let root = signal(0_i64);
    let mut chain: Vec<Memo<i64>> = Vec::with_capacity(CHAIN_DEPTH);
    let first = memo(move || root.get() + 1);
    chain.push(first);
    for index in 1..CHAIN_DEPTH {
        let prev = chain[index - 1];
        chain.push(memo(move || prev.get() + 1));
    }
    let tail = chain[CHAIN_DEPTH - 1];
    let display = memo(move || tail.get().to_string());
    let read_chain = chain;

    view! {
        <view>
            <text>{display}</text>
            <button
                aria:label="read"
                on:click={move || {
                    let mut acc = 0_i64;
                    for item in &read_chain {
                        acc = acc.wrapping_add(item.get());
                    }
                    std::hint::black_box(acc);
                }}
            >"Read"</button>
        </view>
    }
}

pub(crate) fn memo_clean_chain_1k() -> PerfResult<Measurement> {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| view! { <CleanChainBench /> })
        .map_err(|error| fail(error.to_string()))?;
    let mut harness = WindowHarness::new(app, window, false)?;
    let read_btn = harness.labeled_node("read")?;
    let samples = SampleSet::run(|| {
        repeat(4, || {
            let mut sample = harness.measure(|app| {
                app.click_node(read_btn)
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })?;
            put(&mut sample.counters, "clean_reads", CHAIN_DEPTH as u64);
            Ok(sample)
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("bindings_evaluated", 0),
            ("memo_recomputed", 0),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("changed_turns", 0),
            ("revision_advanced", 0),
            ("mounted_nodes_growth", 0),
            ("allocations", 192),
        ]),
        times_ns: samples.times_ns,
        repeats: 4,
        clock_ns: samples.clock_ns,
        notes: vec![format!(
            "{CHAIN_DEPTH}-deep clean memo chain read in a single turn; O(1) clean read avoids O(N^2) upstream walks"
        )],
    })
}

#[component]
fn DiamondCutoffBench() -> MountResult<MountPlan> {
    let src = signal(0_u64);
    // 百万次递增内恒为 0，在深度 1 触发早截断。
    let gate = memo(move || (src.get() / 1_000_000) as i64);

    let mut prev_layer: Vec<Memo<i64>> = (0..DIAMOND_WIDTH)
        .map(|lane| memo(move || gate.get() + lane as i64))
        .collect();
    for _ in 1..DIAMOND_LAYERS {
        let mut next_layer = Vec::with_capacity(DIAMOND_WIDTH);
        for lane in 0..DIAMOND_WIDTH {
            let left = prev_layer[lane];
            let right = prev_layer[(lane + 1) % DIAMOND_WIDTH];
            next_layer.push(memo(move || left.get() ^ right.get() ^ gate.get()));
        }
        prev_layer = next_layer;
    }
    let sink = memo(move || {
        prev_layer
            .iter()
            .fold(0_i64, |acc, m| acc.wrapping_add(m.get()))
    });
    let display = memo(move || sink.get().to_string());

    view! {
        <view>
            <text>{display}</text>
            <button
                aria:label="bump"
                on:click={move || src.set(src.get().wrapping_add(1))}
            >"Bump"</button>
        </view>
    }
}

pub(crate) fn diamond_early_cutoff_1k() -> PerfResult<Measurement> {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| view! { <DiamondCutoffBench /> })
        .map_err(|error| fail(error.to_string()))?;
    let mut harness = WindowHarness::new(app, window, false)?;
    let bump_btn = harness.labeled_node("bump")?;
    let samples = SampleSet::run(|| {
        repeat(8, || {
            harness.measure(|app| {
                app.click_node(bump_btn)
                    .map_err(|error| fail(error.to_string()))?;
                Ok(())
            })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("bindings_evaluated", 0),
            ("memo_recomputed", 1),
            ("snapshot_roots_built", 0),
            ("snapshot_nodes_rebuilt", 0),
            ("changed_turns", 0),
            ("revision_advanced", 0),
            ("mounted_nodes_growth", 0),
            ("allocations", 192),
        ]),
        times_ns: samples.times_ns,
        repeats: 8,
        clock_ns: samples.clock_ns,
        notes: vec![format!(
            "{}x{} diamond DAG behind a depth-1 early-cutoff gate; only 1 memo recomputes",
            DIAMOND_LAYERS, DIAMOND_WIDTH
        )],
    })
}

#[component]
fn SliderDragBench() -> MountResult<MountPlan> {
    let pos = signal(0.0_f64);
    let norm = memo(move || (pos.get() / 200.0).clamp(0.0, 1.0));
    let snapped = memo(move || (norm.get() * 100.0).round());
    let width = memo(move || crate::zenui::style::Length::percent(snapped.get() as f32));
    let opacity =
        memo(move || crate::zenui::style::Opacity::percent(50 + (snapped.get() as u8 / 2)));
    let at_edge = memo(move || snapped.get() <= 0.0 || snapped.get() >= 100.0);

    view! {
        <view>
            <view
                style:width={width}
                style:opacity={opacity}
            >
                <button aria:label="thumb" disabled={at_edge}>"Thumb"</button>
            </view>
            <button
                aria:label="step"
                on:click={move || {
                    let next = pos.get() + 1.5;
                    pos.set(if next >= 200.0 { next - 200.0 } else { next });
                }}
            >"Step"</button>
        </view>
    }
}

pub(crate) fn slider_drag_120hz() -> PerfResult<Measurement> {
    let mut app = Runtime::new();
    app.mount(|| view! { <SliderDragBench /> })
        .map_err(|error| fail(error.to_string()))?;
    refresh_clean(&mut app)?;
    let step_btn = app
        .presentation()
        .map_err(|error| fail(error.to_string()))?
        .find_label("step")
        .map(|el| el.id())
        .ok_or_else(|| fail("slider_drag_120hz must mount step button"))?;

    let samples = SampleSet::run(|| {
        repeat(SLIDER_FRAMES, || {
            let memos_before = app.memo_recomputes();
            let bindings_before = app.binding_evaluations();
            let allocs_before = alloc::allocations();
            let live_before = alloc::live_bytes();
            let started = Instant::now();
            app.click_node(step_btn)
                .map_err(|error| fail(error.to_string()))?;
            let elapsed = started.elapsed();
            let mut counters = Counters::new();
            put(
                &mut counters,
                "memo_recomputed",
                app.memo_recomputes().saturating_sub(memos_before),
            );
            put(
                &mut counters,
                "bindings_evaluated",
                app.binding_evaluations().saturating_sub(bindings_before),
            );
            put(
                &mut counters,
                "allocations",
                alloc::allocations().saturating_sub(allocs_before),
            );
            put(
                &mut counters,
                "live_bytes_growth",
                alloc::live_bytes().saturating_sub(live_before),
            );
            Ok(TurnSample { elapsed, counters })
        })
    })?;
    Ok(Measurement {
        counters: samples.max,
        limits: limits(&[
            ("memo_recomputed", 5),
            ("bindings_evaluated", 3),
            ("allocations", 256),
        ]),
        times_ns: samples.times_ns,
        repeats: SLIDER_FRAMES,
        clock_ns: samples.clock_ns,
        notes: vec![format!(
            "{SLIDER_FRAMES} consecutive headless slider drag frames (Signal<f64> -> inline memos -> 3 inline bindings)"
        )],
    })
}

use crate::bench_store::{BenchFilter, BenchRow, BenchStore};

#[component]
fn SharedChurnBench(store: BenchStore, shared: Signal<String>) -> MountResult<MountPlan> {
    let open = signal(false);
    let store_vis = store.clone();
    let visible = memo(move || store_vis.rows(BenchFilter::All));
    let store_seed = store.clone();
    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    store_seed.insert_batch((0..CHURN_ROWS).map(|index| format!("r{index:05}")));
                }}
            >"Seed"</button>
            <button aria:label="open" on:click={move || open.set(true)}>"Open"</button>
            <button aria:label="close" on:click={move || open.set(false)}>"Close"</button>
            <button aria:label="equal" on:click={move || shared.set(shared.get())}>"Equal"</button>
            <Show when={open}>
                <view>
                    <For each={visible} store={store.clone()} key={|row: &BenchRow| row.id}>
                        {move |_row: RowView<BenchRow>| {
                            let value = shared;
                            view! { <view><text>{value}</text></view> }
                        }}
                    </For>
                </view>
            </Show>
        </view>
    }
}

pub(crate) fn shared_signal_10k_churn() -> PerfResult<Measurement> {
    let mut app = Runtime::new();
    app.mount(|| {
        let store = BenchStore::new();
        let shared = signal(String::from("shared"));
        view! { <SharedChurnBench store={store} shared={shared} /> }
    })
    .map_err(|error| fail(error.to_string()))?;
    app.click_label("seed")
        .map_err(|error| fail(error.to_string()))?;
    refresh_clean(&mut app)?;
    let snapshot = app
        .presentation()
        .map_err(|error| fail(error.to_string()))?;
    let open_btn = snapshot
        .find_label("open")
        .map(|el| el.id())
        .ok_or_else(|| fail("missing open button"))?;
    let close_btn = snapshot
        .find_label("close")
        .map(|el| el.id())
        .ok_or_else(|| fail("missing close button"))?;
    let equal_btn = snapshot
        .find_label("equal")
        .map(|el| el.id())
        .ok_or_else(|| fail("missing equal button"))?;

    // 预热一次，使 Vec 缓冲稳定在高水位，区分一次性扩容与每轮真实分配。
    app.click_node(open_btn)
        .map_err(|error| fail(error.to_string()))?;
    app.click_node(equal_btn)
        .map_err(|error| fail(error.to_string()))?;
    app.click_node(close_btn)
        .map_err(|error| fail(error.to_string()))?;

    let mut counters = Counters::new();
    let mut mount_ns = u64::MAX;
    let mut equal_ns = u64::MAX;
    let mut unmount_ns = u64::MAX;
    let mut mount_allocs = 0_u64;
    let mut equal_allocs = 0_u64;
    let mut unmount_allocs = 0_u64;
    let mut equal_bindings = 0_u64;
    let mut mounted_live_bytes = 0_u64;
    let mut unmounted_live_bytes = 0_u64;

    for _ in 0..3 {
        let base_live = alloc::live_bytes();
        let a0 = alloc::allocations();
        let t0 = Instant::now();
        app.click_node(open_btn)
            .map_err(|error| fail(error.to_string()))?;
        mount_ns = mount_ns.min(duration_ns(t0.elapsed()));
        mount_allocs = mount_allocs.max(alloc::allocations().saturating_sub(a0));
        mounted_live_bytes = mounted_live_bytes.max(alloc::live_bytes().saturating_sub(base_live));

        let b0 = app.binding_evaluations();
        let a1 = alloc::allocations();
        let t1 = Instant::now();
        app.click_node(equal_btn)
            .map_err(|error| fail(error.to_string()))?;
        equal_ns = equal_ns.min(duration_ns(t1.elapsed()));
        equal_allocs = equal_allocs.max(alloc::allocations().saturating_sub(a1));
        equal_bindings = equal_bindings.max(app.binding_evaluations().saturating_sub(b0));

        let a2 = alloc::allocations();
        let t2 = Instant::now();
        app.click_node(close_btn)
            .map_err(|error| fail(error.to_string()))?;
        unmount_ns = unmount_ns.min(duration_ns(t2.elapsed()));
        unmount_allocs = unmount_allocs.max(alloc::allocations().saturating_sub(a2));
        unmounted_live_bytes =
            unmounted_live_bytes.max(alloc::live_bytes().saturating_sub(base_live));
    }

    put(&mut counters, "mount_ns", mount_ns);
    put(&mut counters, "mount_allocations", mount_allocs);
    put(&mut counters, "mounted_live_bytes", mounted_live_bytes);
    put(&mut counters, "equal_write_ns", equal_ns);
    put(&mut counters, "equal_write_allocations", equal_allocs);
    put(&mut counters, "equal_write_bindings", equal_bindings);
    put(&mut counters, "unmount_ns", unmount_ns);
    put(&mut counters, "unmount_allocations", unmount_allocs);
    put(&mut counters, "unmounted_live_bytes", unmounted_live_bytes);

    Ok(Measurement {
        counters,
        limits: limits(&[("equal_write_bindings", 0), ("unmounted_live_bytes", 0)]),
        times_ns: Vec::new(),
        repeats: 0,
        clock_ns: clock_probe(),
        notes: vec![format!(
            "{CHURN_ROWS} unwindowed rows bound to one shared Signal: mount -> equal write -> unmount churn"
        )],
    })
}

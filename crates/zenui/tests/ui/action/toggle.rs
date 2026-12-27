//! 无样式 `Toggle` / `ToggleGroup` 与 `zenui::shadcn` 皮肤的受控/非受控、
//! 取消链、roving 焦点、UIA Toggle 与禁用矩阵。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::shadcn::{
    Toggle as ShadcnToggle, ToggleGroup as ShadcnToggleGroup,
    ToggleGroupItem as ShadcnToggleGroupItem, ToggleGroupStyle, ToggleSize, ToggleVariant,
};
use zenui::style::Direction;
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{
    Toggle, ToggleController, ToggleGroup, ToggleGroupContext, ToggleGroupController,
    ToggleGroupOrientation, ToggleGroupValue, ToggleValue,
};

use super::support::{alt_key, click_pointer, label_id, repeat_key, snapshot};

fn keydown(runtime: &mut Runtime, node: NodeId, key: Key) {
    runtime
        .dispatch_intent(Intent::keydown(node, key, Modifiers::default()))
        .expect("keydown intent");
}

#[test]
fn uncontrolled_toggle_is_unstyled_native_button_with_toggle_semantics() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                view! {
                    <Toggle
                        aria:label="Pin"
                        access-key="p"
                        pressed={false}
                        on_pressed_change={move |next: bool, _: ChangeDetails| log.borrow_mut().push(next)}
                    >
                        "Pin"
                    </Toggle>
                }
            }
        })
        .expect("mount");
    let node = label_id(&runtime, "Pin");

    {
        let presenting = snapshot(&runtime);
        let toggle = presenting.find_label("Pin").expect("toggle");
        assert_eq!(toggle.tag(), "button");
        assert_eq!(
            toggle.attr("type").and_then(SnapshotAttr::as_text),
            Some("button")
        );
        assert!(
            toggle.style_set().is_empty(),
            "zenui::ui::Toggle must carry zero default visual styles"
        );
        assert!(!toggle.pressed());
        assert_eq!(toggle.toggle_state(), Some(false));
        assert!(toggle.semantics().has_action(SnapshotAction::Click));
        assert!(toggle.semantics().has_action(SnapshotAction::Change));
    }

    click_pointer(&mut runtime, node, 0);
    assert_eq!(*log.borrow(), [true]);
    {
        let presenting = snapshot(&runtime);
        let toggle = presenting.find_label("Pin").expect("toggle");
        assert!(toggle.pressed());
        assert_eq!(toggle.toggle_state(), Some(true));
    }

    runtime.focus_node(node).expect("focus");
    keydown(&mut runtime, node, Key::Enter);
    assert_eq!(*log.borrow(), [true, false], "Enter toggles once");

    repeat_key(&mut runtime, node, Key::Enter);
    assert_eq!(*log.borrow(), [true, false], "key repeat does not toggle");

    keydown(&mut runtime, node, Key::Space);
    assert_eq!(
        *log.borrow(),
        [true, false],
        "Space does not toggle on keydown"
    );
    runtime
        .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(*log.borrow(), [true, false, true], "Space toggles on keyup");

    runtime.change_node(node, false).expect("UIA toggle");
    assert_eq!(*log.borrow(), [true, false, true, false]);

    alt_key(&mut runtime, node, 'p');
    assert_eq!(*log.borrow(), [true, false, true, false, true]);
}

#[component]
fn ControlledToggle(proposals: Rc<RefCell<Vec<bool>>>, converge: bool) -> MountResult<MountPlan> {
    let pressed = signal(false);
    view! {
        <Toggle
            aria:label="Pin"
            pressed={pressed}
            on_pressed_change={move |next: bool, _: ChangeDetails| {
                proposals.borrow_mut().push(next);
                if converge {
                    pressed.set(next);
                }
            }}
        />
    }
}

fn controlled_proposals(converge: bool) -> (Runtime, Rc<RefCell<Vec<bool>>>, NodeId) {
    let proposals = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let proposals = Rc::clone(&proposals);
            move || view! { <ControlledToggle proposals={proposals} converge={converge} /> }
        })
        .expect("mount");
    let node = label_id(&runtime, "Pin");
    (runtime, proposals, node)
}

#[test]
fn a_controlled_toggle_converges_or_stays_authoritative_when_ignored() {
    let (mut runtime, proposals, node) = controlled_proposals(true);
    click_pointer(&mut runtime, node, 0);
    assert_eq!(*proposals.borrow(), [true]);
    assert!(
        snapshot(&runtime)
            .find_label("Pin")
            .expect("toggle")
            .pressed()
    );

    let (mut runtime, proposals, node) = controlled_proposals(false);
    click_pointer(&mut runtime, node, 0);
    assert_eq!(*proposals.borrow(), [true]);
    let presenting = snapshot(&runtime);
    let toggle = presenting.find_label("Pin").expect("toggle");
    assert!(!toggle.pressed());
    assert_eq!(toggle.toggle_state(), Some(false));

    runtime.change_node(node, true).expect("UIA toggle");
    assert_eq!(*proposals.borrow(), [true, true]);
    assert!(
        !snapshot(&runtime)
            .find_label("Pin")
            .expect("toggle")
            .pressed()
    );
}

#[test]
fn hard_disabled_and_focusable_when_disabled_toggle_block_activation() {
    let calls = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let calls = Rc::clone(&calls);
            move || {
                let calls_hard = Rc::clone(&calls);
                let calls_soft = Rc::clone(&calls);
                view! {
                    <view>
                        <Toggle
                            aria:label="HardDisabled"
                            access-key="h"
                            pressed={true}
                            disabled={true}
                            on_pressed_change={move |_: bool, _: ChangeDetails| {
                                calls_hard.set(calls_hard.get() + 1);
                            }}
                        />
                        <Toggle
                            aria:label="SoftDisabled"
                            pressed={false}
                            disabled={true}
                            focusable_when_disabled={true}
                            on_pressed_change={move |_: bool, _: ChangeDetails| {
                                calls_soft.set(calls_soft.get() + 1);
                            }}
                        />
                    </view>
                }
            }
        })
        .expect("mount");

    let hard = label_id(&runtime, "HardDisabled");
    let soft = label_id(&runtime, "SoftDisabled");
    assert!(runtime.focus_node(hard).is_err());
    runtime
        .focus_node(soft)
        .expect("focusable_when_disabled stays focusable");
    let _ = runtime.click_node(hard);
    let _ = runtime.click_node(soft);
    let _ = runtime.keydown_node(soft, Key::Enter);
    let _ = runtime.change_node(hard, false);
    let _ = runtime.change_node(soft, true);
    alt_key(&mut runtime, hard, 'h');
    assert_eq!(calls.get(), 0);
    let snap = snapshot(&runtime);
    assert!(snap.find_label("HardDisabled").expect("hard").disabled());
    assert!(snap.find_label("HardDisabled").expect("hard").pressed());
    assert!(
        snap.find_label("SoftDisabled")
            .expect("soft")
            .aria_disabled()
    );
    assert!(!snap.find_label("SoftDisabled").expect("soft").pressed());
}

#[test]
fn toggle_group_supports_single_multiple_cancel_chain_roving_and_controllers() {
    let group_log: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let cancel_item = Rc::new(Cell::new(false));
    let standalone_ctrl = ToggleController::new();
    let group_ctrl = ToggleGroupController::new();
    type ToggleCtrlRead = (Option<bool>, Option<Vec<String>>);
    let ctrl_reads: Rc<RefCell<Vec<ToggleCtrlRead>>> = Rc::new(RefCell::new(Vec::new()));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let group_log = Rc::clone(&group_log);
            let cancel_item = Rc::clone(&cancel_item);
            let standalone_ctrl = standalone_ctrl.clone();
            let group_ctrl = group_ctrl.clone();
            let ctrl_reads = Rc::clone(&ctrl_reads);
            move || {
                let multi_ctx = ToggleGroupContext::builder(ToggleGroupValue::from(&["bold"][..]))
                    .multiple(true)
                    .direction(Direction::Rtl)
                    .on_value_change({
                        let group_log = Rc::clone(&group_log);
                        move |values: Vec<String>, _: ChangeDetails| {
                            group_log.borrow_mut().push(values);
                        }
                    })
                    .build();
                let single_ctx = ToggleGroupContext::builder(ToggleGroupValue::single("left"))
                    .multiple(false)
                    .deselectable(false)
                    .orientation(ToggleGroupOrientation::Vertical)
                    .build();
                let cancel_flag = Rc::clone(&cancel_item);
                let sc_run = standalone_ctrl.clone();
                let gc_run = group_ctrl.clone();
                let reads_run = Rc::clone(&ctrl_reads);
                let sc_snap = standalone_ctrl.clone();
                let gc_snap = group_ctrl.clone();
                let reads_snap = Rc::clone(&ctrl_reads);
                view! {
                    <view>
                        <Toggle
                            aria:label="Standalone"
                            pressed={ToggleValue::from(false)}
                            controller={standalone_ctrl}
                        />
                        <ToggleGroup
                            aria:label="Formatting"
                            context={multi_ctx}
                            controller={group_ctrl}
                        >
                            <Toggle group={multi_ctx} value={String::from("bold")} aria:label="Bold">"B"</Toggle>
                            <Toggle
                                group={multi_ctx}
                                value={String::from("italic")}
                                aria:label="Italic"
                                on_pressed_change={move |_: bool, details: ChangeDetails| {
                                    if cancel_flag.get() {
                                        details.cancel();
                                    }
                                }}
                            >"I"</Toggle>
                            <Toggle group={multi_ctx} value={String::from("underline")} aria:label="Underline">"U"</Toggle>
                        </ToggleGroup>
                        <ToggleGroup aria:label="Align" context={single_ctx}>
                            <Toggle group={single_ctx} value={String::from("left")} aria:label="Left">"L"</Toggle>
                            <Toggle group={single_ctx} value={String::from("right")} aria:label="Right">"R"</Toggle>
                        </ToggleGroup>
                        <button
                            aria:label="DriveToggleControllers"
                            on:click={move |_| {
                                let before = (sc_run.is_pressed(), gc_run.values());
                                assert!(sc_run.toggle());
                                let after = (sc_run.is_pressed(), gc_run.values());
                                reads_run.borrow_mut().push(before);
                                reads_run.borrow_mut().push(after);
                            }}
                        >"Drive"</button>
                        <button
                            aria:label="ReadToggleControllers"
                            on:click={move |_| {
                                reads_snap
                                    .borrow_mut()
                                    .push((sc_snap.is_pressed(), gc_snap.values()));
                            }}
                        >"Read"</button>
                    </view>
                }
            }
        })
        .expect("mount");

    // 1. 独立与组控制器均已挂载并可在合法 turn 内命令式读写。
    assert!(standalone_ctrl.is_attached());
    assert!(group_ctrl.is_attached());
    runtime
        .click_label("DriveToggleControllers")
        .expect("drive toggle controllers");
    assert_eq!(
        *ctrl_reads.borrow(),
        vec![
            (Some(false), Some(vec![String::from("bold")])),
            (Some(true), Some(vec![String::from("bold")])),
        ]
    );
    assert!(
        snapshot(&runtime)
            .find_label("Standalone")
            .expect("standalone")
            .pressed()
    );

    // 2. 成员 on_pressed_change cancel 阻断组值变化。
    cancel_item.set(true);
    let italic = label_id(&runtime, "Italic");
    click_pointer(&mut runtime, italic, 0);
    assert!(
        group_log.borrow().is_empty(),
        "item cancel must abort group change"
    );
    runtime
        .click_label("ReadToggleControllers")
        .expect("read after cancel");
    assert_eq!(
        ctrl_reads.borrow().last().and_then(|(_, v)| v.clone()),
        Some(vec![String::from("bold")])
    );

    // 3. 解除取消后多选按文档序归整（先点 Underline 再点 Italic）。
    cancel_item.set(false);
    let underline = label_id(&runtime, "Underline");
    click_pointer(&mut runtime, underline, 50);
    click_pointer(&mut runtime, italic, 100);
    runtime
        .click_label("ReadToggleControllers")
        .expect("read after multi");
    assert_eq!(
        ctrl_reads.borrow().last().and_then(|(_, v)| v.clone()),
        Some(vec![
            String::from("bold"),
            String::from("italic"),
            String::from("underline"),
        ]),
        "multi-select values are normalized in document order"
    );

    // 4. RTL 水平 roving：ArrowLeft 向后移动到下一个项。
    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus bold");
    runtime
        .keydown_node(bold, Key::ArrowLeft)
        .expect("rtl next");
    assert_eq!(
        runtime.focused().and_then(|f| f.label),
        Some(String::from("Italic"))
    );

    // 5. 单选 deselectable=false：再次点击已选中的 Left 不会清空。
    let left = label_id(&runtime, "Left");
    click_pointer(&mut runtime, left, 150);
    assert!(
        snapshot(&runtime)
            .find_label("Left")
            .expect("left")
            .pressed()
    );
    let right = label_id(&runtime, "Right");
    click_pointer(&mut runtime, right, 200);
    let snap = snapshot(&runtime);
    assert!(!snap.find_label("Left").expect("left").pressed());
    assert!(snap.find_label("Right").expect("right").pressed());
}

#[test]
fn shadcn_toggle_and_toggle_group_publish_slots_variants_and_spacing() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let ctx = ToggleGroupContext::new(ToggleGroupValue::single("a"));
            let style = ToggleGroupStyle::new()
                .variant(ToggleVariant::Outline)
                .size(ToggleSize::Sm)
                .spacing(0);
            view! {
                <view>
                    <ShadcnToggle
                        aria:label="SkinToggle"
                        variant={ToggleVariant::Outline}
                        size={ToggleSize::Lg}
                        pressed={false}
                    >
                        "Skin"
                    </ShadcnToggle>
                    <ShadcnToggleGroup
                        aria:label="SkinGroup"
                        context={ctx}
                        style_config={style}
                    >
                        <ShadcnToggleGroupItem context={ctx} value="a" style_config={style} aria:label="ItemA">"A"</ShadcnToggleGroupItem>
                        <ShadcnToggleGroupItem context={ctx} value="b" style_config={style} aria:label="ItemB">"B"</ShadcnToggleGroupItem>
                    </ShadcnToggleGroup>
                </view>
            }
        })
        .expect("mount");

    let snap = snapshot(&runtime);
    let skin_toggle = snap.find_label("SkinToggle").expect("skin toggle");
    assert_eq!(
        skin_toggle
            .attr("data-slot")
            .and_then(SnapshotAttr::as_text),
        Some("toggle")
    );
    assert_eq!(
        skin_toggle
            .attr("data-variant")
            .and_then(SnapshotAttr::as_text),
        Some("outline")
    );
    assert_eq!(
        skin_toggle
            .attr("data-size")
            .and_then(SnapshotAttr::as_text),
        Some("lg")
    );
    assert!(!skin_toggle.style_set().is_empty());

    let group = snap.find_label("SkinGroup").expect("skin group");
    assert_eq!(
        group.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("toggle-group")
    );
    assert_eq!(
        group.attr("data-spacing").and_then(SnapshotAttr::as_text),
        Some("0")
    );
    let item_b = snap.find_label("ItemB").expect("item b");
    assert_eq!(
        item_b.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("toggle-group-item")
    );
    let item_b_id = item_b.id();
    click_pointer(&mut runtime, item_b_id, 0);
    assert!(
        snapshot(&runtime)
            .find_label("ItemB")
            .expect("item b")
            .pressed()
    );
}

#[test]
fn toggle_group_initial_pressed_tab_stop_dynamic_document_order_no_inversion_and_gates() {
    // 1. 非首项初始按下时，唯一初始 tab stop 落在已按下项而非首项。
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount(|| {
        let ctx = ToggleGroupContext::new(ToggleGroupValue::single("b"));
        view! {
            <ToggleGroup context={ctx} aria:label="InitStop">
                <Toggle group={ctx} value={String::from("a")} aria:label="ItemA">"A"</Toggle>
                <Toggle group={ctx} value={String::from("b")} aria:label="ItemB">"B"</Toggle>
            </ToggleGroup>
        }
    })
    .expect("mount");
    let _ = rt.settle_observations().expect("settle");
    let snap = snapshot(&rt);
    assert_eq!(
        snap.find_label("ItemA")
            .expect("a")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );
    assert_eq!(
        snap.find_label("ItemB")
            .expect("b")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );

    // 2. 动态前置插入成员：保持唯一 tab stop、文档序归整 values 与文档序方向键导航。
    let ctrl = ToggleGroupController::new();
    let mut dyn_rt = Runtime::with_clock(FakeClock::new());
    let observed_values: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    dyn_rt
        .mount({
            let ctrl = ctrl.clone();
            let observed_values = Rc::clone(&observed_values);
            move || {
                let show_a = signal(false);
                let vals = signal(vec![String::from("c")]);
                let ctx = ToggleGroupContext::builder(vals)
                    .multiple(true)
                    .on_value_change(move |next: Vec<String>, _| vals.set(next))
                    .build();
                let ctrl_read = ctrl.clone();
                view! {
                    <view>
                        <button aria:label="ShowA" on:click={move |_| show_a.set(true)}>"ShowA"</button>
                        <button
                            aria:label="ReadVals"
                            on:click={move |_| {
                                if let Some(v) = ctrl_read.values() {
                                    observed_values.borrow_mut().push(v);
                                }
                            }}
                        >"Read"</button>
                        <ToggleGroup context={ctx} controller={ctrl} aria:label="DynToggleGroup">
                            <Show when={move || show_a.get()}>
                                <Toggle group={ctx} value={String::from("a")} aria:label="DynA">"A"</Toggle>
                            </Show>
                            <Toggle group={ctx} value={String::from("b")} aria:label="DynB">"B"</Toggle>
                            <Toggle group={ctx} value={String::from("c")} aria:label="DynC">"C"</Toggle>
                        </ToggleGroup>
                    </view>
                }
            }
        })
        .expect("mount dyn");
    let _ = dyn_rt.settle_observations().expect("settle dyn0");
    dyn_rt.click_label("ShowA").expect("show a");
    let _ = dyn_rt.settle_observations().expect("settle show a");
    let a_id = label_id(&dyn_rt, "DynA");
    click_pointer(&mut dyn_rt, a_id, 10);
    dyn_rt.click_label("ReadVals").expect("read vals");
    assert_eq!(
        observed_values.borrow().last().cloned(),
        Some(vec![String::from("a"), String::from("c")]),
        "dynamically prepended Toggle must normalize ahead of later siblings in document order"
    );
    dyn_rt.focus_node(a_id).expect("focus dyn a");
    dyn_rt
        .keydown_node(a_id, Key::ArrowRight)
        .expect("arrow right from dyn a");
    assert_eq!(
        dyn_rt.focused().and_then(|f| f.label),
        Some(String::from("DynB"))
    );

    // 3. 成员 on_pressed_change 同步更新受控组值时不反向翻转。
    let mut sync_rt = Runtime::with_clock(FakeClock::new());
    sync_rt
        .mount(|| {
            let vals = signal(Vec::<String>::new());
            let ctx = ToggleGroupContext::builder(vals)
                .multiple(true)
                .on_value_change(move |next: Vec<String>, _| vals.set(next))
                .build();
            view! {
                <ToggleGroup context={ctx} aria:label="SyncGroup">
                    <Toggle
                        group={ctx}
                        value={String::from("x")}
                        aria:label="SyncX"
                        on_pressed_change={move |next: bool, _| {
                            if next {
                                vals.set(vec![String::from("x")]);
                            } else {
                                vals.set(Vec::new());
                            }
                        }}
                    >"X"</Toggle>
                </ToggleGroup>
            }
        })
        .expect("mount sync");
    let x_id = label_id(&sync_rt, "SyncX");
    click_pointer(&mut sync_rt, x_id, 0);
    assert!(
        snapshot(&sync_rt)
            .find_label("SyncX")
            .expect("sync x")
            .pressed(),
        "synchronous on_pressed_change updating group value must not invert toggle back off"
    );

    // 4. ToggleGroupController::set_values 尊重组禁用与单项禁用门控。
    let gate_ctrl = ToggleGroupController::new();
    let gate_results: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let mut gate_rt = Runtime::with_clock(FakeClock::new());
    gate_rt
        .mount({
            let gate_ctrl = gate_ctrl.clone();
            let gate_results = Rc::clone(&gate_results);
            move || {
                let group_dis = signal(false);
                let ctx = ToggleGroupContext::builder(ToggleGroupValue::single("a"))
                    .disabled(group_dis)
                    .build();
                let c_run = gate_ctrl.clone();
                view! {
                    <view>
                        <ToggleGroup context={ctx} controller={gate_ctrl} aria:label="GateGroup">
                            <Toggle group={ctx} value={String::from("a")} aria:label="GateA">"A"</Toggle>
                            <Toggle group={ctx} value={String::from("b")} disabled={true} aria:label="GateB">"B"</Toggle>
                        </ToggleGroup>
                        <button
                            aria:label="RunGateChecks"
                            on:click={move |_| {
                                gate_results.borrow_mut().push(c_run.set_values(&[String::from("b")]));
                                group_dis.set(true);
                                gate_results.borrow_mut().push(c_run.set_values(&[]));
                                group_dis.set(false);
                                gate_results.borrow_mut().push(c_run.set_values(&[]));
                            }}
                        >"Check"</button>
                    </view>
                }
            }
        })
        .expect("mount gate");
    gate_rt
        .click_label("RunGateChecks")
        .expect("run gate checks");
    assert_eq!(
        *gate_results.borrow(),
        vec![false, false, true],
        "set_values must reject disabled item and disabled group while allowing clear when enabled"
    );

    // 5. 重复键与省略/空键在挂载期显式返回 MountError::Component("Toggle")。
    let mut dup_rt = Runtime::with_clock(FakeClock::new());
    let dup_err = dup_rt
        .mount(|| {
            let ctx = ToggleGroupContext::new(ToggleGroupValue::single("a"));
            view! {
                <ToggleGroup context={ctx} aria:label="DupToggle">
                    <Toggle group={ctx} value={String::from("a")} aria:label="TA1">"1"</Toggle>
                    <Toggle group={ctx} value={String::from("a")} aria:label="TA2">"2"</Toggle>
                </ToggleGroup>
            }
        })
        .expect_err("duplicate toggle key must fail");
    assert!(matches!(dup_err, MountError::Component("Toggle")));

    let mut omitted_rt = Runtime::with_clock(FakeClock::new());
    let omitted_err = omitted_rt
        .mount(|| {
            let ctx = ToggleGroupContext::new(ToggleGroupValue::default());
            view! {
                <ToggleGroup context={ctx} aria:label="OmittedToggle">
                    <Toggle group={ctx} aria:label="MissingVal">"M"</Toggle>
                </ToggleGroup>
            }
        })
        .expect_err("omitted value on grouped Toggle must fail");
    assert!(matches!(omitted_err, MountError::Component("Toggle")));
}

#[test]
fn toggle_group_replacement_for_reorder_reentrant_disabled_and_live_poison_gates() {
    use zenui::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ToggleRow {
        key: &'static str,
    }
    impl Row for ToggleRow {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<ToggleRow> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &ToggleRow) -> bool {
            true
        }
    }

    // 1. 重入 disabled={ctx.is_pressed("a")} + `<Show>` 同键切换 + 动态重复拒绝。
    let ctrl = ToggleGroupController::new();
    let mut reent_rt = Runtime::with_clock(FakeClock::new());
    reent_rt
        .mount({
            let ctrl = ctrl.clone();
            move || {
                let vals = signal(Vec::<String>::new());
                let swap = signal(false);
                let extra_dup = signal(false);
                let ctx = ToggleGroupContext::builder(vals)
                    .multiple(true)
                    .on_value_change(move |v: Vec<String>, _| vals.set(v))
                    .build();
                let a_pressed = ctx.is_pressed("a");
                let c_set = ctrl.clone();
                view! {
                    <view>
                        <button aria:label="SwapToggle" on:click={move |_| swap.set(true)}>"Swap"</button>
                        <button aria:label="DupToggleBtn" on:click={move |_| extra_dup.set(true)}>"Dup"</button>
                        <button aria:label="SetValsBtn" on:click={move |_| {
                            let _ = c_set.set_values(&[String::from("a")]);
                        }}>"Set"</button>
                        <ToggleGroup context={ctx} controller={ctrl} aria:label="ReentGroup">
                            <Show
                                when={move || swap.get()}
                                fallback={move || view! { <Toggle group={ctx} value={String::from("a")} aria:label="OldA">"A"</Toggle> }}
                            >
                                <Toggle group={ctx} value={String::from("a")} aria:label="NewA">"A+"</Toggle>
                            </Show>
                            <Toggle group={ctx} value={String::from("b")} aria:label="ItemB">"B"</Toggle>
                            <Toggle group={ctx} value={String::from("c")} disabled={a_pressed} aria:label="ItemC">"C"</Toggle>
                            <Show when={move || extra_dup.get()}>
                                <Toggle group={ctx} value={String::from("b")} aria:label="DupB">"DupB"</Toggle>
                            </Show>
                        </ToggleGroup>
                    </view>
                }
            }
        })
        .expect("mount reentrant toggle group");

    let a_id = label_id(&reent_rt, "OldA");
    click_pointer(&mut reent_rt, a_id, 0);
    let snap = snapshot(&reent_rt);
    assert!(snap.find_label("OldA").expect("a").pressed());
    assert_eq!(
        snap.find_label("ItemC")
            .expect("c")
            .semantics()
            .state(SnapshotState::AriaDisabled),
        Some(true),
        "ItemC disabled={{ctx.is_pressed(\"a\")}} must update aria-disabled without BorrowMutError"
    );

    let swap_report = reent_rt.click_label("SwapToggle").expect("swap toggle");
    assert!(
        swap_report.errors().is_empty(),
        "valid Show branch swap reusing Toggle key must succeed: {:?}",
        swap_report.errors()
    );
    let snap = snapshot(&reent_rt);
    assert!(snap.find_label("NewA").is_some());
    assert!(snap.find_label("OldA").is_none());

    // 方向键导航与 controller.set_values 均无 BorrowMutError。
    let new_a = label_id(&reent_rt, "NewA");
    reent_rt.focus_node(new_a).expect("focus NewA");
    keydown(&mut reent_rt, new_a, Key::ArrowRight);
    assert_eq!(
        reent_rt.focused().and_then(|f| f.label),
        Some(String::from("ItemB"))
    );
    let set_report = reent_rt.click_label("SetValsBtn").expect("set_values");
    assert!(set_report.errors().is_empty());

    let dup_report = reent_rt.click_label("DupToggleBtn").expect("dup toggle");
    assert!(
        !dup_report.errors().is_empty(),
        "dynamic duplicate Toggle key must be rejected"
    );

    // 2. Keyed `<For>` 纯重排与原子行替换：同一 turn 自动重算 values() 文档序与唯一 tab stop。
    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store.insert(ToggleRow { key: "a" }).expect("a");
    let (id_b, _) = store.insert(ToggleRow { key: "b" }).expect("b");
    let (id_c, _) = store.insert(ToggleRow { key: "c" }).expect("c");

    let mut for_rt = Runtime::with_clock(FakeClock::new());
    for_rt
        .mount({
            let store = store.clone();
            move || {
                let ctx = ToggleGroupContext::builder(vec![String::from("a"), String::from("c")])
                    .multiple(true)
                    .build();
                let vals_read = ctx.values();
                let summary = memo(move || vals_read.clone().read_tracked().unwrap_or_default().join(","));
                let rows = store.rows(AllFilter).expect("rows");
                let store_reorder = store.clone();
                let store_replace = store.clone();
                view! {
                    <view>
                        <text aria:label="OrderSummary">{summary}</text>
                        <button aria:label="ReorderTG" on:click={move |_| {
                            let _ = store_reorder.reorder(&[id_c, id_b, id_a]);
                        }}>"Reorder"</button>
                        <button aria:label="ReplaceTGB" on:click={move |_| {
                            let _ = store_replace.transaction(|txn| {
                                txn.remove(id_b)?;
                                txn.insert(ToggleRow { key: "b" })?;
                                Ok::<(), zenui::model::StoreError>(())
                            });
                        }}>"ReplaceB"</button>
                        <ToggleGroup context={ctx} aria:label="ForToggleGroup">
                            <For each={rows} key={|r: &ToggleRow| r.key}>
                                {move |row: RowView<ToggleRow>| {
                                    let val = row.key();
                                    let lbl = match val {
                                        "a" => "TGA",
                                        "c" => "TGC",
                                        _ => if row.id() == id_b { "TGB" } else { "TGBNew" },
                                    };
                                    view! {
                                        <Toggle group={ctx} value={val.to_owned()} aria:label={once(lbl.to_owned())}>
                                            {once(lbl.to_owned())}
                                        </Toggle>
                                    }
                                }}
                            </For>
                        </ToggleGroup>
                    </view>
                }
            }
        })
        .expect("mount for toggle group");

    let _ = for_rt.settle_observations().expect("initial settle");
    assert!(for_rt.texts().iter().any(|t| t == "a,c"));
    assert_eq!(
        snapshot(&for_rt)
            .find_label("TGA")
            .expect("TGA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );

    // 纯重排 `[a, b, c] -> [c, b, a]`：同一 turn 更新 `values()` 为 `c,a` 且 tab stop 移至 `TGC`！
    for_rt
        .click_label("ReorderTG")
        .expect("reorder toggle group");
    assert!(
        for_rt.texts().iter().any(|t| t == "c,a"),
        "ToggleGroupContext::values() must reorder to document order in same turn: {:?}",
        for_rt.texts()
    );
    let snap = snapshot(&for_rt);
    assert_eq!(
        snap.find_label("TGC")
            .expect("TGC")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "ToggleGroup tab stop must follow reordered document-first pressed item"
    );
    assert_eq!(
        snap.find_label("TGA")
            .expect("TGA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );
    let c_id = snap.find_label("TGC").expect("TGC").id();
    for_rt.focus_node(c_id).expect("focus TGC");
    keydown(&mut for_rt, c_id, Key::ArrowRight);
    assert_eq!(
        for_rt.focused().and_then(|f| f.label),
        Some(String::from("TGB"))
    );

    let replace_report = for_rt.click_label("ReplaceTGB").expect("replace b");
    assert!(
        replace_report.errors().is_empty(),
        "atomic For row replacement reusing Toggle key must succeed: {:?}",
        replace_report.errors()
    );
    assert!(snapshot(&for_rt).find_label("TGBNew").is_some());

    // 3. 毒化 Memo<bool> 在独立与分组 Toggle 上均 fail-closed 且可恢复。
    let mut poison_rt = Runtime::with_clock(FakeClock::new());
    poison_rt
        .mount(|| {
            let boom = signal(false);
            let bad_dis = memo(move || {
                if boom.get() {
                    panic!("toggle disabled boom");
                }
                false
            });
            let ctx = ToggleGroupContext::builder(ToggleGroupValue::single("x"))
                .disabled(Read::from(bad_dis))
                .build();
            view! {
                <view>
                    <button aria:label="PoisonToggle" on:click={move |_| boom.set(true)}>"Boom"</button>
                    <button aria:label="HealToggle" on:click={move |_| boom.set(false)}>"Heal"</button>
                    <Toggle pressed={false} disabled={bad_dis} aria:label="SoloPoison">"Solo"</Toggle>
                    <ToggleGroup context={ctx} aria:label="GroupPoison">
                        <Toggle group={ctx} value={String::from("x")} aria:label="ItemPoison">"X"</Toggle>
                    </ToggleGroup>
                </view>
            }
        })
        .expect("mount poison toggle");

    assert!(
        !snapshot(&poison_rt)
            .find_label("SoloPoison")
            .expect("solo")
            .disabled()
    );
    assert_eq!(
        snapshot(&poison_rt)
            .find_label("ItemPoison")
            .expect("item")
            .semantics()
            .state(SnapshotState::AriaDisabled),
        Some(false)
    );

    poison_rt.click_label("PoisonToggle").expect("poison");
    assert!(
        snapshot(&poison_rt)
            .find_label("SoloPoison")
            .expect("solo")
            .disabled()
    );
    assert_eq!(
        snapshot(&poison_rt)
            .find_label("ItemPoison")
            .expect("item")
            .semantics()
            .state(SnapshotState::AriaDisabled),
        Some(true)
    );

    poison_rt.click_label("HealToggle").expect("heal");
    assert!(
        !snapshot(&poison_rt)
            .find_label("SoloPoison")
            .expect("solo")
            .disabled()
    );
    assert_eq!(
        snapshot(&poison_rt)
            .find_label("ItemPoison")
            .expect("item")
            .semantics()
            .state(SnapshotState::AriaDisabled),
        Some(false)
    );
}

#[test]
fn toggle_group_show_swap_rollback_set_values_member_cancel_reentrant_cb_and_cached_read() {
    use zenui::ui::{BoolChange, StringsChange};

    // 1. `<Show>` 分支替换与失败拟议回滚保持 Toggle/ToggleGroup 控制器与宿主同步存活，
    // 且事件中读取缓存的 `ctx.values()` 零 CreationError。
    let solo_ctrl = ToggleController::new();
    let grp_ctrl = ToggleGroupController::new();
    let event_reads: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let solo_ctrl = solo_ctrl.clone();
        let grp_ctrl = grp_ctrl.clone();
        let event_reads = Rc::clone(&event_reads);
        move || {
            let swap = signal(false);
            let fail = signal(false);
            let ctx = ToggleGroupContext::builder(ToggleGroupValue::single("a"))
                .multiple(true)
                .build();
            let (s1, s2, s3) = (solo_ctrl.clone(), solo_ctrl.clone(), solo_ctrl.clone());
            let (g1, g2, g3) = (grp_ctrl.clone(), grp_ctrl.clone(), grp_ctrl.clone());
            let swap_show = zenui::view::Children::from(move || {
                let (s1, g1) = (s1.clone(), g1.clone());
                let (s2, g2) = (s2.clone(), g2.clone());
                Ok(MountPlan::new(vec![zenui::view::show(
                    swap,
                    move || {
                        let (s, g) = (s2.clone(), g2.clone());
                        view! {
                            <view>
                                <Toggle pressed={false} controller={s} aria:label="SoloNew">"N"</Toggle>
                                <ToggleGroup context={ctx} controller={g} aria:label="GrpNew">
                                    <Toggle group={ctx} value={String::from("a")} aria:label="NewA">"A"</Toggle>
                                    <Toggle group={ctx} value={String::from("b")} aria:label="NewB">"B"</Toggle>
                                </ToggleGroup>
                            </view>
                        }
                    },
                    Some(zenui::view::ChildrenFactory::from(move || {
                        let (s, g) = (s1.clone(), g1.clone());
                        view! {
                            <view>
                                <Toggle pressed={false} controller={s} aria:label="SoloOld">"O"</Toggle>
                                <ToggleGroup context={ctx} controller={g} aria:label="GrpOld">
                                    <Toggle group={ctx} value={String::from("a")} aria:label="OldA">"A"</Toggle>
                                    <Toggle group={ctx} value={String::from("b")} aria:label="OldB">"B"</Toggle>
                                </ToggleGroup>
                            </view>
                        }
                    })),
                )]))
            });
            let fail_show = zenui::view::Children::from(move || {
                let (s3, g3) = (s3.clone(), g3.clone());
                Ok(MountPlan::new(vec![zenui::view::show(
                    fail,
                    move || {
                        let (s, g) = (s3.clone(), g3.clone());
                        view! {
                            <view>
                                <Toggle pressed={false} controller={s} aria:label="SoloFail">"F"</Toggle>
                                <ToggleGroup context={ctx} controller={g} aria:label="GrpFail">
                                    <Toggle group={ctx} value={String::from("")} aria:label="BadEmpty">"Bad"</Toggle>
                                </ToggleGroup>
                            </view>
                        }
                    },
                    None,
                )]))
            });
            let reads = Rc::clone(&event_reads);
            view! {
                <view>
                    <button aria:label="SwapTg" on:click={move |_| swap.set(true)}>"Swap"</button>
                    <button aria:label="FailTg" on:click={move |_| fail.set(!fail.get())}>"Fail"</button>
                    <button
                        aria:label="ReadTgValues"
                        on:click={move |_| {
                            reads.borrow_mut().push(ctx.values().read_once().unwrap());
                        }}
                    >"Read"</button>
                    {swap_show}
                    {fail_show}
                    <button
                        aria:label="DriveTg"
                        on:click={move |_| {
                            assert!(solo_ctrl.is_attached() && grp_ctrl.is_attached());
                            assert!(solo_ctrl.toggle());
                            assert!(grp_ctrl.set_values(&[String::from("a"), String::from("b")]));
                        }}
                    >"Drive"</button>
                </view>
            }
        }
    })
    .expect("mount");

    let swap_rep = rt.click_label("SwapTg").expect("swap");
    assert!(swap_rep.errors().is_empty(), "{:?}", swap_rep.errors());
    let fail_rep = rt.click_label("FailTg").expect("fail");
    assert!(!fail_rep.errors().is_empty());
    assert!(solo_ctrl.is_attached() && grp_ctrl.is_attached());
    let _ = rt.click_label("FailTg").expect("clear fail");

    let drive_rep = rt.click_label("DriveTg").expect("drive");
    assert!(drive_rep.errors().is_empty(), "{:?}", drive_rep.errors());
    let read_rep = rt.click_label("ReadTgValues").expect("read");
    assert!(
        read_rep.errors().is_empty(),
        "cached ToggleGroupContext::values() in event handler must not produce CreationError: {:?}",
        read_rep.errors()
    );
    assert_eq!(
        *event_reads.borrow(),
        vec![vec![String::from("a"), String::from("b")]]
    );

    // 2. `ToggleGroupController::set_values` 按文档序先调成员 `on_pressed_change` 再调组 `on_value_change`，
    // 成员取消或重入回调均 fail-closed 中止提交。
    let call_order: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let cancel_b = Rc::new(Cell::new(true));
    let cancel_ctrl = ToggleGroupController::new();
    let set_results: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let mut cb_rt = Runtime::with_clock(FakeClock::new());
    cb_rt
        .mount({
            let call_order = Rc::clone(&call_order);
            let cancel_b = Rc::clone(&cancel_b);
            let cancel_ctrl = cancel_ctrl.clone();
            let set_results = Rc::clone(&set_results);
            move || {
                let order_g = Rc::clone(&call_order);
                let ctx = ToggleGroupContext::builder(ToggleGroupValue::default())
                    .multiple(true)
                    .on_value_change(StringsChange::new(move |_, _| {
                        order_g.borrow_mut().push("group");
                    }))
                    .build();
                let order_a = Rc::clone(&call_order);
                let order_b = Rc::clone(&call_order);
                let cb_flag = Rc::clone(&cancel_b);
                let ctrl_run = cancel_ctrl.clone();
                let res = Rc::clone(&set_results);
                view! {
                    <view>
                        <ToggleGroup context={ctx} controller={cancel_ctrl} aria:label="OrderGroup">
                            <Toggle
                                group={ctx}
                                value={String::from("a")}
                                aria:label="OrdA"
                                on_pressed_change={BoolChange::new(move |_, _| {
                                    order_a.borrow_mut().push("item:a");
                                })}
                            >"A"</Toggle>
                            <Toggle
                                group={ctx}
                                value={String::from("b")}
                                aria:label="OrdB"
                                on_pressed_change={BoolChange::new(move |_, details| {
                                    order_b.borrow_mut().push("item:b");
                                    if cb_flag.get() {
                                        details.cancel();
                                    }
                                })}
                            >"B"</Toggle>
                        </ToggleGroup>
                        <button
                            aria:label="CallSetValues"
                            on:click={move |_| {
                                let ok = ctrl_run
                                    .set_values(&[String::from("b"), String::from("a")]);
                                res.borrow_mut().push(ok);
                            }}
                        >"Set"</button>
                    </view>
                }
            }
        })
        .expect("mount set_values cancel");

    cb_rt.click_label("CallSetValues").expect("canceled set");
    assert_eq!(*set_results.borrow(), vec![false]);
    assert_eq!(*call_order.borrow(), vec!["item:a", "item:b"]);
    assert!(!snapshot(&cb_rt).find_label("OrdA").expect("a").pressed());
    assert!(!snapshot(&cb_rt).find_label("OrdB").expect("b").pressed());

    call_order.borrow_mut().clear();
    cancel_b.set(false);
    cb_rt.click_label("CallSetValues").expect("accepted set");
    assert_eq!(*set_results.borrow(), vec![false, true]);
    assert_eq!(*call_order.borrow(), vec!["item:a", "item:b", "group"]);
    assert!(snapshot(&cb_rt).find_label("OrdA").expect("a").pressed());
    assert!(snapshot(&cb_rt).find_label("OrdB").expect("b").pressed());
}

#[test]
fn toggle_group_set_values_revalidates_disabled_third_member_reentrancy_and_rejected_show_dup() {
    use zenui::ui::{BoolChange, StringsChange};
    // 1. 成员 "a" 的 on_pressed_change 在批量 set_values 中途禁用 "b"：
    // 不得再派发 "b" 的 on_pressed_change，且 set_values 返回 false。
    let b_calls = Rc::new(Cell::new(0_u32));
    let reent_res: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let outer_res: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let ctrl = ToggleGroupController::new();
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let b_calls = Rc::clone(&b_calls);
        let reent_res = Rc::clone(&reent_res);
        let outer_res = Rc::clone(&outer_res);
        let ctrl = ctrl.clone();
        move || {
            let b_dis = signal(false);
            let ctx = ToggleGroupContext::builder(ToggleGroupValue::default())
                .multiple(true)
                .build();
            let ctrl_in_a = ctrl.clone();
            let rr = Rc::clone(&reent_res);
            let bc = Rc::clone(&b_calls);
            let ctrl_run = ctrl.clone();
            let or = Rc::clone(&outer_res);
            view! {
                <view>
                    <ToggleGroup context={ctx} controller={ctrl} aria:label="RevalGroup">
                        <Toggle
                            group={ctx}
                            value={String::from("a")}
                            aria:label="RvA"
                            on_pressed_change={BoolChange::new(move |_, _| {
                                rr.borrow_mut().push(ctrl_in_a.set_values(&[String::from("b")]));
                                rr.borrow_mut().push(ctrl_in_a.toggle("b"));
                                b_dis.set(true);
                            })}
                        >"A"</Toggle>
                        <Toggle
                            group={ctx}
                            value={String::from("b")}
                            disabled={b_dis}
                            aria:label="RvB"
                            on_pressed_change={BoolChange::new(move |_, _| {
                                bc.set(bc.get() + 1);
                            })}
                        >"B"</Toggle>
                    </ToggleGroup>
                    <button
                        aria:label="RunAB"
                        on:click={move |_| {
                            or.borrow_mut()
                                .push(ctrl_run.set_values(&[String::from("a"), String::from("b")]));
                        }}
                    >"RunAB"</button>
                </view>
            }
        }
    })
    .expect("mount reval");

    rt.click_label("RunAB").expect("run ab");
    assert_eq!(
        *reent_res.borrow(),
        vec![false, false],
        "reentrant set_values and toggle inside on_pressed_change must return false"
    );
    assert_eq!(
        b_calls.get(),
        0,
        "member newly disabled by earlier callback must not receive on_pressed_change"
    );
    assert_eq!(*outer_res.borrow(), vec![false]);
    assert!(!snapshot(&rt).find_label("RvA").expect("a").pressed());
    assert!(!snapshot(&rt).find_label("RvB").expect("b").pressed());

    // 2. 受控组中 "a" 回调把控制信号改写为包含已禁用第三方成员 "c"：
    // 外层 set_values(&["a", "b"]) 必须 fail-closed（返回 false），不得无声取消禁用成员 "c"。
    let c_calls = Rc::new(Cell::new(0_u32));
    let third_res: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let ctrl2 = ToggleGroupController::new();
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let c_calls = Rc::clone(&c_calls);
        let third_res = Rc::clone(&third_res);
        let ctrl2 = ctrl2.clone();
        move || {
            let vals = signal(Vec::<String>::new());
            let c_dis = signal(false);
            let ctx = ToggleGroupContext::builder(ToggleGroupValue::controlled(vals))
                .multiple(true)
                .on_value_change(StringsChange::new(move |next, _| {
                    vals.set(next);
                }))
                .build();
            let cc = Rc::clone(&c_calls);
            let ctrl_run = ctrl2.clone();
            let tr = Rc::clone(&third_res);
            view! {
                <view>
                    <ToggleGroup context={ctx} controller={ctrl2} aria:label="ThirdGroup">
                        <Toggle
                            group={ctx}
                            value={String::from("a")}
                            aria:label="ThA"
                            on_pressed_change={BoolChange::new(move |_, _| {
                                vals.set(vec![String::from("c")]);
                                c_dis.set(true);
                            })}
                        >"A"</Toggle>
                        <Toggle group={ctx} value={String::from("b")} aria:label="ThB">"B"</Toggle>
                        <Toggle
                            group={ctx}
                            value={String::from("c")}
                            disabled={c_dis}
                            aria:label="ThC"
                            on_pressed_change={BoolChange::new(move |_, _| {
                                cc.set(cc.get() + 1);
                            })}
                        >"C"</Toggle>
                    </ToggleGroup>
                    <button
                        aria:label="RunThird"
                        on:click={move |_| {
                            tr.borrow_mut()
                                .push(ctrl_run.set_values(&[String::from("a"), String::from("b")]));
                        }}
                    >"RunThird"</button>
                </view>
            }
        }
    })
    .expect("mount third");

    rt2.click_label("RunThird").expect("run third");
    assert_eq!(*third_res.borrow(), vec![false]);
    assert_eq!(c_calls.get(), 0);
    assert!(
        snapshot(&rt2).find_label("ThC").expect("c").pressed(),
        "disabled third member c must remain pressed"
    );

    // 3. 外层 `<Show>` 拟议替换失败时，幸存旧分支里的嵌套 `<Show>` 不得借残留 OutgoingOwnersGuard 挂载重复键。
    let mut rt3 = Runtime::with_clock(FakeClock::new());
    rt3.mount(|| {
        let outer = signal(false);
        let inner = signal(false);
        let bad_slider = zenui::ui::SliderContext::builder(0.0)
            .min(10.0)
            .max(0.0)
            .build();
        let outer_show = zenui::view::Children::from(move || {
            Ok(MountPlan::new(vec![zenui::view::show(
                outer,
                move || view! { <zenui::ui::Slider context={bad_slider} /> },
                Some(zenui::view::ChildrenFactory::from(move || {
                    let ctx = ToggleGroupContext::new(ToggleGroupValue::default());
                    let inner_show = zenui::view::Children::from(move || {
                        Ok(MountPlan::new(vec![zenui::view::show(
                            inner,
                            move || {
                                view! {
                                    <Toggle group={ctx} value={String::from("a")} aria:label="DupA">"DupA"</Toggle>
                                }
                            },
                            None,
                        )]))
                    });
                    view! {
                        <ToggleGroup context={ctx} aria:label="SurvivingGroup">
                            <Toggle group={ctx} value={String::from("a")} aria:label="OldA">"OldA"</Toggle>
                            {inner_show}
                        </ToggleGroup>
                    }
                })),
            )]))
        });
        view! {
            <view>
                {outer_show}
                <button
                    aria:label="FailAndDup"
                    on:click={move |_| {
                        outer.set(true);
                        inner.set(true);
                    }}
                >"FailAndDup"</button>
            </view>
        }
    })
    .expect("mount dup check");

    let rep3 = rt3.click_label("FailAndDup").expect("fail and dup");
    assert!(!rep3.errors().is_empty());
    let snap3 = snapshot(&rt3);
    assert!(snap3.find_label("OldA").is_some());
    assert!(
        snap3.find_label("DupA").is_none(),
        "duplicate key inside surviving branch must still be rejected when outer Show replacement fails"
    );
}

#[test]
fn toggle_group_is_pressed_works_in_event_handlers_without_creation_error() {
    let seen: Rc<RefCell<Vec<(bool, bool, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let seen = Rc::clone(&seen);
        move || {
            let ctx = ToggleGroupContext::builder(ToggleGroupValue::from(vec![String::from("a")]))
                .multiple(true)
                .build();
            let log = Rc::clone(&seen);
            view! {
                <view>
                    <ToggleGroup context={ctx} aria:label="EventReadGroup">
                        <Toggle group={ctx} value={String::from("a")} aria:label="EvA">"A"</Toggle>
                        <Toggle group={ctx} value={String::from("b")} aria:label="EvB">"B"</Toggle>
                    </ToggleGroup>
                    <button
                        aria:label="ReadPressedInEvent"
                        on:click={move |_| {
                            let a = ctx.is_pressed("a").read_once().unwrap();
                            let b = ctx.is_pressed("b").read_once().unwrap();
                            let ghost = ctx.is_pressed("ghost").read_once().unwrap();
                            log.borrow_mut().push((a, b, ghost));
                        }}
                    >"ReadPressed"</button>
                </view>
            }
        }
    })
    .expect("mount event read toggle group");

    let rep0 = rt.click_label("ReadPressedInEvent").expect("read 0");
    assert!(
        rep0.errors().is_empty(),
        "ToggleGroupContext::is_pressed in event handler must not record CreationError: {:?}",
        rep0.errors()
    );
    rt.click_label("EvB").expect("toggle b on");
    let rep1 = rt.click_label("ReadPressedInEvent").expect("read 1");
    assert!(rep1.errors().is_empty(), "{:?}", rep1.errors());
    assert_eq!(
        *seen.borrow(),
        vec![(true, false, false), (true, true, false)]
    );

    // 2. `<ToggleGroup>` 内成员动态周转 40 个唯一键：`is_pressed` 派生 memo 归属成员 owner，
    //    卸载后全部回收，`live_memos` 严格回到基线，零泄漏。
    let mut churn_rt = Runtime::with_clock(FakeClock::new());
    churn_rt
        .mount(|| {
            let key = signal(String::from("t0"));
            let show_item = signal(true);
            let ctx = ToggleGroupContext::new(ToggleGroupValue::default());
            let dynamic_toggle = zenui::view::Children::from(move || {
                Ok(MountPlan::new(vec![zenui::view::show(
                    show_item,
                    move || {
                        let k = key.try_get_once().unwrap_or_default();
                        view! { <Toggle group={ctx} value={k} aria:label="ChurnToggle">"T"</Toggle> }
                    },
                    None,
                )]))
            });
            let next_idx = Rc::new(Cell::new(1_u32));
            view! {
                <view>
                    <button aria:label="HideTgChurn" on:click={move |_| show_item.set(false)}>"Hide"</button>
                    <button
                        aria:label="ShowNextTgChurn"
                        on:click={move |_| {
                            let i = next_idx.get();
                            next_idx.set(i + 1);
                            key.set(format!("t{i}"));
                            show_item.set(true);
                        }}
                    >"Next"</button>
                    <ToggleGroup context={ctx} aria:label="ChurnTg">
                        {dynamic_toggle}
                    </ToggleGroup>
                </view>
            }
        })
        .expect("mount toggle churn");

    let base_memos = churn_rt.memory_report().live_memos;
    for _ in 0..40 {
        churn_rt.click_label("HideTgChurn").expect("hide");
        churn_rt.click_label("ShowNextTgChurn").expect("show next");
    }
    let after_memos = churn_rt.memory_report().live_memos;
    assert_eq!(
        after_memos, base_memos,
        "churning Toggle items must not leak is_pressed memos onto group owner (base={base_memos}, after={after_memos})"
    );
}

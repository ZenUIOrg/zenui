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

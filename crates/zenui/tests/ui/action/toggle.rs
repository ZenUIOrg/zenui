//! `ToggleButton` 的受控/非受控收敛、UIA Toggle 与禁用矩阵。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use zenui::ui::behavior::kernel::ChangeDetails;

use zenui::prelude::*;
use zenui::ui::{ButtonOptions, ButtonVariant, ToggleButton, TogglePressed};

use super::support::{alt_key, click_pointer, label_id, repeat_key, snapshot};

#[test]
fn uncontrolled_toggle_flips_once_per_activation_and_exposes_toggle_semantics() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                view! {
                    <ToggleButton
                        label="Pin"
                        pressed={false}
                        on_change={move |next: bool, _: ChangeDetails| log.borrow_mut().push(next)}
                        options={ButtonOptions::default().access_key('p')}
                    />
                }
            }
        })
        .expect("mount");
    let node = label_id(&runtime, "Pin");

    {
        let presenting = snapshot(&runtime);
        let toggle = presenting.find_label("Pin").expect("toggle");
        assert!(!toggle.pressed());
        assert_eq!(toggle.toggle_state(), Some(false));
        assert!(toggle.semantics().has_action(SnapshotAction::Click));
        assert!(
            toggle.semantics().has_action(SnapshotAction::Change),
            "Toggle pattern needs the change action"
        );
    }

    click_pointer(&mut runtime, node, 0);
    assert_eq!(*log.borrow(), [true]);
    {
        let presenting = snapshot(&runtime);
        let toggle = presenting.find_label("Pin").expect("toggle");
        assert!(toggle.pressed());
        assert_eq!(toggle.toggle_state(), Some(true));
    }

    runtime.keydown_node(node, Key::Enter).expect("enter");
    assert_eq!(*log.borrow(), [true, false], "Enter toggles exactly once");

    repeat_key(&mut runtime, node, Key::Enter);
    assert_eq!(*log.borrow(), [true, false], "key repeat does not toggle");

    runtime.change_node(node, true).expect("UIA toggle");
    assert_eq!(
        *log.borrow(),
        [true, false, true],
        "UIA Toggle uses the same change path"
    );

    alt_key(&mut runtime, node, 'p');
    assert_eq!(*log.borrow(), [true, false, true, false]);
}

/// 受控挂载单元：外部 signal 是值权威，`converge` 决定应用是否接受提案。
#[component]
fn ControlledToggle(proposals: Rc<RefCell<Vec<bool>>>, converge: bool) -> MountResult<MountPlan> {
    let pressed = signal(false);
    view! {
        <ToggleButton
            label="Pin"
            pressed={pressed}
            on_change={move |next: bool, _: ChangeDetails| {
                proposals.borrow_mut().push(next);
                if converge {
                    pressed.set(next);
                }
            }}
            options={ButtonOptions::default()}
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
fn a_controlled_toggle_converges_with_the_external_value() {
    let (mut runtime, proposals, node) = controlled_proposals(true);
    click_pointer(&mut runtime, node, 0);

    assert_eq!(*proposals.borrow(), [true]);
    let presenting = snapshot(&runtime);
    assert!(
        presenting.find_label("Pin").expect("toggle").pressed(),
        "the external signal is the single source of truth"
    );
}

#[test]
fn a_controlled_toggle_ignoring_the_proposal_stays_at_the_external_value() {
    let (mut runtime, proposals, node) = controlled_proposals(false);
    click_pointer(&mut runtime, node, 0);

    assert_eq!(
        *proposals.borrow(),
        [true],
        "the component proposes the flip"
    );
    let presenting = snapshot(&runtime);
    let toggle = presenting.find_label("Pin").expect("toggle");
    assert!(
        !toggle.pressed(),
        "without an external write the visual value does not drift"
    );
    assert_eq!(toggle.toggle_state(), Some(false));

    // UIA Toggle 也走同一份提案逻辑：受控分支同样不写外部值。
    runtime.change_node(node, true).expect("UIA toggle");
    assert_eq!(*proposals.borrow(), [true, true]);
    let presenting = snapshot(&runtime);
    assert!(!presenting.find_label("Pin").expect("toggle").pressed());
}

#[test]
fn a_disabled_toggle_rejects_every_activation_path() {
    let calls = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let calls = Rc::clone(&calls);
            move || {
                view! {
                    <ToggleButton
                        label="Pin"
                        pressed={true}
                        on_change={move |_next: bool, _: ChangeDetails| calls.set(calls.get() + 1)}
                        options={ButtonOptions::default()
                            .disabled(true)
                            .access_key('p')}
                    />
                }
            }
        })
        .expect("mount");
    let node = label_id(&runtime, "Pin");

    let _ = runtime.click_node(node);
    let _ = runtime.keydown_node(node, Key::Enter);
    let _ = runtime.change_node(node, false);
    alt_key(&mut runtime, node, 'p');
    assert_eq!(calls.get(), 0);

    let presenting = snapshot(&runtime);
    let toggle = presenting.find_label("Pin").expect("toggle");
    assert!(toggle.disabled());
    assert!(
        toggle.pressed(),
        "disabled does not change the committed value"
    );
}

#[test]
fn toggle_pressed_state_works_for_ghost_and_destructive_variants() {
    // 变体只改变 token 化外观，切换语义保持不变。
    for variant in [ButtonVariant::Ghost, ButtonVariant::Destructive] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                view! {
                    <ToggleButton
                        label="Mode"
                        pressed={TogglePressed::Uncontrolled(false)}
                        on_change={|_next: bool, _: ChangeDetails| {}}
                        options={ButtonOptions::default().variant(variant)}
                    />
                }
            })
            .expect("mount");
        let node = label_id(&runtime, "Mode");
        click_pointer(&mut runtime, node, 0);
        let presenting = snapshot(&runtime);
        assert!(presenting.find_label("Mode").expect("toggle").pressed());
    }
}

//! 状态 × 事件转移表：状态、命令与计时器命令的显式矩阵。

use zenui_behavior::kernel::{Behavior, ChangeReason, Command, TimerId, Transition};

use crate::support::{
    Panel, PanelEvent, PanelState, Pulse, PulseEvent, PulseState, TickEvent, Ticker,
};

#[test]
fn panel_transition_table_matches_the_declared_matrix() {
    let behavior = Panel { target: "panel" };
    let cases = [
        (
            PanelState::Closed,
            PanelEvent::Toggle,
            Some(PanelState::Open),
            Some(Command::Open {
                target: "panel",
                reason: ChangeReason::Press,
            }),
        ),
        (
            PanelState::Closed,
            PanelEvent::Open,
            Some(PanelState::Open),
            Some(Command::Open {
                target: "panel",
                reason: ChangeReason::Press,
            }),
        ),
        (PanelState::Closed, PanelEvent::Close, None, None),
        (
            PanelState::Open,
            PanelEvent::Toggle,
            Some(PanelState::Closed),
            Some(Command::Close {
                target: "panel",
                reason: ChangeReason::Press,
            }),
        ),
        (
            PanelState::Open,
            PanelEvent::Close,
            Some(PanelState::Closed),
            Some(Command::Close {
                target: "panel",
                reason: ChangeReason::Press,
            }),
        ),
        (PanelState::Open, PanelEvent::Open, None, None),
    ];
    for (state, event, next, command) in cases {
        let transition = behavior.transition(&state, event);
        assert_eq!(
            transition.next_state().copied(),
            next,
            "state {state:?} on {event:?}"
        );
        assert_eq!(
            transition.commands().first().cloned(),
            command,
            "command for {state:?} on {event:?}"
        );
        assert!(transition.timers().is_empty());
    }
}

#[test]
fn pulse_transition_table_only_activates_from_idle() {
    let behavior = Pulse;
    assert_eq!(behavior.initial(), PulseState::Idle);

    let pressed = behavior.transition(&PulseState::Idle, PulseEvent::Press);
    assert_eq!(pressed.next_state(), Some(&PulseState::Activated));
    assert_eq!(
        pressed.commands(),
        &[Command::Select {
            target: "pulse",
            index: 0,
            reason: ChangeReason::Press,
        }]
    );

    let repeated = behavior.transition(&PulseState::Activated, PulseEvent::Press);
    assert!(repeated.next_state().is_none());
    assert!(repeated.commands().is_empty());

    let reset = behavior.transition(&PulseState::Activated, PulseEvent::Reset);
    assert_eq!(reset.next_state(), Some(&PulseState::Idle));
    assert!(reset.commands().is_empty());
}

#[test]
fn out_of_order_events_are_handled_by_state_not_history() {
    let behavior = Panel { target: "panel" };
    // 面板从未打开时收到 Close：保持关闭，不产生命令。
    let close = behavior.transition(&PanelState::Closed, PanelEvent::Close);
    assert!(close.next_state().is_none());
    assert!(close.commands().is_empty());
    // 重复 Open 幂等。
    let open = behavior.transition(&PanelState::Open, PanelEvent::Open);
    assert!(open.next_state().is_none());
}

#[test]
fn timer_commands_are_part_of_the_transition_value() {
    let behavior = Ticker;
    let arm = behavior.transition(
        &Vec::new(),
        TickEvent::Arm {
            id: 4,
            after_ms: 250,
            label: "expire",
        },
    );
    assert!(arm.next_state().is_none());
    assert!(arm.commands().is_empty());
    assert_eq!(
        arm.timers(),
        &[zenui_behavior::kernel::TimerCommand::Set {
            id: TimerId::new(4),
            after: std::time::Duration::from_millis(250),
            event: TickEvent::Fire("expire"),
        }]
    );

    let cancel = behavior.transition(&Vec::new(), TickEvent::Cancel { id: 4 });
    assert_eq!(
        cancel.timers(),
        &[zenui_behavior::kernel::TimerCommand::Cancel {
            id: TimerId::new(4),
        }]
    );
}

#[test]
fn fire_transitions_append_the_label_and_command() {
    let behavior = Ticker;
    let state = vec!["first"];
    let transition = behavior.transition(&state, TickEvent::Fire("second"));
    assert_eq!(transition.next_state(), Some(&vec!["first", "second"]));
    assert_eq!(
        transition.commands(),
        &[Command::Select {
            target: "second",
            index: 1,
            reason: ChangeReason::Press,
        }]
    );
    assert!(transition.timers().is_empty());

    let unchanged: Transition<Vec<&'static str>, Command<&'static str>, TickEvent> =
        Transition::stay();
    assert!(unchanged.next_state().is_none());
}

//! 键盘矩阵：方向、Home/End、Page、RTL、范围 thumb 与只读/禁用。

use zenui_behavior::drag::{
    DragAxis, SliderBehavior, SliderConfig, SliderEvent, SliderState, SliderThumb,
};
use zenui_style::Direction;
use zenui_view::Key;

use crate::support::{SliderKey, TestHost, new_host, range, start_range_slider, start_slider};

fn slider_state(host: &TestHost, key: &SliderKey) -> SliderState {
    *host.state(key).expect("live slider state")
}

fn press_key(host: &mut TestHost, key: &SliderKey, key_value: Key) -> bool {
    host.dispatch(key, SliderEvent::Key(key_value))
        .state_changed()
}

fn assert_value(host: &TestHost, key: &SliderKey, expected: f64) {
    assert_eq!(slider_state(host, key).lower(), expected);
}

#[test]
fn horizontal_ltr_arrows_and_page_keys_move_by_step() {
    let mut host = new_host();
    let key = start_slider(&mut host, 0.0);

    assert!(press_key(&mut host, &key, Key::ArrowRight));
    assert_value(&host, &key, 1.0);
    assert!(press_key(&mut host, &key, Key::ArrowUp));
    assert_value(&host, &key, 2.0);
    assert!(press_key(&mut host, &key, Key::ArrowDown));
    assert_value(&host, &key, 1.0);
    assert!(press_key(&mut host, &key, Key::ArrowLeft));
    assert_value(&host, &key, 0.0);
    assert!(press_key(&mut host, &key, Key::PageUp));
    assert_value(&host, &key, 10.0);
    assert!(press_key(&mut host, &key, Key::PageDown));
    assert_value(&host, &key, 0.0);
    assert!(press_key(&mut host, &key, Key::End));
    assert_value(&host, &key, 100.0);
    assert!(press_key(&mut host, &key, Key::Home));
    assert_value(&host, &key, 0.0);
}

#[test]
fn horizontal_rtl_swaps_left_and_right() {
    let mut host = new_host();
    let key = host
        .start(
            SliderBehavior::single("target", range(0.0, 100.0, 1.0), 50.0)
                .with_config(SliderConfig::new(DragAxis::Horizontal, Direction::Rtl)),
        )
        .expect("rtl slider");

    assert!(press_key(&mut host, &key, Key::ArrowLeft));
    assert_value(&host, &key, 51.0);
    assert!(press_key(&mut host, &key, Key::ArrowRight));
    assert_value(&host, &key, 50.0);
}

#[test]
fn vertical_ignores_cross_axis_arrows() {
    let mut host = new_host();
    let key = host
        .start(
            SliderBehavior::single("target", range(0.0, 100.0, 1.0), 50.0)
                .with_config(SliderConfig::new(DragAxis::Vertical, Direction::Ltr)),
        )
        .expect("vertical slider");

    assert!(!press_key(&mut host, &key, Key::ArrowRight));
    assert!(!press_key(&mut host, &key, Key::ArrowLeft));
    assert!(press_key(&mut host, &key, Key::ArrowUp));
    assert_value(&host, &key, 51.0);
    assert!(press_key(&mut host, &key, Key::ArrowDown));
    assert_value(&host, &key, 50.0);
}

#[test]
fn page_steps_are_configurable_and_zero_disables_the_page_keys() {
    let mut host = new_host();
    let key = host
        .start(
            SliderBehavior::single("target", range(0.0, 100.0, 1.0), 0.0)
                .with_config(SliderConfig::default().with_page_steps(5)),
        )
        .expect("slider");
    assert!(press_key(&mut host, &key, Key::PageUp));
    assert_value(&host, &key, 5.0);

    let mut host = new_host();
    let key = host
        .start(
            SliderBehavior::single("target", range(0.0, 100.0, 1.0), 0.0)
                .with_config(SliderConfig::default().with_page_steps(0)),
        )
        .expect("slider");
    assert!(!press_key(&mut host, &key, Key::PageUp));
    assert_value(&host, &key, 0.0);
}

#[test]
fn keys_at_the_bounds_are_unchanged() {
    let mut host = new_host();
    let key = start_slider(&mut host, 0.0);
    assert!(!press_key(&mut host, &key, Key::ArrowLeft));
    assert!(!press_key(&mut host, &key, Key::Home));
    host.dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Lower));
    assert!(press_key(&mut host, &key, Key::End));
    assert!(!press_key(&mut host, &key, Key::ArrowRight));
    assert!(!press_key(&mut host, &key, Key::End));
}

#[test]
fn unrelated_keys_do_nothing() {
    let mut host = new_host();
    let key = start_slider(&mut host, 40.0);
    for unrelated in [Key::Enter, Key::Tab, Key::Space, Key::Character('x')] {
        assert!(!press_key(&mut host, &key, unrelated));
    }
    assert_value(&host, &key, 40.0);
}

#[test]
fn keyboard_quantizes_to_the_step_and_saturates_at_max() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(0.0, 10.0, 3.0), 0.0))
        .expect("slider");
    assert!(press_key(&mut host, &key, Key::ArrowRight));
    assert_value(&host, &key, 3.0);
    assert!(press_key(&mut host, &key, Key::PageUp));
    assert_value(&host, &key, 10.0);
}

#[test]
fn read_only_and_disabled_block_keyboard_changes() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(0.0, 100.0, 1.0), 10.0).read_only(true))
        .expect("read-only slider");
    assert!(!press_key(&mut host, &key, Key::ArrowRight));
    assert_value(&host, &key, 10.0);

    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(0.0, 100.0, 1.0), 10.0).enabled(false))
        .expect("disabled slider");
    assert!(!press_key(&mut host, &key, Key::ArrowRight));
    assert_value(&host, &key, 10.0);
}

#[test]
fn range_keyboard_moves_the_active_thumb() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);

    host.dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Upper));
    assert!(press_key(&mut host, &key, Key::ArrowRight));
    assert_eq!(slider_state(&host, &key).upper(), 81.0);
    assert_eq!(slider_state(&host, &key).lower(), 20.0);

    host.dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Lower));
    assert!(press_key(&mut host, &key, Key::ArrowRight));
    assert_eq!(slider_state(&host, &key).lower(), 21.0);
    assert_eq!(slider_state(&host, &key).upper(), 81.0);
}

#[test]
fn range_keyboard_cannot_cross_the_other_thumb() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);
    host.dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Lower));

    for _ in 0..200 {
        press_key(&mut host, &key, Key::ArrowRight);
    }
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (80.0, 80.0),
        "the lower thumb stops at the upper thumb"
    );
    assert!(!press_key(&mut host, &key, Key::ArrowRight));
}

#[test]
fn range_home_and_end_respect_the_other_thumb() {
    let mut host = new_host();
    let key = start_range_slider(&mut host, 20.0, 80.0);

    host.dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Lower));
    assert!(press_key(&mut host, &key, Key::End));
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (80.0, 80.0)
    );
    assert!(press_key(&mut host, &key, Key::Home));
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (0.0, 80.0)
    );

    host.dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Upper));
    assert!(press_key(&mut host, &key, Key::Home));
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (0.0, 0.0)
    );
    assert!(press_key(&mut host, &key, Key::End));
    assert_eq!(
        (
            slider_state(&host, &key).lower(),
            slider_state(&host, &key).upper()
        ),
        (0.0, 100.0)
    );
}

#[test]
fn a_single_slider_ignores_the_upper_active_thumb() {
    let mut host = new_host();
    let key = start_slider(&mut host, 40.0);
    assert!(
        !host
            .dispatch(&key, SliderEvent::SetActiveThumb(SliderThumb::Upper))
            .state_changed()
    );
    assert_eq!(slider_state(&host, &key).active_thumb(), SliderThumb::Lower);
}

#[test]
fn min_equals_max_makes_keyboard_changes_no_ops() {
    let mut host = new_host();
    let key = host
        .start(SliderBehavior::single("target", range(5.0, 5.0, 1.0), 5.0))
        .expect("degenerate slider");
    for key_value in [Key::ArrowRight, Key::PageUp, Key::Home, Key::End] {
        assert!(!press_key(&mut host, &key, key_value));
    }
    assert_value(&host, &key, 5.0);
}

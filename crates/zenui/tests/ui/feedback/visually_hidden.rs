//! `VisuallyHidden` 的裁切、透明与文本保留。

use zenui::prelude::*;
use zenui::style::cascade::{OverflowVal, PositionVal};
use zenui::ui::VisuallyHidden;

use super::support::{height, resolved, snapshot, width};

#[test]
fn the_text_stays_in_the_tree_but_the_container_is_clipped_and_transparent() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <VisuallyHidden text="Screen reader only" /> })
        .expect("mount");
    let presenting = snapshot(&runtime);
    assert_eq!(runtime.texts(), vec!["Screen reader only"]);
    let container = presenting
        .elements()
        .find(|element| resolved(element).layout.position == PositionVal::Absolute)
        .expect("the hidden container");
    assert_eq!(width(container), Some(px(4.0)));
    assert_eq!(height(container), Some(px(4.0)));
    let r = resolved(container);
    assert_eq!(r.paint.opacity.to_f32(), 0.0);
    assert_eq!(r.layout.overflow_x, OverflowVal::Hidden);
    assert_eq!(r.layout.overflow_y, OverflowVal::Hidden);
    assert!(
        !container.semantics().focusable(),
        "the hidden text never enters the Tab order"
    );
}

#[test]
fn blank_hidden_text_is_rejected() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| view! { <VisuallyHidden text="   " /> })
        .expect_err("blank text");
    assert!(
        matches!(error, MountError::Component("VisuallyHidden")),
        "{error:?}"
    );
}

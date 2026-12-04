//! 窗口隐藏/最终关闭事实：交付次数、Confirm 协议与 quit 覆盖。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::WindowError;
use crate::prelude::*;
use crate::runtime::*;

fn bump(counter: &Rc<Cell<i32>>) {
    counter.set(counter.get().saturating_add(1));
}

#[test]
fn hide_and_final_close_deliver_once_each_and_repeated_hide_is_silent() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let hidden = Rc::new(Cell::new(0_i32));
    let closed = Rc::new(Cell::new(0_i32));
    let (hidden_slot, closed_slot) = (Rc::clone(&hidden), Rc::clone(&closed));
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let hidden = Rc::clone(&hidden_slot);
            let closed = Rc::clone(&closed_slot);
            view! {
                <view
                    on:windowhidden={move || bump(&hidden)}
                    on:windowclosed={move || bump(&closed)}
                >
                    <text>"main"</text>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");

    app.hide(main).expect("hide");
    assert_eq!(hidden.get(), 1, "hide delivers WindowHidden once");
    assert_eq!(closed.get(), 0, "hide is not a final close");
    app.hide(main).expect("hide twice");
    assert_eq!(hidden.get(), 1, "repeated hide does not notify again");
    app.show("main").expect("show again");
    app.hide(main).expect("hide after show");
    assert_eq!(hidden.get(), 2, "a new hide transition notifies again");

    app.close_window(main).expect("final close");
    assert_eq!(closed.get(), 1, "final close delivers WindowClosed once");
    assert!(
        app.windows().is_empty(),
        "the activation is released after the fact"
    );
}

#[test]
fn hiding_a_pending_confirmation_denies_the_group_then_delivers_hidden_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let parent_hidden = Rc::new(Cell::new(0_i32));
    let parent_closed = Rc::new(Cell::new(0_i32));
    let confirmation_closed = Rc::new(Cell::new(0_i32));
    let (hidden_slot, parent_slot, confirmation_slot) = (
        Rc::clone(&parent_hidden),
        Rc::clone(&parent_closed),
        Rc::clone(&confirmation_closed),
    );
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                let hidden = Rc::clone(&hidden_slot);
                let closed = Rc::clone(&parent_slot);
                view! {
                    <view
                        on:windowhidden={move || bump(&hidden)}
                        on:windowclosed={move || bump(&closed)}
                    >
                        <text>"parent"</text>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            move |window| {
                let request = window
                    .close_request()
                    .expect("read the pending request")
                    .expect("a pending epoch");
                let confirmation = Rc::clone(&confirmation_slot);
                view! {
                    <view on:windowclosed={move || bump(&confirmation)}>
                        <button
                            aria:label="deny"
                            on:click={move || request.deny().expect("deny")}
                        >"Deny"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the parent");
    app.request_close(main).expect("open the confirmation");

    app.hide(main)
        .expect("hiding a pending parent settles the epoch");
    assert_eq!(
        confirmation_closed.get(),
        1,
        "the denied confirmation receives its own final close"
    );
    assert_eq!(
        parent_closed.get(),
        0,
        "hiding is not a final close for the parent"
    );
    assert_eq!(
        parent_hidden.get(),
        1,
        "the hidden parent receives WindowHidden once"
    );
    app.hide(main).expect("hide twice");
    assert_eq!(parent_hidden.get(), 1, "repeated hide is silent");

    app.close_window(main).expect("close the hidden parent");
    assert_eq!(
        parent_closed.get(),
        1,
        "a hidden window still receives its final close"
    );
    assert!(app.windows().is_empty());
}

#[test]
fn a_pending_confirm_request_and_deny_do_not_close_the_parent() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let parent_closed = Rc::new(Cell::new(0_i32));
    let confirmation_closed = Rc::new(Cell::new(0_i32));
    let (parent_slot, confirmation_slot) =
        (Rc::clone(&parent_closed), Rc::clone(&confirmation_closed));
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                let parent = Rc::clone(&parent_slot);
                view! {
                    <view on:windowclosed={move || bump(&parent)}>
                        <text>"parent"</text>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            move |window| {
                let request = window
                    .close_request()
                    .expect("read the pending request")
                    .expect("a pending epoch");
                let confirmation = Rc::clone(&confirmation_slot);
                view! {
                    <view on:windowclosed={move || bump(&confirmation)}>
                        <button
                            aria:label="deny"
                            on:click={move || request.deny().expect("deny")}
                        >"Deny"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the parent");

    app.request_close(main).expect("open the confirmation");
    assert_eq!(parent_closed.get(), 0, "Pending is not a close fact");
    assert_eq!(
        confirmation_closed.get(),
        0,
        "the confirmation is still live while pending"
    );

    app.click_label("deny").expect("deny");
    app.apply_window_requests().expect("settle the deny reply");
    assert_eq!(
        confirmation_closed.get(),
        1,
        "the released confirmation receives its own final close"
    );
    assert_eq!(
        parent_closed.get(),
        0,
        "Deny never sends WindowClosed to the still-live parent"
    );
    assert!(app.window_alive(main), "the parent stays alive");
}

#[test]
fn allow_releases_the_group_and_quit_covers_every_live_activation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let parent_closed = Rc::new(Cell::new(0_i32));
    let confirmation_closed = Rc::new(Cell::new(0_i32));
    let other_closed = Rc::new(Cell::new(0_i32));
    let (parent_slot, confirmation_slot, other_slot) = (
        Rc::clone(&parent_closed),
        Rc::clone(&confirmation_closed),
        Rc::clone(&other_closed),
    );
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            move |window| {
                window
                    .on_close(move |_| {
                        window
                            .request_show("confirm")
                            .expect("queue the confirmation");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                let parent = Rc::clone(&parent_slot);
                view! {
                    <view on:windowclosed={move || bump(&parent)}>
                        <text>"parent"</text>
                    </view>
                }
            },
        )?;
        catalog.window(
            WindowSpec::new("confirm").confirmation_for("main"),
            move |window| {
                let request = window
                    .close_request()
                    .expect("read the pending request")
                    .expect("a pending epoch");
                let confirmation = Rc::clone(&confirmation_slot);
                view! {
                    <view on:windowclosed={move || bump(&confirmation)}>
                        <button
                            aria:label="allow"
                            on:click={move || request.allow().expect("allow")}
                        >"Allow"</button>
                    </view>
                }
            },
        )?;
        catalog.window(WindowSpec::new("other"), move |_| {
            let other = Rc::clone(&other_slot);
            view! {
                <view on:windowclosed={move || bump(&other)}>
                    <text>"other"</text>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the parent");
    app.show("other").expect("show the other window");

    app.request_close(main).expect("open the confirmation");
    app.click_label("allow").expect("allow");
    app.apply_window_requests().expect("settle the allow reply");
    assert_eq!(
        confirmation_closed.get(),
        1,
        "the confirmation receives its final close"
    );
    assert_eq!(
        parent_closed.get(),
        1,
        "the allowed parent receives its final close exactly once"
    );
    assert!(!app.window_alive(main), "the parent is released");

    app.quit().expect("quit");
    assert_eq!(
        other_closed.get(),
        1,
        "quit closes every remaining live activation"
    );
}

#[test]
fn a_budget_exhausted_close_fact_retries_the_remaining_receivers() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let exhaust = Rc::new(Cell::new(true));
    let (outer_log, middle_log, inner_log) = (Rc::clone(&log), Rc::clone(&log), Rc::clone(&log));
    let inner_exhaust = Rc::clone(&exhaust);
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let outer_view = Rc::clone(&outer_log);
            let middle_view = Rc::clone(&middle_log);
            let inner_view = Rc::clone(&inner_log);
            let exhaust_view = Rc::clone(&inner_exhaust);
            view! {
                <view on:windowclosed={move || outer_view.borrow_mut().push("outer")}>
                    <view on:windowclosed={move || middle_view.borrow_mut().push("middle")}>
                        <view on:windowclosed={move || {
                            inner_view.borrow_mut().push("inner");
                            if exhaust_view.get() {
                                exhaust_view.set(false);
                                crate::context::with_state(|state| {
                                    state.turn.handlers = TurnBudget::DEFAULT.handlers;
                                });
                            }
                        }}>
                            <text>"main"</text>
                        </view>
                    </view>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");

    app.close_window(main).expect("close the window");

    assert_eq!(
        *log.borrow(),
        ["inner", "middle", "outer"],
        "the post-order receiver that exhausted the budget runs once, and \
         the rest of its chunk is retried exactly once in a fresh turn"
    );
    assert!(
        !app.window_alive(main),
        "the retried facts finish before the activation is released"
    );
}

#[test]
fn facts_from_a_previous_activation_are_rejected() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let visibility = Rc::new(Cell::new(0_i32));
    let count = Rc::clone(&visibility);
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let trigger = element_ref();
            let count = Rc::clone(&count);
            view! {
                <view>
                    <button ref={trigger} aria:label="trigger">"Trigger"</button>
                    <overlay
                        anchor={trigger}
                        open={true}
                        on:anchorvisibility={move |_event: &mut AnchorVisibilityEvent| {
                            bump(&count);
                        }}
                        on:anchorlost={move |_event: &mut AnchorLostEvent| {}}
                    >
                        <text>"panel"</text>
                    </overlay>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let first = app.show("main").expect("show the first activation");
    let first_subscriptions = app
        .anchor_fact_subscriptions(Some(first))
        .expect("first subscriptions");
    assert_eq!(first_subscriptions.len(), 1);
    app.close_window(first).expect("close the first activation");
    let second = app.show("main").expect("show a new activation");
    let _second_subscriptions = app
        .anchor_fact_subscriptions(Some(second))
        .expect("second subscriptions");

    let stale = app.dispatch_anchor_facts(Some(first), &[]);
    assert!(
        matches!(stale, Err(WindowError::Stale)),
        "an old activation never addresses the new instance: {stale:?}"
    );
    assert_eq!(
        visibility.get(),
        0,
        "no receiver of either activation received a stale fact"
    );
}

#[test]
fn facts_from_another_runtime_are_rejected() {
    let mut owner = Runtime::with_clock(FakeClock::new());
    owner
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <text>"main"</text> }
            })?;
            Ok(())
        })
        .expect("declare the window");
    let ctx = owner.show("main").expect("show the owner window");
    let mut other = Runtime::with_clock(FakeClock::new());

    let subscriptions = other.anchor_fact_subscriptions(Some(ctx));
    assert!(
        matches!(subscriptions, Err(WindowError::WrongRuntime)),
        "a handle from another runtime is a typed entry error"
    );
    let dispatch = other.dispatch_anchor_facts(Some(ctx), &[]);
    assert!(
        matches!(dispatch, Err(WindowError::WrongRuntime)),
        "facts never cross runtime identity either"
    );
}

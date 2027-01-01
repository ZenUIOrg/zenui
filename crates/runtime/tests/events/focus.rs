#![allow(unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

fn labels_with_prefix(app: &Runtime, prefix: &str) -> Vec<String> {
    app.presentation()
        .expect("snapshot")
        .elements()
        .filter_map(SnapshotElement::label)
        .filter(|label| label.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

#[component]
fn TwoButtons(focuses: Rc<Cell<u32>>, blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let a_focus = focuses.clone();
    let a_blur = blurs.clone();
    let b_focus = focuses.clone();
    let b_blur = blurs.clone();

    view! {
        <view>
            <button
                aria:label="A"
                on:focus={move |event: FocusEvent| {
                    assert_eq!(event.cause(), FocusCause::Command);
                    a_focus.set(a_focus.get() + 1);
                }}
                on:blur={move |_event: BlurEvent| a_blur.set(a_blur.get() + 1)}
            >"A"</button>
            <button
                aria:label="B"
                on:focus={move |event: FocusEvent| {
                    assert_eq!(event.cause(), FocusCause::Command);
                    b_focus.set(b_focus.get() + 1);
                }}
                on:blur={move |_event: BlurEvent| b_blur.set(b_blur.get() + 1)}
            >"B"</button>
        </view>
    }
}

fn buttons() -> (Runtime, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focuses = focuses.clone();
        let blurs = blurs.clone();
        move || view! { <TwoButtons focuses={focuses} blurs={blurs} /> }
    })
    .expect("mount");
    (app, focuses, blurs)
}

#[test]
fn moving_focus_dispatches_blur_and_focus_exactly_once() {
    let (mut app, focuses, blurs) = buttons();
    assert_eq!(app.focused(), None);

    app.focus("A").expect("focus A");
    assert_eq!(
        app.focused(),
        Some(FocusInfo {
            tag: "button",
            label: Some(String::from("A")),
        })
    );
    assert_eq!(focuses.get(), 1);
    assert_eq!(blurs.get(), 0, "the first focus has no previous target");

    let again = app
        .focus("A")
        .expect("focusing the current target is a no-op");
    assert_eq!(focuses.get(), 1);
    assert_eq!(blurs.get(), 0);
    assert!(
        !again.changed(),
        "re-focusing the current target commits no change"
    );
    assert!(
        !again.reveal().needs_reveal(),
        "re-focusing the current target requests no reveal"
    );

    app.focus("B").expect("focus B");
    assert_eq!(focuses.get(), 2);
    assert_eq!(blurs.get(), 1, "the old target blurs exactly once");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("B"))
    );

    app.blur().expect("clear focus");
    assert_eq!(blurs.get(), 2, "the target blurs exactly once");
    assert_eq!(focuses.get(), 2, "clearing focus dispatches no focus event");
    assert_eq!(app.focused(), None);

    app.blur().expect("blur without focus is a no-op");
    assert_eq!(blurs.get(), 2);
}

#[test]
fn a_direct_traversal_reports_the_focus_it_moves() {
    let (mut app, _focuses, _blurs) = buttons();
    app.focus("A").expect("focus A");

    let forward = app.focus_next().expect("focus next");
    assert!(
        forward.changed(),
        "moving focus to a different node commits a presentation change"
    );
    assert!(
        forward.reveal().focus_changed(),
        "the traversal reports the focus reveal"
    );
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("B"))
    );

    let backward = app.focus_previous().expect("focus previous");
    assert!(backward.changed(), "moving focus back changes again");
    assert!(backward.reveal().focus_changed());
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("A"))
    );
}

#[test]
fn a_blur_reports_the_focus_it_clears() {
    let (mut app, _focuses, _blurs) = buttons();
    app.focus("A").expect("focus A");

    let report = app.blur().expect("blur the focused window");
    assert!(
        report.changed(),
        "clearing focus commits a presentation change"
    );
    assert!(
        report.reveal().focus_changed(),
        "clearing focus reports the focus reveal"
    );
    assert_eq!(app.focused(), None);

    let again = app.blur().expect("blur without focus is a no-op");
    assert!(!again.changed(), "blurring no focus changes nothing");
    // 没有焦点时 reveal 探针为空；`!needs_reveal` 在这里与是否请求显露
    // 无关，不再断言。

    app.focus("A").expect("focus A again");
    let a = app
        .presentation()
        .expect("snapshot")
        .find_label("A")
        .expect("A")
        .id();
    let report = app.blur_node(a).expect("blur the node");
    assert!(report.changed(), "blur_node reports the cleared focus");
    assert!(report.reveal().focus_changed());
}

#[test]
fn a_window_blur_reports_the_focus_it_clears() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <button aria:label="first">"First"</button>
                    <button aria:label="second">"Second"</button>
                </view>
            }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("first").expect("focus first");

    let report = app.blur_in(window).expect("blur the window");
    assert!(report.changed(), "blur_in commits the focus it clears");
    assert!(
        report.reveal().focus_changed(),
        "blur_in reports the focus reveal"
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        None,
        "the committed frame no longer carries focus"
    );

    let again = app.blur_in(window).expect("blur without focus is a no-op");
    assert!(!again.changed(), "blurring no focus changes nothing");
    // 焦点已经清空后探针为空；这里没有可观察的 reveal 来源，不能再断言
    // `!needs_reveal` 来固定“未请求显露”（它与是否请求无关）。
}

#[component]
fn Writer() -> MountResult<MountPlan> {
    let status = signal(String::from("idle"));
    let text = memo(move || status.get());

    view! {
        <view>
            <text>{text}</text>
            <button
                aria:label="writer"
                on:focus={move |_event: FocusEvent| status.set(String::from("focused"))}
                on:blur={move |_event: BlurEvent| status.set(String::from("blurred"))}
            >"Writer"</button>
        </view>
    }
}

#[test]
fn focus_handlers_run_as_event_turns_and_update_bindings() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Writer /> }).expect("mount");
    assert_eq!(app.texts(), vec!["idle", "Writer"]);

    app.focus("writer").expect("focus");
    assert_eq!(
        app.texts(),
        vec!["focused", "Writer"],
        "the focus handler runs in the event phase and refreshes the bound text"
    );

    app.blur().expect("blur");
    assert_eq!(app.texts(), vec!["blurred", "Writer"]);
}

#[component]
fn HandlerOnly() -> MountResult<MountPlan> {
    let touched = signal(0);
    let text = memo(move || format!("touched={}", touched.get()));

    view! {
        <view>
            <text>{text}</text>
            <view aria:label="panel" on:focus={move |_event: FocusEvent| {
                touched.set(touched.get() + 1);
            }}>
                <text>"panel"</text>
            </view>
        </view>
    }
}

#[test]
fn an_explicit_focus_handler_makes_a_non_control_focusable() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <HandlerOnly /> }).expect("mount");

    app.focus("panel")
        .expect("the handler makes the view focusable");
    assert_eq!(
        app.focused(),
        Some(FocusInfo {
            tag: "view",
            label: Some(String::from("panel")),
        })
    );
    assert_eq!(app.texts(), vec!["touched=1", "panel"]);
}

#[component]
fn OverlayOrder() -> MountResult<MountPlan> {
    let open = signal(false);
    let trigger = element_ref();
    view! {
        <view>
            <button aria:label="before">"Before"</button>
            <button
                ref={trigger}
                aria:label="toggle"
                on:click={move || open.set(true)}
            >"Toggle"</button>
            <overlay anchor={trigger} open={open} anchor-facts="none">
                <view>
                    <button aria:label="inside">"Inside"</button>
                </view>
            </overlay>
            <button aria:label="after">"After"</button>
        </view>
    }
}

#[test]
fn a_closed_overlay_panel_is_skipped_in_focus_order_and_an_open_one_is_entered() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <OverlayOrder /> }).expect("mount");

    app.focus("before").expect("focus before");
    app.focus_next().expect("focus toggle");
    app.focus_next().expect("focus after the closed overlay");
    assert_eq!(
        app.focused().and_then(|focus| focus.label).as_deref(),
        Some("after"),
        "the closed panel subtree is not a Tab stop"
    );

    app.click_label("toggle").expect("open the overlay");
    app.focus("toggle").expect("focus the trigger again");
    app.focus_next().expect("focus inside");
    assert_eq!(
        app.focused().and_then(|focus| focus.label).as_deref(),
        Some("inside"),
        "an open overlay panel is part of the focus order"
    );
}

#[component]
fn Inner() -> MountResult<MountPlan> {
    view! { <text-input aria:label="inner" value={signal(String::new())} /> }
}

#[component]
fn OrderFixture() -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let expanded = signal(true);
    let shown = memo(move || expanded.get());
    let seed_store = store.clone();

    view! {
        <view>
            <button aria:label="first" on:click={move || {
                let _ = seed_store.insert_batch(["A".to_owned(), "B".to_owned()]);
            }}>"Seed"</button>
            <text-input aria:label="draft" value={signal(String::new())} />
            <button aria:label="dead" disabled={true}>"Dead"</button>
            <Inner />
            <Show when={shown}>
                <button aria:label="shown">"Shown"</button>
            </Show>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <button aria:label={once(format!("row {}", row.key().raw()))}>"row"</button>
                }}
            </For>
            <button aria:label="last">"Last"</button>
        </view>
    }
}

#[test]
fn tab_and_arrow_traversal_follow_the_mounted_order() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <OrderFixture /> }).expect("mount");
    app.click_text("Seed").expect("seed two rows");
    let rows = labels_with_prefix(&app, "row ");
    assert_eq!(rows.len(), 2);

    app.focus("first").expect("focus first");
    let mut seen = vec![app.focused().and_then(|focus| focus.label).unwrap()];
    for _ in 0..6 {
        app.focus_next().expect("next");
        seen.push(app.focused().and_then(|focus| focus.label).unwrap());
    }
    assert_eq!(
        seen,
        vec![
            String::from("first"),
            String::from("draft"),
            String::from("inner"),
            String::from("shown"),
            rows[0].clone(),
            rows[1].clone(),
            String::from("last"),
        ],
        "the disabled button is skipped and components/Show/For descend in mount order"
    );

    app.focus_next().expect("wrap forward");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("first"))
    );
    app.focus_previous().expect("wrap backward");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("last"))
    );
    app.focus_previous().expect("backward");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(rows[1].clone())
    );

    app.blur().expect("no focus");
    app.focus_next().expect("next starts at the first target");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("first"))
    );
    app.blur().expect("no focus");
    app.focus_previous()
        .expect("previous starts at the last target");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("last"))
    );
}

#[test]
fn disabled_and_plain_targets_do_not_take_focus() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <OrderFixture /> }).expect("mount");

    assert_eq!(
        app.focus("dead")
            .expect_err("a disabled control is skipped"),
        MountError::Component("focus target is not focusable")
    );

    app.focus("first").expect("focus first");
    app.focus_next().expect("draft");
    app.focus_next().expect("inner");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("inner")),
        "the disabled control is never visited"
    );
}

#[component]
fn Rows() -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoId, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let rev_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch(["A".to_owned(), "B".to_owned()]);
            }}>"Seed"</button>
            <button aria:label="reverse" on:click={move || {
                let mut ids: Vec<TodoId> = rows
                    .get()
                    .ids()
                    .iter()
                    .filter_map(|row| rev_store.key_of(*row))
                    .collect();
                ids.reverse();
                let _ = rev_store.reorder(&ids);
            }}>"Reverse"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text-input aria:label={once(format!("row {}", row.key().raw()))} />
                }}
            </For>
        </view>
    }
}

#[test]
fn reorder_keeps_focus_on_the_same_control() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Rows /> }).expect("mount");
    app.click_text("Seed").expect("seed");
    let before = labels_with_prefix(&app, "row ");

    app.focus(&before[0]).expect("focus");
    app.click_text("Reverse").expect("reorder");

    let after = labels_with_prefix(&app, "row ");
    assert_eq!(after[1], before[0], "the row really moved");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(before[0].clone()),
        "the surviving control keeps focus across reorder"
    );
}

#[component]
fn DeletableRows(
    focuses: Rc<Cell<u32>>,
    blurs: Rc<Cell<u32>>,
    cause: Rc<Cell<Option<FocusCause>>>,
) -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_focuses = focuses.clone();
    let seed_blurs = blurs.clone();
    let seed_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:focus={move |_event: FocusEvent| {
                seed_focuses.set(seed_focuses.get() + 1);
            }} on:blur={move |_event: BlurEvent| {
                seed_blurs.set(seed_blurs.get() + 1);
            }} on:click={move || {
                let _ = seed_store.insert_batch(["A".to_owned(), "B".to_owned()]);
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let row_id = row.id();
                    let todo = row.key();
                    let focus_count = focuses.clone();
                    let blur_count = blurs.clone();
                    let cause_slot = cause.clone();
                    let del_store = row_store.clone();
                    view! {
                        <view>
                            <text-input
                                aria:label={once(format!("row {}", row.key().raw()))}
                                on:focus={move |event: FocusEvent| {
                                    cause_slot.set(Some(event.cause()));
                                    focus_count.set(focus_count.get() + 1);
                                }}
                                on:blur={move |_event: BlurEvent| {
                                    blur_count.set(blur_count.get() + 1);
                                }}
                            />
                            <button
                                aria:label={once(format!("delete {}", todo.raw()))}
                                on:click={move || {
                                    let _ = del_store.remove(row_id);
                                }}
                            >"Delete"</button>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn deleting_the_focused_row_settles_once_to_a_surviving_control() {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let cause = Rc::new(Cell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focuses = focuses.clone();
        let blurs = blurs.clone();
        let cause = cause.clone();
        move || view! { <DeletableRows focuses={focuses} blurs={blurs} cause={cause} /> }
    })
    .expect("mount");
    app.click_text("Seed").expect("seed");
    let rows = labels_with_prefix(&app, "row ");
    let deletes = labels_with_prefix(&app, "delete ");

    app.focus(&rows[1]).expect("focus B");
    assert_eq!(focuses.get(), 1);
    assert_eq!(cause.get(), Some(FocusCause::Command));

    app.click_label(&deletes[1]).expect("delete the second row");

    assert_eq!(focuses.get(), 2, "settlement dispatches one focus");
    assert_eq!(
        cause.get(),
        Some(FocusCause::Settlement),
        "the second focus is an automatic settlement"
    );
    assert_eq!(
        blurs.get(),
        0,
        "an unmounted target cannot receive a blur event"
    );
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(rows[0].clone()),
        "the previous same-tag control takes over"
    );
}

#[component]
fn Target(focuses: Signal<u32>, blurs: Signal<u32>) -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="target"
            on:focus={move |_event: FocusEvent| {
                focuses.set(focuses.get() + 1);
            }}
            on:blur={move |_event: BlurEvent| {
                blurs.set(blurs.get() + 1);
            }}
        >"Target"</button>
    }
}

#[component]
fn RemountTarget(toggle_blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let visible = signal(true);
    let when = memo(move || visible.get());
    let focuses = signal(0);
    let blurs = signal(0);
    let focus_text = memo(move || format!("focus={}", focuses.get()));
    let blur_text = memo(move || format!("blur={}", blurs.get()));

    view! {
        <view>
            <text>{focus_text}</text>
            <text>{blur_text}</text>
            <button aria:label="toggle" on:blur={move |_event: BlurEvent| {
                toggle_blurs.set(toggle_blurs.get() + 1);
            }} on:click={move || visible.set(!visible.get())}>"Toggle"</button>
            <Show when={when}>
                <Target focuses={focuses} blurs={blurs} />
            </Show>
        </view>
    }
}

#[test]
fn remounting_a_show_branch_never_targets_the_old_generation() {
    let toggle_blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let toggle_blurs = toggle_blurs.clone();
        move || view! { <RemountTarget toggle_blurs={toggle_blurs} /> }
    })
    .expect("mount");
    assert!(app.texts().iter().any(|text| text == "focus=0"));
    assert!(app.texts().iter().any(|text| text == "blur=0"));

    app.focus("target").expect("focus the first generation");
    assert!(app.texts().iter().any(|text| text == "focus=1"));

    app.click_text("Toggle").expect("hide the branch");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("toggle")),
        "focus settles to the surviving neighbour"
    );
    assert!(
        app.texts().iter().any(|text| text == "blur=0"),
        "the unmounted target does not blur"
    );

    app.click_text("Toggle").expect("show a new generation");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("toggle")),
        "a remount does not steal focus"
    );
    assert!(
        app.texts().iter().any(|text| text == "focus=1"),
        "the new generation must not receive a focus event on mount"
    );
    assert!(
        app.texts().iter().any(|text| text == "blur=0"),
        "the old generation must not receive a blur on unmount"
    );

    app.focus("target").expect("focus the new generation");
    assert!(
        app.texts().iter().any(|text| text == "focus=2"),
        "only the new generation's handler fires"
    );
    assert_eq!(toggle_blurs.get(), 1, "the previous target blurs once");
}

#[component]
fn DisableTarget(focuses: Rc<Cell<u32>>, blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let disabled = signal(false);
    let is_disabled = memo(move || disabled.get());
    let victim_focus = focuses.clone();
    let victim_blur = blurs.clone();

    view! {
        <view>
            <button aria:label="toggle" on:click={move || disabled.set(true)}>"Disable"</button>
            <button
                aria:label="victim"
                disabled={is_disabled}
                on:focus={move |_event: FocusEvent| {
                    victim_focus.set(victim_focus.get() + 1);
                }}
                on:blur={move |_event: BlurEvent| {
                    victim_blur.set(victim_blur.get() + 1);
                }}
            >"Victim"</button>
        </view>
    }
}

#[test]
fn disabling_the_focused_control_blurs_it_and_settles() {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focuses = focuses.clone();
        let blurs = blurs.clone();
        move || view! { <DisableTarget focuses={focuses} blurs={blurs} /> }
    })
    .expect("mount");
    app.focus("victim").expect("focus victim");
    assert_eq!(focuses.get(), 1);

    app.click_text("Disable").expect("disable the target");

    assert_eq!(blurs.get(), 1, "a mounted target blurs exactly once");
    assert_eq!(focuses.get(), 1, "the survivor was already focused");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("toggle"))
    );
}

#[component]
fn WindowButton(focuses: Rc<Cell<u32>>, blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="only"
            on:focus={move |_event: FocusEvent| {
                focuses.set(focuses.get() + 1);
            }}
            on:blur={move |_event: BlurEvent| {
                blurs.set(blurs.get() + 1);
            }}
        >"Only"</button>
    }
}

#[test]
fn reopening_a_window_starts_without_focus() {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    let first = app
        .open_window("main", {
            let focuses = focuses.clone();
            let blurs = blurs.clone();
            move |_| {
                let focuses = focuses.clone();
                let blurs = blurs.clone();
                view! { <WindowButton focuses={focuses} blurs={blurs} /> }
            }
        })
        .expect("open");
    app.focus("only").expect("focus");
    assert_eq!(focuses.get(), 1);
    app.close_window(first).expect("close");
    assert_eq!(app.focused(), None, "closing drops the focus target");
    assert_eq!(blurs.get(), 0, "closing does not dispatch a stale blur");

    let _second = app
        .open_window("main", {
            let focuses = focuses.clone();
            let blurs = blurs.clone();
            move |_| {
                let focuses = focuses.clone();
                let blurs = blurs.clone();
                view! { <WindowButton focuses={focuses} blurs={blurs} /> }
            }
        })
        .expect("reopen");
    assert_eq!(app.focused(), None, "a new activation starts unfocused");
    assert_eq!(
        focuses.get(),
        1,
        "reopening does not fire the old generation"
    );
}

#[component]
fn ReenableNeighbour(focuses: Rc<Cell<u32>>, blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let switched = signal(false);
    let a_disabled = memo(move || switched.get());
    let b_disabled = memo(move || !switched.get());
    let a_focus = focuses.clone();
    let a_blur = blurs.clone();
    let b_focus = focuses.clone();
    let b_blur = blurs.clone();
    let c_focus = focuses.clone();
    let c_blur = blurs.clone();

    view! {
        <view>
            <button
                aria:label="a"
                disabled={a_disabled}
                on:focus={move |_event: FocusEvent| a_focus.set(a_focus.get() + 1)}
                on:blur={move |_event: BlurEvent| a_blur.set(a_blur.get() + 1)}
            >"A"</button>
            <button
                aria:label="b"
                disabled={b_disabled}
                on:focus={move |_event: FocusEvent| b_focus.set(b_focus.get() + 1)}
                on:blur={move |_event: BlurEvent| b_blur.set(b_blur.get() + 1)}
            >"B"</button>
            <button
                aria:label="c"
                on:focus={move |_event: FocusEvent| c_focus.set(c_focus.get() + 1)}
                on:blur={move |_event: BlurEvent| c_blur.set(c_blur.get() + 1)}
            >"C"</button>
            <view aria:label="go" on:click={move || switched.set(true)}>"go"</view>
        </view>
    }
}

#[test]
fn settlement_chooses_a_survivor_the_frame_reenables() {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focuses = focuses.clone();
        let blurs = blurs.clone();
        move || view! { <ReenableNeighbour focuses={focuses} blurs={blurs} /> }
    })
    .expect("mount");

    app.focus("a").expect("focus a");
    assert_eq!(focuses.get(), 1);

    app.click_label("go").expect("disable a and enable b");

    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("b")),
        "the nearest surviving same-tag control is chosen even though it was disabled at frame start"
    );
    assert_eq!(focuses.get(), 2, "one settlement focus");
    assert_eq!(blurs.get(), 1, "the disabled target blurs once");
}

#[component]
fn ReenableSurvivor(focuses: Rc<Cell<u32>>, blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let enabled = signal(false);
    let show_c = signal(true);
    let a_disabled = memo(move || !enabled.get());
    let when = memo(move || show_c.get());
    let a_focus = focuses.clone();
    let a_blur = blurs.clone();

    view! {
        <view>
            <button
                aria:label="a"
                disabled={a_disabled}
                on:focus={move |_event: FocusEvent| a_focus.set(a_focus.get() + 1)}
                on:blur={move |_event: BlurEvent| a_blur.set(a_blur.get() + 1)}
            >"A"</button>
            <Show when={when}>
                <button aria:label="c">"C"</button>
            </Show>
            <view aria:label="go" on:click={move || {
                show_c.set(false);
                enabled.set(true);
            }}>"go"</view>
        </view>
    }
}

#[test]
fn settlement_can_reuse_an_old_control_that_the_frame_reenables() {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focuses = focuses.clone();
        let blurs = blurs.clone();
        move || view! { <ReenableSurvivor focuses={focuses} blurs={blurs} /> }
    })
    .expect("mount");

    app.focus("c").expect("focus c");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("c"))
    );

    app.click_label("go").expect("hide c and enable a");

    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("a")),
        "an old-generation survivor re-enabled by the frame takes over"
    );
    assert_eq!(focuses.get(), 1, "one settlement focus on a");
    assert_eq!(blurs.get(), 0, "the unmounted c cannot receive a blur");
}

#[component]
fn Bomb() -> MountResult<MountPlan> {
    Err(MountError::Component("bomb"))
}

#[component]
fn FailedFrame(focuses: Rc<Cell<u32>>, blurs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let disabled = signal(false);
    let armed = signal(false);
    let is_disabled = memo(move || disabled.get());
    let when = memo(move || armed.get());
    let victim_focus = focuses.clone();
    let victim_blur = blurs.clone();

    view! {
        <view>
            <button
                aria:label="victim"
                disabled={is_disabled}
                on:focus={move |_event: FocusEvent| {
                    victim_focus.set(victim_focus.get() + 1);
                }}
                on:blur={move |_event: BlurEvent| {
                    victim_blur.set(victim_blur.get() + 1);
                }}
            >"Victim"</button>
            <Show when={when}>
                <Bomb />
            </Show>
            <button aria:label="safe">"Safe"</button>
            <button aria:label="go" on:click={move || {
                disabled.set(true);
                armed.set(true);
            }}>"Go"</button>
            <button aria:label="fix" on:click={move || armed.set(false)}>"Fix"</button>
        </view>
    }
}

#[test]
fn a_failed_frame_does_not_leave_a_disabled_target_focused() {
    let focuses = Rc::new(Cell::new(0));
    let blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let focuses = focuses.clone();
        let blurs = blurs.clone();
        move || view! { <FailedFrame focuses={focuses} blurs={blurs} /> }
    })
    .expect("mount");
    app.focus("victim").expect("focus victim");
    assert_eq!(focuses.get(), 1);

    let report = app
        .click_text("Go")
        .expect("the branch failure is contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))]
    );

    assert_eq!(
        app.focused(),
        None,
        "a failed frame must not report a disabled target as focused"
    );
    assert_eq!(
        app.focus("victim")
            .expect_err("focus agrees with the observation"),
        MountError::Component("focus target is not focusable")
    );

    app.click_text("Fix")
        .expect("the next legal command recovers");
    assert_eq!(
        app.focused(),
        None,
        "the failed frame never published a focus move"
    );
    assert_eq!(
        blurs.get(),
        0,
        "no blur or settlement is dispatched for an unpublished frame"
    );
}

#[component]
fn CascadingRows(
    count: usize,
    last_focuses: Rc<Cell<u32>>,
    last_blurs: Rc<Cell<u32>>,
) -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch((0..count).map(|index| format!("row {index}")));
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let row_id = row.id();
                    let todo = row.key();
                    let del_store = row_store.clone();
                    view! {
                        <button
                            aria:label={once(format!("row {}", todo.raw()))}
                            on:focus={move |_event: FocusEvent| {
                                let _ = del_store.remove(row_id);
                            }}
                        >"row"</button>
                    }
                }}
            </For>
            <button
                aria:label="last"
                on:focus={move |_event: FocusEvent| {
                    last_focuses.set(last_focuses.get() + 1);
                }}
                on:blur={move |_event: BlurEvent| {
                    last_blurs.set(last_blurs.get() + 1);
                }}
            >"Last"</button>
        </view>
    }
}

fn cascade(rows: usize) -> (Runtime, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let last_focuses = Rc::new(Cell::new(0));
    let last_blurs = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let last_focuses = last_focuses.clone();
        let last_blurs = last_blurs.clone();
        move || {
            view! {
                <CascadingRows count={rows} last_focuses={last_focuses} last_blurs={last_blurs} />
            }
        }
    })
    .expect("mount");
    app.click_text("Seed").expect("seed rows");
    (app, last_focuses, last_blurs)
}

#[test]
fn a_cascade_that_converges_on_the_cap_keeps_its_valid_target() {
    let (mut app, last_focuses, last_blurs) = cascade(8);
    let first = labels_with_prefix(&app, "row ").remove(0);
    app.focus(&first).expect("focus the first row");

    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("last")),
        "the eighth settlement lands on a stable target"
    );
    assert_eq!(last_focuses.get(), 1);
    assert_eq!(
        last_blurs.get(),
        0,
        "a converged cascade must not blur the final target"
    );

    let (mut app, last_focuses, last_blurs) = cascade(7);
    let first = labels_with_prefix(&app, "row ").remove(0);
    app.focus(&first).expect("focus the first row");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("last")),
        "the same target is stable below the cap"
    );
    assert_eq!(last_focuses.get(), 1);
    assert_eq!(last_blurs.get(), 0);
}

#[test]
fn a_panicking_focus_handler_restores_the_event_slot() {
    #[component]
    fn PanicOnFocus() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="panel"
                on:focus={move |_event: FocusEvent| -> () {
                    panic!("boom");
                }}
            >
                <text>"panel"</text>
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicOnFocus /> }).expect("mount");

    let report = app
        .focus("panel")
        .expect("the handler panic is contained in the report");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message() == "boom"
    ));

    assert_eq!(
        app.focused().map(|focus| focus.tag),
        Some("view"),
        "the target stays mounted and focusable after the unwind"
    );
    app.focus("panel")
        .expect("the same target is still focusable and already focused");
    let report = app
        .click_label("panel")
        .expect("an unhandled routed click is a no-op turn");
    assert!(
        report.is_ok(),
        "the focus slot did not become a phantom click handler"
    );
}

#[test]
fn focus_rejects_unknown_and_non_focusable_targets() {
    #[component]
    fn Plain() -> MountResult<MountPlan> {
        view! {
            <view aria:label="plain">
                <text>"plain"</text>
            </view>
        }
    }

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Plain /> }).expect("mount");

    assert_eq!(
        app.focus("plain")
            .expect_err("a plain view is not a focus target"),
        MountError::Component("focus target is not focusable")
    );
    assert_eq!(
        app.focus("missing").expect_err("an unknown label"),
        MountError::Component("focus target not found")
    );
    assert_eq!(
        app.focus_next().expect_err("there is no focusable control"),
        MountError::Component("no focusable target")
    );
    assert_eq!(app.focused(), None);
}

#[component]
fn FocusFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="victim"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >"Victim"</button>
            <button aria:label="other">"Other"</button>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

#[test]
fn a_focus_move_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <FocusFlushFailure /> })
        .expect("mount");
    let victim = app
        .presentation()
        .expect("snapshot")
        .find_label("victim")
        .expect("victim")
        .id();

    let report = app
        .focus("victim")
        .expect("the focus flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "the failing branch factory is the turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed flush committed the focus revision before reporting the factory error"
    );
    // 失败的结构刷新仍在 `refresh_tree_once` 里提交树的 revision，焦点状态
    // 已随提交进入 presentation；`changed` 与 reveal 描述的都是这份已提交
    // 状态，而不是未发布的帧。这里固定该观察，避免把收尾错误误当成“没有
    // 发布新帧”。
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(victim),
        "the failed flush still commits the settled focus to the presentation"
    );
    assert!(
        report.reveal().focus_changed(),
        "reveal describes the committed focus, not an unpublished frame"
    );

    // 失败帧之后 runtime 仍接受下一次输入。重试由新的 turn 承担；同一 turn
    // 内再 flush 一次只会把同一个 factory 错误重复写进报告。
    let report = app
        .focus("other")
        .expect("the next focus turn still dispatches");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "the still-broken branch is retried once by the next turn"
    );
}

#[component]
fn BlurFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="victim"
                on:blur={move |_event: BlurEvent| open.set(true)}
            >"Victim"</button>
            <button aria:label="other">"Other"</button>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

#[test]
fn a_blur_move_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <BlurFlushFailure /> }).expect("mount");
    app.focus("victim").expect("focus the victim");

    let report = app
        .focus("other")
        .expect("the blur flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "the on:blur branch factory is the turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed blur flush still committed the cleared focus before reporting the factory error"
    );
}

#[test]
fn a_traversal_focus_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <FocusFlushFailure /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");

    let report = app
        .focus_next_in(window)
        .expect("the traversal flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "Tab's focus turn reports the failing branch factory"
    );
    // 失败的刷新仍先在 `refresh_tree_once` 里提交焦点 revision；changed 与
    // reveal 描述这份已提交帧，而不是收尾是否成功。
    let snapshot = app.presentation_of(window).expect("snapshot");
    let victim = snapshot.find_label("victim").expect("victim").id();
    assert!(
        report.changed(),
        "the failed traversal flush committed the moved focus"
    );
    assert!(
        report.reveal().focus_changed(),
        "the traversal reports the committed focus reveal"
    );
    assert_eq!(
        snapshot.focus(),
        Some(victim),
        "the committed frame carries the moved focus"
    );
}

#[test]
fn a_window_blur_flush_failure_is_reported_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <BlurFlushFailure /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let victim = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("victim")
        .expect("victim")
        .id();
    app.focus_node(victim).expect("focus the victim");

    let report = app
        .blur_in(window)
        .expect("the window blur failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "the failed flush is reported once, not once per flush attempt"
    );
    assert!(
        report.changed(),
        "the failed blur_in flush still committed the cleared focus"
    );
    assert!(
        report.reveal().focus_changed(),
        "the blur_in turn reports the committed focus reveal"
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        None,
        "the committed frame no longer carries focus"
    );
}

/// 焦点处理器先写入一个活信号，再在被拒绝的 Memo 写入上留下 Context fault。
/// 收尾在刷新之前停住（Stalled），补发刷新必须发布这两项并报告 changed。
#[component]
fn StalledRetryProbe() -> MountResult<MountPlan> {
    let ticks = signal(0_i32);
    let sink = signal(0_i32);
    let shown = memo(move || format!("tick={}", ticks.get()));
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <text aria:label="status">{shown}</text>
            <button
                aria:label="victim"
                on:focus={move |_event: FocusEvent| {
                    ticks.set(1);
                    let _ = lazy.get();
                }}
            >"Victim"</button>
        </view>
    }
}

#[test]
fn a_stalled_focus_retry_publishes_and_reports_changed() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StalledRetryProbe /> })
        .expect("mount");

    let report = app
        .focus("victim")
        .expect("the stalled flush is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the pre-refresh Memo fault is the turn's typed error"
    );
    assert!(
        report.changed(),
        "the Stalled retry published the focus and the live signal write"
    );
    assert!(
        report.reveal().focus_changed(),
        "the retry published the focus frame it reveals"
    );
    assert!(
        app.texts().iter().any(|text| text == "tick=1"),
        "the retry published the handler's live write"
    );
    let snapshot = app.presentation().expect("snapshot");
    let victim = snapshot.find_label("victim").expect("victim").id();
    assert_eq!(
        snapshot.focus(),
        Some(victim),
        "the retry published the focus it moved"
    );
}

/// blur 处理器留下 Context fault，同时打开一个失败 factory 的 Show。Stalled
/// 的补发刷新只运行一次：报告恰好是 Context + 一次 FactoryFailed；再收尾
/// 一次会追加第二个 factory 错误。
#[component]
fn StalledBlurFactoryProbe() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <view>
            <button
                aria:label="victim"
                on:blur={move |_event: BlurEvent| {
                    let _ = lazy.get();
                    open.set(true);
                }}
            >"Victim"</button>
            <button aria:label="other">"Other"</button>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

#[test]
fn a_stalled_blur_turn_finalizes_exactly_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StalledBlurFactoryProbe /> })
        .expect("mount");
    let victim = app
        .presentation()
        .expect("snapshot")
        .find_label("victim")
        .expect("victim")
        .id();
    app.focus_node(victim).expect("focus the victim");

    let report = app
        .blur_node(victim)
        .expect("the stalled blur is contained in the turn report");
    assert_eq!(
        report.errors(),
        [
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                phase: Phase::Memo,
            }),
            TurnError::FactoryFailed(MountError::Component("bomb")),
        ],
        "the retry flush runs once; a second finalize would repeat the factory error"
    );
}

#[component]
fn BlurNodeFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="victim"
                on:blur={move |_event: BlurEvent| open.set(true)}
            >"Victim"</button>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

#[test]
fn a_blur_node_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <BlurNodeFlushFailure /> })
        .expect("mount");
    let victim = app
        .presentation()
        .expect("snapshot")
        .find_label("victim")
        .expect("victim")
        .id();
    app.focus_node(victim).expect("focus the victim");

    let report = app
        .blur_node(victim)
        .expect("the blur node flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "the on:blur branch factory is the turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed blur_node flush still committed the cleared focus before reporting the factory error"
    );
}

#[test]
fn a_root_blur_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <BlurNodeFlushFailure /> })
        .expect("mount");
    app.focus("victim").expect("focus the victim");

    let report = app
        .blur()
        .expect("the root blur flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "the on:blur branch factory is the root blur turn's typed error"
    );
    assert!(
        report.changed(),
        "the failed root blur flush still committed the cleared focus"
    );
    assert!(
        report.reveal().focus_changed(),
        "the root blur turn reports the committed focus reveal"
    );
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        None,
        "the committed frame no longer carries focus"
    );
}

#[component]
fn RootTraversalFlushFailure() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    view! {
        <view>
            <button
                aria:label="first"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >"First"</button>
            <button
                aria:label="second"
                on:focus={move |_event: FocusEvent| open.set(true)}
            >"Second"</button>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

#[test]
fn a_root_focus_next_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RootTraversalFlushFailure /> })
        .expect("mount");

    let report = app
        .focus_next()
        .expect("the traversal flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "focus_next reports the failing branch factory exactly once"
    );
    let snapshot = app.presentation().expect("snapshot");
    let first = snapshot.find_label("first").expect("first").id();
    assert!(
        report.changed(),
        "the failed traversal flush committed the moved focus"
    );
    assert!(
        report.reveal().focus_changed(),
        "the traversal reports the committed focus reveal"
    );
    assert_eq!(
        snapshot.focus(),
        Some(first),
        "the committed frame carries the moved focus"
    );
}

#[test]
fn a_root_focus_previous_flush_failure_is_contained_in_the_turn_report() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RootTraversalFlushFailure /> })
        .expect("mount");

    let report = app
        .focus_previous()
        .expect("the traversal flush failure is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component("bomb"))],
        "focus_previous reports the failing branch factory exactly once"
    );
    let snapshot = app.presentation().expect("snapshot");
    let second = snapshot.find_label("second").expect("second").id();
    assert!(
        report.changed(),
        "the failed backward traversal flush committed the moved focus"
    );
    assert!(
        report.reveal().focus_changed(),
        "the backward traversal reports the committed focus reveal"
    );
    assert_eq!(
        snapshot.focus(),
        Some(second),
        "the committed frame carries the moved focus"
    );
}

/// 失败的焦点收尾在值阶段之前取走了 Memo fault：Context 作为本轮的主错误
/// 报告，不能留给下一次无关刷新。失败的 Show 分支仍带 dirty 标记，由新的
/// 刷新重试一次。
#[component]
fn ResidualFaultProbe() -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let armed = signal(false);
    let tick = signal(0_i32);
    let sink = signal(0_i32);
    let poisoned = memo(move || {
        let value = tick.get();
        if armed.get() {
            sink.set(value);
        }
        format!("tick={value}")
    });
    view! {
        <view>
            <text aria:label="poisoned">{poisoned}</text>
            <button
                aria:label="victim"
                on:focus={move |_event: FocusEvent| {
                    armed.set(true);
                    tick.set(1);
                    open.set(true);
                }}
            >"Victim"</button>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

#[test]
fn a_failed_focus_refresh_reports_its_memo_fault_in_the_same_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ResidualFaultProbe /> })
        .expect("mount");
    let baseline = app.presentation().expect("snapshot");
    assert_eq!(baseline.focus(), None, "the baseline frame has no focus");

    let report = app
        .focus("victim")
        .expect("the failed refresh is returned as a turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the flush fault is reported in this turn, not deferred"
    );
    // 这次失败发生在树刷新之前，没有提交新的 revision；宿主的已提交帧
    // 仍是旧快照，不能为未发布的焦点请求显露，也不能报告 changed。
    assert!(
        !report.changed(),
        "a flush that stops before committing reports no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "no reveal is requested for the unpublished focus"
    );
    assert_eq!(
        app.presentation().expect("cached frame").focus(),
        None,
        "the pre-refresh failure did not commit the focus move"
    );

    let refresh = app
        .refresh()
        .expect("the still-broken branch is retried by the next refresh");
    assert!(
        !refresh
            .errors()
            .iter()
            .any(|error| matches!(error, MountError::Context { .. })),
        "the Context fault was not deferred to the next refresh: {:?}",
        refresh.errors()
    );
    assert!(
        !refresh.errors().is_empty(),
        "the failed Show branch is retried by the next refresh"
    );
}

/// 结构阶段（`For` 装配新行）创建、值阶段第一次读取的 memo：焦点处理器
/// 插入一行并打开失败分支，两件事在同一次刷新里发生。`For` 新挂载行不
/// 运行分支预刷新，compute 因此在树的值阶段以 `Phase::Memo` 运行。`mode`
/// 选择它留下的 typed 失败：1 = Context fault + 创建拒绝，2 = Todo 事务
/// Write 错误，3 = 仅创建拒绝。
#[component]
fn RefreshedLazyRowResiduals(mode: u8) -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let open = signal(false);
    let when = memo(move || open.get());
    let sink = signal(0_i32);
    let focus_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button
                aria:label="victim"
                on:focus={move |_event: FocusEvent| {
                    open.set(true);
                    let _ = focus_store.insert("lazy");
                }}
            >"Victim"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let memo_store = row_store.clone();
                    let probe = memo(move || {
                        match mode {
                            1 => {
                                sink.set(1);
                                let _rejected = signal(1_u32);
                            }
                            2 => {
                                let _ = memo_store.insert("ghost");
                            }
                            _ => {
                                let _rejected = signal(1_u32);
                            }
                        }
                        String::from("lazy")
                    });
                    view! { <view><text>{probe}</text></view> }
                }}
            </For>
            <Show when={when}><Bomb /></Show>
        </view>
    }
}

/// 公开路径的 OBS7 残留折叠：memo 在结构阶段创建（刷新前不在 live 集合
/// 里）、在同一次失败刷新的值阶段第一次计算，`Refreshed` 焦点 turn 把它的
/// Context/Write/创建拒绝并入同一报告。修复前源码注释称“公共 API 构造
/// 不出该场景”，这是错的；这些用例固定公开构造路径。
#[test]
fn a_refreshed_focus_turn_folds_a_lazy_memos_residual_channels() {
    let cases: [(u8, Vec<TurnError>); 3] = [
        (
            1,
            vec![
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                }),
                TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
            ],
        ),
        (
            2,
            vec![TurnError::Reactive(ReactiveError::Write(
                WriteError::Context {
                    operation: "RowStore::insert",
                    phase: Phase::Memo,
                },
            ))],
        ),
        (
            3,
            vec![TurnError::Creation(CreationError::NoOwner {
                phase: Phase::Memo,
            })],
        ),
    ];
    for (mode, residuals) in cases {
        let mut app = Runtime::with_clock(FakeClock::new());
        app.mount(move || view! { <RefreshedLazyRowResiduals mode={mode} /> })
            .expect("mount the lazy residual host");

        let mut expected = vec![TurnError::FactoryFailed(MountError::Component("bomb"))];
        expected.extend(residuals);
        let report = app
            .focus("victim")
            .expect("the refreshed focus turn is contained");
        assert_eq!(
            report.errors(),
            expected,
            "mode {mode}: the lazy memo's residual channels are folded into the same turn"
        );
    }
}

/// 一次性的 Memo 阶段写故障：焦点处理器只写一个 live memo 的源信号，
/// 故障在收尾的错误阶段出现，刷新在提交任何树之前停住。`Rc<Cell<bool>>`
/// 保证只有第一次结算故障。
#[component]
fn FocusOnceFault(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let trigger = signal(0_i32);
    let sink = signal(0_i32);
    let shown = memo(move || {
        let value = trigger.get();
        // 挂载时 value 为 0，不触发故障；焦点处理器写 1 后才在结算里故障。
        if value == 1 && armed.get() {
            armed.set(false);
            sink.set(value);
        }
        format!("tick={value}")
    });
    view! {
        <view>
            <text aria:label="tick">{shown}</text>
            <button aria:label="first">"First"</button>
            <button
                aria:label="second"
                on:focus={move |_event: FocusEvent| trigger.set(1)}
            >"Second"</button>
        </view>
    }
}

#[test]
fn a_failed_focus_move_restores_the_baseline_for_the_next_focus_turn() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <FocusOnceFault armed={armed} /> }
    })
    .expect("mount");
    app.focus("first").expect("focus the first button");
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("first"))
    );

    let report = app
        .focus("second")
        .expect("the pre-refresh fault is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            phase: Phase::Memo,
        })],
        "the live memo's Memo-phase write is the turn's typed error"
    );
    assert!(
        !report.changed(),
        "a focus move that never commits publishes no change"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the unpublished focus move requests no reveal"
    );
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("first")),
        "the unpublished focus move is rolled back locally"
    );
    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("first"),
        "the cached committed frame still carries the old focus"
    );

    // 第二次移动必须从已提交的基线出发：本地焦点若停在未发布的 second，
    // move_focus 会 early-return，随后提交的那一帧既没有 changed 也没有
    // reveal。
    let report = app.focus("second").expect("the retried focus move commits");
    assert!(
        report.changed(),
        "the retried focus move reports the committed change"
    );
    assert!(
        report.reveal().focus_changed(),
        "the retried focus move reveals the committed focus"
    );
    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("second"),
        "the committed frame carries the moved focus"
    );
}

#[test]
fn a_failed_focus_move_in_a_window_restores_the_baseline_for_plain_turns() {
    let armed = Rc::new(Cell::new(true));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let armed = armed.clone();
        move |catalog| {
            let armed = armed.clone();
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                // factory 是可重入的 `Fn`：每次挂载都取一份新的故障开关。
                let armed = armed.clone();
                let trigger = signal(0_i32);
                let sink = signal(0_i32);
                let shown = memo(move || {
                    let value = trigger.get();
                    // 挂载时 value 为 0，不触发故障；焦点处理器写 1 后才在
                    // 结算里故障。文本是常量：这次写入不是可见变化，之后
                    // 的普通收尾没有值得提交的真实帧变化。
                    if value == 1 && armed.get() {
                        armed.set(false);
                        sink.set(value);
                    }
                    String::from("tick")
                });
                view! {
                    <view>
                        <text aria:label="window-tick">{shown}</text>
                        <button aria:label="window-first">"First"</button>
                        <button
                            aria:label="window-second"
                            on:focus={move |_event: FocusEvent| trigger.set(1)}
                        >"Second"</button>
                        <button aria:label="window-idle">"Idle"</button>
                    </view>
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.focus("window-first").expect("focus the first button");

    let failed = app
        .focus("window-second")
        .expect("the pre-refresh fault is contained");
    assert!(
        !failed.changed(),
        "a focus move that never commits publishes no change"
    );
    assert!(
        !failed.reveal().needs_reveal(),
        "the unpublished focus move requests no reveal"
    );
    assert_eq!(
        app.focused().and_then(|focus| focus.label),
        Some(String::from("window-first")),
        "the unpublished focus move is rolled back locally"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("window-first"),
        "the cached committed frame still carries the old focus"
    );

    // 恢复只改了本地状态：树的脏标记也必须回到 turn 前。已提交影子相同
    // 使等值提交不再谎报 changed，但它仍会推进 revision、重建影子并让宿主
    // 多做一次场景构建；空的 click 必须连 revision 都不推进。
    let revision = app
        .presentation_revision_of(window)
        .expect("window revision");
    let idle = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("window-idle")
        .expect("idle button")
        .id();
    let report = app
        .dispatch_intent(Intent::click(idle))
        .expect("an empty click in the window");
    assert!(
        !report.changed(),
        "an empty click after a failed focus move commits no identical frame"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the empty click requests no reveal"
    );
    assert_eq!(
        app.presentation_revision_of(window)
            .expect("window revision"),
        revision,
        "the empty click commits no identical revision"
    );

    let retried = app
        .focus("window-second")
        .expect("the retried focus move commits");
    assert!(
        retried.changed(),
        "the retried focus move reports the committed change"
    );
    assert!(
        retried.reveal().focus_changed(),
        "the retried focus move reveals the committed focus"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot
            .focus()
            .and_then(|focus| snapshot.node(focus))
            .and_then(|element| element.label()),
        Some("window-second"),
        "the committed frame carries the moved focus"
    );
}

/// 一次性的 Memo 阶段写故障：未绑定输入的失败编辑保留本地 `abX`/caret 3，
/// 已提交帧仍是 `ab`/caret 2；之后的收尾 flush 才发布这份帧。
#[component]
fn KeptEditFocusHost(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    view! {
        <text-input
            aria:label="kept-focus"
            on:input={move |_next: String| {
                if armed.get() {
                    let _ = lazy.get();
                }
            }}
        />
    }
}

/// 挂载 host 并留下一次未发布的编辑；`focused` 决定输入是否持有焦点。
fn kept_focus_host(focused: bool) -> (Runtime, NodeId) {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <KeptEditFocusHost armed={armed.clone()} /> }
    })
    .expect("mount");
    if focused {
        app.focus("kept-focus").expect("focus the input");
    }
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("kept-focus")
        .expect("input")
        .id();
    app.type_text_node(input, "ab").expect("type the base text");
    assert_eq!(app.caret("kept-focus"), Some(2));

    armed.set(true);
    let failed = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(app.caret("kept-focus"), Some(3));
    (app, input)
}

#[test]
fn re_focusing_the_current_target_reports_the_kept_frame_its_finalize_publishes() {
    let (mut app, input) = kept_focus_host(true);
    let revision = app.presentation_revision();

    let report = app
        .focus_node(input)
        .expect("re-focusing the current target is contained");
    assert!(
        report.changed(),
        "the finalize publishes the kept text frame even though focus did not move"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3"
    );
    assert!(
        !report.reveal().focus_changed(),
        "focus stayed on the same input"
    );
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("kept-focus").expect("input");
    assert_eq!(
        element.text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        element.edit().expect("edit state").caret(),
        3,
        "the committed frame carries the kept caret"
    );
}

#[test]
fn blurring_without_focus_reports_the_kept_frame_its_finalize_publishes() {
    let (mut app, _input) = kept_focus_host(false);
    let revision = app.presentation_revision();

    let report = app.blur().expect("blur without focus is contained");
    assert!(
        report.changed(),
        "the finalize publishes the kept text frame even though no focus moved"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "nothing is focused, so no committed focus/caret/preedit target moved"
    );
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("kept-focus").expect("input");
    assert_eq!(
        element.text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        element.edit().expect("edit state").caret(),
        3,
        "the committed frame carries the kept caret"
    );
}

#[test]
fn a_single_control_traversal_reports_the_kept_frame_its_finalize_publishes() {
    let (mut app, _input) = kept_focus_host(true);
    let revision = app.presentation_revision();

    let report = app
        .focus_next()
        .expect("traverse the single focusable control");
    assert!(
        report.changed(),
        "the finalize publishes the kept text frame even though the traversal kept focus"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the only focusable control was already focused"
    );
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("kept-focus").expect("input");
    assert_eq!(
        element.text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        element.edit().expect("edit state").caret(),
        3,
        "the committed frame carries the kept caret"
    );
}

/// 受控输入在一次失败的编辑 turn 里留下待结算的本地帧（本地 `abX`/caret 3，
/// 已提交 `ab`/2）。失败的命令不放弃派发：下一次焦点命令的收尾按投递滞后
/// 保留本地帧并把它发布为已提交帧；重复同样的焦点命令时已提交帧不变，
/// 报告保持静默。焦点命令本身不移动焦点。
#[component]
fn RealignKeptFocusHost(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
    let sink = signal(0_i32);
    let lazy = memo(move || {
        sink.set(1);
        1_i32
    });
    let draft = signal(String::from("ab"));
    view! {
        <text-input
            aria:label="realign-focus"
            value={draft}
            on:input={move |_next: String| {
                if armed.get() {
                    let _ = lazy.get();
                }
            }}
        />
    }
}

fn realign_kept_focus_host(focused: bool) -> (Runtime, Rc<Cell<bool>>, NodeId) {
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let armed = armed.clone();
        move || view! { <RealignKeptFocusHost armed={armed.clone()} /> }
    })
    .expect("mount");
    if focused {
        app.focus("realign-focus").expect("focus the input");
    }
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("realign-focus")
        .expect("input")
        .id();
    app.set_caret_node(input, 2)
        .expect("commit the caret at the end");
    // 先固定一份与当前 revision 匹配的已提交快照；失败的编辑不推进
    // revision，缓存保持 turn 前帧。
    app.presentation().expect("snapshot");

    armed.set(true);
    let failed = app
        .type_text_node(input, "X")
        .expect("the pre-refresh fault is contained");
    assert!(!failed.changed(), "the failed edit publishes no frame");
    assert_eq!(app.caret("realign-focus"), Some(3));
    armed.set(false);
    (app, armed, input)
}

#[test]
fn re_focusing_a_kept_caret_publishes_the_kept_frame_then_reports_no_change() {
    let (mut app, _armed, input) = realign_kept_focus_host(true);
    let revision = app.presentation_revision();

    let report = app
        .focus_node(input)
        .expect("re-focusing the current target is contained");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    assert!(
        report.changed(),
        "the finalize publishes the kept local text frame"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3 with the kept text"
    );
    assert!(
        !report.reveal().focus_changed(),
        "re-focusing the current target moves no focus"
    );
    assert_eq!(app.caret("realign-focus"), Some(3));
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("realign-focus").expect("input");
    assert_eq!(element.text_value(), Some("abX"));
    assert_eq!(element.edit().expect("edit state").caret(), 3);

    let report = app
        .focus_node(input)
        .expect("re-focusing again is contained");
    assert!(
        !report.changed(),
        "the committed frame is unchanged by the repeating focus command"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "nothing moved after the kept frame was published"
    );
    assert_eq!(app.caret("realign-focus"), Some(3));
}

#[test]
fn blurring_without_focus_publishes_the_kept_frame_then_reports_no_change() {
    let (mut app, _armed, _input) = realign_kept_focus_host(false);
    let revision = app.presentation_revision();

    let report = app.blur().expect("blur without focus is contained");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    assert!(
        report.changed(),
        "the finalize publishes the kept local text frame"
    );
    assert!(
        !report.reveal().caret_changed(),
        "the input is not focused, so the committed caret move requests no reveal"
    );
    assert!(
        !report.reveal().focus_changed(),
        "blurring without focus moves no focus"
    );
    assert_eq!(app.caret("realign-focus"), Some(3));
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("realign-focus").expect("input");
    assert_eq!(element.text_value(), Some("abX"));
    assert_eq!(element.edit().expect("edit state").caret(), 3);

    let report = app.blur().expect("blur without focus again is contained");
    assert!(
        !report.changed(),
        "the committed frame is unchanged by the repeating blur"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "nothing is focused and nothing moved"
    );
    assert_eq!(app.caret("realign-focus"), Some(3));
}

#[test]
fn a_single_control_traversal_publishes_the_kept_frame_then_reports_no_change() {
    let (mut app, _armed, _input) = realign_kept_focus_host(true);
    let revision = app.presentation_revision();

    let report = app
        .focus_next()
        .expect("traverse the single focusable control");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    assert!(
        report.changed(),
        "the finalize publishes the kept local text frame"
    );
    assert!(
        report.reveal().caret_changed(),
        "the committed caret moved from 2 to 3 with the kept text"
    );
    assert!(
        !report.reveal().focus_changed(),
        "the only focusable control was already focused"
    );
    assert_eq!(app.caret("realign-focus"), Some(3));
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("realign-focus").expect("input");
    assert_eq!(element.text_value(), Some("abX"));
    assert_eq!(element.edit().expect("edit state").caret(), 3);

    let report = app
        .focus_next()
        .expect("the repeating traversal is contained");
    assert!(
        !report.changed(),
        "the committed frame is unchanged by the repeating traversal"
    );
    assert!(
        !report.reveal().needs_reveal(),
        "the only control is already focused and nothing moved"
    );
    assert_eq!(app.caret("realign-focus"), Some(3));
}

#[test]
fn blur_node_reports_the_kept_frame_the_cleared_focus_publishes() {
    let (mut app, input) = kept_focus_host(true);
    let revision = app.presentation_revision();

    let report = app.blur_node(input).expect("blur the focused input");
    assert!(
        report.changed(),
        "the finalize publishes the kept text frame together with the cleared focus"
    );
    assert!(
        report.reveal().focus_changed(),
        "the committed focus moved from the input to none"
    );
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the finalize commits the dirty tree"
    );
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("kept-focus").expect("input");
    assert_eq!(
        element.text_value(),
        Some("abX"),
        "the committed frame carries the kept edit"
    );
    assert_eq!(
        element.edit().expect("edit state").caret(),
        3,
        "the committed frame carries the kept caret"
    );
}

#[component]
fn ValueAdapterProbe() -> MountResult<MountPlan> {
    use crate::todo::{TodoFilter, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All).len().to_string())
    };
    let focus_store = store.clone();
    let blur_store = store.clone();
    view! {
        <view>
            <text aria:label="rows">{rows}</text>
            <button
                aria:label="write"
                on:focus={move |_event: FocusEvent| -> Result<(), WriteError> {
                    focus_store.insert("row")?;
                    Ok(())
                }}
            >"Write"</button>
            <button
                aria:label="refuse"
                on:focus={move |_event: FocusEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("focus refused"))
                }}
            >"Refuse"</button>
            <button
                aria:label="blur-write"
                on:blur={move |_event: BlurEvent| -> Result<(), WriteError> {
                    blur_store.insert("row")?;
                    Ok(())
                }}
            >"Blur Write"</button>
            <button
                aria:label="blur-refuse"
                on:blur={move |_event: BlurEvent| -> Result<(), HandlerError> {
                    Err(HandlerError::new("blur refused"))
                }}
            >"Blur"</button>
        </view>
    }
}

fn value_adapter_probe() -> Runtime {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ValueAdapterProbe /> })
        .expect("mount the value-adapter probe");
    app
}

fn row_count(app: &Runtime) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label("rows")
        .expect("the row count")
        .text()
}

#[test]
fn a_by_value_focus_handler_executes_its_write_op() {
    let mut app = value_adapter_probe();
    let report = app.focus("write").expect("the focus turn");
    assert_eq!(
        row_count(&app),
        "1",
        "the WriteOp returned by the by-value handler runs exactly once"
    );
    assert!(report.is_ok(), "the focus turn is clean: {report:?}");
    // `changed` 只反映焦点移动本身（聚焦新按钮必然提交一帧），无法单独
    // 证明 WriteOp；写执行由行计数固定，这里固定已提交的焦点证据。
    assert!(
        report.reveal().focus_changed(),
        "the committed focus move is the reveal evidence"
    );
}

#[test]
fn a_by_value_focus_handler_reports_its_err() {
    let mut app = value_adapter_probe();
    let report = app.focus("refuse").expect("the focus turn");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerFailed(error)] if error.message() == "focus refused"
        ),
        "the by-value focus handler's Err enters the turn report: {:?}",
        report.errors()
    );
}

#[test]
fn a_by_value_blur_handler_reports_its_err() {
    let mut app = value_adapter_probe();
    app.focus("blur-refuse").expect("focus the blur handler");
    let report = app.blur().expect("the blur turn");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerFailed(error)] if error.message() == "blur refused"
        ),
        "the by-value blur handler's Err enters the turn report: {:?}",
        report.errors()
    );
}

#[test]
fn a_by_value_blur_handler_executes_its_write_op() {
    let mut app = value_adapter_probe();
    app.focus("blur-write").expect("focus the blur writer");
    let report = app.blur().expect("the blur turn");
    assert_eq!(
        row_count(&app),
        "1",
        "the WriteOp returned by the by-value blur handler runs exactly once"
    );
    assert!(report.is_ok(), "the blur turn is clean: {report:?}");
    assert!(
        report.reveal().focus_changed(),
        "the committed blur is the reveal evidence; `changed` is focus move only"
    );
}

#[test]
fn blur_in_with_origin_delivers_pointer_origin_on_blur_event() {
    let seen_origin = Rc::new(Cell::new(None::<FocusOrigin>));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let seen_origin = Rc::clone(&seen_origin);
        move |catalog| {
            let seen_origin = Rc::clone(&seen_origin);
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let seen_origin = Rc::clone(&seen_origin);
                view! {
                    <button
                        aria:label="target"
                        on:blur={move |event: BlurEvent| seen_origin.set(Some(event.origin()))}
                    >"Target"</button>
                }
            })
        }
    })
    .expect("declare window");
    let window = app.show("main").expect("show window");
    app.focus("target").expect("focus target");

    let report = app
        .blur_in_with_origin(window, FocusOrigin::Pointer(Some(PointerType::Mouse)))
        .expect("pointer blur");
    assert!(report.changed());
    assert_eq!(
        seen_origin.get(),
        Some(FocusOrigin::Pointer(Some(PointerType::Mouse))),
        "blur_in_with_origin must preserve the pointer origin on BlurEvent"
    );
}

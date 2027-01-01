#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::*;
use crate::{component, memo, signal, view};

fn text_of(app: &Runtime, label: &str) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the input")
        .text_value()
        .unwrap_or_default()
        .to_owned()
}

fn input_id(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("the input")
        .id()
}

fn trace(app: &Runtime) -> Vec<TextTrace> {
    app.state.borrow().text_trace.iter().copied().collect()
}

/// 处理器不写 `value` 绑定：写入推迟到之后的按钮命令。
#[component]
fn Deferred() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    let first = signal(String::new());
    let second = signal(String::new());
    let calls = signal(0u32);

    view! {
        <view>
            <text-input
                aria:label="deferred"
                value={draft}
                on:input={move |value: String| {
                    let count = calls.get();
                    calls.set(count + 1);
                    if count == 0 {
                        first.set(value);
                    } else {
                        second.set(value);
                    }
                }}
            />
            <button aria:label="first" on:click={move || draft.set(first.get())}>
                "Deliver first"
            </button>
            <button aria:label="second" on:click={move || draft.set(second.get())}>
                "Deliver second"
            </button>
        </view>
    }
}

#[test]
fn a_late_settlement_of_an_older_edit_is_ignored() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Deferred /> }).expect("mount");
    let input = input_id(&app, "deferred");

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("first edit");
    // 移动 caret 结束连续输入 run，让两次编辑各有一个撤销步。
    app.set_caret_node(input, 2).expect("caret");
    app.insert_text_node(input, "c").expect("second edit");
    assert_eq!(text_of(&app, "deferred"), "abc");

    app.click_label("first")
        .expect("deliver the first edit's value");
    assert_eq!(
        text_of(&app, "deferred"),
        "abc",
        "the stale settlement must not roll the editor back"
    );

    app.click_label("second")
        .expect("deliver the second edit's value");
    assert_eq!(text_of(&app, "deferred"), "abc");

    let events = trace(&app);
    let origin = match events[0] {
        TextTrace::Remount { origin } => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events,
        [
            TextTrace::Remount { origin },
            TextTrace::LocalEdit {
                origin,
                revision: 1,
            },
            TextTrace::LocalEdit {
                origin,
                revision: 2,
            },
            TextTrace::StaleSettlement {
                origin,
                current: 2,
                stale: 1,
            },
            TextTrace::Settlement {
                origin,
                revision: 2,
                normalized: false,
            },
        ],
        "each delivery is classified once, in revision order"
    );

    app.undo_node(input)
        .expect("the stale settlement kept the newest history");
    assert_eq!(text_of(&app, "deferred"), "ab");
}

/// 处理器把值截断到两个字符：归一化后的提交值仍是这次编辑的结算。
#[component]
fn Capped() -> MountResult<MountPlan> {
    let draft = signal(String::from("abc"));

    view! {
        <text-input
            aria:label="cap"
            value={draft}
            on:input={move |value: String| draft.set(value.chars().take(2).collect())}
        />
    }
}

#[test]
fn a_normalizing_handler_settles_with_the_committed_value() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Capped /> }).expect("mount");
    let input = input_id(&app, "cap");

    app.set_caret_node(input, 3).expect("caret");
    app.insert_text_node(input, "Z").expect("edit");

    let snapshot = app.presentation().expect("snapshot");
    let field = snapshot.find_label("cap").expect("the input");
    assert_eq!(field.text_value(), Some("ab"));
    assert_eq!(
        field.edit().expect("edit").caret(),
        2,
        "the caret is clamped to the committed value"
    );

    let events = trace(&app);
    let origin = match events[0] {
        TextTrace::Remount { origin } => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events.last(),
        Some(&TextTrace::Settlement {
            origin,
            revision: 1,
            normalized: true,
        }),
        "the truncated value is the edit's settlement"
    );
}

/// 处理器把一位上限写回编辑前的值：相等写入仍表示应用处理了这次编辑。
#[component]
fn CappedAtOne() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));

    view! {
        <text-input
            aria:label="same"
            value={draft}
            on:input={move |value: String| draft.set(value.chars().take(1).collect())}
        />
    }
}

#[test]
fn a_handler_that_writes_the_old_value_settles_the_edit() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <CappedAtOne /> }).expect("mount");
    let input = input_id(&app, "same");

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    assert_eq!(
        text_of(&app, "same"),
        "a",
        "a write of the old value still settles the edit"
    );

    let events = trace(&app);
    let origin = match events[0] {
        TextTrace::Remount { origin } => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events.last(),
        Some(&TextTrace::Settlement {
            origin,
            revision: 1,
            normalized: true,
        })
    );

    let recorded = events.len();
    app.undo_node(input)
        .expect("an edit with unchanged committed text records nothing");
    assert_eq!(trace(&app).len(), recorded, "undo dispatched no edit");
}

/// Store 字段与 Signal 一样：处理器写回旧值仍表示应用处理了这次编辑。
#[component]
fn StoreCappedAtOne() -> MountResult<MountPlan> {
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let row_store = store.clone();

    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || -> Result<(), WriteError> {
                    seed_store.insert("a")?;
                    Ok(())
                }}
            >"seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let id = row.id();
                    let edit_store = row_store.clone();
                    view! {
                        <text-input
                            aria:label="store-same"
                            value={row_store.title(id)}
                            on:input={move |value: String| {
                                let capped = value.chars().take(1).collect::<String>();
                                let _ = edit_store.set_title(id, capped);
                            }}
                        />
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_store_handler_that_writes_the_old_value_settles_the_edit() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StoreCappedAtOne /> }).expect("mount");
    app.click_label("seed").expect("seed the row");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("store-same")
        .expect("the input")
        .id();

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    assert_eq!(
        text_of(&app, "store-same"),
        "a",
        "a store write of the old value still settles the edit"
    );

    let events = trace(&app);
    assert!(
        matches!(
            events.last(),
            Some(TextTrace::Settlement {
                revision: 1,
                normalized: true,
                ..
            })
        ),
        "unexpected: {:?}",
        events.last()
    );
}

#[component]
fn Toggle() -> MountResult<MountPlan> {
    let visible = signal(true);
    let draft = signal(String::from("abcd"));
    let shown = memo(move || visible.get());

    view! {
        <view>
            <Show when={shown}>
                <text-input
                    aria:label="toggle"
                    value={draft}
                    on:input={move |value: String| draft.set(value)}
                />
            </Show>
            <button aria:label="hide-toggle" on:click={move || visible.set(false)}>
                "Hide"
            </button>
            <button aria:label="show-toggle" on:click={move || visible.set(true)}>
                "Show"
            </button>
        </view>
    }
}

#[test]
fn a_same_key_remount_starts_a_new_origin_and_revision() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Toggle /> }).expect("mount");
    let first = input_id(&app, "toggle");
    app.set_caret_node(first, 4).expect("caret");
    app.insert_text_node(first, "X").expect("edit");

    app.click_label("hide-toggle").expect("hide the input");
    assert_eq!(app.node_status(first), NodeStatus::Stale);
    app.click_label("show-toggle")
        .expect("show the input again");
    let second = input_id(&app, "toggle");
    assert_ne!(first, second, "a remount is a new node identity");
    let before_undo = trace(&app).len();
    app.undo_node(second)
        .expect("the remount starts with an empty history");
    assert_eq!(trace(&app).len(), before_undo, "undo dispatched no edit");
    app.set_caret_node(second, 0).expect("caret");
    app.insert_text_node(second, "Y").expect("edit the remount");
    assert_eq!(
        app.insert_text_node(first, "Z"),
        Err(DispatchError::StaleNode(first)),
        "a delivery to the old mount is rejected"
    );
    assert_eq!(app.undo_node(first), Err(DispatchError::StaleNode(first)));

    let events = trace(&app);
    let origins: Vec<u64> = events
        .iter()
        .filter_map(|event| match event {
            TextTrace::Remount { origin } => Some(*origin),
            _ => None,
        })
        .collect();
    assert_eq!(origins.len(), 2, "each mount records its origin");
    assert_ne!(origins[0], origins[1], "a remount gets a fresh origin");
    assert!(
        events.contains(&TextTrace::LocalEdit {
            origin: origins[0],
            revision: 1,
        }),
        "the first mount starts at revision one"
    );
    assert!(
        events.contains(&TextTrace::LocalEdit {
            origin: origins[1],
            revision: 1,
        }),
        "the remount restarts revisions"
    );
    assert!(
        events.contains(&TextTrace::Settlement {
            origin: origins[1],
            revision: 1,
            normalized: false,
        }),
        "the remounted input settles its own edit"
    );
}

/// 最新编辑先结算后，旧 revision 的晚到值不能被当成新的当前结算。
#[test]
fn a_settled_edit_keeps_older_late_values_stale() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Deferred /> }).expect("mount");
    let input = input_id(&app, "deferred");

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("first edit");
    app.set_caret_node(input, 2).expect("caret");
    app.insert_text_node(input, "c").expect("second edit");

    app.click_label("second")
        .expect("deliver the newest edit's value");
    assert_eq!(text_of(&app, "deferred"), "abc");
    app.click_label("first")
        .expect("deliver the older edit's value");
    assert_eq!(
        text_of(&app, "deferred"),
        "abc",
        "a settled revision must stay stale"
    );

    let events = trace(&app);
    let origin = match events[0] {
        TextTrace::Remount { origin } => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events.last(),
        Some(&TextTrace::StaleSettlement {
            origin,
            current: 2,
            stale: 1,
        })
    );

    app.undo_node(input)
        .expect("the stale delivery kept the history");
    assert_eq!(text_of(&app, "deferred"), "ab");
}

/// Memo 值绑定读取 draft 与 cap；处理器只把 cap 写成相同值，推迟 draft。
#[component]
fn DeferredMemo() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    let cap = signal(10u32);
    let shown = memo(move || {
        draft
            .get()
            .chars()
            .take(cap.get() as usize)
            .collect::<String>()
    });

    view! {
        <text-input
            aria:label="deferred-memo"
            value={shown}
            on:input={move |_value: String| cap.set(cap.get())}
        />
    }
}

#[test]
fn a_deferred_memo_write_does_not_roll_back_the_edit() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <DeferredMemo /> }).expect("mount");
    let input = input_id(&app, "deferred-memo");

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    assert_eq!(
        text_of(&app, "deferred-memo"),
        "ab",
        "a written memo dependency is not the value write"
    );

    let events = trace(&app);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TextTrace::Settlement { .. })),
        "an equal dependency write must not settle the edit"
    );
}

/// 闭包降级的隐式 memo `value`；处理器把旧值相等地写回依赖。
#[component]
fn ImplicitMemoEqualWrite() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    view! {
        <text-input
            aria:label="implicit-memo-equal"
            value={move || draft.get()}
            on:input={move |_value: String| draft.set(draft.get())}
        />
    }
}

#[test]
fn an_equal_write_cannot_settle_an_implicit_memo_editor() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ImplicitMemoEqualWrite /> })
        .expect("mount");
    let diagnostics = app.take_diagnostics();
    assert!(
        matches!(
            diagnostics.as_slice(),
            [RuntimeDiagnostic::MemoValueBinding { .. }]
        ),
        "the implicit memo binding is diagnosed: {diagnostics:?}"
    );

    let input = input_id(&app, "implicit-memo-equal");
    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    assert_eq!(text_of(&app, "implicit-memo-equal"), "ab");

    let events = trace(&app);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TextTrace::Settlement { .. })),
        "an equal write must not settle an implicit memo editor: {events:?}"
    );
}

/// Memo 绑定的计算值随处理器写入变化时仍按结算处理。
#[component]
fn MemoIdentity() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    let shown = memo(move || draft.get());

    view! {
        <text-input
            aria:label="memo-identity"
            value={shown}
            on:input={move |value: String| draft.set(value)}
        />
    }
}

#[test]
fn a_memo_value_binding_settles_a_changed_value() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <MemoIdentity /> }).expect("mount");
    let input = input_id(&app, "memo-identity");

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    assert_eq!(text_of(&app, "memo-identity"), "ab");

    let events = trace(&app);
    let origin = match events[0] {
        TextTrace::Remount { origin } => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events.last(),
        Some(&TextTrace::Settlement {
            origin,
            revision: 1,
            normalized: false,
        })
    );
}

#[component]
fn Resettable(calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let draft = signal(String::from("abcd"));

    view! {
        <view>
            <text-input
                aria:label="reset"
                value={draft}
                on:input={move |value: String| {
                    calls.set(calls.get() + 1);
                    draft.set(value);
                }}
            />
            <button
                aria:label="external"
                on:click={move || draft.set(String::from("remote"))}
            >
                "External"
            </button>
        </view>
    }
}

#[test]
fn an_external_reset_during_composition_traces_the_cancellation() {
    let calls = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let calls = calls.clone();
        move || view! { <Resettable calls={calls} /> }
    })
    .expect("mount");
    let input = input_id(&app, "reset");

    app.set_selection_node(input, 1, 3).expect("selection");
    app.compose_start_node(input).expect("start composing");
    app.compose_update_node(input, "ni").expect("preedit");
    assert_eq!(
        app.presentation()
            .expect("snapshot")
            .find_label("reset")
            .expect("the input")
            .edit()
            .expect("edit")
            .preedit(),
        Some("ni")
    );

    app.click_label("external")
        .expect("replace the value from outside");
    let snapshot = app.presentation().expect("snapshot");
    let field = snapshot.find_label("reset").expect("the input");
    assert_eq!(field.text_value(), Some("remote"));
    let edit = field.edit().expect("edit");
    assert_eq!((edit.caret(), edit.anchor()), (6, 6));
    assert_eq!(edit.selection(), None);
    assert_eq!(edit.preedit(), None);
    assert_eq!(edit.composition(), None);
    assert_eq!(calls.get(), 0, "the cancellation dispatches no on:input");

    let events = trace(&app);
    let origin = match events[0] {
        TextTrace::Remount { origin } => origin,
        other => panic!("the first event is the mount: {other:?}"),
    };
    assert_eq!(
        events.last(),
        Some(&TextTrace::CompositionCancelledByReset {
            origin,
            revision: 0,
        })
    );
}

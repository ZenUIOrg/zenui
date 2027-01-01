//! ElementRef 生命周期、关系解析与组件能力的 headless 覆盖。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::prelude::*;
use crate::runtime::*;

fn labelled(snapshot: &PresentationSnapshot, label: &str) -> NodeId {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

#[test]
fn focus_and_blur_capabilities_settle_at_turn_end() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let target_slot = Rc::new(Cell::new(None));
    let errors = Rc::new(RefCell::new(Vec::new()));
    let handle = Rc::clone(&target_slot);
    let errors_for_mount = Rc::clone(&errors);
    app.mount(move || {
        let target = element_ref();
        handle.set(Some(target));
        let focus_errors = Rc::clone(&errors_for_mount);
        let blur_errors = Rc::clone(&errors_for_mount);
        view! {
            <view>
                <button ref={target} aria:label="target">"Target"</button>
                <button
                    aria:label="focus"
                    on:click={move || {
                        if let Err(error) = target.focus() {
                            focus_errors.borrow_mut().push(error);
                        }
                    }}
                >"Focus"</button>
                <button
                    aria:label="blur"
                    on:click={move || {
                        if let Err(error) = target.blur() {
                            blur_errors.borrow_mut().push(error);
                        }
                    }}
                >"Blur"</button>
            </view>
        }
    })
    .expect("mount");

    let snapshot = app.presentation().expect("snapshot");
    let target = labelled(&snapshot, "target");
    assert_eq!(snapshot.focus(), None);

    let focus_button = labelled(&snapshot, "focus");
    let report = app.activate_node(focus_button).expect("focus click");
    assert!(report.changed(), "the queued focus committed a frame");
    assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        Some(target),
        "focus runs after the handler, inside the same turn"
    );

    let blur_button = labelled(&snapshot, "blur");
    let report = app.activate_node(blur_button).expect("blur click");
    assert!(report.changed());
    assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
    assert_eq!(app.presentation().expect("snapshot").focus(), None);
}

#[test]
fn direct_plan_construction_can_bind_a_reference() {
    use crate::view::{element_with_ref, text_static};

    let mut app = Runtime::with_clock(FakeClock::new());
    let reference = app
        .element_ref_in(app.app_owner())
        .expect("create a ref outside component setup");
    app.mount(move || {
        Ok(MountPlan::new(vec![element_with_ref(
            "button",
            reference,
            Vec::new(),
            vec![text_static("Direct")],
        )]))
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    assert!(
        snapshot.elements().any(|element| element.tag() == "button"),
        "the direct plan mounted the referenced element"
    );
}

#[test]
fn capability_settlement_is_bounded_for_focus_ping_pong() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let first = element_ref();
        let second = element_ref();
        view! {
            <view>
                <button
                    ref={first}
                    aria:label="first"
                    on:focus={move || {
                        let _ = second.focus();
                    }}
                >"First"</button>
                <button
                    ref={second}
                    aria:label="second"
                    on:focus={move || {
                        let _ = first.focus();
                    }}
                >"Second"</button>
                <button
                    aria:label="go"
                    on:click={move || {
                        let _ = first.focus();
                    }}
                >"Go"</button>
            </view>
        }
    })
    .expect("mount");

    let go = labelled(&app.presentation().expect("snapshot"), "go");
    let report = app.activate_node(go).expect("focus click");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::BudgetExceeded(_))),
        "mutual focus handlers stop at the settlement budget: {:?}",
        report.errors()
    );
}

#[test]
fn a_bound_ref_keeps_its_element_across_value_updates() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let owner = app.app_owner();
    let text = app
        .signal_in(owner, String::from("first"))
        .expect("app signal");
    let target_slot = Rc::new(Cell::new(None));
    let handle = Rc::clone(&target_slot);
    app.mount(move || {
        let target = element_ref();
        handle.set(Some(target));
        view! {
            <view>
                <button ref={target} aria:label="target">{move || text.get()}</button>
                <button aria:label="update" on:click={move || text.set(String::from("second"))}>
                    "Update"
                </button>
            </view>
        }
    })
    .expect("mount");

    let before = labelled(&app.presentation().expect("snapshot"), "target");
    let update = labelled(&app.presentation().expect("snapshot"), "update");
    app.activate_node(update).expect("update click");
    let after = labelled(&app.presentation().expect("snapshot"), "target");
    assert_eq!(before, after, "a value update keeps the element identity");
}

#[test]
fn unbound_and_wrong_runtime_references_return_explicit_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let unbound = app
        .element_ref_in(app.app_owner())
        .expect("create an unbound ref");
    let observed = Rc::new(RefCell::new(None));
    let observed_for_mount = Rc::clone(&observed);
    app.mount(move || {
        *observed_for_mount.borrow_mut() = Some(unbound.anchor().map(|_| ()));
        view! { <view /> }
    })
    .expect("mount");
    assert_eq!(*observed.borrow(), Some(Err(ElementRefError::Unbound)));

    let mut other = Runtime::with_clock(FakeClock::new());
    let observed = Rc::new(RefCell::new(None));
    let observed_for_mount = Rc::clone(&observed);
    let foreign = app
        .element_ref_in(app.app_owner())
        .expect("create a ref in the first runtime");
    other
        .mount(move || {
            *observed_for_mount.borrow_mut() = Some(foreign.anchor().map(|_| ()));
            view! { <view /> }
        })
        .expect("mount");
    assert_eq!(
        *observed.borrow(),
        Some(Err(ElementRefError::WrongRuntime)),
        "a handle never crosses runtimes"
    );
}

#[test]
fn binding_a_foreign_reference_fails_the_mount() {
    let first = Runtime::with_clock(FakeClock::new());
    let foreign = first
        .element_ref_in(first.app_owner())
        .expect("create a ref in the first runtime");

    let mut second = Runtime::with_clock(FakeClock::new());
    let error = second
        .mount(move || view! { <button ref={foreign}>"Foreign"</button> })
        .expect_err("a foreign runtime reference is rejected");
    assert_eq!(
        error,
        MountError::ElementRef("the element ref belongs to another runtime")
    );
}

#[test]
fn duplicate_bindings_resolve_to_the_latest_live_element() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let target_slot = Rc::new(Cell::new(None));
    let errors = Rc::new(RefCell::new(Vec::new()));
    let handle = Rc::clone(&target_slot);
    let errors_for_mount = Rc::clone(&errors);
    app.mount(move || {
        let target = element_ref();
        handle.set(Some(target));
        let shown = signal(true);
        let first_errors = Rc::clone(&errors_for_mount);
        let error_probe = Rc::clone(&errors_for_mount);
        view! {
            <view>
                <button ref={target} aria:label="first">"First"</button>
                <Show when={move || shown.get()}>
                    <button ref={target} aria:label="second">"Second"</button>
                </Show>
                <button
                    aria:label="focus"
                    on:click={move || {
                        if let Err(error) = target.focus() {
                            first_errors.borrow_mut().push(error);
                        }
                    }}
                >"Focus"</button>
                <button
                    aria:label="hide"
                    on:click={move || shown.set(false)}
                >"Hide"</button>
                <button
                    aria:label="probe"
                    on:click={move || {
                        if let Err(error) = target.anchor().map(|_| ()) {
                            error_probe.borrow_mut().push(error);
                        }
                    }}
                >"Probe"</button>
            </view>
        }
    })
    .expect("mount");

    let snapshot = app.presentation().expect("snapshot");
    let second = labelled(&snapshot, "second");
    let focus = labelled(&snapshot, "focus");
    app.activate_node(focus).expect("focus click");
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(second),
        "the most recently mounted binding wins"
    );

    let hide = labelled(&app.presentation().expect("snapshot"), "hide");
    app.activate_node(hide).expect("hide click");
    let snapshot = app.presentation().expect("snapshot");
    let first = labelled(&snapshot, "first");
    let focus = labelled(&snapshot, "focus");
    app.activate_node(focus).expect("focus click");
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(first),
        "unmounting the newest binding restores the previous live element"
    );
    assert!(errors.borrow().is_empty(), "{:?}", errors.borrow());
}

/// 一次锚点与焦点能力探针：锚点身份与排队结果。
type CapabilityProbe = (Result<NodeId, ElementRefError>, Result<(), ElementRefError>);

thread_local! {
    /// 分支组件无法把引用经 prop 传出而不把 Show factory 变成 `FnOnce`；
    /// 线程局部让测试读回分支创建、随 owner 释放的句柄。
    static BRANCH_REFERENCE: RefCell<Option<ElementRef>> = const { RefCell::new(None) };
    /// 释放分支后新建的引用；槽位复用必须推进代际。
    static FRESH_REFERENCE: RefCell<Option<ElementRef>> = const { RefCell::new(None) };
    /// For 行 factory 创建的引用，按挂载顺序保存；重排只移动节点，不重跑 factory。
    static ROW_REFERENCES: RefCell<Vec<ElementRef>> = const { RefCell::new(Vec::new()) };
    /// 行引用探针结果；只经事件处理器读取，保证 runtime 已安装。
    static ROW_ANCHOR: RefCell<Option<Result<NodeId, ElementRefError>>> = const { RefCell::new(None) };
    /// 窗口引用与关闭后的能力探针。
    static WINDOW_REFERENCE: RefCell<Option<ElementRef>> = const { RefCell::new(None) };
    static WINDOW_PROBE: RefCell<Option<CapabilityProbe>> = const { RefCell::new(None) };
    /// Show 分支目标卸载后的锚点与焦点能力结果。
    static UNMOUNT_PROBE: RefCell<Option<CapabilityProbe>> = const { RefCell::new(None) };
}

#[test]
fn a_disposed_owner_makes_the_reference_stale() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let errors = Rc::new(RefCell::new(Vec::new()));
    let fresh_results = Rc::new(RefCell::new(Vec::new()));
    let errors_for_mount = Rc::clone(&errors);
    let fresh_for_mount = Rc::clone(&fresh_results);
    app.mount(move || {
        let shown = signal(true);
        let probe_errors = Rc::clone(&errors_for_mount);
        let probe_fresh = Rc::clone(&fresh_for_mount);
        view! {
            <view>
                <Show when={move || shown.get()}>
                    <BranchHandle />
                </Show>
                <button aria:label="hide" on:click={move || shown.set(false)}>"Hide"</button>
                <button
                    aria:label="probe"
                    on:click={move || {
                        let reference = BRANCH_REFERENCE.with(|slot| *slot.borrow());
                        if let Some(handle) = reference
                            && let Err(error) = handle.anchor().map(|_| ())
                        {
                            probe_errors.borrow_mut().push(error);
                        }
                        let fresh = FRESH_REFERENCE.with(|slot| *slot.borrow());
                        if let Some(handle) = fresh {
                            probe_fresh.borrow_mut().push(handle.anchor().map(|_| ()));
                        }
                    }}
                >"Probe"</button>
            </view>
        }
    })
    .expect("mount");

    let hide = labelled(&app.presentation().expect("snapshot"), "hide");
    app.activate_node(hide).expect("hide click");
    // 释放后的槽位被新引用复用；旧句柄仍然 stale，新句柄可用。
    let fresh = app
        .element_ref_in(app.app_owner())
        .expect("create a fresh ref after the branch released its slot");
    FRESH_REFERENCE.with(|slot| *slot.borrow_mut() = Some(fresh));

    let probe = labelled(&app.presentation().expect("snapshot"), "probe");
    app.activate_node(probe).expect("probe click");
    assert_eq!(
        errors.borrow().as_slice(),
        &[ElementRefError::Stale],
        "the branch owner released the reference"
    );
    assert_eq!(
        fresh_results.borrow().as_slice(),
        &[Err(ElementRefError::Unbound)],
        "slot reuse advances the generation; the new handle is live but unbound"
    );
}

#[component]
fn BranchHandle() -> MountResult<MountPlan> {
    let reference = element_ref();
    BRANCH_REFERENCE.with(|slot| *slot.borrow_mut() = Some(reference));
    view! { <text ref={reference} aria:label="branch-title">"Branch"</text> }
}

#[test]
fn scroll_and_close_report_typed_results() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let errors = Rc::new(RefCell::new(Vec::new()));
    let errors_for_mount = Rc::clone(&errors);
    app.mount(move || {
        let target = element_ref();
        let scroll_errors = Rc::clone(&errors_for_mount);
        let capability_errors = Rc::clone(&errors_for_mount);
        view! {
            <view>
                <button ref={target} aria:label="target">"Target"</button>
                <button
                    aria:label="scroll"
                    on:click={move || {
                        // 同一目标重复请求在一次结算内只保留最后一个意图。
                        let first = target.scroll_into_view();
                        let second = target.scroll_to(0, 40);
                        let third = target.scroll_by(0, -10);
                        if first.is_err() || second.is_err() || third.is_err() {
                            scroll_errors
                                .borrow_mut()
                                .push(first.err().or(second.err()).or(third.err()).unwrap());
                        }
                    }}
                >"Scroll"</button>
                <button
                    aria:label="capabilities"
                    on:click={move || {
                        if let Err(error) = target.request_close() {
                            capability_errors.borrow_mut().push(error);
                        }
                    }}
                >"Capabilities"</button>
            </view>
        }
    })
    .expect("mount");

    let snapshot = app.presentation().expect("snapshot");
    let target = labelled(&snapshot, "target");
    let scroll = labelled(&snapshot, "scroll");
    app.activate_node(scroll).expect("scroll click");
    let requests = app.take_scroll_requests();
    assert_eq!(requests.len(), 1, "duplicate targets are coalesced");
    assert_eq!(requests[0].target(), target);
    assert_eq!(
        requests[0].kind(),
        ScrollRequestKind::By { dx: 0, dy: -10 },
        "the last intent for a target wins"
    );

    let capabilities = labelled(&app.presentation().expect("snapshot"), "capabilities");
    app.activate_node(capabilities).expect("capability click");
    assert_eq!(errors.borrow().as_slice(), &[ElementRefError::NotInWindow]);
}

#[test]
fn scroll_commands_carry_their_kind_to_the_host() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let target = element_ref();
        view! {
            <view>
                <view ref={target} aria:label="target" />
                <button
                    aria:label="to"
                    on:click={move || {
                        let _ = target.scroll_to(4, 8);
                    }}
                >"To"</button>
                <button
                    aria:label="by"
                    on:click={move || {
                        let _ = target.scroll_by(-2, 3);
                    }}
                >"By"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let target = labelled(&snapshot, "target");
    let to = labelled(&snapshot, "to");
    app.activate_node(to).expect("to click");
    let requests = app.take_scroll_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].target(), target);
    assert_eq!(requests[0].kind(), ScrollRequestKind::To { x: 4, y: 8 });

    let by = labelled(&app.presentation().expect("snapshot"), "by");
    app.activate_node(by).expect("by click");
    let requests = app.take_scroll_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].kind(), ScrollRequestKind::By { dx: -2, dy: 3 });
}

#[test]
fn relations_publish_typed_targets_and_follow_rebinding() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let title = element_ref();
        let caption = element_ref();
        let toggle = element_ref();
        let shown = signal(true);
        view! {
            <view>
                <Show when={move || shown.get()}>
                    <text ref={title} aria:label="title">"Title"</text>
                </Show>
                <view
                    aria:label="body"
                    labelled-by={title}
                    described-by={caption}
                    controls={toggle}
                    active-descendant={toggle}
                    anchor={title}
                />
                <text ref={caption} aria:label="caption">"Caption"</text>
                <button
                    ref={toggle}
                    aria:label="toggle"
                    on:click={move || shown.set(!shown.get())}
                >"Toggle"</button>
            </view>
        }
    })
    .expect("mount");

    let snapshot = app.presentation().expect("snapshot");
    let title = labelled(&snapshot, "title");
    let caption = labelled(&snapshot, "caption");
    let toggle = labelled(&snapshot, "toggle");
    let body = snapshot.find_label("body").expect("body");
    let semantics = body.semantics();
    let relations = semantics.relations().expect("relations");
    assert_eq!(relations.labelled_by(), Some(title));
    assert_eq!(relations.described_by(), Some(caption));
    assert_eq!(relations.controls(), Some(toggle));
    assert_eq!(relations.active_descendant(), Some(toggle));
    assert_eq!(relations.anchor(), Some(title));

    // 目标卸载：关系不发布；没有字符串 id 或结构回退。
    app.activate_node(toggle).expect("toggle off");
    let snapshot = app.presentation().expect("snapshot");
    let body = snapshot.find_label("body").expect("body");
    let semantics = body.semantics();
    let relations = semantics.relations().expect("relations");
    assert_eq!(relations.labelled_by(), None);
    assert_eq!(relations.anchor(), None);
    assert_eq!(
        relations.described_by(),
        Some(caption),
        "unrelated targets keep their published identity"
    );
    assert_eq!(relations.controls(), Some(toggle));

    // 目标重新挂载：引用解析到新节点，旧节点身份不复用。
    app.activate_node(toggle).expect("toggle on");
    let snapshot = app.presentation().expect("snapshot");
    let new_title = labelled(&snapshot, "title");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        Some(new_title)
    );
    assert_eq!(
        body.semantics().relations().and_then(|r| r.anchor()),
        Some(new_title)
    );
    assert_ne!(new_title, title);
}

#[test]
fn a_foreign_relation_reference_fails_the_mount() {
    let first = Runtime::with_clock(FakeClock::new());
    let foreign = first
        .element_ref_in(first.app_owner())
        .expect("create a ref in the first runtime");

    let mut second = Runtime::with_clock(FakeClock::new());
    let error = second
        .mount(move || view! { <view labelled-by={foreign} /> })
        .expect_err("a foreign relation reference is rejected");
    assert_eq!(
        error,
        MountError::ElementRef("the element ref belongs to another runtime")
    );
}

#[test]
fn a_stale_relation_reference_fails_the_window_mount() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_window| {
            let shown = signal(true);
            view! {
                <view>
                    <Show when={move || shown.get()}>
                        <BranchHandle />
                    </Show>
                    <button aria:label="hide" on:click={move || shown.set(false)}>"Hide"</button>
                </view>
            }
        })?;
        catalog.window(WindowSpec::new("use"), |_window| {
            let stale = BRANCH_REFERENCE.with(|slot| slot.borrow().expect("the branch ref"));
            view! { <view aria:label="body" labelled-by={stale} /> }
        })?;
        Ok(())
    })
    .expect("catalog");

    app.show("main").expect("show main");
    app.click_label("hide").expect("hide the branch");
    let error = app
        .show("use")
        .expect_err("a stale relation reference is rejected");
    assert_eq!(
        error,
        WindowError::Mount(MountError::ElementRef(
            "the element ref has already been released"
        ))
    );
}

#[test]
fn a_relation_follows_the_latest_live_duplicate_binding() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let title = element_ref();
        let shown = signal(true);
        view! {
            <view>
                <text ref={title} aria:label="first">"First"</text>
                <Show when={move || shown.get()}>
                    <text ref={title} aria:label="second">"Second"</text>
                </Show>
                <view aria:label="body" labelled-by={title} />
                <button
                    aria:label="toggle"
                    on:click={move || shown.set(!shown.get())}
                >"Toggle"</button>
            </view>
        }
    })
    .expect("mount");

    let snapshot = app.presentation().expect("snapshot");
    let second = labelled(&snapshot, "second");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        Some(second),
        "the most recently mounted binding wins"
    );

    let toggle = labelled(&snapshot, "toggle");
    app.activate_node(toggle).expect("toggle off");
    let snapshot = app.presentation().expect("snapshot");
    let first = labelled(&snapshot, "first");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        Some(first),
        "unmounting the newest binding restores the previous live element"
    );

    app.activate_node(toggle).expect("toggle on");
    let snapshot = app.presentation().expect("snapshot");
    let renamed = labelled(&snapshot, "second");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        Some(renamed),
        "a remounted target is a new identity, not the retired node"
    );
    assert_ne!(renamed, second);
}

#[component]
fn ReorderRows() -> MountResult<MountPlan> {
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoId, TodoRow, TodoStore};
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
                ROW_REFERENCES.with(|refs| refs.borrow_mut().clear());
                let _ = seed_store.insert_batch(["A".to_owned(), "B".to_owned(), "C".to_owned()]);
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
            <button aria:label="focus-middle" on:click={move || {
                ROW_REFERENCES.with(|refs| {
                    if let Some(reference) = refs.borrow().get(1) {
                        let _ = reference.focus();
                    }
                });
            }}>"Focus"</button>
            <button aria:label="probe" on:click={move || {
                ROW_REFERENCES.with(|refs| {
                    let result = refs.borrow().get(1).map(|reference| {
                        reference.anchor().map(|anchor| anchor.node())
                    });
                    ROW_ANCHOR.with(|slot| *slot.borrow_mut() = result);
                });
            }}>"Probe"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let reference = element_ref();
                    let label = once(format!("row {}", row.key().raw()));
                    ROW_REFERENCES.with(|refs| refs.borrow_mut().push(reference));
                    view! { <text-input ref={reference} aria:label={label} /> }
                }}
            </For>
        </view>
    }
}

fn row_labels(snapshot: &PresentationSnapshot) -> Vec<(NodeId, String)> {
    snapshot
        .elements()
        .filter_map(|element| {
            let label = element.label()?;
            label
                .starts_with("row ")
                .then(|| (element.id(), label.to_owned()))
        })
        .collect()
}

#[test]
fn focus_and_anchor_keep_the_element_identity_across_reorder() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ReorderRows /> }).expect("mount");
    app.click_text("Seed").expect("seed");
    let before = row_labels(&app.presentation().expect("snapshot"));
    assert_eq!(before.len(), 3);

    app.click_text("Focus").expect("focus the middle row");
    let snapshot = app.presentation().expect("snapshot");
    assert_eq!(snapshot.focus(), Some(before[1].0));

    app.click_text("Probe").expect("probe the anchor");
    let anchored = ROW_ANCHOR
        .with(|slot| slot.borrow_mut().take())
        .expect("the probe ran");
    assert_eq!(anchored, Ok(before[1].0));

    app.click_text("Reverse").expect("reorder");
    let snapshot = app.presentation().expect("snapshot");
    let after = row_labels(&snapshot);
    assert_eq!(
        after
            .iter()
            .map(|(_, label)| label.clone())
            .collect::<Vec<_>>(),
        vec![
            before[2].1.clone(),
            before[1].1.clone(),
            before[0].1.clone()
        ],
        "the rows really moved"
    );
    assert_eq!(
        snapshot.focus(),
        Some(before[1].0),
        "focus stays on the same element identity across reorder"
    );
    assert!(
        snapshot.node(before[1].0).is_some(),
        "the focused identity is still a live committed element"
    );

    app.click_text("Probe").expect("probe the anchor again");
    let anchored = ROW_ANCHOR
        .with(|slot| slot.borrow_mut().take())
        .expect("the probe ran");
    assert_eq!(
        anchored,
        Ok(before[1].0),
        "the anchor identity survives reordering without label or structure lookup"
    );

    app.focus_node(before[1].0)
        .expect("focus the anchored node");
    assert_eq!(
        app.presentation().expect("snapshot").focus(),
        Some(before[1].0),
        "the anchor node accepts focus by identity"
    );
}

#[component]
fn RelationReorderRows() -> MountResult<MountPlan> {
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoId, TodoRow, TodoStore};
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let target = element_ref();
    let seed_store = store.clone();
    let rev_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch(["A".to_owned(), "B".to_owned(), "C".to_owned()]);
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
            <view aria:label="body" labelled-by={target} />
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| {
                    let label = once(format!("row {}", row.key().raw()));
                    view! { <text-input ref={target} aria:label={label} /> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_relation_follows_the_bound_element_across_reorder() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RelationReorderRows /> })
        .expect("mount");
    app.click_text("Seed").expect("seed");
    let before = row_labels(&app.presentation().expect("snapshot"));
    assert_eq!(before.len(), 3);

    let snapshot = app.presentation().expect("snapshot");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        Some(before[2].0),
        "the most recently mounted binding is the relation target"
    );

    app.click_text("Reverse").expect("reverse");
    let snapshot = app.presentation().expect("snapshot");
    let after = row_labels(&snapshot);
    assert_eq!(
        after
            .iter()
            .map(|(_, label)| label.clone())
            .collect::<Vec<_>>(),
        vec![
            before[2].1.clone(),
            before[1].1.clone(),
            before[0].1.clone()
        ],
        "the rows really moved"
    );
    assert_eq!(after[0].0, before[2].0, "the target moved to the front");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        Some(before[2].0),
        "the relation follows the element identity, not its position or label"
    );
}

#[component]
fn UnmountableTarget() -> MountResult<MountPlan> {
    let target = element_ref();
    let shown = signal(true);
    view! {
        <view>
            <Show when={move || shown.get()}>
                <button ref={target} aria:label="target">"Target"</button>
            </Show>
            <button aria:label="focus" on:click={move || {
                let _ = target.focus();
            }}>"Focus"</button>
            <button aria:label="hide" on:click={move || shown.set(false)}>"Hide"</button>
            <button aria:label="probe" on:click={move || {
                let anchor = target.anchor().map(|anchor| anchor.node());
                let focus = target.focus();
                UNMOUNT_PROBE.with(|slot| *slot.borrow_mut() = Some((anchor, focus)));
            }}>"Probe"</button>
        </view>
    }
}

#[test]
fn an_unmounted_focus_target_and_anchor_return_explicit_errors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <UnmountableTarget /> })
        .expect("mount");

    app.click_label("focus").expect("focus the target");
    let snapshot = app.presentation().expect("snapshot");
    let target = labelled(&snapshot, "target");
    assert_eq!(snapshot.focus(), Some(target));

    app.click_label("hide").expect("hide the target");
    let snapshot = app.presentation().expect("snapshot");
    assert!(
        snapshot.find_label("target").is_none(),
        "the target really unmounted"
    );
    assert_ne!(
        snapshot.focus(),
        Some(target),
        "an unmounted target cannot stay focused"
    );

    app.click_label("probe")
        .expect("probe the unmounted target");
    let (anchor, focus) = UNMOUNT_PROBE
        .with(|slot| slot.borrow_mut().take())
        .expect("the probe ran");
    assert_eq!(anchor, Err(ElementRefError::Unbound));
    assert_eq!(focus, Err(ElementRefError::Unbound));
}

#[test]
fn closing_a_window_invalidates_its_ref_capabilities_and_anchors() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_window| {
            let target = element_ref();
            WINDOW_REFERENCE.with(|slot| *slot.borrow_mut() = Some(target));
            view! { <button ref={target} aria:label="target">"Target"</button> }
        })?;
        catalog.window(WindowSpec::new("probe"), |_window| {
            view! {
                <button aria:label="probe" on:click={move || {
                    let target = WINDOW_REFERENCE
                        .with(|slot| slot.borrow().expect("the main window ref"));
                    let anchor = target.anchor().map(|anchor| anchor.node());
                    let focus = target.focus();
                    WINDOW_PROBE.with(|slot| *slot.borrow_mut() = Some((anchor, focus)));
                }}>"Probe"</button>
            }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let probe = app.show("probe").expect("show probe");
    let probe_node = app
        .presentation_of(probe)
        .expect("probe snapshot")
        .find_label("probe")
        .expect("probe button")
        .id();

    app.activate_node(probe_node)
        .expect("probe the open window");
    let (anchor, focus) = WINDOW_PROBE
        .with(|slot| slot.borrow_mut().take())
        .expect("the probe ran");
    assert!(anchor.is_ok(), "the open window anchor resolves");
    assert_eq!(
        focus,
        Ok(()),
        "the open window reference queues a focus command"
    );

    app.close_window(main).expect("close main");
    app.activate_node(probe_node)
        .expect("probe the closed window");
    let (anchor, focus) = WINDOW_PROBE
        .with(|slot| slot.borrow_mut().take())
        .expect("the probe ran");
    assert_eq!(anchor, Err(ElementRefError::Stale));
    assert_eq!(focus, Err(ElementRefError::Stale));
}

#[test]
fn implicit_creation_in_a_handler_is_rejected_and_leaves_a_stale_handle() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let leaked = Rc::new(Cell::new(None));
    let stale = Rc::new(RefCell::new(None));
    let leaked_for_mount = Rc::clone(&leaked);
    let stale_for_mount = Rc::clone(&stale);
    app.mount(move || {
        let create_leaked = Rc::clone(&leaked_for_mount);
        let probe_leaked = Rc::clone(&leaked_for_mount);
        let probe_stale = Rc::clone(&stale_for_mount);
        view! {
            <view>
                <button
                    aria:label="create"
                    on:click={move || {
                        let reference = element_ref();
                        create_leaked.set(Some(reference));
                    }}
                >"Create"</button>
                <button
                    aria:label="probe"
                    on:click={move || {
                        if let Some(reference) = probe_leaked.get() {
                            *probe_stale.borrow_mut() = Some(reference.anchor().map(|_| ()));
                        }
                    }}
                >"Probe"</button>
            </view>
        }
    })
    .expect("mount");

    let create = labelled(&app.presentation().expect("snapshot"), "create");
    let report = app.activate_node(create).expect("create click");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::Creation(CreationError::NoOwner { .. }))),
        "the implicit creation rejection enters the turn report: {:?}",
        report.errors()
    );

    let probe = labelled(&app.presentation().expect("snapshot"), "probe");
    app.activate_node(probe).expect("probe click");
    assert_eq!(*stale.borrow(), Some(Err(ElementRefError::Stale)));
}

#[test]
fn unmounting_dynamic_active_descendant_target_without_element_ref_clears_relation() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let label_ref = element_ref();
        let shown = signal(true);
        view! {
            <view>
                <text ref={label_ref} aria:label="heading">"Heading"</text>
                <view role="combobox" aria:label="combo" labelled-by={label_ref} />
                <Show when={move || shown.get()}>
                    <view role="option" aria:label="opt">"Option"</view>
                </Show>
                <button aria:label="hide" on:click={move || shown.set(false)}>"Hide"</button>
            </view>
        }
    })
    .expect("mount");

    let snap1 = app.presentation().expect("snap1");
    let combo = labelled(&snap1, "combo");
    let opt = labelled(&snap1, "opt");
    app.set_active_descendant_node(combo, Some(opt))
        .expect("set dynamic active descendant");
    let snap2 = app.presentation().expect("snap2");
    assert_eq!(
        snap2
            .find_label("combo")
            .expect("combo")
            .semantics()
            .relations()
            .and_then(|r| r.active_descendant()),
        Some(opt)
    );

    // 卸载没有 `ref={}` 的目标选项：不得因 `refs_unchanged` 复用旧快照残留悬空关系。
    app.click_label("hide").expect("hide opt");
    let snap3 = app.presentation().expect("snap3");
    assert!(snap3.find_label("opt").is_none(), "option unmounted");
    assert_eq!(
        snap3
            .find_label("combo")
            .expect("combo")
            .semantics()
            .relations()
            .and_then(|r| r.active_descendant()),
        None,
        "active_descendant must clear immediately when target unmounts"
    );
}

#[test]
fn compare_document_order_tracks_show_insertion_and_nested_containers() {
    use std::cmp::Ordering;

    type OrderResult = Result<Option<Ordering>, ElementRefError>;
    let order_log: Rc<RefCell<Vec<OrderResult>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let order_log = Rc::clone(&order_log);
        move || {
            let show_first = signal(false);
            let parent_ref = element_ref();
            let first_ref = element_ref();
            let second_ref = element_ref();
            let log_check = Rc::clone(&order_log);
            view! {
                <view ref={parent_ref}>
                    <Show when={move || show_first.get()}>
                        <view>
                            <button ref={first_ref} aria:label="first">"First"</button>
                        </view>
                    </Show>
                    <button ref={second_ref} aria:label="second">"Second"</button>
                    <button aria:label="show" on:click={move || show_first.set(true)}>"Show"</button>
                    <button
                        aria:label="probe"
                        on:click={move || {
                            let mut out = log_check.borrow_mut();
                            out.clear();
                            out.push(first_ref.compare_document_order(second_ref));
                            out.push(second_ref.compare_document_order(first_ref));
                            out.push(parent_ref.compare_document_order(second_ref));
                            out.push(second_ref.compare_document_order(second_ref));
                        }}
                    >"Probe"</button>
                </view>
            }
        }
    })
    .expect("mount");

    // 动态分支未挂载前 first_ref 未绑定，应返回 Err(Unbound)。
    app.click_label("probe").expect("probe before show");
    assert_eq!(
        *order_log.borrow(),
        vec![
            Err(ElementRefError::Unbound),
            Err(ElementRefError::Unbound),
            Ok(Some(Ordering::Less)),
            Ok(Some(Ordering::Equal)),
        ]
    );

    // 动态挂载位于 second 之前的 first 后，文档序应为 first < second。
    app.click_label("show").expect("show first");
    app.click_label("probe").expect("probe after show");
    assert_eq!(
        *order_log.borrow(),
        vec![
            Ok(Some(Ordering::Less)),
            Ok(Some(Ordering::Greater)),
            Ok(Some(Ordering::Less)),
            Ok(Some(Ordering::Equal)),
        ]
    );
}

#[test]
fn compare_document_order_staging_no_payload_reentrant_and_for_reorder() {
    use std::cmp::Ordering;
    use zenui_core::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ItemRow {
        key: &'static str,
    }
    impl Row for ItemRow {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<ItemRow> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui_core::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &ItemRow) -> bool {
            true
        }
    }

    type OrderResult = Result<Option<Ordering>, ElementRefError>;
    let setup_result: Rc<RefCell<Option<OrderResult>>> = Rc::new(RefCell::new(None));
    let staging_result: Rc<RefCell<Option<OrderResult>>> = Rc::new(RefCell::new(None));
    let reorder_results: Rc<RefCell<Vec<OrderResult>>> = Rc::new(RefCell::new(Vec::new()));
    let reentrant_refs: Rc<RefCell<Option<(ElementRef, ElementRef)>>> = Rc::new(RefCell::new(None));

    #[component]
    fn SetupProbe(
        a: ElementRef,
        b: ElementRef,
        slot: Rc<RefCell<Option<OrderResult>>>,
    ) -> MountResult<MountPlan> {
        *slot.borrow_mut() = Some(a.compare_document_order(b));
        view! { <view /> }
    }

    #[component]
    fn StagedShowProbe(
        committed: ElementRef,
        slot: Rc<RefCell<Option<OrderResult>>>,
    ) -> MountResult<MountPlan> {
        let staged = element_ref();
        // 嵌套组件在父 `<Show>` 暂存分支提交前执行，不能凭单边命中编造顺序。
        #[component]
        fn Inner(
            committed: ElementRef,
            staged: ElementRef,
            slot: Rc<RefCell<Option<OrderResult>>>,
        ) -> MountResult<MountPlan> {
            *slot.borrow_mut() = Some(committed.compare_document_order(staged));
            view! { <view /> }
        }
        view! {
            <view>
                <button ref={staged} aria:label="staged">"Staged"</button>
                <Inner committed={committed} staged={staged} slot={slot} />
            </view>
        }
    }

    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store.insert(ItemRow { key: "a" }).expect("insert a");
    let (id_b, _) = store.insert(ItemRow { key: "b" }).expect("insert b");

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let setup_result = Rc::clone(&setup_result);
        let staging_result = Rc::clone(&staging_result);
        let reorder_results = Rc::clone(&reorder_results);
        let reentrant_refs = Rc::clone(&reentrant_refs);
        let store = store.clone();
        move || {
            let a_ref = element_ref();
            let b_ref = element_ref();
            let show_staged = signal(false);
            let rows = store.rows(AllFilter).expect("rows");
            let row_refs: Rc<RefCell<Vec<(&'static str, ElementRef)>>> =
                Rc::new(RefCell::new(Vec::new()));
            let row_refs_probe = Rc::clone(&row_refs);
            let store_reorder = store.clone();
            *reentrant_refs.borrow_mut() = Some((a_ref, b_ref));
            let staged_show = zenui_view::Children::from(move || {
                let slot = Rc::clone(&staging_result);
                Ok(MountPlan::new(vec![zenui_view::show(
                    show_staged,
                    move || {
                        let slot = Rc::clone(&slot);
                        view! { <StagedShowProbe committed={a_ref} slot={slot} /> }
                    },
                    None,
                )]))
            });
            view! {
                <view>
                    <button ref={a_ref} aria:label="a">"A"</button>
                    <button ref={b_ref} aria:label="b">"B"</button>
                    <SetupProbe a={a_ref} b={b_ref} slot={setup_result} />
                    {staged_show}
                    <For each={rows} key={|r: &ItemRow| r.key}>
                        {move |row: RowView<ItemRow>| {
                            let r = element_ref();
                            row_refs.borrow_mut().push((row.key(), r));
                            view! { <button ref={r} aria:label={once(row.key().to_owned())}>{once(row.key().to_owned())}</button> }
                        }}
                    </For>
                    <button aria:label="open-staged" on:click={move || show_staged.set(true)}>"Open"</button>
                    <button aria:label="reorder" on:click={move || {
                        let _ = store_reorder.reorder(&[id_b, id_a]);
                    }}>"Reorder"</button>
                    <button aria:label="probe-for" on:click={move || {
                        let refs = row_refs_probe.borrow();
                        let ra = refs.iter().find(|(k, _)| *k == "a").expect("a").1;
                        let rb = refs.iter().find(|(k, _)| *k == "b").expect("b").1;
                        reorder_results.borrow_mut().push(ra.compare_document_order(rb));
                    }}>"ProbeFor"</button>
                </view>
            }
        }
    })
    .expect("mount");

    // 1. LCA 尚未提交 payload (`NO_PAYLOAD`) 时安全返回 Ok(None)，不越界 panic。
    assert_eq!(*setup_result.borrow(), Some(Ok(None)));

    // 2. `<Show>` 暂存分支中已提交节点与未提交节点比较返回 Ok(None)，不编造顺序。
    app.click_label("open-staged").expect("open staged");
    assert_eq!(*staging_result.borrow(), Some(Ok(None)));

    // 3. Keyed `<For>` 纯重排后，compare_document_order 立即反映新顺序。
    app.click_label("probe-for").expect("probe before reorder");
    app.click_label("reorder").expect("reorder");
    app.click_label("probe-for").expect("probe after reorder");
    assert_eq!(
        *reorder_results.borrow(),
        vec![Ok(Some(Ordering::Less)), Ok(Some(Ordering::Greater))]
    );

    // 4. `State` 处于可变借用中重入调用返回 `Err(Reentrant)` 而非 `WrongRuntime`。
    let (a_ref, b_ref) = reentrant_refs.borrow().expect("refs");
    let state = Rc::clone(&app.state);
    crate::context::install(&state, || {
        let _borrowed = state.borrow_mut();
        assert_eq!(
            a_ref.compare_document_order(b_ref),
            Err(ElementRefError::Reentrant)
        );
    });
}

#[test]
fn owner_is_being_replaced_and_subtree_structure_tracking_zero_leak() {
    use zenui_core::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct RowItem {
        key: &'static str,
    }
    impl Row for RowItem {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<RowItem> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui_core::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &RowItem) -> bool {
            true
        }
    }

    let owner_a: Rc<Cell<Option<Owner>>> = Rc::new(Cell::new(None));
    let owner_sibling: Rc<Cell<Option<Owner>>> = Rc::new(Cell::new(None));
    let swap_observations: Rc<RefCell<Vec<(bool, bool, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let watched_runs = Rc::new(Cell::new(0_u32));
    let unrelated_runs = Rc::new(Cell::new(0_u32));

    #[component]
    fn RecordOwner(slot: Rc<Cell<Option<Owner>>>) -> MountResult<MountPlan> {
        let cx = mount_cx()?;
        slot.set(Some(cx.owner()));
        view! { <view /> }
    }

    #[component]
    fn ReplacementProbe(
        old_owner: Rc<Cell<Option<Owner>>>,
        sibling_owner: Rc<Cell<Option<Owner>>>,
        log: Rc<RefCell<Vec<(bool, bool, bool)>>>,
    ) -> MountResult<MountPlan> {
        let cx = mount_cx()?;
        let old_replacing = old_owner.get().is_some_and(Owner::is_being_replaced);
        let sib_replacing = sibling_owner.get().is_some_and(Owner::is_being_replaced);
        let self_replacing = cx.owner().is_being_replaced();
        log.borrow_mut()
            .push((old_replacing, sib_replacing, self_replacing));
        view! { <view /> }
    }

    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store.insert(RowItem { key: "a" }).expect("a");
    let (id_b, _) = store.insert(RowItem { key: "b" }).expect("b");

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let owner_a = Rc::clone(&owner_a);
        let owner_sibling = Rc::clone(&owner_sibling);
        let swap_observations = Rc::clone(&swap_observations);
        let watched_runs = Rc::clone(&watched_runs);
        let unrelated_runs = Rc::clone(&unrelated_runs);
        let store = store.clone();
        move || {
            let swap = signal(false);
            let show_watched = signal(true);
            let watched_root = element_ref();
            let unrelated_root = element_ref();
            let rows = store.rows(AllFilter).expect("rows");
            let store_reorder = store.clone();
            let w_runs = Rc::clone(&watched_runs);
            let u_runs = Rc::clone(&unrelated_runs);
            let watched_text = memo(move || {
                watched_root.track_subtree_structure();
                w_runs.set(w_runs.get() + 1);
                format!("w={}", w_runs.get())
            });
            let unrelated_text = memo(move || {
                unrelated_root.track_subtree_structure();
                u_runs.set(u_runs.get() + 1);
                format!("u={}", u_runs.get())
            });
            let owner_a_fb = Rc::clone(&owner_a);
            let owner_a_then = Rc::clone(&owner_a);
            let owner_sib_then = Rc::clone(&owner_sibling);
            let swap_obs_then = Rc::clone(&swap_observations);
            let swap_show = zenui_view::Children::from(move || {
                let oa_then = Rc::clone(&owner_a_then);
                let os_then = Rc::clone(&owner_sib_then);
                let lg_then = Rc::clone(&swap_obs_then);
                let oa_fb = Rc::clone(&owner_a_fb);
                Ok(MountPlan::new(vec![zenui_view::show(
                    swap,
                    move || {
                        let oa = Rc::clone(&oa_then);
                        let os = Rc::clone(&os_then);
                        let lg = Rc::clone(&lg_then);
                        view! {
                            <ReplacementProbe
                                old_owner={oa}
                                sibling_owner={os}
                                log={lg}
                            />
                        }
                    },
                    Some(zenui_view::ChildrenFactory::from(move || {
                        let oa = Rc::clone(&oa_fb);
                        view! { <RecordOwner slot={oa} /> }
                    })),
                )]))
            });
            let reversed = Cell::new(false);
            view! {
                <view>
                    <RecordOwner slot={Rc::clone(&owner_sibling)} />
                    {swap_show}
                    <Show when={move || show_watched.get()}>
                        <view ref={watched_root}>
                            <text>{watched_text}</text>
                            <For each={rows.clone()} key={|r: &RowItem| r.key}>
                                {move |row: RowView<RowItem>| view! { <text>{once(row.key().to_owned())}</text> }}
                            </For>
                        </view>
                    </Show>
                    <view ref={unrelated_root}>
                        <text>{unrelated_text}</text>
                    </view>
                    <button aria:label="do-swap" on:click={move || swap.set(true)}>"Swap"</button>
                    <button aria:label="do-reorder" on:click={move || {
                        let next = !reversed.get();
                        reversed.set(next);
                        let order = if next { [id_b, id_a] } else { [id_a, id_b] };
                        let _ = store_reorder.reorder(&order);
                    }}>"Reorder"</button>
                    <button aria:label="toggle-watched" on:click={move || show_watched.set(!show_watched.get())}>"Toggle"</button>
                </view>
            }
        }
    })
    .expect("mount");

    // 1. `<Show>` 替换暂存期内仅即将被替换的旧分支 owner 返回 `is_being_replaced() == true`。
    app.click_label("do-swap").expect("swap");
    assert_eq!(*swap_observations.borrow(), vec![(true, false, false)]);
    assert!(!owner_sibling.get().expect("sib").is_being_replaced());

    // 2. 纯 `<For>` 重排在同一 turn 唤醒其祖先 `track_subtree_structure` 观察者，不唤醒无关兄弟观察者。
    let before_w = watched_runs.get();
    let before_u = unrelated_runs.get();
    app.click_label("do-reorder").expect("reorder");
    assert!(
        watched_runs.get() > before_w,
        "ancestor SubtreeStructure watcher must recompute in the same turn on For reorder"
    );
    assert_eq!(
        unrelated_runs.get(),
        before_u,
        "unrelated sibling SubtreeStructure watcher must not be woken"
    );

    // 3. 反复挂载/卸载后外层观察者按 ElementRef 槽位持续存活，重挂后继续唤醒且零存储增长。
    app.click_label("toggle-watched").expect("unmount watched");
    let baseline = app.storage_report();
    assert_eq!(
        app.state.borrow().reactive.subtree_watcher_count,
        2,
        "outer watcher stays registered by ElementRef slot while alive"
    );
    for _ in 0..3 {
        app.click_label("toggle-watched").expect("remount watched");
        let after_remount_w = watched_runs.get();
        app.click_label("do-reorder")
            .expect("reorder after remount");
        assert!(
            watched_runs.get() > after_remount_w,
            "remounted watched root must resume waking SubtreeStructure watcher on For reorder"
        );
        app.click_label("toggle-watched").expect("unmount watched");
        let after = app.storage_report();
        assert_eq!(after.dep_entries, baseline.dep_entries);
        assert_eq!(after.consumer_edges, baseline.consumer_edges);
        assert_eq!(app.state.borrow().reactive.subtree_watcher_count, 2);
    }
}

#[test]
fn subtree_structure_initial_show_structural_consumer_sibling_error_and_owner_cleanup() {
    use zenui_core::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Item {
        key: &'static str,
    }
    impl Row for Item {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllItems;
    impl FilterSpec<Item> for AllItems {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui_core::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &Item) -> bool {
            true
        }
    }
    #[component]
    fn NestedWatcher() -> MountResult<MountPlan> {
        let local_root = element_ref();
        let text = memo(move || {
            local_root.track_subtree_structure();
            String::from("nested-watcher")
        });
        view! {
            <view ref={local_root}>
                <text>{text}</text>
            </view>
        }
    }
    #[component]
    fn FailingBranch() -> MountResult<MountPlan> {
        Err(MountError::Component("boom"))
    }

    let schema = SchemaBuilder::new()
        .filter(AllItems)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store.insert(Item { key: "a" }).expect("a");
    let (id_b, _) = store.insert(Item { key: "b" }).expect("b");
    let rows = store.rows(AllItems).expect("rows");

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store_rev = store.clone();
        let rows = rows.clone();
        move || {
            let root_ref = element_ref();
            let ref_a = element_ref();
            let ref_b = element_ref();
            let show_nested = signal(true);
            let show_fail = signal(false);
            let show_extra = signal(false);
            let show_target = signal(true);
            let ref_extra = element_ref();
            let target_ref = element_ref();
            let target_status = memo(move || {
                target_ref.track_subtree_structure();
                if matches!(
                    target_ref.compare_document_order(target_ref),
                    Ok(Some(std::cmp::Ordering::Equal))
                ) {
                    String::from("target=mounted")
                } else {
                    String::from("target=unmounted")
                }
            });
            // 挂在 `<Show when={true}>` 内，首次预刷新时 `root_ref` 尚未绑定。
            let order_text = memo(move || {
                root_ref.track_subtree_structure();
                match ref_a.compare_document_order(ref_b) {
                    Ok(Some(std::cmp::Ordering::Less)) => String::from("order=a<b"),
                    Ok(Some(std::cmp::Ordering::Greater)) => String::from("order=b<a"),
                    _ => String::from("order=unbound"),
                }
            });
            let is_a_first = memo(move || {
                root_ref.track_subtree_structure();
                matches!(
                    ref_a.compare_document_order(ref_b),
                    Ok(Some(std::cmp::Ordering::Less))
                )
            });
            let extra_text = memo(move || {
                root_ref.track_subtree_structure();
                match ref_extra.compare_document_order(ref_a) {
                    Ok(Some(std::cmp::Ordering::Less)) => String::from("extra<a"),
                    Ok(Some(std::cmp::Ordering::Greater)) => String::from("a<extra"),
                    _ => String::from("extra=none"),
                }
            });
            let store_click = store_rev.clone();
            let rows_view = rows.clone();
            view! {
                <view>
                    <view ref={root_ref}>
                        <Show when={move || true}>
                            <text>{order_text}</text>
                        </Show>
                        <Show
                            when={is_a_first}
                            fallback={move || view! { <text>"branch=b-first"</text> }}
                        >
                            <text>"branch=a-first"</text>
                        </Show>
                        <Show when={move || show_extra.get()}>
                            <button ref={ref_extra} aria:label="Extra">"Extra"</button>
                        </Show>
                        <text>{extra_text}</text>
                        <For each={rows_view} key={|r: &Item| r.key}>
                            {move |row: RowView<Item>| {
                                let target = if row.key() == "a" { ref_a } else { ref_b };
                                view! { <button ref={target}>{once(row.key().to_owned())}</button> }
                            }}
                        </For>
                    </view>
                    <Show when={move || show_nested.get()}>
                        <NestedWatcher />
                    </Show>
                    <Show when={move || show_fail.get()}>
                        <FailingBranch />
                    </Show>
                    <text>{target_status}</text>
                    <Show when={move || show_target.get()}>
                        <view ref={target_ref} />
                    </Show>
                    <button
                        aria:label="toggle-target"
                        on:click={move || show_target.set(!show_target.get())}
                    >"ToggleTarget"</button>
                    <button
                        aria:label="flip-order"
                        on:click={move || {
                            let _ = store_click.reorder(&[id_b, id_a]);
                        }}
                    >"Flip"</button>
                    <button
                        aria:label="commit-and-fail"
                        on:click={move || {
                            show_extra.set(true);
                            show_fail.set(true);
                        }}
                    >"CommitAndFail"</button>
                    <button
                        aria:label="hide-nested"
                        on:click={move || show_nested.set(false)}
                    >"HideNested"</button>
                </view>
            }
        }
    })
    .expect("mount");

    // 1. 初始挂载期 `<Show when={true}>` 子树在 `bind_element_ref` 补派发后立即收敛为真实文档序。
    assert!(
        app.texts().iter().any(|t| t == "order=a<b"),
        "initial mount must flush bind_element_ref watchers: {:?}",
        app.texts()
    );
    assert!(app.texts().iter().any(|t| t == "branch=a-first"));
    assert!(app.texts().iter().any(|t| t == "target=mounted"));
    assert_eq!(app.state.borrow().reactive.subtree_watcher_count, 3);

    // 1b. 被观察的 ElementRef 卸载/重挂时，外层存活观察者在同一 turn 立即感知 Unbound 与重新挂载。
    app.click_label("toggle-target").expect("unmount target");
    assert!(
        app.texts().iter().any(|t| t == "target=unmounted"),
        "surviving outer watcher must recompute to unmounted in the same turn: {:?}",
        app.texts()
    );
    app.click_label("toggle-target").expect("remount target");
    assert!(
        app.texts().iter().any(|t| t == "target=mounted"),
        "surviving outer watcher must recompute to mounted after remount: {:?}",
        app.texts()
    );

    // 2. `<For>` 重排在同一 turn 内不仅刷新值文本，还驱动依赖 `SubtreeStructure` 的 `<Show>` 切分支。
    app.click_label("flip-order").expect("flip order");
    assert!(
        app.texts().iter().any(|t| t == "order=b<a"),
        "order text must update in same turn: {:?}",
        app.texts()
    );
    assert!(
        app.texts().iter().any(|t| t == "branch=b-first"),
        "structural Show driven by SubtreeStructure watcher must switch in same turn: {:?}",
        app.texts()
    );

    // 3. 兄弟 `<Show>` 返回 typed MountError 时，前序已提交分支的子树结构通知不得被吞掉。
    let err_report = app.click_label("commit-and-fail").expect("commit and fail");
    assert!(!err_report.errors().is_empty());
    assert!(
        app.texts().iter().any(|t| t == "extra<a"),
        "committed sibling Show must still wake SubtreeStructure watchers despite sibling MountError: {:?}",
        app.texts()
    );

    // 4. 嵌套 owner 卸载后，其局部 ElementRef 观察者与 watchers 集合彻底回收。
    app.click_label("hide-nested").expect("hide nested");
    assert_eq!(
        app.state.borrow().reactive.subtree_watcher_count,
        2,
        "disposing nested owner must release its SubtreeStructure watcher slot"
    );
}

#[test]
fn fixpoint_retry_disposal_cross_window_staged_abort_and_outgoing_guard() {
    use crate::window::WindowSpec;
    use std::cmp::Ordering;
    use zenui_core::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Item {
        key: &'static str,
    }
    impl Row for Item {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<Item> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui_core::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &Item) -> bool {
            true
        }
    }

    // --- T1 & T5: Pass 1+ 保留失败 Show 重试位、下钻保留分支内嵌套 Show，并及时卸下 OutgoingOwnersGuard ---
    #[component]
    fn FailOnceBranch(armed: Rc<Cell<bool>>) -> MountResult<MountPlan> {
        if armed.get() {
            return Err(MountError::Component("transient"));
        }
        view! { <text>"recovered"</text> }
    }
    #[component]
    fn RecordOwnerCmp(slot: Rc<Cell<Option<Owner>>>) -> MountResult<MountPlan> {
        let cx = mount_cx()?;
        slot.set(Some(cx.owner()));
        view! { <view /> }
    }
    #[component]
    fn CheckNotReplacing(
        old_owner: Rc<Cell<Option<Owner>>>,
        observed: Rc<RefCell<Vec<bool>>>,
    ) -> MountResult<MountPlan> {
        let flag = old_owner.get().is_some_and(Owner::is_being_replaced);
        observed.borrow_mut().push(flag);
        view! { <text>"nested-switched"</text> }
    }

    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store.insert(Item { key: "a" }).expect("a");
    let (id_b, _) = store.insert(Item { key: "b" }).expect("b");
    let fail_armed = Rc::new(Cell::new(true));
    let fallback_owner: Rc<Cell<Option<Owner>>> = Rc::new(Cell::new(None));
    let nested_replacing_obs: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));

    let mut t1_app = Runtime::with_clock(FakeClock::new());
    t1_app
        .mount({
            let store = store.clone();
            let fail_armed = Rc::clone(&fail_armed);
            let fallback_owner = Rc::clone(&fallback_owner);
            let nested_replacing_obs = Rc::clone(&nested_replacing_obs);
            move || {
                let root_ref = element_ref();
                let show_outer = signal(false);
                let show_nested = signal(false);
                let ref_a = element_ref();
                let ref_b = element_ref();
                let rows = store.rows(AllFilter).expect("rows");
                let a_first = memo(move || {
                    root_ref.track_subtree_structure();
                    matches!(ref_a.compare_document_order(ref_b), Ok(Some(Ordering::Less)))
                });
                let outer_show = zenui_view::Children::from({
                    let fail_armed = Rc::clone(&fail_armed);
                    let fallback_owner = Rc::clone(&fallback_owner);
                    let nested_replacing_obs = Rc::clone(&nested_replacing_obs);
                    move || {
                        let fail_armed = Rc::clone(&fail_armed);
                        let fallback_owner = Rc::clone(&fallback_owner);
                        let nested_replacing_obs = Rc::clone(&nested_replacing_obs);
                        Ok(MountPlan::new(vec![zenui_view::show(
                            show_outer,
                            move || {
                                let a = Rc::clone(&fail_armed);
                                view! { <FailOnceBranch armed={a} /> }
                            },
                            Some(zenui_view::ChildrenFactory::from(move || {
                                let fb_owner = Rc::clone(&fallback_owner);
                                let fb_owner_nested = Rc::clone(&fallback_owner);
                                let obs = Rc::clone(&nested_replacing_obs);
                                let nested = zenui_view::Children::from(move || {
                                    let fb_owner_nested = Rc::clone(&fb_owner_nested);
                                    let obs = Rc::clone(&obs);
                                    Ok(MountPlan::new(vec![zenui_view::show(
                                        show_nested,
                                        move || {
                                            let f = Rc::clone(&fb_owner_nested);
                                            let o = Rc::clone(&obs);
                                            view! { <CheckNotReplacing old_owner={f} observed={o} /> }
                                        },
                                        Some(zenui_view::ChildrenFactory::from(|| {
                                            view! { <text>"nested-idle"</text> }
                                        })),
                                    )]))
                                });
                                view! {
                                    <view>
                                        <RecordOwnerCmp slot={fb_owner} />
                                        {nested}
                                    </view>
                                }
                            })),
                        )]))
                    }
                });
                let store_flip = store.clone();
                view! {
                    <view ref={root_ref}>
                        {outer_show}
                        <Show when={a_first} fallback={|| view! { <text>"order=b-first"</text> }}>
                            <text>"order=a-first"</text>
                        </Show>
                        <For each={rows} key={|r: &Item| r.key}>
                            {move |row: RowView<Item>| {
                                let r = if row.key() == "a" { ref_a } else { ref_b };
                                view! { <button ref={r}>{once(row.key().to_owned())}</button> }
                            }}
                        </For>
                        <button
                            aria:label="trigger-all"
                            on:click={move || {
                                show_outer.set(true);
                                show_nested.set(true);
                                let _ = store_flip.reorder(&[id_b, id_a]);
                            }}
                        >"Trigger"</button>
                        <button aria:label="noop" on:click={|| {}}>"Noop"</button>
                    </view>
                }
            }
        })
        .expect("mount t1");

    assert!(t1_app.texts().iter().any(|t| t == "order=a-first"));
    let rep1 = t1_app.click_label("trigger-all").expect("turn 1");
    assert!(
        !rep1.errors().is_empty(),
        "outer Show must report transient error"
    );
    assert!(
        t1_app.texts().iter().any(|t| t == "order=b-first"),
        "Pass 1 must converge watcher-driven Show: {:?}",
        t1_app.texts()
    );
    assert!(
        t1_app.texts().iter().any(|t| t == "nested-switched"),
        "surviving fallback branch nested Show must still converge: {:?}",
        t1_app.texts()
    );
    assert_eq!(
        *nested_replacing_obs.borrow(),
        vec![false],
        "OutgoingOwnersGuard must be dropped before reject_show_branch refreshes surviving branch"
    );

    fail_armed.set(false);
    let rep2 = t1_app.click_label("noop").expect("turn 2 retry");
    assert!(
        rep2.errors().is_empty(),
        "retry must succeed: {:?}",
        rep2.errors()
    );
    assert!(
        t1_app.texts().iter().any(|t| t == "recovered"),
        "Pass 1+ must preserve failed Show retry dirty bit for next turn: {:?}",
        t1_app.texts()
    );

    // --- T2: 跨子树释放同一 turn 收敛前序 `<Show>` 与 `KeySelector` ---
    let mut t2_app = Runtime::with_clock(FakeClock::new());
    t2_app
        .mount(|| {
            let show_owner = signal(true);
            let armed = signal(false);
            let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
            let ref_slot: Rc<RefCell<Option<ElementRef>>> = Rc::new(RefCell::new(None));
            let sig_for_memo = Rc::clone(&sig_slot);
            let ref_for_memo = Rc::clone(&ref_slot);
            let sig_alive = memo(move || {
                if !armed.get() {
                    return true;
                }
                sig_for_memo
                    .borrow()
                    .is_some_and(|s| s.try_get() == Ok(true))
            });
            let ref_alive = memo(move || {
                if !armed.get() {
                    return true;
                }
                let Some(el) = *ref_for_memo.borrow() else {
                    return false;
                };
                el.track_subtree_structure();
                el.anchor().is_ok()
            });
            let sel_key = memo(move || sig_alive.get().then_some(1_u32));
            let sel = crate::key_selector(sel_key);
            let is_live_sel = sel.watch(1_u32);
            let owner_show = zenui_view::Children::from(move || {
                let ss = Rc::clone(&sig_slot);
                let rs = Rc::clone(&ref_slot);
                Ok(MountPlan::new(vec![zenui_view::show(
                    show_owner,
                    move || {
                        let owned_sig = signal(true);
                        let owned_ref = element_ref();
                        *ss.borrow_mut() = Some(owned_sig);
                        *rs.borrow_mut() = Some(owned_ref);
                        view! { <view ref={owned_ref} /> }
                    },
                    None,
                )]))
            });
            view! {
                <view>
                    <Show when={sig_alive} fallback={|| view! { <text>"sig=gone"</text> }}>
                        <text>"sig=alive"</text>
                    </Show>
                    <Show when={ref_alive} fallback={|| view! { <text>"ref=gone"</text> }}>
                        <text>"ref=alive"</text>
                    </Show>
                    <Show when={is_live_sel} fallback={|| view! { <text>"sel=gone"</text> }}>
                        <text>"sel=alive"</text>
                    </Show>
                    {owner_show}
                    <button aria:label="arm" on:click={move || armed.set(true)}>"Arm"</button>
                    <button aria:label="drop" on:click={move || show_owner.set(false)}>"Drop"</button>
                </view>
            }
        })
        .expect("mount t2");

    t2_app.click_label("arm").expect("arm");
    assert!(t2_app.texts().iter().any(|t| t == "sig=alive"));
    assert!(t2_app.texts().iter().any(|t| t == "ref=alive"));
    assert!(t2_app.texts().iter().any(|t| t == "sel=alive"));
    t2_app.click_label("drop").expect("drop owner");
    assert!(
        t2_app.texts().iter().any(|t| t == "sig=gone")
            && t2_app.texts().iter().any(|t| t == "ref=gone")
            && t2_app.texts().iter().any(|t| t == "sel=gone"),
        "inline cross-subtree disposal must converge earlier Show and KeySelector in same turn: {:?}",
        t2_app.texts()
    );

    // --- T3 & T4b: 跨窗口（树 "a" 早于树 "b"）同一 turn 收敛 + 失败 open_window_at 解绑回滚 ---
    let mut t3_app = Runtime::with_clock(FakeClock::new());
    let (shared_root, shared_a, shared_b, shared_abort) = t3_app
        .setup(|| (element_ref(), element_ref(), element_ref(), element_ref()))
        .expect("shared refs");
    let win_schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let win_store = RowStore::new(win_schema);
    let (wa, _) = win_store.insert(Item { key: "a" }).expect("wa");
    let (wb, _) = win_store.insert(Item { key: "b" }).expect("wb");
    t3_app
        .declare_windows({
            let win_store = win_store.clone();
            move |catalog| {
                catalog.window(WindowSpec::new("a").primary(), move |_| {
                    let order_text = memo(move || {
                        shared_root.track_subtree_structure();
                        match shared_a.compare_document_order(shared_b) {
                            Ok(Some(Ordering::Less)) => String::from("win=a<b"),
                            Ok(Some(Ordering::Greater)) => String::from("win=b<a"),
                            _ => String::from("win=none"),
                        }
                    });
                    let abort_text = memo(move || {
                        shared_abort.track_subtree_structure();
                        if shared_abort.compare_document_order(shared_abort).is_ok() {
                            String::from("abort=bound")
                        } else {
                            String::from("abort=unbound")
                        }
                    });
                    view! {
                        <view>
                            <text>{order_text}</text>
                            <text>{abort_text}</text>
                        </view>
                    }
                })?;
                catalog.window(WindowSpec::new("b"), {
                    let win_store = win_store.clone();
                    move |_| {
                        let rows = win_store.rows(AllFilter).expect("rows");
                        view! {
                            <view ref={shared_root}>
                                <For each={rows} key={|r: &Item| r.key}>
                                    {move |row: RowView<Item>| {
                                        let r = if row.key() == "a" { shared_a } else { shared_b };
                                        view! { <button ref={r}>{once(row.key().to_owned())}</button> }
                                    }}
                                </For>
                            </view>
                        }
                    }
                })?;
                catalog.window(WindowSpec::new("z"), move |_| {
                    let bad = memo(|| {
                        let _ = signal(1_u32);
                        String::from("bad")
                    });
                    view! {
                        <view ref={shared_abort}>
                            <text>{bad}</text>
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("declare windows");

    fn snap_texts(snap: &zenui_presentation::PresentationSnapshot) -> Vec<String> {
        fn walk<'a>(
            nodes: impl Iterator<Item = &'a zenui_presentation::SnapshotNode>,
            out: &mut Vec<String>,
        ) {
            for node in nodes {
                match node {
                    zenui_presentation::SnapshotNode::Text(t) => out.push(t.text().to_owned()),
                    zenui_presentation::SnapshotNode::Element(el) => walk(el.children(), out),
                }
            }
        }
        let mut out = Vec::new();
        walk(snap.roots().iter(), &mut out);
        out
    }

    let h_a = t3_app.show("a").expect("show a");
    let _h_b = t3_app.show("b").expect("show b");
    assert!(
        snap_texts(&t3_app.presentation_of(h_a).expect("snap a"))
            .iter()
            .any(|t| t == "win=a<b")
    );
    win_store.reorder(&[wb, wa]).expect("reorder b");
    t3_app.refresh().expect("single refresh");
    let a_texts_after = snap_texts(&t3_app.presentation_of(h_a).expect("snap a after reorder"));
    assert!(
        a_texts_after.iter().any(|t| t == "win=b<a"),
        "earlier window 'a' watching later window 'b' must converge in the same refresh: {:?}",
        a_texts_after
    );
    // T4b: 失败的 open_window("z") 在 refresh_internal 失败回滚后，窗口 "a" 立即恢复 unbound。
    assert!(
        t3_app.show("z").is_err(),
        "window z must fail with CreationError"
    );
    let a_texts_abort = snap_texts(&t3_app.presentation_of(h_a).expect("snap a after abort"));
    assert!(
        a_texts_abort.iter().any(|t| t == "abort=unbound"),
        "failed open_window_at after refresh_internal must flush unbind to surviving window: {:?}",
        a_texts_abort
    );

    // --- T4a: `<Show>` 内部新建的 `ElementRef` 观察者在分支提交后立即从 Ok(None) 收敛到 Ok(Some(Less)) ---
    let mut t4a_app = Runtime::with_clock(FakeClock::new());
    t4a_app
        .mount(|| {
            let open = signal(false);
            let inner = zenui_view::Children::from(move || {
                Ok(MountPlan::new(vec![zenui_view::show(
                    open,
                    || {
                        let r_root = element_ref();
                        let r_a = element_ref();
                        let r_b = element_ref();
                        let txt = memo(move || {
                            r_root.track_subtree_structure();
                            match r_a.compare_document_order(r_b) {
                                Ok(Some(Ordering::Less)) => String::from("staged=a<b"),
                                Ok(None) => String::from("staged=none"),
                                _ => String::from("staged=other"),
                            }
                        });
                        view! {
                            <view ref={r_root}>
                                <button ref={r_a}>"A"</button>
                                <button ref={r_b}>"B"</button>
                                <text>{txt}</text>
                            </view>
                        }
                    },
                    None,
                )]))
            });
            view! {
                <view>
                    {inner}
                    <button aria:label="open" on:click={move || open.set(true)}>"Open"</button>
                </view>
            }
        })
        .expect("mount t4a");

    t4a_app.click_label("open").expect("open");
    assert!(
        t4a_app.texts().iter().any(|t| t == "staged=a<b"),
        "watcher bound inside newly mounted Show branch must converge after commit: {:?}",
        t4a_app.texts()
    );

    // --- T4b (Runtime::mount 失败) + T3 (BudgetExceeded 单次去重) ---
    let mut mount_fail_app = Runtime::with_clock(FakeClock::new());
    let app_owner = mount_fail_app.app_owner();
    let (app_ref, app_memo) = crate::context::install(&mount_fail_app.state, || {
        let r = crate::element_ref_in(app_owner).expect("app_ref");
        let m = crate::memo_in(app_owner, move || {
            r.track_subtree_structure();
            if r.compare_document_order(r).is_ok() {
                String::from("bound")
            } else {
                String::from("unbound")
            }
        })
        .expect("app_memo");
        assert_eq!(m.try_get_once().as_deref(), Ok("unbound"));
        (r, m)
    });
    let mount_err = mount_fail_app.mount(move || {
        let bad = memo(|| {
            let _ = signal(1_u32);
            String::new()
        });
        view! {
            <view ref={app_ref}>
                <text>{bad}</text>
            </view>
        }
    });
    assert!(mount_err.is_err());
    let after_mount_fail =
        crate::context::install(&mount_fail_app.state, || app_memo.try_get_once());
    assert_eq!(
        after_mount_fail.as_deref(),
        Ok("unbound"),
        "failed Runtime::mount after refresh_internal must invalidate app-owner watcher back to unbound"
    );

    // 结构振荡（SubtreeStructure 每次把 Show 翻转到另一侧）必须只报告 1 条 BudgetExceeded。
    let mut osc_app = Runtime::with_clock(FakeClock::new());
    osc_app
        .mount(|| {
            let osc_root = element_ref();
            let probe_ref = element_ref();
            let arm = signal(false);
            let show_probe = memo(move || {
                osc_root.track_subtree_structure();
                if !arm.get() {
                    return false;
                }
                probe_ref.anchor().is_err()
            });
            view! {
                <view ref={osc_root}>
                    <Show when={show_probe}>
                        <button ref={probe_ref}>"Osc"</button>
                    </Show>
                    <button aria:label="start-osc" on:click={move || arm.set(true)}>"Start"</button>
                </view>
            }
        })
        .expect("mount osc");
    let osc_rep = osc_app.click_label("start-osc").expect("oscillate");
    let budget_errors = osc_rep
        .errors()
        .iter()
        .filter(|e| matches!(e, TurnError::BudgetExceeded(_)))
        .count();
    assert_eq!(
        budget_errors,
        1,
        "oscillating SubtreeStructure fixpoint must emit exactly one BudgetExceeded: {:?}",
        osc_rep.errors()
    );
}

#[test]
fn post_structure_quarantine_releases_for_rows_and_non_turn_refresh_resets_focus_budget() {
    use std::cmp::Ordering;
    use zenui_core::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct ItemRow {
        key: &'static str,
    }
    impl Row for ItemRow {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<ItemRow> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui_core::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &ItemRow) -> bool {
            true
        }
    }

    // 1. `<For>` 行内 `SubtreeStructure` + `compare_document_order` 同时驱动 `<Show>` 与 `<text>`：
    //    `store.insert` 后，新行与幸存行都必须在同一 turn 内解除 quarantine，不触发 BudgetExceeded、不退化为 none。
    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let _ = store.insert(ItemRow { key: "a" }).expect("insert a");
    let _ = store.insert(ItemRow { key: "b" }).expect("insert b");

    let mut for_app = Runtime::with_clock(FakeClock::new());
    for_app
        .mount({
            let store = store.clone();
            move || {
                let rows = store.rows(AllFilter).expect("rows");
                let store_ins = store.clone();
                view! {
                    <view>
                        <For each={rows} key={|r: &ItemRow| r.key}>
                            {move |row: RowView<ItemRow>| {
                                let k = row.key();
                                let row_root = element_ref();
                                let a = element_ref();
                                let b = element_ref();
                                let order_ok = memo(move || {
                                    row_root.track_subtree_structure();
                                    matches!(
                                        a.compare_document_order(b),
                                        Ok(Some(Ordering::Less))
                                    )
                                });
                                let order_text = memo(move || {
                                    row_root.track_subtree_structure();
                                    if matches!(
                                        a.compare_document_order(b),
                                        Ok(Some(Ordering::Less))
                                    ) {
                                        format!("text-{k}=ordered")
                                    } else {
                                        format!("text-{k}=none")
                                    }
                                });
                                view! {
                                    <view ref={row_root}>
                                        <button ref={a}>"A"</button>
                                        <button ref={b}>"B"</button>
                                        <text>{order_text}</text>
                                        <Show when={order_ok}>
                                            <text>{once(format!("show-{k}=ordered"))}</text>
                                        </Show>
                                    </view>
                                }
                            }}
                        </For>
                        <button
                            aria:label="insert-c"
                            on:click={move || {
                                let _ = store_ins.insert(ItemRow { key: "c" });
                            }}
                        >"Insert"</button>
                    </view>
                }
            }
        })
        .expect("mount for_app");

    let init_texts = for_app.texts();
    for k in ["a", "b"] {
        assert!(init_texts.iter().any(|t| t == &format!("text-{k}=ordered")));
        assert!(init_texts.iter().any(|t| t == &format!("show-{k}=ordered")));
    }

    let ins_rep = for_app.click_label("insert-c").expect("insert c");
    assert!(
        ins_rep.errors().is_empty(),
        "reconciled <For> row SubtreeStructure memos must not hit BudgetExceeded: {:?}",
        ins_rep.errors()
    );
    let after_texts = for_app.texts();
    for k in ["a", "b", "c"] {
        assert!(
            after_texts
                .iter()
                .any(|t| t == &format!("text-{k}=ordered")),
            "row {k} text binding must stay ordered after store.insert: {after_texts:?}"
        );
        assert!(
            after_texts
                .iter()
                .any(|t| t == &format!("show-{k}=ordered")),
            "row {k} Show binding must converge to ordered after store.insert: {after_texts:?}"
        );
    }

    // 1b. 纯 `<text>` 绑定（行内无 `<Show>`）的新增 `<For>` 行在首次插入同 turn 内即可看到已提交文档序。
    let text_only_schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("text only schema");
    let text_only_store = RowStore::new(text_only_schema);
    let _ = text_only_store
        .insert(ItemRow { key: "a" })
        .expect("insert a");
    let mut text_only_app = Runtime::with_clock(FakeClock::new());
    text_only_app
        .mount({
            let store = text_only_store.clone();
            move || {
                let rows = store.rows(AllFilter).expect("rows");
                let store_ins = store.clone();
                view! {
                    <view>
                        <For each={rows} key={|r: &ItemRow| r.key}>
                            {move |row: RowView<ItemRow>| {
                                let k = row.key();
                                let row_root = element_ref();
                                let a = element_ref();
                                let b = element_ref();
                                let order_text = memo(move || {
                                    row_root.track_subtree_structure();
                                    if matches!(
                                        a.compare_document_order(b),
                                        Ok(Some(Ordering::Less))
                                    ) {
                                        format!("only-{k}=ordered")
                                    } else {
                                        format!("only-{k}=none")
                                    }
                                });
                                view! {
                                    <view ref={row_root}>
                                        <button ref={a}>"A"</button>
                                        <button ref={b}>"B"</button>
                                        <text>{order_text}</text>
                                    </view>
                                }
                            }}
                        </For>
                        <button
                            aria:label="insert-b"
                            on:click={move || {
                                let _ = store_ins.insert(ItemRow { key: "b" });
                            }}
                        >"InsertB"</button>
                    </view>
                }
            }
        })
        .expect("mount text_only_app");
    assert!(text_only_app.texts().iter().any(|t| t == "only-a=ordered"));
    let ins_b = text_only_app.click_label("insert-b").expect("insert b");
    assert!(ins_b.errors().is_empty(), "{:?}", ins_b.errors());
    assert!(
        text_only_app.texts().iter().any(|t| t == "only-a=ordered")
            && text_only_app.texts().iter().any(|t| t == "only-b=ordered"),
        "text-only <For> row must converge to ordered in same turn: {:?}",
        text_only_app.texts()
    );

    // 2. 连续 9 次非 turn `store.remove(focused); app.refresh()`：
    //    每次非 turn refresh 必须重置结构/焦点共享预算，第 9 次删除仍把焦点移到最后一行而非清空。
    let keys = ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9"];
    let focus_schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("focus schema");
    let focus_store = RowStore::new(focus_schema);
    let mut row_ids = Vec::new();
    for k in keys {
        let (id, _) = focus_store.insert(ItemRow { key: k }).expect("insert row");
        row_ids.push(id);
    }
    let mut focus_app = Runtime::with_clock(FakeClock::new());
    focus_app
        .mount({
            let store = focus_store.clone();
            move || {
                let rows = store.rows(AllFilter).expect("rows");
                let osc_root = element_ref();
                let osc_probe = element_ref();
                let arm_osc = signal(false);
                let show_osc = memo(move || {
                    osc_root.track_subtree_structure();
                    if !arm_osc.get() {
                        return false;
                    }
                    osc_probe.anchor().is_err()
                });
                view! {
                    <view>
                        <view ref={osc_root}>
                            <Show when={show_osc}>
                                <button ref={osc_probe}>"Osc"</button>
                            </Show>
                            <button aria:label="arm-osc" on:click={move || arm_osc.set(true)}>"Arm"</button>
                            <button aria:label="stop-osc" on:click={move || arm_osc.set(false)}>"Stop"</button>
                        </view>
                        <For each={rows} key={|r: &ItemRow| r.key}>
                            {move |row: RowView<ItemRow>| {
                                let label = row.key().to_owned();
                                view! { <button aria:label={once(label.clone())}>{once(label)}</button> }
                            }}
                        </For>
                    </view>
                }
            }
        })
        .expect("mount focus_app");

    // 先触发一次耗尽 8 轮预算的 turn，再停止振荡，验证后续非 turn refresh 不会沿用旧预算。
    let osc_rep = focus_app.click_label("arm-osc").expect("osc turn");
    assert!(
        osc_rep
            .errors()
            .iter()
            .any(|e| matches!(e, TurnError::BudgetExceeded(_)))
    );
    focus_app.click_label("stop-osc").expect("stop osc");

    let first_id = labelled(&focus_app.presentation().expect("snap"), "r0");
    focus_app.focus_node(first_id).expect("focus r0");
    for idx in 0..9 {
        focus_store.remove(row_ids[idx]).expect("remove row");
        let rep = focus_app.refresh().expect("non-turn refresh");
        assert!(
            rep.errors().is_empty(),
            "non-turn refresh #{idx} must stay clean: {:?}",
            rep.errors()
        );
        let snap = focus_app.presentation().expect("snap after remove");
        let expected = labelled(&snap, keys[idx + 1]);
        assert_eq!(
            snap.focus(),
            Some(expected),
            "non-turn refresh #{idx} must settle focus onto {} instead of dropping it",
            keys[idx + 1]
        );
    }

    // 3. 祖先 `<Show>` 在遍历子分支期间因兄弟卸载 + 惰性重算被失效：
    //    `StructureSourceEvalGuard` 只豁免自身 `source.evaluate()`，祖先失效必须推进 epoch 并清 `structure_round` 同 turn 收敛。
    let mut ancestor_app = Runtime::with_clock(FakeClock::new());
    ancestor_app
        .mount(|| {
            let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
            let kick = signal(0_u8);
            let show_b = signal(true);
            let show_c = signal(false);
            let outer_when = {
                let sig_slot = Rc::clone(&sig_slot);
                memo(move || {
                    let _ = kick.get();
                    sig_slot.borrow().is_none_or(|s| s.try_get().is_ok())
                })
            };
            let outer_show = {
                let sig_slot = Rc::clone(&sig_slot);
                zenui_view::Children::from(move || {
                    let sig_slot = Rc::clone(&sig_slot);
                    Ok(MountPlan::new(vec![zenui_view::show(
                        outer_when,
                        move || {
                            let sig_slot = Rc::clone(&sig_slot);
                            let show_b_view = zenui_view::Children::from(move || {
                                let sig_slot = Rc::clone(&sig_slot);
                                Ok(MountPlan::new(vec![zenui_view::show(
                                    show_b,
                                    move || {
                                        let inner_sig = signal(true);
                                        *sig_slot.borrow_mut() = Some(inner_sig);
                                        view! { <text>"inner-b"</text> }
                                    },
                                    None,
                                )]))
                            });
                            let show_c_view = zenui_view::Children::from(move || {
                                Ok(MountPlan::new(vec![zenui_view::show(
                                    show_c,
                                    move || {
                                        let txt =
                                            memo(move || format!("outer={}", outer_when.get()));
                                        view! { <text>{txt}</text> }
                                    },
                                    None,
                                )]))
                            });
                            view! {
                                <view>
                                    <text>"outer-alive"</text>
                                    {show_b_view}
                                    {show_c_view}
                                </view>
                            }
                        },
                        None,
                    )]))
                })
            };
            view! {
                <view>
                    {outer_show}
                    <button aria:label="kick" on:click={move || kick.set(1)}>"Kick"</button>
                    <button
                        aria:label="drop-and-read"
                        on:click={move || {
                            show_b.set(false);
                            show_c.set(true);
                        }}
                    >"DropAndRead"</button>
                </view>
            }
        })
        .expect("mount ancestor invalidation");

    ancestor_app.click_label("kick").expect("kick");
    assert!(ancestor_app.texts().iter().any(|t| t == "outer-alive"));
    ancestor_app
        .click_label("drop-and-read")
        .expect("drop b and read outer_when in c");
    assert!(
        !ancestor_app.texts().iter().any(|t| t == "outer-alive"),
        "ancestor Show invalidated while its payload was taken for child traversal must unmount in the same turn: {:?}",
        ancestor_app.texts()
    );

    // 4a. 借出外层 `<Show>` 在同轮第二次 Phase 1 迭代中因兄弟分支释放信号并被另一分支求值而
    //     标脏兄弟 `<text>`：`pending_values_round_resets` 确保 Phase 2 不跳过该 `<Show>`，无撕裂旧文本。
    let mut torn_app = Runtime::with_clock(FakeClock::new());
    torn_app
        .mount(|| {
            let root_ref = element_ref();
            let show_a = signal(false);
            let sig_slot: Rc<RefCell<Option<Signal<()>>>> = Rc::new(RefCell::new(None));
            let committed = memo(move || {
                root_ref.track_subtree_structure();
                root_ref
                    .compare_document_order(root_ref)
                    .ok()
                    .flatten()
                    .is_some()
            });
            let show_b_when = memo(move || !committed.get());
            let show_c_when = memo(move || committed.get());
            let status = {
                let sig_slot = Rc::clone(&sig_slot);
                memo(move || {
                    let _ = show_a.get();
                    sig_slot
                        .borrow()
                        .map_or("none", |s| {
                            if s.try_get().is_ok() { "alive" } else { "gone" }
                        })
                        .to_owned()
                })
            };
            let outer_show = zenui_view::Children::from(move || {
                let sig_slot = Rc::clone(&sig_slot);
                Ok(MountPlan::new(vec![zenui_view::show(
                    show_a,
                    move || {
                        let sig_slot = Rc::clone(&sig_slot);
                        let show_b = zenui_view::Children::from(move || {
                            let sig_slot = Rc::clone(&sig_slot);
                            Ok(MountPlan::new(vec![zenui_view::show(
                                show_b_when,
                                move || {
                                    *sig_slot.borrow_mut() = Some(signal(()));
                                    view! { <text>"b"</text> }
                                },
                                None,
                            )]))
                        });
                        let show_c = zenui_view::Children::from(move || {
                            Ok(MountPlan::new(vec![zenui_view::show(
                                show_c_when,
                                move || {
                                    let txt = memo(move || format!("c={}", status.get()));
                                    view! { <text>{txt}</text> }
                                },
                                None,
                            )]))
                        });
                        view! {
                            <view ref={root_ref}>
                                {show_b}
                                {show_c}
                                <text>{status}</text>
                            </view>
                        }
                    },
                    None,
                )]))
            });
            view! {
                <view>
                    {outer_show}
                    <button aria:label="open-torn" on:click={move || show_a.set(true)}>"Open"</button>
                </view>
            }
        })
        .expect("mount torn_app");
    torn_app.click_label("open-torn").expect("open torn");
    let torn_texts = torn_app.texts();
    assert!(
        torn_texts.iter().any(|t| t == "c=gone")
            && torn_texts.iter().any(|t| t == "gone")
            && !torn_texts.iter().any(|t| t == "alive"),
        "taken outer Show must reset values_round so sibling text updates to gone in the same turn: {torn_texts:?}"
    );

    // 4b. `<Show>` 从 `then` 切到 `fallback` 时，旧 `then` 分支释放信号失效 `fallback` 内的直接绑定，
    //     同 turn Phase 2 必须重跑并报告 `ReadFault::Disposed`。
    let mut fb_disposed_app = Runtime::with_clock(FakeClock::new());
    fb_disposed_app
        .mount(|| {
            let show_then = signal(true);
            let leaked_sig: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
            let switch_show = {
                let leaked_then = Rc::clone(&leaked_sig);
                let leaked_fb = Rc::clone(&leaked_sig);
                zenui_view::Children::from(move || {
                    let leaked_then = Rc::clone(&leaked_then);
                    let leaked_fb = Rc::clone(&leaked_fb);
                    Ok(MountPlan::new(vec![zenui_view::show(
                        show_then,
                        move || {
                            let s = signal(String::from("from-then"));
                            *leaked_then.borrow_mut() = Some(s);
                            view! { <text>{s}</text> }
                        },
                        Some(zenui_view::ChildrenFactory::from(move || {
                            let s = leaked_fb.borrow().expect("then signal");
                            view! { <text>{s}</text> }
                        })),
                    )]))
                })
            };
            view! {
                <view>
                    {switch_show}
                    <button aria:label="to-fallback" on:click={move || show_then.set(false)}>"Flip"</button>
                </view>
            }
        })
        .expect("mount fb_disposed_app");
    let flip_rep = fb_disposed_app
        .click_label("to-fallback")
        .expect("flip to fallback");
    assert!(
        flip_rep
            .errors()
            .iter()
            .any(|e| matches!(e, TurnError::FieldFault(ReadFault::Disposed))),
        "disposing outgoing Show branch must reset values_round so fallback reports ReadFault::Disposed in the same turn: {:?}",
        flip_rep.errors()
    );
}

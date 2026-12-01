//! ElementRef 生命周期、关系解析与组件能力的 headless 覆盖。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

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
    let mut app = Runtime::new();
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

    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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

    let mut other = Runtime::new();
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
    let first = Runtime::new();
    let foreign = first
        .element_ref_in(first.app_owner())
        .expect("create a ref in the first runtime");

    let mut second = Runtime::new();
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
    let mut app = Runtime::new();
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

thread_local! {
    /// 分支组件无法把引用经 prop 传出而不把 Show factory 变成 `FnOnce`；
    /// 线程局部让测试读回分支创建、随 owner 释放的句柄。
    static BRANCH_REFERENCE: RefCell<Option<ElementRef>> = const { RefCell::new(None) };
    /// 释放分支后新建的引用；槽位复用必须推进代际。
    static FRESH_REFERENCE: RefCell<Option<ElementRef>> = const { RefCell::new(None) };
}

#[test]
fn a_disposed_owner_makes_the_reference_stale() {
    let mut app = Runtime::new();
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
fn scroll_dismiss_timer_and_close_report_typed_results() {
    let mut app = Runtime::new();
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
                        // 同一目标重复请求在一次结算内只保留一次。
                        let first = target.scroll_into_view();
                        let second = target.scroll_into_view();
                        if first.is_err() || second.is_err() {
                            scroll_errors.borrow_mut().push(first.err().or(second.err()).unwrap());
                        }
                    }}
                >"Scroll"</button>
                <button
                    aria:label="capabilities"
                    on:click={move || {
                        for result in [
                            target.dismiss(),
                            target.set_timer(Duration::from_millis(10), || {}),
                            target.request_close(),
                        ] {
                            if let Err(error) = result {
                                capability_errors.borrow_mut().push(error);
                            }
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

    let capabilities = labelled(&app.presentation().expect("snapshot"), "capabilities");
    app.activate_node(capabilities).expect("capability click");
    assert_eq!(
        errors.borrow().as_slice(),
        &[
            ElementRefError::Unsupported("dismiss"),
            ElementRefError::Unsupported("set_timer"),
            ElementRefError::NotInWindow,
        ]
    );
}

#[test]
fn relations_publish_typed_targets_and_follow_rebinding() {
    let mut app = Runtime::new();
    app.mount(move || {
        let title = element_ref();
        let shown = signal(true);
        let caption_id = signal(String::from("caption"));
        view! {
            <view>
                <Show when={move || shown.get()}>
                    <text ref={title} aria:label="title">"Title"</text>
                </Show>
                <view
                    aria:label="body"
                    labelled-by={title}
                    described-by="caption"
                    controls={caption_id}
                    active-descendant={|| caption_id.get()}
                />
                <text aria:label="caption">"Caption"</text>
                <button aria:label="toggle" on:click={move || shown.set(!shown.get())}>
                    "Toggle"
                </button>
            </view>
        }
    })
    .expect("mount");

    let snapshot = app.presentation().expect("snapshot");
    let title = labelled(&snapshot, "title");
    let body = snapshot.find_label("body").expect("body");
    let semantics = body.semantics();
    let relations = semantics.relations().expect("relations");
    assert_eq!(
        relations.labelled_by().and_then(|target| target.node()),
        Some(title)
    );
    assert_eq!(
        relations.described_by().and_then(|target| target.id()),
        Some("caption"),
        "string relations keep their published id"
    );
    assert_eq!(
        relations.controls().and_then(|target| target.id()),
        Some("caption"),
        "read sources keep the string id path"
    );
    assert_eq!(
        relations.active_descendant().and_then(|target| target.id()),
        Some("caption"),
        "closure sugar lowers to an implicit memo relation"
    );

    // 目标卸载：关系不发布，也不回退到字符串 id。
    let toggle = labelled(&snapshot, "toggle");
    app.activate_node(toggle).expect("toggle off");
    let snapshot = app.presentation().expect("snapshot");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics().relations().and_then(|r| r.labelled_by()),
        None
    );

    // 目标重新挂载：引用解析到新节点，旧节点身份不复用。
    let toggle = labelled(&snapshot, "toggle");
    app.activate_node(toggle).expect("toggle on");
    let snapshot = app.presentation().expect("snapshot");
    let new_title = labelled(&snapshot, "title");
    let body = snapshot.find_label("body").expect("body");
    assert_eq!(
        body.semantics()
            .relations()
            .and_then(|r| r.labelled_by())
            .and_then(|target| target.node()),
        Some(new_title)
    );
    assert_ne!(new_title, title);
}

#[test]
fn implicit_creation_in_a_handler_is_rejected_and_leaves_a_stale_handle() {
    let mut app = Runtime::new();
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

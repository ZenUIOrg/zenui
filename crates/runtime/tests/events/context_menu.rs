//! 节点级上下文菜单的运行时契约：contextmenu 路由、请求排队与宿主结算。
//!
//! 原生 `WM_CONTEXTMENU` 集成与 presenter 属于宿主工单；本文件只覆盖
//! runtime/view 契约：事件路由、`WindowCtx::show_context_menu`、每 turn
//! 至多一个请求、目标生命周期与 `Runtime::take_context_menu_request` 的
//! 丢弃/拒绝规则。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

fn node_in(app: &Runtime, window: WindowCtx, label: &str) -> NodeId {
    app.presentation_of(window)
        .expect("window snapshot")
        .find_label(label)
        .expect("element by label")
        .id()
}

#[test]
fn a_static_handler_requests_a_node_menu_and_the_command_carries_the_target() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let handler_seen = seen.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.on_app_command("row.delete", move |event| {
        handler_seen
            .borrow_mut()
            .push((event.source(), event.target(), event.window().is_some()));
    })
    .expect("register the context command");

    let expected = MenuSpec::new()
        .item(
            MenuCommand::new("row.delete", "Delete")
                .enabled(false)
                .checked(true),
        )
        .separator()
        .submenu("More", MenuSpec::new().command("row.more", "More"));
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            let expected = expected.clone();
            view! {
                <view
                    aria:label="row"
                    on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), ContextMenuError> {
                        assert_eq!(event.target(), event.current_target());
                        window.show_context_menu(event.target(), expected.clone())?;
                        Ok(())
                    }}
                >"row"</view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let row = node_in(&app, main, "row");
    let outcome = app
        .dispatch_context_menu(
            main,
            row,
            Some(Point::new(12.0, 34.0)),
            Modifiers::default(),
        )
        .expect("dispatch the context menu");
    assert!(outcome.handled());
    assert!(outcome.request_pending());
    assert!(
        outcome.allows_window_fallback(),
        "an explicit request decides the menu; the fallback flag only describes the event flow"
    );
    assert!(
        outcome.report().is_ok(),
        "the request turn reports no error: {:?}",
        outcome.report().errors()
    );

    let request = app
        .take_context_menu_request(main)
        .expect("take the pending request")
        .expect("a request was queued");
    assert_eq!(request.window(), main);
    assert_eq!(request.target(), row);
    assert_eq!(request.position(), Some(Point::new(12.0, 34.0)));
    assert_eq!(
        request.menu(),
        &MenuSpec::new()
            .item(
                MenuCommand::new("row.delete", "Delete")
                    .enabled(false)
                    .checked(true)
            )
            .separator()
            .submenu("More", MenuSpec::new().command("row.more", "More")),
        "enabled/checked state comes from the MenuSpec built in the handler"
    );
    assert_eq!(
        app.take_context_menu_request(main).expect("second take"),
        None,
        "settlement removes the request"
    );

    let report = app
        .dispatch_command_on(main, "row.delete", CommandSource::ContextMenu, Some(row))
        .expect("dispatch the selected command");
    assert!(report.is_ok(), "{:?}", report.errors());
    assert_eq!(
        *seen.borrow(),
        [(CommandSource::ContextMenu, Some(row), true)],
        "the command carries the context-menu source and the node target"
    );
}

#[test]
fn context_menu_routing_runs_capture_then_closest_then_bubble() {
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let currents: Rc<RefCell<Vec<(&'static str, NodeId)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let log = log.clone();
        let currents = currents.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_window| {
                let root_capture = log.clone();
                let root_capture_current = currents.clone();
                let root_bubble = log.clone();
                let root_bubble_current = currents.clone();
                let mid_capture = log.clone();
                let mid_capture_current = currents.clone();
                let mid_bubble = log.clone();
                let mid_bubble_current = currents.clone();
                let normal = log.clone();
                let normal_current = currents.clone();
                view! {
                    <view
                        aria:label="root"
                        on:contextmenu_capture={move |event: &mut ContextMenuEvent| {
                            root_capture.borrow_mut().push("root-capture");
                            root_capture_current
                                .borrow_mut()
                                .push(("root", event.current_target()));
                        }}
                        on:contextmenu_bubble={move |event: &mut ContextMenuEvent| {
                            root_bubble.borrow_mut().push("root-bubble");
                            root_bubble_current
                                .borrow_mut()
                                .push(("root", event.current_target()));
                        }}
                    >
                        <view
                            aria:label="mid"
                            on:contextmenu_capture={move |event: &mut ContextMenuEvent| {
                                mid_capture.borrow_mut().push("mid-capture");
                                mid_capture_current
                                    .borrow_mut()
                                    .push(("mid", event.current_target()));
                            }}
                            on:contextmenu_bubble={move |event: &mut ContextMenuEvent| {
                                mid_bubble.borrow_mut().push("mid-bubble");
                                mid_bubble_current
                                    .borrow_mut()
                                    .push(("mid", event.current_target()));
                            }}
                        >
                            <view
                                aria:label="target"
                                on:contextmenu={move |event: &mut ContextMenuEvent| {
                                    normal.borrow_mut().push("target");
                                    normal_current
                                        .borrow_mut()
                                        .push(("target", event.current_target()));
                                }}
                            >"target"</view>
                        </view>
                    </view>
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let root = node_in(&app, main, "root");
    let mid = node_in(&app, main, "mid");
    let target = node_in(&app, main, "target");
    let outcome = app
        .dispatch_context_menu(
            main,
            target,
            Some(Point::new(1.0, 2.0)),
            Modifiers::default(),
        )
        .expect("dispatch the context menu");
    assert!(outcome.handled());
    assert_eq!(
        *log.borrow(),
        [
            "root-capture",
            "mid-capture",
            "target",
            "mid-bubble",
            "root-bubble"
        ],
        "capture runs root→hit, then the closest handler, then bubble hit-parent→root"
    );
    assert_eq!(
        *currents.borrow(),
        [
            ("root", root),
            ("mid", mid),
            ("target", target),
            ("mid", mid),
            ("root", root)
        ],
        "each handler sees its own node as current_target"
    );
    assert!(!outcome.request_pending());
    assert!(outcome.allows_window_fallback());
}

#[test]
fn a_consuming_capture_observer_stops_later_phases_and_suppresses_the_fallback() {
    let ran = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let ran = ran.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_window| {
                let mid_ran = ran.clone();
                let normal_ran = ran.clone();
                view! {
                    <view aria:label="root" on:contextmenu_capture={move |event: &mut ContextMenuEvent| {
                        event.consume();
                    }}>
                        <view aria:label="mid" on:contextmenu={move |_event: &mut ContextMenuEvent| {
                            mid_ran.set(mid_ran.get() + 1);
                        }}>
                            <view aria:label="target" on:contextmenu={move |_event: &mut ContextMenuEvent| {
                                normal_ran.set(normal_ran.get() + 1);
                            }}>"target"</view>
                        </view>
                    </view>
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let target = node_in(&app, main, "target");
    let outcome = app
        .dispatch_context_menu(main, target, None, Modifiers::default())
        .expect("dispatch the context menu");
    assert!(outcome.handled());
    assert!(outcome.report().outcome().consumed());
    assert!(
        !outcome.allows_window_fallback(),
        "consume suppresses the window-level fallback"
    );
    assert!(!outcome.request_pending());
    assert_eq!(ran.get(), 0, "later phases and handlers do not run");
}

#[test]
fn a_prevented_normal_handler_keeps_bubbling_and_suppresses_the_fallback() {
    let bubble_ran = Rc::new(Cell::new(0_u32));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let bubble_ran = bubble_ran.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_window| {
                let bubble_ran = bubble_ran.clone();
                view! {
                    <view aria:label="root" on:contextmenu_bubble={move |_event: &mut ContextMenuEvent| {
                        bubble_ran.set(bubble_ran.get() + 1);
                    }}>
                        <view aria:label="target" on:contextmenu={move |event: &mut ContextMenuEvent| {
                            event.prevent_default();
                        }}>"target"</view>
                    </view>
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let target = node_in(&app, main, "target");
    let outcome = app
        .dispatch_context_menu(main, target, None, Modifiers::default())
        .expect("dispatch the context menu");
    assert!(outcome.handled());
    assert!(outcome.report().outcome().prevent_default());
    assert!(!outcome.report().outcome().consumed());
    assert_eq!(
        bubble_ran.get(),
        1,
        "prevent_default does not stop bubbling"
    );
    assert!(
        !outcome.allows_window_fallback(),
        "prevent_default skips the host default action"
    );
}

#[test]
fn a_window_without_a_handler_reports_the_event_unhandled() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_window| {
            view! { <view aria:label="plain">"plain"</view> }
        })?;
        Ok(())
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let plain = node_in(&app, main, "plain");
    let outcome = app
        .dispatch_context_menu(
            main,
            plain,
            Some(Point::new(3.0, 4.0)),
            Modifiers::default(),
        )
        .expect("dispatch the context menu");
    assert!(!outcome.handled());
    assert!(!outcome.request_pending());
    assert!(
        outcome.allows_window_fallback(),
        "the host may still open the declared window-level menu"
    );
    assert!(outcome.report().is_ok());
    assert_eq!(app.take_context_menu_request(main).expect("take"), None);
}

#[test]
fn a_second_request_in_one_turn_is_an_explicit_error() {
    let second = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let second = second.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let second = second.clone();
                view! {
                    <view
                        aria:label="row"
                        on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), ContextMenuError> {
                            window.show_context_menu(
                                event.target(),
                                MenuSpec::new().command("row.first", "First"),
                            )?;
                            *second.borrow_mut() = Some(window.show_context_menu(
                                event.target(),
                                MenuSpec::new().command("row.second", "Second"),
                            ));
                            Ok(())
                        }}
                    >"row"</view>
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let row = node_in(&app, main, "row");
    let outcome = app
        .dispatch_context_menu(main, row, None, Modifiers::default())
        .expect("dispatch the context menu");
    assert!(outcome.report().is_ok(), "{:?}", outcome.report().errors());
    assert_eq!(
        *second.borrow(),
        Some(Err(ContextMenuError::AlreadyRequested)),
        "the second request fails instead of overwriting the first"
    );
    let request = app
        .take_context_menu_request(main)
        .expect("take")
        .expect("the first request stays");
    assert_eq!(
        request.menu(),
        &MenuSpec::new().command("row.first", "First")
    );
}

#[test]
fn a_request_outside_the_event_phase_is_rejected() {
    let factory_attempt = Rc::new(RefCell::new(None));
    let cleanup_attempt = Rc::new(RefCell::new(None));
    let aux_node = Rc::new(RefCell::new(None));
    let cleanup_node = Rc::new(RefCell::new(None));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let factory_attempt = factory_attempt.clone();
        let cleanup_attempt = cleanup_attempt.clone();
        let aux_node = aux_node.clone();
        let cleanup_node = cleanup_node.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("aux"), |_window| {
                view! { <button aria:label="aux">"aux"</button> }
            })?;
            let factory_attempt = factory_attempt.clone();
            let aux_node = aux_node.clone();
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                *factory_attempt.borrow_mut() = Some(window.show_context_menu(
                    aux_node.borrow().expect("aux mounted first"),
                    MenuSpec::new(),
                ));
                let cleanup_attempt = cleanup_attempt.clone();
                let cleanup_node = cleanup_node.clone();
                on_cleanup(move || {
                    *cleanup_attempt.borrow_mut() = Some(window.show_context_menu(
                        cleanup_node.borrow().expect("node recorded after mount"),
                        MenuSpec::new(),
                    ));
                });
                view! { <button aria:label="only">"only"</button> }
            })?;
            Ok(())
        }
    })
    .expect("declare the window catalog");

    let aux = app.show("aux").expect("show aux");
    *aux_node.borrow_mut() = Some(node_in(&app, aux, "aux"));
    let main = app.show("main").expect("show main");
    *cleanup_node.borrow_mut() = Some(node_in(&app, main, "only"));

    assert_eq!(
        *factory_attempt.borrow(),
        Some(Err(ContextMenuError::WrongPhase(Phase::Setup))),
        "a window factory is not an event handler"
    );
    app.close_window(main).expect("close main");
    assert_eq!(
        *cleanup_attempt.borrow(),
        Some(Err(ContextMenuError::WrongPhase(Phase::Idle))),
        "owner cleanup is not an event handler"
    );
}

#[test]
fn a_hidden_or_closed_window_drops_the_pending_request() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |window| {
            view! {
                <view
                    aria:label="row"
                    on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), HandlerError> {
                        window.show_context_menu(
                            event.target(),
                            MenuSpec::new().command("row.act", "Act"),
                        )?;
                        window
                            .request_hide()
                            .map_err(|error| HandlerError::new(error.to_string()))?;
                        Ok(())
                    }}
                >"row"</view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let row = node_in(&app, main, "row");
    let outcome = app
        .dispatch_context_menu(main, row, None, Modifiers::default())
        .expect("dispatch the context menu");
    assert!(outcome.request_pending());
    assert_eq!(
        app.apply_window_requests().expect("settle the hide"),
        1,
        "the handler queued one window request"
    );
    assert!(!app.window_visible(main));
    assert_eq!(
        app.take_context_menu_request(main).expect("take"),
        None,
        "a hidden window drops the request instead of showing a menu"
    );

    app.show("main").expect("show main again");
    let outcome = app
        .dispatch_context_menu(main, row, None, Modifiers::default())
        .expect("dispatch the context menu again");
    assert!(outcome.request_pending());
    app.close_window(main).expect("close main");
    assert_eq!(
        app.take_context_menu_request(main).expect("take"),
        None,
        "a closed activation drops the request too"
    );
}

#[test]
fn a_keyboard_invocation_has_no_pointer_position() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let seen = seen.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let seen = seen.clone();
                view! {
                    <view
                        aria:label="row"
                        on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), ContextMenuError> {
                            seen.borrow_mut()
                                .push((event.position(), event.modifiers()));
                            window.show_context_menu(
                                event.target(),
                                MenuSpec::new().command("row.act", "Act"),
                            )?;
                            Ok(())
                        }}
                    >"row"</view>
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let row = node_in(&app, main, "row");
    let modifiers = Modifiers::new(true, false, false, false);
    let outcome = app
        .dispatch_context_menu(main, row, None, modifiers)
        .expect("dispatch the keyboard context menu");
    assert!(outcome.handled());
    assert_eq!(
        *seen.borrow(),
        [(None, modifiers)],
        "the payload carries no position and the modifier snapshot"
    );
    let request = app
        .take_context_menu_request(main)
        .expect("take")
        .expect("pending request");
    assert_eq!(
        request.position(),
        None,
        "the host decides the anchor for keyboard invocations"
    );
}

#[test]
fn a_target_unmounted_before_settlement_is_rejected_and_commands_do_not_retarget() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let visible = app.setup(|| signal(true)).expect("application setup");
    app.on_app_command("row.act", |_event| {})
        .expect("register");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            view! {
                <view>
                    <Show when={visible}>
                        <button
                            aria:label="row"
                            on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), ContextMenuError> {
                                window.show_context_menu(
                                    event.target(),
                                    MenuSpec::new().command("row.act", "Act"),
                                )?;
                                Ok(())
                            }}
                        >"row"</button>
                    </Show>
                    <button aria:label="hide" on:click={move || visible.set(false)}>"Hide"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("declare the window");

    let main = app.show("main").expect("show main");
    let row = node_in(&app, main, "row");
    let outcome = app
        .dispatch_context_menu(main, row, None, Modifiers::default())
        .expect("dispatch the context menu");
    assert!(outcome.request_pending());

    app.click_label("hide").expect("unmount the row");
    assert!(
        app.presentation_of(main)
            .expect("snapshot")
            .find_label("row")
            .is_none(),
        "the target is no longer mounted"
    );
    assert!(
        matches!(
            app.take_context_menu_request(main),
            Err(ContextMenuError::InvalidTarget(target)) if target == row
        ),
        "settlement reports the stale target instead of retargeting"
    );
    assert_eq!(
        app.dispatch_context_menu(main, row, None, Modifiers::default()),
        Err(DispatchError::StaleNode(row)),
        "a dispatch after unmount is rejected too"
    );
    assert_eq!(
        app.dispatch_command_on(main, "row.act", CommandSource::ContextMenu, Some(row)),
        Err(CommandError::InvalidTarget(row)),
        "the command path never retargets to a label, index or neighbor"
    );
}

// --- `For` 行:每行菜单、重排保持 NodeId、过滤/删除后不再解析 -------------

#[derive(Clone, Debug, PartialEq)]
struct Note {
    key: u32,
    text: String,
    pinned: bool,
}

impl Row for Note {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const TEXT: FieldId = FieldId::new(0);
const PINNED: FieldId = FieldId::new(1);
const ALL: FilterId = FilterId::new(0);
const PINNED_ONLY: FilterId = FilterId::new(1);

struct AllNotes;

impl FilterSpec<Note> for AllNotes {
    fn id(&self) -> FilterId {
        ALL
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &Note) -> bool {
        true
    }
}

struct PinnedNotes;

impl FilterSpec<Note> for PinnedNotes {
    fn id(&self) -> FilterId {
        PINNED_ONLY
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[PINNED]
    }

    fn matches(&self, row: &Note) -> bool {
        row.pinned
    }
}

fn note_store() -> RowStore<Note> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
        .field(FieldDef::comparing(PINNED, |row: &Note| &row.pinned))
        .filter(AllNotes)
        .filter(PinnedNotes)
        .build()
        .expect("note schema");
    RowStore::new(schema)
}

fn note(key: u32, text: &str) -> Note {
    Note {
        key,
        text: text.to_owned(),
        pinned: true,
    }
}

#[component]
fn NoteRows(store: RowStore<Note>, window: WindowCtx) -> MountResult<MountPlan> {
    let rows = store.rows(PinnedNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let key = row.key();
                    let command: &'static str = if key == 1 { "row.one" } else { "row.two" };
                    view! {
                        <text
                            aria:label={once(format!("hit {}", key))}
                            on:contextmenu={move |event: &mut ContextMenuEvent| -> Result<(), ContextMenuError> {
                                window.show_context_menu(
                                    event.target(),
                                    MenuSpec::new().command(command, "Act"),
                                )?;
                                Ok(())
                            }}
                        >{once(row.get().text.clone())}</text>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_for_row_handler_builds_a_row_specific_menu_and_keeps_its_node_across_reorder() {
    let store = note_store();
    let one = store.insert(note(1, "one")).expect("insert one").0;
    let two = store.insert(note(2, "two")).expect("insert two").0;

    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let store = store.clone();
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let store = store.clone();
                view! { <NoteRows store={store} window={window} /> }
            })?;
            Ok(())
        }
    })
    .expect("declare the window");
    let main = app.show("main").expect("show main");

    let first = node_in(&app, main, "hit 1");
    let outcome = app
        .dispatch_context_menu(main, first, None, Modifiers::default())
        .expect("dispatch on row one");
    assert!(outcome.request_pending());
    let request = app
        .take_context_menu_request(main)
        .expect("take")
        .expect("row one request");
    assert_eq!(request.target(), first);
    assert_eq!(
        request.menu(),
        &MenuSpec::new().command("row.one", "Act"),
        "the row factory builds its own menu"
    );

    store.reorder(&[two, one]).expect("reorder the note store");
    app.refresh().expect("apply the reorder");
    let reordered = node_in(&app, main, "hit 1");
    assert_eq!(
        reordered, first,
        "a reordered row keeps its NodeId and mounted instance"
    );
    let outcome = app
        .dispatch_context_menu(main, reordered, None, Modifiers::default())
        .expect("dispatch on the same row after reorder");
    assert!(outcome.request_pending());
    let request = app
        .take_context_menu_request(main)
        .expect("take")
        .expect("row one request after reorder");
    assert_eq!(request.target(), first);
    assert_eq!(request.menu(), &MenuSpec::new().command("row.one", "Act"));

    store
        .update(one, |row| row.pinned = false)
        .expect("filter row one out");
    app.refresh().expect("apply the filter");
    assert!(
        app.presentation_of(main)
            .expect("snapshot")
            .find_label("hit 1")
            .is_none(),
        "the filtered row is unmounted"
    );
    assert_eq!(
        app.dispatch_context_menu(main, first, None, Modifiers::default()),
        Err(DispatchError::StaleNode(first)),
        "a filtered row no longer resolves"
    );

    let second = node_in(&app, main, "hit 2");
    store.remove(two).expect("delete row two");
    app.refresh().expect("apply the deletion");
    assert_eq!(
        app.dispatch_context_menu(main, second, None, Modifiers::default()),
        Err(DispatchError::StaleNode(second)),
        "a deleted row no longer resolves"
    );
}

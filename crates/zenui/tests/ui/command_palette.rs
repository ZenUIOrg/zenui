//! 命令面板经 facade 公共路径挂载的语义、IME 与 UIA 写动作。

use std::cell::RefCell;

use zenui::prelude::*;
use zenui::presentation::SnapshotState;
use zenui::ui::{CommandEntry, CommandPalette, CommandPaletteController, CommandPaletteOptions};
use zenui::view::ChangeSubject;

thread_local! {
    static SELECTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static QUERIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn reset_log() {
    SELECTS.with(|log| log.borrow_mut().clear());
    QUERIES.with(|log| log.borrow_mut().clear());
}

fn selects() -> Vec<String> {
    SELECTS.with(|log| log.borrow().clone())
}

fn queries() -> Vec<String> {
    QUERIES.with(|log| log.borrow().clone())
}

fn record_select(key: String, _details: zenui::ui::behavior::kernel::ChangeDetails) {
    SELECTS.with(|log| log.borrow_mut().push(key));
}

fn record_query(query: String) {
    QUERIES.with(|log| log.borrow_mut().push(query));
}

fn commands() -> Vec<CommandEntry> {
    vec![
        CommandEntry::new("open-file", "Open file")
            .group("File")
            .shortcut("Ctrl+O")
            .keywords(["load"]),
        CommandEntry::new("close-file", "Close file")
            .group("File")
            .keywords(["dismiss"]),
        CommandEntry::new("new-file", "新建文件")
            .group("File")
            .keywords(["创建"]),
        CommandEntry::new("clear-history", "Clear history")
            .group("History")
            .disabled(true),
        CommandEntry::new("secret", "Secret").hidden(true),
    ]
}

#[component]
fn PaletteProbe(options: CommandPaletteOptions) -> MountResult<MountPlan> {
    reset_log();
    let controller = CommandPaletteController::new(
        options
            .on_select(record_select)
            .on_query_change(record_query),
    )?;
    let open = controller.clone();
    view! {
        <view>
            <button aria:label="Open palette" on:click={move || open.open()}>"Open palette"</button>
            <CommandPalette label="Commands" commands={commands()} controller={controller} />
        </view>
    }
}

fn open(runtime: &mut Runtime) {
    runtime
        .click_label("Open palette")
        .expect("open the palette");
}

fn mount(options: CommandPaletteOptions) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || view! { <PaletteProbe options={options} /> })
        .expect("mount the command palette");
    runtime
}

fn input_id(runtime: &Runtime) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input" && element.label() == Some("Commands search"))
        .expect("the query input")
        .id()
}

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(|open| open.as_bool())
}

#[test]
fn the_palette_mounts_dialog_combobox_list_and_shortcut_semantics() {
    let mut runtime = mount(CommandPaletteOptions::default().recents(vec!["close-file"]));
    assert_eq!(overlay_open(&runtime), Some(false));
    open(&mut runtime);
    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the palette frame");
    assert_eq!(frame.semantics().role(), Some(Role::Dialog));
    assert_eq!(frame.semantics().state(SnapshotState::Modal), Some(true));
    assert_eq!(frame.label(), Some("Commands"));

    let input = snapshot
        .elements()
        .find(|element| element.tag() == "text-input" && element.label() == Some("Commands search"))
        .expect("the query input");
    assert_eq!(input.semantics().role(), Some(Role::Combobox));
    assert_eq!(input.semantics().state(SnapshotState::Expanded), Some(true));
    assert_eq!(input.text_value(), Some(""));
    let list = snapshot
        .elements()
        .find(|element| element.label() == Some("Commands results"))
        .expect("the results list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(list.id())
    );

    let close = snapshot
        .elements()
        .find(|element| element.label() == Some("Close file"))
        .expect("the recent command row");
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.active_descendant()),
        Some(close.id()),
        "the recent command is the initial active result"
    );
    let shortcut = snapshot
        .elements()
        .find(|element| element.text() == "Ctrl+O")
        .expect("the shortcut text");
    let open = snapshot
        .elements()
        .find(|element| element.label() == Some("Open file"))
        .expect("the open row");
    assert_eq!(
        open.semantics()
            .relations()
            .and_then(|relations| relations.described_by()),
        Some(shortcut.id()),
        "the shortcut is the row description"
    );
    assert!(
        snapshot
            .elements()
            .all(|element| element.label() != Some("Secret")),
        "hidden commands are not published"
    );
    assert!(
        queries().is_empty(),
        "mounting does not call on_query_change"
    );
    assert!(selects().is_empty());
}

#[test]
fn ime_composition_filters_only_after_the_commit_and_escape_cancels_it() {
    let mut runtime = mount(CommandPaletteOptions::default());
    open(&mut runtime);
    let input = input_id(&runtime);
    runtime
        .compose_start_node(input)
        .expect("start composition");
    runtime
        .compose_update_node(input, "xin")
        .expect("update preedit");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(input).expect("input").text_value(),
        Some(""),
        "preedit stays out of the committed query"
    );
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("Clear history")),
        "preedit does not filter"
    );
    assert!(queries().is_empty());

    runtime
        .compose_commit_node(input, "新建")
        .expect("commit the candidate");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(input).expect("input").text_value(),
        Some("新建")
    );
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("新建文件")),
        "the composed CJK text filters"
    );
    assert!(
        snapshot
            .elements()
            .all(|element| element.label() != Some("Open file")),
        "non-matching commands leave the tree"
    );
    assert_eq!(queries(), vec![String::from("新建")]);

    runtime.compose_start_node(input).expect("start again");
    runtime
        .compose_update_node(input, "ab")
        .expect("update preedit");
    runtime.keydown_node(input, Key::Escape).expect("cancel");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        overlay_open(&runtime),
        Some(true),
        "Escape cancels the composition instead of closing the palette"
    );
    assert_eq!(
        snapshot.node(input).expect("input").text_value(),
        Some("新建"),
        "the committed query is unchanged"
    );
    assert_eq!(
        snapshot
            .node(input)
            .expect("input")
            .edit()
            .and_then(|edit| edit.composition()),
        None
    );

    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Escape,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn uia_selection_executes_and_expansion_collapse_closes() {
    let mut runtime = mount(CommandPaletteOptions::default());
    open(&mut runtime);
    let close = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.label() == Some("Close file"))
        .expect("the close row")
        .id();
    runtime
        .change_node_with_subject(close, true, ChangeSubject::Selected)
        .expect("select by accessibility");
    assert_eq!(selects(), vec![String::from("close-file")]);
    assert_eq!(overlay_open(&runtime), Some(false));

    let mut runtime = mount(CommandPaletteOptions::default());
    open(&mut runtime);
    let input = input_id(&runtime);
    runtime
        .change_node_with_subject(input, false, ChangeSubject::Expanded)
        .expect("collapse by accessibility");
    assert_eq!(overlay_open(&runtime), Some(false));
    assert!(
        selects().is_empty(),
        "collapsing the palette does not execute a command"
    );
}

#[test]
fn the_command_palette_types_are_reachable_from_the_facade_root() {
    fn root_options(_: Option<zenui::ui::CommandPaletteOptions>) {}
    fn root_controller(_: Option<zenui::ui::CommandPaletteController>) {}
    root_options(None);
    root_controller(None);
    let _: Option<zenui::ui::CommandFilter> = None;
    let _: Option<zenui::ui::CommandMatches> = None;
    let _: Option<zenui::ui::CommandEntry> = None;
    let _ = CommandPaletteOptions::default();
}

#[test]
fn command_palette_select_change_details_and_cancel() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type Seen = Rc<RefCell<Vec<(String, ChangeReason, ChangeSource)>>>;
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(true));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                let controller = CommandPaletteController::new(
                    CommandPaletteOptions::default().on_select(
                        move |key: String, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((key, details.reason(), details.source()));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        },
                    ),
                )?;
                let open = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount palette");

    open(&mut runtime);
    let close = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Close file")
        .expect("Close file")
        .id();
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
    let path = HitPath::new(vec![HitLevel::new(close, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, PointerType::Touch, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("pointer");
    }
    assert_eq!(
        overlay_open(&runtime),
        Some(true),
        "canceled on_select must keep the palette open"
    );

    cancel_next.set(false);
    let input = input_id(&runtime);
    runtime.focus_node(input).expect("focus input");
    runtime
        .keydown_node(input, Key::Enter)
        .expect("enter execute");
    assert_eq!(overlay_open(&runtime), Some(false));

    open(&mut runtime);
    let close = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Close file")
        .expect("Close file")
        .id();
    runtime
        .change_node_with_subject(close, true, ChangeSubject::Selected)
        .expect("uia select");
    assert_eq!(
        *seen.borrow(),
        vec![
            (
                String::from("close-file"),
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                String::from("open-file"),
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
            (
                String::from("close-file"),
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
        ]
    );
}

#[test]
fn command_palette_open_change_details_item_execute_sources_and_cancel() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type OpenSeen = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;
    let open_seen: OpenSeen = Rc::new(RefCell::new(Vec::new()));
    let cancel_close = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let open_seen = Rc::clone(&open_seen);
            let cancel_close = Rc::clone(&cancel_close);
            move || {
                let controller = CommandPaletteController::new(
                    CommandPaletteOptions::default().on_open_change(
                        move |open: bool, details: ChangeDetails| {
                            open_seen
                                .borrow_mut()
                                .push((open, details.reason(), details.source()));
                            if !open && cancel_close.get() {
                                details.cancel();
                            }
                        },
                    ),
                )?;
                let open_handle = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open_handle.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount palette");

    // 1. 程序化打开 -> (true, Imperative, Programmatic)；Enter 执行项关闭 -> (false, ItemPress, Keyboard)。
    open(&mut runtime);
    let input = input_id(&runtime);
    runtime.focus_node(input).expect("focus input");
    runtime
        .keydown_node(input, Key::Enter)
        .expect("enter execute");
    assert_eq!(overlay_open(&runtime), Some(false));

    // 2. 触控点击命令项关闭 -> (false, ItemPress, Touch)。
    open(&mut runtime);
    let close = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Close file")
        .expect("Close file")
        .id();
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
    let path = HitPath::new(vec![HitLevel::new(close, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, PointerType::Touch, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("touch execute");
    }
    assert_eq!(overlay_open(&runtime), Some(false));

    // 3. 非受控 cancel() 阻止 Escape 关闭；放开后 UIA 折叠关闭 -> (false, ClosePress, Virtual)。
    open(&mut runtime);
    cancel_close.set(true);
    let dialog = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|el| el.tag() == "overlay")
        .expect("dialog")
        .id();
    runtime
        .keydown_node(dialog, Key::Escape)
        .expect("canceled escape");
    assert_eq!(
        overlay_open(&runtime),
        Some(true),
        "canceled close keeps palette open"
    );

    cancel_close.set(false);
    let input = input_id(&runtime);
    runtime
        .change_node_with_subject(input, false, ChangeSubject::Expanded)
        .expect("uia collapse");
    assert_eq!(overlay_open(&runtime), Some(false));

    assert_eq!(
        *open_seen.borrow(),
        vec![
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::ItemPress, ChangeSource::Keyboard),
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::ItemPress, ChangeSource::Touch),
            (true, ChangeReason::Imperative, ChangeSource::Programmatic),
            (false, ChangeReason::EscapeKey, ChangeSource::Keyboard),
            (false, ChangeReason::ClosePress, ChangeSource::Virtual),
        ]
    );

    // 受控模式：cancel() 撤回打开提案，外部 signal 写入 + settle_observations 仍收敛。
    let controlled_seen: OpenSeen = Rc::new(RefCell::new(Vec::new()));
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let seen = Rc::clone(&controlled_seen);
            move || {
                let open_sig = signal(false);
                let write = open_sig;
                let controller = CommandPaletteController::new(
                    CommandPaletteOptions::default()
                        .open(open_sig)
                        .on_open_change(move |next: bool, details: ChangeDetails| {
                            seen.borrow_mut().push((
                                next,
                                details.reason(),
                                details.source(),
                            ));
                            details.cancel();
                        }),
                )?;
                let req = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || req.open()}>"Open"</button>
                        <button aria:label="Force open" on:click={move || write.set(true)}>"Force"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount controlled palette");
    open(&mut controlled_rt);
    assert_eq!(overlay_open(&controlled_rt), Some(false));
    controlled_rt.click_label("Force open").expect("force open");
    controlled_rt
        .settle_observations()
        .expect("settle controlled open");
    assert_eq!(overlay_open(&controlled_rt), Some(true));
    assert_eq!(
        *controlled_seen.borrow(),
        vec![(true, ChangeReason::Imperative, ChangeSource::Programmatic)]
    );
}

#[test]
fn command_palette_on_query_change_supports_reentrant_reads_and_notifies_subscribers() {
    use std::cell::Cell;
    use std::rc::Rc;

    let ctrl_slot: Rc<RefCell<Option<CommandPaletteController>>> = Rc::new(RefCell::new(None));
    let seen_open_in_cb = Rc::new(RefCell::new(Vec::<(String, bool)>::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let seen = Rc::clone(&seen_open_in_cb);
        move || {
            let holder = Rc::clone(&ctrl_slot);
            let controller = CommandPaletteController::new(
                CommandPaletteOptions::default().on_query_change(move |q: String| {
                    // 在 on_query_change 内重入调用 controller 读取与查询方法，不能触发 RefCell borrow panic。
                    let is_open = holder
                        .borrow()
                        .as_ref()
                        .is_some_and(CommandPaletteController::is_open);
                    seen.borrow_mut().push((q, is_open));
                }),
            )?;
            *ctrl_slot.borrow_mut() = Some(controller.clone());
            let open_ctrl = controller.clone();
            let query_ctrl = controller.clone();
            let close_ctrl = controller.clone();
            view! {
                <view>
                    <button aria:label="Open palette" on:click={move || open_ctrl.open()}>"Open"</button>
                    <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    <button aria:label="Set query" on:click={move || query_ctrl.set_query("open")}>"Query"</button>
                    <button aria:label="Close palette" on:click={move || close_ctrl.close()}>"Close"</button>
                </view>
            }
        }
    })
    .expect("mount palette");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let sub_hits = Rc::new(Cell::new(0usize));
    let _sub = ctrl.subscribe({
        let hits = Rc::clone(&sub_hits);
        move || hits.set(hits.get() + 1)
    });

    rt.click_label("Open palette").expect("open");
    // 在模态打开期间通过任务回调驱动控制器写入，验证重入读取与订阅通知。
    let scope = rt.task_scope();
    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn");
    let c1 = ctrl.clone();
    rt.task_done(t1, move |_| {
        c1.set_query("open");
        c1.close();
        Ok(())
    })
    .expect("task_done");
    rt.settle_tasks().expect("settle");

    assert_eq!(*seen_open_in_cb.borrow(), vec![("open".to_owned(), true)]);
    assert!(
        sub_hits.get() >= 3,
        "CommandPaletteController::subscribe must fire on open, set_query, and close"
    );
}

#[test]
fn controlled_command_palette_empty_query_reopen_does_not_emit_redundant_query_change() {
    use std::rc::Rc;

    let query_log = Rc::new(RefCell::new(Vec::<String>::new()));
    let ctrl_slot: Rc<RefCell<Option<CommandPaletteController>>> = Rc::new(RefCell::new(None));
    let query_sig_slot: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let log = Rc::clone(&query_log);
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let query_sig_slot = Rc::clone(&query_sig_slot);
        move || {
            let query_sig = signal(String::new());
            *query_sig_slot.borrow_mut() = Some(query_sig);
            let controller = CommandPaletteController::new(
                CommandPaletteOptions::default()
                    .query(query_sig)
                    .on_query_change(move |q: String| {
                        log.borrow_mut().push(q);
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(controller.clone());
            view! {
                <CommandPalette label="Commands" commands={commands()} controller={controller} />
            }
        }
    })
    .expect("mount controlled query palette");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let query_sig = query_sig_slot.borrow().expect("query signal");
    let scope = rt.task_scope();

    // 1. 受控查询已经为空时打开、关闭、再打开：不得发出多余的 on_query_change("")。
    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn 1");
    let c1 = ctrl.clone();
    rt.task_done(t1, move |_| {
        c1.open();
        c1.close();
        c1.open();
        Ok(())
    })
    .expect("task 1");
    rt.settle_tasks().expect("settle 1");
    assert!(
        query_log.borrow().is_empty(),
        "reopening controlled CommandPalette with empty query must not emit redundant on_query_change(\"\")"
    );

    // 2. 受控查询非空时关闭再打开：提出一次 "" 重置提案。
    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn 2");
    let c2 = ctrl.clone();
    rt.task_done(t2, move |_| {
        query_sig.set(String::from("open"));
        c2.close();
        c2.open();
        Ok(())
    })
    .expect("task 2");
    rt.settle_tasks().expect("settle 2");
    assert_eq!(*query_log.borrow(), vec![String::new()]);
}

#[test]
fn controlled_command_palette_presyncs_before_close_and_aborts_on_preemption() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason};

    // 1. 同回合 `open_sig.set(true); ctrl.close()` 与回调内同步写回+反向关闭
    //    都必须交付 `on_open_change(false)` 并收敛为关闭。
    let ctrl_slot: Rc<RefCell<Option<CommandPaletteController>>> = Rc::new(RefCell::new(None));
    let sig_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let veto_open = Rc::new(Cell::new(false));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let ctrl_slot = Rc::clone(&ctrl_slot);
        let sig_slot = Rc::clone(&sig_slot);
        let seen = Rc::clone(&seen);
        let veto_open = Rc::clone(&veto_open);
        move || {
            let open_sig = signal(false);
            *sig_slot.borrow_mut() = Some(open_sig);
            let holder = Rc::clone(&ctrl_slot);
            let seen_cb = Rc::clone(&seen);
            let veto_cb = Rc::clone(&veto_open);
            let ctrl = CommandPaletteController::new(
                CommandPaletteOptions::default()
                    .open(open_sig)
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen_cb.borrow_mut().push((open, details.reason()));
                        open_sig.set(open);
                        if open
                            && veto_cb.get()
                            && let Some(c) = holder.borrow().as_ref()
                        {
                            c.close();
                        }
                    }),
            )?;
            *ctrl_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <CommandPalette label="SyncPalette" commands={commands()} controller={ctrl} />
            }
        }
    })
    .expect("mount controlled palette");

    let ctrl = ctrl_slot.borrow().clone().expect("controller");
    let open_sig = sig_slot.borrow().expect("open_sig");
    let scope = rt.task_scope();

    let t1 = rt.spawn_task(scope, |_| ()).expect("spawn 1a");
    rt.task_done(t1, {
        let c = ctrl.clone();
        move |_| {
            open_sig.set(true);
            c.close();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1a");
    rt.settle_tasks().expect("settle 1a");
    rt.settle_observations().expect("obs 1a");
    assert!(!ctrl.is_open());
    assert_eq!(*seen.borrow(), vec![(false, ChangeReason::Imperative)]);

    seen.borrow_mut().clear();
    veto_open.set(true);
    let t2 = rt.spawn_task(scope, |_| ()).expect("spawn 1b");
    rt.task_done(t2, {
        let c = ctrl.clone();
        move |_| {
            c.open();
            assert!(!open_sig.get());
            Ok(())
        }
    })
    .expect("task 1b");
    rt.settle_tasks().expect("settle 1b");
    rt.settle_observations().expect("obs 1b");
    assert!(!ctrl.is_open());
    assert_eq!(
        *seen.borrow(),
        vec![
            (true, ChangeReason::Imperative),
            (false, ChangeReason::Imperative),
        ]
    );

    // 2. 预同步发出的 `on_query_change("")` 回调内重入 `close()->open()`：
    //    外层陈旧的 `outside_press()` 必须被抢占放弃，不再发出过期 `OutsidePress`。
    let ctrl2_slot: Rc<RefCell<Option<CommandPaletteController>>> = Rc::new(RefCell::new(None));
    let open2_slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let seen2: Rc<RefCell<Vec<(bool, ChangeReason)>>> = Rc::new(RefCell::new(Vec::new()));
    let preempted = Rc::new(Cell::new(false));
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount({
        let ctrl2_slot = Rc::clone(&ctrl2_slot);
        let open2_slot = Rc::clone(&open2_slot);
        let seen2 = Rc::clone(&seen2);
        let preempted = Rc::clone(&preempted);
        move || {
            let open_sig = signal(false);
            let query_sig = signal(String::from("draft"));
            *open2_slot.borrow_mut() = Some(open_sig);
            let holder = Rc::clone(&ctrl2_slot);
            let seen_cb = Rc::clone(&seen2);
            let preempt_cb = Rc::clone(&preempted);
            let ctrl = CommandPaletteController::new(
                CommandPaletteOptions::default()
                    .open(open_sig)
                    .query(query_sig)
                    .on_query_change(move |q: String| {
                        if q.is_empty()
                            && !preempt_cb.replace(true)
                            && let Some(c) = holder.borrow().as_ref()
                        {
                            c.close();
                            c.open();
                        }
                    })
                    .on_open_change(move |open: bool, details: ChangeDetails| {
                        seen_cb.borrow_mut().push((open, details.reason()));
                        open_sig.set(open);
                    }),
            )?;
            *ctrl2_slot.borrow_mut() = Some(ctrl.clone());
            view! {
                <CommandPalette label="PreemptPalette" commands={commands()} controller={ctrl} />
            }
        }
    })
    .expect("mount preempt palette");

    let ctrl2 = ctrl2_slot.borrow().clone().expect("ctrl2");
    let open_sig2 = open2_slot.borrow().expect("open_sig2");
    let scope2 = rt2.task_scope();
    let t_pre = rt2.spawn_task(scope2, |_| ()).expect("spawn preempt");
    rt2.task_done(t_pre, {
        let c = ctrl2.clone();
        move |_| {
            open_sig2.set(true);
            c.outside_press();
            assert!(open_sig2.get());
            Ok(())
        }
    })
    .expect("task preempt");
    rt2.settle_tasks().expect("settle preempt");
    rt2.settle_observations().expect("obs preempt");
    assert!(preempted.get());
    assert!(ctrl2.is_open());
    assert_eq!(
        *seen2.borrow(),
        vec![
            (false, ChangeReason::Imperative),
            (true, ChangeReason::Imperative),
        ],
        "stale outer outside_press must abort when pre-sync on_query_change preempts open state"
    );
}

fn palette_active_descendant_label(runtime: &Runtime, input: NodeId) -> Option<String> {
    let snapshot = runtime.presentation().expect("snapshot");
    let target = snapshot
        .node(input)?
        .semantics()
        .relations()
        .and_then(|rel| rel.active_descendant())?;
    snapshot.node(target)?.label().map(str::to_owned)
}

#[test]
fn command_palette_active_descendant_clears_on_widening_and_recovers_via_observation_or_boundary_key()
 {
    // 1. 打开态输入放宽过滤（"close" -> ""）：Open file 成为新高亮行但本 turn 尚未挂载，
    //    同 turn 清除旧 active_descendant（不滞留 Close file）；随后 settle_observations 自动升级，
    //    不走观察结算时按边界键（ArrowUp/Home）同样立即补齐。
    let mut rt = mount(CommandPaletteOptions::default());
    open(&mut rt);
    rt.settle_observations().expect("initial obs");
    let input = input_id(&rt);
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Open file")
    );
    rt.type_text_node(input, "close").expect("filter close");
    let snap = rt.presentation().expect("snapshot");
    assert!(
        snap.find_label("Open file").is_none(),
        "Open file must unmount under query 'close'"
    );
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Close file")
    );

    // 刻意不在两次编辑间调用 settle_observations，验证 ElementRefError::Unbound 预约的重新观察。
    rt.select_all_node(input).expect("select all");
    rt.backspace_node(input).expect("clear query to widen");
    let after_widen = rt.presentation().expect("snapshot");
    assert_eq!(
        after_widen
            .find_label("Open file")
            .expect("Open file remounted")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        after_widen
            .find_label("Close file")
            .expect("Close file still mounted")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(false)
    );
    assert_eq!(
        palette_active_descendant_label(&rt, input),
        None,
        "widening filter to an unmounted row must clear stale active_descendant instead of keeping Close file"
    );
    rt.settle_observations().expect("obs after widen");
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Open file"),
        "observation settlement after widening must bind active_descendant to newly mounted Open file"
    );

    // 再次收窄再放宽，不调用 settle_observations：边界键 ArrowUp/Home 也必须补齐 active_descendant。
    rt.type_text_node(input, "close")
        .expect("filter close again");
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Close file")
    );
    rt.select_all_node(input).expect("select all 2");
    rt.backspace_node(input).expect("widen again");
    assert_eq!(palette_active_descendant_label(&rt, input), None);
    rt.keydown_node(input, Key::Home)
        .expect("boundary Home after widen");
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Open file"),
        "boundary Home after widening must restore active_descendant to mounted Open file"
    );

    // 2. 初始 open(true) 面板：settle_observations 自动发布，未结算时边界键 Home 也可补齐。
    let mut init_obs_rt = mount(CommandPaletteOptions::default().open(true));
    let init_obs_input = input_id(&init_obs_rt);
    init_obs_rt.settle_observations().expect("initial open obs");
    assert_eq!(
        palette_active_descendant_label(&init_obs_rt, init_obs_input).as_deref(),
        Some("Open file"),
        "initial open(true) palette publishes active_descendant on first settle_observations"
    );

    let mut init_key_rt = mount(CommandPaletteOptions::default().open(true));
    let init_key_input = input_id(&init_key_rt);
    init_key_rt
        .keydown_node(init_key_input, Key::Home)
        .expect("boundary Home on initial open");
    assert_eq!(
        palette_active_descendant_label(&init_key_rt, init_key_input).as_deref(),
        Some("Open file"),
        "initial open(true) palette publishes active_descendant on boundary Home key"
    );
}

#[test]
fn command_palette_active_descendant_tracks_set_query_and_reactive_host_signals() {
    use std::rc::Rc;
    use zenui::ui::{CommandFilter, CommandMatches};

    // 1. 程序化 controller.set_query（非受控与受控查询）：收窄、放宽、禁用项、恢复后再关闭（非重言）。
    for controlled_query in [false, true] {
        let ctrl_slot: Rc<RefCell<Option<CommandPaletteController>>> = Rc::new(RefCell::new(None));
        let mut q_rt = Runtime::with_clock(FakeClock::new());
        q_rt.mount({
            let ctrl_slot = Rc::clone(&ctrl_slot);
            move || {
                let mut options = CommandPaletteOptions::default();
                if controlled_query {
                    let query_sig = signal(String::new());
                    options = options
                        .query(query_sig)
                        .on_query_change(move |next: String| query_sig.set(next));
                }
                let controller = CommandPaletteController::new(options)?;
                *ctrl_slot.borrow_mut() = Some(controller.clone());
                let open_ctrl = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open_ctrl.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount set_query palette");

        open(&mut q_rt);
        let q_input = input_id(&q_rt);
        let ctrl = ctrl_slot.borrow().clone().expect("controller");
        let scope = q_rt.task_scope();
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input).as_deref(),
            Some("Open file")
        );

        let run_ctrl = |rt: &mut Runtime, op: Box<dyn FnOnce(CommandPaletteController)>| {
            let task = rt.spawn_task(scope, |_| ()).expect("spawn");
            let c = ctrl.clone();
            rt.task_done(task, move |_| {
                op(c);
                Ok(())
            })
            .expect("task_done");
            rt.settle_tasks().expect("settle");
        };

        run_ctrl(&mut q_rt, Box::new(|c| c.set_query("close")));
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input).as_deref(),
            Some("Close file"),
            "set_query narrowing to mounted Close file must update active_descendant (controlled={controlled_query})"
        );

        run_ctrl(&mut q_rt, Box::new(|c| c.set_query("")));
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input),
            None,
            "set_query widening to unmounted Open file must clear stale active_descendant (controlled={controlled_query})"
        );
        q_rt.settle_observations().expect("obs after set_query");
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input).as_deref(),
            Some("Open file"),
            "observation settlement upgrades active_descendant after set_query widen (controlled={controlled_query})"
        );

        run_ctrl(&mut q_rt, Box::new(|c| c.set_query("history")));
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input),
            None,
            "set_query matching only disabled row must clear active_descendant (controlled={controlled_query})"
        );

        // 先恢复一个非空的 active_descendant，再断言 close() 将其清为 None（避免重言）。
        run_ctrl(&mut q_rt, Box::new(|c| c.set_query("close")));
        q_rt.settle_observations().expect("obs restore close");
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input).as_deref(),
            Some("Close file")
        );
        run_ctrl(&mut q_rt, Box::new(|c| c.close()));
        assert_eq!(
            palette_active_descendant_label(&q_rt, q_input),
            None,
            "closing via controller must clear live active_descendant (controlled={controlled_query})"
        );
    }

    // 2. 受控查询异步直接写入（如打开重置延迟采纳）+ 拒绝写入保持原 active_descendant。
    let query_sig_slot: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let direct_ctrl_slot: Rc<RefCell<Option<CommandPaletteController>>> =
        Rc::new(RefCell::new(None));
    let mut direct_rt = Runtime::with_clock(FakeClock::new());
    direct_rt
        .mount({
            let query_sig_slot = Rc::clone(&query_sig_slot);
            let direct_ctrl_slot = Rc::clone(&direct_ctrl_slot);
            move || {
                let query_sig = signal(String::from("close"));
                *query_sig_slot.borrow_mut() = Some(query_sig);
                // 父级在 on_query_change 里不立即写回（模拟异步采纳/拒绝）。
                let controller = CommandPaletteController::new(
                    CommandPaletteOptions::default()
                        .query(query_sig)
                        .on_query_change(|_| {}),
                )?;
                *direct_ctrl_slot.borrow_mut() = Some(controller.clone());
                let open_ctrl = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open_ctrl.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount direct controlled query palette");

    open(&mut direct_rt);
    direct_rt.settle_observations().expect("obs direct open");
    let direct_input = input_id(&direct_rt);
    let direct_query = query_sig_slot.borrow().expect("query_sig");
    let direct_ctrl = direct_ctrl_slot.borrow().clone().expect("direct_ctrl");
    assert_eq!(
        palette_active_descendant_label(&direct_rt, direct_input).as_deref(),
        Some("Close file")
    );
    let direct_scope = direct_rt.task_scope();
    let t_reject = direct_rt
        .spawn_task(direct_scope, |_| ())
        .expect("spawn reject");
    direct_rt
        .task_done(t_reject, move |_| {
            direct_ctrl.set_query("open");
            Ok(())
        })
        .expect("reject task");
    direct_rt.settle_tasks().expect("settle reject");
    assert_eq!(
        palette_active_descendant_label(&direct_rt, direct_input).as_deref(),
        Some("Close file"),
        "rejected controlled set_query must keep active_descendant on Close file"
    );
    let t_async = direct_rt
        .spawn_task(direct_scope, |_| ())
        .expect("spawn async accept");
    direct_rt
        .task_done(t_async, move |_| {
            direct_query.set(String::new());
            Ok(())
        })
        .expect("async query task");
    direct_rt.settle_tasks().expect("settle async query");
    direct_rt
        .settle_observations()
        .expect("obs async query write");
    assert_eq!(
        palette_active_descendant_label(&direct_rt, direct_input).as_deref(),
        Some("Open file"),
        "direct controlled query signal write must sync active_descendant on observation settlement"
    );

    // 3. 宿主直接写入 CommandRecents::Signal 与 CommandFilter::External（含未结算边界键与观察结算）。
    let recents_slot: Rc<RefCell<Option<Signal<Vec<String>>>>> = Rc::new(RefCell::new(None));
    let mut rec_rt = Runtime::with_clock(FakeClock::new());
    rec_rt
        .mount({
            let recents_slot = Rc::clone(&recents_slot);
            move || {
                let recents = signal(Vec::<String>::new());
                *recents_slot.borrow_mut() = Some(recents);
                let controller =
                    CommandPaletteController::new(CommandPaletteOptions::default().recents(recents))?;
                let open_ctrl = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open_ctrl.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount recents palette");

    open(&mut rec_rt);
    rec_rt.settle_observations().expect("obs recents open");
    let rec_input = input_id(&rec_rt);
    let recents_sig = recents_slot.borrow().expect("recents_sig");
    assert_eq!(
        palette_active_descendant_label(&rec_rt, rec_input).as_deref(),
        Some("Open file")
    );
    let rec_scope = rec_rt.task_scope();
    let t_rec = rec_rt.spawn_task(rec_scope, |_| ()).expect("spawn recents");
    rec_rt
        .task_done(t_rec, move |_| {
            recents_sig.set(vec![String::from("close-file")]);
            Ok(())
        })
        .expect("recents task");
    rec_rt.settle_tasks().expect("settle recents");
    rec_rt.settle_observations().expect("obs recents update");
    assert_eq!(
        palette_active_descendant_label(&rec_rt, rec_input).as_deref(),
        Some("Close file"),
        "direct CommandRecents::Signal write must sync active_descendant on observation settlement"
    );

    // 外部过滤：单项收窄与放宽（边界键路径 + 观察结算路径）。
    let matches_slot: Rc<RefCell<Option<Signal<Option<CommandMatches>>>>> =
        Rc::new(RefCell::new(None));
    let mut ext_rt = Runtime::with_clock(FakeClock::new());
    ext_rt
        .mount({
            let matches_slot = Rc::clone(&matches_slot);
            move || {
                let matches = signal(Some(CommandMatches::new(
                    "file",
                    ["open-file", "close-file"],
                )));
                *matches_slot.borrow_mut() = Some(matches);
                let controller = CommandPaletteController::new(
                    CommandPaletteOptions::default()
                        .query("file")
                        .reset_query_on_open(false)
                        .filter(CommandFilter::external(matches)),
                )?;
                let open_ctrl = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open_ctrl.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount external palette");

    open(&mut ext_rt);
    let ext_input = input_id(&ext_rt);
    let matches_sig = matches_slot.borrow().expect("matches_sig");
    assert_eq!(
        palette_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Open file")
    );
    let ext_scope = ext_rt.task_scope();
    let t_narrow = ext_rt.spawn_task(ext_scope, |_| ()).expect("spawn narrow");
    ext_rt
        .task_done(t_narrow, move |_| {
            matches_sig.set(Some(CommandMatches::new("file", ["close-file"])));
            Ok(())
        })
        .expect("narrow task");
    ext_rt.settle_tasks().expect("settle narrow");
    // 不调用 settle_observations：单项边界按 ArrowDown 立即更新到 Close file。
    ext_rt
        .keydown_node(ext_input, Key::ArrowDown)
        .expect("single-item boundary ArrowDown");
    assert_eq!(
        palette_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Close file"),
        "CommandPalette boundary ArrowDown on single external match must update active_descendant"
    );

    let t_widen = ext_rt.spawn_task(ext_scope, |_| ()).expect("spawn widen");
    ext_rt
        .task_done(t_widen, move |_| {
            matches_sig.set(Some(CommandMatches::new(
                "file",
                ["open-file", "close-file"],
            )));
            Ok(())
        })
        .expect("widen task");
    ext_rt.settle_tasks().expect("settle widen");
    // 不调用 settle_observations：放宽后在 index 0 按 ArrowUp（boundary target==None）立即更新到 Open file。
    ext_rt
        .keydown_node(ext_input, Key::ArrowUp)
        .expect("widened boundary ArrowUp");
    assert_eq!(
        palette_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Open file"),
        "CommandPalette boundary ArrowUp after external widening must update active_descendant to Open file"
    );

    // 不按键，仅靠 settle_observations 同步外部匹配变更。
    ext_rt.settle_observations().expect("obs baseline");
    let t_obs = ext_rt.spawn_task(ext_scope, |_| ()).expect("spawn obs");
    ext_rt
        .task_done(t_obs, move |_| {
            matches_sig.set(Some(CommandMatches::new("file", ["close-file"])));
            Ok(())
        })
        .expect("obs narrow task");
    ext_rt.settle_tasks().expect("settle obs narrow");
    ext_rt
        .settle_observations()
        .expect("obs narrow active sync");
    assert_eq!(
        palette_active_descendant_label(&ext_rt, ext_input).as_deref(),
        Some("Close file"),
        "external match change syncs active_descendant on settle_observations without keypress"
    );
}

#[test]
fn command_palette_active_descendant_updates_when_execute_close_is_canceled() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::ChangeDetails;

    let cancel_close = Rc::new(Cell::new(true));
    let mut stay_rt = Runtime::with_clock(FakeClock::new());
    stay_rt
        .mount({
            let cancel_close = Rc::clone(&cancel_close);
            move || {
                let controller = CommandPaletteController::new(
                    CommandPaletteOptions::default().on_open_change(
                        move |next: bool, details: ChangeDetails| {
                            if !next && cancel_close.get() {
                                details.cancel();
                            }
                        },
                    ),
                )?;
                let open_ctrl = controller.clone();
                view! {
                    <view>
                        <button aria:label="Open palette" on:click={move || open_ctrl.open()}>"Open"</button>
                        <CommandPalette label="Commands" commands={commands()} controller={controller} />
                    </view>
                }
            }
        })
        .expect("mount stay-open palette");

    open(&mut stay_rt);
    let stay_input = input_id(&stay_rt);
    assert_eq!(
        palette_active_descendant_label(&stay_rt, stay_input).as_deref(),
        Some("Open file")
    );
    let close_row = stay_rt
        .presentation()
        .expect("snapshot")
        .find_label("Close file")
        .expect("Close file")
        .id();
    stay_rt
        .click_node(close_row)
        .expect("click Close file while close is canceled");
    let stay_snap = stay_rt.presentation().expect("snapshot");
    assert_eq!(overlay_open(&stay_rt), Some(true));
    assert_eq!(
        stay_snap
            .find_label("Close file")
            .expect("Close file")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        stay_snap
            .find_label("Open file")
            .expect("Open file")
            .semantics()
            .state(SnapshotState::Highlighted),
        Some(false)
    );
    assert_eq!(
        palette_active_descendant_label(&stay_rt, stay_input).as_deref(),
        Some("Close file"),
        "keeping palette open after executing Close file must update active_descendant to Close file"
    );
}

#[test]
fn command_palette_active_descendant_survives_direct_signal_round_trips_blur_and_closed_idle() {
    use std::rc::Rc;

    // 1. 关闭态初始观察结算必须无错误、无树修订（零闲置副作用）。
    let mut idle_rt = mount(CommandPaletteOptions::default());
    let idle_report = idle_rt.settle_observations().expect("idle obs");
    assert!(idle_report.errors().is_empty(), "idle obs has no errors");
    assert!(
        !idle_report.changed(),
        "closed idle CommandPalette must not dirty the presentation tree on settle_observations"
    );

    // 2. 直接写受控 query 往返（"" -> "close" -> ""，中间不调 settle_observations）：
    //    Open file 卸载并重挂载为新代际 NodeId，随后 settle_observations 必须重绑到 Open file。
    let q_slot: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let q_slot = Rc::clone(&q_slot);
        move || {
            let query_sig = signal(String::new());
            *q_slot.borrow_mut() = Some(query_sig);
            let controller = CommandPaletteController::new(
                CommandPaletteOptions::default().open(true).query(query_sig),
            )?;
            view! {
                <CommandPalette label="Commands" commands={commands()} controller={controller} />
            }
        }
    })
    .expect("mount direct round-trip palette");

    let input = input_id(&rt);
    let query_sig = q_slot.borrow().expect("query_sig");
    let first_obs = rt.settle_observations().expect("first obs");
    assert!(first_obs.errors().is_empty());
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Open file")
    );
    let scope = rt.task_scope();
    let set_q = |rt: &mut Runtime, next: &'static str| {
        let task = rt.spawn_task(scope, |_| ()).expect("spawn");
        rt.task_done(task, move |_| {
            query_sig.set(String::from(next));
            Ok(())
        })
        .expect("task_done");
        rt.settle_tasks().expect("settle_tasks");
    };
    set_q(&mut rt, "close");
    set_q(&mut rt, "");
    let round_trip_obs = rt.settle_observations().expect("round-trip obs");
    assert!(round_trip_obs.errors().is_empty());
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Open file"),
        "direct controlled query round-trip must rebind remounted Open file on settle_observations"
    );

    // 3. ArrowDown 移到 Close file 后不经 settle_observations，直接写 query_sig = "open"
    //    （终点回到 Open file 且 Open file 未卸载）：settle_observations 必须重绑到 Open file。
    rt.keydown_node(input, Key::ArrowDown)
        .expect("move to Close file");
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Close file")
    );
    set_q(&mut rt, "open");
    let bounce_obs = rt.settle_observations().expect("bounce obs");
    assert!(bounce_obs.errors().is_empty());
    assert_eq!(
        palette_active_descendant_label(&rt, input).as_deref(),
        Some("Open file"),
        "ArrowDown followed by direct query narrowing back to Open file must rebind on settle_observations"
    );

    // 4. 打开态失焦（模态作用域立即把焦点拉回输入触发 input_blur -> input_focus）：
    //    由于面板未关闭，不得重置键盘位置 preferred；关闭再重开后才重置回 Open file。
    let mut blur_rt = mount(CommandPaletteOptions::default());
    open(&mut blur_rt);
    let blur_input = input_id(&blur_rt);
    blur_rt
        .keydown_node(blur_input, Key::ArrowDown)
        .expect("move to Close file");
    assert_eq!(
        palette_active_descendant_label(&blur_rt, blur_input).as_deref(),
        Some("Close file")
    );
    blur_rt.blur_node(blur_input).expect("blur while open");
    assert_eq!(
        palette_active_descendant_label(&blur_rt, blur_input).as_deref(),
        Some("Close file"),
        "modal refocus after blur while palette stays open must preserve keyboard position and active_descendant"
    );
    blur_rt
        .dispatch_intent(Intent::keydown_with(
            blur_input,
            Key::Escape,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("close palette");
    assert_eq!(overlay_open(&blur_rt), Some(false));
    open(&mut blur_rt);
    let reopened_input = input_id(&blur_rt);
    assert_eq!(
        palette_active_descendant_label(&blur_rt, reopened_input).as_deref(),
        Some("Open file"),
        "closing and reopening resets previous keyboard position back to Open file"
    );
}

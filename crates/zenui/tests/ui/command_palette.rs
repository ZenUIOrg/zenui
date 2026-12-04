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

fn record_select(key: String) {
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

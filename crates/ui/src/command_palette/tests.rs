//! CommandPalette 的纯函数、控制器与组件单元测试。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_macro::{component, view};
use zenui_presentation::SnapshotState;
use zenui_runtime::{Intent, Key, Runtime, signal};
use zenui_style::vocabulary::Role;
use zenui_view::ChangeSubject;

use super::*;

thread_local! {
    static SELECTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OPENS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    static QUERIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn reset_log() {
    SELECTS.with(|log| log.borrow_mut().clear());
    OPENS.with(|log| log.borrow_mut().clear());
    QUERIES.with(|log| log.borrow_mut().clear());
}

fn selects() -> Vec<String> {
    SELECTS.with(|log| log.borrow().clone())
}

fn opens() -> Vec<bool> {
    OPENS.with(|log| log.borrow().clone())
}

fn record_select(key: String, _details: zenui_behavior::kernel::ChangeDetails) {
    SELECTS.with(|log| log.borrow_mut().push(key));
}

fn record_open(open: bool, _details: zenui_behavior::kernel::ChangeDetails) {
    OPENS.with(|log| log.borrow_mut().push(open));
}

fn record_query(query: String) {
    QUERIES.with(|log| log.borrow_mut().push(query));
}

fn entries() -> Vec<CommandEntry> {
    vec![
        CommandEntry::new("open-file", "Open file")
            .group("File")
            .shortcut("Ctrl+O")
            .keywords(["load"]),
        CommandEntry::new("close-file", "Close file")
            .group("File")
            .keywords(["dismiss"]),
        CommandEntry::new("clear-history", "Clear history")
            .group("History")
            .disabled(true),
        CommandEntry::new("rebuild", "Rebuild project").group("Build"),
        CommandEntry::new("secret", "Secret").hidden(true),
    ]
}

fn built(commands: &[CommandEntry]) -> controller::Built {
    controller::build(commands).expect("build")
}

fn visible(needle: &str, filter: CommandFilter) -> (controller::Built, controller::Visible) {
    let built = built(&entries());
    let visible = controller::compute_visible(needle, &filter, &built.slots, &built.render, None);
    (built, visible)
}

fn visible_labels<'a>(built: &'a controller::Built, visible: &controller::Visible) -> Vec<&'a str> {
    visible
        .options
        .iter()
        .map(|index| built.slots[*index].label.as_str())
        .collect()
}

#[test]
fn options_defaults_are_stable() {
    let options = CommandPaletteOptions::default();
    assert!(matches!(
        options.open_source(),
        CommandPaletteOpen::Uncontrolled(false)
    ));
    assert!(matches!(
        options.query_source(),
        CommandPaletteQuery::Uncontrolled(text) if text.is_empty()
    ));
    assert!(matches!(options.filter_mode(), CommandFilter::Contains));
    assert!(options.resets_query_on_open());
    assert!(options.dismisses_on_outside_press());
    assert!(options.dismisses_on_escape());
    assert!(options.has_enter_motion());
    assert!(options.has_exit_motion());
}

#[test]
fn command_descriptors_default_to_enabled_visible_and_unadorned() {
    let command = CommandEntry::new("open", "Open");
    assert_eq!(command.id(), "open");
    assert_eq!(command.label(), "Open");
    assert_eq!(command.group_name(), None);
    assert_eq!(command.shortcut_text(), None);
    assert!(command.keyword_texts().is_empty());
    assert!(!command.is_disabled());
    assert!(!command.is_hidden());

    let command = command
        .group("File")
        .shortcut("Ctrl+O")
        .keywords(["load", " "])
        .disabled(true)
        .hidden(true);
    assert_eq!(command.group_name(), Some("File"));
    assert_eq!(command.shortcut_text(), Some("Ctrl+O"));
    assert_eq!(command.keyword_texts(), ["load", " "]);
    assert!(command.is_disabled());
    assert!(command.is_hidden());
    assert_eq!(
        CommandEntry::new("x", "X").shortcut("  ").shortcut_text(),
        None,
        "blank shortcuts are dropped"
    );
}

#[test]
fn build_validates_keys_labels_and_groups() {
    assert!(controller::build(&[]).is_ok());
    for commands in [
        vec![CommandEntry::new("", "Open")],
        vec![
            CommandEntry::new("open", "Open"),
            CommandEntry::new("open", "Again"),
        ],
        vec![CommandEntry::new("open", "")],
        vec![CommandEntry::new("open", "Open").group("  ")],
        vec![
            CommandEntry::new("open", "Open"),
            CommandEntry::new("secret", "Secret").hidden(true),
            CommandEntry::new("secret", "Hidden again").hidden(true),
        ],
    ] {
        assert!(
            controller::build(&commands).is_err(),
            "invalid catalog must be rejected: {commands:?}"
        );
    }
}

#[test]
fn hidden_commands_leave_the_slots_and_render_entries() {
    let built = built(&entries());
    assert!(
        built.slots.iter().all(|slot| slot.key != "secret"),
        "hidden commands are not rendered"
    );
    assert_eq!(built.slots.len(), 4);
    let labels: Vec<&str> = built
        .render
        .iter()
        .map(|entry| match entry {
            controller::CommandRenderEntry::Command(index) => built.slots[*index].label.as_str(),
            controller::CommandRenderEntry::GroupLabel(label) => label.as_str(),
        })
        .collect();
    assert_eq!(
        labels,
        [
            "File",
            "Open file",
            "Close file",
            "History",
            "Clear history",
            "Build",
            "Rebuild project"
        ],
        "group labels precede each contiguous run"
    );
}

#[test]
fn local_filters_match_labels_groups_and_keywords() {
    let (built, all) = visible("", CommandFilter::Contains);
    assert_eq!(
        visible_labels(&built, &all),
        [
            "Open file",
            "Close file",
            "Clear history",
            "Rebuild project"
        ]
    );
    assert!(all.entries.iter().all(|visible| *visible));

    let (built, matches) = visible("file", CommandFilter::Contains);
    assert_eq!(
        visible_labels(&built, &matches),
        ["Open file", "Close file"]
    );

    let (built, matches) = visible("history", CommandFilter::Contains);
    assert_eq!(
        visible_labels(&built, &matches),
        ["Clear history"],
        "group names participate"
    );

    let (built, matches) = visible("dismiss", CommandFilter::Contains);
    assert_eq!(
        visible_labels(&built, &matches),
        ["Close file"],
        "keywords participate"
    );

    let (built, matches) = visible("  OPEN  ", CommandFilter::Contains);
    assert_eq!(
        visible_labels(&built, &matches),
        ["Open file"],
        "local matching ignores surrounding whitespace and case"
    );

    let (built, matches) = visible("新建", CommandFilter::Contains);
    assert_eq!(visible_labels(&built, &matches), Vec::<&str>::new());
}

#[test]
fn prefix_contains_and_none_change_the_matched_set() {
    let built = built(&entries());
    let prefix = controller::compute_visible(
        "uild",
        &CommandFilter::Prefix,
        &built.slots,
        &built.render,
        None,
    );
    assert_eq!(
        visible_labels(&built, &prefix),
        Vec::<&str>::new(),
        "prefix only matches a term start"
    );
    let contains = controller::compute_visible(
        "uild",
        &CommandFilter::Contains,
        &built.slots,
        &built.render,
        None,
    );
    assert_eq!(visible_labels(&built, &contains), ["Rebuild project"]);
    let group_prefix = controller::compute_visible(
        "file",
        &CommandFilter::Prefix,
        &built.slots,
        &built.render,
        None,
    );
    assert_eq!(
        visible_labels(&built, &group_prefix),
        ["Open file", "Close file"],
        "a group-name prefix matches the commands in that group"
    );
    let none = controller::compute_visible(
        "zzz",
        &CommandFilter::None,
        &built.slots,
        &built.render,
        None,
    );
    assert_eq!(visible_labels(&built, &none).len(), 4);
}

#[test]
fn a_group_label_is_hidden_when_its_run_has_no_match() {
    let (built, matches) = visible("rebuild", CommandFilter::Contains);
    assert_eq!(visible_labels(&built, &matches), ["Rebuild project"]);
    let group_visible: Vec<(&str, bool)> = built
        .render
        .iter()
        .enumerate()
        .filter_map(|(position, entry)| match entry {
            controller::CommandRenderEntry::GroupLabel(label) => {
                Some((label.as_str(), matches.entries[position]))
            }
            controller::CommandRenderEntry::Command(_) => None,
        })
        .collect();
    assert_eq!(
        group_visible,
        [("File", false), ("History", false), ("Build", true)],
        "only the group with a visible command keeps its label"
    );
}

#[test]
fn external_matches_ignore_stale_queries_and_report_pending() {
    let built = built(&entries());
    let stale = CommandMatches::new("old", ["open-file"]);
    let pending = controller::compute_visible(
        "fil",
        &CommandFilter::External(CommandExternal::new(stale)),
        &built.slots,
        &built.render,
        Some(&CommandMatches::new("old", ["open-file"])),
    );
    assert!(pending.pending, "a different query is still waiting");
    assert!(pending.is_empty());

    let matched = CommandMatches::new("fil", ["close-file"]);
    let fresh = controller::compute_visible(
        "fil",
        &CommandFilter::External(CommandExternal::new(matched.clone())),
        &built.slots,
        &built.render,
        Some(&matched),
    );
    assert!(!fresh.pending);
    assert_eq!(visible_labels(&built, &fresh), ["Close file"]);

    let missing = controller::compute_visible(
        "fil",
        &CommandFilter::External(CommandExternal::new(None::<CommandMatches>)),
        &built.slots,
        &built.render,
        None,
    );
    assert!(
        missing.pending,
        "no result for the current query is pending"
    );
    assert!(missing.is_empty());
}

#[test]
fn active_resolution_skips_disabled_and_prefers_recent_then_selection() {
    let built = built(&entries());
    let mut all = controller::compute_visible(
        "",
        &CommandFilter::Contains,
        &built.slots,
        &built.render,
        None,
    );
    // 让 Build 组在空查询里也可用，便于检查最近命令优先。
    all.options = vec![0, 1, 2, 3];

    assert_eq!(
        controller::resolve_active(&built.slots, &all, None, None, &[], true),
        Some(0),
        "no hints fall back to the first enabled command"
    );
    assert_eq!(
        controller::resolve_active(
            &built.slots,
            &all,
            None,
            None,
            &[String::from("missing"), String::from("close-file")],
            true,
        ),
        Some(1),
        "recent keys are tried in order and unknown keys are skipped"
    );
    assert_eq!(
        controller::resolve_active(
            &built.slots,
            &all,
            None,
            Some("rebuild"),
            &[String::from("clear-history")],
            true,
        ),
        Some(3),
        "disabled recent keys are skipped before the selection fallback"
    );
    assert_eq!(
        controller::resolve_active(&built.slots, &all, Some("close-file"), None, &[], false),
        Some(1),
        "the current keyboard position wins while it remains visible"
    );

    let only_disabled = controller::compute_visible(
        "history",
        &CommandFilter::Contains,
        &built.slots,
        &built.render,
        None,
    );
    assert_eq!(
        controller::resolve_active(&built.slots, &only_disabled, None, None, &[], true),
        None,
        "an all-disabled result set has no active command"
    );
}

fn mount_palette(options: CommandPaletteOptions) -> (Runtime, CommandPaletteController) {
    reset_log();
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            let controller = CommandPaletteController::new(
                options
                    .on_select(record_select)
                    .on_open_change(record_open)
                    .on_query_change(record_query),
            )?;
            *capture.borrow_mut() = Some(controller.clone());
            let open = controller.clone();
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Open palette" on:click={move |_| open.open()}>"Open"</button>
                    <CommandPalette label="Commands" commands={entries()} controller={controller} />
                </view>
            }
        })
        .expect("mount the command palette");
    let controller = slot.borrow().clone().expect("controller");
    (runtime, controller)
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

fn input_id(runtime: &Runtime) -> zenui_runtime::NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input" && element.label() == Some("Commands search"))
        .expect("the query input")
        .id()
}

fn row_id(runtime: &Runtime, label: &str) -> zenui_runtime::NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.label() == Some(label))
        .unwrap_or_else(|| panic!("missing row {label}"))
        .id()
}

fn state(runtime: &Runtime, node: zenui_runtime::NodeId, key: SnapshotState) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .node(node)
        .expect("node")
        .semantics()
        .state(key)
}

#[test]
fn a_programmatic_open_publishes_the_modal_search_surface() {
    let (mut runtime, controller) = mount_palette(CommandPaletteOptions::default());
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open palette").expect("open");
    assert!(controller.is_open());

    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the palette frame");
    assert_eq!(frame.semantics().role(), Some(Role::Dialog));
    assert_eq!(frame.semantics().state(SnapshotState::Modal), Some(true));
    assert_eq!(frame.label(), Some("Commands"));
    assert_eq!(
        frame.attr("open").and_then(|open| open.as_bool()),
        Some(true)
    );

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
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(false)
    );
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(list.id()),
        "the input controls the results list"
    );

    for label in [
        "Open file",
        "Close file",
        "Clear history",
        "Rebuild project",
    ] {
        assert!(
            snapshot
                .elements()
                .any(|element| element.label() == Some(label)),
            "{label} is rendered"
        );
    }
    assert!(
        snapshot
            .elements()
            .all(|element| element.label() != Some("Secret")),
        "hidden commands are not published"
    );
    let clear = snapshot
        .elements()
        .find(|element| element.label() == Some("Clear history"))
        .expect("the disabled row");
    assert_eq!(
        clear
            .attr("disabled")
            .and_then(|disabled| disabled.as_bool()),
        Some(true)
    );
    let open = snapshot
        .elements()
        .find(|element| element.label() == Some("Open file"))
        .expect("the first row");
    let shortcut = snapshot
        .elements()
        .find(|element| element.text() == "Ctrl+O")
        .expect("the shortcut text");
    assert_eq!(
        open.semantics()
            .relations()
            .and_then(|relations| relations.described_by()),
        Some(shortcut.id()),
        "the shortcut is the row description"
    );
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.active_descendant()),
        Some(open.id()),
        "the first enabled command is the active descendant"
    );
    assert_eq!(
        open.semantics().state(SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(open.semantics().state(SnapshotState::Selected), Some(false));
}

#[test]
fn escape_closes_the_palette_and_restores_the_previous_focus() {
    let (mut runtime, controller) = mount_palette(CommandPaletteOptions::default());
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Open palette")
        .expect("trigger")
        .id();
    runtime.focus_node(trigger).expect("focus the trigger");
    runtime.click_label("Open palette").expect("open");
    let input = input_id(&runtime);
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(input),
        "opening focuses the query input"
    );
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Escape,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert!(!controller.is_open());
    assert_eq!(overlay_open(&runtime), Some(false));
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(trigger),
        "closing restores the pre-open focus"
    );
}

#[test]
fn enter_executes_the_active_command_once_and_repeated_keys_are_ignored() {
    let (mut runtime, controller) = mount_palette(CommandPaletteOptions::default());
    runtime.click_label("Open palette").expect("open");
    let input = input_id(&runtime);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Enter,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            true,
        ))
        .expect("repeated enter");
    assert!(selects().is_empty(), "a repeated Enter does not execute");
    assert!(controller.is_open());

    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Enter,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("enter");
    assert_eq!(selects(), vec![String::from("open-file")]);
    assert!(!controller.is_open());
}

#[test]
fn navigation_moves_active_while_selection_waits_for_execution() {
    let (mut runtime, _controller) = mount_palette(CommandPaletteOptions::default());
    runtime.click_label("Open palette").expect("open");
    let input = input_id(&runtime);
    let open = row_id(&runtime, "Open file");
    let close = row_id(&runtime, "Close file");
    assert_eq!(state(&runtime, open, SnapshotState::Selected), Some(false));

    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::ArrowDown,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("move down");
    assert_eq!(
        state(&runtime, close, SnapshotState::Highlighted),
        Some(true)
    );
    assert_eq!(
        state(&runtime, open, SnapshotState::Highlighted),
        Some(false)
    );
    assert_eq!(
        state(&runtime, open, SnapshotState::Selected),
        Some(false),
        "navigation does not commit a selection"
    );

    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Enter,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("execute");
    assert_eq!(selects(), vec![String::from("close-file")]);

    runtime.click_label("Open palette").expect("reopen");
    let snapshot = runtime.presentation().expect("snapshot");
    let close = snapshot
        .elements()
        .find(|element| element.label() == Some("Close file"))
        .expect("close row");
    let open = snapshot
        .elements()
        .find(|element| element.label() == Some("Open file"))
        .expect("open row");
    assert_eq!(
        close.semantics().state(SnapshotState::Selected),
        Some(true),
        "the executed command stays selected for the next open"
    );
    assert_eq!(open.semantics().state(SnapshotState::Selected), Some(false));
    let input = snapshot
        .elements()
        .find(|element| element.tag() == "text-input" && element.label() == Some("Commands search"))
        .expect("input");
    assert_eq!(
        input
            .semantics()
            .relations()
            .and_then(|relations| relations.active_descendant()),
        Some(close.id()),
        "the selected command is the initial active result"
    );
}

#[test]
fn disabled_commands_are_never_active_or_executed() {
    let (mut runtime, controller) = mount_palette(CommandPaletteOptions::default());
    runtime.click_label("Open palette").expect("open");
    let input = input_id(&runtime);
    runtime
        .type_text_node(input, "history")
        .expect("filter to the disabled command");
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .elements()
            .any(|element| element.label() == Some("Clear history"))
    );
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .elements()
            .all(|element| element.label() != Some("Open file")),
        "the query filters the other rows out"
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let input_element = snapshot.node(input).expect("input");
    assert_eq!(
        input_element
            .semantics()
            .relations()
            .and_then(|relations| relations.active_descendant()),
        None,
        "an all-disabled result has no active descendant"
    );
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Enter,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("enter");
    assert!(selects().is_empty());
    assert!(controller.is_open(), "the palette stays open");

    let clear = row_id(&runtime, "Clear history");
    runtime
        .change_node_with_subject(clear, true, ChangeSubject::Selected)
        .expect("accessibility selection");
    assert!(selects().is_empty(), "a disabled command never executes");
}

#[test]
fn ime_composition_filters_only_after_the_commit() {
    let (mut runtime, _controller) = mount_palette(CommandPaletteOptions::default());
    runtime.click_label("Open palette").expect("open");
    let input = input_id(&runtime);
    runtime.focus_node(input).expect("focus");
    runtime
        .compose_start_node(input)
        .expect("start composition");
    runtime
        .compose_update_node(input, "fi")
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
            .any(|element| element.label() == Some("Rebuild project")),
        "preedit does not filter"
    );
    assert!(QUERIES.with(|log| log.borrow().is_empty()));

    runtime
        .compose_commit_node(input, "file")
        .expect("commit the candidate");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(input).expect("input").text_value(),
        Some("file")
    );
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("Open file"))
            && snapshot
                .elements()
                .all(|element| element.label() != Some("Rebuild project")),
        "the committed text filters"
    );
    assert_eq!(
        QUERIES.with(|log| log.borrow().clone()),
        vec![String::from("file")]
    );
}

#[test]
fn a_controlled_query_filters_only_on_the_committed_value() {
    #[component(root = ::zenui_runtime)]
    fn ControlledQueryProbe(accept: bool) -> MountResult<MountPlan> {
        reset_log();
        let query = signal(String::new());
        let write = query;
        let controller = CommandPaletteController::new(
            CommandPaletteOptions::default()
                .open(true)
                .query(query)
                .on_query_change(move |next: String| {
                    record_query(next.clone());
                    if accept {
                        write.set(next);
                    }
                })
                .on_select(record_select)
                .on_open_change(record_open),
        )?;
        view! {
            root = ::zenui_runtime;
            <view>
                <CommandPalette label="Commands" commands={entries()} controller={controller} />
            </view>
        }
    }

    for accept in [true, false] {
        let mut runtime = Runtime::new();
        runtime
            .mount(
                move || view! { root = ::zenui_runtime; <ControlledQueryProbe accept={accept} /> },
            )
            .expect("mount");
        let input = input_id(&runtime);
        runtime
            .type_text_node(input, "file")
            .expect("type the query");
        assert_eq!(
            QUERIES.with(|log| log.borrow().clone()),
            vec![String::from("file")]
        );
        let snapshot = runtime.presentation().expect("snapshot");
        let filtered = snapshot
            .elements()
            .all(|element| element.label() != Some("Rebuild project"));
        assert_eq!(
            filtered, accept,
            "only the committed query value filters the results"
        );
        assert!(
            snapshot
                .elements()
                .any(|element| element.label() == Some("Open file")),
            "matching rows stay visible"
        );
    }
}

#[test]
fn dismiss_options_gate_escape_and_outside_press() {
    let (mut runtime, controller) = mount_palette(
        CommandPaletteOptions::default()
            .escape_dismiss(false)
            .outside_press_dismiss(false),
    );
    runtime.click_label("Open palette").expect("open");
    let input = input_id(&runtime);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Escape,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("escape");
    assert!(controller.is_open(), "escape dismissal is disabled");
    assert_eq!(overlay_open(&runtime), Some(true));

    controller.outside_press();
    assert!(controller.is_open(), "outside press dismissal is disabled");
    assert_eq!(overlay_open(&runtime), Some(true));
}

#[test]
fn a_controlled_open_converges_only_after_the_parent_writes_the_signal() {
    #[component(root = ::zenui_runtime)]
    fn ControlledOpenProbe(accept: bool) -> MountResult<MountPlan> {
        reset_log();
        let open = signal(false);
        let write = open;
        let controller = CommandPaletteController::new(
            CommandPaletteOptions::default()
                .open(open)
                .on_open_change(move |next: bool, details| {
                    record_open(next, details);
                    if accept {
                        write.set(next);
                    }
                })
                .on_select(record_select),
        )?;
        let request = controller.clone();
        view! {
            root = ::zenui_runtime;
            <view>
                <button aria:label="Open palette" on:click={move |_| request.open()}>"Open"</button>
                <CommandPalette label="Commands" commands={entries()} controller={controller} />
            </view>
        }
    }

    for accept in [true, false] {
        let mut runtime = Runtime::new();
        runtime
            .mount(
                move || view! { root = ::zenui_runtime; <ControlledOpenProbe accept={accept} /> },
            )
            .expect("mount");
        runtime.click_label("Open palette").expect("request open");
        assert_eq!(opens(), vec![true], "the user intent is reported once");
        assert_eq!(
            overlay_open(&runtime),
            Some(accept),
            "the palette opens only after the parent accepts the proposal"
        );
    }
}

#[test]
fn executing_an_item_closes_with_an_item_press_reason() {
    // 执行一项之后关闭：原因是被选中的那一项，不是程序化调用。
    crate::test_seam::take();
    let (mut runtime, _controller) = mount_palette(CommandPaletteOptions::default());
    runtime.click_label("Open palette").expect("open");
    crate::test_seam::take();
    let input = input_id(&runtime);
    runtime
        .dispatch_intent(Intent::keydown_with(
            input,
            Key::Enter,
            zenui_runtime::Code::Other(0),
            zenui_runtime::Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("enter executes the active command");
    assert_eq!(selects(), vec![String::from("open-file")]);
    assert!(
        crate::test_seam::saw_closed(ChangeReason::ItemPress),
        "closing after executing an item must report `item-press`"
    );
}

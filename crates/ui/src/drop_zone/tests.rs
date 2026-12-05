//! 拖放区域的内部契约：分区、顺序、禁用、状态与悬停样式。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use zenui_macro::view;
use zenui_presentation::SnapshotAttr;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature types"
)]
use zenui_runtime::{MountPlan, MountResult, Runtime, Signal, WindowCtx, WindowSpec, signal};
use zenui_style::vocabulary::Role;
use zenui_style::{Condition, Property};

use super::*;

type Reports = Rc<RefCell<Vec<DropZoneReport>>>;

struct Mounted {
    runtime: Runtime,
    window: WindowCtx,
    controller: DropZoneController,
    reports: Reports,
}

fn mount(options: DropZoneOptions) -> Mounted {
    let reports: Reports = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&reports);
    let options =
        options.on_drop(move |report: &DropZoneReport| log.borrow_mut().push(report.clone()));
    let slot: Rc<RefCell<Option<DropZoneController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            let options = options.clone();
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let controller = DropZoneController::new(options.clone())?;
                controller
                    .bind(window)
                    .map_err(|_| zenui_runtime::MountError::Component("DropZone"))?;
                *capture.borrow_mut() = Some(controller.clone());
                view! {
                    root = ::zenui_runtime;
                    <DropZone
                        label="Drop notes"
                        description="Text and Markdown files."
                        controller={controller}
                    />
                }
            })?;
            Ok(())
        })
        .expect("declare the drop zone window");
    let window = runtime.show("main").expect("show the drop zone window");
    let controller = slot.borrow_mut().take().expect("controller");
    Mounted {
        runtime,
        window,
        controller,
        reports,
    }
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(name)
}

#[test]
fn extensions_match_case_insensitively_and_directories_are_rejected() {
    let accept = DropZoneAccept::extensions([".TXT", " .md "]);
    assert_eq!(accept.extensions_list(), ["TXT", "md"]);
    assert!(accept.accepts(&path("a.txt")));
    assert!(accept.accepts(&path("a.TXT")));
    assert!(accept.accepts(&path("a.Md")));
    assert!(!accept.accepts(&path("a.png")));
    assert!(!accept.accepts(&path("no-extension")));
    assert!(!accept.accepts(&path("folder")));
    assert!(DropZoneAccept::any().accepts(&path("folder")));
    let empty = DropZoneAccept::extensions([".", "  "]);
    assert!(empty.extensions_list().is_empty());
    assert!(
        !empty.accepts(&path("a.txt")),
        "an empty filter matches nothing"
    );
}

#[test]
fn the_report_preserves_source_order_and_duplicates_on_both_sides() {
    let accept = DropZoneAccept::extensions(["txt"]);
    let report = DropZoneReport::partition(
        &[
            path("b.png"),
            path("a.txt"),
            path("a.txt"),
            path("c.md"),
            path("b.png"),
        ],
        &accept,
    );
    assert_eq!(report.accepted(), [path("a.txt"), path("a.txt")]);
    assert_eq!(
        report.rejected(),
        [path("b.png"), path("c.md"), path("b.png")]
    );
    assert_eq!(report.message(), "Accepted 2 files; rejected 3 files.");
}

#[test]
fn a_bound_zone_applies_the_policy_and_publishes_the_status_region() {
    let mut mounted = mount(DropZoneOptions::new().accept_extensions(["txt", "md"]));
    mounted
        .runtime
        .drop_files(
            mounted.window,
            vec![
                path("C:/notes/一.txt"),
                path("C:/notes/image.png"),
                path("C:/notes/b.md"),
                path("C:/notes/b.md"),
            ],
        )
        .expect("deliver the drop");
    let report = mounted.controller.last_report().expect("a report");
    assert_eq!(
        report.accepted(),
        [
            path("C:/notes/一.txt"),
            path("C:/notes/b.md"),
            path("C:/notes/b.md")
        ],
        "the accepted side keeps order, Unicode and duplicates"
    );
    assert_eq!(report.rejected(), [path("C:/notes/image.png")]);
    assert_eq!(
        mounted.reports.borrow().as_slice(),
        std::slice::from_ref(&report)
    );
    assert_eq!(
        mounted.controller.message(),
        "Accepted 3 files; rejected 1 file."
    );
    assert!(
        mounted
            .runtime
            .texts()
            .iter()
            .any(|text| text == "Accepted 3 files; rejected 1 file.")
    );
    let snapshot = mounted
        .runtime
        .presentation_of(mounted.window)
        .expect("snapshot");
    let group = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Group))
        .expect("group");
    assert_eq!(group.label(), Some("Drop notes"));
    assert!(
        snapshot
            .elements()
            .any(|element| element.semantics().role() == Some(Role::Status)),
        "the drop result is a status region"
    );
    let described = group
        .semantics()
        .relations()
        .and_then(|relations| relations.described_by())
        .expect("described-by target");
    assert_eq!(
        snapshot.node(described).expect("description").text(),
        "Text and Markdown files."
    );
}

#[test]
fn a_disabled_zone_ignores_the_drop_entirely() {
    let mut mounted = mount(DropZoneOptions::new().disabled(true));
    mounted
        .runtime
        .drop_files(mounted.window, vec![path("a.txt")])
        .expect("the window handler still runs");
    assert!(mounted.controller.last_report().is_none());
    assert!(mounted.reports.borrow().is_empty());
    assert!(mounted.controller.message().is_empty());
    assert!(
        !mounted
            .runtime
            .texts()
            .iter()
            .any(|text| text.contains("Accepted") || text.contains("Rejected"))
    );
    let snapshot = mounted
        .runtime
        .presentation_of(mounted.window)
        .expect("snapshot");
    let group = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Group))
        .expect("group");
    assert_eq!(
        group.attr("disabled").and_then(SnapshotAttr::as_bool),
        Some(true)
    );
}

#[test]
fn an_all_rejected_drop_still_reports_once_to_the_application() {
    let mut mounted = mount(DropZoneOptions::new().accept_extensions(["txt"]));
    mounted
        .runtime
        .drop_files(mounted.window, vec![path("a.png"), path("b.jpg")])
        .expect("deliver the drop");
    assert_eq!(mounted.reports.borrow().len(), 1);
    assert!(mounted.reports.borrow()[0].accepted().is_empty());
    assert_eq!(
        mounted.reports.borrow()[0].rejected(),
        [path("a.png"), path("b.jpg")]
    );
    assert_eq!(mounted.controller.message(), "Rejected 2 files.");
}

#[test]
fn the_root_styles_carry_hover_and_drag_over_conditions() {
    let styles = super::render::root_styles();
    for condition in [Condition::HOVER, Condition::DRAG_OVER] {
        assert!(
            styles.iter().any(|declaration| {
                declaration.condition() == condition
                    && declaration.property() == Property::Background
            }),
            "the zone paints a {condition:?} background"
        );
    }
    assert!(styles.iter().any(|declaration| {
        declaration.condition() == Condition::DRAG_OVER
            && declaration.property() == Property::BorderColor
    }));
}

#[test]
fn a_dynamic_disabled_flag_gates_a_later_drop() {
    let reports: Reports = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&reports);
    let slot: Rc<RefCell<Option<DropZoneController>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            let log = Rc::clone(&log);
            let capture = Rc::clone(&capture);
            catalog.window(WindowSpec::new("main").primary(), move |window| {
                let disabled: Signal<bool> = signal(false);
                let drop_log = Rc::clone(&log);
                let controller =
                    DropZoneController::new(DropZoneOptions::new().disabled(disabled).on_drop(
                        move |report: &DropZoneReport| {
                            drop_log.borrow_mut().push(report.clone());
                        },
                    ))?;
                controller
                    .bind(window)
                    .map_err(|_| zenui_runtime::MountError::Component("DropZone"))?;
                *capture.borrow_mut() = Some(controller.clone());
                view! {
                    root = ::zenui_runtime;
                    <view>
                        <button
                            label="Disable"
                            on:click={move || disabled.set(true)}
                        >"Disable"</button>
                        <DropZone
                            label="Drop notes"
                            description="Text and Markdown files."
                            controller={controller}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the drop zone window");
    let window = runtime.show("main").expect("show the drop zone window");
    runtime
        .drop_files(window, vec![path("a.txt")])
        .expect("first drop");
    assert_eq!(reports.borrow().len(), 1);
    runtime.click_label("Disable").expect("disable the zone");
    runtime
        .drop_files(window, vec![path("b.txt")])
        .expect("second drop reaches the window handler");
    assert_eq!(
        reports.borrow().len(),
        1,
        "the dynamically disabled zone ignores the drop"
    );
}

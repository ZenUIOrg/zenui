//! `Breadcrumb` 的链接焦点、当前页文本、RTL 分隔符与显式折叠。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotElement};
use zenui::ui::{Breadcrumb, BreadcrumbItem, BreadcrumbOptions};

use super::support::{by_role, click_pointer, label_id, mirrors_rtl, snapshot};

fn counting_items() -> (Vec<BreadcrumbItem>, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let home = Rc::new(Cell::new(0_u32));
    let projects = Rc::new(Cell::new(0_u32));
    let items = vec![
        BreadcrumbItem::link("Home", {
            let home = Rc::clone(&home);
            move || home.set(home.get() + 1)
        }),
        BreadcrumbItem::link("Projects", {
            let projects = Rc::clone(&projects);
            move || projects.set(projects.get() + 1)
        }),
        BreadcrumbItem::current("Gallery"),
    ];
    (items, home, projects)
}

fn mount(items: Vec<BreadcrumbItem>, options: BreadcrumbOptions) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Breadcrumb label="Breadcrumb" items={items.clone()} options={options.clone()} />
            }
        })
        .expect("mount");
    runtime
}

fn text_element<'a>(presenting: &'a PresentationSnapshot, text: &str) -> &'a SnapshotElement {
    presenting
        .elements()
        .find(|element| element.text() == text)
        .unwrap_or_else(|| panic!("text element `{text}`"))
}

#[test]
fn links_are_the_only_focus_stops_and_the_current_page_is_text() {
    let (items, home, projects) = counting_items();
    let mut runtime = mount(items, BreadcrumbOptions::default());
    let presenting = snapshot(&runtime);
    let root = presenting
        .find_label("Breadcrumb")
        .expect("breadcrumb group");
    assert_eq!(root.semantics().role(), Some(Role::Group));

    let links = by_role(&presenting, Role::Link);
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].label(), Some("Home"));
    assert_eq!(links[1].label(), Some("Projects"));
    assert!(links.iter().all(|link| link.semantics().focusable()));

    let current = text_element(&presenting, "Gallery");
    assert_eq!(current.semantics().role(), None);
    assert!(!current.semantics().focusable());

    let separators: Vec<_> = presenting
        .elements()
        .filter(|element| element.tag() == "icon")
        .collect();
    assert_eq!(separators.len(), 2);
    assert!(
        separators.iter().all(|icon| mirrors_rtl(icon)),
        "the chevron follows the reading direction"
    );
    assert!(
        separators.iter().all(|icon| icon.label().is_none()),
        "separators are decorative"
    );

    runtime.focus_next().expect("focus first link");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Home"))
    );
    runtime.focus_next().expect("focus second link");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Projects")),
        "the current page and separators are skipped"
    );
    runtime.focus_next().expect("leave the breadcrumb");
    assert!(
        runtime
            .focused()
            .is_none_or(|focus| focus.label.as_deref() != Some("Gallery")),
        "the current page never takes focus"
    );

    let home_node = label_id(&runtime, "Home");
    click_pointer(&mut runtime, home_node, 0);
    assert_eq!(home.get(), 1);
    let projects_node = label_id(&runtime, "Projects");
    click_pointer(&mut runtime, projects_node, 200);
    assert_eq!(projects.get(), 1);
}

#[test]
fn an_explicit_limit_collapses_the_middle_without_mounting_hidden_links() {
    let items = vec![
        BreadcrumbItem::link("One", || {}),
        BreadcrumbItem::link("Two", || {}),
        BreadcrumbItem::link("Three", || {}),
        BreadcrumbItem::link("Four", || {}),
        BreadcrumbItem::link("Five", || {}),
        BreadcrumbItem::current("Current"),
    ];
    let runtime = mount(items, BreadcrumbOptions::new().max_items(3));
    let presenting = snapshot(&runtime);
    let links = by_role(&presenting, Role::Link);
    assert_eq!(
        links
            .iter()
            .map(|link| link.label().unwrap())
            .collect::<Vec<_>>(),
        vec!["One", "Five"],
        "the head and the last max_items - 1 items stay"
    );
    assert!(
        presenting
            .find_label("Collapsed breadcrumb items")
            .is_some(),
        "the ellipsis carries an accessible name"
    );
    for hidden in ["Two", "Three", "Four"] {
        assert!(
            presenting.find_label(hidden).is_none(),
            "{hidden} is not mounted"
        );
    }
    assert!(!text_element(&presenting, "Current").semantics().focusable());
}

#[test]
fn a_short_trail_never_collapses() {
    let (items, _home, _projects) = counting_items();
    let runtime = mount(items, BreadcrumbOptions::new().max_items(3));
    let presenting = snapshot(&runtime);
    assert_eq!(by_role(&presenting, Role::Link).len(), 2);
    assert!(
        presenting
            .find_label("Collapsed breadcrumb items")
            .is_none()
    );
}

#[test]
fn invalid_trails_and_limits_are_rejected_at_mount() {
    let cases = [
        Vec::new(),
        vec![BreadcrumbItem::link("Home", || {})],
        vec![
            BreadcrumbItem::current("Gallery"),
            BreadcrumbItem::link("Later", || {}),
        ],
        vec![
            BreadcrumbItem::link("Home", || {}),
            BreadcrumbItem::current("Gallery"),
            BreadcrumbItem::current("Again"),
        ],
        vec![
            BreadcrumbItem::link("  ", || {}),
            BreadcrumbItem::current("Gallery"),
        ],
    ];
    for items in cases {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(move || {
                view! {
                    <Breadcrumb
                        label="Breadcrumb"
                        items={items.clone()}
                        options={BreadcrumbOptions::default()}
                    />
                }
            })
            .expect_err("invalid breadcrumb trail");
        assert!(
            matches!(error, MountError::Component("Breadcrumb")),
            "{error:?}"
        );
    }

    for options in [
        BreadcrumbOptions::new().max_items(1),
        BreadcrumbOptions::new().max_items(3).overflow_label("  "),
    ] {
        let (items, _home, _projects) = counting_items();
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(move || {
                view! {
                    <Breadcrumb label="Breadcrumb" items={items.clone()} options={options.clone()} />
                }
            })
            .expect_err("invalid options");
        assert!(
            matches!(error, MountError::Component("Breadcrumb")),
            "{error:?}"
        );
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Breadcrumb
                    label="  "
                    items={vec![BreadcrumbItem::current("Gallery")]}
                    options={BreadcrumbOptions::default()}
                />
            }
        })
        .expect_err("blank group name");
    assert!(
        matches!(error, MountError::Component("Breadcrumb")),
        "{error:?}"
    );
}

#[test]
fn wrapping_is_the_default_and_can_be_turned_off_explicitly() {
    let (items, _home, _projects) = counting_items();
    let runtime = mount(items, BreadcrumbOptions::default());
    let presenting = snapshot(&runtime);
    let root = presenting.find_label("Breadcrumb").expect("group");
    assert!(declares(root, zenui::style::Property::FlexWrap));

    let (items, _home, _projects) = counting_items();
    let runtime = mount(items, BreadcrumbOptions::new().wrap(false));
    let presenting = snapshot(&runtime);
    let root = presenting.find_label("Breadcrumb").expect("group");
    assert!(!declares(root, zenui::style::Property::FlexWrap));
}

fn declares(element: &SnapshotElement, property: zenui::style::Property) -> bool {
    element
        .styles()
        .iter()
        .any(|declaration| declaration.property() == property)
}

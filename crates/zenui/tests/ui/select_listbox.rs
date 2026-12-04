//! listbox 与 select 组件经 facade 公共路径挂载的结构与语义。

use zenui::prelude::*;
use zenui::ui::listbox::{
    ListEntry, ListGroup, ListOption, ListSelection, ListSelectionChange, Listbox, ListboxOptions,
};
use zenui::ui::select::{Select, SelectHandle, SelectOptions};

fn entries() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("alpha", "Alpha")),
        ListEntry::option(ListOption::new("beta", "Beta").disabled(true)),
        ListEntry::option(ListOption::new("gamma", "Gamma")),
        ListEntry::separator(),
        ListEntry::group(ListGroup::new(
            "CJK",
            [
                ListOption::new("xin", "新建"),
                ListOption::new("kai", "开始"),
            ],
        )),
        ListEntry::option(ListOption::new("delta", "Delta")),
    ]
}

#[test]
fn a_listbox_mounts_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Listbox
                    items={entries()}
                    selected={ListSelection::single("gamma")}
                    label="Items"
                    options={ListboxOptions::new().multiple(true)}
                    on_change={|_keys: Vec<String>| {}}
                />
            }
        })
        .expect("mount the listbox");

    let snapshot = runtime.presentation().expect("snapshot");
    let list = snapshot
        .elements()
        .find(|element| element.label() == Some("Items"))
        .expect("the named list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(true)
    );

    let gamma = snapshot
        .elements()
        .find(|element| element.label() == Some("Gamma"))
        .expect("an option");
    assert_eq!(gamma.semantics().role(), Some(Role::ListItem));
    assert_eq!(gamma.semantics().state(SnapshotState::Selected), Some(true));
    let alpha = snapshot
        .elements()
        .find(|element| element.label() == Some("Alpha"))
        .expect("an option");
    assert_eq!(
        alpha.semantics().state(SnapshotState::Selected),
        Some(false)
    );
    let beta = snapshot
        .elements()
        .find(|element| element.label() == Some("Beta"))
        .expect("a disabled option");
    assert!(beta.disabled());
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("新建")),
        "an option with CJK text mounts"
    );
}

#[test]
fn a_select_mounts_with_combobox_list_and_value_semantics() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Select
                    items={entries()}
                    selected={ListSelection::single("gamma")}
                    label="Choice"
                    on_change={|_keys: Vec<String>| {}}
                    options={SelectOptions::new()}
                    handle={SelectHandle::new()}
                />
            }
        })
        .expect("mount the select");

    let snapshot = runtime.presentation().expect("snapshot");
    let trigger = snapshot
        .elements()
        .find(|element| element.label() == Some("Choice"))
        .expect("the combobox trigger");
    assert_eq!(trigger.semantics().role(), Some(Role::Combobox));
    assert_eq!(
        trigger.semantics().state(SnapshotState::Expanded),
        Some(false)
    );
    assert_eq!(
        trigger.attr("value").and_then(|value| value.as_text()),
        Some("Gamma")
    );

    let list = snapshot
        .elements()
        .find(|element| element.label() == Some("Choice options"))
        .expect("the popup list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(false)
    );
    assert_eq!(
        trigger
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(list.id()),
        "the combobox controls the popup list"
    );
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the popup overlay");
    assert_eq!(
        overlay.attr("open").and_then(|open| open.as_bool()),
        Some(false)
    );
    assert_eq!(
        overlay
            .semantics()
            .relations()
            .and_then(|relations| relations.anchor()),
        Some(trigger.id()),
        "the popup is anchored to the trigger"
    );
    let item = snapshot
        .elements()
        .find(|element| element.label() == Some("Gamma"))
        .expect("a selected list item");
    assert_eq!(item.semantics().state(SnapshotState::Selected), Some(true));
}

#[test]
fn the_component_types_are_reachable_from_the_facade_root() {
    // 类型与回调别名在 `zenui::ui` 根上也可达，模块路径不是唯一入口。
    fn assert_root_aliases(_: Option<zenui::ui::ListSelection>) {}
    assert_root_aliases(None::<ListSelection>);
    let _: Option<ListSelectionChange> = None;
    let _: Option<zenui::ui::SelectOptions> = None;
}

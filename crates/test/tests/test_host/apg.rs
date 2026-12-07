//! APG pattern 校验与输入观测在公共测试宿主上的行为。
//!
//! 组件面的正面覆盖在 `zenui-conformance` 的组件目录里；这里固定校验器
//! 自身：它能抓出缺失的契约、失败信息按部件槽位定位，以及 framework-free
//! mount、按键序列、`settled` 与 `announced` 观测。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::vocabulary::{DataKey, Role};
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{
    Checkbox, ListEntry, ListOption, ListSelection, Listbox, ListboxOptions, TabEntry, Tabs,
    TabsOptions, TabsSelection, ToggleControlConfig,
};
use zenui::view::{
    ClassList, PartContext, PartRenderer, data_attr, on_focus, on_keydown, semantic_role,
    styled_element,
};
use zenui_test::apg::{self, Pattern, PatternError};
use zenui_test::{LiveRegion, TestApp, TestError};

fn rules(error: PatternError) -> Vec<String> {
    let PatternError::Problems(report) = error else {
        panic!("expected pattern problems, got {error}");
    };
    report
        .problems
        .into_iter()
        .map(|problem| problem.rule)
        .collect()
}

#[test]
fn a_checkbox_without_a_name_or_state_fails_the_checkbox_pattern() {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <view
                role="checkbox"
                on:focus={|_: &mut FocusEvent| {}}
                on:keydown={|_: &mut KeyEvent| {}}
            />
        }
    })
    .expect("mount");
    let mut view = app.root();
    let found = rules(
        apg::check_pattern(&mut view, Pattern::Checkbox).expect_err("the checkbox is incomplete"),
    );

    assert!(
        found
            .iter()
            .any(|rule| rule.contains("has no accessible name")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|rule| rule.contains("has no checked state")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|rule| rule.contains("Space should change checked")),
        "{found:?}"
    );
}

#[test]
fn a_listbox_with_two_tab_stops_and_no_arrow_navigation_fails() {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <view role="list" aria:label="Items">
                <view
                    role="listitem"
                    aria:label="Alpha"
                    selected={false}
                    tab-index={true}
                    on:focus={|_: &mut FocusEvent| {}}
                    on:keydown={|_: &mut KeyEvent| {}}
                />
                <view
                    role="listitem"
                    aria:label="Beta"
                    selected={false}
                    tab-index={true}
                    on:focus={|_: &mut FocusEvent| {}}
                    on:keydown={|_: &mut KeyEvent| {}}
                />
            </view>
        }
    })
    .expect("mount");
    let mut view = app.root();
    let found = rules(
        apg::check_pattern(&mut view, Pattern::Listbox).expect_err("the listbox is incomplete"),
    );

    assert!(
        found.iter().any(|rule| rule.contains("has 2 tab stops")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|rule| rule.contains("ArrowDown should move focus to the next option")),
        "{found:?}"
    );
}

#[test]
fn an_open_popup_menu_without_focus_inside_fails_the_menu_pattern() {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <overlay open={true}>
                <view role="menu" aria:label="Actions">
                    <view
                        role="menuitem"
                        aria:label="New"
                        tab-index={false}
                        on:focus={|_: &mut FocusEvent| {}}
                        on:keydown={|_: &mut KeyEvent| {}}
                    />
                </view>
            </overlay>
        }
    })
    .expect("mount");
    let mut view = app.root();
    let found =
        rules(apg::check_pattern(&mut view, Pattern::Menu).expect_err("the menu never took focus"));

    assert!(
        found
            .iter()
            .any(|rule| rule.contains("is open, but focus is on nothing")),
        "{found:?}"
    );
}

/// 只交出 `PartContext` 的部件：槽位与角色由部件给，元素由调用方渲染。
#[component]
fn NamelessCheckbox(render: PartRenderer) -> MountResult<MountPlan> {
    let part = PartContext::new()
        .attr(data_attr(DataKey::Slot, "nameless-checkbox"))
        .attr(semantic_role(Role::Checkbox));
    render.render(part)
}

#[test]
fn a_part_is_mounted_without_a_framework_and_reported_by_its_slot() {
    let mut app = TestApp::new();
    app.mount_part(
        |render| NamelessCheckbox::builder().render(render).mount(),
        |part: PartContext| {
            let node = styled_element(
                "view",
                vec![
                    on_focus(|_: &mut FocusEvent| {}),
                    on_keydown(|_: &mut KeyEvent| {}),
                ],
                ClassList::from_vec(Vec::new()),
                Vec::new(),
                Vec::new(),
            );
            Ok(MountPlan::new(vec![part.apply_to(node)?]))
        },
    )
    .expect("mount the part");
    let mut view = app.root();
    let error = apg::check_patterns(&mut view).expect_err("the part's element has no name");

    assert!(
        error
            .to_string()
            .contains("part \"nameless-checkbox\" (view[role=checkbox] at 0)"),
        "{error}"
    );
}

#[test]
fn the_public_checkbox_listbox_and_tabs_satisfy_their_patterns() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <Checkbox
                        checked={false}
                        label="Select all"
                        config={ToggleControlConfig::default()}
                        on_change={|_: bool, _: ChangeDetails| {}}
                    />
                    <Listbox
                        items={vec![
                            ListEntry::option(ListOption::new("alpha", "Alpha")),
                            ListEntry::option(ListOption::new("gamma", "Gamma")),
                        ]}
                        selected={ListSelection::single("alpha")}
                        label="Items"
                        options={ListboxOptions::new()}
                        on_change={|_: Vec<String>, _: ChangeDetails| {}}
                    />
                    <Tabs
                        tabs={vec![
                            TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                view! { <text>"alpha body"</text> }
                            }),
                            TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                view! { <text>"beta body"</text> }
                            }),
                        ]}
                        selected={TabsSelection::from(0usize)}
                        on_change={|_: usize, _: ChangeDetails| {}}
                        options={TabsOptions::default()}
                    />
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut view = app.window(window).expect("view");
    let roots = apg::check_patterns(&mut view).expect("every root satisfies its pattern");

    let patterns: Vec<Pattern> = roots.iter().map(|root| root.pattern).collect();
    assert!(patterns.contains(&Pattern::Checkbox), "{patterns:?}");
    assert!(patterns.contains(&Pattern::Listbox), "{patterns:?}");
    assert!(patterns.contains(&Pattern::Tabs), "{patterns:?}");
}

#[component]
fn Announcer() -> MountResult<MountPlan> {
    let message = signal(String::from("ready"));
    view! {
        <view>
            <button aria:label="Save" on:click={move || message.set("saved".to_owned())}>
                "Save"
            </button>
            <view role="status" aria:label="Status">{message}</view>
        </view>
    }
}

#[test]
fn key_sequences_settle_and_announce_what_a_screen_reader_reads() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary(),
            |_| view! { <Announcer /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    app.record_interactions();
    {
        let mut view = app.window(window).expect("view");
        view.keys(&["Tab", "Enter"])
            .expect("tab into the button and activate it");
    }

    let settled = app.settled();
    assert_eq!(settled.len(), 2, "{settled:?}");
    assert_eq!(settled[0].input, "key Tab");
    assert_eq!(settled[1].input, "key Enter");
    assert!(settled[1].changed, "{settled:?}");
    let announced = app.announced();
    assert_eq!(
        announced
            .last()
            .map(|entry| (entry.politeness, entry.text.as_str())),
        Some((LiveRegion::Polite, "saved")),
        "{announced:?}"
    );
}

#[test]
fn an_unknown_key_name_is_rejected_before_any_input() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary(),
            |_| view! { <Announcer /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut view = app.window(window).expect("view");

    assert_eq!(
        view.keys(&["Nope"]).expect_err("`Nope` is not a key"),
        TestError::UnknownKey("Nope".to_owned())
    );
}

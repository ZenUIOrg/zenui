//! APG pattern 校验与输入观测在公共测试宿主上的行为。
//!
//! 组件面的正面覆盖在 `zenui-conformance` 的组件目录里；这里固定校验器
//! 自身：它能抓出缺失的契约、失败信息按部件槽位定位，以及 framework-free
//! mount、按键序列、`settled` 与 `announced` 观测。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::Modifiers;
use zenui::prelude::*;
use zenui::presentation::{SnapshotAttr, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{
    Checkbox, ListEntry, ListOption, ListSelection, Listbox, ListboxOptions, TabEntry, Tabs,
    TabsOptions, TabsSelection, ToggleControlConfig,
};
use zenui::view::Key;
use zenui::view::{PartContext, PartRenderer, attr, element, on_focus, on_keydown, semantic_role};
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
        .attr(attr("data-slot", "nameless-checkbox"))
        .attr(semantic_role(Role::Checkbox));
    render.render(part)
}

#[test]
fn a_part_is_mounted_without_a_framework_and_reported_by_its_slot() {
    let mut app = TestApp::new();
    app.mount_part(
        |render| NamelessCheckbox::builder().render(render).mount(),
        |part: PartContext| {
            let node = element(
                "view",
                vec![
                    on_focus(|_: &mut FocusEvent| {}),
                    on_keydown(|_: &mut KeyEvent| {}),
                ],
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

#[test]
fn automatic_tabs_real_pointer_click_emits_once_when_canceled_or_controlled() {
    let tab_center = |win: &mut zenui_test::TestWindow<'_>, label: &str| {
        let snapshot = win.snapshot().expect("snapshot");
        let id = snapshot.find_label(label).expect("tab node").id();
        let rect = win.scene().expect("scene").node(id).expect("rect").rect();
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };

    // 1. 非受控自动激活 Tabs + `details.cancel()`：一次真实鼠标点击只发一次 `ItemPress`，
    //    不得先发 `FocusIn` 再发 `ItemPress`；焦点与 roving tab stop 保持同步在被点击的 tab 上。
    let canceled_events: Rc<RefCell<Vec<(usize, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut app = TestApp::new();
    app.declare_windows({
        let events = Rc::clone(&canceled_events);
        move |catalog| {
            let events = Rc::clone(&events);
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let recorded = Rc::clone(&events);
                view! {
                    <view class="w-full h-full">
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
                            on_change={move |index: usize, details: ChangeDetails| {
                                recorded
                                    .borrow_mut()
                                    .push((index, details.reason(), details.source()));
                                details.cancel();
                            }}
                            options={TabsOptions::default()}
                        />
                    </view>
                }
            })?;
            Ok(())
        }
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (beta_x, beta_y) = tab_center(&mut win, "Beta");
    win.click_at(beta_x, beta_y).expect("click beta tab");
    assert_eq!(
        *canceled_events.borrow(),
        vec![(1, ChangeReason::ItemPress, ChangeSource::Mouse)],
        "real pointer click on canceled automatic Tabs must emit ItemPress exactly once"
    );
    let snapshot = win.snapshot().expect("snapshot");
    let alpha = snapshot.find_label("Alpha").expect("alpha tab");
    let beta = snapshot.find_label("Beta").expect("beta tab");
    assert_eq!(alpha.semantics().state(SnapshotState::Selected), Some(true));
    assert_eq!(beta.semantics().state(SnapshotState::Selected), Some(false));
    assert_eq!(snapshot.focus(), Some(beta.id()));
    assert_eq!(
        beta.attr("tab-index").and_then(SnapshotAttr::as_bool),
        Some(true),
        "roving tab stop must stay aligned with actual focus on canceled pointer click"
    );

    // 2. 受控自动激活 Tabs（父级忽略提案）：一次真实鼠标点击同样只发一次 `ItemPress`。
    let controlled_events: Rc<RefCell<Vec<(usize, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut controlled_app = TestApp::new();
    controlled_app
        .declare_windows({
            let events = Rc::clone(&controlled_events);
            move |catalog| {
                let events = Rc::clone(&events);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let selected_sig = signal(Some(0usize));
                    let recorded = Rc::clone(&events);
                    view! {
                        <view class="w-full h-full">
                            <Tabs
                                tabs={vec![
                                    TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                        view! { <text>"alpha body"</text> }
                                    }),
                                    TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                        view! { <text>"beta body"</text> }
                                    }),
                                ]}
                                selected={TabsSelection::Controlled(selected_sig)}
                                on_change={move |index: usize, details: ChangeDetails| {
                                    recorded
                                        .borrow_mut()
                                        .push((index, details.reason(), details.source()));
                                }}
                                options={TabsOptions::default()}
                            />
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("controlled catalog");
    let controlled_window = controlled_app.show("main").expect("controlled show");
    let mut controlled_win = controlled_app.window(controlled_window).expect("view");
    let (controlled_x, controlled_y) = tab_center(&mut controlled_win, "Beta");
    controlled_win
        .click_at(controlled_x, controlled_y)
        .expect("click controlled beta tab");
    assert_eq!(
        *controlled_events.borrow(),
        vec![(1, ChangeReason::ItemPress, ChangeSource::Mouse)],
        "real pointer click on controlled automatic Tabs must emit ItemPress exactly once"
    );

    // 3. 键盘方向键导航在自动激活模式下仍正常通过 `ListNavigation + Keyboard` 切换选中项。
    let keyboard_events: Rc<RefCell<Vec<(usize, ChangeReason, ChangeSource)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let mut keyboard_app = TestApp::new();
    keyboard_app
        .declare_windows({
            let events = Rc::clone(&keyboard_events);
            move |catalog| {
                let events = Rc::clone(&events);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let recorded = Rc::clone(&events);
                    view! {
                        <view class="w-full h-full">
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
                                on_change={move |index: usize, details: ChangeDetails| {
                                    recorded
                                        .borrow_mut()
                                        .push((index, details.reason(), details.source()));
                                }}
                                options={TabsOptions::default()}
                            />
                        </view>
                    }
                })?;
                Ok(())
            }
        })
        .expect("keyboard catalog");
    let keyboard_window = keyboard_app.show("main").expect("keyboard show");
    let mut keyboard_win = keyboard_app.window(keyboard_window).expect("view");
    keyboard_win.focus("Alpha").expect("focus alpha");
    keyboard_win
        .key(Key::ArrowRight, Modifiers::new(false, false, false, false))
        .expect("arrow right");
    assert_eq!(
        *keyboard_events.borrow(),
        vec![(1, ChangeReason::ListNavigation, ChangeSource::Keyboard)],
        "keyboard arrow navigation on automatic Tabs must still activate with ListNavigation"
    );
}

#[test]
fn test_app_syncs_element_geometry_focus_visible_and_forced_colors() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::element_ref;

    let observed_rect = Rc::new(Cell::new(None));
    let capture = Rc::clone(&observed_rect);
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        let capture = Rc::clone(&capture);
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let box_ref = element_ref();
            let out = Rc::clone(&capture);
            view! {
                <view>
                    <button
                        ref={box_ref}
                        aria:label="Measured"
                        class="w-[120px] h-[36px] opacity-100 focus-visible:opacity-50 border-0 forced-colors:border-4"
                        on:click={move |_| {
                            out.set(box_ref.rect().ok().flatten());
                        }}
                    >
                        "Measured"
                    </button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");

    {
        let mut view = app.window(window).expect("view");
        let id = view
            .snapshot()
            .expect("snap")
            .find_label("Measured")
            .expect("btn")
            .id();
        let scene = view.scene().expect("initial scene");
        assert_eq!(
            scene.node(id).expect("node").resolved_style().opacity(),
            1.0
        );
        // 场景构建后自动把几何回写给 Runtime，点击处理器内经 ElementRef::rect 可直接读取。
        view.click("Measured").expect("click measured");
    }
    let rect = observed_rect.get().expect("synced rect observed in click");
    assert_eq!(rect.width(), 120.0);
    assert_eq!(rect.height(), 36.0);

    // 键盘 Tab 聚焦触发 focus_visible -> focus-visible:opacity-50。
    {
        let mut view = app.window(window).expect("view");
        view.keys(&["Tab"]).expect("tab");
        let id = view
            .snapshot()
            .expect("snap")
            .find_label("Measured")
            .expect("btn")
            .id();
        let scene = view.scene().expect("focused scene");
        assert!(
            (scene.node(id).expect("node").resolved_style().opacity() - 0.5).abs() < 0.02,
            "Tab keyboard focus must activate focus-visible: in TestApp"
        );
    }

    // 强制颜色偏好触发 forced-colors:border-4（不与 focus-visible 的特异性冲突）。
    app.host_mut().set_forced_colors(true);
    {
        let mut view = app.window(window).expect("view");
        let id = view
            .snapshot()
            .expect("snap")
            .find_label("Measured")
            .expect("btn")
            .id();
        let scene = view.scene().expect("forced-colors scene");
        assert!(
            (scene
                .node(id)
                .expect("node")
                .resolved_style()
                .border_width()
                .unwrap_or(0.0)
                - 4.0)
                .abs()
                < 0.02,
            "TestHost::set_forced_colors(true) must activate forced-colors: variant"
        );
    }
}

#[test]
fn new_wai_aria_apg_patterns_validate_button_link_toast_carousel_and_listbox_option() {
    use zenui::ui::{Button, Link, LinkOptions};

    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <view>
                <Button aria:label="Submit" on:click={|| {}}>"Submit"</Button>
                <Link label="Docs" on_click={|| {}} options={LinkOptions::default()} />
                <view role="status">"Saved successfully"</view>
                <view role="region" aria:label="Featured slides">
                    <button aria:label="Previous slide">"Prev"</button>
                    <button aria:label="Next slide">"Next"</button>
                </view>
                <view role="listbox" aria:label="Choices">
                    <button role="option" aria:selected={true} tab-index={0}>"Alpha"</button>
                </view>
            </view>
        }
    })
    .expect("mount");

    let mut root = app.root();
    apg::check_pattern(&mut root, Pattern::Button).expect("button APG");
    apg::check_pattern(&mut root, Pattern::Link).expect("link APG");
    apg::check_pattern(&mut root, Pattern::Toast).expect("toast APG");
    apg::check_pattern(&mut root, Pattern::Carousel).expect("carousel APG");
    apg::check_pattern(&mut root, Pattern::Listbox).expect("listbox/option APG");
}

#[test]
fn all_nine_new_apg_patterns_have_positive_and_negative_coverage() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::element_ref;

    // 1. Toggle Button（aria-pressed）：正例通过，点击不切换 pressed 时失败。
    let mut toggle_ok = TestApp::new();
    toggle_ok
        .mount_headless(|| {
            let pressed = signal(false);
            view! {
                <button
                    aria:label="Mute"
                    aria:pressed={pressed}
                    on:click={move |_| pressed.set(!pressed.get())}
                >
                    "Mute"
                </button>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut toggle_ok.root(), Pattern::Button).expect("toggle button ok");

    let mut toggle_broken = TestApp::new();
    toggle_broken
        .mount_headless(|| {
            view! {
                <button aria:label="BrokenMute" aria:pressed={false}>
                    "BrokenMute"
                </button>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut toggle_broken.root(), Pattern::Button)
        .expect_err("toggle button whose pressed never toggles must fail");

    // 2. Link：负 tab-index 不可 Tab 到达时失败。
    let mut link_bad = TestApp::new();
    link_bad
        .mount_headless(|| {
            view! {
                <button role="link" tab-index={-1}>"Hidden Link"</button>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut link_bad.root(), Pattern::Link)
        .expect_err("link removed from Tab order must fail");

    // 3. Menubar：左右方向键移动焦点；单向无移动时失败。
    let mut menubar_ok = TestApp::new();
    menubar_ok
        .mount_headless(|| {
            let active = signal(0usize);
            let tab0 = memo(move || active.get() == 0);
            let tab1 = memo(move || active.get() == 1);
            let file_ref = element_ref();
            let edit_ref = element_ref();
            let focus_index = move |idx: usize| {
                active.set(idx);
                if idx == 0 {
                    let _ = file_ref.focus();
                } else {
                    let _ = edit_ref.focus();
                }
            };
            view! {
                <view role="menubar" aria:label="App menu">
                    <button
                        ref={file_ref}
                        role="menuitem"
                        tab-index={tab0}
                        on:keydown={move |ev| match ev.key() {
                            Key::ArrowRight | Key::End => focus_index(1),
                            Key::ArrowLeft | Key::Home => focus_index(0),
                            _ => {}
                        }}
                    >
                        "File"
                    </button>
                    <button
                        ref={edit_ref}
                        role="menuitem"
                        tab-index={tab1}
                        on:keydown={move |ev| match ev.key() {
                            Key::ArrowLeft | Key::Home => focus_index(0),
                            Key::ArrowRight | Key::End => focus_index(1),
                            _ => {}
                        }}
                    >
                        "Edit"
                    </button>
                </view>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut menubar_ok.root(), Pattern::Menubar).expect("menubar ok");

    let mut menubar_bad = TestApp::new();
    menubar_bad
        .mount_headless(|| view! { <view role="menubar" aria:label="Empty bar" /> })
        .expect("mount");
    apg::check_pattern(&mut menubar_bad.root(), Pattern::Menubar)
        .expect_err("empty menubar must fail");

    // 4. SpinButton：上下步进 + Home/End；缺少 valuenow 时失败。
    let mut spin_ok = TestApp::new();
    spin_ok
        .mount_headless(|| {
            let val = signal(5i32);
            view! {
                <button
                    role="spinbutton"
                    aria:label="Quantity"
                    value={move || val.get().to_string()}
                    value-min="0"
                    value-max="10"
                    on:keydown={move |ev| match ev.key() {
                        Key::ArrowUp => val.set((val.get() + 1).min(10)),
                        Key::ArrowDown => val.set((val.get() - 1).max(0)),
                        Key::Home => val.set(0),
                        Key::End => val.set(10),
                        _ => {}
                    }}
                >
                    "Quantity"
                </button>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut spin_ok.root(), Pattern::SpinButton).expect("spinbutton ok");

    let mut spin_bad = TestApp::new();
    spin_bad
        .mount_headless(|| view! { <button role="spinbutton" aria:label="Broken">"X"</button> })
        .expect("mount");
    apg::check_pattern(&mut spin_bad.root(), Pattern::SpinButton)
        .expect_err("spinbutton without valuenow must fail");

    // 5. WindowSplitter：方向键增减值；不可聚焦时失败。
    let mut splitter_ok = TestApp::new();
    splitter_ok
        .mount_headless(|| {
            let pos = signal(50i32);
            view! {
                <button
                    role="separator"
                    aria:label="Pane divider"
                    orientation="vertical"
                    value={move || pos.get().to_string()}
                    value-min="10"
                    value-max="90"
                    on:keydown={move |ev| match ev.key() {
                        Key::ArrowRight => pos.set((pos.get() + 5).min(90)),
                        Key::ArrowLeft => pos.set((pos.get() - 5).max(10)),
                        _ => {}
                    }}
                >
                    "Resize"
                </button>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut splitter_ok.root(), Pattern::WindowSplitter).expect("splitter ok");

    let mut splitter_bad = TestApp::new();
    splitter_bad
        .mount_headless(|| view! { <view role="separator" aria:label="Static" /> })
        .expect("mount");
    apg::check_pattern(&mut splitter_bad.root(), Pattern::WindowSplitter)
        .expect_err("non-focusable separator must fail WindowSplitter");

    // 6. Grid：单元格位于 row 内且支持方向键导航；行外孤立单元格或无方向键导航均失败。
    let mut grid_ok = TestApp::new();
    grid_ok
        .mount_headless(|| {
            let active = signal(0usize);
            let tab0 = memo(move || active.get() == 0);
            let tab1 = memo(move || active.get() == 1);
            let c0 = element_ref();
            let c1 = element_ref();
            view! {
                <view role="grid" aria:label="Matrix">
                    <view role="row">
                        <button
                            ref={c0}
                            role="gridcell"
                            tab-index={tab0}
                            on:keydown={move |ev| {
                                if ev.key() == Key::ArrowRight {
                                    active.set(1);
                                    let _ = c1.focus();
                                }
                            }}
                        >
                            "A1"
                        </button>
                        <button
                            ref={c1}
                            role="gridcell"
                            tab-index={tab1}
                            on:keydown={move |ev| {
                                if ev.key() == Key::ArrowLeft {
                                    active.set(0);
                                    let _ = c0.focus();
                                }
                            }}
                        >
                            "B1"
                        </button>
                    </view>
                </view>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut grid_ok.root(), Pattern::Grid).expect("grid ok");

    let mut grid_orphan = TestApp::new();
    grid_orphan
        .mount_headless(|| {
            view! {
                <view role="grid" aria:label="Broken grid">
                    <view role="row" />
                    <button role="gridcell" tab-index={0}>"Orphan"</button>
                </view>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut grid_orphan.root(), Pattern::Grid)
        .expect_err("gridcell outside any row must fail Grid");

    // 7. Tooltip：多目标 described-by（次要目标）+ overlay Escape 关闭；无关联或 Escape 不关均失败。
    let mut tip_ok = TestApp::new();
    tip_ok
        .mount_headless(|| {
            let open = signal(true);
            let hint_ref = element_ref();
            let tip_ref = element_ref();
            view! {
                <view>
                    <text ref={hint_ref}>"Hint"</text>
                    <button
                        aria:label="Info"
                        described-by={vec![hint_ref, tip_ref]}
                        on:keydown={move |ev| {
                            if ev.key() == Key::Escape {
                                open.set(false);
                            }
                        }}
                    >
                        "Info"
                    </button>
                    <overlay open={open}>
                        <view ref={tip_ref} role="tooltip">"Shortcut Ctrl+S"</view>
                    </overlay>
                </view>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut tip_ok.root(), Pattern::Tooltip)
        .expect("tooltip referenced as second described-by target and closed by Escape must pass");

    let mut tip_bad = TestApp::new();
    tip_bad
        .mount_headless(|| {
            view! {
                <view>
                    <button aria:label="Unlinked">"Info"</button>
                    <view role="tooltip">"Orphan tip"</view>
                </view>
            }
        })
        .expect("mount");
    apg::check_pattern(&mut tip_bad.root(), Pattern::Tooltip)
        .expect_err("unreferenced tooltip must fail");

    // 8. Carousel & Toast 负例：无翻页控件 / 空文本实时区域失败。
    let mut carousel_bad = TestApp::new();
    carousel_bad
        .mount_headless(
            || view! { <view role="region" aria:label="Slides"><text>"One"</text></view> },
        )
        .expect("mount");
    apg::check_pattern(&mut carousel_bad.root(), Pattern::Carousel)
        .expect_err("carousel without navigation controls must fail");

    let mut toast_bad = TestApp::new();
    toast_bad
        .mount_headless(|| view! { <view role="status" /> })
        .expect("mount");
    apg::check_pattern(&mut toast_bad.root(), Pattern::Toast)
        .expect_err("empty status live region must fail Toast");

    // 9. TestApp：验证 css_content_rect、on:scroll/on:scrollend 与剪贴板事件冒泡。
    let content_box = Rc::new(Cell::new(None::<(f32, f32)>));
    let scroll_log = Rc::new(std::cell::RefCell::new(Vec::<(&'static str, f32)>::new()));
    let paste_seen = Rc::new(Cell::new(false));
    let cb_out = Rc::clone(&content_box);
    let sl_out = Rc::clone(&scroll_log);
    let ps_out = Rc::clone(&paste_seen);
    let mut host_app = TestApp::new();
    host_app
        .mount_headless(move || {
            let scroller_ref = element_ref();
            let text_val = signal(String::from("init"));
            let cb_out = Rc::clone(&cb_out);
            let sl_a = Rc::clone(&sl_out);
            let sl_b = Rc::clone(&sl_out);
            let ps_out = Rc::clone(&ps_out);
            view! {
                <view class="flex flex-col">
                    <view
                        ref={scroller_ref}
                        aria:label="TestScroller"
                        class="w-[100px] h-[60px] border-[2px] p-[8px] overflow-y-scroll flex flex-col"
                        on:scroll={move |ev| sl_a.borrow_mut().push(("scroll", ev.scroll_y()))}
                        on:scrollend={move |ev| sl_b.borrow_mut().push(("scrollend", ev.scroll_y()))}
                    >
                        <view class="h-[240px] shrink-0" />
                    </view>
                    <button
                        aria:label="MeasureContent"
                        on:click={move |_| {
                            if let Ok(Some(geom)) = scroller_ref.geometry() {
                                let cr = geom.content_rect;
                                cb_out.set(Some((cr.width(), cr.height())));
                            }
                        }}
                    >
                        "MeasureContent"
                    </button>
                    <text-input
                        aria:label="TestClip"
                        value={text_val}
                        on:input={move |next: String| text_val.set(next)}
                        on:paste={move |ev| {
                            ps_out.set(true);
                            ev.set_text("PASTED_OK");
                        }}
                    />
                </view>
            }
        })
        .expect("mount");
    host_app
        .host_mut()
        .clipboard_mut()
        .set_text(Some("raw-clip"));
    {
        let mut root = host_app.root();
        let scroller = root
            .snapshot()
            .expect("snap")
            .find_label("TestScroller")
            .expect("scroller")
            .id();
        let _ = root.scene().expect("initial scene");
        root.click("MeasureContent").expect("measure");
        let (cw, ch) = content_box.get().expect("content rect");
        assert!(
            (cw - 80.0).abs() < 1.0 && (ch - 40.0).abs() < 1.0,
            "expected 80x40 CSS content box (100-20, 60-20), got {cw}x{ch}"
        );
        root.scroll_container_to(scroller, zenui_test::ScrollOffset::new(0, 45))
            .expect("scroll");
        assert_eq!(
            scroll_log.borrow().as_slice(),
            &[("scroll", 45.0), ("scrollend", 45.0)]
        );
        root.focus("TestClip").expect("focus");
        root.select("TestClip", 0, 4).expect("select all");
        root.paste().expect("paste");
        assert!(paste_seen.get(), "TestWindow::paste must fire on:paste");
        assert_eq!(
            root.snapshot()
                .expect("snap")
                .find_label("TestClip")
                .expect("clip")
                .text_value(),
            Some("PASTED_OK")
        );
    }
}

#[test]
fn shadcn_button_satisfies_apg_button_link_space_keyup_icon_sizing_and_focusable_disabled() {
    use std::cell::Cell;
    use std::rc::Rc;
    use zenui::shadcn::{Button, ButtonSize, ButtonVariant, button_variants_part};
    use zenui::ui::ButtonType;

    let primary_clicks = Rc::new(Cell::new(0u32));
    let soft_disabled_clicks = Rc::new(Cell::new(0u32));
    let link_clicks = Rc::new(Cell::new(0u32));
    let form_submits = Rc::new(Cell::new(0u32));

    let mut app = TestApp::new();
    app.mount_headless({
        let primary_clicks = Rc::clone(&primary_clicks);
        let soft_disabled_clicks = Rc::clone(&soft_disabled_clicks);
        let link_clicks = Rc::clone(&link_clicks);
        let form_submits = Rc::clone(&form_submits);
        move || {
            let p_clicks = Rc::clone(&primary_clicks);
            let s_clicks = Rc::clone(&soft_disabled_clicks);
            let l_clicks = Rc::clone(&link_clicks);
            let f_submits = Rc::clone(&form_submits);
            view! {
                <view class="flex flex-col gap-3 p-4">
                    <Button
                        aria:label="Primary"
                        on:click={move |_| p_clicks.set(p_clicks.get() + 1)}
                    >
                        <icon aria:label="DefaultIcon" name="check" data:icon="inline-start" />
                        "Primary"
                    </Button>
                    <Button
                        aria:label="XsCustomIcon"
                        variant={ButtonVariant::Outline}
                        size={ButtonSize::Xs}
                        on:click={|| {}}
                    >
                        <icon aria:label="SmallAutoIcon" name="plus" data:icon="inline-start" />
                        <icon aria:label="OverrideIcon" name="star" class="size-6" />
                        "Tiny"
                    </Button>
                    <Button
                        aria:label="IconAction"
                        variant={ButtonVariant::Secondary}
                        size={ButtonSize::Icon}
                        on:click={|| {}}
                    >
                        <icon name="search" />
                    </Button>
                    <Button
                        aria:label="SoftLocked"
                        variant={ButtonVariant::Destructive}
                        disabled={true}
                        focusable_when_disabled={true}
                        on:click={move |_| s_clicks.set(s_clicks.get() + 1)}
                    >
                        "Locked"
                    </Button>
                    <Button
                        aria:label="DocsLink"
                        variant={ButtonVariant::Link}
                        render={|part| view! { <text role="link" part={part} /> }}
                        on:click={move |_| l_clicks.set(l_clicks.get() + 1)}
                    >
                        "Docs"
                    </Button>
                    <text
                        role="link"
                        aria:label="PartStyledLink"
                        tab-index={0}
                        part={button_variants_part(ButtonVariant::Ghost, ButtonSize::Sm)}
                    >
                        "Part Link"
                    </text>
                    <form on:submit={move |_| f_submits.set(f_submits.get() + 1)}>
                        <Button aria:label="FormSubmit" button_type={ButtonType::Submit}>
                            "Send"
                        </Button>
                    </form>
                </view>
            }
        }
    })
    .expect("mount shadcn button suite");

    let mut root = app.root();
    apg::check_pattern(&mut root, Pattern::Button).expect("shadcn buttons satisfy APG Button");
    apg::check_pattern(&mut root, Pattern::Link).expect("polymorphic link satisfies APG Link");

    // 1. Scene 几何检查：尺寸、正方形图标按钮、图标默认大小 vs 显式 size-6 覆盖。
    {
        let snap = root.snapshot().expect("snapshot");
        let primary_id = snap.find_label("Primary").expect("Primary").id();
        let icon_btn_id = snap.find_label("IconAction").expect("IconAction").id();
        let auto_icon_id = snap
            .find_label("SmallAutoIcon")
            .expect("SmallAutoIcon")
            .id();
        let override_icon_id = snap.find_label("OverrideIcon").expect("OverrideIcon").id();
        let scene = root.scene().expect("scene");

        let primary_rect = scene.node(primary_id).expect("primary rect").rect();
        assert!(
            (primary_rect.height - 32.0).abs() < 0.5,
            "default button height 32px"
        );

        let icon_btn_rect = scene.node(icon_btn_id).expect("icon btn rect").rect();
        assert!(
            (icon_btn_rect.width - 32.0).abs() < 0.5 && (icon_btn_rect.height - 32.0).abs() < 0.5,
            "ButtonSize::Icon must be 32x32 square, got {:?}",
            icon_btn_rect
        );

        let auto_icon_rect = scene.node(auto_icon_id).expect("auto icon").rect();
        assert!(
            (auto_icon_rect.width - 12.0).abs() < 0.5 && (auto_icon_rect.height - 12.0).abs() < 0.5,
            "ButtonSize::Xs [&_icon:not([class*='size-'])]:size-3 must size icon to 12x12, got {:?}",
            auto_icon_rect
        );

        let override_icon_rect = scene.node(override_icon_id).expect("override icon").rect();
        assert!(
            (override_icon_rect.width - 24.0).abs() < 0.5
                && (override_icon_rect.height - 24.0).abs() < 0.5,
            "explicit class=\"size-6\" on icon must override button default icon size to 24x24, got {:?}",
            override_icon_rect
        );
    }

    // 2. Space key_down 进入 :active 态（驱动 transition-all -> translate-y-px），key_up 激活一次；Escape 取消。
    root.focus("Primary").expect("focus Primary");
    root.key_down(Key::Space, Modifiers::default())
        .expect("space down");
    assert_eq!(
        primary_clicks.get(),
        0,
        "Space does not activate on keydown"
    );
    {
        let primary_id = root
            .snapshot()
            .expect("snap")
            .find_label("Primary")
            .expect("Primary")
            .id();
        let pressed_scene = root
            .advance_motion(std::time::Duration::from_millis(200))
            .expect("advance active transition");
        assert!(
            pressed_scene
                .node(primary_id)
                .expect("primary node")
                .computed_style()
                .effects
                .as_ref()
                .and_then(|effects| effects.translate)
                .is_some(),
            "holding Space must drive :active -> translate-y-px in Scene"
        );
    }
    root.key_up(Key::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(primary_clicks.get(), 1, "Space keyup activates once");

    root.key_down(Key::Space, Modifiers::default())
        .expect("space down 2");
    root.key(Key::Escape, Modifiers::default())
        .expect("escape cancels");
    root.key_up(Key::Space, Modifiers::default())
        .expect("canceled space up");
    assert_eq!(primary_clicks.get(), 1, "Escape cancels Space activation");

    // 3. focusable_when_disabled 保持聚焦与 not-allowed 光标，但拒绝 Enter/Space/click。
    root.focus("SoftLocked").expect("focus soft-disabled");
    root.key(Key::Enter, Modifiers::default())
        .expect("enter blocked");
    root.key(Key::Space, Modifiers::default())
        .expect("space blocked");
    assert_eq!(soft_disabled_clicks.get(), 0);
    {
        let soft_id = root
            .snapshot()
            .expect("snap")
            .find_label("SoftLocked")
            .expect("SoftLocked")
            .id();
        let sc = root.scene().expect("scene");
        assert_eq!(
            sc.node(soft_id).expect("soft node").cursor(),
            zenui_render::Cursor::NotAllowed,
            "aria-disabled button must present Cursor::NotAllowed"
        );
    }

    // 4. 多态 link 只响应 Enter，不响应 Space；表单 submit 按钮正常提交。
    root.focus("DocsLink").expect("focus link");
    root.key(Key::Space, Modifiers::default())
        .expect("space on link");
    assert_eq!(link_clicks.get(), 0, "polymorphic link ignores Space");
    root.key(Key::Enter, Modifiers::default())
        .expect("enter on link");
    assert_eq!(link_clicks.get(), 1);

    root.focus("FormSubmit").expect("focus submit");
    root.key(Key::Space, Modifiers::default())
        .expect("space submits form");
    assert_eq!(form_submits.get(), 1);
}

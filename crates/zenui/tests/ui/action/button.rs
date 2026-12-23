//! 无样式 `zenui::ui::Button` 原语的完整行为矩阵：
//! 原生 `<button>`、表单 `type="button|submit|reset"`、`disabled` vs `focusable_when_disabled`、
//! `pending` + 1 秒延迟读屏播报（`AnnouncerHost` + `FakeClock`）、多态 `render`（`<view>` / `<text role="link">`）
//! 以及 `view!` 一等组件属性透传。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::ui::behavior::announce::Announcer;
use zenui::ui::{AnnouncerHost, Button, ButtonType, PENDING_ANNOUNCEMENT_DELAY};

use super::support::{alt_key, click_pointer, label_id, repeat_key, snapshot};

fn keydown(runtime: &mut Runtime, node: NodeId, key: Key) {
    runtime
        .dispatch_intent(Intent::keydown(node, key, Modifiers::default()))
        .expect("keydown intent");
}

fn live_region_texts(runtime: &Runtime) -> Vec<String> {
    let presenting = snapshot(runtime);
    let mut texts = Vec::new();
    for el in presenting.elements() {
        if el.semantics().role() == Some(Role::Status) {
            for child in el.children() {
                if let SnapshotNode::Element(text_el) = child {
                    for leaf in text_el.children() {
                        if let SnapshotNode::Text(t) = leaf {
                            texts.push(t.text().to_owned());
                        }
                    }
                }
            }
        }
    }
    texts
}

#[test]
fn native_button_is_unstyled_defaults_to_type_button_and_activates_on_click_enter_and_space_keyup()
{
    let clicks = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let clicks = Rc::clone(&clicks);
            move || {
                let clicks = Rc::clone(&clicks);
                view! {
                    <Button
                        aria:label="Save"
                        data:testid="save-btn"
                        access-key="s"
                        on:click={move |_| clicks.set(clicks.get() + 1)}
                    >
                        "Save"
                    </Button>
                }
            }
        })
        .expect("mount");

    let presenting = snapshot(&runtime);
    let button = presenting.find_label("Save").expect("button");
    assert_eq!(button.tag(), "button");
    assert_eq!(
        button.attr("type").and_then(SnapshotAttr::as_text),
        Some("button")
    );
    assert_eq!(
        button.attr("data-testid").and_then(SnapshotAttr::as_text),
        Some("save-btn")
    );
    assert_eq!(button.access_key(), Some('s'));
    assert!(button.semantics().focusable());
    assert!(button.semantics().has_action(SnapshotAction::Click));
    assert!(!button.disabled());
    assert!(!button.aria_disabled());
    assert!(button.attr("data-disabled").is_none());
    assert!(button.attr("data-pending").is_none());
    assert!(
        button.style_set().is_empty(),
        "zenui::ui::Button must carry zero default visual styles"
    );
    let node = button.id();

    click_pointer(&mut runtime, node, 0);
    assert_eq!(clicks.get(), 1, "pointer click activates once");

    runtime.focus_node(node).expect("focus");
    keydown(&mut runtime, node, Key::Enter);
    assert_eq!(clicks.get(), 2, "Enter activates on keydown");

    repeat_key(&mut runtime, node, Key::Enter);
    assert_eq!(clicks.get(), 2, "Enter repeat never double-activates");

    keydown(&mut runtime, node, Key::Space);
    assert_eq!(clicks.get(), 2, "Space must not activate on keydown");
    assert_eq!(
        runtime.keyboard_pressed_node(None),
        Some(node),
        "Space keydown enters keyboard :active press state"
    );
    runtime
        .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(clicks.get(), 3, "Space activates on keyup");
    assert_eq!(runtime.keyboard_pressed_node(None), None);

    // Space 按住期间按 Escape 应取消激活。
    keydown(&mut runtime, node, Key::Space);
    assert_eq!(runtime.keyboard_pressed_node(None), Some(node));
    keydown(&mut runtime, node, Key::Escape);
    assert_eq!(runtime.keyboard_pressed_node(None), None);
    runtime
        .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
        .expect("canceled space up");
    assert_eq!(clicks.get(), 3, "Escape cancels pending Space activation");

    alt_key(&mut runtime, node, 's');
    assert_eq!(clicks.get(), 4, "forwarded access-key activates once");
}

#[test]
fn form_button_types_separate_button_submit_and_reset() {
    let submits = Rc::new(Cell::new(0u32));
    let resets = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let submits = Rc::clone(&submits);
            let resets = Rc::clone(&resets);
            move || {
                let submits = Rc::clone(&submits);
                let resets = Rc::clone(&resets);
                view! {
                    <form
                        on:submit={move |_| submits.set(submits.get() + 1)}
                        on:reset={move |_| resets.set(resets.get() + 1)}
                    >
                        <Button aria:label="Plain">"Plain"</Button>
                        <Button aria:label="Send" button_type={ButtonType::Submit}>"Send"</Button>
                        <Button aria:label="Clear" button_type={ButtonType::Reset}>"Clear"</Button>
                    </form>
                }
            }
        })
        .expect("mount");

    let plain = label_id(&runtime, "Plain");
    let send = label_id(&runtime, "Send");
    let clear = label_id(&runtime, "Clear");

    runtime.activate_node(plain).expect("activate plain");
    assert_eq!(submits.get(), 0, "default ButtonType::Button never submits");
    assert_eq!(resets.get(), 0);

    runtime.click_node(send).expect("click submit");
    assert_eq!(submits.get(), 1);

    runtime.focus_node(send).expect("focus submit");
    keydown(&mut runtime, send, Key::Space);
    runtime
        .dispatch_keyup_node(send, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(submits.get(), 2, "Space keyup submits form");

    runtime.click_node(clear).expect("click reset");
    assert_eq!(resets.get(), 1);
}

#[test]
fn disabled_vs_focusable_when_disabled_and_reactive_switching() {
    let clicks = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let clicks = Rc::clone(&clicks);
            move || {
                let disabled = signal(true);
                let focusable = signal(false);
                let clicks = Rc::clone(&clicks);
                view! {
                    <view>
                        <Button
                            aria:label="Deploy"
                            access-key="d"
                            disabled={disabled}
                            focusable_when_disabled={focusable}
                            on:click={move |_| clicks.set(clicks.get() + 1)}
                        >
                            "Deploy"
                        </Button>
                        <button
                            aria:label="make-focusable"
                            on:click={move || focusable.set(true)}
                        >"f"</button>
                        <button
                            aria:label="enable"
                            on:click={move || disabled.set(false)}
                        >"e"</button>
                    </view>
                }
            }
        })
        .expect("mount");

    let node = label_id(&runtime, "Deploy");

    // 1. 硬禁用（disabled=true, focusable=false）：原生 disabled，不可聚焦，拒绝激活。
    {
        let snap = snapshot(&runtime);
        let el = snap.find_label("Deploy").expect("btn");
        assert!(el.disabled());
        assert!(!el.aria_disabled());
        assert_eq!(
            el.attr("data-disabled").and_then(SnapshotAttr::as_bool),
            Some(true)
        );
    }
    assert!(
        runtime.focus_node(node).is_err(),
        "hard-disabled button rejects focus"
    );
    let _ = runtime.click_node(node);
    alt_key(&mut runtime, node, 'd');
    assert_eq!(clicks.get(), 0);

    // 2. 软禁用（disabled=true, focusable=true）：切到 aria-disabled，可聚焦但拒绝激活。
    runtime.click_label("make-focusable").expect("focusable");
    {
        let snap = snapshot(&runtime);
        let el = snap.find_label("Deploy").expect("btn");
        assert!(!el.disabled());
        assert!(el.aria_disabled());
        assert_eq!(
            el.attr("data-disabled").and_then(SnapshotAttr::as_bool),
            Some(true)
        );
    }
    runtime
        .focus_node(node)
        .expect("focusable_when_disabled stays focusable");
    assert_eq!(snapshot(&runtime).focus(), Some(node));
    runtime
        .click_node(node)
        .expect("click turn runs but blocked");
    keydown(&mut runtime, node, Key::Enter);
    keydown(&mut runtime, node, Key::Space);
    runtime
        .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
        .expect("space up blocked");
    alt_key(&mut runtime, node, 'd');
    assert_eq!(
        clicks.get(),
        0,
        "aria-disabled blocks every activation path"
    );

    // 3. 恢复启用：click 立即生效。
    runtime.click_label("enable").expect("enable");
    {
        let snap = snapshot(&runtime);
        let el = snap.find_label("Deploy").expect("btn");
        assert!(!el.disabled());
        assert!(!el.aria_disabled());
        assert_eq!(
            el.attr("data-disabled").and_then(SnapshotAttr::as_bool),
            Some(false)
        );
    }
    runtime.click_node(node).expect("enabled click");
    assert_eq!(clicks.get(), 1);
}

#[test]
fn pending_blocks_activation_keeps_focus_and_announces_after_one_second() {
    let clock = FakeClock::new();
    let clicks = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount({
            let clicks = Rc::clone(&clicks);
            move || {
                let cx = mount_cx()?;
                let announcer = Announcer::with_delay(cx.clock()?, Duration::ZERO);
                let pending = signal(false);
                let clicks = Rc::clone(&clicks);
                view! {
                    <view>
                        <AnnouncerHost announcer={announcer} />
                        <Button
                            aria:label="Submit"
                            pending={pending}
                            pending_announcement="Saving changes..."
                            on:click={move |_| clicks.set(clicks.get() + 1)}
                        >
                            "Submit"
                        </Button>
                        <button
                            aria:label="start-pending"
                            on:click={move || pending.set(true)}
                        >"start"</button>
                        <button
                            aria:label="stop-pending"
                            on:click={move || pending.set(false)}
                        >"stop"</button>
                    </view>
                }
            }
        })
        .expect("mount");

    let node = label_id(&runtime, "Submit");
    runtime.focus_node(node).expect("focus");

    // 进入 pending：不丢焦点、aria-disabled + aria-busy + data-pending，无 data-disabled。
    runtime.click_label("start-pending").expect("start pending");
    runtime
        .focus_node(node)
        .expect("focus stays allowed while pending");
    runtime.settle_observations().expect("observe pending true");
    {
        let snap = snapshot(&runtime);
        let el = snap.find_label("Submit").expect("btn");
        assert!(!el.disabled(), "pending must not set native disabled");
        assert!(el.aria_disabled(), "pending sets aria-disabled");
        assert_eq!(el.semantics().state(SnapshotState::Busy), Some(true));
        assert_eq!(
            el.attr("data-pending").and_then(SnapshotAttr::as_bool),
            Some(true)
        );
        assert!(el.attr("data-disabled").is_none());
    }
    assert_eq!(
        snapshot(&runtime).focus(),
        Some(node),
        "focus stays on pending button"
    );
    runtime.click_node(node).expect("blocked click");
    keydown(&mut runtime, node, Key::Enter);
    assert_eq!(clicks.get(), 0, "pending blocks re-activation");

    // 999ms 时尚未播报。
    clock.advance(PENDING_ANNOUNCEMENT_DELAY - Duration::from_millis(1));
    runtime.dispatch_tick().expect("tick 999ms");
    assert!(
        !live_region_texts(&runtime)
            .iter()
            .any(|t| t == "Saving changes...")
    );

    // 满 1000ms 时触发播报（再一次 tick 冲刷 AnnouncerHost 零延迟队列）。
    clock.advance(Duration::from_millis(1));
    runtime.dispatch_tick().expect("tick 1000ms");
    runtime.dispatch_tick().expect("flush announcer");
    assert!(
        live_region_texts(&runtime)
            .iter()
            .any(|t| t == "Saving changes..."),
        "pending >= 1s must announce politely via AnnouncerHost"
    );

    // 恢复启用后可再次激活。
    runtime.click_label("stop-pending").expect("stop pending");
    runtime
        .settle_observations()
        .expect("observe pending false");
    runtime.click_node(node).expect("enabled again");
    assert_eq!(clicks.get(), 1);
}

#[test]
fn empty_pending_announcement_and_unmount_never_announce() {
    let clock = FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount(move || {
            let cx = mount_cx()?;
            let announcer = Announcer::with_delay(cx.clock()?, Duration::ZERO);
            let mounted = signal(true);
            view! {
                <view>
                    <AnnouncerHost announcer={announcer} />
                    <Button aria:label="Silent" pending={true} pending_announcement="">
                        "Silent"
                    </Button>
                    <Show when={mounted}>
                        <Button aria:label="Transient" pending={true} pending_announcement="Gone">
                            "Transient"
                        </Button>
                    </Show>
                    <button
                        aria:label="unmount-transient"
                        on:click={move || mounted.set(false)}
                    >"unmount"</button>
                </view>
            }
        })
        .expect("mount");

    clock.advance(Duration::from_millis(400));
    runtime.dispatch_tick().expect("tick 400ms");
    runtime
        .click_label("unmount-transient")
        .expect("unmount transient");
    clock.advance(Duration::from_secs(2));
    runtime.dispatch_tick().expect("tick 2.4s");
    runtime.dispatch_tick().expect("flush");
    let texts = live_region_texts(&runtime);
    assert!(
        texts.iter().all(|t| t.is_empty()),
        "empty pending_announcement and unmounted pending buttons must not announce: {texts:?}"
    );
}

#[test]
fn polymorphic_render_adds_button_role_for_view_and_preserves_link_role_without_type() {
    let view_clicks = Rc::new(Cell::new(0u32));
    let link_clicks = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let view_clicks = Rc::clone(&view_clicks);
            let link_clicks = Rc::clone(&link_clicks);
            move || {
                let view_clicks = Rc::clone(&view_clicks);
                let link_clicks = Rc::clone(&link_clicks);
                view! {
                    <view>
                        <Button
                            aria:label="Custom"
                            button_type={ButtonType::Submit}
                            render={|part| view! { <view part={part} /> }}
                            on:click={move |_| view_clicks.set(view_clicks.get() + 1)}
                        >
                            "Custom"
                        </Button>
                        <Button
                            aria:label="DisabledCustom"
                            disabled={true}
                            render={|part| view! { <view part={part} /> }}
                        >
                            "DisabledCustom"
                        </Button>
                        <Button
                            aria:label="Docs"
                            render={|part| view! { <text role="link" part={part} /> }}
                            on:click={move |_| link_clicks.set(link_clicks.get() + 1)}
                        >
                            "Docs"
                        </Button>
                    </view>
                }
            }
        })
        .expect("mount");

    let snap = snapshot(&runtime);
    let custom = snap.find_label("Custom").expect("custom view button");
    assert_eq!(custom.tag(), "view");
    assert_eq!(custom.semantics().role(), Some(Role::Button));
    assert!(
        custom.attr("type").is_none(),
        "non-button must not receive HTML type"
    );
    assert!(custom.semantics().focusable());

    let disabled_custom = snap.find_label("DisabledCustom").expect("disabled custom");
    assert!(disabled_custom.aria_disabled());
    assert_eq!(
        disabled_custom
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    let docs = snap.find_label("Docs").expect("polymorphic link");
    assert_eq!(docs.tag(), "text");
    assert_eq!(docs.semantics().role(), Some(Role::Link));
    assert!(docs.attr("type").is_none());
    assert!(docs.semantics().focusable());

    let custom_id = custom.id();
    let docs_id = docs.id();

    // Tab 序应跳过 DisabledCustom（tab-index=-1），直接从 Custom 跳到 Docs。
    runtime.focus_next().expect("tab 1");
    assert_eq!(snapshot(&runtime).focus(), Some(custom_id));
    runtime.focus_next().expect("tab 2");
    assert_eq!(
        snapshot(&runtime).focus(),
        Some(docs_id),
        "disabled polymorphic button leaves Tab order"
    );

    // Custom `<view role="button">` 响应 Enter 与 Space keyup。
    runtime.focus_node(custom_id).expect("focus custom");
    keydown(&mut runtime, custom_id, Key::Enter);
    keydown(&mut runtime, custom_id, Key::Space);
    runtime
        .dispatch_keyup_node(custom_id, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(view_clicks.get(), 2);

    // Polymorphic `<text role="link">` 响应 Enter，不响应 Space。
    runtime.focus_node(docs_id).expect("focus docs");
    keydown(&mut runtime, docs_id, Key::Enter);
    keydown(&mut runtime, docs_id, Key::Space);
    runtime
        .dispatch_keyup_node(docs_id, Key::Space, Code::Space, Modifiers::default())
        .expect("space up link");
    assert_eq!(
        link_clicks.get(),
        1,
        "role=link activates on Enter only, not Space"
    );
}

#[test]
fn consumed_escape_still_cancels_space_press_on_native_button_and_toggle_button() {
    use zenui::ui::behavior::kernel::ChangeDetails;
    use zenui::ui::{ActionOptions, ToggleButton};

    let btn_clicks = Rc::new(Cell::new(0u32));
    let toggle_changes = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let btn_clicks = Rc::clone(&btn_clicks);
            let toggle_changes = Rc::clone(&toggle_changes);
            move || {
                let btn_clicks = Rc::clone(&btn_clicks);
                let toggle_changes = Rc::clone(&toggle_changes);
                view! {
                    <view
                        on:keydown={|e: &mut KeyEvent| {
                            if e.key() == Key::Escape {
                                e.consume();
                            }
                        }}
                    >
                        <Button
                            aria:label="ConsumedEscapeBtn"
                            on:click={move |_| btn_clicks.set(btn_clicks.get() + 1)}
                        >
                            "Native"
                        </Button>
                        <ToggleButton
                            label="EscapeToggle"
                            pressed={false}
                            on_change={move |_: bool, _: ChangeDetails| {
                                toggle_changes.set(toggle_changes.get() + 1);
                            }}
                            options={ActionOptions::default()}
                        />
                    </view>
                }
            }
        })
        .expect("mount");

    // 1. 原生 Button：即便祖先 handler 消费了 Escape，仍取消挂起的 Space 按压。
    let native = label_id(&runtime, "ConsumedEscapeBtn");
    runtime.focus_node(native).expect("focus native");
    keydown(&mut runtime, native, Key::Space);
    assert_eq!(runtime.keyboard_pressed_node(None), Some(native));
    keydown(&mut runtime, native, Key::Escape);
    assert_eq!(
        runtime.keyboard_pressed_node(None),
        None,
        "Escape clears keyboard press unconditionally even when consumed"
    );
    runtime
        .dispatch_keyup_node(native, Key::Space, Code::Space, Modifiers::default())
        .expect("space up after consumed escape");
    assert_eq!(btn_clicks.get(), 0);

    // 2. Pressable 驱动的 ToggleButton：Space keydown -> Escape -> Space keyup 不切换。
    let toggle = label_id(&runtime, "EscapeToggle");
    runtime.focus_node(toggle).expect("focus toggle");
    keydown(&mut runtime, toggle, Key::Space);
    keydown(&mut runtime, toggle, Key::Escape);
    runtime
        .dispatch_keyup_node(toggle, Key::Space, Code::Space, Modifiers::default())
        .expect("toggle space up after escape");
    assert_eq!(
        toggle_changes.get(),
        0,
        "Escape must cancel Pressable Space press on ToggleButton"
    );
}

#[test]
fn read_bool_prop_tracks_reactively_in_button_and_fails_closed_on_disposed_source() {
    use zenui::ui::behavior::kernel::ChangeDetails;
    use zenui::ui::{Checkbox, ToggleControlConfig};
    use zenui::view::Read;

    let native_clicks = Rc::new(Cell::new(0u32));
    let poly_clicks = Rc::new(Cell::new(0u32));
    let stale_poly_clicks = Rc::new(Cell::new(0u32));
    let checkbox_changes = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let disposed_sig_slot = Rc::new(RefCell::new(None));
    runtime
        .mount({
            let native_clicks = Rc::clone(&native_clicks);
            let poly_clicks = Rc::clone(&poly_clicks);
            let stale_poly_clicks = Rc::clone(&stale_poly_clicks);
            let checkbox_changes = Rc::clone(&checkbox_changes);
            let disposed_sig_slot = Rc::clone(&disposed_sig_slot);
            move || {
                let disabled_sig = signal(false);
                let disposed_branch = signal(true);
                let show_consumer = signal(false);
                let native_clicks = Rc::clone(&native_clicks);
                let poly_clicks = Rc::clone(&poly_clicks);
                let stale_poly_clicks = Rc::clone(&stale_poly_clicks);
                let checkbox_changes = Rc::clone(&checkbox_changes);
                let capture = Rc::clone(&disposed_sig_slot);
                let consumer_slot = Rc::clone(&disposed_sig_slot);
                let doomed_node = zenui::view::Children::from(move || {
                    Ok(MountPlan::new(vec![zenui::view::show(
                        disposed_branch,
                        move || {
                            let doomed = signal(false);
                            *capture.borrow_mut() = Some(doomed);
                            view! { <text>"alive"</text> }
                        },
                        None,
                    )]))
                });
                let consumer_node = zenui::view::Children::from(move || {
                    Ok(MountPlan::new(vec![zenui::view::show(
                        show_consumer,
                        move || {
                            let stale = consumer_slot.borrow().expect("captured signal");
                            let sp = Rc::clone(&stale_poly_clicks);
                            let cb = Rc::clone(&checkbox_changes);
                            view! {
                                <view>
                                    <Button aria:label="StalePendingBtn" pending={stale}>"Safe"</Button>
                                    <Button
                                        aria:label="StalePolyDisabled"
                                        disabled={Read::from(stale)}
                                        render={|part| view! { <view part={part} /> }}
                                        on:click={move |_| sp.set(sp.get() + 1)}
                                    >
                                        "SafePoly"
                                    </Button>
                                    <Checkbox
                                        label="StaleDisabledCheck"
                                        checked={false}
                                        config={ToggleControlConfig::default().disabled(Read::from(stale))}
                                        on_change={move |_: bool, _: ChangeDetails| cb.set(cb.get() + 1)}
                                    />
                                </view>
                            }
                        },
                        None,
                    )]))
                });
                view! {
                    <view>
                        <Button
                            aria:label="ReadNative"
                            disabled={Read::from(disabled_sig)}
                            on:click={move |_| native_clicks.set(native_clicks.get() + 1)}
                        >
                            "Native"
                        </Button>
                        <Button
                            aria:label="ReadPoly"
                            disabled={Read::from(disabled_sig)}
                            render={|part| view! { <view part={part} /> }}
                            on:click={move |_| poly_clicks.set(poly_clicks.get() + 1)}
                        >
                            "Poly"
                        </Button>
                        <button
                            aria:label="toggle-read-disabled"
                            on:click={move || disabled_sig.set(!disabled_sig.get())}
                        >"toggle"</button>
                        {doomed_node}
                        <button
                            aria:label="dispose-and-mount"
                            on:click={move || {
                                disposed_branch.set(false);
                                show_consumer.set(true);
                            }}
                        >"dispose"</button>
                        {consumer_node}
                    </view>
                }
            }
        })
        .expect("mount");

    let native = label_id(&runtime, "ReadNative");
    let poly = label_id(&runtime, "ReadPoly");
    runtime.click_node(native).expect("native click enabled");
    runtime.click_node(poly).expect("poly click enabled");
    assert_eq!(native_clicks.get(), 1);
    assert_eq!(poly_clicks.get(), 1);

    // 通过 Read::from(signal) 切换禁用：原生 disabled 与多态 aria-disabled/tab-index 都必须实时响应。
    runtime
        .click_label("toggle-read-disabled")
        .expect("set disabled=true");
    {
        let snap = snapshot(&runtime);
        let n = snap.find_label("ReadNative").expect("native");
        assert!(n.disabled(), "Read<bool> must update native disabled");
        let p = snap.find_label("ReadPoly").expect("poly");
        assert!(
            p.aria_disabled(),
            "Read<bool> must update poly aria-disabled"
        );
        assert_eq!(
            p.attr("tab-index").and_then(SnapshotAttr::as_bool),
            Some(false),
            "Read<bool> must update poly tab-index"
        );
    }
    let _ = runtime.click_node(native);
    let _ = runtime.click_node(poly);
    assert_eq!(native_clicks.get(), 1);
    assert_eq!(poly_clicks.get(), 1);

    // 卸载 doomed owner 后挂载消费方：Setup 读取已释放 Signal 不 panic，且多态 Button 与 Checkbox disabled 读故障均 fail-closed。
    runtime
        .click_label("dispose-and-mount")
        .expect("dispose and mount consumer without panic");
    {
        let snap = snapshot(&runtime);
        let stale_poly = snap
            .find_label("StalePolyDisabled")
            .expect("stale poly button");
        assert!(
            stale_poly.aria_disabled(),
            "faulting Read<bool> on polymorphic Button disabled gate must fail closed to aria-disabled"
        );
    }
    let stale_poly_id = label_id(&runtime, "StalePolyDisabled");
    let _ = runtime.click_node(stale_poly_id);
    assert_eq!(
        stale_poly_clicks.get(),
        0,
        "faulting Read<bool> on polymorphic Button must block click activation"
    );
    let check_id = label_id(&runtime, "StaleDisabledCheck");
    let _ = runtime.click_node(check_id);
    assert_eq!(
        checkbox_changes.get(),
        0,
        "faulting Read<bool> on Checkbox disabled gate must fail closed"
    );
}

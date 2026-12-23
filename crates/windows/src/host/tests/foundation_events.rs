//! 宿主层底层事件与状态同步回归测试：
//! - UIA `SetFocus` 同步 `focus_visible` 到场景；
//! - `aria-disabled` 拦截 UIA 交互写动作但保留 `SetFocus`；
//! - 键盘与右键剪贴板经 `on:copy`/`on:cut`/`on:paste` 冒泡、支持 `prevent_default` 与 `set_text`；
//! - 元素滚动容器派发 `on:scroll`/`on:scrollend`，且 `ElementGeometry.content_rect` 暴露 CSS 内容盒。

use super::support::{MAIN, leak, with_main};
use super::*;
use zenui_runtime::element_ref;

#[derive(Default)]
struct RecordingClipboard {
    text: Arc<Mutex<Option<String>>>,
    writes: Arc<Mutex<Vec<String>>>,
}

impl ClipboardProvider for RecordingClipboard {
    fn read_text(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(self.text.lock().expect("clip").clone())
    }

    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.writes.lock().expect("writes").push(text.to_owned());
        *self.text.lock().expect("clip") = Some(text.to_owned());
        Ok(())
    }
}

#[test]
fn uia_set_focus_syncs_focus_visible_into_scene() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 160), |_| {
                view! {
                    <view>
                        <button
                            aria:label="FocusTarget"
                            class="w-[100px] h-[32px] opacity-100 focus-visible:opacity-50"
                        >
                            "FocusTarget"
                        </button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    host.render().expect("initial render");

    let node = host
        .runtime
        .presentation()
        .expect("snap")
        .find_label("FocusTarget")
        .expect("btn")
        .id();
    assert!(
        !host.windows.get(MAIN).expect("win").keyboard_modality,
        "fresh window starts outside keyboard modality"
    );

    with_main(&mut host, |host, window| {
        window.foreground = Some(true);
        assert!(
            window
                .accessibility
                .enqueue_node(UiAction::SetFocus { node })
        );
        host.run_accessibility_actions(window)
    });
    assert!(
        host.windows.get(MAIN).expect("win").keyboard_modality,
        "UIA SetFocus must sync runtime FocusOrigin::Accessibility into host keyboard_modality"
    );
    host.render().expect("render after uia set_focus");
    let scene = host.scene(MAIN).expect("scene");
    let opacity = scene.node(node).expect("node").resolved_style().opacity();
    assert!(
        (opacity - 0.5).abs() < 0.02,
        "focus-visible:opacity-50 must activate after UIA SetFocus, got {opacity}"
    );

    // 模拟滚动条点击：宿主 `WM_LBUTTONDOWN` 清除 `keyboard_modality` 但不派发到 runtime，
    // 随后再次通过 UIA `SetFocus` 聚焦必须无条件恢复 `keyboard_modality` 与 `:focus-visible`。
    with_main(&mut host, |host, window| {
        window.keyboard_modality = false;
        window.paint_requested = true;
        bump_env_generation(window);
        assert!(
            window
                .accessibility
                .enqueue_node(UiAction::SetFocus { node })
        );
        host.run_accessibility_actions(window)
    });
    assert!(
        host.windows.get(MAIN).expect("win").keyboard_modality,
        "UIA SetFocus must restore keyboard_modality even when runtime focus_visible was already true"
    );
    host.render().expect("render after second uia set_focus");
    let opacity_after = host
        .scene(MAIN)
        .expect("scene")
        .node(node)
        .expect("node")
        .resolved_style()
        .opacity();
    assert!(
        (opacity_after - 0.5).abs() < 0.02,
        "focus-visible:opacity-50 must remain active after scrollbar-click + UIA SetFocus, got {opacity_after}"
    );
}

#[test]
fn read_only_cut_and_password_runtime_clipboard_never_clobber_or_leak() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 160), |_| {
                let ro = signal(String::from("locked"));
                let pw = signal(String::from("secret"));
                view! {
                    <view>
                        <text-input aria:label="ReadOnlyField" read-only={true} value={ro} />
                        <text-input aria:label="PasswordField" password={true} value={pw} />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    let clip_text = Arc::new(Mutex::new(Some(String::from("original"))));
    let clip_writes = Arc::new(Mutex::new(Vec::new()));
    host.set_clipboard_provider(RecordingClipboard {
        text: Arc::clone(&clip_text),
        writes: Arc::clone(&clip_writes),
    });
    host.render().expect("render");

    // 1. 只读输入框按 Ctrl+X：不得写入/覆盖剪贴板，也不得删字。
    host.runtime.focus("ReadOnlyField").expect("focus ro");
    let ro_node = host
        .runtime
        .presentation()
        .expect("snap")
        .find_label("ReadOnlyField")
        .expect("ro")
        .id();
    host.runtime.set_selection_node(ro_node, 0, 6).expect("sel");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert!(
        clip_writes.lock().expect("writes").is_empty(),
        "Ctrl+X on read-only input must never write to clipboard"
    );
    assert_eq!(
        clip_text.lock().expect("clip").as_deref(),
        Some("original"),
        "existing clipboard content must stay intact"
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snap")
            .node(ro_node)
            .expect("ro")
            .text_value(),
        Some("locked")
    );

    // 2. 直接调用公开 Runtime 剪贴板 API 访问密码输入：绝不泄漏明文或删除选区。
    let pw_node = host
        .runtime
        .presentation()
        .expect("snap")
        .find_label("PasswordField")
        .expect("pw")
        .id();
    host.runtime.set_selection_node(pw_node, 0, 6).expect("sel");
    let (_, copied) = host
        .runtime
        .dispatch_clipboard_node(pw_node, ClipboardAction::Copy, None)
        .expect("copy pw");
    assert_eq!(copied, None, "password Copy must never expose plaintext");
    let mut writer_called = false;
    let (_, cut) = host
        .runtime
        .dispatch_clipboard_cut_with_writer(pw_node, |_| {
            writer_called = true;
            true
        })
        .expect("cut pw");
    assert_eq!(cut, None, "password Cut must never expose plaintext");
    assert!(
        !writer_called,
        "password Cut must never invoke commit_write"
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snap")
            .node(pw_node)
            .expect("pw")
            .text_value(),
        Some("secret")
    );
}

#[test]
fn aria_disabled_blocks_uia_invoke_and_toggle_but_allows_set_focus() {
    let clicks = leak(AtomicUsize::new(0));
    let toggles = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 160), move |_| {
                view! {
                    <view>
                        <button
                            aria:label="SoftDisabledBtn"
                            aria:disabled={true}
                            on:click={move |_| {
                                clicks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            }}
                        >
                            "SoftDisabledBtn"
                        </button>
                        <checkbox
                            aria:label="SoftDisabledCheck"
                            aria:disabled={true}
                            checked={false}
                            on:change={move |_| {
                                toggles.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            }}
                        >
                            "SoftDisabledCheck"
                        </checkbox>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    host.render().expect("render");

    let snap = host.runtime.presentation().expect("snap");
    let btn = snap.find_label("SoftDisabledBtn").expect("btn").id();
    let chk = snap.find_label("SoftDisabledCheck").expect("chk").id();

    with_main(&mut host, |host, window| {
        window.foreground = Some(true);
        assert!(
            window
                .accessibility
                .enqueue_node(UiAction::Invoke { node: btn })
        );
        assert!(
            window
                .accessibility
                .enqueue_node(UiAction::Toggle { node: chk })
        );
        assert!(
            window
                .accessibility
                .enqueue_node(UiAction::SetFocus { node: btn })
        );
        host.run_accessibility_actions(window)
    });

    assert_eq!(
        clicks.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "aria-disabled button must reject UIA Invoke"
    );
    assert_eq!(
        toggles.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "aria-disabled checkbox must reject UIA Toggle"
    );
    assert_eq!(
        host.runtime.presentation().expect("snap").focus(),
        Some(btn),
        "aria-disabled control must remain focusable via UIA SetFocus"
    );
}

#[test]
fn clipboard_shortcuts_fire_on_copy_cut_paste_with_prevent_default_and_set_text() {
    let copied = leak(Mutex::new(Vec::<Option<String>>::new()));
    let cut_seen = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 160), move |_| {
                let value = signal(String::from("hello"));
                view! {
                    <view>
                        <text-input
                            aria:label="ClipField"
                            value={value}
                            on:input={move |text: String| value.set(text)}
                            on:copy={move |ev| {
                                copied.lock().expect("copied").push(ev.text().map(str::to_owned));
                                ev.set_text("COPIED_CUSTOM");
                            }}
                            on:cut={move |ev| {
                                cut_seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                ev.prevent_default();
                            }}
                            on:paste={move |ev| {
                                if ev.text() == Some("raw") {
                                    ev.set_text("REWRITTEN");
                                }
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    let clip_text = Arc::new(Mutex::new(None));
    let clip_writes = Arc::new(Mutex::new(Vec::new()));
    host.set_clipboard_provider(RecordingClipboard {
        text: Arc::clone(&clip_text),
        writes: Arc::clone(&clip_writes),
    });
    host.render().expect("render");

    host.runtime.focus("ClipField").expect("focus");
    let node = host
        .runtime
        .presentation()
        .expect("snap")
        .find_label("ClipField")
        .expect("field")
        .id();
    host.runtime.set_selection_node(node, 0, 5).expect("select");

    // Ctrl+C 触发 on:copy，写入处理器经 set_text 改写后的值。
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_C, false, true)
    });
    assert_eq!(
        copied.lock().expect("copied").as_slice(),
        &[Some("hello".to_owned())]
    );
    assert_eq!(
        clip_writes.lock().expect("writes").as_slice(),
        &["COPIED_CUSTOM"]
    );

    // Ctrl+X 触发 on:cut；prevent_default 阻止剪贴板写入与文本删除。
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_X, false, true)
    });
    assert_eq!(cut_seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        clip_writes.lock().expect("writes").as_slice(),
        &["COPIED_CUSTOM"],
        "prevent_default on cut must skip clipboard write"
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snap")
            .node(node)
            .expect("field")
            .text_value(),
        Some("hello"),
        "prevent_default on cut must preserve text"
    );

    // Ctrl+V 触发 on:paste，将处理器改写后的文本替换选区。
    *clip_text.lock().expect("clip") = Some(String::from("raw"));
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_V, false, true)
    });
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snap")
            .node(node)
            .expect("field")
            .text_value(),
        Some("REWRITTEN")
    );
}

#[test]
fn element_scroll_container_dispatches_scroll_and_scrollend_and_css_content_rect() {
    let events = leak(Mutex::new(Vec::<(&'static str, f32)>::new()));
    let content_dims = leak(Mutex::new(None::<(f32, f32)>));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                let scroller_ref = element_ref();
                view! {
                    <view class="flex flex-col">
                        <view
                            ref={scroller_ref}
                            aria:label="Scroller"
                            class="w-[120px] h-[80px] border-[4px] p-[10px] overflow-y-scroll flex flex-col"
                            on:scroll={move |ev| {
                                events.lock().expect("ev").push(("scroll", ev.scroll_y()));
                            }}
                            on:scrollend={move |ev| {
                                events.lock().expect("ev").push(("scrollend", ev.scroll_y()));
                            }}
                        >
                            <view class="h-[300px] shrink-0" />
                        </view>
                        <button
                            aria:label="ReadGeom"
                            on:click={move |_| {
                                if let Ok(Some(geom)) = scroller_ref.geometry() {
                                    let cr = geom.content_rect;
                                    *content_dims.lock().expect("dims") =
                                        Some((cr.width(), cr.height()));
                                }
                            }}
                        >
                            "ReadGeom"
                        </button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open");
    host.render().expect("initial render");

    let snap = host.runtime.presentation().expect("snap");
    let scroller = snap.find_label("Scroller").expect("scroller").id();
    let read_btn = snap.find_label("ReadGeom").expect("btn").id();

    // 确认 ElementGeometry.content_rect 扣除了 border(4+4) 与 padding(10+10)。
    host.runtime.click_node(read_btn).expect("click read");
    let (cw, ch) = content_dims.lock().expect("dims").expect("geometry synced");
    assert!(
        (cw - 92.0).abs() < 1.0 && (ch - 52.0).abs() < 1.0,
        "expected CSS content box 92x52 (120-28, 80-28), got {cw}x{ch}"
    );

    // 离散滚动后提交场景必须依次派发 on:scroll 与 on:scrollend。
    with_main(&mut host, |host, window| {
        host.scroll_container_to(window, Some(scroller), ScrollOffset::new(0, 60));
        Ok(())
    });
    host.render().expect("render after scroll");

    let recorded = events.lock().expect("ev").clone();
    assert_eq!(
        recorded,
        vec![("scroll", 60.0), ("scrollend", 60.0)],
        "discrete container scroll must emit scroll then scrollend with new offset"
    );
}

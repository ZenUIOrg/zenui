//! 组件引用、能力结算与关系语义在公共测试宿主上的端到端覆盖。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::{WindowSpec, view};
use zenui_test::TestApp;

#[test]
fn a_reference_scrolls_nested_containers_instead_of_the_window_root() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            move |_cx| {
                let target = element_ref();
                let scroll_target = target;
                view! {
                    <view>
                        <view
                            aria:label="outer-box"
                            class="absolute left-0 top-0 overflow-y-auto"
                            style:width={once(px(200.0))}
                            style:height={once(px(120.0))}
                        >
                            <view
                                aria:label="inner-box"
                                class="absolute left-0 top-24 overflow-y-auto"
                                style:width={once(px(150.0))}
                                style:height={once(px(48.0))}
                            >
                                <view
                                    aria:label="inner-filler"
                                    class="absolute left-0 top-0"
                                    style:width={once(px(100.0))}
                                    style:height={once(px(300.0))}
                                />
                                <button
                                    ref={target}
                                    aria:label="deep-target"
                                    class="absolute left-0 top-24"
                                    on:click={move || {}}
                                >"Deep"</button>
                            </view>
                        </view>
                        <button
                            aria:label="scroll"
                            on:click={move || {
                                let _ = scroll_target.scroll_into_view();
                            }}
                        >"Scroll"</button>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (inner, outer, deep) = {
        let snapshot = win.snapshot().expect("snapshot");
        (
            snapshot.find_label("inner-box").expect("inner").id(),
            snapshot.find_label("outer-box").expect("outer").id(),
            snapshot.find_label("deep-target").expect("deep").id(),
        )
    };
    assert_eq!(win.scroll_offset(), 0, "the window starts at the top");

    win.click("scroll").expect("scroll click");

    let scene = win.scene().expect("scene");
    assert!(
        scene
            .scroll_container(Some(inner))
            .expect("inner metrics")
            .offset()
            .y()
            > 0,
        "the nearest container reveals the referenced element"
    );
    assert!(
        scene
            .scroll_container(Some(outer))
            .expect("outer metrics")
            .offset()
            .y()
            > 0,
        "the outer container finishes the nested reveal"
    );
    assert_eq!(
        scene.scroll_offset(),
        0,
        "the window root does not scroll for a nested target"
    );
    let rect = scene.node(deep).expect("deep geometry").rect();
    for container in [inner, outer] {
        let padding = scene
            .scroll_container(Some(container))
            .expect("metrics")
            .padding_box();
        assert!(
            rect.y >= padding.y && rect.bottom() <= padding.bottom(),
            "the referenced element is visible inside its container"
        );
    }
}

#[test]
fn a_reference_scrolls_focuses_and_publishes_relations() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_cx| {
            let target = element_ref();
            let scroll_target = target;
            let focus_target = target;
            view! {
                <view style:height={once(px(2000.0))}>
                    <view aria:label="body" labelled-by={target} />
                    <view style:height={once(px(1500.0))} />
                    <button
                        ref={target}
                        aria:label="target"
                        on:click={move || {
                            let _ = scroll_target.scroll_into_view();
                        }}
                    >"Target"</button>
                    <button
                        aria:label="scroll"
                        on:click={move || {
                            let _ = scroll_target.scroll_into_view();
                        }}
                    >"Scroll"</button>
                    <button
                        aria:label="focus"
                        on:click={move || {
                            let _ = focus_target.focus();
                        }}
                    >"Focus"</button>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    assert_eq!(win.scroll_offset(), 0, "the window starts at the top");
    win.click("scroll").expect("scroll click");
    assert!(
        win.scroll_offset() > 0,
        "the test host applies the queued scroll request: {}",
        win.scroll_offset()
    );

    win.click("focus").expect("focus click");
    let snapshot = win.snapshot().expect("snapshot");
    let target = snapshot
        .find_label("target")
        .expect("the target button")
        .id();
    assert_eq!(snapshot.focus(), Some(target));

    let body = snapshot.find_label("body").expect("the referencing view");
    let semantics = body.semantics();
    assert_eq!(
        semantics
            .relations()
            .and_then(|relations| relations.labelled_by()),
        Some(target),
        "relations publish the resolved element identity"
    );
}

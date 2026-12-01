//! 组件引用、能力结算与关系语义在公共测试宿主上的端到端覆盖。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::{WindowSpec, view};
use zenui_test::TestApp;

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
            .and_then(|relations| relations.labelled_by())
            .and_then(|relation| relation.node()),
        Some(target),
        "relations publish the resolved element identity"
    );
}

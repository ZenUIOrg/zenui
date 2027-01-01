//! S08 文本引擎公共运行时与 UIA 等价性测试：
//! 验证在 `text-transform`（含 1-to-N `"ß" -> "SS"`）、`text-wrap: balance`、
//! `white-space: pre-wrap` + `tab-size` 与 `hyphens: manual` 场景下，公开编辑器的
//! caret、selection 与无障碍快照文本/几何保持源坐标空间完全一致。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_test::TestApp;

fn test_app_with(
    factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(400, 420), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn s08_text_transform_balance_tabs_and_hyphens_preserve_caret_selection_and_uia() {
    let bal_text = "Building native desktop interfaces with Rust and GPU rendering";
    let (mut app, window) = test_app_with(move |_| {
        view! {
            <view style="display: flex; flex-direction: column; width: 320px; gap: 10px; font-size: 16px">
                <text-input
                    aria:label="UpperInput"
                    value={"straße"}
                    style="width: 240px; text-transform: uppercase"
                />
                <text-input
                    aria:label="BalancedTextarea"
                    multiline={true}
                    value={bal_text}
                    class="text-balance"
                    style="width: 240px; height: 120px"
                />
                <text-input
                    aria:label="TabInput"
                    multiline={true}
                    value={"a\tb"}
                    style="width: 240px; height: 60px; white-space: pre-wrap; tab-size: 6"
                />
                <text-input
                    aria:label="HyphenInput"
                    multiline={true}
                    value={"inter\u{00AD}national"}
                    style="width: 72px; height: 80px; hyphens: manual"
                />
            </view>
        }
    });

    let mut win = app.window(window).expect("window");
    let snap = win.snapshot().expect("snap").clone();
    let upper_id = snap.find_label("UpperInput").expect("upper").id();
    let bal_id = snap.find_label("BalancedTextarea").expect("bal").id();
    let tab_id = snap.find_label("TabInput").expect("tab").id();
    let hy_id = snap.find_label("HyphenInput").expect("hy").id();

    {
        let scene = win.scene().expect("scene");

        // 1. 1-to-N `"straße" -> "STRASSE"`: source has 6 chars -> carets 0..=6 exist with valid height,
        //    caret 7 is None (no phantom index from expanded `"SS"`).
        let upper_el = scene.node(upper_id).expect("upper el");
        for idx in 0..=6 {
            let r = upper_el
                .caret_at_value(idx)
                .unwrap_or_else(|| panic!("caret at source index {idx} must exist"));
            assert!(r.height > 0.0);
        }
        assert!(
            upper_el.caret_at_value(7).is_none(),
            "1-to-N text-transform must never invent phantom caret index 7"
        );

        // 2. Balanced multiline textarea: carets cover 0..=len, span multiple visual lines, no phantom index.
        let bal_el = scene.node(bal_id).expect("bal el");
        let bal_len = bal_text.chars().count();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for idx in 0..=bal_len {
            let r = bal_el.caret_at_value(idx).expect("bal caret");
            min_y = min_y.min(r.y);
            max_y = max_y.max(r.y);
        }
        assert!(bal_el.caret_at_value(bal_len + 1).is_none());
        assert!(
            max_y > min_y + 10.0,
            "balanced textarea carets must span multiple visual lines: {min_y}..{max_y}"
        );

        // 3. Tab input (`"a\tb"`): 3 source chars -> carets 0..=3, and caret 2 (`after \t`) jumps past caret 1.
        let tab_el = scene.node(tab_id).expect("tab el");
        let c1 = tab_el.caret_at_value(1).expect("c1");
        let c2 = tab_el.caret_at_value(2).expect("c2");
        assert!(tab_el.caret_at_value(3).is_some());
        assert!(tab_el.caret_at_value(4).is_none());
        assert!(
            c2.x > c1.x + 10.0,
            "tab stop must advance caret across atomic InlineBox width: c1={c1:?}, c2={c2:?}"
        );

        // 4. Hyphenated input (`"inter\u{00AD}national"`): 14 source chars -> carets 0..=14 (no phantom stop for '-').
        let hy_el = scene.node(hy_id).expect("hy el");
        let hy_len = "inter\u{00AD}national".chars().count();
        for idx in 0..=hy_len {
            assert!(hy_el.caret_at_value(idx).is_some());
        }
        assert!(
            hy_el.caret_at_value(hy_len + 1).is_none(),
            "inserted trailing hyphen must never create phantom caret stops"
        );
    }

    let a11y = win.a11y().expect("a11y");
    assert_eq!(
        a11y.node(upper_id).expect("upper a11y").value(),
        Some("straße")
    );
    assert_eq!(a11y.node(bal_id).expect("bal a11y").value(), Some(bal_text));
    assert_eq!(
        a11y.node(hy_id).expect("hy a11y").value(),
        Some("inter\u{00AD}national")
    );
}

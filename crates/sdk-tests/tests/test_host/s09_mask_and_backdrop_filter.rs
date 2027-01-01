//! S09 公共测试宿主端到端测试：通过 `TestApp` + `view!` + Tailwind `backdrop-blur-md` /
//! `mask-t-from-50%` 验证公开 SDK 层布局、命中测试、`<overlay>` 玻璃浮层与 UIA 边界。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_render::Point;
use zenui_test::TestApp;

#[test]
fn s09_tailwind_backdrop_blur_and_mask_work_end_to_end_in_test_app() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(360, 260),
            |_| {
                view! {
                    <view style="width: 360px; height: 260px">
                        <view
                            aria:label="MaskedCard"
                            class="mask-t-from-50% mask-b-from-50% bg-blue-500"
                            style="position: absolute; left: 20px; top: 20px; width: 120px; height: 100px"
                        />
                        <overlay open={true} frame="window" hit-transparent={true}>
                            <view
                                aria:label="GlassModal"
                                class="backdrop-blur-md bg-white/30 rounded-xl"
                                style="position: absolute; left: 160px; top: 40px; width: 160px; height: 120px"
                            >
                                <view
                                    aria:label="FixedBadge"
                                    style="position: fixed; left: 12px; top: 14px; width: 24px; height: 24px"
                                />
                            </view>
                        </overlay>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");

    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("window");
    let (masked_id, glass_id, badge_id) = {
        let snap = win.snapshot().expect("snap");
        (
            snap.find_label("MaskedCard").expect("masked").id(),
            snap.find_label("GlassModal").expect("glass").id(),
            snap.find_label("FixedBadge").expect("badge").id(),
        )
    };

    let scene = win.scene().expect("scene");
    let masked_el = scene.node(masked_id).expect("masked el");
    assert!(masked_el.resolved_style().has_declared_mask());
    assert!(!masked_el.resolved_style().establishes_fixed_cb());
    assert_eq!(
        scene.hit_test(Point::new(80.0, 25.0)),
        Some(masked_id),
        "Tailwind mask-t-from-50% must not clip pointer hit testing"
    );

    let glass_el = scene.node(glass_id).expect("glass el");
    assert!(glass_el.resolved_style().has_declared_backdrop_filter());
    assert!(glass_el.resolved_style().establishes_fixed_cb());

    let badge_el = scene.node(badge_id).expect("badge el");
    // `backdrop-blur-md` establishes fixed CB for FixedBadge -> `(160 + 12, 40 + 14)`.
    assert_eq!(badge_el.rect().x, 172.0);
    assert_eq!(badge_el.rect().y, 54.0);
}

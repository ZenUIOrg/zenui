//! S01 PR 3 公共 `TestApp` 集成测试：验证 `:hover`/`:active` `InteractionPaths`
//! 级联响应、动态 `class={signal}` 变更与非法 token 回退诊断。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_test::TestApp;

#[component]
fn HoverButton() -> MountResult<MountPlan> {
    css! {
        .btn {
            background-color: #222222;
            width: 120px;
            height: 40px;
        }
        .btn:hover {
            background-color: #008800;
        }
        .btn:active {
            background-color: #ff0000;
        }
        .btn:hover .child {
            color: #ffff00;
        }
    }
    view! {
        <view class="btn" aria:label="HoverTarget">
            <text class="child" aria:label="HoverChild">"Hover me"</text>
        </view>
    }
}

#[test]
fn test_app_pointer_move_down_up_leave_drives_hover_and_active_cascade() {
    let mut app = TestApp::new();
    app.mount_headless(|| view! { <HoverButton /> })
        .expect("mount");

    let (target_id, child_id, center) = {
        let mut root = app.root();
        let snap = root.snapshot().expect("snapshot");
        let target_id = snap.find_label("HoverTarget").expect("target").id();
        let child_id = snap.find_label("HoverChild").expect("child").id();
        let scene = root.scene().expect("initial scene");
        let target = scene.node(target_id).expect("target node");
        assert_eq!(
            target.resolved_style().background(),
            Some(Color::Literal([0x22, 0x22, 0x22, 255]))
        );
        let rect = target.rect();
        (
            target_id,
            child_id,
            (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5),
        )
    };

    {
        let mut root = app.root();
        root.pointer_move(center.0, center.1).expect("pointer move");
        let scene = root.scene().expect("hovered scene");
        assert_eq!(
            scene
                .node(target_id)
                .expect("target")
                .resolved_style()
                .background(),
            Some(Color::Literal([0x00, 0x88, 0x00, 255])),
            ":hover rule activates on pointer_move"
        );
        assert_eq!(
            scene
                .node(child_id)
                .expect("child")
                .resolved_style()
                .text_color(),
            Some(Color::Literal([0xff, 0xff, 0x00, 255])),
            "descendant .btn:hover .child activates on ancestor hover"
        );
    }

    {
        let mut root = app.root();
        root.pointer_down(center.0, center.1).expect("pointer down");
        let scene = root.scene().expect("active scene");
        assert_eq!(
            scene
                .node(target_id)
                .expect("target")
                .resolved_style()
                .background(),
            Some(Color::Literal([0xff, 0x00, 0x00, 255])),
            ":active rule overrides :hover on pointer_down"
        );
    }

    {
        let mut root = app.root();
        root.pointer_up(center.0, center.1).expect("pointer up");
        let scene = root.scene().expect("released scene");
        assert_eq!(
            scene
                .node(target_id)
                .expect("target")
                .resolved_style()
                .background(),
            Some(Color::Literal([0x00, 0x88, 0x00, 255])),
            "pointer_up clears :active while preserving :hover"
        );
    }

    {
        let mut root = app.root();
        root.pointer_leave(0.0, 0.0).expect("pointer leave");
        let scene = root.scene().expect("left scene");
        assert_eq!(
            scene
                .node(target_id)
                .expect("target")
                .resolved_style()
                .background(),
            Some(Color::Literal([0x22, 0x22, 0x22, 255])),
            "pointer_leave clears :hover"
        );
    }
}

#[test]
fn test_app_dynamic_class_signal_updates_scene_and_retains_on_invalid_token() {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        let cls = signal("w-[100px] h-[40px] bg-[#112233]".to_owned());
        view! {
            <view>
                <view aria:label="DynBox" class={cls} />
                <button
                    aria:label="ToWide"
                    on:click={move || cls.set("w-[200px] h-[40px] bg-[#445566]".to_owned())}
                >"Wide"</button>
                <button
                    aria:label="ToBad"
                    on:click={move || cls.set("not-a-real-utility".to_owned())}
                >"Bad"</button>
            </view>
        }
    })
    .expect("mount");

    let box_id = app
        .root()
        .snapshot()
        .expect("snap")
        .find_label("DynBox")
        .expect("DynBox")
        .id();

    {
        let mut root = app.root();
        let scene = root.scene().expect("scene 1");
        let el = scene.node(box_id).expect("box 1");
        assert!((el.rect().width - 100.0).abs() < 0.01);
        assert_eq!(
            el.resolved_style().background(),
            Some(Color::Literal([0x11, 0x22, 0x33, 255]))
        );
    }

    app.root().click("ToWide").expect("click wide");
    {
        let mut root = app.root();
        let scene = root.scene().expect("scene 2");
        let el = scene.node(box_id).expect("box 2");
        assert!((el.rect().width - 200.0).abs() < 0.01);
        assert_eq!(
            el.resolved_style().background(),
            Some(Color::Literal([0x44, 0x55, 0x66, 255]))
        );
    }

    app.root().click("ToBad").expect("click bad");
    {
        let mut root = app.root();
        let scene = root.scene().expect("scene 3");
        let el = scene.node(box_id).expect("box 3");
        assert!(
            (el.rect().width - 200.0).abs() < 0.01,
            "invalid dynamic class keeps previous valid StyleSet width"
        );
        assert_eq!(
            el.resolved_style().background(),
            Some(Color::Literal([0x44, 0x55, 0x66, 255])),
            "invalid dynamic class keeps previous valid StyleSet background"
        );
    }
    let has_style_diag = app
        .into_runtime()
        .take_diagnostics()
        .iter()
        .any(|entry| matches!(entry, zenui::RuntimeDiagnostic::StyleUpdateFailed { .. }));
    assert!(
        has_style_diag,
        "invalid dynamic class records RuntimeDiagnostic::StyleUpdateFailed"
    );
}

#[test]
fn test_app_stationary_hover_layout_oscillation_locks_and_reports_once_then_unlocks_on_move() {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <view class="flex flex-col">
                <view
                    aria:label="EscapingHover"
                    class="w-[100px] h-[40px] bg-[#112233] hover:w-[10px] hover:bg-[#ff0000]"
                />
                <view
                    aria:label="StableTarget"
                    class="w-[100px] h-[40px] bg-[#223344] hover:bg-[#00ff00]"
                />
            </view>
        }
    })
    .expect("mount");

    let (esc_id, stable_id, esc_pt, stable_pt) = {
        let mut root = app.root();
        let snap = root.snapshot().expect("snap");
        let esc_id = snap.find_label("EscapingHover").expect("esc").id();
        let stable_id = snap.find_label("StableTarget").expect("stable").id();
        let scene = root.scene().expect("initial scene");
        let er = scene.node(esc_id).expect("esc node").rect();
        let sr = scene.node(stable_id).expect("stable node").rect();
        (
            esc_id,
            stable_id,
            (er.x + 60.0, er.y + 20.0),
            (sr.x + 20.0, sr.y + 20.0),
        )
    };

    // 1. 移到逃逸元素上：悬停触发两遍收敛检测 -> 锁定为非悬停态并发出 1 条诊断。
    {
        let mut root = app.root();
        root.pointer_move(esc_pt.0, esc_pt.1).expect("move 1");
        let scene = root.scene().expect("locked scene");
        assert_eq!(
            scene
                .node(esc_id)
                .expect("esc")
                .resolved_style()
                .background(),
            Some(Color::Literal([0x11, 0x22, 0x33, 255])),
            "oscillating hover locks stably to unhovered state"
        );
        let diags = root.take_hover_oscillation_diagnostics();
        assert_eq!(diags.len(), 1, "first oscillation records one diagnostic");
        assert_eq!(diags[0].initial_candidate(), Some(esc_id));
        assert_ne!(diags[0].locked_hover(), Some(esc_id));
    }

    // 2. 在同一静止坐标重复 pointer_move：零翻转、零重复诊断。
    {
        let mut root = app.root();
        root.pointer_move(esc_pt.0, esc_pt.1)
            .expect("stationary move");
        let scene = root.scene().expect("still locked");
        assert_eq!(
            scene
                .node(esc_id)
                .expect("esc")
                .resolved_style()
                .background(),
            Some(Color::Literal([0x11, 0x22, 0x33, 255]))
        );
        assert!(
            root.take_hover_oscillation_diagnostics().is_empty(),
            "stationary frames must not emit duplicate oscillation diagnostics"
        );
    }

    // 3. 移到稳定元素上：自动解锁并正常激活 :hover。
    {
        let mut root = app.root();
        root.pointer_move(stable_pt.0, stable_pt.1)
            .expect("move to stable");
        let scene = root.scene().expect("stable hover");
        assert_eq!(
            scene
                .node(stable_id)
                .expect("stable")
                .resolved_style()
                .background(),
            Some(Color::Literal([0x00, 0xff, 0x00, 255])),
            "moving pointer unlocks and activates hover on stable target"
        );
        assert!(root.take_hover_oscillation_diagnostics().is_empty());
    }
}

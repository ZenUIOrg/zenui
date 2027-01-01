//! S06 公共测试宿主（`TestApp` / `TestWindow::advance_motion`）端到端测试：
//! 1. 通用 `<view>` 与 `<overlay>` 上的统一 Presence `on:enterfinished` / `on:exitfinished` 生命周期交付；
//! 2. 静止指针下由动画过渡驱动的 hover-changes-layout 跨帧振荡有界收敛、锁定与诊断输出。

#![allow(unused_braces)]

use std::time::Duration;

use zenui::prelude::*;
use zenui_test::TestApp;

fn read_text(app: &mut TestApp, label: &str) -> String {
    let snap = app.root().snapshot().expect("snapshot");
    let el = snap.find_label(label).expect("label");
    el.text()
}

#[test]
fn s06_test_app_advance_motion_delivers_presence_enter_and_exit_events_on_generic_view() {
    #[component]
    fn GenericPresence() -> MountResult<MountPlan> {
        let visible = signal(true);
        let overlay_open = signal(true);
        let view_enter = signal(0u32);
        let ov_enter = signal(0u32);
        let ov_exit = signal(0u32);
        css! {
            .toast {
                width: 120px;
                height: 40px;
                opacity: 1;
                transition: opacity 200ms linear;
            }
            .toast[data-starting-style] {
                opacity: 0;
            }
            .toast[data-ending-style] {
                opacity: 0;
            }
        }
        view! {
            <view style="width: 300px; height: 200px">
                <button aria:label="ToggleToast" on:click={move || {
                    visible.set(!visible.get());
                    overlay_open.set(!overlay_open.get());
                }}>"Toggle"</button>
                <text aria:label="Counts">{move || format!("{},{},{}", view_enter.get(), ov_enter.get(), ov_exit.get())}</text>
                <Show when={move || visible.get()}>
                    <view
                        aria:label="Toast"
                        class="toast"
                        on:enterfinished={move |_event: &mut EnterFinishedEvent| {
                            view_enter.set(view_enter.get() + 1);
                        }}
                        on:exitfinished={move |_event: &mut ExitFinishedEvent| {}}
                    />
                </Show>
                <overlay
                    aria:label="PresenceOverlay"
                    open={overlay_open}
                    class="toast"
                    on:enterfinished={move |_event: &mut EnterFinishedEvent| {
                        ov_enter.set(ov_enter.get() + 1);
                    }}
                    on:exitfinished={move |_event: &mut ExitFinishedEvent| {
                        ov_exit.set(ov_exit.get() + 1);
                    }}
                />
            </view>
        }
    }

    let mut app = TestApp::new();
    app.mount_headless(|| view! { <GenericPresence /> })
        .expect("mount");

    // 首帧构建：通用 `<view>` 与 `<overlay>` 同步入场，尚未触发 on:enterfinished。
    {
        let mut root = app.root();
        let scene = root.scene().expect("initial scene");
        assert!(scene.is_animating());
    }
    assert_eq!(read_text(&mut app, "Counts"), "0,0,0");

    // 推进 220ms：入场完成，非 `<overlay>` 普通 `<view>` 与 `<overlay>` 均准确收到一次 `on:enterfinished`！
    {
        let scene = app
            .advance_motion(Duration::from_millis(220))
            .expect("enter done");
        assert!(!scene.is_animating());
    }
    assert_eq!(read_text(&mut app, "Counts"), "1,1,0");

    // 卸载 `<view>` 并关闭 `<overlay>`：两者退出幽灵在 200ms 内持续运行且不可交互。
    app.root().click("ToggleToast").expect("toggle off");
    {
        let mut root = app.root();
        let scene = root.scene().expect("exit start");
        assert!(scene.is_animating());
    }
    assert_eq!(read_text(&mut app, "Counts"), "1,1,0");

    {
        let scene = app
            .advance_motion(Duration::from_millis(100))
            .expect("exit mid");
        assert!(scene.is_animating());
    }
    assert_eq!(read_text(&mut app, "Counts"), "1,1,0");

    // 再推进 120ms：有限退场完成，停止调度；存活的 `<overlay>` 准确收到一次 `on:exitfinished`，
    // 已卸载的 `<view>` 幽灵干净退场且绝不调用已释放 owner 的闭包。
    {
        let scene = app
            .advance_motion(Duration::from_millis(120))
            .expect("exit done");
        assert!(!scene.is_animating());
    }
    assert_eq!(read_text(&mut app, "Counts"), "1,1,1");
}

#[test]
fn s06_stationary_pointer_animated_hover_layout_oscillation_converges_and_locks() {
    #[component]
    fn AnimatedHoverShrink() -> MountResult<MountPlan> {
        css! {
            .shrink {
                position: absolute;
                left: 0px;
                top: 0px;
                width: 100px;
                height: 40px;
                background-color: rgb(40, 90, 200);
                transition: width 200ms linear;
            }
            .shrink:hover {
                width: 40px;
                background-color: rgb(220, 40, 40);
            }
        }
        view! {
            <view style="position: relative; width: 300px; height: 200px">
                <button aria:label="ShrinkBtn" class="shrink">"S"</button>
            </view>
        }
    }

    let mut app = TestApp::new();
    app.mount_headless(|| view! { <AnimatedHoverShrink /> })
        .expect("mount");

    // 1. 将静止指针移入 x=70（位于 0..100 内、但位于 `:hover` 缩窄后的 0..40 之外）。
    app.root().pointer_move(70.0, 20.0).expect("move to 70,20");
    let btn_id = app
        .root()
        .snapshot()
        .expect("snap")
        .find_label("ShrinkBtn")
        .expect("btn")
        .id();
    {
        let mut root = app.root();
        let _ = root.scene().expect("hover start");
    }

    // 2. 保持指针完全静止，连续推进 20 帧（每帧 40ms，共 800ms）：
    //    元素从 100 缩到 <70 触发离开，再反弹回 >70，再次缩到 <70 形成重复周期（A -> None -> A -> None）时
    //    必须被跨帧振荡锁精准拦截，产出恰好 1 条 `HoverOscillationDiagnostic` 并锁定稳定，绝不无限往返翻转！
    let hover_red = Some(zenui::style::Color::Literal([220, 40, 40, 255]));
    let mut all_diags = Vec::new();
    let mut hover_flips = 0u32;
    let mut prev_hovered = true;
    for _ in 0..20 {
        let hovered = {
            let mut root = app.root();
            let scene = root
                .advance_motion(Duration::from_millis(40))
                .expect("step");
            scene
                .node(btn_id)
                .expect("btn")
                .resolved_style()
                .background()
                == hover_red
        };
        if hovered != prev_hovered {
            hover_flips += 1;
            prev_hovered = hovered;
        }
        all_diags.extend(app.root().take_hover_oscillation_diagnostics());
    }
    assert_eq!(
        all_diags.len(),
        1,
        "animated stationary hover oscillation must emit exactly one diagnostic and lock: {all_diags:?}"
    );
    assert!(
        hover_flips <= 3,
        "locked stationary hover must stop oscillating cleanly after one repeated cycle, observed {hover_flips} flips"
    );

    // 3. 移动指针到安全区域 (20, 20) 立即解锁并正常悬停。
    app.root()
        .pointer_move(20.0, 20.0)
        .expect("move to safe spot");
    let hovered_safe = {
        let mut root = app.root();
        let scene = root.scene().expect("safe scene");
        scene
            .node(btn_id)
            .expect("btn")
            .resolved_style()
            .background()
            == hover_red
    };
    assert!(
        hovered_safe,
        "moving pointer unlocks oscillation lock and hovers normally"
    );
}

#[test]
fn s06_stationary_pointer_single_finite_pass_by_does_not_false_lock() {
    #[component]
    fn FinitePassBy() -> MountResult<MountPlan> {
        css! {
            @keyframes pass-by {
                0% { left: 0px; }
                50% { left: 150px; }
                100% { left: 0px; }
            }
            .card {
                position: absolute;
                top: 0px;
                left: 0px;
                width: 100px;
                height: 40px;
                background-color: rgb(40, 90, 200);
                animation: pass-by 240ms linear 1 forwards;
            }
            .card:hover {
                background-color: rgb(220, 40, 40);
            }
        }
        view! {
            <view style="position: relative; width: 300px; height: 200px">
                <button aria:label="PassCard" class="card">"C"</button>
            </view>
        }
    }

    let mut app = TestApp::new();
    app.mount_headless(|| view! { <FinitePassBy /> })
        .expect("mount");
    app.root().pointer_move(50.0, 20.0).expect("move to 50,20");
    let card_id = app
        .root()
        .snapshot()
        .expect("snap")
        .find_label("PassCard")
        .expect("card")
        .id();
    let hover_red = Some(zenui::style::Color::Literal([220, 40, 40, 255]));

    // t=0: 命中卡片（A）。
    let h0 = app
        .root()
        .scene()
        .expect("s0")
        .node(card_id)
        .unwrap()
        .resolved_style()
        .background()
        == hover_red;
    assert!(h0, "card must start hovered at t=0");

    // t=120ms: 卡片滑离指针（None）。
    let h120 = app
        .advance_motion(Duration::from_millis(120))
        .expect("s120")
        .node(card_id)
        .unwrap()
        .resolved_style()
        .background()
        == hover_red;
    assert!(!h120, "card must unhover while slid away at t=120ms");

    // t=240ms: 卡片单次返回原位（A -> None -> A），不得触发振荡误锁！
    let h240 = app
        .advance_motion(Duration::from_millis(120))
        .expect("s240")
        .node(card_id)
        .unwrap()
        .resolved_style()
        .background()
        == hover_red;
    assert!(
        h240,
        "single finite A -> None -> A pass-by must resume hover without false lock"
    );
    let diags = app.root().take_hover_oscillation_diagnostics();
    assert!(
        diags.is_empty(),
        "single finite A -> None -> A pass-by must emit zero oscillation diagnostics: {diags:?}"
    );
}

//! 锚定 tooltip 的 headless 探针：放置、翻转/夹取与箭头几何。
//!
//! 运行：`cargo run -p zenui-render --example tooltip_probe --locked`。
//! 它只读取已提交快照与场景，不创建窗口或 GPU 资源；用于人工核对
//! `role="tooltip"`、`ResolvedPlacement`、`Scene::overlay_arrow` 与辅助功能
//! 控制类型。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_render::{Scene, Viewport, accessibility};

fn probe(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    let anchor = element_ref();
    view! {
        <view class="relative" aria:label="tooltip-probe">
            <button
                ref={anchor}
                aria:label="Hover target"
                style:width={once(px(120.0))}
            >"Hover target"</button>
            <overlay
                anchor={anchor}
                side="bottom"
                align="center"
                offset="6"
                role="tooltip"
                aria:label="Tip bottom"
            >
                <view
                    aria:label="tip-bottom-content"
                    style:width={once(px(120.0))}
                    style:height={once(px(40.0))}
                />
            </overlay>
            <overlay
                anchor={anchor}
                side="top"
                align="center"
                offset="6"
                role="tooltip"
                aria:label="Tip top"
            >
                <view
                    aria:label="tip-top-content"
                    style:width={once(px(120.0))}
                    style:height={once(px(40.0))}
                />
            </overlay>
            <overlay
                anchor={anchor}
                side="right"
                align="center"
                offset="6"
                role="tooltip"
                aria:label="Tip right"
            >
                <view
                    aria:label="tip-right-content"
                    style:width={once(px(120.0))}
                    style:height={once(px(40.0))}
                />
            </overlay>
            <overlay
                anchor={anchor}
                side="left"
                align="center"
                offset="6"
                role="tooltip"
                aria:label="Tip left"
            >
                <view
                    aria:label="tip-left-content"
                    style:width={once(px(120.0))}
                    style:height={once(px(40.0))}
                />
            </overlay>
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| probe(None)).expect("mount the tooltip probe");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(480.0, 320.0, 1.0).expect("viewport");
    let scene = Scene::build(&snapshot, viewport).expect("scene");

    println!("label        side     align   rect                     flip clamp arrow");
    for element in snapshot
        .elements()
        .filter(|element| element.tag() == "overlay")
    {
        let label = element
            .semantics()
            .label()
            .map(str::to_owned)
            .unwrap_or_else(|| String::from("<unlabelled overlay>"));
        let Some(placement) = scene.placement(element.id()) else {
            continue;
        };
        let rect = scene.node(element.id()).expect("overlay geometry").rect();
        let arrow = scene
            .overlay_arrow(element.id(), 10.0)
            .map(|arrow| format!("({:.0},{:.0})", arrow.center().x, arrow.center().y))
            .unwrap_or_else(|| String::from("none"));
        println!(
            "{label:<12} {:<8} {:<7} {:<24} {:<4} {:<5} {arrow}",
            format!("{:?}", placement.side()),
            format!("{:?}", placement.align()),
            format!(
                "({:.0},{:.0} {:.0}x{:.0})",
                rect.x, rect.y, rect.width, rect.height
            ),
            placement.flipped(),
            placement.clamped(),
        );
    }

    let tree = accessibility::build(&snapshot, &scene, "tooltip-probe", true);
    for label in ["Tip bottom", "Tip top", "Tip right", "Tip left"] {
        let node = tree
            .find_name(label)
            .expect("the open tooltip is published");
        println!("uia {label}: {:?}", node.control_type());
    }
}

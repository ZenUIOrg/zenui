//! 滑块组件的 headless 可见性探针：响应式百分比轨道、填充、thumb 与 UIA 范围值。
//!
//! 运行：`cargo run -p zenui-render --example slider_probe --locked`。
//! 它只读取已提交快照与场景，不创建窗口或 GPU 资源；用于人工核对组件
//! 在 LTR/RTL 与垂直布局下的几何、值文本与辅助功能投影。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::{NodeId, SnapshotNode};
use zenui::shadcn::Slider;
use zenui::style::Direction;
use zenui::ui::{SliderFormat, SliderOrientation};
use zenui_render::{InteractionPaths, Scene, SceneEnv, Viewport, accessibility};

fn probe(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-4 w-64 p-4">
            <Slider
                value={30.0}
                min={0.0}
                max={100.0}
                step={1.0}
                thumb_labels={vec![String::from("Volume")]}
            />
            <view class="h-32">
                <Slider
                    value={40.0}
                    min={0.0}
                    max={100.0}
                    step={10.0}
                    orientation={SliderOrientation::Vertical}
                    thumb_labels={vec![String::from("Gain")]}
                />
            </view>
            <Slider
                value={(20.0, 80.0)}
                min={0.0}
                max={100.0}
                step={5.0}
                format={SliderFormat::new(|value| format!("{value}%"))}
                thumb_labels={vec![
                    String::from("Price minimum"),
                    String::from("Price maximum"),
                ]}
            />
            <Slider
                value={70.0}
                min={0.0}
                max={100.0}
                step={1.0}
                direction={Direction::Rtl}
                thumb_labels={vec![String::from("RTL volume")]}
            />
        </view>
    }
}

fn find_parent(node: &SnapshotNode, target: NodeId, parent: Option<NodeId>) -> Option<NodeId> {
    let SnapshotNode::Element(element) = node else {
        return None;
    };
    if element.id() == target {
        return parent;
    }
    element
        .children()
        .find_map(|child| find_parent(child, target, Some(element.id())))
}

fn track_of(snapshot: &zenui::presentation::PresentationSnapshot, label: &str) -> Option<NodeId> {
    let thumb = snapshot.find_label(label)?.id();
    snapshot
        .roots()
        .iter()
        .find_map(|root| find_parent(root, thumb, None))
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| probe(None)).expect("mount the slider probe");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(480.0, 420.0, 1.0).expect("viewport");
    let scene = Scene::build(&snapshot, viewport).expect("scene");
    let tree = accessibility::build(&snapshot, &scene, "slider-probe", true);

    println!(
        "{:<14} {:<8} {:<22} {:<22} {:<6} step",
        "label", "control", "thumb", "track", "value"
    );
    for label in [
        "Volume",
        "Gain",
        "Price minimum",
        "Price maximum",
        "RTL volume",
    ] {
        let Some(node) = tree.find_name(label) else {
            println!("{label:<14} <missing>");
            continue;
        };
        let rect = node.rect();
        let track = track_of(&snapshot, label)
            .and_then(|id| scene.node(id))
            .map(|element| element.rect());
        let (value, step) = node
            .range_value()
            .map(|range| (range.value(), range.step()))
            .unwrap_or((f64::NAN, None));
        let track = track.map_or_else(
            || String::from("<none>"),
            |rect| {
                format!(
                    "({:.0},{:.0} {:.0}x{:.0})",
                    rect.x, rect.y, rect.width, rect.height
                )
            },
        );
        println!(
            "{label:<14} {:<8?} ({:.0},{:.0} {:.0}x{:.0})  {track:<22} {value:<6.0} {step:<8?}",
            node.control_type(),
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        );
    }

    let env = SceneEnv::default().with_direction(Direction::Rtl);
    let rtl = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
        .expect("rtl scene");
    println!("\nRTL 场景（行顺序镜像）：");
    for label in ["Volume", "Price minimum", "Price maximum", "RTL volume"] {
        let id = snapshot
            .find_label(label)
            .unwrap_or_else(|| panic!("labelled slider `{label}`"))
            .id();
        let rect = rtl.node(id).expect("slider geometry").rect();
        println!(
            "{label:<14} x={:.0} width={:.0} direction={:?}",
            rect.x,
            rect.width,
            rtl.direction()
        );
    }
}

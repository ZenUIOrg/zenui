//! `ToastHost` 的挂载：角位锚点、单一堆叠 overlay 与固定 lane 分支。
//!
//! anchor 是最近定位祖先角上的零尺寸元素，overlay 以 `top`/`bottom` 边向
//! 窗口内部展开；每条 toast 是一个独立 lane 的 `Show` 分支，存活期间不移动，
//! 因此实时区域节点身份稳定。lane 的可见性、文本与礼貌级别都来自控制器
//! 的 signal，组件不持有队列状态。

use std::sync::LazyLock;

use zenui_behavior::kernel::ChangeSource;
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{
    ClickEvent, FocusEvent, Memo, MountPlan, MountResult, PointerEvent, Read, Signal, element_ref,
    memo,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, StyleDeclaration, em, parse_class_literal, token::ColorToken};
use zenui_view::{
    BlurEvent, PlanNode, WindowClosedEvent, WindowHiddenEvent, attr, keyed_attr, on_blur, on_click,
    on_click0, on_focus, on_pointer_enter, on_pointer_leave, on_window_closed, on_window_hidden,
    semantic_label, semantic_relation, semantic_role, show, style_background, style_width,
    styled_element, styled_element_with_ref,
};

use super::ToastQueue;
use super::controller::ToastSlot;

const ANCHOR_TOP_LEFT: &str = "absolute top-2 left-2 w-0 h-0";
const ANCHOR_TOP_RIGHT: &str = "absolute top-2 right-2 w-0 h-0";
const ANCHOR_BOTTOM_LEFT: &str = "absolute bottom-2 left-2 w-0 h-0";
const ANCHOR_BOTTOM_RIGHT: &str = "absolute bottom-2 right-2 w-0 h-0";
const OVERLAY_CLASSES: &str = "z-toast transition-fast";
const COLUMN_CLASSES: &str = "flex flex-col gap-2";
const ITEM_CLASSES: &str = "flex flex-row items-center gap-2 bg-surface text-default border border-default rounded-md shadow-md p-3";
const ACCENT_CLASSES: &str = "self-stretch rounded-full";
const TEXT_CLASSES: &str = "flex flex-col gap-1 flex-1";
const TITLE_CLASSES: &str = "text-sm font-semibold text-default";
const DESCRIPTION_CLASSES: &str = "text-sm text-muted";
const ACTION_CLASSES: &str = "px-2 py-1 rounded-sm bg-control text-default border-0 hover:bg-control-hover focus-visible:ring";
const CLOSE_CLASSES: &str =
    "p-1 rounded-sm bg-surface text-default border-0 hover:bg-control focus-visible:ring";
const ICON_CLASSES: &str = "w-4 h-4";

static OVERLAY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(OVERLAY_CLASSES));
static COLUMN_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(COLUMN_CLASSES));
static ITEM_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ITEM_CLASSES));
static ACCENT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ACCENT_CLASSES));
static TEXT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TEXT_CLASSES));
static TITLE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TITLE_CLASSES));
static DESCRIPTION_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(DESCRIPTION_CLASSES));
static ACTION_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ACTION_CLASSES));
static CLOSE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CLOSE_CLASSES));
static ICON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ICON_CLASSES));
static ANCHOR_TOP_LEFT_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ANCHOR_TOP_LEFT));
static ANCHOR_TOP_RIGHT_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ANCHOR_TOP_RIGHT));
static ANCHOR_BOTTOM_LEFT_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ANCHOR_BOTTOM_LEFT));
static ANCHOR_BOTTOM_RIGHT_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ANCHOR_BOTTOM_RIGHT));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal toast class literal {classes:?}: {errors:?}")
    })
}

/// 角位堆叠的 toast 宿主。
///
/// 控制器创建一次队列，组件渲染固定 lane；把宿主挂到窗口根或全页定位容器
/// 即可得到窗口级角位。一个队列只应挂载一个宿主：每个 lane 是一个实时区域，
/// 重复挂载会让同一段文本被重复公告。宿主挂载时把队列的计时器登记为当前
/// owner 的 runtime 截止来源；自动消失由宿主 tick 驱动，组件不读系统时间，
/// 也没有应用侧 `advance`。
#[component(root = ::zenui_runtime)]
pub fn ToastHost(controller: ToastQueue) -> MountResult<MountPlan> {
    controller.register_timer_source()?;
    let options = controller.options();
    let anchor_ref = element_ref();
    let mut nodes = Vec::with_capacity(2);
    // 窗口事实挂在始终存活的角位宿主上：可见 lane、排队项与计时器都由
    // 同一个队列收束，不把 Toast 注册成 popup。
    let hidden_queue = controller.clone();
    let closed_queue = controller.clone();
    nodes.push(styled_element_with_ref(
        "view",
        anchor_ref,
        vec![
            semantic_role(Role::Spacer),
            on_window_hidden(move |_event: &mut WindowHiddenEvent| hidden_queue.window_hidden()),
            on_window_closed(move |_event: &mut WindowClosedEvent| closed_queue.window_closed()),
        ],
        anchor_styles(options.placement_value()),
        Vec::new(),
        Vec::new(),
    ));
    let lanes = controller.slots();
    let mut items = Vec::with_capacity(lanes.len());
    for lane in lanes {
        items.push(lane_branch(controller.clone(), lane));
    }
    let column = styled_element(
        "view",
        Vec::new(),
        COLUMN_STYLES.as_slice(),
        vec![style_width(Read::Static(em(20.0)))],
        items,
    );
    let overlay = styled_element(
        "overlay",
        vec![
            keyed_attr("open", AttrKey::Open, controller.any_visible_read()),
            keyed_attr(
                "side",
                AttrKey::Side,
                options.placement_value().side().name(),
            ),
            keyed_attr(
                "align",
                AttrKey::Align,
                options
                    .placement_value()
                    .align(options.direction_value())
                    .name(),
            ),
            keyed_attr("offset", AttrKey::Offset, Read::Static(String::from("0"))),
            keyed_attr("collision", AttrKey::Collision, "clamp"),
            semantic_relation(AttrKey::Anchor, anchor_ref),
            // Toast 的锚点是布局 lane，不是跟随目标；窗口隐藏由行为队列
            // 自己取消计时，不需要锚点可见性或锚点丢失事实。
            keyed_attr("anchor-facts", AttrKey::AnchorFacts, "none"),
        ],
        OVERLAY_STYLES.as_slice(),
        Vec::new(),
        vec![column],
    );
    nodes.push(overlay);
    Ok(MountPlan::new(nodes))
}

fn anchor_styles(placement: super::ToastPlacement) -> &'static [StyleDeclaration] {
    match placement {
        super::ToastPlacement::TopLeft => ANCHOR_TOP_LEFT_STYLES.as_slice(),
        super::ToastPlacement::TopRight => ANCHOR_TOP_RIGHT_STYLES.as_slice(),
        super::ToastPlacement::BottomLeft => ANCHOR_BOTTOM_LEFT_STYLES.as_slice(),
        super::ToastPlacement::BottomRight => ANCHOR_BOTTOM_RIGHT_STYLES.as_slice(),
    }
}

fn lane_branch(queue: ToastQueue, lane: Signal<Option<ToastSlot>>) -> PlanNode {
    let occupied = memo(move || lane.get().is_some());
    show(
        occupied,
        move || Ok(MountPlan::new(vec![toast_item(queue.clone(), lane)])),
        None,
    )
}

fn toast_item(queue: ToastQueue, lane: Signal<Option<ToastSlot>>) -> PlanNode {
    let title = memo(move || {
        lane.get()
            .map(|slot| slot.title().to_owned())
            .unwrap_or_default()
    });
    let description = memo(move || {
        lane.get()
            .and_then(|slot| slot.description().map(str::to_owned))
            .unwrap_or_default()
    });
    let has_description = memo(move || {
        lane.get()
            .and_then(|slot| slot.description().map(|text| !text.trim().is_empty()))
            .unwrap_or(false)
    });
    let role = memo(move || {
        lane.get()
            .map(|slot| slot.politeness().role())
            .unwrap_or(Role::Status)
    });
    let accent = memo(move || {
        let token = lane
            .get()
            .map_or(ColorToken::Info, |slot| slot.variant().color());
        Color::Token(token)
    });
    let action_label = memo(move || {
        lane.get()
            .and_then(|slot| slot.action_label().map(str::to_owned))
            .unwrap_or_default()
    });
    let has_action = memo(move || lane.get().is_some_and(|slot| slot.action_label().is_some()));

    let mut attrs = vec![
        semantic_role(Read::from(role)),
        on_pointer_enter({
            let queue = queue.clone();
            move |_event: &mut PointerEvent| {
                if let Some(slot) = lane.get() {
                    queue.hover(slot.id(), true);
                }
            }
        }),
        on_pointer_leave({
            let queue = queue.clone();
            move |_event: &mut PointerEvent| {
                if let Some(slot) = lane.get() {
                    queue.hover(slot.id(), false);
                }
            }
        }),
    ];
    attrs.shrink_to_fit();

    let accent_bar = styled_element(
        "view",
        Vec::new(),
        ACCENT_STYLES.as_slice(),
        vec![
            style_background(accent),
            style_width(Read::Static(zenui_style::px(3.0))),
        ],
        Vec::new(),
    );
    let title_node = styled_element(
        "text",
        Vec::new(),
        TITLE_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::from(title))],
    );
    let description_node = show(
        has_description,
        {
            move || {
                Ok(MountPlan::new(vec![styled_element(
                    "text",
                    Vec::new(),
                    DESCRIPTION_STYLES.as_slice(),
                    Vec::new(),
                    vec![PlanNode::Text(Read::from(description))],
                )]))
            }
        },
        None,
    );
    let text_column = styled_element(
        "view",
        Vec::new(),
        TEXT_STYLES.as_slice(),
        Vec::new(),
        vec![title_node, description_node],
    );
    let action_button = show(
        has_action,
        {
            let queue = queue.clone();
            move || {
                Ok(MountPlan::new(vec![action_button(
                    queue.clone(),
                    lane,
                    action_label,
                )]))
            }
        },
        None,
    );
    let close_button = close_button(queue, lane);
    styled_element(
        "view",
        attrs,
        ITEM_STYLES.as_slice(),
        Vec::new(),
        vec![accent_bar, text_column, action_button, close_button],
    )
}

fn action_button(
    queue: ToastQueue,
    lane: Signal<Option<ToastSlot>>,
    label: Memo<String>,
) -> PlanNode {
    let attrs = vec![
        semantic_label(Read::from(label)),
        on_click0({
            let queue = queue.clone();
            move || {
                if let Some(slot) = lane.get() {
                    queue.invoke_action(slot.id());
                }
            }
        }),
        on_focus({
            let queue = queue.clone();
            move |_event: &mut FocusEvent| {
                if let Some(slot) = lane.get() {
                    queue.focus(slot.id(), true);
                }
            }
        }),
        on_blur({
            let queue = queue.clone();
            move |_event: &mut BlurEvent| {
                if let Some(slot) = lane.get() {
                    queue.focus(slot.id(), false);
                }
            }
        }),
    ];
    styled_element(
        "button",
        attrs,
        ACTION_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::from(label))],
    )
}

fn close_button(queue: ToastQueue, lane: Signal<Option<ToastSlot>>) -> PlanNode {
    let attrs = vec![
        semantic_label(Read::Static(String::from("Dismiss notification"))),
        on_click({
            let queue = queue.clone();
            move |event: &mut ClickEvent| {
                if let Some(slot) = lane.get() {
                    let source = ChangeSource::of_input(event.source(), event.pointer_type());
                    queue.dismiss_pressed_with_source(slot.id(), Some(source));
                }
            }
        }),
        on_focus({
            let queue = queue.clone();
            move |_event: &mut FocusEvent| {
                if let Some(slot) = lane.get() {
                    queue.focus(slot.id(), true);
                }
            }
        }),
        on_blur({
            move |_event: &mut BlurEvent| {
                if let Some(slot) = lane.get() {
                    queue.focus(slot.id(), false);
                }
            }
        }),
    ];
    styled_element(
        "button",
        attrs,
        CLOSE_STYLES.as_slice(),
        Vec::new(),
        vec![styled_element(
            "icon",
            vec![attr("name", "x")],
            ICON_STYLES.as_slice(),
            Vec::new(),
            Vec::new(),
        )],
    )
}

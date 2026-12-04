//! `Popover` 的挂载：触发器、dismiss 层与锚定面板。
//!
//! 组件只描述结构并把可观察事件交给控制器；打开状态、dismiss 顺序与焦点
//! 恢复由 C05 弹层栈拥有。dismiss 层是覆盖最近定位祖先（通常是窗口根）
//! 的透明页面元素，按下它产生一次外点关闭；面板与触发器仍正常参与布局、
//! 命中和辅助功能树。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{
    Children, ChildrenFactory, ElementRef, FocusEvent, KeyEvent, MountPlan, MountResult,
    PointerEvent, Read, element_ref, mount_cx,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, BlurEvent, PlanNode, WindowClosedEvent,
    WindowHiddenEvent, attr, child, keyed_attr, on_anchor_lost, on_anchor_visibility, on_blur,
    on_click0, on_focus, on_keydown, on_keydown_bubble, on_pointer_down, on_pointer_enter,
    on_pointer_leave, on_window_closed, on_window_hidden, semantic_label, semantic_relation,
    semantic_role, semantic_state, show, styled_element, styled_element_with_ref,
};

use super::PopoverController;
use super::options::PopoverOptions;
use zenui_style::vocabulary::PlacementSide;

const TRIGGER_CLASSES: &str = "rounded-sm focus-visible:ring z-overlay";
const PANEL_CLASSES: &str =
    "flex-col gap-2 bg-surface text-default border border-default rounded-md shadow-lg p-3";
const PANEL_MODAL_CLASSES: &str =
    "flex-col gap-2 bg-surface text-default border border-default rounded-lg shadow-lg p-4";
// 左/右放置的箭头贴物理边，不能使用逻辑 `self-start`/`self-end`：列容器的
// 逻辑交叉轴在 RTL 中会翻到另一侧。面板因此建立包含块，并为箭头预留顶部
// 内边距。
const PANEL_ARROW_CLASSES: &str = "relative flex-col gap-2 bg-surface text-default border border-default rounded-md shadow-lg p-3 pt-8";
const PANEL_MODAL_ARROW_CLASSES: &str = "relative flex-col gap-2 bg-surface text-default border border-default rounded-lg shadow-lg p-4 pt-8";
const DISMISS_CLASSES: &str = "absolute inset-0 z-overlay";
const OVERLAY_CLASSES: &str = "z-overlay transition-fast";
// 声明关闭进出场时根不携带过渡，场景据此直接呈现最终状态；与 Sheet 的
// `transition-none` 变体使用同一条路径。
const OVERLAY_STILL_CLASSES: &str = "z-overlay transition-none";
const ARROW_VERTICAL: &str = "w-4 h-4 text-muted self-center";
const ARROW_LEFT: &str = "absolute top-2 left-2 w-4 h-4 text-muted";
const ARROW_RIGHT: &str = "absolute top-2 right-2 w-4 h-4 text-muted";

static TRIGGER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TRIGGER_CLASSES));
static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_CLASSES));
static PANEL_MODAL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(PANEL_MODAL_CLASSES));
static PANEL_ARROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(PANEL_ARROW_CLASSES));
static PANEL_MODAL_ARROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(PANEL_MODAL_ARROW_CLASSES));
static DISMISS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(DISMISS_CLASSES));
static OVERLAY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(OVERLAY_CLASSES));
static OVERLAY_STILL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(OVERLAY_STILL_CLASSES));
static ARROW_VERTICAL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ARROW_VERTICAL));
static ARROW_LEFT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ARROW_LEFT));
static ARROW_RIGHT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ARROW_RIGHT));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal popover class literal {classes:?}: {errors:?}")
    })
}

/// 一次挂载的输入；`Popover` 与 `Popconfirm` 共用同一份结构。
pub(crate) struct PopoverSpec {
    /// 面板的可访问名称。
    pub label: String,
    /// 触发器的可访问名称。
    pub trigger_label: String,
    /// 触发器视觉内容。
    pub trigger: ChildrenFactory,
    /// 面板内容。
    pub children: Children,
    /// 面板角色；`None` 时按模态选项选择 `group` 或 `dialog`。
    pub role: Option<Role>,
    /// 打开时的初始焦点；`None` 时聚焦面板根。
    pub initial_focus: Option<ElementRef>,
}

/// 锚定 popover：点击、悬停或聚焦触发器打开的浮层面板。
///
/// 非模态 popover 不建立焦点陷阱；开启 [`PopoverOptions::modal`] 后由 B07
/// 的 `dialog` + `modal` 作用域接管焦点遍历与背景 inert，组件不实现第二套
/// 作用域。外点按下由 dismiss 层产生一次 `OutsidePress`；Escape 在触发器与
/// 面板子树内的任意焦点位置关闭最上层 popover。焦点离开关闭与锚点可见性
/// 由宿主经控制器送入，组件不读取几何。
#[component(root = ::zenui_runtime)]
pub fn Popover(
    label: impl Into<String>,
    trigger_label: impl Into<String>,
    trigger: impl Into<ChildrenFactory>,
    controller: PopoverController,
    children: impl Into<Children>,
) -> MountResult<MountPlan> {
    let label = label.into();
    let trigger_label = trigger_label.into();
    if label.trim().is_empty() || trigger_label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("Popover"));
    }
    mount_popover(
        &controller,
        PopoverSpec {
            label,
            trigger_label,
            trigger: trigger.into(),
            children: children.into(),
            role: None,
            initial_focus: None,
        },
    )
}

/// 挂载一个控制器驱动的 popover 结构。
pub(crate) fn mount_popover(
    controller: &PopoverController,
    spec: PopoverSpec,
) -> MountResult<MountPlan> {
    let PopoverSpec {
        label,
        trigger_label,
        trigger,
        children,
        role,
        initial_focus,
    } = spec;
    let options = controller.options();
    let open = controller.open_read();
    let trigger_ref = element_ref();
    let panel_ref = element_ref();
    let mut cx = mount_cx()?;
    let token = controller.attach(trigger_ref, panel_ref, initial_focus);
    let cleanup_controller = controller.clone();
    cx.on_cleanup(move || cleanup_controller.detach(token))?;

    let trigger_node = build_trigger(
        controller,
        trigger,
        &trigger_label,
        trigger_ref,
        panel_ref,
        open.clone(),
        &options,
    );
    let dismiss = options.dismisses_on_outside_press().then(|| {
        show(
            open.clone(),
            {
                let controller = controller.clone();
                move || {
                    Ok(MountPlan::new(vec![build_dismiss_layer(
                        controller.clone(),
                    )]))
                }
            },
            None,
        )
    });
    let overlay = build_panel(
        controller,
        &label,
        &options,
        trigger_ref,
        panel_ref,
        open,
        role,
        children,
    );
    let mut nodes = Vec::with_capacity(3);
    if let Some(dismiss) = dismiss {
        nodes.push(dismiss);
    }
    nodes.push(trigger_node);
    nodes.push(overlay);
    Ok(MountPlan::new(nodes))
}

fn build_trigger(
    controller: &PopoverController,
    trigger: ChildrenFactory,
    label: &str,
    trigger_ref: ElementRef,
    panel_ref: ElementRef,
    open: Read<bool>,
    options: &PopoverOptions,
) -> PlanNode {
    let hover = options
        .triggers_value()
        .contains(super::options::PopoverTrigger::HOVER);
    let mut attrs = vec![
        semantic_label(Read::Static(label.to_owned())),
        semantic_state(AttrKey::Expanded, open),
        semantic_relation(AttrKey::Controls, panel_ref),
        on_click0({
            let controller = controller.clone();
            move || controller.trigger_click()
        }),
        on_focus({
            let controller = controller.clone();
            move |_event: &mut FocusEvent| controller.trigger_focused()
        }),
        on_keydown({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.trigger_keydown(event.key()) {
                    event.consume();
                }
            }
        }),
        on_keydown_bubble({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.trigger_keydown(event.key()) {
                    event.consume();
                }
            }
        }),
        on_pointer_enter({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| {
                if hover {
                    controller.trigger_pointer_enter();
                }
            }
        }),
        on_pointer_leave({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| {
                if hover {
                    controller.trigger_pointer_leave();
                }
            }
        }),
        // 窗口事实挂在始终存活的触发器上；面板可以处于关闭或等待打开。
        on_window_hidden({
            let controller = controller.clone();
            move |_event: &mut WindowHiddenEvent| controller.window_hidden()
        }),
        on_window_closed({
            let controller = controller.clone();
            move |_event: &mut WindowClosedEvent| controller.window_closed()
        }),
    ];
    attrs.shrink_to_fit();
    styled_element_with_ref(
        "button",
        trigger_ref,
        attrs,
        TRIGGER_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Factory(trigger)],
    )
}

/// 外点 dismiss 层：覆盖最近定位祖先的透明元素，按下即产生一次外点关闭。
///
/// 供复用弹层栈但自带触发器结构的组件（例如日期选择器）使用。
pub(crate) fn outside_press_layer(controller: &PopoverController) -> PlanNode {
    build_dismiss_layer(controller.clone())
}

fn build_dismiss_layer(controller: PopoverController) -> PlanNode {
    let attrs = vec![
        semantic_role(Role::Spacer),
        on_pointer_down(move |event: &mut PointerEvent| {
            controller.outside_press();
            event.consume();
        }),
    ];
    styled_element(
        "view",
        attrs,
        DISMISS_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "the panel reads one option group plus the two refs; grouping them would only move the same fields"
)]
fn build_panel(
    controller: &PopoverController,
    label: &str,
    options: &PopoverOptions,
    trigger_ref: ElementRef,
    panel_ref: ElementRef,
    open: Read<bool>,
    role: Option<Role>,
    children: Children,
) -> PlanNode {
    let mut attrs = vec![
        keyed_attr("open", AttrKey::Open, open),
        keyed_attr("side", AttrKey::Side, options.side_value().name()),
        keyed_attr("align", AttrKey::Align, options.align_value().name()),
        keyed_attr(
            "offset",
            AttrKey::Offset,
            Read::Static(format!("{}", options.offset_value())),
        ),
        keyed_attr(
            "collision",
            AttrKey::Collision,
            options.collision_value().name(),
        ),
        semantic_relation(AttrKey::Anchor, trigger_ref),
        // 锚点事实槽必须挂在声明 anchor 关系的轻量 overlay 根上；根在
        // `open=false` 时仍挂载，等待打开与关闭阶段都能收到事实。
        on_anchor_visibility({
            let controller = controller.clone();
            move |event: &mut AnchorVisibilityEvent| controller.anchor_visible(event.visible())
        }),
        on_anchor_lost({
            let controller = controller.clone();
            move |_event: &mut AnchorLostEvent| controller.anchor_lost()
        }),
    ];
    attrs.shrink_to_fit();
    let mut panel_attrs = vec![
        semantic_label(Read::Static(label.to_owned())),
        semantic_role(role.unwrap_or(if options.is_modal() {
            Role::Dialog
        } else {
            Role::Group
        })),
        keyed_attr("tab-index", AttrKey::TabIndex, -1_i32),
        on_focus(|_event: &mut FocusEvent| {}),
        on_blur(|_event: &mut BlurEvent| {}),
        on_keydown({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.panel_keydown(event.key()) {
                    event.consume();
                }
            }
        }),
        on_keydown_bubble({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.panel_keydown(event.key()) {
                    event.consume();
                }
            }
        }),
        on_pointer_enter({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| controller.panel_pointer_enter()
        }),
        on_pointer_leave({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| controller.panel_pointer_leave()
        }),
    ];
    if options.is_modal() {
        panel_attrs.push(semantic_state(AttrKey::Modal, Read::Static(true)));
    }
    let mut panel_children = Vec::new();
    if options.has_arrow() {
        panel_children.push(arrow_node(options.side_value()));
    }
    panel_children.push(child(children));
    let side = options.side_value();
    let horizontal_arrow =
        options.has_arrow() && matches!(side, PlacementSide::Left | PlacementSide::Right);
    let panel_styles = match (options.is_modal(), horizontal_arrow) {
        (true, true) => PANEL_MODAL_ARROW_STYLES.as_slice(),
        (true, false) => PANEL_MODAL_STYLES.as_slice(),
        (false, true) => PANEL_ARROW_STYLES.as_slice(),
        (false, false) => PANEL_STYLES.as_slice(),
    };
    let panel = styled_element_with_ref(
        "view",
        panel_ref,
        panel_attrs,
        panel_styles,
        Vec::new(),
        panel_children,
    );
    // 进入与退出共用一个根过渡；两个方向都关闭时根不声明过渡。
    let overlay_styles = if options.has_enter_motion() || options.has_exit_motion() {
        OVERLAY_STYLES.as_slice()
    } else {
        OVERLAY_STILL_STYLES.as_slice()
    };
    styled_element("overlay", attrs, overlay_styles, Vec::new(), vec![panel])
}

/// 面板内的方向指示箭头；声明箭头时碰撞策略是 `clamp`，请求边保持稳定。
fn arrow_node(side: PlacementSide) -> PlanNode {
    // 放置边是物理边，箭头因此也贴物理边；左右放置的箭头用绝对定位，
    // RTL 不改变它的物理侧。
    let (name, styles) = match side {
        PlacementSide::Bottom => ("chevron-up", ARROW_VERTICAL_STYLES.as_slice()),
        PlacementSide::Top => ("chevron-down", ARROW_VERTICAL_STYLES.as_slice()),
        PlacementSide::Right => ("chevron-left", ARROW_LEFT_STYLES.as_slice()),
        PlacementSide::Left => ("chevron-right", ARROW_RIGHT_STYLES.as_slice()),
    };
    styled_element(
        "icon",
        vec![attr("name", name)],
        styles,
        Vec::new(),
        Vec::new(),
    )
}

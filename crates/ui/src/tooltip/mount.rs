//! `Tooltip` 与 `HoverCard` 的挂载：触发器、轻量锚定根与内容面板。
//!
//! 组件只描述结构并把可观察事件交给控制器；打开延迟、关闭宽限、悬停意图
//! 与关闭原因由 tooltip 行为拥有。`overlay` 根在关闭与等待打开时都保持挂载：
//! 锚点/窗口生命周期事实只派发给仍存活的接收者，待打开取消与关闭宽限都
//! 依赖这一点。面板内容始终挂在根下，关闭时由 `open=false` 整体排除出场景、
//! 命中与辅助功能树；这不是第二份打开状态，`open` 只读控制器从行为已提交
//! 阶段收敛的投影。
//!
//! 触发器是组件自己渲染的 `button`：焦点事件只派发到目标本身，把内容包在
//! 普通容器里无法可靠观察子元素的获得/失去焦点。tooltip 不夺取、不困住
//! 焦点，也不声明初始焦点；Escape 经触发器或面板子树的 keydown 路径关闭。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{
    Children, ChildrenFactory, FocusEvent, KeyEvent, MountPlan, MountResult, PointerEvent, Read,
    element_ref, mount_cx,
};
use zenui_style::vocabulary::{AttrKey, CollisionPolicy, Role};
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, BlurEvent, EnterFinishedEvent, ExitFinishedEvent,
    PlanNode, WindowClosedEvent, WindowHiddenEvent, child, keyed_attr, on_anchor_lost,
    on_anchor_visibility, on_blur, on_enter_finished, on_exit_finished, on_focus, on_keydown,
    on_keydown_bubble, on_pointer_enter, on_pointer_leave, on_window_closed, on_window_hidden,
    semantic_label, semantic_relation, semantic_role, styled_element, styled_element_with_ref,
};

use super::TooltipController;
use crate::overlay_arrow::{arrow_node, uses_absolute_placement};

const TRIGGER_CLASSES: &str = "rounded-sm focus-visible:ring";
const PANEL_CLASSES: &str =
    "flex-col gap-1 bg-surface text-default border border-default rounded-md shadow-md px-3 py-2";
// 左右放置的箭头绝对定位在物理边，面板因此建立包含块并为箭头预留顶部
// 内边距；上下放置的箭头是内容前的居中子节点，不需要额外内边距。
const PANEL_ARROW_CLASSES: &str = "relative flex-col gap-1 bg-surface text-default border border-default rounded-md shadow-md px-3 py-2 pt-8";
const OVERLAY_CLASSES: &str = "z-overlay transition-fast";
// 两个方向都不声明动画时根不携带过渡，场景直接呈现最终状态。
const OVERLAY_STILL_CLASSES: &str = "z-overlay transition-none";

static TRIGGER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TRIGGER_CLASSES));
static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_CLASSES));
static PANEL_ARROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(PANEL_ARROW_CLASSES));
static OVERLAY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(OVERLAY_CLASSES));
static OVERLAY_STILL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(OVERLAY_STILL_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal tooltip class literal {classes:?}: {errors:?}")
    })
}

/// 一次挂载的输入；`Tooltip` 与 `HoverCard` 共用同一份结构。
struct TooltipSpec {
    /// 内容面板的可访问名称，也是锚点 `described-by` 提供的 HelpText。
    label: String,
    /// 触发器的可访问名称。
    trigger_label: String,
    /// 触发器视觉内容。
    trigger: ChildrenFactory,
    /// 面板内容。
    children: Children,
}

/// 悬停或聚焦触发器后按延迟打开的短提示。
///
/// `label` 是提示内容的可访问名称，空白标签在挂载期拒绝；`trigger_label`
/// 是组件渲染的触发器按钮名称。控制器必须用纯 tooltip 选项（默认
/// [`TooltipOptions`](super::TooltipOptions)）构造，交互内容使用
/// [`HoverCard`]。打开、关闭、延迟与 dismiss 原因由 tooltip 行为拥有；放置、
/// 翻转与箭头派生属于 B03 场景。tooltip 不夺取焦点、没有焦点陷阱。
///
/// ```rust,ignore
/// let tip = TooltipController::new(TooltipOptions::default())?;
/// view! {
///     <Tooltip
///         label="Saves the file"
///         trigger_label="Save"
///         controller={tip}
///         trigger={move || view! { <text>"Save"</text> }}
///     >
///         <text>"Saves the file"</text>
///     </Tooltip>
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn Tooltip(
    label: impl Into<String>,
    trigger_label: impl Into<String>,
    controller: TooltipController,
    trigger: impl Into<ChildrenFactory>,
    children: impl Into<Children>,
) -> MountResult<MountPlan> {
    let label = label.into();
    let trigger_label = trigger_label.into();
    if label.trim().is_empty() || trigger_label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("Tooltip"));
    }
    if controller.options().is_interactive() {
        // 交互内容使用 HoverCard：关闭宽限与内容保持语义不同，不能静默
        // 把一个 hover card 投影成纯提示。
        return Err(zenui_runtime::MountError::Component("Tooltip"));
    }
    mount_tooltip(
        &controller,
        TooltipSpec {
            label,
            trigger_label,
            trigger: trigger.into(),
            children: children.into(),
        },
    )
}

/// 悬停或聚焦触发器后按延迟打开的交互式卡片。
///
/// 与 [`Tooltip`] 使用同一个行为和同一份结构；控制器必须用
/// [`TooltipOptions::hover_card`](super::TooltipOptions::hover_card)（或显式
/// `interactive(true)`）构造。内容上的指针进入会取消关闭宽限，指针可以从
/// 触发器跨越间隙移入内容；内容控件保持普通按钮/链接语义，没有焦点陷阱，
/// 也不移动焦点。Escape 在触发器或面板子树内关闭卡片。
#[component(root = ::zenui_runtime)]
pub fn HoverCard(
    label: impl Into<String>,
    trigger_label: impl Into<String>,
    controller: TooltipController,
    trigger: impl Into<ChildrenFactory>,
    children: impl Into<Children>,
) -> MountResult<MountPlan> {
    let label = label.into();
    let trigger_label = trigger_label.into();
    if label.trim().is_empty() || trigger_label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("HoverCard"));
    }
    if !controller.options().is_interactive() {
        return Err(zenui_runtime::MountError::Component("HoverCard"));
    }
    mount_tooltip(
        &controller,
        TooltipSpec {
            label,
            trigger_label,
            trigger: trigger.into(),
            children: children.into(),
        },
    )
}

fn mount_tooltip(controller: &TooltipController, spec: TooltipSpec) -> MountResult<MountPlan> {
    let TooltipSpec {
        label,
        trigger_label,
        trigger,
        children,
    } = spec;
    let options = controller.options();
    let disabled = controller.disabled_read();
    let trigger_ref = element_ref();
    let content_ref = element_ref();
    let mut cx = mount_cx()?;
    // 打开投影属于这次挂载：先登记来源并创建投影，再让视图绑定它。
    let token = controller.attach()?;
    let open = controller.open_read();
    let cleanup = controller.clone();
    cx.on_cleanup(move || cleanup.detach(token))?;

    let trigger_node = build_trigger(
        controller,
        trigger,
        trigger_label,
        trigger_ref,
        content_ref,
        disabled,
    );
    let panel = build_panel(controller, &options, label, content_ref, children);
    let overlay = build_overlay(controller, &options, trigger_ref, open, panel);
    Ok(MountPlan::new(vec![trigger_node, overlay]))
}

fn build_trigger(
    controller: &TooltipController,
    trigger: ChildrenFactory,
    label: String,
    trigger_ref: zenui_runtime::ElementRef,
    content_ref: zenui_runtime::ElementRef,
    disabled: Read<bool>,
) -> PlanNode {
    let attrs = vec![
        semantic_label(Read::Static(label)),
        // 描述关系始终指向内容面板；面板在关闭时位于关闭的 overlay 子树，
        // 辅助功能树因此不会把它的文本当作 HelpText。
        semantic_relation(AttrKey::DescribedBy, content_ref),
        keyed_attr("disabled", AttrKey::Disabled, disabled),
        on_pointer_enter({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| controller.pointer_enter_anchor()
        }),
        on_pointer_leave({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| controller.pointer_leave_anchor()
        }),
        on_focus({
            let controller = controller.clone();
            move |_event: &mut FocusEvent| controller.focus_anchor()
        }),
        on_blur({
            let controller = controller.clone();
            move |_event: &mut BlurEvent| controller.blur_anchor()
        }),
        on_keydown({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.escape(event.key()) {
                    event.consume();
                }
            }
        }),
        on_keydown_bubble({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.escape(event.key()) {
                    event.consume();
                }
            }
        }),
        // 窗口事实挂在始终存活的触发器上；内容可以处于等待打开或关闭阶段。
        on_window_hidden({
            let controller = controller.clone();
            move |_event: &mut WindowHiddenEvent| controller.window_hidden()
        }),
        on_window_closed({
            let controller = controller.clone();
            move |_event: &mut WindowClosedEvent| controller.window_closed()
        }),
    ];
    styled_element_with_ref(
        "button",
        trigger_ref,
        attrs,
        TRIGGER_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Factory(trigger)],
    )
}

fn build_panel(
    controller: &TooltipController,
    options: &super::TooltipOptions,
    label: String,
    content_ref: zenui_runtime::ElementRef,
    children: Children,
) -> PlanNode {
    let attrs = vec![
        semantic_label(Read::Static(label)),
        semantic_role(Role::Tooltip),
        // 面板根可被程序化聚焦以维持交互内容的保持来源，但不进入 Tab
        // 顺序；tooltip 自身从不移动焦点。关闭的 overlay 子树由运行时
        // 焦点顺序按已提交 open 状态整体跳过，不需要额外的 disabled 标记。
        keyed_attr("tab-index", AttrKey::TabIndex, -1_i32),
        on_pointer_enter({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| controller.pointer_enter_content()
        }),
        on_pointer_leave({
            let controller = controller.clone();
            move |_event: &mut PointerEvent| controller.pointer_leave_content()
        }),
        on_focus({
            let controller = controller.clone();
            move |_event: &mut FocusEvent| controller.focus_content()
        }),
        on_blur({
            let controller = controller.clone();
            move |_event: &mut BlurEvent| controller.blur_content()
        }),
        // keydown 的节点处理器按 closest-wins 取目标路径上最近的注册元素，
        // 面板根因此能收到内容子控件里的 Escape；bubble 处理覆盖内容控件
        // 自己注册 keydown 的情形。
        on_keydown({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.escape(event.key()) {
                    event.consume();
                }
            }
        }),
        on_keydown_bubble({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if controller.escape(event.key()) {
                    event.consume();
                }
            }
        }),
    ];
    let mut panel_children = Vec::new();
    if options.has_arrow() {
        panel_children.push(arrow_node(options.side_value()));
    }
    panel_children.push(child(children));
    let panel_styles = if options.has_arrow() && uses_absolute_placement(options.side_value()) {
        PANEL_ARROW_STYLES.as_slice()
    } else {
        PANEL_STYLES.as_slice()
    };
    styled_element_with_ref(
        "view",
        content_ref,
        attrs,
        panel_styles,
        Vec::new(),
        panel_children,
    )
}

fn build_overlay(
    controller: &TooltipController,
    options: &super::TooltipOptions,
    trigger_ref: zenui_runtime::ElementRef,
    open: Read<bool>,
    panel: PlanNode,
) -> PlanNode {
    // 箭头不读取已解析的翻转结果；声明箭头时固定 clamp，让请求边保持稳定，
    // 箭头因此总贴解析后的锚点侧。关闭箭头才使用配置的碰撞策略。
    let collision = if options.has_arrow() {
        CollisionPolicy::Clamp
    } else {
        options.collision_value()
    };
    let attrs = vec![
        keyed_attr("open", AttrKey::Open, open),
        keyed_attr("side", AttrKey::Side, options.side_value().name()),
        keyed_attr("align", AttrKey::Align, options.align_value().name()),
        keyed_attr(
            "offset",
            AttrKey::Offset,
            Read::Static(format!("{}", options.offset_value())),
        ),
        keyed_attr("collision", AttrKey::Collision, collision.name()),
        semantic_relation(AttrKey::Anchor, trigger_ref),
        // 锚点事实槽挂在始终挂载的轻量 overlay 根上；关闭与等待打开时都要
        // 能收到几何事实并取消延迟。
        on_anchor_visibility({
            let controller = controller.clone();
            move |event: &mut AnchorVisibilityEvent| controller.anchor_visible(event.visible())
        }),
        on_anchor_lost({
            let controller = controller.clone();
            move |_event: &mut AnchorLostEvent| controller.anchor_lost()
        }),
        on_enter_finished({
            let controller = controller.clone();
            move |_event: &mut EnterFinishedEvent| controller.enter_finished()
        }),
        on_exit_finished({
            let controller = controller.clone();
            move |_event: &mut ExitFinishedEvent| controller.exit_finished()
        }),
    ];
    // 进入与退出共用一个根过渡；两个方向都关闭时根不声明过渡。
    let overlay_styles = if options.has_enter_motion() || options.has_exit_motion() {
        OVERLAY_STYLES.as_slice()
    } else {
        OVERLAY_STILL_STYLES.as_slice()
    };
    styled_element("overlay", attrs, overlay_styles, Vec::new(), vec![panel])
}

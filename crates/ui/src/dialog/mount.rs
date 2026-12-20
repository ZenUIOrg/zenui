//! `Dialog` 与 `AlertDialog` 的挂载：窗口框架、背板与居中面板。
//!
//! 组件只描述结构并把可观察事件交给控制器；打开状态、dismiss 顺序、单次
//! `Close` 与受控提案由 C05 弹层栈拥有，焦点陷阱与焦点恢复由 B07 拥有。
//! 窗口框架铺满窗口客户区，因此背板、面板与 UIA 边界共享同一份场景几何；
//! 面板在框架内居中，背板覆盖整个框架。

use std::sync::LazyLock;

use zenui_behavior::kernel::ChangeSource;
use zenui_runtime::{
    BlurEvent, ClickEvent, EventSource, FocusEvent, KeyEvent, MountPlan, MountResult, PointerEvent,
    Read, element_ref,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, StyleDeclaration, em, parse_class_literal, token::ColorToken};
use zenui_view::{
    PlanNode, keyed_attr, on_blur, on_click, on_focus, on_keydown, on_keydown_bubble,
    on_pointer_down, semantic_label, semantic_relation, semantic_role, semantic_state,
    style_background, style_width, styled_element, styled_element_with_ref,
};

use super::DialogController;
use super::options::AlertDialogOptions;
use crate::overlay_shell::WindowSurface;

const FRAME_CLASSES: &str = "flex flex-col items-center justify-center z-modal transition-fast";
// 声明关闭进出场时根不携带过渡：场景据此跳过进入/退出帧，与 Sheet 的
// `transition-none` 变体保持同一条路径。
const FRAME_STILL_CLASSES: &str =
    "flex flex-col items-center justify-center z-modal transition-none";
const BACKDROP_CLASSES: &str = "absolute inset-0";
const PANEL_CLASSES: &str = "relative flex flex-col gap-3 bg-surface text-default border border-default rounded-lg shadow-lg p-4";
const TITLE_CLASSES: &str = "text-lg font-semibold text-default";
const DESCRIPTION_CLASSES: &str = "text-sm text-muted";
const ACTIONS_CLASSES: &str = "flex flex-row justify-between gap-2";
const ACTIONS_SPACER_CLASSES: &str = "flex-1";
const CANCEL_CLASSES: &str = "px-2 py-1 rounded-sm bg-control text-default border-0 hover:bg-control-hover focus-visible:ring";
const CONFIRM_CLASSES: &str =
    "px-2 py-1 rounded-sm bg-accent text-inverse border-0 hover:bg-accent-hover focus-visible:ring";
const CONFIRM_DANGER_CLASSES: &str =
    "px-2 py-1 rounded-sm bg-danger text-inverse border-0 hover:bg-danger-hover focus-visible:ring";

static FRAME_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(FRAME_CLASSES));
static FRAME_STILL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_STILL_CLASSES));
static BACKDROP_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(BACKDROP_CLASSES));
static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_CLASSES));
static TITLE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TITLE_CLASSES));
static DESCRIPTION_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(DESCRIPTION_CLASSES));
static ACTIONS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ACTIONS_CLASSES));
static ACTIONS_SPACER_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ACTIONS_SPACER_CLASSES));
static CANCEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CANCEL_CLASSES));
static CONFIRM_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CONFIRM_CLASSES));
static CONFIRM_DANGER_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(CONFIRM_DANGER_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal dialog class literal {classes:?}: {errors:?}")
    })
}

/// 一次挂载的输入；`Dialog` 与 `AlertDialog` 共用同一份结构。
pub(crate) struct DialogSpec {
    /// 面板标题；同时是框架的 `labelled-by` 目标。
    pub(crate) title: String,
    /// 可选描述；存在时是框架的 `described-by` 目标。
    pub(crate) description: Option<String>,
    /// 面板角色；`dialog` 或 `alertdialog`。
    pub(crate) role: Role,
    /// 面板根是否可程序化聚焦。
    ///
    /// `Dialog` 打开时聚焦面板根，保证没有可聚焦内容时仍有作用域目标；
    /// `AlertDialog` 不开聚焦面板，让 B07 把初始焦点交给第一个动作（取消）。
    pub(crate) focusable_panel: bool,
    /// 背板按下是否送入 `OutsidePress`；`AlertDialog` 不设外点关闭。
    pub(crate) outside_dismiss: bool,
    /// 面板内容；标题与描述之后按顺序挂载。
    pub(crate) body: Vec<PlanNode>,
}

/// 挂载一个控制器驱动的窗口内对话框。
pub(crate) fn mount_dialog(
    controller: &DialogController,
    spec: DialogSpec,
) -> MountResult<MountPlan> {
    let DialogSpec {
        title,
        description,
        role,
        focusable_panel,
        outside_dismiss,
        body,
    } = spec;
    let options = controller.options();
    let open = controller.open_read();
    let title_ref = element_ref();
    let description_ref = description.as_ref().map(|_| element_ref());

    // 进入与退出共用一个根过渡；任一方向声明动画时保留 `transition-fast`，
    // 两个方向都关闭时根不声明过渡，场景因此既不进入也不退出。
    let frame_styles = if options.has_enter_motion() || options.has_exit_motion() {
        FRAME_STYLES.as_slice()
    } else {
        FRAME_STILL_STYLES.as_slice()
    };
    // 窗口框架是始终挂载的稳定根；窗口事实不依赖面板当前是否打开。
    let mut frame = WindowSurface::new(controller.clone(), open, frame_styles)
        .attr(semantic_role(role))
        .attr(semantic_state(AttrKey::Modal, Read::Static(true)))
        .attr(semantic_relation(AttrKey::LabelledBy, title_ref))
        .attr(on_keydown({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if event.key() == zenui_runtime::Key::Escape
                    && controller.escape_with_source(Some(ChangeSource::Keyboard))
                {
                    event.consume();
                }
            }
        }))
        .attr(on_keydown_bubble({
            let controller = controller.clone();
            move |event: &mut KeyEvent| {
                if event.key() == zenui_runtime::Key::Escape
                    && controller.escape_with_source(Some(ChangeSource::Keyboard))
                {
                    event.consume();
                }
            }
        }));
    if let Some(description_ref) = description_ref {
        frame = frame.attr(semantic_relation(AttrKey::DescribedBy, description_ref));
    }

    let backdrop = build_backdrop(controller, outside_dismiss);

    let mut panel_attrs = Vec::new();
    if focusable_panel {
        panel_attrs.push(keyed_attr("tab-index", AttrKey::TabIndex, -1_i32));
        panel_attrs.push(on_focus(|_event: &mut FocusEvent| {}));
        panel_attrs.push(on_blur(|_event: &mut BlurEvent| {}));
    }
    panel_attrs.shrink_to_fit();

    let mut panel_children = Vec::with_capacity(2 + body.len());
    panel_children.push(styled_element_with_ref(
        "text",
        title_ref,
        Vec::new(),
        TITLE_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(title))],
    ));
    if let (Some(description), Some(description_ref)) = (description, description_ref) {
        panel_children.push(styled_element_with_ref(
            "text",
            description_ref,
            Vec::new(),
            DESCRIPTION_STYLES.as_slice(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(description))],
        ));
    }
    panel_children.extend(body);

    let panel = styled_element(
        "view",
        panel_attrs,
        PANEL_STYLES.as_slice(),
        vec![style_width(Read::Static(em(22.0)))],
        panel_children,
    );

    Ok(MountPlan::new(vec![
        frame.children([backdrop, panel]).into_node(),
    ]))
}

fn build_backdrop(controller: &DialogController, outside_dismiss: bool) -> PlanNode {
    let mut attrs = vec![semantic_role(Role::Spacer)];
    if outside_dismiss {
        let controller = controller.clone();
        attrs.push(on_pointer_down(move |event: &mut PointerEvent| {
            let source = ChangeSource::of_input(EventSource::Pointer, Some(event.pointer_type()));
            controller.outside_press_with_source(Some(source));
            event.consume();
        }));
    }
    attrs.shrink_to_fit();
    styled_element(
        "view",
        attrs,
        BACKDROP_STYLES.as_slice(),
        vec![style_background(Read::Static(Color::Token(
            ColorToken::Overlay,
        )))],
        Vec::new(),
    )
}

/// AlertDialog 的取消/确认动作行；取消在前，初始焦点因此落在最安全的动作上。
pub(crate) fn alert_actions(
    controller: &DialogController,
    on_confirm: super::options::DialogActionHandler,
    options: &AlertDialogOptions,
) -> PlanNode {
    let cancel_label = options.cancel_label_value().to_owned();
    let confirm_label = options.confirm_label_value().to_owned();
    let confirm_styles = if options.is_danger() {
        CONFIRM_DANGER_STYLES.as_slice()
    } else {
        CONFIRM_STYLES.as_slice()
    };

    let cancel_click = {
        let controller = controller.clone();
        move |event: &mut ClickEvent| {
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            controller.close_pressed_with_source(Some(source));
        }
    };
    let confirm_click = {
        let controller = controller.clone();
        move |event: &mut ClickEvent| {
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            on_confirm.call();
            controller.close_pressed_with_source(Some(source));
        }
    };

    let cancel = styled_element(
        "button",
        vec![
            semantic_label(Read::Static(cancel_label.clone())),
            on_click(cancel_click),
        ],
        CANCEL_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(cancel_label))],
    );
    let confirm = styled_element(
        "button",
        vec![
            semantic_label(Read::Static(confirm_label.clone())),
            on_click(confirm_click),
        ],
        confirm_styles,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(confirm_label))],
    );
    let spacer = styled_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        ACTIONS_SPACER_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    );
    styled_element(
        "view",
        Vec::new(),
        ACTIONS_STYLES.as_slice(),
        Vec::new(),
        vec![spacer, cancel, confirm],
    )
}

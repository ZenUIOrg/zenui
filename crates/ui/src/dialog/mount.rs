//! `Dialog` 与 `AlertDialog` 的挂载：窗口框架、背板与居中面板。
//!
//! 组件只描述结构并把可观察事件交给控制器；打开状态、dismiss 顺序、单次
//! `Close` 与受控提案由 C05 弹层栈拥有，焦点陷阱与焦点恢复由 B07 拥有。
//! 窗口框架铺满窗口客户区，因此背板、面板与 UIA 边界共享同一份场景几何；
//! 面板在框架内居中，背板覆盖整个框架。

use zenui_behavior::kernel::ChangeSource;
use zenui_runtime::{
    BlurEvent, ClickEvent, EventSource, FocusEvent, KeyEvent, MountPlan, MountResult, PointerEvent,
    Read, element_ref,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, em, token::ColorToken};
use zenui_view::{
    PlanNode, keyed_attr, on_blur, on_click, on_focus, on_keydown, on_keydown_bubble,
    on_pointer_down, semantic_label, semantic_relation, semantic_role, semantic_state,
};

use super::DialogController;
use super::options::AlertDialogOptions;
use crate::overlay_shell::WindowSurface;

static FRAME_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!("flex flex-col items-center justify-center z-50 transition duration-150")
    });
static FRAME_STILL_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!("flex flex-col items-center justify-center z-50 transition-none")
    });
static BACKDROP_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("absolute inset-0"));
static PANEL_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "relative flex flex-col gap-3 bg-surface text-foreground border border-border rounded-lg shadow-lg p-4"
        )
    });
static TITLE_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-lg font-semibold text-foreground"));
static DESCRIPTION_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-sm text-muted-foreground"));
static ACTIONS_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-row justify-between gap-2"));
static ACTIONS_SPACER_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex-1"));
static CANCEL_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-2 py-1 rounded-sm bg-muted text-foreground border-0 hover:bg-muted-hover focus-visible:outline-2 focus-visible:outline-ring"
        )
    });
static CONFIRM_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-2 py-1 rounded-sm bg-primary text-primary-foreground border-0 hover:bg-primary-hover focus-visible:outline-2 focus-visible:outline-ring"
        )
    });
static CONFIRM_DANGER_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-2 py-1 rounded-sm bg-destructive text-primary-foreground border-0 hover:bg-destructive-hover focus-visible:outline-2 focus-visible:outline-ring"
        )
    });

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
        *FRAME_STYLES
    } else {
        *FRAME_STILL_STYLES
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
    panel_children.push(crate::ui_element_with_ref(
        "text",
        title_ref,
        Vec::new(),
        *TITLE_STYLES,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(title))],
    ));
    if let (Some(description), Some(description_ref)) = (description, description_ref) {
        panel_children.push(crate::ui_element_with_ref(
            "text",
            description_ref,
            Vec::new(),
            *DESCRIPTION_STYLES,
            Vec::new(),
            vec![PlanNode::Text(Read::Static(description))],
        ));
    }
    panel_children.extend(body);

    let panel = crate::ui_element(
        "view",
        panel_attrs,
        *PANEL_STYLES,
        vec![zenui_view::style_css("width", Read::Static(em(22.0)))],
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
    crate::ui_element(
        "view",
        attrs,
        *BACKDROP_STYLES,
        vec![zenui_view::style_css(
            "background-color",
            Read::Static(Color::Token(ColorToken::Overlay)),
        )],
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
        *CONFIRM_DANGER_STYLES
    } else {
        *CONFIRM_STYLES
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

    let cancel = crate::ui_element(
        "button",
        vec![
            semantic_label(Read::Static(cancel_label.clone())),
            on_click(cancel_click),
        ],
        *CANCEL_STYLES,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(cancel_label))],
    );
    let confirm = crate::ui_element(
        "button",
        vec![
            semantic_label(Read::Static(confirm_label.clone())),
            on_click(confirm_click),
        ],
        confirm_styles,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(confirm_label))],
    );
    let spacer = crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        *ACTIONS_SPACER_STYLES,
        Vec::new(),
        Vec::new(),
    );
    crate::ui_element(
        "view",
        Vec::new(),
        *ACTIONS_STYLES,
        Vec::new(),
        vec![spacer, cancel, confirm],
    )
}

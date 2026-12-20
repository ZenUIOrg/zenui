//! `Sheet` 与 `Drawer` 的挂载：窗口框架、背板/ dismiss 层与贴边面板。
//!
//! 组件只描述结构并把可观察事件交给控制器；打开状态、dismiss 顺序、单次
//! `Close` 与受控提案由 C05 弹层栈拥有，模态焦点陷阱与焦点恢复由 B07 拥有，
//! 进出场由 B09 renderer 拥有。窗口框架铺满窗口客户区，面板在框架内贴边：
//! `Start`/`End` 用行布局与 `flex-1` 间隔实现逻辑边，其它边用绝对 inset。
//!
//! 非模态面板在框架上声明 `hit-transparent`：面板之外的指针命中继续落到页面
//! 内容；模态面板不声明，背板因此仍消费外点。`slide-from` 只改进入/退出时
//! 的绘制平移，稳定矩形与命中始终是最终位置。

use std::sync::LazyLock;

use zenui_behavior::kernel::ChangeSource;
use zenui_runtime::{
    BlurEvent, ElementRef, EventSource, FocusEvent, KeyEvent, MountPlan, MountResult, PointerEvent,
    Read, element_ref, mount_cx,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, Length, StyleDeclaration, parse_class_literal, token::ColorToken};
use zenui_view::{
    InlineStyle, PlanNode, keyed_attr, on_blur, on_focus, on_keydown, on_keydown_bubble,
    on_pointer_down, semantic_relation, semantic_role, semantic_state, style_background,
    style_height, style_max_height, style_max_width, style_width, styled_element,
    styled_element_with_ref,
};

use super::SheetController;
use super::options::SheetSide;
use crate::overlay_shell::WindowSurface;

const PANEL_LEFT: &str = "flex flex-col gap-3 bg-surface text-default border border-default shadow-lg \
                          p-4 overflow-y-auto shrink-0 absolute top-0 bottom-0 left-0";
const PANEL_RIGHT: &str = "flex flex-col gap-3 bg-surface text-default border border-default shadow-lg \
                           p-4 overflow-y-auto shrink-0 absolute top-0 bottom-0 right-0";
const PANEL_TOP: &str = "flex flex-col gap-3 bg-surface text-default border border-default shadow-lg \
                         p-4 overflow-y-auto shrink-0 absolute top-0 left-0 right-0";
const PANEL_BOTTOM: &str = "flex flex-col gap-3 bg-surface text-default border border-default shadow-lg \
                            p-4 overflow-y-auto shrink-0 absolute bottom-0 left-0 right-0";
const PANEL_INLINE: &str = "relative flex flex-col gap-3 bg-surface text-default border border-default shadow-lg \
                            p-4 overflow-y-auto shrink-0 h-full";
const TITLE_CLASSES: &str = "text-lg font-semibold text-default";
const DESCRIPTION_CLASSES: &str = "text-sm text-muted";
const BACKDROP_CLASSES: &str = "absolute inset-0";
const DISMISS_CLASSES: &str = "absolute inset-0";
const SPACER_CLASSES: &str = "flex-1";

const FRAME_MODAL: &str = "relative flex flex-col z-modal transition-fast";
const FRAME_MODAL_ROW: &str = "relative flex flex-row z-modal transition-fast";
const FRAME_MODAL_STILL: &str = "relative flex flex-col z-modal transition-none";
const FRAME_MODAL_STILL_ROW: &str = "relative flex flex-row z-modal transition-none";
const FRAME_DRAWER: &str = "relative flex flex-col z-overlay transition-fast";
const FRAME_DRAWER_ROW: &str = "relative flex flex-row z-overlay transition-fast";
const FRAME_DRAWER_STILL: &str = "relative flex flex-col z-overlay transition-none";
const FRAME_DRAWER_STILL_ROW: &str = "relative flex flex-row z-overlay transition-none";

static PANEL_LEFT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_LEFT));
static PANEL_RIGHT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_RIGHT));
static PANEL_TOP_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_TOP));
static PANEL_BOTTOM_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(PANEL_BOTTOM));
static PANEL_INLINE_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(PANEL_INLINE));
static TITLE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TITLE_CLASSES));
static DESCRIPTION_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(DESCRIPTION_CLASSES));
static BACKDROP_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(BACKDROP_CLASSES));
static DISMISS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(DISMISS_CLASSES));
static SPACER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(SPACER_CLASSES));
static FRAME_MODAL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(FRAME_MODAL));
static FRAME_MODAL_ROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_MODAL_ROW));
static FRAME_MODAL_STILL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_MODAL_STILL));
static FRAME_MODAL_STILL_ROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_MODAL_STILL_ROW));
static FRAME_DRAWER_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_DRAWER));
static FRAME_DRAWER_ROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_DRAWER_ROW));
static FRAME_DRAWER_STILL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_DRAWER_STILL));
static FRAME_DRAWER_STILL_ROW_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(FRAME_DRAWER_STILL_ROW));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal sheet class literal {classes:?}: {errors:?}")
    })
}

/// 一次挂载的输入；`Sheet` 与 `Drawer` 共用同一份结构。
pub(crate) struct SheetSpec {
    /// 面板标题；同时是框架的 `labelled-by` 目标。
    pub(crate) title: String,
    /// 可选描述；存在时是框架的 `described-by` 目标。
    pub(crate) description: Option<String>,
    /// 贴边方向。
    pub(crate) side: SheetSide,
    /// 沿交叉轴的尺寸。
    pub(crate) size: Length,
    /// 是否模态；决定 B07 作用域、背板与命中透明。
    pub(crate) modal: bool,
    /// 外点按下是否送入 `OutsidePress`。
    pub(crate) outside_dismiss: bool,
    /// 打开面板的控件；存在时非模态面板打开后移入焦点、关闭后还回。
    pub(crate) trigger: Option<ElementRef>,
    /// 面板内容；标题与描述之后按顺序挂载。
    pub(crate) body: Vec<PlanNode>,
}

/// 挂载一个控制器驱动的贴边面板。
pub(crate) fn mount_sheet(controller: &SheetController, spec: SheetSpec) -> MountResult<MountPlan> {
    let SheetSpec {
        title,
        description,
        side,
        size,
        modal,
        outside_dismiss,
        trigger,
        body,
    } = spec;
    let options = controller.options();
    let panel_ref = element_ref();
    let token = controller.attach(trigger, panel_ref);
    let cleanup = controller.clone();
    let mut cx = mount_cx()?;
    cx.on_cleanup(move || cleanup.detach(token))?;
    let animated = options.has_enter_motion() || options.has_exit_motion();
    let open = controller.open_read();
    let title_ref = element_ref();
    let description_ref = description.as_ref().map(|_| element_ref());

    let mut frame = WindowSurface::new(
        controller.clone(),
        open,
        frame_styles(modal, side, animated),
    )
    .attr(semantic_role(Role::Dialog))
    .attr(semantic_state(AttrKey::Modal, Read::Static(modal)))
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
    if !modal {
        // 非模态面板不阻断面板之外的页面指针输入；dismiss 层（若存在）自己
        // 是子元素，仍然命中并消费外点。
        frame = frame.attr(keyed_attr(
            "hit-transparent",
            AttrKey::HitTransparent,
            Read::Static(true),
        ));
    }
    if let Some(description_ref) = description_ref {
        frame = frame.attr(semantic_relation(AttrKey::DescribedBy, description_ref));
    }

    let mut panel_attrs = vec![keyed_attr("slide-from", AttrKey::SlideFrom, side.name())];
    if modal || trigger.is_some() {
        // 模态面板与有 trigger 的非模态面板打开时先落在表面，Tab 再进入
        // 第一个控件；没有可聚焦内容时焦点仍停在面板上，Escape 因此始终
        // 有目标。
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

    let mut panel_inline: Vec<InlineStyle> = Vec::new();
    if side.is_vertical() {
        panel_inline.push(style_width(Read::Static(size)));
        panel_inline.push(style_max_width(Read::Static(Length::percent(100.0))));
    } else {
        panel_inline.push(style_height(Read::Static(size)));
        panel_inline.push(style_max_height(Read::Static(Length::percent(100.0))));
    }
    panel_inline.shrink_to_fit();

    let panel = styled_element_with_ref(
        "view",
        panel_ref,
        panel_attrs,
        panel_styles(side),
        panel_inline,
        panel_children,
    );

    let mut frame_children = Vec::new();
    if modal {
        frame_children.push(build_backdrop(controller, outside_dismiss));
    } else if outside_dismiss {
        frame_children.push(build_dismiss_layer(controller));
    }
    match side {
        SheetSide::Start => {
            frame_children.push(panel);
            frame_children.push(build_spacer());
        }
        SheetSide::End => {
            frame_children.push(build_spacer());
            frame_children.push(panel);
        }
        SheetSide::Top | SheetSide::Bottom | SheetSide::Left | SheetSide::Right => {
            frame_children.push(panel);
        }
    }

    Ok(MountPlan::new(vec![
        frame.children(frame_children).into_node(),
    ]))
}

fn panel_styles(side: SheetSide) -> &'static [StyleDeclaration] {
    match side {
        SheetSide::Left => PANEL_LEFT_STYLES.as_slice(),
        SheetSide::Right => PANEL_RIGHT_STYLES.as_slice(),
        SheetSide::Top => PANEL_TOP_STYLES.as_slice(),
        SheetSide::Bottom => PANEL_BOTTOM_STYLES.as_slice(),
        SheetSide::Start | SheetSide::End => PANEL_INLINE_STYLES.as_slice(),
    }
}

fn frame_styles(modal: bool, side: SheetSide, animated: bool) -> &'static [StyleDeclaration] {
    let row = matches!(side, SheetSide::Start | SheetSide::End);
    match (modal, row, animated) {
        (true, false, true) => FRAME_MODAL_STYLES.as_slice(),
        (true, true, true) => FRAME_MODAL_ROW_STYLES.as_slice(),
        (true, false, false) => FRAME_MODAL_STILL_STYLES.as_slice(),
        (true, true, false) => FRAME_MODAL_STILL_ROW_STYLES.as_slice(),
        (false, false, true) => FRAME_DRAWER_STYLES.as_slice(),
        (false, true, true) => FRAME_DRAWER_ROW_STYLES.as_slice(),
        (false, false, false) => FRAME_DRAWER_STILL_STYLES.as_slice(),
        (false, true, false) => FRAME_DRAWER_STILL_ROW_STYLES.as_slice(),
    }
}

fn build_backdrop(controller: &SheetController, outside_dismiss: bool) -> PlanNode {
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

/// 非模态面板的外点层：透明、覆盖窗口，第一次外点按下被消费并关闭。
///
/// 页面交互只在 `outside_press_dismiss(false)` 时保留；默认非模态不渲染本层。
fn build_dismiss_layer(controller: &SheetController) -> PlanNode {
    let controller = controller.clone();
    styled_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            on_pointer_down(move |event: &mut PointerEvent| {
                let source =
                    ChangeSource::of_input(EventSource::Pointer, Some(event.pointer_type()));
                controller.outside_press_with_source(Some(source));
                event.consume();
            }),
        ],
        DISMISS_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    )
}

/// 逻辑边的占位间隔：只参与布局，不参与命中。
///
/// 它盖住背板或 dismiss 层的外点区域，因此必须让指针穿透；否则点击远离
/// 面板的一侧不会命中背板，背板关闭与首次外点消费都会失效。
fn build_spacer() -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            keyed_attr(
                "hit-transparent",
                AttrKey::HitTransparent,
                Read::Static(true),
            ),
        ],
        SPACER_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    )
}

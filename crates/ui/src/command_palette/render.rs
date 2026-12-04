//! 命令面板的挂载计划：窗口框架、背板、查询输入与结果列表。
//!
//! 框架是唯一的模态作用域根：`role="dialog"` 加 `modal={true}` 让 B07 接管
//! Tab 循环、背景 inert 与关闭后的焦点恢复。输入发布 `combobox`、展开状态、
//! 到结果列表的 `controls` 关系与已提交查询值；列表是唯一的 List 与选择
//! 容器，命令行直接挂在它下面。隐藏命令没有节点，禁用行仍发布名称与禁用
//! 状态。快捷键是行的 `described-by` 目标，因此 UIA HelpText 与可见文本
//! 来自同一段已提交字符串。

use std::rc::Rc;
use std::sync::LazyLock;

use zenui_runtime::Read;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, StyleDeclaration, em, parse_class_literal, token::ColorToken};
use zenui_view::{
    ClickEvent, EnterFinishedEvent, ExitFinishedEvent, KeyEvent, MountPlan, PlanNode,
    WindowClosedEvent, WindowHiddenEvent, keyed_attr, on_blur, on_change, on_click,
    on_enter_finished, on_exit_finished, on_focus, on_input, on_keydown, on_keydown_bubble,
    on_pointer_down, on_window_closed, on_window_hidden, semantic_label, semantic_relation,
    semantic_role, semantic_state, show, style_background, style_width, styled_element,
    styled_element_with_ref,
};

use super::controller::{CommandRenderEntry, PaletteInner};
use crate::field::mount::CONTROL_CLASSES;
use crate::listbox;

/// 面板根：窗口框架、背板与居中面板。
pub(crate) fn root(inner: &Rc<PaletteInner>, label: &str, placeholder: &str) -> PlanNode {
    frame(inner, label, placeholder)
}

fn frame(inner: &Rc<PaletteInner>, label: &str, placeholder: &str) -> PlanNode {
    let mut attrs = vec![
        keyed_attr("open", AttrKey::Open, inner.controller.open_read()),
        keyed_attr("frame", AttrKey::Frame, "window"),
        semantic_role(Role::Dialog),
        semantic_state(AttrKey::Modal, Read::Static(true)),
        semantic_label(Read::Static(label.to_owned())),
        on_window_hidden({
            let inner = Rc::clone(inner);
            move |_event: &mut WindowHiddenEvent| inner.controller.window_hidden()
        }),
        on_window_closed({
            let inner = Rc::clone(inner);
            move |_event: &mut WindowClosedEvent| inner.controller.window_closed()
        }),
        on_enter_finished({
            let inner = Rc::clone(inner);
            move |_event: &mut EnterFinishedEvent| inner.controller.enter_finished()
        }),
        on_exit_finished({
            let inner = Rc::clone(inner);
            move |_event: &mut ExitFinishedEvent| inner.controller.exit_finished()
        }),
        on_keydown({
            let inner = Rc::clone(inner);
            move |event: &mut KeyEvent| {
                if event.key() == zenui_runtime::Key::Escape && inner.controller.escape() {
                    event.consume();
                }
            }
        }),
        on_keydown_bubble({
            let inner = Rc::clone(inner);
            move |event: &mut KeyEvent| {
                if event.key() == zenui_runtime::Key::Escape && inner.controller.escape() {
                    event.consume();
                }
            }
        }),
    ];
    attrs.shrink_to_fit();
    let backdrop = backdrop(inner);
    styled_element(
        "overlay",
        attrs,
        FRAME_STYLES.as_slice(),
        Vec::new(),
        vec![backdrop, panel(inner, placeholder)],
    )
}

fn backdrop(inner: &Rc<PaletteInner>) -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            on_pointer_down({
                let inner = Rc::clone(inner);
                move |event: &mut zenui_runtime::PointerEvent| {
                    inner.controller.outside_press();
                    event.consume();
                }
            }),
        ],
        BACKDROP_STYLES.as_slice(),
        vec![style_background(Read::Static(Color::Token(
            ColorToken::Overlay,
        )))],
        Vec::new(),
    )
}

fn panel(inner: &Rc<PaletteInner>, placeholder: &str) -> PlanNode {
    styled_element(
        "view",
        Vec::new(),
        PANEL_STYLES.as_slice(),
        vec![style_width(Read::Static(em(34.0)))],
        vec![input_node(inner, placeholder), list_node(inner)],
    )
}

fn input_node(inner: &Rc<PaletteInner>, placeholder: &str) -> PlanNode {
    let mut attrs = vec![
        semantic_role(Role::Combobox),
        semantic_label(inner.input_label.clone()),
        semantic_state(AttrKey::Expanded, inner.controller.open_read()),
        semantic_relation(AttrKey::Controls, inner.list),
        keyed_attr("value", AttrKey::Value, inner.controller.query_read()),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(true)),
        on_input({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_runtime::InputEvent| inner.handle_input(event)
        }),
        on_keydown({
            let inner = Rc::clone(inner);
            move |event: &mut KeyEvent| inner.input_key(event)
        }),
        on_focus({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_runtime::FocusEvent| inner.input_focus(event)
        }),
        on_blur({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_runtime::BlurEvent| inner.input_blur(event)
        }),
        on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_runtime::ChangeEvent| inner.input_change(event)
        }),
    ];
    if !placeholder.is_empty() {
        attrs.push(keyed_attr(
            "placeholder",
            AttrKey::Placeholder,
            Read::<String>::Static(placeholder.to_owned()),
        ));
    }
    attrs.shrink_to_fit();
    styled_element_with_ref(
        "text-input",
        inner.input,
        attrs,
        INPUT_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    )
}

fn list_node(inner: &Rc<PaletteInner>) -> PlanNode {
    styled_element_with_ref(
        "view",
        inner.list,
        vec![
            semantic_role(Role::List),
            semantic_label(inner.list_label.clone()),
            semantic_state(AttrKey::MultiSelectable, Read::<bool>::Static(false)),
        ],
        LIST_STYLES.as_slice(),
        vec![listbox::max_height(inner.max_height)],
        content(inner),
    )
}

fn content(inner: &Rc<PaletteInner>) -> Vec<PlanNode> {
    let mut children = Vec::with_capacity(inner.render.len() + 2);
    for (entry_index, entry) in inner.render.iter().enumerate() {
        let visible = inner.row_visible(entry_index);
        match entry {
            CommandRenderEntry::Command(index) => {
                let index = *index;
                children.push(show(
                    visible,
                    {
                        let inner = Rc::clone(inner);
                        move || Ok(MountPlan::new(vec![row(&inner, index)]))
                    },
                    None,
                ));
            }
            CommandRenderEntry::GroupLabel(label) => {
                let label = label.clone();
                children.push(show(
                    visible,
                    move || Ok(MountPlan::new(vec![group_label(&label)])),
                    None,
                ));
            }
        }
    }
    children.push(show(
        inner.loading_visible(),
        {
            let text = inner.loading_text.clone();
            move || Ok(MountPlan::new(vec![status(&text)]))
        },
        None,
    ));
    children.push(show(
        inner.empty_visible(),
        {
            let text = inner.empty_text.clone();
            move || Ok(MountPlan::new(vec![status(&text)]))
        },
        None,
    ));
    children
}

fn row(inner: &Rc<PaletteInner>, index: usize) -> PlanNode {
    let slot = &inner.slots[index];
    let shortcut_ref = inner.shortcut_refs[index];
    let mut attrs = vec![
        semantic_role(Role::ListItem),
        semantic_label(Read::Static(slot.label.clone())),
        semantic_state(AttrKey::Selected, inner.row_selected(index)),
        semantic_state(AttrKey::Highlighted, inner.row_highlighted(index)),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::<bool>::Static(slot.disabled),
        ),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
        on_click({
            let inner = Rc::clone(inner);
            move |event: &mut ClickEvent| inner.row_click(event, index)
        }),
        on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_runtime::ChangeEvent| inner.row_change(event, index)
        }),
    ];
    if let Some(shortcut_ref) = shortcut_ref {
        attrs.push(semantic_relation(AttrKey::DescribedBy, shortcut_ref));
    }
    attrs.shrink_to_fit();
    let mut children = vec![PlanNode::Text(Read::Static(slot.label.clone()))];
    if let (Some(shortcut), Some(shortcut_ref)) = (&slot.shortcut, shortcut_ref) {
        children.push(styled_element(
            "view",
            vec![semantic_role(Role::Spacer)],
            SPACER_STYLES.as_slice(),
            Vec::new(),
            Vec::new(),
        ));
        children.push(styled_element_with_ref(
            "text",
            shortcut_ref,
            Vec::new(),
            SHORTCUT_STYLES.as_slice(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(shortcut.clone()))],
        ));
    }
    styled_element_with_ref(
        "view",
        inner.refs[index],
        attrs,
        ROW_STYLES.as_slice(),
        Vec::new(),
        children,
    )
}

fn group_label(label: &str) -> PlanNode {
    styled_element(
        "text",
        Vec::new(),
        GROUP_LABEL_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(label.to_owned()))],
    )
}

fn status(text: &Read<String>) -> PlanNode {
    styled_element(
        "text",
        Vec::new(),
        STATUS_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(text.clone())],
    )
}

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal command palette class literal {classes:?}: {errors:?}")
    })
}

static FRAME_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("flex-col items-center justify-center z-modal transition-fast"));
static BACKDROP_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("absolute inset-0"));
static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed("flex-col gap-2 bg-surface text-default border border-default rounded-lg shadow-lg p-3")
});
static INPUT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CONTROL_CLASSES));
static LIST_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("flex-col overflow-y-auto p-1"));
static ROW_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "flex-row items-center gap-2 px-2 py-1 rounded-sm text-sm text-default hover:bg-control highlighted:bg-control highlighted:text-default selected:bg-accent selected:text-inverse disabled:opacity-50 disabled:text-disabled",
    )
});
static GROUP_LABEL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("text-xs text-muted px-2 py-1"));
static SHORTCUT_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("text-xs text-muted"));
static SPACER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("flex-1"));
static STATUS_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("text-sm text-muted px-2 py-1"));

//! 命令面板的挂载计划：窗口框架、背板、查询输入与结果列表。
//!
//! 框架是唯一的模态作用域根：`role="dialog"` 加 `modal={true}` 让 B07 接管
//! Tab 循环、背景 inert 与关闭后的焦点恢复。输入发布 `combobox`、展开状态、
//! 到结果列表的 `controls` 关系与已提交查询值；列表是唯一的 List 与选择
//! 容器，命令行直接挂在它下面。隐藏命令没有节点，禁用行仍发布名称与禁用
//! 状态。快捷键是行的 `described-by` 目标，因此 UIA HelpText 与可见文本
//! 来自同一段已提交字符串。

use std::rc::Rc;

use zenui_behavior::kernel::ChangeSource;
use zenui_runtime::{EventSource, Read};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, em, token::ColorToken};
use zenui_view::{
    ClickEvent, KeyEvent, MountPlan, PlanNode, keyed_attr, on_blur, on_change, on_click, on_focus,
    on_input, on_keydown, on_keydown_bubble, on_pointer_down, semantic_label, semantic_relation,
    semantic_role, semantic_state, show,
};

use super::controller::{CommandRenderEntry, PaletteInner};
use crate::field::styles::control_styles;
use crate::listbox;
use crate::overlay_shell::WindowSurface;

/// 面板根：窗口框架、背板与居中面板。
pub(crate) fn root(inner: &Rc<PaletteInner>, label: &str, placeholder: &str) -> PlanNode {
    frame(inner, label, placeholder)
}

fn frame(inner: &Rc<PaletteInner>, label: &str, placeholder: &str) -> PlanNode {
    let backdrop = backdrop(inner);
    WindowSurface::new(
        inner.controller.clone(),
        inner.controller.open_read(),
        *FRAME_STYLES,
    )
    .attr(semantic_role(Role::Dialog))
    .attr(semantic_state(AttrKey::Modal, Read::Static(true)))
    .attr(semantic_label(Read::Static(label.to_owned())))
    .attr(on_keydown({
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| {
            if event.key() == zenui_runtime::Key::Escape
                && inner
                    .controller
                    .escape_with_source(Some(ChangeSource::Keyboard))
            {
                event.consume();
            }
        }
    }))
    .attr(on_keydown_bubble({
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| {
            if event.key() == zenui_runtime::Key::Escape
                && inner
                    .controller
                    .escape_with_source(Some(ChangeSource::Keyboard))
            {
                event.consume();
            }
        }
    }))
    .children([backdrop, panel(inner, placeholder)])
    .into_node()
}

fn backdrop(inner: &Rc<PaletteInner>) -> PlanNode {
    crate::ui_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            on_pointer_down({
                let inner = Rc::clone(inner);
                move |event: &mut zenui_runtime::PointerEvent| {
                    let source =
                        ChangeSource::of_input(EventSource::Pointer, Some(event.pointer_type()));
                    inner.controller.outside_press_with_source(Some(source));
                    event.consume();
                }
            }),
        ],
        *BACKDROP_STYLES,
        vec![zenui_view::style_css(
            "background-color",
            Read::Static(Color::Token(ColorToken::Overlay)),
        )],
        Vec::new(),
    )
}

fn panel(inner: &Rc<PaletteInner>, placeholder: &str) -> PlanNode {
    crate::ui_element(
        "view",
        Vec::new(),
        *PANEL_STYLES,
        vec![zenui_view::style_css("width", Read::Static(em(34.0)))],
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
    crate::ui_element_with_ref(
        "text-input",
        inner.input,
        attrs,
        *INPUT_STYLES,
        Vec::new(),
        Vec::new(),
    )
}

fn list_node(inner: &Rc<PaletteInner>) -> PlanNode {
    crate::ui_element_with_ref(
        "view",
        inner.list,
        vec![
            semantic_role(Role::List),
            semantic_label(inner.list_label.clone()),
            semantic_state(AttrKey::MultiSelectable, Read::<bool>::Static(false)),
        ],
        *LIST_STYLES,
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
        children.push(crate::ui_element(
            "view",
            vec![semantic_role(Role::Spacer)],
            *SPACER_STYLES,
            Vec::new(),
            Vec::new(),
        ));
        children.push(crate::ui_element_with_ref(
            "text",
            shortcut_ref,
            Vec::new(),
            *SHORTCUT_STYLES,
            Vec::new(),
            vec![PlanNode::Text(Read::Static(shortcut.clone()))],
        ));
    }
    crate::ui_element_with_ref(
        "view",
        inner.refs[index],
        attrs,
        *ROW_STYLES,
        Vec::new(),
        children,
    )
}

fn group_label(label: &str) -> PlanNode {
    crate::ui_element(
        "text",
        Vec::new(),
        *GROUP_LABEL_STYLES,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(label.to_owned()))],
    )
}

fn status(text: &Read<String>) -> PlanNode {
    crate::ui_element(
        "text",
        Vec::new(),
        *STATUS_STYLES,
        Vec::new(),
        vec![PlanNode::Text(text.clone())],
    )
}

static FRAME_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!("flex flex-col items-center justify-center z-50 transition duration-150")
});
static BACKDROP_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("absolute inset-0"));
static PANEL_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "relative flex flex-col gap-2 bg-surface text-foreground border border-border rounded-lg shadow-lg p-3"
    )
});
static INPUT_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(control_styles);
static LIST_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col overflow-y-auto p-1"));
static ROW_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "flex flex-row items-center shrink-0 gap-2 px-2 py-1 rounded-sm text-sm text-foreground hover:bg-muted data-highlighted:bg-muted data-highlighted:text-foreground data-selected:bg-primary data-selected:text-primary-foreground disabled:opacity-50 disabled:text-disabled-foreground"
    )
});
static GROUP_LABEL_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!("shrink-0 text-xs text-muted-foreground px-2 py-1")
    });
static SHORTCUT_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-xs text-muted-foreground"));
static SPACER_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex-1"));
static STATUS_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-sm text-muted-foreground px-2 py-1"));

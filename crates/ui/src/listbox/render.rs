//! listbox 的挂载计划：选项行、组标签、分隔线与空状态。
//!
//! 组标签与选项在同一个列表元素下同层渲染，因此列表始终是唯一的 UIA
//! Selection 容器，选中项是它的直接子级。行上的 `selected`、`highlighted`、
//! `disabled`、只读与 tab stop 都从同一份已提交视图派生。

use std::rc::Rc;

use zenui_runtime::{Read, memo};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, Length, token::ColorToken};
use zenui_view::{
    PlanNode, keyed_attr, on_change, on_click, on_focus, on_keydown, semantic_label, semantic_role,
    semantic_state, semantic_text,
};

use super::controller::{ListboxInner, RenderEntry};

/// 独立列表：自己的元素就是选择容器与滚动容器。
pub(crate) fn standalone(inner: &Rc<ListboxInner>) -> PlanNode {
    let mut inline = Vec::new();
    if let Some(height) = inner.max_height {
        inline.push(max_height(height));
    }
    crate::ui_element_with_ref(
        "view",
        inner.panel,
        list_attrs(inner),
        *PANEL_STYLES,
        inline,
        content(inner),
    )
}

/// 列表容器上的角色、名称与多选状态；Select 把它放到 overlay 根上。
pub(crate) fn list_attrs(inner: &Rc<ListboxInner>) -> Vec<zenui_view::Attr> {
    vec![
        semantic_role(Role::List),
        semantic_label(inner.label.clone()),
        semantic_state(AttrKey::MultiSelectable, Read::Static(inner.multiple)),
    ]
}

/// 列表内容：选项行与组标签；空列表只有提示文本。
pub(crate) fn content(inner: &Rc<ListboxInner>) -> Vec<PlanNode> {
    if inner.options.is_empty() {
        return vec![crate::ui_element(
            "text",
            Vec::new(),
            *EMPTY_STYLES,
            Vec::new(),
            vec![PlanNode::Text(inner.empty_text.clone())],
        )];
    }
    inner
        .render
        .iter()
        .map(|entry| match entry {
            RenderEntry::Option(index) => row(inner, *index),
            RenderEntry::GroupLabel(label) => group_label(label),
            RenderEntry::Separator => separator(),
        })
        .collect()
}

/// 列表面板的 class 声明；Select 与 Combobox 复用它构造 overlay 根。
pub(crate) fn panel_styles() -> &'static ::zenui_style::cascade::Sheet {
    *PANEL_STYLES
}

/// 选项行的 class 声明；组合框的弹层行复用同一套 token。
pub(crate) fn row_styles() -> &'static ::zenui_style::cascade::Sheet {
    *ROW_STYLES
}

/// 空列表与加载提示的 class 声明。
pub(crate) fn status_styles() -> &'static ::zenui_style::cascade::Sheet {
    *EMPTY_STYLES
}

/// 组标签节点；组合框与独立列表共用同一渲染。
pub(crate) fn group_label_node(label: &str) -> PlanNode {
    group_label(label)
}

/// 分隔线节点；组合框与独立列表共用同一渲染。
pub(crate) fn separator_node() -> PlanNode {
    separator()
}

/// 行的最大高度；超出后列表元素自身滚动。
pub(crate) fn max_height(height: Length) -> zenui_view::CssInlineStyle {
    zenui_view::style_css("max-height", height)
}

fn row(inner: &Rc<ListboxInner>, index: usize) -> PlanNode {
    let slot = &inner.options[index];
    let slot_disabled = slot.disabled;
    let view = inner.view;
    let selected: Read<bool> = Read::from(memo(move || view.get().is_selected(index)));
    let highlighted: Read<bool> = Read::from(memo(move || view.get().active == Some(index)));
    let tab_stop: Read<bool> = Read::from(memo(move || view.get().tab_stop == Some(index)));
    let disabled: Read<bool> = Read::from(memo({
        let inner = Rc::clone(inner);
        move || inner.is_disabled() || slot_disabled
    }));
    let mut attrs = vec![
        semantic_role(Role::ListItem),
        semantic_label(Read::Static(slot.label.clone())),
        semantic_state(AttrKey::Selected, selected),
        semantic_state(AttrKey::Highlighted, highlighted),
        semantic_state(AttrKey::ReadOnly, inner.read_only_read()),
        keyed_attr("disabled", AttrKey::Disabled, disabled),
        keyed_attr("tab-index", AttrKey::TabIndex, tab_stop),
        on_click({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ClickEvent| inner.on_option_click(event, index)
        }),
        on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ChangeEvent| inner.on_option_change(event, index)
        }),
        on_keydown({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::KeyEvent| inner.row_key(event)
        }),
        on_focus({
            let inner = Rc::clone(inner);
            move |_event: &mut zenui_view::FocusEvent| inner.row_focus(index)
        }),
    ];
    if let Some(character) = slot.access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::Static(character.to_string()),
        ));
    }
    crate::ui_element_with_ref(
        "view",
        inner.refs[index],
        attrs,
        *ROW_STYLES,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(slot.label.clone()))],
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

fn separator() -> PlanNode {
    crate::ui_element(
        "view",
        vec![
            semantic_role(Role::Separator),
            semantic_text(AttrKey::Orientation, Read::Static("horizontal".to_owned())),
        ],
        &Sheet::EMPTY,
        vec![
            zenui_view::style_css("height", Length::px(1.0)),
            zenui_view::style_css("background-color", Color::Token(ColorToken::Border)),
        ],
        Vec::new(),
    )
}

static PANEL_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "flex flex-col overflow-y-auto p-1 bg-surface rounded-md shadow-md border border-border min-w-24"
    )
});
static ROW_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "flex flex-row items-center shrink-0 gap-2 px-2 py-1 rounded-sm text-sm text-foreground hover:bg-muted focus:bg-muted data-selected:bg-primary data-selected:text-primary-foreground disabled:opacity-50 disabled:text-disabled-foreground"
    )
});
static GROUP_LABEL_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!("shrink-0 text-xs text-muted-foreground px-2 py-1")
    });
static EMPTY_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-sm text-muted-foreground px-2 py-1"));

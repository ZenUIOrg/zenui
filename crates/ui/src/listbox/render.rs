//! listbox 的挂载计划：选项行、组标签、分隔线与空状态。
//!
//! 组标签与选项在同一个列表元素下同层渲染，因此列表始终是唯一的 UIA
//! Selection 容器，选中项是它的直接子级。行上的 `selected`、`highlighted`、
//! `disabled`、只读与 tab stop 都从同一份已提交视图派生。

use std::rc::Rc;
use std::sync::LazyLock;

use zenui_runtime::{Read, memo};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{
    Color, Length, Property, StyleDeclaration, parse_class_literal, token::ColorToken,
};
use zenui_view::{
    InlineStyle, PlanNode, StyleSlot, keyed_attr, on_change, on_click, on_focus, on_keydown,
    semantic_label, semantic_role, semantic_state, semantic_text, style_background, styled_element,
    styled_element_with_ref,
};

use super::controller::{ListboxInner, RenderEntry};

/// 独立列表：自己的元素就是选择容器与滚动容器。
pub(crate) fn standalone(inner: &Rc<ListboxInner>) -> PlanNode {
    let mut inline = Vec::new();
    if let Some(height) = inner.max_height {
        inline.push(max_height(height));
    }
    styled_element_with_ref(
        "view",
        inner.panel,
        list_attrs(inner),
        PANEL_STYLES.as_slice(),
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
        return vec![styled_element(
            "text",
            Vec::new(),
            EMPTY_STYLES.as_slice(),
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
pub(crate) fn panel_styles() -> &'static [StyleDeclaration] {
    PANEL_STYLES.as_slice()
}

/// 选项行的 class 声明；组合框的弹层行复用同一套 token。
pub(crate) fn row_styles() -> &'static [StyleDeclaration] {
    ROW_STYLES.as_slice()
}

/// 空列表与加载提示的 class 声明。
pub(crate) fn status_styles() -> &'static [StyleDeclaration] {
    EMPTY_STYLES.as_slice()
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
pub(crate) fn max_height(height: Length) -> InlineStyle {
    InlineStyle {
        property: Property::MaxHeight,
        slot: StyleSlot::Length(Read::Static(height)),
    }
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
    styled_element_with_ref(
        "view",
        inner.refs[index],
        attrs,
        ROW_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(slot.label.clone()))],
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

fn separator() -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::Separator),
            semantic_text(AttrKey::Orientation, Read::Static("horizontal".to_owned())),
        ],
        &[],
        vec![
            style_height(Length::px(1.0)),
            style_background(Read::Static(Color::Token(ColorToken::Border))),
        ],
        Vec::new(),
    )
}

fn style_height(height: Length) -> InlineStyle {
    InlineStyle {
        property: Property::Height,
        slot: StyleSlot::Length(Read::Static(height)),
    }
}

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal listbox class literal {classes:?}: {errors:?}")
    })
}

static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "flex flex-col overflow-y-auto p-1 bg-surface rounded-md shadow-md border border-default min-w-24",
    )
});
static ROW_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "flex flex-row items-center shrink-0 gap-2 px-2 py-1 rounded-sm text-sm text-default hover:bg-control focus:bg-control selected:bg-accent selected:text-inverse disabled:opacity-50 disabled:text-disabled",
    )
});
static GROUP_LABEL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("shrink-0 text-xs text-muted px-2 py-1"));
static EMPTY_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("text-sm text-muted px-2 py-1"));

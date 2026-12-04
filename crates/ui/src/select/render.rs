//! select 的挂载计划：按钮式 trigger、值文本与锚定弹层。
//!
//! trigger 是 `combobox`，发布展开状态、到弹层的 `controls` 关系与已提交
//! 选择文本的 `value`；弹层根同时是 List 选择容器与滚动容器，最大高度由
//! 内联声明限制，超出部分在弹层内滚动。清空按钮只在有选择且可写时挂载。

use std::rc::Rc;
use std::sync::LazyLock;

use zenui_runtime::{MountPlan, Read, memo};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, PlanNode, WindowClosedEvent, WindowHiddenEvent, attr,
    keyed_attr, on_anchor_lost, on_anchor_visibility, on_change, on_click, on_focus, on_keydown,
    on_window_closed, on_window_hidden, semantic_label, semantic_relation, semantic_role,
    semantic_state, show, styled_element, styled_element_with_ref,
};

use super::controller::SelectInner;
use crate::listbox;

/// select 的根：trigger 与锚定在它下面的弹层。
pub(crate) fn root(
    inner: &Rc<SelectInner>,
    label: Read<String>,
    placeholder: Read<String>,
) -> PlanNode {
    styled_element(
        "view",
        Vec::new(),
        WRAPPER_STYLES.as_slice(),
        Vec::new(),
        vec![trigger(inner, label, placeholder), overlay(inner)],
    )
}

fn trigger(inner: &Rc<SelectInner>, label: Read<String>, placeholder: Read<String>) -> PlanNode {
    let list = Rc::clone(&inner.list);
    let multiple = list.multiple;
    let summary = memo(move || {
        let view = list.view.get();
        let labels = list.selected_labels(&view);
        if labels.is_empty() {
            String::new()
        } else if !multiple {
            labels[0].clone()
        } else if labels.len() <= 2 {
            labels.join(", ")
        } else {
            format!("{} selected", labels.len())
        }
    });
    let has_value = memo(move || !summary.get().is_empty());
    let empty = memo(move || !has_value.get());
    let has_clear = memo({
        let inner = Rc::clone(inner);
        move || {
            inner.clearable
                && !empty.get()
                && !inner.list.is_disabled()
                && !inner.list.is_read_only()
        }
    });
    let open: Read<bool> = Read::from(inner.open);
    let mut attrs = vec![
        semantic_role(Role::Combobox),
        semantic_label(label),
        semantic_state(AttrKey::Expanded, open),
        semantic_relation(AttrKey::Controls, inner.panel),
        semantic_state(AttrKey::ReadOnly, inner.list.read_only_read()),
        keyed_attr("disabled", AttrKey::Disabled, inner.list.disabled_read()),
        keyed_attr("value", AttrKey::Value, Read::from(summary)),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::Static(true)),
        on_click({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ClickEvent| inner.trigger_click(event)
        }),
        on_keydown({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::KeyEvent| inner.trigger_key(event)
        }),
        on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ChangeEvent| inner.trigger_change(event)
        }),
        on_focus({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::FocusEvent| inner.trigger_focus(event)
        }),
        on_window_hidden({
            let inner = Rc::clone(inner);
            move |_event: &mut WindowHiddenEvent| inner.window_hidden()
        }),
        on_window_closed({
            let inner = Rc::clone(inner);
            move |_event: &mut WindowClosedEvent| inner.window_closed()
        }),
    ];
    if let Some(character) = inner.access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::Static(character.to_string()),
        ));
    }
    let value_text = show(
        has_value,
        move || Ok(MountPlan::new(vec![PlanNode::Text(Read::from(summary))])),
        None,
    );
    let placeholder_text = show(
        empty,
        move || {
            Ok(MountPlan::new(vec![styled_element(
                "text",
                Vec::new(),
                PLACEHOLDER_STYLES.as_slice(),
                Vec::new(),
                vec![PlanNode::Text(placeholder.clone())],
            )]))
        },
        None,
    );
    let mut children = vec![value_text, placeholder_text];
    let clear_inner = Rc::clone(inner);
    let clear = show(
        has_clear,
        move || Ok(MountPlan::new(vec![clear_button(&clear_inner)])),
        None,
    );
    children.push(clear);
    children.push(styled_element(
        "icon",
        vec![attr("name", "chevron-down")],
        ICON_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    ));
    styled_element_with_ref(
        "view",
        inner.trigger(),
        attrs,
        TRIGGER_STYLES.as_slice(),
        Vec::new(),
        children,
    )
}

fn clear_button(inner: &Rc<SelectInner>) -> PlanNode {
    let click = Rc::clone(inner);
    styled_element(
        "button",
        vec![
            semantic_label("Clear selection"),
            keyed_attr("tab-index", AttrKey::TabIndex, Read::Static(false)),
            on_click(move |event: &mut zenui_view::ClickEvent| {
                event.consume();
                click.clear_selection();
            }),
        ],
        CLEAR_STYLES.as_slice(),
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

fn overlay(inner: &Rc<SelectInner>) -> PlanNode {
    let mut attrs = listbox::list_attrs(&inner.list);
    attrs.push(semantic_relation(AttrKey::Anchor, inner.trigger()));
    attrs.push(attr("side", "bottom"));
    attrs.push(attr(
        "align",
        match inner.direction {
            zenui_behavior::roving::RovingDirection::Ltr => "start",
            _ => "end",
        },
    ));
    attrs.push(attr("offset", "4"));
    attrs.push(keyed_attr("open", AttrKey::Open, Read::from(inner.open)));
    attrs.push(on_anchor_visibility({
        let inner = Rc::clone(inner);
        move |event: &mut AnchorVisibilityEvent| inner.handle_anchor_visibility(event.visible())
    }));
    attrs.push(on_anchor_lost({
        let inner = Rc::clone(inner);
        move |_event: &mut AnchorLostEvent| inner.handle_anchor_lost()
    }));
    styled_element_with_ref(
        "overlay",
        inner.panel,
        attrs,
        listbox::panel_styles(),
        vec![listbox::max_height(inner.max_height)],
        listbox::content(&inner.list),
    )
}

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal select class literal {classes:?}: {errors:?}")
    })
}

static WRAPPER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("flex-col"));
static TRIGGER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "flex-row items-center gap-2 px-3 py-2 rounded-sm bg-control text-default border border-default hover:bg-control-hover disabled:opacity-50 disabled:text-disabled focus-visible:ring focus-visible:outline-offset-2",
    )
});
static PLACEHOLDER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("text-muted"));
static CLEAR_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("w-4 h-4 rounded-sm text-muted hover:bg-control"));
static ICON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("w-4 h-4"));

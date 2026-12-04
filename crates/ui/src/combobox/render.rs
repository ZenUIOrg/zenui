//! combobox 的挂载计划：可编辑输入、清空/展开 affordance 与锚定弹层。
//!
//! 输入是 `text-input` 并发布 `combobox` 角色、展开状态、到弹层的 `controls`
//! 关系与已提交编辑文本；弹层根是 List 选择容器与滚动容器。选项行的可见性
//! 来自同一份过滤视图，选中与高亮来自同一份已提交状态。清空与展开按钮是
//! 不进入 Tab 顺序的 `view` 按钮；点击后把焦点交还输入框。

use std::rc::Rc;
use std::sync::LazyLock;

use zenui_runtime::{Read, memo};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, ClickEvent, InputEvent, KeyEvent, MountPlan, PlanNode,
    WindowClosedEvent, WindowHiddenEvent, attr, keyed_attr, on_anchor_lost, on_anchor_visibility,
    on_change, on_click, on_focus, on_input, on_keydown, on_window_closed, on_window_hidden,
    semantic_label, semantic_relation, semantic_role, semantic_state, show, styled_element,
    styled_element_with_ref,
};

use super::controller::{ComboboxInner, CommitPolicy};
use crate::field::FieldContext;
use crate::field::mount::{CONTROL_CLASSES, control_attrs, control_inline_styles};
use crate::listbox;

/// 组合框的根：输入行与锚定在它下面的弹层。
pub(crate) fn root(
    inner: &Rc<ComboboxInner>,
    context: &FieldContext,
    placeholder: &str,
) -> PlanNode {
    let mut children = vec![field_row(inner, context, placeholder), overlay(inner)];
    children.shrink_to_fit();
    styled_element(
        "view",
        Vec::new(),
        ROOT_STYLES.as_slice(),
        Vec::new(),
        children,
    )
}

fn field_row(inner: &Rc<ComboboxInner>, context: &FieldContext, placeholder: &str) -> PlanNode {
    let input = input_node(inner, context, placeholder);
    let clear = clear_slot(inner);
    let chevron = chevron_slot(inner);
    styled_element(
        "view",
        Vec::new(),
        FIELD_STYLES.as_slice(),
        Vec::new(),
        vec![input, clear, chevron],
    )
}

fn input_node(inner: &Rc<ComboboxInner>, context: &FieldContext, placeholder: &str) -> PlanNode {
    let open: Read<bool> = Read::from(inner.open);
    let mut attrs = vec![
        semantic_role(Role::Combobox),
        semantic_label(inner.label.clone()),
        semantic_state(AttrKey::Expanded, open),
        semantic_relation(AttrKey::Controls, inner.panel),
        keyed_attr("value", AttrKey::Value, Read::<String>::from(inner.text)),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(true)),
        on_click({
            let inner = Rc::clone(inner);
            move |event: &mut ClickEvent| inner.input_click(event)
        }),
        on_keydown({
            let inner = Rc::clone(inner);
            move |event: &mut KeyEvent| inner.input_key(event)
        }),
        on_input({
            let inner = Rc::clone(inner);
            move |event: &mut InputEvent| inner.handle_input(event)
        }),
        on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ChangeEvent| inner.input_change(event)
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
    if !placeholder.is_empty() {
        attrs.push(keyed_attr(
            "placeholder",
            AttrKey::Placeholder,
            Read::<String>::Static(placeholder.to_owned()),
        ));
    }
    attrs.extend(control_attrs(context));
    styled_element_with_ref(
        "text-input",
        context.control(),
        attrs,
        if is_rtl(inner) {
            INPUT_STYLES_RTL.as_slice()
        } else {
            INPUT_STYLES.as_slice()
        },
        control_inline_styles(context),
        Vec::new(),
    )
}

const fn is_rtl(inner: &ComboboxInner) -> bool {
    matches!(
        inner.direction,
        zenui_behavior::roving::RovingDirection::Rtl
    )
}

fn clear_slot(inner: &Rc<ComboboxInner>) -> PlanNode {
    let visible = memo({
        let inner = Rc::clone(inner);
        move || inner.can_clear()
    });
    show(
        visible,
        {
            let inner = Rc::clone(inner);
            move || Ok(MountPlan::new(vec![clear_button(&inner)]))
        },
        None,
    )
}

fn clear_button(inner: &Rc<ComboboxInner>) -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::Button),
            semantic_label("Clear value"),
            keyed_attr("disabled", AttrKey::Disabled, inner.disabled_read()),
            keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
            on_click({
                let inner = Rc::clone(inner);
                move |event: &mut ClickEvent| {
                    event.consume();
                    inner.clear();
                }
            }),
        ],
        if is_rtl(inner) {
            CLEAR_STYLES_RTL.as_slice()
        } else {
            CLEAR_STYLES.as_slice()
        },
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

fn chevron_slot(inner: &Rc<ComboboxInner>) -> PlanNode {
    let label = memo({
        let open = inner.open;
        move || {
            if open.get() {
                String::from("Hide options")
            } else {
                String::from("Show options")
            }
        }
    });
    styled_element(
        "view",
        vec![
            semantic_role(Role::Button),
            semantic_label(label),
            keyed_attr("disabled", AttrKey::Disabled, inner.disabled_read()),
            keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
            on_click({
                let inner = Rc::clone(inner);
                move |event: &mut ClickEvent| {
                    event.consume();
                    if !inner.is_disabled() {
                        inner.toggle();
                    }
                    let _ = inner.input.focus();
                }
            }),
        ],
        if is_rtl(inner) {
            CHEVRON_STYLES_RTL.as_slice()
        } else {
            CHEVRON_STYLES.as_slice()
        },
        Vec::new(),
        vec![styled_element(
            "icon",
            vec![attr("name", "chevron-down")],
            ICON_STYLES.as_slice(),
            Vec::new(),
            Vec::new(),
        )],
    )
}

fn overlay(inner: &Rc<ComboboxInner>) -> PlanNode {
    let attrs = vec![
        semantic_role(Role::List),
        semantic_label(inner.list_label.clone()),
        semantic_state(AttrKey::MultiSelectable, Read::<bool>::Static(false)),
        semantic_relation(AttrKey::Anchor, inner.input),
        attr("side", "bottom"),
        attr(
            "align",
            match inner.direction {
                zenui_behavior::roving::RovingDirection::Ltr => "start",
                _ => "end",
            },
        ),
        attr("offset", "4"),
        keyed_attr("open", AttrKey::Open, Read::from(inner.open)),
        on_anchor_visibility({
            let inner = Rc::clone(inner);
            move |event: &mut AnchorVisibilityEvent| {
                inner.handle_anchor_visibility(event.visible());
            }
        }),
        on_anchor_lost({
            let inner = Rc::clone(inner);
            move |_event: &mut AnchorLostEvent| inner.handle_anchor_lost()
        }),
    ];
    styled_element_with_ref(
        "overlay",
        inner.panel,
        attrs,
        listbox::panel_styles(),
        vec![listbox::max_height(inner.max_height)],
        content(inner),
    )
}

fn content(inner: &Rc<ComboboxInner>) -> Vec<PlanNode> {
    let mut children = Vec::with_capacity(inner.render.len() + 2);
    for (entry_index, entry) in inner.render.iter().enumerate() {
        let visible = inner.row_visibility(entry_index);
        match entry {
            crate::listbox::controller::RenderEntry::Option(index) => {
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
            crate::listbox::controller::RenderEntry::GroupLabel(label) => {
                let label = label.clone();
                children.push(show(
                    visible,
                    move || Ok(MountPlan::new(vec![listbox::group_label_node(&label)])),
                    None,
                ));
            }
            crate::listbox::controller::RenderEntry::Separator => {
                children.push(show(
                    visible,
                    || Ok(MountPlan::new(vec![listbox::separator_node()])),
                    None,
                ));
            }
        }
    }
    let empty = memo({
        let inner = Rc::clone(inner);
        move || {
            let visible = inner.visible.get();
            visible.options.is_empty() && !visible.pending && !inner.loading.current()
        }
    });
    let loading = memo({
        let inner = Rc::clone(inner);
        move || {
            let visible = inner.visible.get();
            visible.options.is_empty() && (visible.pending || inner.loading.current())
        }
    });
    children.push(show(
        loading,
        {
            let text = inner.loading_text.clone();
            move || Ok(MountPlan::new(vec![status(&text)]))
        },
        None,
    ));
    children.push(show(
        empty,
        {
            let text = inner.empty_text.clone();
            move || Ok(MountPlan::new(vec![status(&text)]))
        },
        None,
    ));
    children
}

fn status(text: &Read<String>) -> PlanNode {
    let text = text.clone();
    styled_element(
        "text",
        Vec::new(),
        listbox::status_styles(),
        Vec::new(),
        vec![PlanNode::Text(text)],
    )
}

fn row(inner: &Rc<ComboboxInner>, index: usize) -> PlanNode {
    let slot = &inner.options[index];
    let slot_disabled = slot.disabled;
    let view = inner.view;
    let highlighted: Read<bool> = Read::from(memo(move || view.get().active == Some(index)));
    let disabled: Read<bool> = Read::from(memo({
        let inner = Rc::clone(inner);
        move || inner.is_disabled() || slot_disabled
    }));
    let mut attrs = vec![
        semantic_role(Role::ListItem),
        semantic_label(Read::Static(slot.label.clone())),
        semantic_state(AttrKey::Highlighted, highlighted),
        semantic_state(AttrKey::ReadOnly, inner.read_only_read()),
        keyed_attr("disabled", AttrKey::Disabled, disabled),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
        on_click({
            let inner = Rc::clone(inner);
            move |event: &mut ClickEvent| inner.row_click(event, index)
        }),
        on_focus({
            let inner = Rc::clone(inner);
            move |_event: &mut zenui_view::FocusEvent| inner.row_focus(index)
        }),
    ];
    if inner.policy == CommitPolicy::Selection {
        let selected: Read<bool> = Read::from(memo(move || view.get().is_selected(index)));
        attrs.push(semantic_state(AttrKey::Selected, selected));
        attrs.push(on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ChangeEvent| inner.row_change(event, index)
        }));
    }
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
        listbox::row_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(slot.label.clone()))],
    )
}

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal combobox class literal {classes:?}: {errors:?}")
    })
}

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("flex-col w-full"));
static FIELD_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed("relative flex-row items-center w-full"));
static CLEAR_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "absolute top-0 bottom-0 right-8 flex items-center justify-center w-4 h-4 rounded-sm text-muted hover:bg-control",
    )
});
static CLEAR_STYLES_RTL: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "absolute top-0 bottom-0 left-8 flex items-center justify-center w-4 h-4 rounded-sm text-muted hover:bg-control",
    )
});
static CHEVRON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "absolute top-0 bottom-0 right-2 flex items-center justify-center w-4 h-4 rounded-sm text-muted hover:bg-control",
    )
});
static CHEVRON_STYLES_RTL: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parsed(
        "absolute top-0 bottom-0 left-2 flex items-center justify-center w-4 h-4 rounded-sm text-muted hover:bg-control",
    )
});
static INPUT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed_input(false));
static INPUT_STYLES_RTL: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed_input(true));
static ICON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed("w-4 h-4"));

/// 输入文本给右侧（RTL 为左侧）的两个 16px affordance 留出空间。
fn parsed_input(rtl: bool) -> Vec<StyleDeclaration> {
    let classes = if rtl {
        format!("{CONTROL_CLASSES} pl-12")
    } else {
        format!("{CONTROL_CLASSES} pr-12")
    };
    parse_class_literal(&classes).unwrap_or_else(|errors| {
        panic!("invalid internal combobox input class literal {classes:?}: {errors:?}")
    })
}

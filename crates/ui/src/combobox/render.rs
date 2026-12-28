//! combobox 的挂载计划：可编辑输入、清空/展开 affordance 与锚定弹层。
//!
//! 输入是 `text-input` 并发布 `combobox` 角色、展开状态、到弹层的 `controls`
//! 关系与已提交编辑文本；弹层根是 List 选择容器与滚动容器。选项行的可见性
//! 来自同一份过滤视图，选中与高亮来自同一份已提交状态。清空与展开按钮是
//! 不进入 Tab 顺序的 `view` 按钮；点击后把焦点交还输入框。

use std::rc::Rc;

use zenui_behavior::kernel::ChangeSource;
use zenui_runtime::{Read, memo};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, PlacementAlign, PlacementSide, Role};
use zenui_view::{
    ClickEvent, InputEvent, KeyEvent, MountPlan, PlanNode, WindowClosedEvent, WindowHiddenEvent,
    attr, keyed_attr, on_change, on_click, on_focus, on_input, on_keydown, on_window_closed,
    on_window_hidden, semantic_label, semantic_relation, semantic_role, semantic_state, show,
};

use super::controller::{ComboboxInner, CommitPolicy};
use crate::field::FieldContext;
use crate::field::mount::{control_attrs, control_inline_styles};
use crate::field::styles::control_styles;
use crate::listbox;
use crate::overlay_shell::AnchoredSurface;

/// 组合框的根：输入行与锚定在它下面的弹层。
pub(crate) fn root(
    inner: &Rc<ComboboxInner>,
    context: &FieldContext,
    placeholder: &str,
) -> PlanNode {
    let mut children = vec![field_row(inner, context, placeholder), overlay(inner)];
    children.shrink_to_fit();
    crate::ui_element("view", Vec::new(), *ROOT_STYLES, Vec::new(), children)
}

fn field_row(inner: &Rc<ComboboxInner>, context: &FieldContext, placeholder: &str) -> PlanNode {
    let input = input_node(inner, context, placeholder);
    let clear = clear_slot(inner);
    let chevron = chevron_slot(inner);
    crate::ui_element(
        "view",
        Vec::new(),
        *FIELD_STYLES,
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
    crate::ui_element_with_ref(
        "text-input",
        context.control(),
        attrs,
        if is_rtl(inner) {
            *INPUT_STYLES_RTL
        } else {
            *INPUT_STYLES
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
    crate::ui_element(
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
                    let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
                    inner.clear(source);
                }
            }),
        ],
        if is_rtl(inner) {
            *CLEAR_STYLES_RTL
        } else {
            *CLEAR_STYLES
        },
        Vec::new(),
        vec![crate::ui_element(
            "icon",
            vec![attr("name", "x")],
            *ICON_STYLES,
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
    crate::ui_element(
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
                        let source =
                            Some(ChangeSource::of_input(event.source(), event.pointer_type()));
                        inner.toggle(source);
                    }
                    let _ = inner.input.focus();
                }
            }),
        ],
        if is_rtl(inner) {
            *CHEVRON_STYLES_RTL
        } else {
            *CHEVRON_STYLES
        },
        Vec::new(),
        vec![crate::ui_element(
            "icon",
            vec![attr("name", "chevron-down")],
            *ICON_STYLES,
            Vec::new(),
            Vec::new(),
        )],
    )
}

fn overlay(inner: &Rc<ComboboxInner>) -> PlanNode {
    // 场景放置层已按窗口书写方向把垂直边上的逻辑 `Start` 镜像到 RTL 右缘，
    // 这里直接传逻辑 `Start`，避免与渲染层二次翻转。
    AnchoredSurface::new(
        Rc::clone(inner),
        inner.input,
        Read::from(inner.open),
        PlacementSide::Bottom,
        PlacementAlign::Start,
        Read::Static(String::from("4")),
        None,
        listbox::panel_styles(),
    )
    .overlay_flat(
        Some(inner.panel),
        vec![
            semantic_role(Role::List),
            semantic_label(inner.list_label.clone()),
            semantic_state(AttrKey::MultiSelectable, Read::<bool>::Static(false)),
        ],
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
    crate::ui_element(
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
    let highlighted: Read<bool> = Read::from(memo(move || view.with(|v| v.active == Some(index))));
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
        let selected: Read<bool> = Read::from(memo(move || view.with(|v| v.is_selected(index))));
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
    crate::ui_element_with_ref(
        "view",
        inner.refs[index],
        attrs,
        listbox::row_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(slot.label.clone()))],
    )
}

static ROOT_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col w-full"));
static FIELD_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("relative flex flex-row items-center w-full"));
static CLEAR_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "absolute top-0 bottom-0 right-8 flex items-center justify-center w-4 h-4 rounded-sm text-muted-foreground hover:bg-muted"
    )
});
static CLEAR_STYLES_RTL: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "absolute top-0 bottom-0 left-8 flex items-center justify-center w-4 h-4 rounded-sm text-muted-foreground hover:bg-muted"
    )
});
static CHEVRON_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "absolute top-0 bottom-0 right-2 flex items-center justify-center w-4 h-4 rounded-sm text-muted-foreground hover:bg-muted"
    )
});
static CHEVRON_STYLES_RTL: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(
    || {
        crate::ui_recipe!(
            "absolute top-0 bottom-0 left-2 flex items-center justify-center w-4 h-4 rounded-sm text-muted-foreground hover:bg-muted"
        )
    },
);
static INPUT_STYLES: ::std::sync::LazyLock<[&'static Sheet; 2]> =
    ::std::sync::LazyLock::new(|| [control_styles(), crate::ui_recipe!("pr-12")]);
static INPUT_STYLES_RTL: ::std::sync::LazyLock<[&'static Sheet; 2]> =
    ::std::sync::LazyLock::new(|| [control_styles(), crate::ui_recipe!("pl-12")]);
static ICON_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("w-4 h-4"));

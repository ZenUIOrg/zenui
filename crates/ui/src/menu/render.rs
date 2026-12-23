//! 菜单面板与下拉 trigger 的挂载计划。
//!
//! 面板、行、分隔线与分组都只使用类型化角色、状态与 token 化 class；可见
//! 文本、勾选指示、展开箭头与禁用外观都从同一份已提交行为状态派生。子菜单
//! 是其菜单项元素的逻辑子级 overlay，辅助功能结构与视觉嵌套一致。

use zenui_runtime::{MountPlan, Read, memo};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, PlacementAlign, PlacementSide, Role};
use zenui_style::{Color, Length, token::ColorToken};
use zenui_view::{
    PlanNode, WindowClosedEvent, WindowHiddenEvent, attr, keyed_attr, on_change, on_click,
    on_focus, on_keydown, on_pointer_enter, on_window_closed, on_window_hidden, semantic_label,
    semantic_relation, semantic_role, semantic_state, semantic_text, show,
};

use super::controller::{MenuInner, RenderEntry, SlotKind};
use super::options::DropdownMenuOptions;
use crate::overlay_shell::{AnchoredSurface, SurfacePanel};

/// 根面板（含下拉菜单的根面板）。
pub(crate) fn root_panel(inner: &std::rc::Rc<MenuInner>) -> PlanNode {
    let mut attrs = vec![semantic_role(Role::Menu)];
    if let Some(label) = &inner.label {
        attrs.push(semantic_label(label.clone()));
    }
    if !inner.has_root_popup() {
        // 裸 Menu 没有根 popup：窗口事实只收束自身子菜单与瞬态，根的内联
        // 可见性仍由包含它的宿主 overlay 决定。
        let hidden = std::rc::Rc::clone(inner);
        let closed = std::rc::Rc::clone(inner);
        attrs.push(on_window_hidden(move |_event: &mut WindowHiddenEvent| {
            hidden.window_hidden();
        }));
        attrs.push(on_window_closed(move |_event: &mut WindowClosedEvent| {
            closed.window_closed();
        }));
    }
    crate::ui_element_with_ref(
        "view",
        inner.panel,
        attrs,
        *PANEL_STYLES,
        Vec::new(),
        level_nodes(inner, &inner.roots),
    )
}

/// 下拉菜单：trigger 与锚定在 trigger 上的根 overlay。
pub(crate) fn dropdown(
    inner: &std::rc::Rc<MenuInner>,
    trigger_label: Read<String>,
    options: &DropdownMenuOptions,
) -> PlanNode {
    let trigger = inner.trigger().expect("the dropdown registers a trigger");
    let open: Read<bool> = Read::from({
        let view = inner.view;
        memo(move || view.get().open)
    });
    let label = trigger_label.clone();
    let mut attrs = vec![
        semantic_label(trigger_label),
        semantic_state(AttrKey::Expanded, open.clone()),
        semantic_relation(AttrKey::Controls, inner.panel),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::Static(options.trigger_disabled),
        ),
        on_click({
            let inner = std::rc::Rc::clone(inner);
            move |event: &mut zenui_view::ClickEvent| inner.on_trigger_click(event)
        }),
        on_keydown({
            let inner = std::rc::Rc::clone(inner);
            move |event: &mut zenui_view::KeyEvent| inner.trigger_key(event)
        }),
        on_window_hidden({
            let inner = std::rc::Rc::clone(inner);
            move |_event: &mut WindowHiddenEvent| inner.window_hidden()
        }),
        on_window_closed({
            let inner = std::rc::Rc::clone(inner);
            move |_event: &mut WindowClosedEvent| inner.window_closed()
        }),
    ];
    if let Some(key) = options.trigger_access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::Static(key.to_string()),
        ));
    }
    let mut children = Vec::new();
    if let Some(icon) = options.trigger_icon {
        children.push(icon_node(icon));
    }
    children.push(PlanNode::Text(label));
    let button = crate::ui_element_with_ref(
        "button",
        trigger,
        attrs,
        *TRIGGER_STYLES,
        Vec::new(),
        children,
    );
    let overlay = AnchoredSurface::new(
        std::rc::Rc::clone(inner),
        trigger,
        open,
        PlacementSide::Bottom,
        PlacementAlign::Start,
        Read::Static(String::from("4")),
        None,
        *OVERLAY_STYLES,
    )
    .overlay_node(root_panel(inner));
    crate::ui_element(
        "view",
        Vec::new(),
        *WRAPPER_STYLES,
        Vec::new(),
        vec![button, overlay],
    )
}

/// 渲染一层菜单内容。
fn level_nodes(inner: &std::rc::Rc<MenuInner>, entries: &[RenderEntry]) -> Vec<PlanNode> {
    entries
        .iter()
        .map(|entry| match entry {
            RenderEntry::Item(id) => row(inner, *id),
            RenderEntry::Separator => separator(),
            RenderEntry::Group { label, entries } => group(inner, label, entries),
        })
        .collect()
}

/// 一个菜单项元素；子菜单项把自己的 overlay 作为逻辑子级。
fn row(inner: &std::rc::Rc<MenuInner>, id: usize) -> PlanNode {
    let slot = &inner.slots[id];
    let view = inner.view;
    let path = slot.path.clone();
    let index = slot.index;
    let level = slot.path.len() - 1;
    let checked: Read<bool> = Read::from(memo(move || {
        view.get().checked.get(id).copied().unwrap_or(false)
    }));
    let expanded: Read<bool> = Read::from(memo(move || view.get().path.starts_with(&path)));
    let tab_stop: Read<bool> = Read::from(memo(move || {
        let view = view.get();
        view.open && view.path.len() == level && view.active == Some(index)
    }));
    let mut attrs = vec![
        semantic_role(Role::MenuItem),
        semantic_label(Read::Static(slot.label.clone())),
        keyed_attr("disabled", AttrKey::Disabled, Read::Static(slot.disabled)),
        keyed_attr("tab-index", AttrKey::TabIndex, tab_stop),
        on_click({
            let inner = std::rc::Rc::clone(inner);
            move |event: &mut zenui_view::ClickEvent| inner.on_item_click(event, id)
        }),
        on_keydown({
            let inner = std::rc::Rc::clone(inner);
            move |event: &mut zenui_view::KeyEvent| inner.item_key(event)
        }),
        on_focus({
            let inner = std::rc::Rc::clone(inner);
            move |event: &mut zenui_view::FocusEvent| inner.on_item_focus(event)
        }),
        on_pointer_enter({
            let inner = std::rc::Rc::clone(inner);
            move |event: &mut zenui_view::PointerEvent| inner.on_item_pointer_enter(event, id)
        }),
    ];
    match slot.kind {
        SlotKind::Checkbox => {
            attrs.push(keyed_attr("checked", AttrKey::Checked, checked.clone()));
            attrs.push(on_change({
                let inner = std::rc::Rc::clone(inner);
                move |event: &mut zenui_view::ChangeEvent| inner.on_item_change(event, id)
            }));
        }
        SlotKind::Radio { .. } => {
            attrs.push(semantic_state(AttrKey::Selected, checked.clone()));
            attrs.push(on_change({
                let inner = std::rc::Rc::clone(inner);
                move |event: &mut zenui_view::ChangeEvent| inner.on_item_change(event, id)
            }));
        }
        SlotKind::Submenu => {
            attrs.push(semantic_state(AttrKey::Expanded, expanded.clone()));
            attrs.push(on_change({
                let inner = std::rc::Rc::clone(inner);
                move |event: &mut zenui_view::ChangeEvent| inner.on_item_change(event, id)
            }));
        }
        SlotKind::Action => {}
    }
    if let Some(key) = slot.access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::Static(key.to_string()),
        ));
    }
    let mut children = Vec::new();
    if slot.is_checkable() {
        children.push(indicator(slot.kind, checked));
    }
    if let Some(icon) = slot.icon {
        children.push(icon_node(icon));
    }
    children.push(PlanNode::Text(Read::Static(slot.label.clone())));
    if let Some(shortcut) = &slot.shortcut {
        children.push(crate::ui_element(
            "text",
            Vec::new(),
            *SHORTCUT_STYLES,
            Vec::new(),
            vec![PlanNode::Text(Read::Static(shortcut.clone()))],
        ));
    }
    if slot.is_submenu() {
        children.push(crate::ui_element(
            "icon",
            vec![attr("name", "chevron-right")],
            *CHEVRON_STYLES,
            Vec::new(),
            Vec::new(),
        ));
        children.push(submenu_overlay(inner, id, expanded));
    }
    crate::ui_element_with_ref(
        "view",
        slot.element,
        attrs,
        *ROW_STYLES,
        Vec::new(),
        children,
    )
}

/// 复选/单选指示槽；未勾选时保留占位，标签因此对齐。
fn indicator(kind: SlotKind, checked: Read<bool>) -> PlanNode {
    let marker = show(
        checked,
        move || {
            let mark = match kind {
                SlotKind::Radio { .. } => {
                    crate::ui_element("view", Vec::new(), *DOT_STYLES, Vec::new(), Vec::new())
                }
                _ => icon_node("check"),
            };
            Ok(MountPlan::new(vec![mark]))
        },
        None,
    );
    let styles = match kind {
        SlotKind::Radio { .. } => *RADIO_INDICATOR_STYLES,
        _ => *INDICATOR_STYLES,
    };
    crate::ui_element("view", Vec::new(), styles, Vec::new(), vec![marker])
}

/// 子菜单事实路由：同一控制器的 `MenuId` 维度事实。
#[derive(Clone)]
struct SubmenuFacts {
    inner: std::rc::Rc<MenuInner>,
    id: usize,
}

impl crate::overlay_shell::AnchoredFacts for SubmenuFacts {
    fn anchor_visible(&self, visible: bool) {
        self.inner.submenu_anchor_visibility(self.id, visible);
    }

    fn anchor_lost(&self) {
        self.inner.submenu_anchor_lost(self.id);
    }
}

/// 子菜单 overlay：锚定到菜单项元素，沿逻辑行尾方向展开。
fn submenu_overlay(inner: &std::rc::Rc<MenuInner>, id: usize, expanded: Read<bool>) -> PlanNode {
    let slot = &inner.slots[id];
    let side = match inner.direction {
        zenui_behavior::roving::RovingDirection::Ltr => PlacementSide::Right,
        _ => PlacementSide::Left,
    };
    // 子菜单面板是父项元素的逻辑子级；面板空白、分隔线与分组标签上的
    // 点击必须止于此，不能回落成父项的一次激活。
    let panel = SurfacePanel::new(*PANEL_STYLES)
        .attr(semantic_role(Role::Menu))
        .attr(on_click(|event: &mut zenui_view::ClickEvent| {
            event.consume()
        }))
        .children(level_nodes(inner, &slot.children));
    AnchoredSurface::new(
        SubmenuFacts {
            inner: std::rc::Rc::clone(inner),
            id,
        },
        slot.element,
        expanded,
        side,
        PlacementAlign::Start,
        Read::Static(String::from("4")),
        None,
        *OVERLAY_STYLES,
    )
    .overlay(panel)
}

fn group(inner: &std::rc::Rc<MenuInner>, label: &str, entries: &[RenderEntry]) -> PlanNode {
    let mut children = vec![crate::ui_element(
        "text",
        Vec::new(),
        *GROUP_LABEL_STYLES,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(label.to_owned()))],
    )];
    children.extend(level_nodes(inner, entries));
    crate::ui_element(
        "view",
        vec![
            semantic_role(Role::Group),
            semantic_label(Read::Static(label.to_owned())),
        ],
        *GROUP_STYLES,
        Vec::new(),
        children,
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

fn icon_node(name: &'static str) -> PlanNode {
    let styles = if matches!(name, "chevron-left" | "chevron-right") {
        *CHEVRON_STYLES
    } else {
        *ICON_STYLES
    };
    crate::ui_element(
        "icon",
        vec![attr("name", name)],
        styles,
        Vec::new(),
        Vec::new(),
    )
}

// 菜单根与子菜单共用的 overlay 根过渡：进入/退出沿用 `motion.duration.fast`
// 与标准曲线；场景在 `reduced_motion` 下直接使用最终值（与高对比度正交）。
static OVERLAY_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("transition duration-150"));
static PANEL_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "flex flex-col gap-1 p-1 bg-surface rounded-md shadow-md border border-border min-w-24"
    )
});
static ROW_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "flex flex-row items-center gap-2 px-2 py-1 rounded-sm text-sm text-foreground hover:bg-muted focus:bg-muted disabled:opacity-50 disabled:text-disabled-foreground"
    )
});
static TRIGGER_STYLES: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "flex flex-row items-center gap-2 px-3 py-2 rounded-sm bg-muted text-foreground hover:bg-muted-hover disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2"
    )
});
static WRAPPER_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col"));
static SHORTCUT_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-xs text-muted-foreground"));
static GROUP_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col gap-1"));
static GROUP_LABEL_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-xs text-muted-foreground px-2 py-1"));
static INDICATOR_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-row items-center w-4 h-4"));
static RADIO_INDICATOR_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-row items-center w-4 h-4 p-1"));
static DOT_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("w-2 h-2 rounded-full bg-primary"));
static ICON_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("w-4 h-4"));
static CHEVRON_STYLES: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("w-4 h-4 rtl:-scale-x-100"));

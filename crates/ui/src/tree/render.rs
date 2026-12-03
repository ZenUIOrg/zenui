//! `Tree` 的挂载计划：滚动容器、可见行条件与行内结构。
//!
//! 每个节点是一个 `Show`：条件来自同一份派生可见集合，分支 factory 只在
//! 行可见时运行。因此收起子树既没有元素、没有元素引用，也没有辅助功能
//! 节点；可见行数变化时只有真正跨越可见边界的行挂载或卸载。行间缩进是
//! 行的逻辑首个子元素，RTL 中随 flex 行方向自动落到行首。
//!
//! 行的角色、名称、层级、展开与选中状态、tab stop、禁用标记与全部输入
//! 处理器都来自同一份已提交行为状态；样式只使用 token 化 class 与
//! [`TreeOptions`] 的显式尺寸，不含颜色常量。
//!
//! [`TreeOptions`]: super::TreeOptions

use std::rc::Rc;

use zenui_runtime::{MountPlan, MountResult, Read, element_ref};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Length, Property};
use zenui_view::{
    InlineStyle, PlanNode, StyleSlot, keyed_attr, on_blur, on_change, on_click, on_focus,
    on_keydown, semantic_label, semantic_role, semantic_state, semantic_text, show, styled_element,
    styled_element_with_ref,
};

use crate::props::BoolSource;

use super::controller::TreeInner;
use super::styles::{chevron_styles, icon_styles, panel_styles, row_styles};

/// 每一层级的行首缩进。
const INDENT_PER_LEVEL: f32 = 12.0;

/// 树根：有界视口的滚动容器与辅助功能 Tree 容器。
pub(crate) fn tree_plan(inner: &Rc<TreeInner>) -> PlanNode {
    let mut children = Vec::with_capacity(inner.node_count());
    for index in 0..inner.node_count() {
        let when = Read::<bool>::from(inner.visible_flags[index]);
        let inner = Rc::clone(inner);
        children.push(show(when, move || row(&inner, index), None));
    }
    let attrs = vec![
        semantic_role(Role::Tree),
        semantic_label(inner.label.clone()),
        semantic_state(AttrKey::MultiSelectable, Read::<bool>::Static(false)),
    ];
    styled_element(
        "view",
        attrs,
        panel_styles(),
        vec![length_style(Property::MaxHeight, inner.max_height)],
        children,
    )
}

/// 一个可见行的挂载计划；由该行的 `Show` 分支 factory 调用。
///
/// 每次重建都登记新的元素引用，旧引用随分支卸载失效；适配器始终从同一
/// 张表读取当前引用，不会把焦点或显露排到已卸载行。
fn row(inner: &Rc<TreeInner>, index: usize) -> MountResult<MountPlan> {
    let slot = &inner.slots[index];
    let reference = element_ref();
    inner.register_ref(index, reference);

    let expanded = slot
        .has_children()
        .then(|| inner.expanded_bool(slot.key.clone()));
    let selected = inner.selected_bool(slot.key.clone());
    let tab_stop = inner.tab_stop_bool(index);

    let mut attrs = vec![
        semantic_role(Role::TreeItem),
        semantic_label(Read::<String>::Static(slot.label.clone())),
        semantic_state(AttrKey::Selected, Read::<bool>::from(selected)),
        semantic_text(
            AttrKey::Level,
            Read::<String>::Static(u8::try_from(slot.level).unwrap_or(u8::MAX).to_string()),
        ),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::from(tab_stop)),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::<bool>::Static(slot.disabled),
        ),
        on_click({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ClickEvent| inner.handle_click(event, index)
        }),
        on_change({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::ChangeEvent| inner.handle_change(event, index)
        }),
        on_keydown({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::KeyEvent| inner.handle_key(event, index)
        }),
        on_focus({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::FocusEvent| inner.handle_focus(event, index)
        }),
        on_blur({
            let inner = Rc::clone(inner);
            move |event: &mut zenui_view::BlurEvent| inner.handle_blur(event, index)
        }),
    ];
    if let Some(expanded) = expanded {
        attrs.push(semantic_state(
            AttrKey::Expanded,
            Read::<bool>::from(expanded),
        ));
    }

    let mut children = Vec::with_capacity(4);
    let indent = f32::from(slot.level.saturating_sub(1)) * INDENT_PER_LEVEL;
    if indent > 0.0 {
        children.push(styled_element(
            "view",
            vec![semantic_role(Role::Spacer)],
            &[],
            vec![length_style(Property::Width, Length::px(indent))],
            Vec::new(),
        ));
    }
    if let Some(expanded) = expanded {
        children.push(styled_element(
            "icon",
            vec![keyed_attr(
                "name",
                AttrKey::Name,
                BoolSource::memo(expanded).icon_name("chevron-down", "chevron-right"),
            )],
            chevron_styles(),
            Vec::new(),
            Vec::new(),
        ));
    }
    if let Some(icon) = &slot.icon {
        children.push(styled_element(
            "icon",
            vec![keyed_attr(
                "name",
                AttrKey::Name,
                Read::<String>::Static(icon.clone()),
            )],
            icon_styles(),
            Vec::new(),
            Vec::new(),
        ));
    }
    children.push(PlanNode::Text(Read::<String>::Static(slot.label.clone())));

    let row = styled_element_with_ref(
        "view",
        reference,
        attrs,
        row_styles(),
        vec![length_style(Property::Height, inner.row_height)],
        children,
    );
    Ok(MountPlan::new(vec![row]))
}

fn length_style(property: Property, value: Length) -> InlineStyle {
    InlineStyle {
        property,
        slot: StyleSlot::Length(Read::Static(value)),
    }
}

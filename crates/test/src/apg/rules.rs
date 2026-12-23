//! 多个 pattern 共用的静态规则：找到控件、名称、方向与拥有的角色。

use zenui::presentation::NodeId;
use zenui::style::vocabulary::Role;
use zenui::view::Key;

use super::context::{Checked, Context};
use super::tree::PatternNode;

/// 控件的主轴方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Orientation {
    Horizontal,
    Vertical,
}

/// APG 的 widget 角色：复合控件除了自己的项之外不应拥有它们。
fn is_widget(node: &PatternNode) -> bool {
    node.tag == "text-input"
        || node.role.is_some_and(|role| {
            matches!(
                role,
                Role::Button
                    | Role::Checkbox
                    | Role::Combobox
                    | Role::Cell
                    | Role::GridCell
                    | Role::Link
                    | Role::MenuItem
                    | Role::MenuItemCheckbox
                    | Role::MenuItemRadio
                    | Role::ListItem
                    | Role::Option
                    | Role::Radio
                    | Role::Slider
                    | Role::SpinButton
                    | Role::Switch
                    | Role::Tab
                    | Role::TreeItem
            )
        })
}

/// pattern 的元素：`root` 自身、它里面的一个，或它控制的弹层。
pub(crate) fn find_widget(ctx: &Context<'_, '_>, root: usize, roles: &[Role]) -> Option<usize> {
    let tree = ctx.tree();
    if tree
        .node(root)
        .role
        .is_some_and(|role| roles.contains(&role))
    {
        return Some(root);
    }
    if let Some(inside) = tree
        .with_role(root, roles)
        .into_iter()
        .find(|&position| position != root)
    {
        return Some(inside);
    }
    tree.scope(root)
        .into_iter()
        .find_map(|position| tree.popup_of(position, roles))
}

/// 控件必须有可访问名称。
pub(crate) fn require_name(ctx: &mut Context<'_, '_>, id: NodeId, source: &str) -> Checked {
    if ctx.node(id).is_none_or(|node| node.name.trim().is_empty()) {
        ctx.problem(
            Some(id),
            format!(
                "has no accessible name; give it a label or a labelled-by relation (APG {source})."
            ),
        );
    }
    Ok(())
}

/// 辅助技术读到的方向：`orientation` 语义，或角色默认。
///
/// `data-orientation` 与它不一致是问题：被告知的箭头和实际生效的箭头不同。
pub(crate) fn orientation_of(ctx: &mut Context<'_, '_>, id: NodeId) -> Orientation {
    let Some(node) = ctx.node(id) else {
        return Orientation::Vertical;
    };
    let fallback = match node.role {
        Some(Role::TabList | Role::Toolbar | Role::Slider | Role::MenuBar | Role::Separator) => {
            Some(Orientation::Horizontal)
        }
        Some(Role::List | Role::Listbox | Role::Menu | Role::Tree) => Some(Orientation::Vertical),
        _ => None,
    };
    let read = match node.orientation {
        Some(zenui::presentation::SnapshotOrientation::Horizontal) => Orientation::Horizontal,
        Some(zenui::presentation::SnapshotOrientation::Vertical) => Orientation::Vertical,
        None => fallback.unwrap_or(Orientation::Vertical),
    };
    let laid_out = node.data_orientation.as_deref();
    if let (Some(laid_out), Some(_)) = (laid_out, fallback)
        && laid_out != orientation_name(read)
    {
        ctx.problem(
            Some(id),
            format!(
                "is {laid_out} (data-orientation) but tells assistive technology it's {}; set orientation=\"{laid_out}\" (ARIA: aria-orientation).",
                orientation_name(read)
            ),
        );
    }
    read
}

/// 方向上的前进键与后退键；水平方向在从右到左时交换。
pub(crate) fn arrows_for(orientation: Orientation, rtl: bool) -> (Key, Key) {
    match orientation {
        Orientation::Vertical => (Key::ArrowDown, Key::ArrowUp),
        Orientation::Horizontal if rtl => (Key::ArrowLeft, Key::ArrowRight),
        Orientation::Horizontal => (Key::ArrowRight, Key::ArrowLeft),
    }
}

fn orientation_name(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Horizontal => "horizontal",
        Orientation::Vertical => "vertical",
    }
}

/// 标出复合控件内部不该有的 widget 角色，例如列表框里的按钮。
pub(crate) fn check_owned(
    ctx: &mut Context<'_, '_>,
    container: NodeId,
    allowed: &[Role],
    source: &str,
) -> Checked {
    let Some(position) = ctx.index(container) else {
        return Ok(());
    };
    let container_role = ctx
        .tree()
        .node(position)
        .role
        .map_or("container", |role| role.name());
    let allowed_names: Vec<&str> = allowed.iter().map(|role| role.name()).collect();
    for member in ctx.tree().scope(position) {
        if member == position {
            continue;
        }
        let node = ctx.tree().node(member);
        if !is_widget(node) || node.role.is_some_and(|role| allowed.contains(&role)) {
            continue;
        }
        let role = node.role.map_or(node.tag, |role| role.name());
        let id = node.id;
        ctx.problem(
            Some(id),
            format!(
                "is a {role} inside a {container_role}, which owns only {} elements (APG {source}).",
                allowed_names.join(" and ")
            ),
        );
    }
    Ok(())
}

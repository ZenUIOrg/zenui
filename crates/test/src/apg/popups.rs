//! 浮在页面之上的 pattern：菜单、对话框、警告对话框与组合框。
//!
//! 弹层必须已经打开：关闭的 overlay 子树不在辅助功能树里，校验看不到它。
//! 每个 pattern 检查打开的弹层与它的触发器，按它的键，并在键关闭弹层后
//! 重新打开。

use zenui::Modifiers;
use zenui::presentation::NodeId;
use zenui::style::vocabulary::Role;
use zenui::view::Key;

use super::composite::{
    Composite, Moves, check_navigation, check_tab_stop, check_typeahead, current_item, enter,
    expect_step, return_to,
};
use super::context::{Checked, Context, Flow, key_name};
use super::rules::{arrows_for, check_owned, find_widget, orientation_of, require_name};
use super::tree::PatternTree;

fn id_of(ctx: &Context<'_, '_>, position: usize) -> NodeId {
    ctx.tree().node(position).id
}

fn focus_position(ctx: &Context<'_, '_>) -> Option<usize> {
    ctx.tree().focus().and_then(|id| ctx.tree().index_of(id))
}

fn focus_description(ctx: &Context<'_, '_>) -> String {
    ctx.tree().describe(focus_position(ctx))
}

fn focus_is_inside(ctx: &Context<'_, '_>, container: NodeId) -> bool {
    ctx.index(container).is_some_and(|container| {
        focus_position(ctx).is_some_and(|focus| ctx.tree().is_in_subtree(focus, container))
    })
}

/// `container` 自己的菜单项：最近的外层菜单是它的那些（含复选与单选菜单项）。
fn own_items(tree: &PatternTree, container: usize) -> Vec<usize> {
    tree.scope(container)
        .into_iter()
        .filter(|&position| {
            if !matches!(
                tree.node(position).role,
                Some(Role::MenuItem | Role::MenuItemCheckbox | Role::MenuItemRadio)
            ) {
                return false;
            }
            let mut owner = tree.node(position).parent;
            while let Some(ancestor) = owner {
                if tree.node(ancestor).role == Some(Role::Menu) {
                    break;
                }
                owner = tree.node(ancestor).parent;
            }
            owner == Some(container)
        })
        .collect()
}

/// Escape 关闭弹层，焦点回到触发器。
fn check_escape(
    ctx: &mut Context<'_, '_>,
    popup: NodeId,
    trigger: Option<NodeId>,
    source: &str,
) -> Result<bool, Flow> {
    ctx.press(Key::Escape, Modifiers::default())?;
    if ctx
        .index(popup)
        .is_some_and(|position| ctx.tree().is_shown(position))
    {
        ctx.problem(
            Some(popup),
            format!("Escape should close it (APG {source})."),
        );
        return Ok(false);
    }
    if let Some(trigger) = trigger
        && ctx.tree().focus() != Some(trigger)
    {
        let described = ctx.tree().describe(ctx.index(popup));
        let focus = focus_description(ctx);
        ctx.problem(
            Some(trigger),
            format!(
                "focus should return here when Escape closes {described}, but went to {focus} (APG {source})."
            ),
        );
    }
    Ok(true)
}

/// 在触发器上按 `key`，检查弹层打开且焦点进入其中。
fn reopen(
    ctx: &mut Context<'_, '_>,
    trigger: NodeId,
    key: Key,
    roles: &[Role],
    source: &str,
) -> Result<Option<NodeId>, Flow> {
    if ctx.tree().focus() != Some(trigger) {
        return Ok(None);
    }
    ctx.press(key, Modifiers::default())?;
    let popup = ctx
        .index(trigger)
        .and_then(|position| ctx.tree().popup_of(position, roles));
    let Some(popup) = popup else {
        ctx.problem(
            Some(trigger),
            format!(
                "{} should open its {} (APG {source}).",
                key_name(key, Modifiers::default()),
                roles[0].name()
            ),
        );
        return Ok(None);
    };
    let popup = id_of(ctx, popup);
    if !focus_is_inside(ctx, popup) {
        let focus = focus_description(ctx);
        ctx.problem(
            Some(popup),
            format!(
                "opened with {}, but focus stayed on {focus}; it moves into the {} (APG {source}).",
                key_name(key, Modifiers::default()),
                roles[0].name()
            ),
        );
    }
    Ok(Some(popup))
}

/// 菜单：打开的菜单与它的按钮、菜单项、方向键、typeahead、Escape 与 Enter。
pub(crate) fn menu(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(popup) =
        find_widget(ctx, root, &[Role::Menu]).filter(|&position| ctx.tree().is_shown(position))
    else {
        ctx.problem(
            Some(id_of(ctx, root)),
            "has no open menu; open it before checking the menu pattern.",
        );
        return Ok(());
    };
    let popup = id_of(ctx, popup);
    let trigger = ctx
        .index(popup)
        .and_then(|position| ctx.tree().trigger_of(position))
        .map(|position| id_of(ctx, position));
    if let Some(trigger) = trigger
        && ctx
            .node(trigger)
            .is_some_and(|node| node.expanded != Some(true))
    {
        ctx.problem(
            Some(trigger),
            "has expanded=\"true\" while its menu is open (APG menu button).",
        );
    }
    check_owned(
        ctx,
        popup,
        &[Role::MenuItem, Role::MenuItemCheckbox, Role::MenuItemRadio],
        "menu",
    )?;
    let composite = Composite {
        container: popup,
        items: &|tree: &PatternTree, position: usize| own_items(tree, position),
        noun: "item",
        source: "menu",
    };
    let items = composite.items(ctx);
    if items.is_empty() {
        ctx.problem(
            Some(popup),
            "owns no menuitem; a menu's items have role menuitem (APG menu).",
        );
    }
    // Tab 离开菜单，所以菜单项不需要 tab stop，但不能超过一个。
    check_tab_stop(ctx, &composite, false)?;
    let active_descendant = focus_position(ctx)
        .and_then(|position| ctx.tree().node(position).relations.active_descendant)
        .is_some();
    // 内联菜单没有打开与关闭：焦点不必在菜单里，校验从它的 tab stop 进入。
    let popup_backed = trigger.is_some()
        || ctx
            .index(popup)
            .is_some_and(|position| ctx.tree().is_in_overlay(position));
    if popup_backed && !focus_is_inside(ctx, popup) && !active_descendant {
        let focus = focus_description(ctx);
        ctx.problem(
            Some(popup),
            format!("is open, but focus is on {focus}; opening a menu moves focus into it (APG menu button)."),
        );
        return Ok(());
    }
    if items.is_empty() {
        return Ok(());
    }
    let focus_before = ctx.tree().focus();
    let (next, previous) = arrows_for(orientation_of(ctx, popup), ctx.rtl());
    let start = match current_item(ctx, &composite) {
        Some(position) => Some(id_of(ctx, position)),
        None if popup_backed => Some(expect_step(ctx, &composite, next, true, None)?),
        None => enter(ctx, &composite)?,
    };
    check_navigation(
        ctx,
        &composite,
        Moves {
            next: &[next],
            previous: &[previous],
            wraps: None,
            home_end: true,
        },
        |_, _, _| {},
    )?;
    check_typeahead(ctx, &composite, next, previous)?;
    return_to(ctx, &composite, start, next, previous)?;
    if !popup_backed {
        if let Some(focus_before) = focus_before {
            ctx.focus(focus_before)?;
        }
        return Ok(());
    }
    if !check_escape(ctx, popup, trigger, "menu button")? {
        return Ok(());
    }
    let Some(trigger) = trigger else {
        return Ok(());
    };
    if ctx
        .node(trigger)
        .is_some_and(|node| node.expanded == Some(true))
    {
        ctx.problem(
            Some(trigger),
            "still has expanded=\"true\" after its menu closed (APG menu button).",
        );
    }
    if let Some(reopened) = reopen(ctx, trigger, Key::Enter, &[Role::Menu], "menu button")? {
        check_enter_activates(ctx, reopened, trigger)?;
    }
    Ok(())
}

/// Enter 激活普通菜单项：菜单关闭，焦点回到按钮，随后菜单重新打开。
fn check_enter_activates(ctx: &mut Context<'_, '_>, popup: NodeId, trigger: NodeId) -> Checked {
    let composite = Composite {
        container: popup,
        items: &|tree: &PatternTree, position: usize| own_items(tree, position),
        noun: "item",
        source: "menu",
    };
    let Some(item) = composite.items(ctx).into_iter().find(|&position| {
        let node = ctx.tree().node(position);
        node.expanded.is_none() && ctx.tree().is_enabled(position)
    }) else {
        return Ok(());
    };
    let item = id_of(ctx, item);
    return_to(ctx, &composite, Some(item), Key::ArrowDown, Key::ArrowUp)?;
    if current_item(ctx, &composite).map(|position| id_of(ctx, position)) != Some(item) {
        return Ok(());
    }
    ctx.press(Key::Enter, Modifiers::default())?;
    if ctx
        .index(popup)
        .is_some_and(|position| ctx.tree().is_shown(position))
    {
        ctx.problem(
            Some(item),
            "Enter should activate the item and close the menu (APG menu).",
        );
        return Ok(());
    }
    if ctx.tree().focus() != Some(trigger) {
        let focus = focus_description(ctx);
        ctx.problem(
            Some(trigger),
            format!("focus should return here when an item's Enter closes the menu, but went to {focus} (APG menu button)."),
        );
    } else {
        reopen(ctx, trigger, Key::Enter, &[Role::Menu], "menu button")?;
    }
    Ok(())
}

/// 对话框与警告对话框：名称、焦点在内、模态时 Tab 不离开、Escape 关闭。
pub(crate) fn modal(ctx: &mut Context<'_, '_>, root: usize, role: Role) -> Checked {
    let source = if role == Role::Dialog {
        "dialog (modal)"
    } else {
        "alert dialog"
    };
    let Some(popup) =
        find_widget(ctx, root, &[role]).filter(|&position| ctx.tree().is_shown(position))
    else {
        ctx.problem(
            Some(id_of(ctx, root)),
            format!(
                "has no open {}; open it before checking the {source} pattern.",
                role.name()
            ),
        );
        return Ok(());
    };
    let popup = id_of(ctx, popup);
    require_name(ctx, popup, source)?;
    if role == Role::AlertDialog
        && ctx
            .node(popup)
            .is_some_and(|node| node.relations.described_by.is_none())
    {
        ctx.problem(
            Some(popup),
            "has no described-by; an alert dialog points it at its message (APG alert dialog).",
        );
    }
    if !focus_is_inside(ctx, popup) {
        let focus = focus_description(ctx);
        ctx.problem(
            Some(popup),
            format!("is open, but focus is on {focus}; opening a dialog moves focus into it (APG {source})."),
        );
        return Ok(());
    }
    let first = ctx.tree().focus();
    let is_modal = ctx.node(popup).is_some_and(|node| node.modal == Some(true));
    let stops = ctx
        .index(popup)
        .map_or(0, |position| ctx.tree().tab_stops(position).len());
    // 模态对话框把 Tab 与 Shift+Tab 留在内部，越过两端回绕；非模态的让 Tab 继续走。
    // headless 根树没有 Tab 遍历，这一段只在窗口树上检查。
    let mut trapped = true;
    if ctx.is_window() && stops > 0 {
        for modifiers in [
            Modifiers::default(),
            Modifiers::new(true, false, false, false),
        ] {
            let from = ctx.tree().focus();
            let mut moved = false;
            for _ in 0..=stops {
                if !trapped {
                    break;
                }
                ctx.press(Key::Tab, modifiers)?;
                if !focus_is_inside(ctx, popup) {
                    trapped = false;
                }
                if ctx.tree().focus() != from {
                    moved = true;
                }
            }
            if trapped && !moved && stops > 1 {
                let described = ctx.tree().describe(from.and_then(|id| ctx.index(id)));
                ctx.problem(
                    Some(popup),
                    format!(
                        "{} keeps focus on {described}; it moves through the dialog's {stops} tab stops, wrapping at the ends (APG {source}).",
                        key_name(Key::Tab, modifiers)
                    ),
                );
            }
        }
    }
    if is_modal && !trapped {
        let focus = focus_description(ctx);
        ctx.problem(
            Some(popup),
            format!("is modal, but Tab moved focus out of it, to {focus}; it wraps inside (APG {source})."),
        );
    }
    if !focus_is_inside(ctx, popup)
        && let Some(first) = first
    {
        ctx.focus(first)?;
    }
    let trigger = ctx
        .index(popup)
        .and_then(|position| ctx.tree().trigger_of(position))
        .map(|position| id_of(ctx, position));
    let closable = trigger.is_some()
        || ctx
            .index(popup)
            .is_some_and(|position| ctx.tree().is_in_overlay(position));
    if closable
        && check_escape(ctx, popup, trigger, source)?
        && let Some(trigger) = trigger
    {
        reopen(ctx, trigger, Key::Enter, &[role], source)?;
    }
    Ok(())
}

/// 组合框：名称、`expanded`、tab stop、弹层、方向键与 Escape。
///
/// 焦点留在组合框上并用 active descendant 指名活动项，或焦点进入弹层列表
/// （仅选择的组合框），两种模型都按同一组键检查。
pub(crate) fn combobox(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(combobox) = find_widget(ctx, root, &[Role::Combobox]) else {
        ctx.problem(
            Some(id_of(ctx, root)),
            "has no element with role combobox, so it isn't a combobox.",
        );
        return Ok(());
    };
    let combobox = id_of(ctx, combobox);
    require_name(ctx, combobox, "combobox")?;
    let expanded = |ctx: &Context<'_, '_>| {
        ctx.node(combobox)
            .is_some_and(|node| node.expanded == Some(true))
    };
    if ctx
        .node(combobox)
        .is_none_or(|node| node.expanded.is_none())
    {
        ctx.problem(
            Some(combobox),
            "has no expanded state; a combobox says whether its popup is open, \"true\" or \"false\" (APG combobox).",
        );
    }
    let is_stop = ctx
        .index(combobox)
        .is_some_and(|position| ctx.tree().tab_stops(position).contains(&position));
    if !is_stop {
        ctx.problem(
            Some(combobox),
            "isn't a tab stop; a combobox takes Tab (APG combobox).",
        );
    }
    let was_open = expanded(ctx);
    ctx.focus(combobox)?;
    if !expanded(ctx) {
        ctx.press(Key::ArrowDown, Modifiers::default())?;
    }
    if !expanded(ctx) {
        ctx.problem(
            Some(combobox),
            "ArrowDown should open its popup, with expanded=\"true\" (APG combobox).",
        );
        return Ok(());
    }
    let Some(popup) = ctx.index(combobox).and_then(|position| {
        ctx.tree().popup_of(
            position,
            &[
                Role::Listbox,
                Role::List,
                Role::Tree,
                Role::Table,
                Role::Grid,
                Role::Dialog,
            ],
        )
    }) else {
        ctx.problem(
            Some(combobox),
            "is expanded, but its controls names no open listbox, list, tree, table, grid or dialog (APG combobox).",
        );
        return Ok(());
    };
    let popup = id_of(ctx, popup);
    if ctx
        .node(popup)
        .is_some_and(|node| matches!(node.role, Some(Role::Listbox | Role::List)))
    {
        let composite = Composite {
            container: popup,
            items: &|tree: &PatternTree, position: usize| {
                tree.with_role(position, &[Role::Option, Role::ListItem])
            },
            noun: "option",
            source: "combobox",
        };
        if !composite.items(ctx).is_empty() {
            // 文本输入承载的组合框把焦点留在输入框上；仅选择的组合框把焦点
            // 移进弹层列表。
            if ctx
                .node(combobox)
                .is_some_and(|node| node.tag == "text-input")
            {
                check_active_option(ctx, &composite, combobox)?;
            } else {
                check_focused_options(ctx, &composite)?;
            }
        }
    }
    // 弹层与组合框不在同一层 overlay 时，Escape 归组合框：它关掉弹层，焦点
    // 留在组合框上。同层时 Escape 关掉的是整层 overlay，由那层 overlay 的
    // pattern 校验。
    let own_layer = ctx
        .index(combobox)
        .zip(ctx.index(popup))
        .is_some_and(|(combobox, popup)| {
            ctx.tree().overlay_of(combobox) != ctx.tree().overlay_of(popup)
        });
    if own_layer {
        ctx.press(Key::Escape, Modifiers::default())?;
        if expanded(ctx) {
            ctx.problem(
                Some(combobox),
                "Escape should close its popup (APG combobox).",
            );
        }
        if ctx.tree().focus() != Some(combobox) {
            let focus = focus_description(ctx);
            ctx.problem(
                Some(combobox),
                format!("focus returns here when Escape closes the popup, but went to {focus} (APG combobox)."),
            );
        }
        if was_open && !expanded(ctx) {
            ctx.press(Key::ArrowDown, Modifiers::default())?;
        }
    }
    Ok(())
}

/// 仅选择的组合框：焦点在弹层列表里，方向键在选项之间移动焦点。
fn check_focused_options(ctx: &mut Context<'_, '_>, composite: &Composite<'_>) -> Checked {
    if !focus_is_inside(ctx, composite.container) {
        ctx.press(Key::ArrowDown, Modifiers::default())?;
    }
    if !focus_is_inside(ctx, composite.container) {
        return Ok(());
    }
    if current_item(ctx, composite).is_none() {
        ctx.problem(
            Some(composite.container),
            "ArrowDown should move focus to an option (APG combobox).",
        );
        return Ok(());
    }
    expect_step(ctx, composite, Key::ArrowDown, true, None)?;
    expect_step(ctx, composite, Key::ArrowUp, false, None)?;
    Ok(())
}

/// 可编辑的组合框：焦点留在组合框上，方向键移动 active descendant 指名的选项。
fn check_active_option(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    combobox: NodeId,
) -> Checked {
    let stays = |ctx: &mut Context<'_, '_>, key: Key| -> bool {
        if ctx.tree().focus() == Some(combobox) {
            return true;
        }
        let focus = focus_description(ctx);
        ctx.problem(
            Some(combobox),
            format!(
                "{} moved focus to {focus}; it stays on the combobox, with an active descendant naming the option (APG combobox).",
                key_name(key, Modifiers::default())
            ),
        );
        false
    };
    if current_item(ctx, composite).is_none() {
        ctx.press(Key::ArrowDown, Modifiers::default())?;
        if !stays(ctx, Key::ArrowDown) {
            return Ok(());
        }
    }
    if current_item(ctx, composite).is_none() {
        ctx.problem(
            Some(combobox),
            "ArrowDown should make an option active, with an active descendant (APG combobox).",
        );
        return Ok(());
    }
    expect_step(ctx, composite, Key::ArrowDown, true, None)?;
    if !stays(ctx, Key::ArrowDown) {
        return Ok(());
    }
    expect_step(ctx, composite, Key::ArrowUp, false, None)?;
    stays(ctx, Key::ArrowUp);
    Ok(())
}

/// 悬停提示（Tooltip）：打开的 `tooltip` 必须有可读文本且不得夺取焦点，须被某个触发器的
/// `described-by` 关系引用；若位于打开的 `overlay` 内且触发器可聚焦，校验 `Escape` 关闭。
pub(crate) fn tooltip(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(tip_pos) =
        find_widget(ctx, root, &[Role::Tooltip]).filter(|&pos| ctx.tree().is_shown(pos))
    else {
        ctx.problem(
            Some(id_of(ctx, root)),
            "has no open tooltip; open it before checking the tooltip pattern (APG tooltip).",
        );
        return Ok(());
    };
    let tip = id_of(ctx, tip_pos);
    let in_overlay = ctx.tree().is_in_overlay(tip_pos);
    if ctx
        .node(tip)
        .is_some_and(|node| node.name.trim().is_empty())
    {
        ctx.problem(
            Some(tip),
            "has empty accessible text; a tooltip must describe its trigger (APG tooltip).",
        );
    }
    if focus_is_inside(ctx, tip) {
        ctx.problem(
            Some(tip),
            "holds keyboard focus; a tooltip must never steal focus (APG tooltip).",
        );
    }
    let trigger = (0..ctx.tree().len()).find(|&pos| {
        ctx.tree()
            .node(pos)
            .relations
            .described_by_all
            .contains(&tip)
    });
    if trigger.is_none() {
        ctx.problem(
            Some(tip),
            "is not referenced by any trigger's described-by relation (APG tooltip).",
        );
        return Ok(());
    }
    if in_overlay
        && let Some(trigger_pos) = trigger
        && ctx.tree().is_enabled(trigger_pos)
        && ctx.tree().node(trigger_pos).focusable
    {
        let trigger_id = id_of(ctx, trigger_pos);
        ctx.focus(trigger_id)?;
        if ctx.index(tip).is_some_and(|pos| ctx.tree().is_shown(pos)) {
            ctx.press(Key::Escape, Modifiers::default())?;
            if ctx.index(tip).is_some_and(|pos| ctx.tree().is_shown(pos)) {
                ctx.problem(
                    Some(tip),
                    "Escape should dismiss an open overlay tooltip (APG tooltip).",
                );
            }
        }
    }
    Ok(())
}

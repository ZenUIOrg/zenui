//! 项排成一列的复合 pattern：列表框、标签页、单选组、工具栏与树。
//!
//! 每个 pattern 先检查角色、状态与唯一 tab stop，再从 tab stop 出发按它的
//! 键，最后把焦点放回开始的那一项。

use zenui::Modifiers;
use zenui::presentation::NodeId;
use zenui::style::vocabulary::Role;
use zenui::view::Key;

use super::composite::{
    Composite, Moves, check_navigation, check_tab_stop, check_typeahead, current_item, enter,
    expect_step, is_checked, return_to,
};
use super::context::{Checked, Context, key_name};
use super::rules::{arrows_for, check_owned, find_widget, orientation_of, require_name};
use super::tree::PatternTree;

fn missing(ctx: &mut Context<'_, '_>, root: usize, role: &str, pattern: &str) -> Checked {
    let id = ctx.tree().node(root).id;
    ctx.problem(
        Some(id),
        format!("has no element with role {role}, so it isn't a {pattern}."),
    );
    Ok(())
}

fn items_of(tree: &PatternTree, container: NodeId, role: Role) -> Vec<usize> {
    tree.index_of(container)
        .map_or_else(Vec::new, |position| tree.with_role(position, &[role]))
}

fn id_of(ctx: &Context<'_, '_>, position: usize) -> NodeId {
    ctx.tree().node(position).id
}

/// 列表框：选项的 `selected`、唯一 tab stop、方向键、Home/End、Space 与 typeahead。
pub(crate) fn listbox(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(list) = find_widget(ctx, root, &[Role::Listbox, Role::List]) else {
        return missing(ctx, root, "listbox", "listbox");
    };
    let list = id_of(ctx, list);
    require_name(ctx, list, "listbox")?;
    check_owned(ctx, list, &[Role::Option, Role::ListItem], "listbox")?;
    let multiple = ctx
        .node(list)
        .is_some_and(|node| node.multi_selectable == Some(true));
    let options = ctx.tree().index_of(list).map_or_else(Vec::new, |position| {
        ctx.tree()
            .with_role(position, &[Role::Option, Role::ListItem])
    });
    if options.is_empty() {
        ctx.problem(
            Some(list),
            "owns no option; a listbox's items have role option or listitem (APG listbox).",
        );
    }
    for &option in &options {
        let node = ctx.tree().node(option);
        if node.selected.is_none() && !(multiple && node.checked.is_some()) {
            ctx.problem(
                Some(node.id),
                "has no selected state; a selectable option says whether it's selected, \"true\" or \"false\" (APG listbox).",
            );
        }
    }
    let selected = options
        .iter()
        .filter(|&&option| is_checked(ctx.tree().node(option)))
        .count();
    if !multiple && selected > 1 {
        ctx.problem(
            Some(list),
            format!("has {selected} selected options without multi-selectable (APG listbox)."),
        );
    }
    let composite = Composite {
        container: list,
        items: &|tree: &PatternTree, _| {
            tree.index_of(list).map_or_else(Vec::new, |position| {
                tree.with_role(position, &[Role::Option, Role::ListItem])
            })
        },
        noun: "option",
        source: "listbox",
    };
    let (next, previous) = arrows_for(orientation_of(ctx, list), ctx.rtl());
    // 组合框的弹层列表从组合框进入，选中一项后关闭。
    let popup = ctx
        .index(list)
        .and_then(|position| ctx.tree().trigger_of(position))
        .is_some_and(|owner| ctx.tree().node(owner).role == Some(Role::Combobox));
    check_tab_stop(ctx, &composite, !popup)?;
    if options.len() < 2 {
        return Ok(());
    }
    enter(ctx, &composite)?;
    let start = check_navigation(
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
    let read_only = ctx
        .node(list)
        .is_some_and(|node| node.read_only == Some(true))
        || !ctx
            .index(list)
            .is_some_and(|position| ctx.tree().is_enabled(position));
    if !read_only && (multiple || !popup) {
        check_space_selects(ctx, &composite, next, previous, multiple)?;
    }
    check_typeahead(ctx, &composite, next, previous)?;
    return_to(ctx, &composite, start, next, previous)
}

/// 选择不跟随焦点时，Space 选中聚焦的选项；多选时再按一次取消。
fn check_space_selects(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    next: Key,
    previous: Key,
    multiple: bool,
) -> Checked {
    let before: Vec<NodeId> = composite
        .items(ctx)
        .into_iter()
        .filter(|&position| is_checked(ctx.tree().node(position)))
        .map(|position| id_of(ctx, position))
        .collect();
    let mut option = current_item(ctx, composite);
    if let Some(position) = option
        && (is_checked(ctx.tree().node(position)) || !ctx.tree().is_enabled(position))
    {
        ctx.press(next, Modifiers::default())?;
        option = current_item(ctx, composite);
    }
    let Some(position) = option.filter(|&position| {
        !is_checked(ctx.tree().node(position)) && ctx.tree().is_enabled(position)
    }) else {
        return Ok(());
    };
    let id = id_of(ctx, position);
    ctx.press(Key::Space, Modifiers::default())?;
    if !ctx.node(id).is_some_and(is_checked) {
        ctx.problem(
            Some(id),
            "Space should select the focused option (APG listbox).",
        );
        return Ok(());
    }
    if multiple {
        ctx.press(Key::Space, Modifiers::default())?;
    } else if let Some(&first) = before.first() {
        return_to(ctx, composite, Some(first), next, previous)?;
        if !ctx.node(first).is_some_and(is_checked) {
            ctx.press(Key::Space, Modifiers::default())?;
        }
    }
    Ok(())
}

/// 标签页：tab 的 `selected`、与面板的互相命名、唯一 tab stop 与激活。
pub(crate) fn tabs(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(list) = find_widget(ctx, root, &[Role::TabList]) else {
        return missing(ctx, root, "tablist", "tabs");
    };
    let list = id_of(ctx, list);
    check_owned(ctx, list, &[Role::Tab], "tabs")?;
    let all = items_of(ctx.tree(), list, Role::Tab);
    if all.is_empty() {
        ctx.problem(
            Some(list),
            "owns no tab; a tablist's items have role tab (APG tabs).",
        );
    }
    for &tab in &all {
        if ctx.tree().node(tab).selected.is_none() {
            ctx.problem(
                Some(id_of(ctx, tab)),
                "has no selected state; the active tab is selected and the others are not (APG tabs).",
            );
        }
    }
    let selected: Vec<usize> = all
        .iter()
        .copied()
        .filter(|&tab| ctx.tree().node(tab).selected == Some(true))
        .collect();
    if selected.len() > 1 {
        ctx.problem(
            Some(list),
            format!(
                "has {} selected tabs; one tab is active (APG tabs).",
                selected.len()
            ),
        );
    }
    check_panels(ctx, &all)?;
    let composite = Composite {
        container: list,
        items: &|tree: &PatternTree, _| items_of(tree, list, Role::Tab),
        noun: "tab",
        source: "tabs",
    };
    let (next, previous) = arrows_for(orientation_of(ctx, list), ctx.rtl());
    check_tab_stop(ctx, &composite, true)?;
    let stop = ctx
        .index(list)
        .and_then(|position| ctx.tree().tab_stops(position).first().copied());
    if let (Some(stop), Some(&active)) = (stop, selected.first())
        && ctx.tree().is_enabled(active)
        && stop != active
    {
        ctx.problem(
            Some(id_of(ctx, stop)),
            format!(
                "takes Tab, but the active tab, {}, should (APG tabs).",
                ctx.tree().describe(Some(active))
            ),
        );
    }
    if all.len() < 2 {
        return Ok(());
    }
    let start = enter(ctx, &composite)?;
    check_navigation(
        ctx,
        &composite,
        Moves {
            next: &[next],
            previous: &[previous],
            wraps: Some(true),
            home_end: true,
        },
        |_, _, _| {},
    )?;
    // 自动激活的标签页在获得焦点时已经选中；手动激活的用 Enter 或 Space。
    for key in [Key::Enter, Key::Space] {
        let tab = expect_step(ctx, &composite, next, true, Some(true))?;
        if ctx.node(tab).is_some_and(is_checked)
            || !ctx.index(tab).is_some_and(|p| ctx.tree().is_enabled(p))
        {
            continue;
        }
        ctx.press(key, Modifiers::default())?;
        if !ctx.node(tab).is_some_and(is_checked) {
            ctx.problem(
                Some(tab),
                format!(
                    "{} should activate the focused tab (APG tabs).",
                    key_name(key, Modifiers::default())
                ),
            );
        }
        check_panels(ctx, &composite.items(ctx))?;
    }
    return_to(ctx, &composite, start, next, previous)?;
    if let Some(start) = start
        && !ctx.node(start).is_some_and(is_checked)
    {
        ctx.press(Key::Enter, Modifiers::default())?;
    }
    Ok(())
}

/// 选中的 tab 用 `controls` 命名它的 tabpanel；每个被命名的面板以该 tab 命名。
fn check_panels(ctx: &mut Context<'_, '_>, tabs: &[usize]) -> Checked {
    for &tab in tabs {
        let node = ctx.tree().node(tab);
        let id = node.id;
        let panel = node
            .relations
            .controls_all
            .iter()
            .copied()
            .find_map(|target| {
                let panel = ctx.tree().index_of(target)?;
                ctx.tree().is_shown(panel).then_some(panel)
            });
        if node.selected == Some(true) && panel.is_none() {
            ctx.problem(
                Some(id),
                "is active but names no tabpanel with controls (APG tabs).",
            );
        }
        let Some(panel) = panel else {
            continue;
        };
        let panel_node = ctx.tree().node(panel);
        if panel_node.role != Some(Role::TabPanel) {
            ctx.problem(
                Some(id),
                format!(
                    "controls points at {}, which isn't a tabpanel (APG tabs).",
                    ctx.tree().describe(Some(panel))
                ),
            );
            continue;
        }
        if !panel_node.relations.labelled_by_all.contains(&id) {
            ctx.problem(
                Some(panel_node.id),
                format!(
                    "is labelled by its tab, {}, with labelled-by (APG tabs).",
                    ctx.tree().describe(Some(tab))
                ),
            );
        }
    }
    Ok(())
}

/// 单选组：radio 的勾选状态、唯一 tab stop 与移动即选中的方向键。
pub(crate) fn radio_group(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(group) = find_widget(ctx, root, &[Role::RadioGroup]) else {
        return missing(ctx, root, "radiogroup", "radio group");
    };
    let group = id_of(ctx, group);
    require_name(ctx, group, "radio group")?;
    check_owned(ctx, group, &[Role::Radio], "radio group")?;
    let radios = items_of(ctx.tree(), group, Role::Radio);
    if radios.is_empty() {
        ctx.problem(
            Some(group),
            "owns no radio; a radiogroup's items have role radio (APG radio group).",
        );
    }
    for &radio in &radios {
        let node = ctx.tree().node(radio);
        if node.checked.is_none() && node.selected.is_none() {
            ctx.problem(
                Some(node.id),
                "has no checked state; a radio says whether it's checked (APG radio group).",
            );
        }
    }
    let checked: Vec<usize> = radios
        .iter()
        .copied()
        .filter(|&radio| is_checked(ctx.tree().node(radio)))
        .collect();
    if checked.len() > 1 {
        ctx.problem(
            Some(group),
            format!(
                "has {} checked radios; one is checked at most (APG radio group).",
                checked.len()
            ),
        );
    }
    let composite = Composite {
        container: group,
        items: &|tree: &PatternTree, _| items_of(tree, group, Role::Radio),
        noun: "radio",
        source: "radio group",
    };
    check_tab_stop(ctx, &composite, true)?;
    let stop = ctx
        .index(group)
        .and_then(|position| ctx.tree().tab_stops(position).first().copied());
    if let (Some(stop), Some(&active)) = (stop, checked.first())
        && ctx.tree().is_enabled(active)
        && stop != active
    {
        ctx.problem(
            Some(id_of(ctx, stop)),
            format!(
                "takes Tab, but the checked radio, {}, should (APG radio group).",
                ctx.tree().describe(Some(active))
            ),
        );
    }
    if radios.len() < 2 {
        return Ok(());
    }
    let start = enter(ctx, &composite)?;
    let read_only = ctx
        .node(group)
        .is_some_and(|node| node.read_only == Some(true));
    // 只读组移动焦点但保持已选中的成员。
    let mut kept = checked.first().map(|&position| id_of(ctx, position));
    let original = kept;
    let mut kept_check = |ctx: &mut Context<'_, '_>, key: Key, radio: NodeId| {
        if ctx.node(radio).is_some_and(is_checked) && Some(radio) != original {
            ctx.problem(
                Some(radio),
                format!(
                    "{} checked it, but the group's read-only says it can't change (ARIA: aria-readonly).",
                    key_name(key, Modifiers::default())
                ),
            );
        } else if let Some(held) = kept
            && !ctx.node(held).is_some_and(is_checked)
        {
            ctx.problem(
                Some(held),
                format!(
                    "{} unchecked it, but the group's read-only says it can't change (ARIA: aria-readonly).",
                    key_name(key, Modifiers::default())
                ),
            );
            kept = None;
        }
    };
    // Space 选中聚焦且未选中的成员；这一步无法撤销。
    if let Some(start) = start {
        let start_position = ctx.index(start);
        if let Some(position) = start_position
            && !is_checked(ctx.tree().node(position))
            && ctx.tree().is_enabled(position)
        {
            ctx.press(Key::Space, Modifiers::default())?;
            if read_only {
                kept_check(ctx, Key::Space, start);
            } else if !ctx.node(start).is_some_and(is_checked) {
                ctx.problem(
                    Some(start),
                    "Space should check the focused radio (APG radio group).",
                );
            }
        }
    }
    // 下与右向前，上与左向后；从右到左时左右交换。
    let (forward, back) = if ctx.rtl() {
        (Key::ArrowLeft, Key::ArrowRight)
    } else {
        (Key::ArrowRight, Key::ArrowLeft)
    };
    check_navigation(
        ctx,
        &composite,
        Moves {
            next: &[Key::ArrowDown, forward],
            previous: &[Key::ArrowUp, back],
            wraps: Some(true),
            home_end: false,
        },
        |ctx, key, radio| {
            if read_only {
                kept_check(ctx, key, radio);
            } else if !ctx.node(radio).is_some_and(is_checked)
                && ctx
                    .index(radio)
                    .is_some_and(|position| ctx.tree().is_enabled(position))
            {
                ctx.problem(
                    Some(radio),
                    format!(
                        "{} should check the radio it moves to (APG radio group).",
                        key_name(key, Modifiers::default())
                    ),
                );
            }
        },
    )?;
    return_to(ctx, &composite, start, Key::ArrowDown, Key::ArrowUp)
}

/// 工具栏：唯一 tab stop 与沿方向的箭头、Home/End。
pub(crate) fn toolbar(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(bar) = find_widget(ctx, root, &[Role::Toolbar]) else {
        return missing(ctx, root, "toolbar", "toolbar");
    };
    let bar = id_of(ctx, bar);
    // 页面上不止一个工具栏时需要名称。
    let toolbars = (0..ctx.tree().len())
        .filter(|&position| {
            ctx.tree().is_shown(position) && ctx.tree().node(position).role == Some(Role::Toolbar)
        })
        .count();
    if toolbars > 1 {
        require_name(ctx, bar, "toolbar")?;
    }
    let composite = Composite {
        container: bar,
        items: &|tree: &PatternTree, position: usize| tree.focusables(position),
        noun: "control",
        source: "toolbar",
    };
    let (next, previous) = arrows_for(orientation_of(ctx, bar), ctx.rtl());
    check_tab_stop(ctx, &composite, true)?;
    let items = composite.items(ctx);
    // 方向键在文本框里是编辑，工具栏自己的箭头检查到文本框为止。
    if items.len() < 2
        || items
            .iter()
            .any(|&position| ctx.tree().node(position).tag == "text-input")
    {
        return Ok(());
    }
    let start = enter(ctx, &composite)?;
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
    return_to(ctx, &composite, start, next, previous)
}

/// 树：treeitem、唯一 tab stop、方向键、展开收起与 typeahead。
pub(crate) fn tree(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(tree) = find_widget(ctx, root, &[Role::Tree]) else {
        return missing(ctx, root, "tree", "tree view");
    };
    let tree = id_of(ctx, tree);
    require_name(ctx, tree, "tree view")?;
    // 可勾选节点在行内带一个复选框；它的 tab 顺序仍由唯一 tab stop 检查覆盖。
    check_owned(ctx, tree, &[Role::TreeItem, Role::Checkbox], "tree view")?;
    let items = items_of(ctx.tree(), tree, Role::TreeItem);
    if items.is_empty() {
        ctx.problem(
            Some(tree),
            "owns no treeitem; a tree's items have role treeitem (APG tree view).",
        );
    }
    let composite = Composite {
        container: tree,
        items: &|committed: &PatternTree, _| items_of(committed, tree, Role::TreeItem),
        noun: "item",
        source: "tree view",
    };
    orientation_of(ctx, tree);
    check_tab_stop(ctx, &composite, true)?;
    if items.is_empty() {
        return Ok(());
    }
    let start = enter(ctx, &composite)?;
    check_navigation(
        ctx,
        &composite,
        Moves {
            next: &[Key::ArrowDown],
            previous: &[Key::ArrowUp],
            wraps: None,
            home_end: true,
        },
        |_, _, _| {},
    )?;
    check_branch(ctx, &composite)?;
    check_typeahead(ctx, &composite, Key::ArrowDown, Key::ArrowUp)?;
    return_to(ctx, &composite, start, Key::ArrowDown, Key::ArrowUp)
}

/// 第一个分支上：展开键展开并保持焦点，再按进入第一个子项；收起键回到父项并收起。
fn check_branch(ctx: &mut Context<'_, '_>, composite: &Composite<'_>) -> Checked {
    let (open, close) = if ctx.rtl() {
        (Key::ArrowLeft, Key::ArrowRight)
    } else {
        (Key::ArrowRight, Key::ArrowLeft)
    };
    let Some(branch) = composite.items(ctx).into_iter().find(|&position| {
        ctx.tree().node(position).expanded.is_some() && ctx.tree().is_enabled(position)
    }) else {
        return Ok(());
    };
    let branch = id_of(ctx, branch);
    return_to(ctx, composite, Some(branch), Key::ArrowDown, Key::ArrowUp)?;
    if current_item(ctx, composite).map(|position| id_of(ctx, position)) != Some(branch) {
        return Ok(());
    }
    let expanded = |ctx: &Context<'_, '_>| {
        ctx.node(branch)
            .is_some_and(|node| node.expanded == Some(true))
    };
    let was_expanded = expanded(ctx);
    if !was_expanded {
        ctx.press(open, Modifiers::default())?;
        if !expanded(ctx) {
            ctx.problem(
                Some(branch),
                format!(
                    "{} should expand a closed branch (APG tree view).",
                    key_name(open, Modifiers::default())
                ),
            );
        } else if current_item(ctx, composite).map(|position| id_of(ctx, position)) != Some(branch)
        {
            ctx.problem(
                Some(branch),
                format!(
                    "{} should expand the branch and keep focus on it (APG tree view).",
                    key_name(open, Modifiers::default())
                ),
            );
        }
    }
    if expanded(ctx) {
        let items = composite.items(ctx);
        let position = items
            .iter()
            .position(|&position| id_of(ctx, position) == branch);
        let level = ctx.node(branch).and_then(|node| node.level);
        let next = position
            .and_then(|position| items.get(position + 1).copied())
            .filter(|&next| {
                ctx.tree().node(next).level == level.map(|level| level.saturating_add(1))
            });
        if let Some(next) = next {
            let next_id = id_of(ctx, next);
            ctx.press(open, Modifiers::default())?;
            if current_item(ctx, composite).map(|position| id_of(ctx, position)) != Some(next_id) {
                ctx.problem(
                    Some(branch),
                    format!(
                        "{} on an open branch should move focus to its first child, {} (APG tree view).",
                        key_name(open, Modifiers::default()),
                        ctx.tree().describe(Some(next))
                    ),
                );
            } else {
                ctx.press(close, Modifiers::default())?;
                if current_item(ctx, composite).map(|position| id_of(ctx, position)) != Some(branch)
                {
                    ctx.problem(
                        Some(next_id),
                        format!(
                            "{} on a child should move focus to its parent, {} (APG tree view).",
                            key_name(close, Modifiers::default()),
                            ctx.tree().describe(ctx.index(branch))
                        ),
                    );
                }
            }
        }
    }
    if current_item(ctx, composite).map(|position| id_of(ctx, position)) != Some(branch) {
        return Ok(());
    }
    ctx.press(close, Modifiers::default())?;
    if expanded(ctx) {
        ctx.problem(
            Some(branch),
            format!(
                "{} should collapse an open branch (APG tree view).",
                key_name(close, Modifiers::default())
            ),
        );
    } else if was_expanded {
        ctx.press(open, Modifiers::default())?;
    }
    Ok(())
}

/// 菜单栏（Menubar）：顶层菜单项的唯一 tab stop、沿方向箭头导航与 Home/End。
pub(crate) fn menubar(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(bar) = find_widget(ctx, root, &[Role::MenuBar]) else {
        return missing(ctx, root, "menubar", "menubar");
    };
    let bar = id_of(ctx, bar);
    let own_triggers = |tree: &PatternTree, container: usize| -> Vec<usize> {
        tree.scope(container)
            .into_iter()
            .filter(|&pos| {
                if !matches!(
                    tree.node(pos).role,
                    Some(Role::MenuItem | Role::MenuItemCheckbox | Role::MenuItemRadio)
                ) {
                    return false;
                }
                let mut parent = tree.node(pos).parent;
                while let Some(ancestor) = parent {
                    if matches!(tree.node(ancestor).role, Some(Role::MenuBar | Role::Menu)) {
                        return ancestor == container;
                    }
                    parent = tree.node(ancestor).parent;
                }
                false
            })
            .collect()
    };
    let composite = Composite {
        container: bar,
        items: &own_triggers,
        noun: "menuitem",
        source: "menubar",
    };
    let items = composite.items(ctx);
    if items.is_empty() {
        ctx.problem(
            Some(bar),
            "owns no menuitem; a menubar's triggers have role menuitem (APG menubar).",
        );
        return Ok(());
    }
    for &pos in &items {
        require_name(ctx, id_of(ctx, pos), "menubar")?;
    }
    check_tab_stop(ctx, &composite, true)?;
    if items.len() < 2 {
        return Ok(());
    }
    let (next, previous) = arrows_for(orientation_of(ctx, bar), ctx.rtl());
    let start = enter(ctx, &composite)?;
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
    return_to(ctx, &composite, start, next, previous)
}

/// 交互式二维网格（Grid）：名称、行与单元格角色、唯一 tab stop 及方向键移动。
pub(crate) fn grid(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let Some(grid_pos) = find_widget(ctx, root, &[Role::Grid]) else {
        return missing(ctx, root, "grid", "grid");
    };
    let grid = id_of(ctx, grid_pos);
    require_name(ctx, grid, "grid")?;
    let rows = ctx.tree().with_role(grid_pos, &[Role::Row]);
    if rows.is_empty() {
        ctx.problem(
            Some(grid),
            "owns no row; a grid organizes cells into elements with role row (APG grid).",
        );
        return Ok(());
    }
    let cells = ctx.tree().with_role(
        grid_pos,
        &[
            Role::GridCell,
            Role::Cell,
            Role::ColumnHeader,
            Role::RowHeader,
        ],
    );
    if cells.is_empty() {
        ctx.problem(
            Some(grid),
            "owns no gridcell/cell/header inside its rows (APG grid).",
        );
        return Ok(());
    }
    for &cell in &cells {
        let inside_row = rows
            .iter()
            .any(|&row| row != cell && ctx.tree().is_in_subtree(cell, row));
        if !inside_row {
            ctx.problem(
                Some(id_of(ctx, cell)),
                "is a grid cell outside any row; every cell must sit inside a row (APG grid).",
            );
        }
    }
    let composite = Composite {
        container: grid,
        items: &|tree: &PatternTree, pos: usize| {
            tree.with_role(
                pos,
                &[
                    Role::GridCell,
                    Role::Cell,
                    Role::ColumnHeader,
                    Role::RowHeader,
                ],
            )
        },
        noun: "cell",
        source: "grid",
    };
    check_tab_stop(ctx, &composite, true)?;
    let enabled_cells = cells
        .iter()
        .filter(|&&cell| ctx.tree().is_enabled(cell) && ctx.tree().node(cell).focusable)
        .count();
    if enabled_cells < 2 {
        return Ok(());
    }
    let Some(start) = enter(ctx, &composite)? else {
        return Ok(());
    };
    let mut moved = false;
    for (forward, back) in [
        (Key::ArrowRight, Key::ArrowLeft),
        (Key::ArrowDown, Key::ArrowUp),
        (Key::ArrowLeft, Key::ArrowRight),
        (Key::ArrowUp, Key::ArrowDown),
    ] {
        ctx.press(forward, Modifiers::default())?;
        let after = current_item(ctx, &composite).map(|pos| id_of(ctx, pos));
        if after.is_some_and(|next| next != start) {
            moved = true;
            ctx.press(back, Modifiers::default())?;
            break;
        }
    }
    if !moved {
        ctx.problem(
            Some(grid),
            "arrow keys should move focus across cells inside the grid (APG grid).",
        );
    }
    Ok(())
}

//! 复合控件的键盘导航：唯一 tab stop、方向键、Home/End 与 typeahead。
//!
//! 每个按键之后都重新读树并按当前项检查；「当前项」是持有焦点的项，或
//! 焦点元素用 active descendant 指名的项。

use zenui::Modifiers;
use zenui::presentation::NodeId;
use zenui::view::Key;

use super::context::{Checked, Context, Flow, key_name};
use super::tree::{PatternNode, PatternTree};

/// 一个复合控件：容器、它的项（按当前树重新取）与问题里怎么称呼它们。
pub(crate) struct Composite<'f> {
    pub(crate) container: NodeId,
    pub(crate) items: &'f dyn Fn(&PatternTree, usize) -> Vec<usize>,
    /// 问题里对一项的称呼，例如 `option`。
    pub(crate) noun: &'static str,
    /// 问题引用的 APG pattern 名。
    pub(crate) source: &'static str,
}

/// 一次导航检查要按的键。
pub(crate) struct Moves<'f> {
    pub(crate) next: &'f [Key],
    pub(crate) previous: &'f [Key],
    /// 越过两端时是否回绕：必须、禁止，或 pattern 没有规定。
    pub(crate) wraps: Option<bool>,
    pub(crate) home_end: bool,
}

impl Composite<'_> {
    fn container(&self, ctx: &Context<'_, '_>) -> Result<usize, Flow> {
        ctx.require(self.container)
    }

    pub(crate) fn items(&self, ctx: &Context<'_, '_>) -> Vec<usize> {
        ctx.tree()
            .index_of(self.container)
            .map_or_else(Vec::new, |position| (self.items)(ctx.tree(), position))
    }
}

/// 当前项：持有焦点的项、包含焦点的最内层项，或焦点元素指名的活动项。
pub(crate) fn current_item(ctx: &Context<'_, '_>, composite: &Composite<'_>) -> Option<usize> {
    let items = composite.items(ctx);
    let focused = ctx.tree().focus().and_then(|id| ctx.tree().index_of(id))?;
    if let Some(target) = ctx.tree().node(focused).relations.active_descendant
        && let Some(position) = items
            .iter()
            .position(|&item| ctx.tree().node(item).id == target)
    {
        return Some(items[position]);
    }
    if let Some(position) = items.iter().position(|&item| item == focused) {
        return Some(items[position]);
    }
    // 项按前序排列，最后一个包含焦点的项就是最内层的那一个。
    items
        .iter()
        .rposition(|&item| ctx.tree().is_in_subtree(focused, item))
}

/// 从 `start` 沿 `step` 方向经过的项，到第一个启用项为止。
fn scan(ctx: &Context<'_, '_>, items: &[usize], start: isize, step: isize) -> (Vec<usize>, bool) {
    let mut passed = Vec::new();
    let mut index = start;
    while index >= 0 && (index as usize) < items.len() {
        let position = items[index as usize];
        passed.push(position);
        if ctx.tree().is_enabled(position) {
            return (passed, true);
        }
        index += step;
    }
    (passed, false)
}

/// 一个方向键可以把焦点移到哪里。
fn step_targets(
    ctx: &Context<'_, '_>,
    items: &[usize],
    index: usize,
    forward: bool,
    wraps: Option<bool>,
) -> Vec<usize> {
    let step = if forward { 1 } else { -1 };
    let start = index as isize + step;
    let (ahead, reached) = scan(ctx, items, start, step);
    if reached {
        return ahead;
    }
    let around = scan(
        ctx,
        items,
        if forward { 0 } else { items.len() as isize - 1 },
        step,
    )
    .0;
    let mut stays = vec![items[index]];
    stays.extend(ahead.iter().copied());
    match wraps {
        Some(true) => {
            let mut targets = ahead;
            targets.extend(around);
            targets
        }
        Some(false) => stays,
        None => {
            stays.extend(around);
            stays
        }
    }
}

/// 复合控件只有一个 tab stop：Tab 进入它，方向键在内部移动。
pub(crate) fn check_tab_stop(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    required: bool,
) -> Checked {
    let container = composite.container(ctx)?;
    let stops = ctx.tree().tab_stops(container);
    if stops.len() > 1 {
        let listed: Vec<String> = stops
            .iter()
            .take(4)
            .map(|&position| ctx.tree().describe(Some(position)))
            .collect();
        ctx.problem(
            Some(composite.container),
            format!(
                "has {} tab stops ({}); a composite has one, and arrows move within it (APG {}).",
                stops.len(),
                listed.join(", "),
                composite.source
            ),
        );
    } else if stops.is_empty() && required {
        let role = ctx
            .tree()
            .node(container)
            .role
            .map_or("container", |role| role.name());
        ctx.problem(
            Some(composite.container),
            format!(
                "has no tab stop; one {} takes Tab, or the {role} itself with an active descendant (APG {}).",
                composite.noun, composite.source
            ),
        );
    } else if stops.len() == 1
        && stops[0] != container
        && ctx
            .tree()
            .node(container)
            .relations
            .active_descendant
            .is_some()
    {
        let role = ctx
            .tree()
            .node(container)
            .role
            .map_or("container", |role| role.name());
        let stop = ctx.tree().node(stops[0]).id;
        ctx.problem(
            Some(stop),
            format!(
                "takes Tab, but with an active descendant the {role} itself is the tab stop (APG {}).",
                composite.source
            ),
        );
    }
    Ok(())
}

/// 像 Tab 那样聚焦复合控件的 tab stop，返回此时持有焦点的项。
pub(crate) fn enter(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
) -> Result<Option<NodeId>, Flow> {
    let container = composite.container(ctx)?;
    let items = composite.items(ctx);
    let stop = ctx
        .tree()
        .tab_stops(container)
        .first()
        .copied()
        .or_else(|| {
            items
                .iter()
                .copied()
                .find(|&position| ctx.tree().is_enabled(position))
        })
        .ok_or(Flow::Stopped)?;
    let id = ctx.tree().node(stop).id;
    ctx.focus(id)?;
    Ok(current_item(ctx, composite).map(|position| ctx.tree().node(position).id))
}

/// 按一个键并检查焦点移到了 `allowed` 之一。
pub(crate) fn expect_move(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    key: Key,
    allowed: Vec<usize>,
    expected: &str,
) -> Result<NodeId, Flow> {
    let from = current_item(ctx, composite);
    let from_id = from.map(|position| ctx.tree().node(position).id);
    let first_allowed = allowed
        .first()
        .map(|&position| ctx.tree().describe(Some(position)));
    // 按键可能改变结构，位置会漂移；比较用节点身份。
    let allowed_ids: Vec<NodeId> = allowed
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    ctx.press(key, Modifiers::default())?;
    let to = current_item(ctx, composite);
    if let Some(to) = to
        && allowed_ids.contains(&ctx.tree().node(to).id)
    {
        return Ok(ctx.tree().node(to).id);
    }
    let outcome = match to {
        None => format!(
            "focus went to {}, outside the {}s",
            ctx.tree()
                .describe(ctx.tree().focus().and_then(|id| ctx.tree().index_of(id))),
            composite.noun
        ),
        Some(to) if Some(to) == from => "focus stayed".to_owned(),
        Some(to) => format!("focus went to {}", ctx.tree().describe(Some(to))),
    };
    ctx.problem(
        from_id.or(Some(composite.container)),
        format!(
            "{} should move focus to {expected}, {}, but {outcome} (APG {}).",
            key_name(key, Modifiers::default()),
            first_allowed.unwrap_or_else(|| "nothing".to_owned()),
            composite.source
        ),
    );
    // 焦点已经在复合控件之外，后面的键都从外面开始。
    to.map(|position| ctx.tree().node(position).id)
        .ok_or(Flow::Stopped)
}

/// 按一个前后移动一项的键并检查它确实移动了。
pub(crate) fn expect_step(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    key: Key,
    forward: bool,
    wraps: Option<bool>,
) -> Result<NodeId, Flow> {
    let items = composite.items(ctx);
    let index = current_item(ctx, composite)
        .and_then(|current| items.iter().position(|&item| item == current));
    let step = if forward { 1 } else { -1 };
    let allowed = match index {
        None => scan(ctx, &items, 0, 1).0,
        Some(index) => step_targets(ctx, &items, index, forward, wraps),
    };
    let at_end = index.is_some_and(|index| !scan(ctx, &items, index as isize + step, step).1);
    let direction = if forward { "next" } else { "previous" };
    let expected = match index {
        None => format!("the first {}", composite.noun),
        Some(_) if at_end && wraps == Some(true) => {
            format!("the {direction} {}, wrapping around", composite.noun)
        }
        Some(_) => format!("the {direction} {}", composite.noun),
    };
    expect_move(ctx, composite, key, allowed, &expected)
}

/// 检查方向键与 Home/End：从当前项向前、向后，再越过两端。
///
/// 返回开始时的当前项，供 [`return_to`] 把焦点放回去。
pub(crate) fn check_navigation<F>(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    moves: Moves<'_>,
    mut on_move: F,
) -> Result<Option<NodeId>, Flow>
where
    F: FnMut(&mut Context<'_, '_>, Key, NodeId),
{
    let start = current_item(ctx, composite).map(|position| ctx.tree().node(position).id);
    if composite.items(ctx).len() < 2 {
        return Ok(start);
    }
    if moves.home_end {
        let to = jump(ctx, composite, Key::Home)?;
        on_move(ctx, Key::Home, to);
    }
    for &key in moves.next {
        let to = expect_step(ctx, composite, key, true, moves.wraps)?;
        on_move(ctx, key, to);
    }
    for &key in moves.previous {
        let to = expect_step(ctx, composite, key, false, moves.wraps)?;
        on_move(ctx, key, to);
    }
    if moves.home_end {
        let to = jump(ctx, composite, Key::End)?;
        on_move(ctx, Key::End, to);
    } else {
        // 没有 Home/End 时逐步走到最后一项。
        for _ in 0..composite.items(ctx).len() {
            let items = composite.items(ctx);
            let Some(current) = current_item(ctx, composite) else {
                break;
            };
            let Some(index) = items.iter().position(|&item| item == current) else {
                break;
            };
            if !scan(ctx, &items, index as isize + 1, 1).1 {
                break;
            }
            let to = expect_step(ctx, composite, moves.next[0], true, moves.wraps)?;
            on_move(ctx, moves.next[0], to);
        }
    }
    // 越过末端再回来。
    let to = expect_step(ctx, composite, moves.next[0], true, moves.wraps)?;
    on_move(ctx, moves.next[0], to);
    let to = expect_step(ctx, composite, moves.previous[0], false, moves.wraps)?;
    on_move(ctx, moves.previous[0], to);
    Ok(start)
}

fn jump(ctx: &mut Context<'_, '_>, composite: &Composite<'_>, key: Key) -> Result<NodeId, Flow> {
    let items = composite.items(ctx);
    let (allowed, expected) = if key == Key::Home {
        (
            scan(ctx, &items, 0, 1).0,
            format!("the first {}", composite.noun),
        )
    } else {
        (
            scan(ctx, &items, items.len() as isize - 1, -1).0,
            format!("the last {}", composite.noun),
        )
    };
    expect_move(ctx, composite, key, allowed, &expected)
}

/// 用方向键把焦点移回 `target`；选择跟随焦点时选择也随之恢复。
pub(crate) fn return_to(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    target: Option<NodeId>,
    next: Key,
    previous: Key,
) -> Checked {
    let Some(target) = target else {
        return Ok(());
    };
    for _ in 0..composite.items(ctx).len() * 2 {
        let items = composite.items(ctx);
        let Some(target_position) = items
            .iter()
            .position(|&position| ctx.tree().node(position).id == target)
        else {
            return Ok(());
        };
        let Some(current) = current_item(ctx, composite) else {
            return Ok(());
        };
        if current == target_position {
            return Ok(());
        }
        let key = if target_position > current {
            next
        } else {
            previous
        };
        ctx.press(key, Modifiers::default())?;
    }
    Ok(())
}

/// 输入只有一项以之开头的字母，检查焦点移到了那一项。
pub(crate) fn check_typeahead(
    ctx: &mut Context<'_, '_>,
    composite: &Composite<'_>,
    next: Key,
    previous: Key,
) -> Checked {
    let items = composite.items(ctx);
    let initial = |ctx: &Context<'_, '_>, position: usize| -> Option<char> {
        let name = ctx.tree().node(position).name.trim();
        let first = name.chars().next()?;
        let lower = first.to_lowercase().next().unwrap_or(first);
        lower.is_ascii_alphanumeric().then_some(lower)
    };
    let unique: Vec<usize> = items
        .iter()
        .copied()
        .filter(|&position| {
            let Some(letter) = initial(ctx, position) else {
                return false;
            };
            ctx.tree().is_enabled(position)
                && items
                    .iter()
                    .filter(|&&other| initial(ctx, other) == Some(letter))
                    .count()
                    == 1
        })
        .collect();
    let index = current_item(ctx, composite)
        .and_then(|current| items.iter().position(|&item| item == current));
    if unique.len() == 1 && index.is_some_and(|index| items[index] == unique[0]) {
        let key = if index.is_some_and(|index| index < items.len() - 1) {
            next
        } else {
            previous
        };
        ctx.press(key, Modifiers::default())?;
    }
    let from = current_item(ctx, composite);
    let from_id = from.map(|position| ctx.tree().node(position).id);
    let Some(target) = unique.into_iter().find(|&position| Some(position) != from) else {
        return Ok(());
    };
    let letter = initial(ctx, target).unwrap_or_default();
    ctx.press(Key::Character(letter), Modifiers::default())?;
    if current_item(ctx, composite) == Some(target) {
        return Ok(());
    }
    let described = ctx.tree().describe(Some(target));
    ctx.problem(
        from_id.or(Some(composite.container)),
        format!(
            "typing \"{letter}\" should move focus to {described}, the {} whose name starts with it (APG {}: type-ahead).",
            composite.noun, composite.source
        ),
    );
    Ok(())
}

/// 项的勾选状态：`checked`、`selected` 或三态里的 mixed。
pub(crate) fn is_checked(node: &PatternNode) -> bool {
    node.checked == Some(true) || node.selected == Some(true)
}

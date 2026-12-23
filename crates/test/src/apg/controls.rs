//! 单个控件构成的 pattern：复选框、开关、滑块、展开收起与手风琴。
//!
//! 每个控件先检查名称与状态，再按它的键并检查状态确实变化，然后按回去。

use zenui::Modifiers;
use zenui::presentation::NodeId;
use zenui::style::vocabulary::Role;
use zenui::view::Key;

use super::context::{Checked, Context, key_name};
use super::rules::{Orientation, orientation_of, require_name};

/// `root` 子树里带指定角色的全部元素。
fn controls(ctx: &Context<'_, '_>, root: usize, role: Role) -> Vec<usize> {
    ctx.tree().with_role(root, &[role])
}

/// 勾选状态：`checked` 与三态里的 mixed。
fn checked_state(ctx: &Context<'_, '_>, id: NodeId) -> &'static str {
    let Some(node) = ctx.node(id) else {
        return "";
    };
    if node.indeterminate == Some(true) {
        "mixed"
    } else {
        match node.checked {
            Some(true) => "true",
            Some(false) => "false",
            None => "",
        }
    }
}

/// 按下状态（切换按钮 `aria-pressed`）。
fn pressed_state(ctx: &Context<'_, '_>, id: NodeId) -> &'static str {
    match ctx.node(id).and_then(|node| node.pressed) {
        Some(true) => "true",
        Some(false) => "false",
        None => "",
    }
}

/// 展开状态。
fn expanded_state(ctx: &Context<'_, '_>, id: NodeId) -> &'static str {
    match ctx.node(id).and_then(|node| node.expanded) {
        Some(true) => "true",
        Some(false) => "false",
        None => "",
    }
}

/// 按 `key` 并检查状态变化，再按到状态回到原值。
fn check_toggles(
    ctx: &mut Context<'_, '_>,
    id: NodeId,
    key: Key,
    state: impl Fn(&Context<'_, '_>, NodeId) -> &'static str,
    name: &str,
    source: &str,
    cycle: usize,
) -> Checked {
    ctx.focus(id)?;
    let before = state(ctx, id);
    ctx.press(key, Modifiers::default())?;
    if ctx.node(id).is_none() {
        return Ok(());
    }
    if ctx
        .node(id)
        .is_some_and(|node| node.read_only == Some(true))
    {
        if state(ctx, id) != before {
            ctx.problem(
                Some(id),
                format!(
                    "{} changed {name} from \"{before}\", but read-only says it can't change (ARIA: aria-readonly).",
                    key_name(key, Modifiers::default())
                ),
            );
        }
        return Ok(());
    }
    if state(ctx, id) == before {
        ctx.problem(
            Some(id),
            format!(
                "{} should change {name} from \"{before}\" (APG {source}).",
                key_name(key, Modifiers::default())
            ),
        );
        return Ok(());
    }
    for _ in 1..cycle {
        if ctx.node(id).is_none() || state(ctx, id) == before {
            break;
        }
        ctx.press(key, Modifiers::default())?;
    }
    if ctx.node(id).is_some() && state(ctx, id) != before && before != "mixed" {
        ctx.problem(
            Some(id),
            format!(
                "{} again should change {name} back to \"{before}\" (APG {source}).",
                key_name(key, Modifiers::default())
            ),
        );
    }
    Ok(())
}

/// 复选框：名称、`checked` 三态与 Space。
pub(crate) fn checkbox(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let boxes = controls(ctx, root, Role::Checkbox);
    if boxes.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no element with role checkbox, so it isn't a checkbox (APG checkbox).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = boxes
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for &id in &ids {
        require_name(ctx, id, "checkbox")?;
        if !matches!(checked_state(ctx, id), "true" | "false" | "mixed") {
            ctx.problem(
                Some(id),
                "has no checked state; a checkbox is \"true\", \"false\" or \"mixed\" (APG checkbox).",
            );
        }
    }
    for id in ids {
        if ctx.node(id).is_some_and(|node| node.disabled) {
            continue;
        }
        // mixed 可能在第三次按键才回来。
        check_toggles(ctx, id, Key::Space, checked_state, "checked", "checkbox", 3)?;
    }
    Ok(())
}

/// 开关：名称、`checked` 两态与 Space。
pub(crate) fn switch(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let switches = controls(ctx, root, Role::Switch);
    if switches.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no element with role switch, so it isn't a switch (APG switch).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = switches
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for &id in &ids {
        require_name(ctx, id, "switch")?;
        if !matches!(checked_state(ctx, id), "true" | "false") {
            ctx.problem(
                Some(id),
                "has no checked state; a switch is on, \"true\", or off, \"false\" (APG switch).",
            );
        }
    }
    for id in ids {
        if ctx.node(id).is_some_and(|node| node.disabled) {
            continue;
        }
        check_toggles(ctx, id, Key::Space, checked_state, "checked", "switch", 2)?;
    }
    Ok(())
}

/// 展开收起：带 `expanded` 的具名按钮，Enter 与 Space 切换。
pub(crate) fn disclosure(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let buttons: Vec<usize> = ctx
        .tree()
        .scope(root)
        .into_iter()
        .filter(|&position| ctx.tree().node(position).expanded.is_some())
        .collect();
    if buttons.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no button with an expanded state, so it isn't a disclosure (APG disclosure).",
        );
        return Ok(());
    }
    for &button in &buttons {
        let id = ctx.tree().node(button).id;
        if ctx.tree().node(button).role != Some(Role::Button) {
            ctx.problem(
                Some(id),
                "shows and hides content, so it's a button (APG disclosure).",
            );
        }
        require_name(ctx, id, "disclosure")?;
    }
    let Some(button) = buttons
        .into_iter()
        .find(|&position| ctx.tree().is_enabled(position))
    else {
        return Ok(());
    };
    let id = ctx.tree().node(button).id;
    for key in [Key::Enter, Key::Space] {
        check_toggles(ctx, id, key, expanded_state, "expanded", "disclosure", 2)?;
    }
    Ok(())
}

/// 手风琴：标题里的展开按钮，面板由 `controls` 命名并以按钮命名。
pub(crate) fn accordion(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let buttons: Vec<usize> = ctx
        .tree()
        .with_role(root, &[Role::Button])
        .into_iter()
        .filter(|&position| ctx.tree().node(position).expanded.is_some())
        .collect();
    if buttons.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no header button with an expanded state, so it isn't an accordion (APG accordion).",
        );
        return Ok(());
    }
    for &button in &buttons {
        let id = ctx.tree().node(button).id;
        require_name(ctx, id, "accordion")?;
        let heading = ctx.tree().scope(root).into_iter().find(|&position| {
            ctx.tree().node(position).role == Some(Role::Heading)
                && ctx.tree().is_in_subtree(button, position)
        });
        match heading {
            None => ctx.problem(
                Some(id),
                "sits in no heading; each header button is wrapped in an element with role heading (APG accordion).",
            ),
            Some(heading) if ctx.tree().node(heading).level.is_none() => {
                let heading = ctx.tree().node(heading).id;
                ctx.problem(Some(heading), "is a heading without a level (APG accordion).");
            }
            Some(_) => {}
        }
        if ctx.tree().node(button).expanded != Some(true) {
            continue;
        }
        let panel = ctx
            .tree()
            .node(button)
            .relations
            .controls_all
            .iter()
            .copied()
            .find_map(|target| {
                let panel = ctx.tree().index_of(target)?;
                ctx.tree().is_shown(panel).then_some(panel)
            });
        match panel {
            None => ctx.problem(
                Some(id),
                "is expanded but names no panel with controls (APG accordion).",
            ),
            Some(panel) => {
                let node = ctx.tree().node(panel);
                if node.role == Some(Role::Group) && !node.relations.labelled_by_all.contains(&id) {
                    let panel = node.id;
                    ctx.problem(
                        Some(panel),
                        "is a group without labelled-by; it's labelled by its header button (APG accordion).",
                    );
                }
            }
        }
    }
    let ids: Vec<NodeId> = buttons
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    // 优先选折叠的标题：它的 Enter 总是能展开。
    let Some(button) = buttons
        .iter()
        .copied()
        .find(|&position| {
            ctx.tree().node(position).expanded == Some(false) && ctx.tree().is_enabled(position)
        })
        .or_else(|| {
            buttons
                .iter()
                .copied()
                .find(|&position| ctx.tree().is_enabled(position))
        })
    else {
        return Ok(());
    };
    let id = ctx.tree().node(button).id;
    for key in [Key::Enter, Key::Space] {
        check_accordion_key(ctx, &ids, id, key)?;
    }
    Ok(())
}

/// 按 `key` 切换一个标题，再把每个被联动改变的标题恢复原状。
fn check_accordion_key(ctx: &mut Context<'_, '_>, ids: &[NodeId], id: NodeId, key: Key) -> Checked {
    let before: Vec<&'static str> = ids
        .iter()
        .map(|&other| expanded_state(ctx, other))
        .collect();
    ctx.focus(id)?;
    ctx.press(key, Modifiers::default())?;
    let index = ids.iter().position(|&other| other == id);
    if index.is_some_and(|index| expanded_state(ctx, id) == before[index]) {
        ctx.problem(
            Some(id),
            format!(
                "{} should toggle its panel, expanded (APG accordion).",
                key_name(key, Modifiers::default())
            ),
        );
    }
    for (index, &other) in ids.iter().enumerate() {
        if expanded_state(ctx, other) == before[index]
            || ctx.node(other).is_some_and(|node| node.disabled)
        {
            continue;
        }
        ctx.focus(other)?;
        ctx.press(Key::Enter, Modifiers::default())?;
    }
    Ok(())
}

/// 滑块：名称、值范围、方向键升降与 Home/End。
pub(crate) fn slider(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let sliders = controls(ctx, root, Role::Slider);
    if sliders.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no element with role slider, so it isn't a slider (APG slider).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = sliders
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for &id in &ids {
        require_name(ctx, id, "slider")?;
        if ctx.node(id).is_none_or(|node| node.value.is_none()) {
            ctx.problem(
                Some(id),
                "has no value; a slider publishes the value a screen reader reads (APG slider).",
            );
        }
        orientation_of(ctx, id);
    }
    for id in ids {
        if ctx.node(id).is_none_or(|node| node.disabled) {
            continue;
        }
        check_slider_keys(ctx, id)?;
    }
    Ok(())
}

fn value_of(ctx: &Context<'_, '_>, id: NodeId) -> f64 {
    ctx.node(id).and_then(|node| node.value).unwrap_or_default()
}

fn bound_of(ctx: &Context<'_, '_>, id: NodeId, upper: bool) -> f64 {
    let node = ctx.node(id);
    let bound = if upper {
        node.and_then(|node| node.max)
    } else {
        node.and_then(|node| node.min)
    };
    bound.unwrap_or(if upper { 100.0 } else { 0.0 })
}

/// 同一轨道上相邻 thumb 的值：多 thumb 滑块里一个 thumb 的取值范围被
/// 另一个 thumb 限制，End 与 Home 因此落到那个值而不是轨道的端点。
fn thumb_limit(ctx: &Context<'_, '_>, id: NodeId, upper: bool) -> Option<f64> {
    let position = ctx.index(id)?;
    let value = value_of(ctx, id);
    let mut ancestor = ctx.tree().node(position).parent;
    while let Some(candidate) = ancestor {
        let others: Vec<f64> = ctx
            .tree()
            .with_role(candidate, &[Role::Slider])
            .into_iter()
            .filter(|&other| ctx.tree().node(other).id != id)
            .filter_map(|other| ctx.tree().node(other).value)
            .collect();
        if !others.is_empty() {
            return if upper {
                others
                    .into_iter()
                    .filter(|&other| other >= value)
                    .min_by(f64::total_cmp)
            } else {
                others
                    .into_iter()
                    .filter(|&other| other <= value)
                    .max_by(f64::total_cmp)
            };
        }
        ancestor = ctx.tree().node(candidate).parent;
    }
    None
}

fn expect_change(ctx: &mut Context<'_, '_>, id: NodeId, key: Key, up: bool) -> Checked {
    let before = value_of(ctx, id);
    ctx.press(key, Modifiers::default())?;
    let after = value_of(ctx, id);
    if (up && after > before) || (!up && after < before) {
        return Ok(());
    }
    ctx.problem(
        Some(id),
        format!(
            "{} should {} the value from {before}, but it's {after} (APG slider).",
            key_name(key, Modifiers::default()),
            if up { "raise" } else { "lower" }
        ),
    );
    Ok(())
}

/// 按 `key` 直到它把值移向 `target`；第一次按键的步幅决定后续次数。
fn press_toward(ctx: &mut Context<'_, '_>, id: NodeId, target: f64, key: Key) -> Checked {
    let below = value_of(ctx, id) < target;
    let distance = (target - value_of(ctx, id)).abs();
    let mut presses = 1_usize;
    let mut press = 0_usize;
    while press < presses && value_of(ctx, id) != target {
        let before = value_of(ctx, id);
        ctx.press(key, Modifiers::default())?;
        let now = value_of(ctx, id);
        let moved = if below { now - before } else { before - now };
        if moved <= 0.0 {
            return Ok(());
        }
        if press == 0 {
            // 小数步长相除可能略小于整数。
            presses = (distance / moved + 1e-9).floor() as usize;
        }
        press += 1;
    }
    Ok(())
}

fn check_slider_keys(ctx: &mut Context<'_, '_>, id: NodeId) -> Checked {
    let vertical = orientation_of(ctx, id) == Orientation::Vertical;
    let (increase, decrease) = if vertical {
        (Key::ArrowUp, Key::ArrowDown)
    } else if ctx.rtl() {
        (Key::ArrowLeft, Key::ArrowRight)
    } else {
        (Key::ArrowRight, Key::ArrowLeft)
    };
    let max = thumb_limit(ctx, id, true).map_or_else(
        || bound_of(ctx, id, true),
        |other| other.min(bound_of(ctx, id, true)),
    );
    let min = thumb_limit(ctx, id, false).map_or_else(
        || bound_of(ctx, id, false),
        |other| other.max(bound_of(ctx, id, false)),
    );
    ctx.focus(id)?;
    let start = value_of(ctx, id);
    if ctx
        .node(id)
        .is_some_and(|node| node.read_only == Some(true))
    {
        let key = if start >= max { decrease } else { increase };
        ctx.press(key, Modifiers::default())?;
        if value_of(ctx, id) != start {
            ctx.problem(
                Some(id),
                format!(
                    "{} changed the value from {start} to {}, but read-only says it can't change (ARIA: aria-readonly).",
                    key_name(key, Modifiers::default()),
                    value_of(ctx, id)
                ),
            );
        }
        return Ok(());
    }
    // 两种方向里上方向键都升高；已在最大值时每对键先降后升。
    let pairs: Vec<(Key, Key)> = if vertical {
        vec![(increase, decrease)]
    } else {
        vec![(Key::ArrowUp, Key::ArrowDown), (increase, decrease)]
    };
    for (up, down) in pairs {
        let at_max = value_of(ctx, id) >= max;
        expect_change(ctx, id, if at_max { down } else { up }, !at_max)?;
        expect_change(ctx, id, if at_max { up } else { down }, at_max)?;
    }
    ctx.press(Key::End, Modifiers::default())?;
    if value_of(ctx, id) != max {
        ctx.problem(
            Some(id),
            format!(
                "End should set the value to its maximum, {max}, but it's {} (APG slider).",
                value_of(ctx, id)
            ),
        );
    }
    ctx.press(Key::Home, Modifiers::default())?;
    if value_of(ctx, id) != min {
        ctx.problem(
            Some(id),
            format!(
                "Home should set the value to its minimum, {min}, but it's {} (APG slider).",
                value_of(ctx, id)
            ),
        );
    }
    // 从较近的一端回到起点：先一页，再一步。
    if max - start < start - min {
        ctx.press(Key::End, Modifiers::default())?;
    }
    let page = if value_of(ctx, id) < start {
        Key::PageUp
    } else {
        Key::PageDown
    };
    press_toward(ctx, id, start, page)?;
    let step = if value_of(ctx, id) < start {
        increase
    } else {
        decrease
    };
    press_toward(ctx, id, start, step)
}

/// 按钮：名称、可聚焦，以及在启用时响应键盘聚焦（同时识别显式 `role="button"` 与原生 `<button>`）。
pub(crate) fn button(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let buttons: Vec<usize> = ctx
        .tree()
        .scope(root)
        .into_iter()
        .filter(|&pos| {
            let node = ctx.tree().node(pos);
            node.role == Some(Role::Button) || (node.role.is_none() && node.tag == "button")
        })
        .collect();
    if buttons.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no element with role button, so it isn't a button (APG button).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = buttons
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for &id in &ids {
        require_name(ctx, id, "button")?;
        if ctx
            .node(id)
            .is_some_and(|node| !node.disabled && !node.focusable)
        {
            ctx.problem(
                Some(id),
                "is enabled but not focusable; a button must take focus (APG button).",
            );
        }
    }
    for id in ids {
        if ctx.node(id).is_some_and(|node| node.disabled) {
            continue;
        }
        ctx.focus(id)?;
        if ctx.tree().focus() != Some(id) {
            ctx.problem(Some(id), "should receive keyboard focus (APG button).");
            continue;
        }
        if ctx.node(id).is_some_and(|node| node.pressed.is_some()) {
            for key in [Key::Space, Key::Enter] {
                check_toggles(ctx, id, key, pressed_state, "pressed", "button", 2)?;
            }
        }
    }
    Ok(())
}

/// 链接：名称、Tab 可达性与键盘聚焦。
pub(crate) fn link(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let links = controls(ctx, root, Role::Link);
    if links.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no element with role link, so it isn't a link (APG link).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = links
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for &id in &ids {
        require_name(ctx, id, "link")?;
        if ctx.node(id).is_some_and(|node| {
            !node.disabled && (!node.focusable || node.tab_index.is_some_and(|idx| idx < 0))
        }) {
            ctx.problem(
                Some(id),
                "is enabled but not reachable by Tab; a link must be focusable in Tab order (APG link).",
            );
        }
    }
    for id in ids {
        if ctx.node(id).is_some_and(|node| node.disabled) {
            continue;
        }
        ctx.focus(id)?;
        if ctx.tree().focus() != Some(id) {
            ctx.problem(Some(id), "should receive keyboard focus (APG link).");
        }
    }
    Ok(())
}

/// 微调数字输入（SpinButton）：名称、数值与上下方向键步进。
pub(crate) fn spin_button(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let spinners = controls(ctx, root, Role::SpinButton);
    if spinners.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no element with role spinbutton, so it isn't a spinbutton (APG spinbutton).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = spinners
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for id in ids {
        require_name(ctx, id, "spinbutton")?;
        let Some(node) = ctx.node(id) else {
            continue;
        };
        let Some(start) = node.value else {
            ctx.problem(
                Some(id),
                "has no numeric value; a spinbutton exposes valuenow (APG spinbutton).",
            );
            continue;
        };
        let min = node.min;
        let max = node.max;
        if node.disabled {
            continue;
        }
        ctx.focus(id)?;
        if ctx.node(id).is_some_and(|n| n.read_only == Some(true)) {
            ctx.press(Key::ArrowUp, Modifiers::default())?;
            if value_of(ctx, id) != start {
                ctx.problem(
                    Some(id),
                    "ArrowUp changed a read-only spinbutton value (ARIA: aria-readonly).",
                );
            }
            continue;
        }
        let at_max = max.is_some_and(|m| start >= m);
        let first = if at_max { Key::ArrowDown } else { Key::ArrowUp };
        let back = if at_max { Key::ArrowUp } else { Key::ArrowDown };
        expect_change(ctx, id, first, !at_max)?;
        expect_change(ctx, id, back, at_max)?;
        if let Some(min_v) = min {
            ctx.press(Key::Home, Modifiers::default())?;
            if value_of(ctx, id) != min_v {
                ctx.problem(
                    Some(id),
                    format!(
                        "Home should jump to minimum {min_v}, got {} (APG spinbutton).",
                        value_of(ctx, id)
                    ),
                );
            }
        }
        if let Some(max_v) = max {
            ctx.press(Key::End, Modifiers::default())?;
            if value_of(ctx, id) != max_v {
                ctx.problem(
                    Some(id),
                    format!(
                        "End should jump to maximum {max_v}, got {} (APG spinbutton).",
                        value_of(ctx, id)
                    ),
                );
            }
        }
        if min.is_some() || max.is_some() {
            let step = if value_of(ctx, id) < start {
                Key::ArrowUp
            } else {
                Key::ArrowDown
            };
            press_toward(ctx, id, start, step)?;
        }
    }
    Ok(())
}

/// 窗口分栏手柄（Window Splitter）：可聚焦 `separator`、名称、数值范围与方向键调整。
pub(crate) fn window_splitter(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let splitters: Vec<usize> = controls(ctx, root, Role::Separator)
        .into_iter()
        .filter(|&pos| ctx.tree().node(pos).focusable)
        .collect();
    if splitters.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no focusable separator, so it isn't a window splitter (APG window splitter).",
        );
        return Ok(());
    }
    let ids: Vec<NodeId> = splitters
        .iter()
        .map(|&position| ctx.tree().node(position).id)
        .collect();
    for id in ids {
        require_name(ctx, id, "window splitter")?;
        let Some(node) = ctx.node(id) else {
            continue;
        };
        let (Some(start), Some(min), Some(max)) = (node.value, node.min, node.max) else {
            ctx.problem(
                Some(id),
                "needs valuenow, valuemin and valuemax (APG window splitter).",
            );
            continue;
        };
        if node.disabled || min >= max {
            continue;
        }
        // WAI-ARIA Window Splitter：分隔条语义方向与移动轴正交。
        // 竖向分隔条（vertical）左右拖动，横向分隔条（horizontal）上下拖动。
        let vertical_bar = orientation_of(ctx, id) == Orientation::Vertical;
        let (increase, decrease) = if vertical_bar {
            if ctx.rtl() {
                (Key::ArrowLeft, Key::ArrowRight)
            } else {
                (Key::ArrowRight, Key::ArrowLeft)
            }
        } else {
            (Key::ArrowDown, Key::ArrowUp)
        };
        ctx.focus(id)?;
        let at_max = start >= max;
        expect_change(ctx, id, if at_max { decrease } else { increase }, !at_max)?;
        expect_change(ctx, id, if at_max { increase } else { decrease }, at_max)?;
    }
    Ok(())
}

/// 轮播（Carousel）：具名区域与至少一个可用翻页控件。
pub(crate) fn carousel(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let containers = ctx.tree().with_role(root, &[Role::Region, Role::Group]);
    let container = containers.first().copied().unwrap_or(root);
    let container_id = ctx.tree().node(container).id;
    require_name(ctx, container_id, "carousel")?;
    let controls_in: Vec<usize> = ctx
        .tree()
        .scope(container)
        .into_iter()
        .filter(|&pos| {
            let node = ctx.tree().node(pos);
            matches!(node.role, Some(Role::Button | Role::Tab))
                || (node.role.is_none() && node.tag == "button")
        })
        .collect();
    if controls_in.is_empty() {
        ctx.problem(
            Some(container_id),
            "has no slide navigation controls (buttons or indicator tabs) (APG carousel).",
        );
    }
    for pos in controls_in {
        let id = ctx.tree().node(pos).id;
        require_name(ctx, id, "carousel")?;
    }
    Ok(())
}

/// 短时通知（Toast）：至少一个 `status` 或 `alert` 实时区域，且可见时具备非空文本/名称。
pub(crate) fn toast(ctx: &mut Context<'_, '_>, root: usize) -> Checked {
    let regions = ctx.tree().with_role(root, &[Role::Status, Role::Alert]);
    if regions.is_empty() {
        let id = ctx.tree().node(root).id;
        ctx.problem(
            Some(id),
            "has no status or alert live region, so it isn't a toast (ARIA live region).",
        );
        return Ok(());
    }
    for pos in regions {
        let node = ctx.tree().node(pos);
        if node.shown && node.name.trim().is_empty() {
            ctx.problem(
                Some(node.id),
                "is an open live region with empty accessible text (ARIA live region).",
            );
        }
    }
    Ok(())
}

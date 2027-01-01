//! 无样式部件化 `Toggle` 与 `ToggleGroup` 原语（对齐 `@ui-sdk/core/toggle`）：
//! 提供 [`Toggle`]、[`ToggleGroup`]、[`ToggleGroupContext`]、[`ToggleController`]、
//! [`ToggleGroupController`]、[`ToggleValue`] 与 [`ToggleGroupValue`]，零内建视觉样式。
//!
//! 职责边界：
//! - **零双桥接原生 `<button>`**：继承 `zenui-runtime` 内建的 `Enter` keydown / `Space`
//!   keydown `:active` → keyup 激活、`Blur`/`Escape` 取消与 `aria-disabled` 阻断，
//!   不再叠加旧版 `Pressable` 状态机；
//! - **独立与分组双态合一**：未传入 `group` 时 [`Toggle`] 独立持有受控/非受控按下态；
//!   传入显式 [`ToggleGroupContext`] 时由组统一拥有单选/多选按下集合（复用
//!   `zenui_behavior::toggle_group::ToggleGroupModel`）、文档序归整与 roving tab stop；
//! - **组内取消链**：成员自身的 `on_pressed_change` 先于组的 `on_value_change` 运行，
//!   在成员回调中调用 `details.cancel()` 会同时阻止组值变化；
//! - **整组禁用仍可发现**：`ToggleGroup` 禁用时成员保留 `aria-disabled` 与 roving 焦点，
//!   对齐 `@ui-sdk/core/toggle/toggle-group.ts` 与 APG 工具栏约定。

mod group;
mod standalone;

use std::rc::Rc;

use zenui_behavior::kernel::{ChangeReason, ChangeSource};
use zenui_macro::component;
use zenui_runtime::{
    ChangeEvent, ClickEvent, FocusEvent, Key, KeyEvent, MountError, Read, element_ref, memo,
    mount_cx, signal,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, attr, element, keyed_attr, on_change, on_click, on_focus,
    on_keydown, semantic_role, semantic_state,
};

use crate::control::{BoolChange, BoolProp};

pub use group::{
    ToggleGroup, ToggleGroupContext, ToggleGroupContextBuilder, ToggleGroupController,
    ToggleGroupOrientation, ToggleGroupValue,
};
#[cfg(feature = "toolbar")]
pub(crate) use standalone::toolbar_toggle_element;
pub use standalone::{ToggleController, ToggleValue};

use group::orientation_attrs;
use standalone::StandaloneToggleCore;

/// 纯无样式切换按钮原语（独立使用或经 `group` 加入 [`ToggleGroup`]）。
///
/// 使用原生 `<button type="button">` 承载 `pressed` 语义（自动投影 `aria-pressed`、
/// `data-pressed`、`data-state="on"|"off"` 与 Windows UIA `TogglePattern`），直接复用
/// `zenui-runtime` 的 `Enter` / `Space` keyup 激活与 `aria-disabled` 阻断，零双桥接。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Toggle(
    #[optional] pressed: Option<ToggleValue>,
    #[optional] group: Option<ToggleGroupContext>,
    #[optional] value: Option<String>,
    #[optional] disabled: BoolProp,
    #[optional] focusable_when_disabled: BoolProp,
    #[optional] on_pressed_change: Option<BoolChange>,
    #[optional] controller: Option<ToggleController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    if let Some(group_ctx) = group {
        let group_core = group_ctx.core().ok_or(MountError::Component("Toggle"))?;
        let item_value = value
            .filter(|v| !v.is_empty())
            .ok_or(MountError::Component("Toggle"))?;
        let el_ref = element_ref();
        let mut cx = mount_cx()?;
        let item_id = group_core.register(
            item_value.clone(),
            el_ref,
            disabled.clone(),
            on_pressed_change,
            cx.owner(),
        )?;
        let cleanup_core = Rc::downgrade(&group_core);
        cx.on_cleanup(move || {
            if let Some(core) = cleanup_core.upgrade() {
                core.unregister(item_id);
            }
        })?;

        let pressed_read = group_ctx.is_pressed(item_value.clone());
        let effective_disabled = {
            let group_dis = group_core.disabled.clone();
            let item_dis = disabled;
            Read::from(memo(move || {
                group_dis.current_or(true) || item_dis.current_or(true)
            }))
        };
        let tab_stop = {
            let core = Rc::clone(&group_core);
            let val = item_value.clone();
            Read::from(memo(move || {
                core.tab_stop_tracked().as_deref() == Some(val.as_str())
            }))
        };
        let (orient_str, orient_flag) = orientation_attrs(group_core.orientation);

        let click_core = Rc::clone(&group_core);
        let click_val = item_value.clone();
        let key_core = Rc::clone(&group_core);
        let key_val = item_value.clone();
        let change_core = Rc::clone(&group_core);
        let change_val = item_value.clone();
        let focus_core = Rc::clone(&group_core);
        let focus_val = item_value;

        let mut part = PartContext::new()
            .bind(el_ref)
            .attr(semantic_state(AttrKey::Pressed, pressed_read))
            .attr(semantic_state(
                AttrKey::AriaDisabled,
                effective_disabled.clone(),
            ))
            .attr(attr("data-disabled", effective_disabled))
            .attr(attr("data-orientation", orient_str))
            .attr(attr(orient_flag, Read::Static(true)))
            .attr(keyed_attr("tab-index", AttrKey::TabIndex, tab_stop))
            .attr(on_click(move |event: &mut ClickEvent| {
                event.consume();
                let source = ChangeSource::of_input(event.source(), event.pointer_type());
                let _ = el_ref.focus();
                click_core.press_item(&click_val, None, ChangeReason::ItemPress, Some(source));
            }))
            .attr(on_keydown(move |event: &mut KeyEvent| {
                let modifiers = event.modifiers();
                if modifiers.shift() || modifiers.control() || modifiers.alt() || modifiers.meta() {
                    return;
                }
                let key = event.key();
                if matches!(
                    key,
                    Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Home
                        | Key::End
                ) && key_core.handle_key(&key_val, key)
                {
                    event.consume();
                }
            }))
            .attr(on_change(move |event: &mut ChangeEvent| {
                event.consume();
                let source = ChangeSource::of_input(event.source(), None);
                change_core.press_item(
                    &change_val,
                    Some(event.proposed()),
                    ChangeReason::ItemPress,
                    Some(source),
                );
            }))
            .attr(on_focus(move |_: &mut FocusEvent| {
                focus_core.note_focus(&focus_val);
            }));

        if let Some(children) = children {
            part = part.children(children);
        }
        let plan = match render {
            Some(render) => render.render(part)?,
            None => MountPlan::new(vec![part.apply_to(element(
                "button",
                Vec::new(),
                Vec::new(),
            ))?]),
        };
        return decorate_toggle_root(plan, true);
    }

    // 独立 Toggle 模式
    let source = pressed.unwrap_or_default();
    let initial = source.read_once();
    let core = Rc::new(StandaloneToggleCore {
        source,
        local: signal(initial),
        disabled: disabled.clone(),
        on_pressed_change,
        root: element_ref(),
    });
    if let Some(ctrl) = controller {
        let token = ctrl.attach(&core);
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || ctrl.detach(token))?;
    }

    let pressed_read = core.pressed_read();
    let click_core = Rc::clone(&core);
    let change_core = Rc::clone(&core);

    let disabled_read = disabled.as_fail_closed_read();
    let (hard_disabled, soft_aria_disabled) = if disabled.is_static_false() {
        (Read::Static(false), Read::Static(false))
    } else if focusable_when_disabled.is_static() {
        if focusable_when_disabled.read_once_or(false) {
            (Read::Static(false), disabled_read.clone())
        } else {
            (disabled_read.clone(), Read::Static(false))
        }
    } else {
        let (d1, f1) = (disabled.clone(), focusable_when_disabled.clone());
        let (d2, f2) = (disabled.clone(), focusable_when_disabled);
        (
            Read::from(memo(move || d1.current_or(true) && !f1.current_or(false))),
            Read::from(memo(move || d2.current_or(true) && f2.current_or(false))),
        )
    };

    let mut part = PartContext::new()
        .bind(core.root)
        .attr(semantic_state(AttrKey::Pressed, pressed_read))
        .attr(on_click(move |event: &mut ClickEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            let next = !click_core.current_pressed();
            click_core.apply_pressed(next, ChangeReason::Press, Some(source));
        }))
        .attr(on_change(move |event: &mut ChangeEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), None);
            change_core.apply_pressed(event.proposed(), ChangeReason::Press, Some(source));
        }));

    if !disabled.is_static_false() {
        part = part
            .attr(keyed_attr("disabled", AttrKey::Disabled, hard_disabled))
            .attr(semantic_state(
                AttrKey::AriaDisabled,
                soft_aria_disabled.clone(),
            ))
            .attr(attr("data-disabled", disabled_read));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    let plan = match render {
        Some(render) => render.render(part)?,
        None => MountPlan::new(vec![part.apply_to(element(
            "button",
            Vec::new(),
            Vec::new(),
        ))?]),
    };
    decorate_toggle_root(plan, false)
}

/// 按最终根元素标签补齐 `type="button"`（原生 `<button>`）或 `role="button"`（多态元素）。
fn decorate_toggle_root(plan: MountPlan, in_group: bool) -> MountResult<MountPlan> {
    plan.map_root_element(move |el| {
        if el.tag == "button" {
            if !el.has_attr("type") {
                el.attrs.push(keyed_attr("type", AttrKey::Type, "button"));
            }
        } else {
            if !el.has_attr("role") {
                el.attrs.push(semantic_role(Role::Button));
            }
            if !in_group && !el.has_attr("tab-index") {
                el.attrs.push(keyed_attr(
                    "tab-index",
                    AttrKey::TabIndex,
                    Read::Static(true),
                ));
            }
        }
        Ok(())
    })
}

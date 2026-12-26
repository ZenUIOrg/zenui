//! 无样式部件化 `Switch` 原语（对齐 `@ui-sdk/core/switch`）：提供 [`Switch`]、
//! [`SwitchThumb`]、显式 [`SwitchContext`] 与 [`SwitchController`]，零内建视觉样式。
//!
//! 职责边界：
//! - **零视觉样式**：不携带轨道、滑块或颜色配方；皮肤由调用方或 `zenui::shadcn::Switch`
//!   经 `render` / `PartContext` / `class` 组合叠加；
//! - **二态语义与 UIA 契约**：根元素发布 `role="switch"`、`checked`（无混合态）、`disabled`、
//!   `read-only`、`required`；快照投影层自动导出 `aria-checked="true"|"false"`、`data-checked` /
//!   `data-unchecked` / `data-disabled` / `data-readonly` / `data-required` 与 Windows UIA
//!   Button + `TogglePattern`；
//! - **WAI-ARIA APG 键盘行为**：`Space`（非 repeat、无 Ctrl/Alt/Meta）切换开关，`Enter`
//!   不切换开关；指针点击与 UIA `Toggle` 共用同一状态机，并在调用外部回调前释放内部借用。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{
    Behavior, ChangeDetails, ChangeReason, ChangeSource, Command, resolve_source,
};
use zenui_behavior::toggle::{
    ToggleBehavior, ToggleConfig, ToggleEvent, ToggleOwnership, ToggleState, ToggleValue,
};
use zenui_macro::{component, view};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, ElementRefError, Key, KeyEvent, Memo, MountError, Once,
    Read, Signal, element_ref, memo, mount_cx, signal,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, attr, element, keyed_attr, on_change, on_click,
    on_keydown, semantic_role, semantic_state,
};

use crate::control::{BoolChange, BoolProp, ContextSlot, ControllerSlot};

/// 开关的值来源：非受控初值或受控布尔读源。
#[derive(Clone, Debug)]
pub struct SwitchValue(SwitchSource);

#[derive(Clone, Debug)]
enum SwitchSource {
    Uncontrolled(bool),
    Controlled(Read<bool>),
}

impl Default for SwitchValue {
    fn default() -> Self {
        Self(SwitchSource::Uncontrolled(false))
    }
}

impl SwitchValue {
    /// 构造受控布尔值来源。
    pub fn controlled(checked: impl Into<Read<bool>>) -> Self {
        Self(SwitchSource::Controlled(checked.into()))
    }

    fn is_controlled(&self) -> bool {
        matches!(self.0, SwitchSource::Controlled(_))
    }

    fn read_once(&self) -> bool {
        match &self.0 {
            SwitchSource::Uncontrolled(v) => *v,
            SwitchSource::Controlled(read) => read.clone().read_once().unwrap_or(false),
        }
    }

    fn read_tracked(&self) -> bool {
        match &self.0 {
            SwitchSource::Uncontrolled(v) => *v,
            SwitchSource::Controlled(read) => read.clone().read_tracked().unwrap_or(false),
        }
    }
}

impl From<bool> for SwitchValue {
    fn from(value: bool) -> Self {
        Self(SwitchSource::Uncontrolled(value))
    }
}

impl From<Once<bool>> for SwitchValue {
    fn from(value: Once<bool>) -> Self {
        Self::from(value.into_inner())
    }
}

impl From<Signal<bool>> for SwitchValue {
    fn from(signal: Signal<bool>) -> Self {
        Self::controlled(Read::from(signal))
    }
}

impl From<Memo<bool>> for SwitchValue {
    fn from(memo: Memo<bool>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<bool>> for SwitchValue {
    fn from(read: Read<bool>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

/// 开关命令式控制器（镜像 `@ui-sdk` `createSwitchController()`）。
///
/// 仅持有弱引用；卸载后调用安全返回 `false` / `None` / `Err(Unbound)`。
#[derive(Clone, Default)]
pub struct SwitchController {
    inner: ControllerSlot<SwitchCore>,
}

impl fmt::Debug for SwitchController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SwitchController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl SwitchController {
    /// 创建尚未绑定的开关控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的开关实例。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前开关状态；未绑定时返回 `None`。
    pub fn checked(&self) -> Option<bool> {
        let core = self.inner.get()?;
        Some(core.current_checked())
    }

    /// 切换开关；被禁用、只读或取消时返回 `false`。
    pub fn toggle(&self) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.activate(
            None,
            Some(ChangeReason::Imperative),
            Some(ChangeSource::Programmatic),
        )
    }

    /// 命令式设置目标开关状态；被禁用、只读或取消时返回 `false`。
    pub fn set_checked(&self, checked: bool) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.activate(
            Some(checked),
            Some(ChangeReason::Imperative),
            Some(ChangeSource::Programmatic),
        )
    }

    /// 将焦点移动到开关根元素。
    pub fn focus(&self) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.root.focus()
    }

    fn attach(&self, core: &Rc<SwitchCore>) -> u64 {
        self.inner.attach(core)
    }

    fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

/// 显式类型化开关上下文（ADR-0066）：在 [`Switch`] 与 [`SwitchThumb`] 之间共享
/// 同一份响应式开关状态机，无隐式上下文；`Copy` 句柄随 owner 自动释放。
#[derive(Clone, Copy)]
pub struct SwitchContext {
    slot: ContextSlot<SwitchCore>,
}

impl fmt::Debug for SwitchContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SwitchContext")
            .field("checked", &self.slot.get().map(|c| c.current_checked()))
            .finish()
    }
}

struct SwitchMutable {
    observed_controlled: ToggleValue,
}

struct SwitchCore {
    behavior: ToggleBehavior<()>,
    state: Signal<ToggleState<()>>,
    checked_read: Read<bool>,
    source: SwitchValue,
    disabled: BoolProp,
    disabled_read: Read<bool>,
    read_only: BoolProp,
    read_only_read: Read<bool>,
    required: BoolProp,
    on_checked_change: Option<BoolChange>,
    root: ElementRef,
    mutable: RefCell<SwitchMutable>,
}

impl SwitchCore {
    fn new(
        checked: SwitchValue,
        disabled: BoolProp,
        read_only: BoolProp,
        required: BoolProp,
        on_checked_change: Option<BoolChange>,
    ) -> Self {
        let controlled = checked.is_controlled();
        let initial_toggle = ToggleValue::from_checked(checked.read_once());
        let behavior = ToggleBehavior::with_value(
            ToggleConfig::switch()
                .ownership(if controlled {
                    ToggleOwnership::Controlled
                } else {
                    ToggleOwnership::Uncontrolled
                })
                .enabled(!disabled.read_once_or(true))
                .read_only(read_only.read_once_or(true)),
            (),
            initial_toggle,
        );
        let state = signal(behavior.initial());
        let checked_read = if controlled {
            let source = checked.clone();
            Read::from(memo(move || source.read_tracked()))
        } else {
            Read::from(memo(move || {
                state.try_get().is_ok_and(|s| s.value().is_on())
            }))
        };
        let disabled_read = disabled.as_fail_closed_read();
        let read_only_read = read_only.as_fail_closed_read();
        Self {
            behavior,
            state,
            checked_read,
            source: checked,
            disabled,
            disabled_read,
            read_only,
            read_only_read,
            required,
            on_checked_change,
            root: element_ref(),
            mutable: RefCell::new(SwitchMutable {
                observed_controlled: initial_toggle,
            }),
        }
    }

    fn current_checked(&self) -> bool {
        if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.state.try_get_once().is_ok_and(|s| s.value().is_on())
        }
    }

    fn checked_read(&self) -> Read<bool> {
        self.checked_read.clone()
    }

    fn apply_step(&self, state: ToggleState<()>, event: ToggleEvent) -> Option<ToggleState<()>> {
        let (next, _, _) = self.behavior.transition(&state, event).into_parts();
        next
    }

    fn sync_state(&self, current: ToggleState<()>) -> ToggleState<()> {
        let enabled = !self.disabled.read_once_or(true);
        let read_only = self.read_only.read_once_or(true);
        let mut next = current;
        if next.is_enabled() != enabled {
            next = self
                .apply_step(next.clone(), ToggleEvent::SetEnabled(enabled))
                .unwrap_or(next);
        }
        if next.is_read_only() != read_only {
            next = self
                .apply_step(next.clone(), ToggleEvent::SetReadOnly(read_only))
                .unwrap_or(next);
        }
        if self.source.is_controlled() {
            let external = ToggleValue::from_checked(self.source.read_once());
            let changed = {
                let mut m = self.mutable.borrow_mut();
                if external != m.observed_controlled {
                    m.observed_controlled = external;
                    true
                } else {
                    false
                }
            };
            if changed {
                next = self
                    .apply_step(next.clone(), ToggleEvent::SetValue(external))
                    .unwrap_or(next);
            }
        }
        if self.state.try_get_once().ok().as_ref() != Some(&next) {
            self.state.set(next.clone());
        }
        next
    }

    fn activate(
        &self,
        requested: Option<bool>,
        override_reason: Option<ChangeReason>,
        source: Option<ChangeSource>,
    ) -> bool {
        let Ok(raw_state) = self.state.try_get_once() else {
            return false;
        };
        let current = self.sync_state(raw_state);
        let event = requested.map_or(ToggleEvent::Activate, |v| {
            ToggleEvent::Request(ToggleValue::from_checked(v))
        });
        let (next, commands, _) = self.behavior.transition(&current, event).into_parts();
        let Some(next) = next else {
            return false;
        };
        let target_value = if self.source.is_controlled() {
            next.pending().map(ToggleValue::is_on)
        } else {
            Some(next.value().is_on())
        };
        let Some(target_value) = target_value else {
            self.state.set(next);
            return false;
        };
        let Some(base_reason) = commands.iter().find_map(Command::reason) else {
            self.state.set(next);
            return false;
        };
        let reason = override_reason.unwrap_or(base_reason);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        if let Some(handler) = &self.on_checked_change
            && !handler.emit(target_value, details.clone())
        {
            return false;
        }
        if details.is_canceled() {
            return false;
        }
        self.state.set(next);
        if self.source.is_controlled() {
            let external = ToggleValue::from_checked(self.source.read_once());
            let mut m = self.mutable.borrow_mut();
            if external != m.observed_controlled {
                m.observed_controlled = external;
                drop(m);
                if let Ok(cur) = self.state.try_get_once()
                    && let Some(synced) = self.apply_step(cur, ToggleEvent::SetValue(external))
                {
                    self.state.set(synced);
                }
            }
        }
        true
    }
}

impl SwitchContext {
    /// 以开关值构造显式开关上下文。
    pub fn new(checked: impl Into<SwitchValue>) -> Self {
        Self {
            slot: ContextSlot::new(SwitchCore::new(
                checked.into(),
                BoolProp::default(),
                BoolProp::default(),
                BoolProp::default(),
                None,
            )),
        }
    }

    /// 以完整选项构造显式开关上下文。
    pub fn with_options(
        checked: impl Into<SwitchValue>,
        disabled: impl Into<BoolProp>,
        read_only: impl Into<BoolProp>,
        required: impl Into<BoolProp>,
        on_checked_change: Option<BoolChange>,
    ) -> Self {
        Self {
            slot: ContextSlot::new(SwitchCore::new(
                checked.into(),
                disabled.into(),
                read_only.into(),
                required.into(),
                on_checked_change,
            )),
        }
    }

    /// 响应式读取当前开关状态。
    pub fn checked(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(false), |c| c.checked_read())
    }

    /// 响应式读取禁用状态（源故障时 fail-closed 投影为 `true`）。
    pub fn disabled(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(true), |c| c.disabled_read.clone())
    }

    /// 响应式读取只读状态（源故障时 fail-closed 投影为 `true`）。
    pub fn read_only(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(true), |c| c.read_only_read.clone())
    }

    /// 响应式读取必填状态。
    pub fn required(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(false), |c| c.required.as_read())
    }
}

/// 纯无样式开关根原语（`role="switch"`、二态切换、Space 激活与 UIA `TogglePattern`）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Switch(
    #[optional] context: Option<SwitchContext>,
    #[optional] checked: Option<SwitchValue>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] on_checked_change: Option<BoolChange>,
    #[optional] controller: Option<SwitchController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = match context {
        Some(ctx) => ctx,
        None => SwitchContext::with_options(
            checked.unwrap_or_default(),
            disabled,
            read_only,
            required,
            on_checked_change,
        ),
    };
    let core = ctx.slot.get().ok_or(MountError::Component("Switch"))?;
    if let Some(ctrl) = controller {
        let token = ctrl.attach(&core);
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || ctrl.detach(token))?;
    }

    let checked_read = core.checked_read();
    let click_core = Rc::clone(&core);
    let key_core = Rc::clone(&core);
    let change_core = Rc::clone(&core);

    let mut part = PartContext::new()
        .bind(core.root)
        .attr(semantic_role(Role::Switch))
        .attr(keyed_attr("checked", AttrKey::Checked, checked_read))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            core.disabled_read.clone(),
        ))
        .attr(on_click(move |event: &mut ClickEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            let _ = click_core.root.focus();
            click_core.activate(None, None, Some(source));
        }))
        .attr(on_keydown(move |event: &mut KeyEvent| {
            let modifiers = event.modifiers();
            let has_modifier = modifiers.control() || modifiers.alt() || modifiers.meta();
            match event.key() {
                Key::Space => {
                    if has_modifier {
                        // 即使多态渲染为原生 `<button>`，带修饰键的 Space 也不应触发默认点击激活，
                        // 同时保留外层快捷键冒泡。
                        event.prevent_default();
                        return;
                    }
                    event.consume();
                    if !event.repeat() {
                        key_core.activate(None, None, Some(ChangeSource::Keyboard));
                    }
                }
                Key::Enter => {
                    // 遵循 APG：即使多态渲染为原生 `<button>`（含带修饰键组合），Enter 也不触发
                    // 开关切换，仅阻止默认点击激活，保留外层表单或对话框对 Enter 的冒泡处理。
                    event.prevent_default();
                }
                _ => {}
            }
        }))
        .attr(on_change(move |event: &mut ChangeEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), None);
            change_core.activate(Some(event.proposed()), None, Some(source));
        }));

    if !core.read_only.is_static_false() {
        part = part.attr(semantic_state(
            AttrKey::ReadOnly,
            core.read_only_read.clone(),
        ));
    }
    if !core.required.is_static_false() {
        part = part.attr(semantic_state(AttrKey::Required, core.required.as_read()));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    let plan = match render {
        Some(render) => render.render(part)?,
        None => MountPlan::new(vec![part.apply_to(element(
            "view",
            Vec::new(),
            Vec::new(),
        ))?]),
    };
    plan.map_root_element(|el| {
        if !el.has_attr("tab-index") {
            el.attrs.push(keyed_attr(
                "tab-index",
                AttrKey::TabIndex,
                Read::Static(true),
            ));
        }
        Ok(())
    })
}

/// 纯无样式开关滑块部件（对齐 `@ui-sdk/core/switch` 的 `thumb` slot）。
///
/// 同步 `data-checked` / `data-unchecked` / `data-disabled` / `data-readonly` / `data-required`，
/// 标记 `role="presentation"` 不污染辅助功能树。
#[component(root = ::zenui_runtime)]
pub fn SwitchThumb(
    context: SwitchContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("SwitchThumb"))?;
    let checked_r = core.checked_read();
    let unchecked_r = {
        let c = checked_r.clone();
        Read::from(memo(move || !c.clone().read_tracked().unwrap_or(false)))
    };
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Presentation))
        .attr(attr("data-checked", checked_r))
        .attr(attr("data-unchecked", unchecked_r));
    if !core.disabled.is_static_false() {
        part = part.attr(attr("data-disabled", core.disabled_read.clone()));
    }
    if !core.read_only.is_static_false() {
        part = part.attr(attr("data-readonly", core.read_only_read.clone()));
    }
    if !core.required.is_static_false() {
        part = part.attr(attr("data-required", core.required.as_read()));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

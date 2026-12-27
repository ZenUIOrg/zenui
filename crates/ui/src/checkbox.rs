//! 无样式部件化 `Checkbox` 原语（对齐 `@ui-sdk/core/checkbox`）：提供 [`Checkbox`]、
//! [`CheckboxIndicator`]、显式 [`CheckboxContext`] 与 [`CheckboxController`]，零内建视觉样式。
//!
//! 职责边界：
//! - **零视觉样式**：不携带任何尺寸、颜色、圆角或焦点环配方；皮肤由调用方或
//!   `zenui::shadcn::Checkbox` 经 `render` / `PartContext` / `class` 组合叠加；
//! - **三态语义与 UIA 契约**：根元素发布 `role="checkbox"`、`checked`、`indeterminate`、
//!   `disabled`、`read-only`、`required`；由快照投影层自动导出 `aria-checked="true"|"false"|"mixed"`、
//!   `data-checked` / `data-unchecked` / `data-indeterminate` / `data-disabled` / `data-readonly` /
//!   `data-required` 与 Windows UIA 三态 `TogglePattern`；
//! - **WAI-ARIA APG 键盘行为**：`Space`（非 repeat、无 Ctrl/Alt/Meta）切换勾选态，`Enter`
//!   不切换复选框；`Indeterminate` 被激活后变为 `Checked`；指针点击与 UIA `Toggle` 共用同一状态机，
//!   并在调用用户回调前释放内部借用。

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

/// 复选框的三态勾选值（镜像 `@ui-sdk/core/checkbox` 的 `CheckedState`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CheckedState {
    /// 未勾选（`false`）。
    #[default]
    Unchecked,
    /// 已勾选（`true`）。
    Checked,
    /// 部分选中（`"indeterminate"` / `aria-checked="mixed"`）；用户激活后变为 [`Self::Checked`]。
    Indeterminate,
}

impl CheckedState {
    /// 是否处于已勾选状态（`Indeterminate` 返回 `false`）。
    pub const fn is_checked(self) -> bool {
        matches!(self, Self::Checked)
    }

    /// 是否处于未勾选状态。
    pub const fn is_unchecked(self) -> bool {
        matches!(self, Self::Unchecked)
    }

    /// 是否处于部分选中状态。
    pub const fn is_indeterminate(self) -> bool {
        matches!(self, Self::Indeterminate)
    }

    /// 指示器是否应呈现（已勾选或部分选中时为 `true`）。
    pub const fn shows_indicator(self) -> bool {
        !matches!(self, Self::Unchecked)
    }

    pub(crate) const fn to_toggle_value(self) -> ToggleValue {
        match self {
            Self::Unchecked => ToggleValue::Off,
            Self::Checked => ToggleValue::On,
            Self::Indeterminate => ToggleValue::Mixed,
        }
    }

    pub(crate) const fn from_toggle_value(value: ToggleValue) -> Self {
        match value {
            ToggleValue::Off => Self::Unchecked,
            ToggleValue::On => Self::Checked,
            ToggleValue::Mixed => Self::Indeterminate,
        }
    }
}

impl From<bool> for CheckedState {
    fn from(checked: bool) -> Self {
        if checked {
            Self::Checked
        } else {
            Self::Unchecked
        }
    }
}

/// 复选框的值来源：非受控初值、受控布尔读源或受控三态读源。
#[derive(Clone, Debug)]
pub struct CheckboxValue(CheckboxSource);

#[derive(Clone, Debug)]
enum CheckboxSource {
    Uncontrolled(CheckedState),
    ControlledBool {
        checked: Read<bool>,
        indeterminate: Option<Read<bool>>,
    },
    ControlledState(Read<CheckedState>),
}

impl Default for CheckboxValue {
    fn default() -> Self {
        Self(CheckboxSource::Uncontrolled(CheckedState::Unchecked))
    }
}

impl CheckboxValue {
    /// 非受控的部分选中初值。
    pub const fn indeterminate() -> Self {
        Self(CheckboxSource::Uncontrolled(CheckedState::Indeterminate))
    }

    /// 受控布尔读源（不含部分选中）。
    pub fn controlled(checked: impl Into<Read<bool>>) -> Self {
        Self(CheckboxSource::ControlledBool {
            checked: checked.into(),
            indeterminate: None,
        })
    }

    /// 受控布尔读源与独立部分选中读源。
    pub fn controlled_indeterminate(
        checked: impl Into<Read<bool>>,
        indeterminate: impl Into<Read<bool>>,
    ) -> Self {
        Self(CheckboxSource::ControlledBool {
            checked: checked.into(),
            indeterminate: Some(indeterminate.into()),
        })
    }

    /// 受控三态读源。
    pub fn controlled_state(state: impl Into<Read<CheckedState>>) -> Self {
        Self(CheckboxSource::ControlledState(state.into()))
    }

    fn is_controlled(&self) -> bool {
        !matches!(self.0, CheckboxSource::Uncontrolled(_))
    }

    fn read_once(&self) -> CheckedState {
        match &self.0 {
            CheckboxSource::Uncontrolled(state) => *state,
            CheckboxSource::ControlledBool {
                checked,
                indeterminate,
            } => {
                if indeterminate
                    .as_ref()
                    .and_then(|r| r.clone().read_once().ok())
                    .unwrap_or(false)
                {
                    CheckedState::Indeterminate
                } else {
                    CheckedState::from(checked.clone().read_once().unwrap_or(false))
                }
            }
            CheckboxSource::ControlledState(state) => {
                state.clone().read_once().unwrap_or(CheckedState::Unchecked)
            }
        }
    }

    fn read_tracked(&self) -> CheckedState {
        match &self.0 {
            CheckboxSource::Uncontrolled(state) => *state,
            CheckboxSource::ControlledBool {
                checked,
                indeterminate,
            } => {
                if indeterminate
                    .as_ref()
                    .and_then(|r| r.clone().read_tracked().ok())
                    .unwrap_or(false)
                {
                    CheckedState::Indeterminate
                } else {
                    CheckedState::from(checked.clone().read_tracked().unwrap_or(false))
                }
            }
            CheckboxSource::ControlledState(state) => state
                .clone()
                .read_tracked()
                .unwrap_or(CheckedState::Unchecked),
        }
    }
}

impl From<bool> for CheckboxValue {
    fn from(checked: bool) -> Self {
        Self(CheckboxSource::Uncontrolled(CheckedState::from(checked)))
    }
}

impl From<Once<bool>> for CheckboxValue {
    fn from(checked: Once<bool>) -> Self {
        Self::from(checked.into_inner())
    }
}

impl From<CheckedState> for CheckboxValue {
    fn from(state: CheckedState) -> Self {
        Self(CheckboxSource::Uncontrolled(state))
    }
}

impl From<Once<CheckedState>> for CheckboxValue {
    fn from(state: Once<CheckedState>) -> Self {
        Self::from(state.into_inner())
    }
}

impl From<Signal<bool>> for CheckboxValue {
    fn from(signal: Signal<bool>) -> Self {
        Self::controlled(Read::from(signal))
    }
}

impl From<Memo<bool>> for CheckboxValue {
    fn from(memo: Memo<bool>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<bool>> for CheckboxValue {
    fn from(read: Read<bool>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

impl From<Signal<CheckedState>> for CheckboxValue {
    fn from(signal: Signal<CheckedState>) -> Self {
        Self::controlled_state(Read::from(signal))
    }
}

impl From<Memo<CheckedState>> for CheckboxValue {
    fn from(memo: Memo<CheckedState>) -> Self {
        Self::controlled_state(Read::from(memo))
    }
}

impl From<Read<CheckedState>> for CheckboxValue {
    fn from(read: Read<CheckedState>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled_state(other),
        }
    }
}

/// 复选框命令式控制器（镜像 `@ui-sdk` `createCheckboxController()`）。
///
/// 内部仅持有弱引用；复选框卸载后各方法安全返回 `false` / `None` / `Err(Unbound)`，
/// 不会延长组件生命周期。
#[derive(Clone, Default)]
pub struct CheckboxController {
    inner: ControllerSlot<CheckboxCore>,
}

impl fmt::Debug for CheckboxController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheckboxController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl CheckboxController {
    /// 创建尚未绑定的控制器；传给 [`Checkbox`] 的 `controller` 属性完成挂载。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的复选框实例。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前三态勾选值；未绑定时返回 `None`。
    pub fn checked(&self) -> Option<CheckedState> {
        let core = self.inner.get()?;
        Some(core.current_state())
    }

    /// 切换复选框状态（`Indeterminate` 变为 `Checked`）；被禁用、只读或取消时返回 `false`。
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

    /// 命令式请求设置目标勾选态；被禁用、只读或取消时返回 `false`。
    pub fn set_checked(&self, target: CheckedState) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.activate(
            Some(target.to_toggle_value()),
            Some(ChangeReason::Imperative),
            Some(ChangeSource::Programmatic),
        )
    }

    /// 将焦点移动到复选框根元素。
    pub fn focus(&self) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.root.focus()
    }

    fn attach(&self, core: &Rc<CheckboxCore>) -> u64 {
        self.inner.attach(core)
    }

    fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

/// 显式类型化复选框上下文（ADR-0066）：在 [`Checkbox`] 与 [`CheckboxIndicator`] 之间
/// 共享同一份响应式状态机与三态语义，无任何隐式线程上下文；`Copy` 句柄随 owner 自动释放。
#[derive(Clone, Copy)]
pub struct CheckboxContext {
    slot: ContextSlot<CheckboxCore>,
}

impl fmt::Debug for CheckboxContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheckboxContext")
            .field("checked", &self.slot.get().map(|c| c.current_state()))
            .finish()
    }
}

struct CheckboxMutable {
    observed_controlled: ToggleValue,
}

struct CheckboxCore {
    behavior: ToggleBehavior<()>,
    state: Signal<ToggleState<()>>,
    state_read: Read<CheckedState>,
    source: CheckboxValue,
    disabled: BoolProp,
    disabled_read: Read<bool>,
    read_only: BoolProp,
    read_only_read: Read<bool>,
    required: BoolProp,
    on_checked_change: Option<BoolChange>,
    root: ElementRef,
    mutable: RefCell<CheckboxMutable>,
}

impl CheckboxCore {
    fn new(
        checked: CheckboxValue,
        disabled: BoolProp,
        read_only: BoolProp,
        required: BoolProp,
        on_checked_change: Option<BoolChange>,
    ) -> Self {
        let controlled = checked.is_controlled();
        let initial_toggle = checked.read_once().to_toggle_value();
        let behavior = ToggleBehavior::with_value(
            ToggleConfig::checkbox()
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
        let state_read = if controlled {
            let source = checked.clone();
            Read::from(memo(move || source.read_tracked()))
        } else {
            Read::from(memo(move || {
                state.try_get().map_or(CheckedState::Unchecked, |s| {
                    CheckedState::from_toggle_value(s.value())
                })
            }))
        };
        let disabled_read = disabled.as_fail_closed_read();
        let read_only_read = read_only.as_fail_closed_read();
        Self {
            behavior,
            state,
            state_read,
            source: checked,
            disabled,
            disabled_read,
            read_only,
            read_only_read,
            required,
            on_checked_change,
            root: element_ref(),
            mutable: RefCell::new(CheckboxMutable {
                observed_controlled: initial_toggle,
            }),
        }
    }

    fn current_state(&self) -> CheckedState {
        if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.state
                .try_get_once()
                .map_or(CheckedState::Unchecked, |s| {
                    CheckedState::from_toggle_value(s.value())
                })
        }
    }

    fn state_read(&self) -> Read<CheckedState> {
        self.state_read.clone()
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
            let external = self.source.read_once().to_toggle_value();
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
        requested: Option<ToggleValue>,
        override_reason: Option<ChangeReason>,
        source: Option<ChangeSource>,
    ) -> bool {
        let Ok(raw_state) = self.state.try_get_once() else {
            return false;
        };
        let current = self.sync_state(raw_state);
        let event = requested.map_or(ToggleEvent::Activate, ToggleEvent::Request);
        let (next, commands, _) = self.behavior.transition(&current, event).into_parts();
        let Some(next) = next else {
            return false;
        };
        let target_value = if self.source.is_controlled() {
            next.pending()
        } else {
            Some(next.value())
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
        // 先完成内部借用释放再调用外部回调；重入借用冲突或显式取消均中止提交（fail-closed）。
        if let Some(handler) = &self.on_checked_change
            && !handler.emit(target_value.is_on(), details.clone())
        {
            return false;
        }
        if details.is_canceled() {
            return false;
        }
        self.state.set(next);
        if self.source.is_controlled() {
            // 若父级已在回调中同步回写外部值，立即对齐观察缓存。
            let external = self.source.read_once().to_toggle_value();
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

impl CheckboxContext {
    /// 以勾选值构造显式复选框上下文（需配置禁用、只读或回调时使用 [`Self::with_options`]）。
    ///
    /// 须在组件 setup 期调用（依赖 `signal` 绑定到当前 owner）。
    pub fn new(checked: impl Into<CheckboxValue>) -> Self {
        Self {
            slot: ContextSlot::new(CheckboxCore::new(
                checked.into(),
                BoolProp::default(),
                BoolProp::default(),
                BoolProp::default(),
                None,
            )),
        }
    }

    /// 以完整参数构造显式复选框上下文。
    pub fn with_options(
        checked: impl Into<CheckboxValue>,
        disabled: impl Into<BoolProp>,
        read_only: impl Into<BoolProp>,
        required: impl Into<BoolProp>,
        on_checked_change: Option<BoolChange>,
    ) -> Self {
        Self {
            slot: ContextSlot::new(CheckboxCore::new(
                checked.into(),
                disabled.into(),
                read_only.into(),
                required.into(),
                on_checked_change,
            )),
        }
    }

    /// 响应式读取当前三态勾选值。
    pub fn state(&self) -> Read<CheckedState> {
        self.slot
            .get()
            .map_or(Read::Static(CheckedState::Unchecked), |c| c.state_read())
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

    fn apply_indicator_attrs(&self, core: &CheckboxCore, part: PartContext) -> PartContext {
        let state_r = core.state_read();
        let checked_r = {
            let s = state_r.clone();
            Read::from(memo(move || {
                s.clone().read_tracked().is_ok_and(CheckedState::is_checked)
            }))
        };
        let unchecked_r = {
            let s = state_r.clone();
            Read::from(memo(move || {
                s.clone()
                    .read_tracked()
                    .is_ok_and(CheckedState::is_unchecked)
            }))
        };
        let indet_r = Read::from(memo(move || {
            state_r
                .clone()
                .read_tracked()
                .is_ok_and(CheckedState::is_indeterminate)
        }));
        let mut p = part
            .attr(attr("data-checked", checked_r))
            .attr(attr("data-unchecked", unchecked_r))
            .attr(attr("data-indeterminate", indet_r));
        if !core.disabled.is_static_false() {
            p = p.attr(attr("data-disabled", core.disabled_read.clone()));
        }
        if !core.read_only.is_static_false() {
            p = p.attr(attr("data-readonly", core.read_only_read.clone()));
        }
        if !core.required.is_static_false() {
            p = p.attr(attr("data-required", core.required.as_read()));
        }
        p
    }
}

/// 纯无样式复选框根原语（`role="checkbox"`、三态语义、Space 切换与 UIA `TogglePattern`）。
///
/// 既可直接传入 `checked`/`disabled`/`read_only`/`required`/`on_checked_change` 独立使用，
/// 也可传入提前创建的显式 `context` 以与子级 [`CheckboxIndicator`] 共享同一份状态机。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Checkbox(
    #[optional] context: Option<CheckboxContext>,
    #[optional] checked: Option<CheckboxValue>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] on_checked_change: Option<BoolChange>,
    #[optional] controller: Option<CheckboxController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = match context {
        Some(ctx) => ctx,
        None => CheckboxContext::with_options(
            checked.unwrap_or_default(),
            disabled,
            read_only,
            required,
            on_checked_change,
        ),
    };
    let core = ctx.slot.get().ok_or(MountError::Component("Checkbox"))?;
    if let Some(ctrl) = controller {
        let token = ctrl.attach(&core);
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || ctrl.detach(token))?;
    }

    let state_read = core.state_read();
    let checked_read = {
        let s = state_read.clone();
        Read::from(memo(move || {
            s.clone().read_tracked().is_ok_and(CheckedState::is_checked)
        }))
    };
    let indet_read = {
        let s = state_read;
        Read::from(memo(move || {
            s.clone()
                .read_tracked()
                .is_ok_and(CheckedState::is_indeterminate)
        }))
    };

    let click_core = Rc::clone(&core);
    let key_core = Rc::clone(&core);
    let change_core = Rc::clone(&core);

    let mut part = PartContext::new()
        .bind(core.root)
        .attr(semantic_role(Role::Checkbox))
        .attr(keyed_attr("checked", AttrKey::Checked, checked_read))
        .attr(semantic_state(AttrKey::Indeterminate, indet_read))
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
                    // 复选框切换，仅阻止默认点击激活，保留外层表单或对话框对 Enter 的冒泡处理。
                    event.prevent_default();
                }
                _ => {}
            }
        }))
        .attr(on_change(move |event: &mut ChangeEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), None);
            change_core.activate(
                Some(ToggleValue::from_checked(event.proposed())),
                None,
                Some(source),
            );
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

/// 纯无样式复选框指示器部件（对齐 `@ui-sdk/core/checkbox` 的 `indicator` slot）。
///
/// 始终保持挂载以保证自定义 `FnOnce` `PartRenderer` 在任意次切换间零重消费：
/// 默认（`keep_mounted = false`）在未选中态通过 `aria-hidden` 与结构隐藏脱离布局与辅助功能树；
/// 设 `keep_mounted = true` 时不施加隐藏，保留节点并同步 `data-checked` / `data-unchecked` /
/// `data-indeterminate` 供动效过渡。
#[component(root = ::zenui_runtime)]
pub fn CheckboxIndicator(
    context: CheckboxContext,
    #[optional] keep_mounted: bool,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("CheckboxIndicator"))?;
    let state_read = core.state_read();
    let mut part = context.apply_indicator_attrs(
        &core,
        PartContext::new().attr(semantic_role(Role::Presentation)),
    );
    if !keep_mounted {
        let hidden_read = Read::from(memo(move || {
            !state_read
                .clone()
                .read_tracked()
                .is_ok_and(CheckedState::shows_indicator)
        }));
        part = part
            .attr(semantic_state(AttrKey::AriaHidden, hidden_read.clone()))
            .attr(attr("data-hidden", hidden_read))
            .sheet(crate::ui_recipe!("data-hidden:hidden"));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

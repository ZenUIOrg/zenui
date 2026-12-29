//! 无样式文本输入原语（对齐 `@ui-sdk/core/input`）：提供 [`Input`]、[`InputValue`]、
//! [`InputController`]、[`InputSubmit`] 与 [`TextareaSubmitShortcut`]，零内建视觉样式。
//!
//! 职责边界：
//! - **零视觉样式**：不携带边框、内边距、背景或焦点环配方；皮肤由调用方或
//!   `zenui::shadcn::Input` / `zenui::shadcn::Textarea` / `InputGroupInput` 经 `render` /
//!   `PartContext` / `class` 叠加；
//! - **单引擎编辑契约**：始终在 `<text-input>` 上挂载 `on:input`，非受控与受控 `Signal`
//!   直接绑定信号避免触发 `MemoValueBinding` 诊断，受控只读 `Read`/`Memo` 经由局部镜像信号
//!   与 `cx.observe_open` 无诊断同步；
//! - **可取消编辑与诚实来源**：`on_value_change` 携带 [`ChangeDetails`]（`InputChange` /
//!   `Imperative`）与真实输入来源；非受控模式下调用 `details.cancel()` 写回原值触发同 turn
//!   结算还原；受控模式不改写父级信号权威；
//! - **单行与多行统一**：通过 `multiline`、`rows`、`password`、`max_length` 与
//!   `submit_shortcut` 在同一原语上覆盖单行输入、密码输入与多行文本域。

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
use zenui_macro::{component, view};
use zenui_runtime::{
    ElementRef, ElementRefError, InputEvent, Key, KeyEvent, Memo, MountError, Once, Read, Signal,
    element_ref, memo, mount_cx, signal,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::AttrKey;
use zenui_view::{
    PartContext, PartRenderer, keyed_attr, on_input as on_input_attr, on_keydown, semantic_state,
};

use crate::control::{BoolProp, ControllerSlot, StringChange};

/// 文本输入的值来源：非受控初值、受控 [`Signal`] 或受控只读 [`Read`]/[`Memo`]。
#[derive(Clone, Debug)]
pub struct InputValue(InputValueSource);

#[derive(Clone, Debug)]
enum InputValueSource {
    Uncontrolled(String),
    ControlledSignal(Signal<String>),
    ControlledRead(Read<String>),
}

impl Default for InputValue {
    fn default() -> Self {
        Self(InputValueSource::Uncontrolled(String::new()))
    }
}

impl InputValue {
    /// 构造受控 [`Signal`] 值来源（直接绑定 `<text-input>`，零镜像开销）。
    pub const fn controlled_signal(signal: Signal<String>) -> Self {
        Self(InputValueSource::ControlledSignal(signal))
    }

    /// 构造受控只读值来源（支持 [`Read`] 与 [`Memo`]）。
    pub fn controlled(value: impl Into<Read<String>>) -> Self {
        Self(InputValueSource::ControlledRead(value.into()))
    }

    fn is_controlled(&self) -> bool {
        !matches!(self.0, InputValueSource::Uncontrolled(_))
    }

    fn read_once(&self) -> String {
        match &self.0 {
            InputValueSource::Uncontrolled(v) => v.clone(),
            InputValueSource::ControlledSignal(sig) => sig.try_get_once().unwrap_or_default(),
            InputValueSource::ControlledRead(read) => read.clone().read_once().unwrap_or_default(),
        }
    }
}

impl From<&str> for InputValue {
    fn from(value: &str) -> Self {
        Self(InputValueSource::Uncontrolled(value.to_owned()))
    }
}

impl From<String> for InputValue {
    fn from(value: String) -> Self {
        Self(InputValueSource::Uncontrolled(value))
    }
}

impl From<Once<String>> for InputValue {
    fn from(value: Once<String>) -> Self {
        Self(InputValueSource::Uncontrolled(value.into_inner()))
    }
}

impl From<Signal<String>> for InputValue {
    fn from(signal: Signal<String>) -> Self {
        Self::controlled_signal(signal)
    }
}

impl From<Memo<String>> for InputValue {
    fn from(memo: Memo<String>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<String>> for InputValue {
    fn from(read: Read<String>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

/// 文本提交回调：单行按下 `Enter` 或多行命中 [`TextareaSubmitShortcut`] 时触发。
#[derive(Clone)]
pub struct InputSubmit(Rc<RefCell<dyn FnMut(String, ChangeDetails)>>);

impl InputSubmit {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(String, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[must_use]
    fn emit(&self, value: String, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(value, details);
            true
        } else {
            false
        }
    }
}

impl<F: FnMut(String, ChangeDetails) + 'static> From<F> for InputSubmit {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for InputSubmit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InputSubmit")
    }
}

/// 多行文本域（`multiline = true`）触发 `on_submit` 的快捷键策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextareaSubmitShortcut {
    /// 不启用提交快捷键，`Enter` 始终插入换行（默认）。
    #[default]
    None,
    /// `Ctrl+Enter` 或 `Cmd+Enter` 触发提交，普通 `Enter` 插入换行。
    ModEnter,
    /// 普通 `Enter` 触发提交，`Shift+Enter` 插入换行。
    EnterWithoutShift,
}

/// 文本输入命令式控制器（镜像 `@ui-sdk` 控制器契约）。
///
/// 仅持有弱引用；未挂载或已卸载时调用安全返回 `false` / `None` / `Err(Unbound)`。
#[derive(Clone, Default)]
pub struct InputController {
    inner: ControllerSlot<InputCore>,
}

impl fmt::Debug for InputController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InputController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl InputController {
    /// 创建尚未绑定的输入控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的输入实例。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前文本值；未绑定时返回 `None`。
    pub fn value(&self) -> Option<String> {
        let core = self.inner.get()?;
        Some(core.current_value())
    }

    /// 命令式设置文本值；禁用、只读、等值或被回调取消时返回 `false`。
    pub fn set_value(&self, value: impl Into<String>) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.set_imperative(value.into())
    }

    /// 命令式清空文本值；禁用、只读、本已为空或被回调取消时返回 `false`。
    pub fn clear(&self) -> bool {
        self.set_value(String::new())
    }

    /// 将焦点移动到该文本输入框。
    pub fn focus(&self) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.element.focus()
    }

    /// 将焦点移出该文本输入框。
    pub fn blur(&self) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.element.blur()
    }

    fn attach(&self, core: &Rc<InputCore>) -> u64 {
        self.inner.attach(core)
    }

    fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

struct InputCore {
    element: ElementRef,
    source: InputValue,
    bound_signal: Signal<String>,
    disabled: BoolProp,
    read_only: BoolProp,
    on_value_change: Option<StringChange>,
    on_submit: Option<InputSubmit>,
}

impl InputCore {
    fn current_value(&self) -> String {
        if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.bound_signal.try_get_once().unwrap_or_default()
        }
    }

    fn handle_input(&self, event: &mut InputEvent) {
        if self.disabled.read_once_or(true) || self.read_only.read_once_or(true) {
            return;
        }
        let next = event.value().to_owned();
        let prev = self.current_value();
        let source = ChangeSource::of_input(event.source(), None);
        let details = ChangeDetails::new(
            ChangeReason::InputChange,
            resolve_source(ChangeReason::InputChange, Some(source), None),
        );
        let canceled = if let Some(handler) = &self.on_value_change {
            let emitted = handler.emit(next.clone(), details.clone());
            !emitted || details.is_canceled()
        } else {
            false
        };
        match &self.source.0 {
            InputValueSource::Uncontrolled(_) => {
                if canceled {
                    // 写回原值以推进信号尝试代数，让运行时在同 turn 结算时将本地编辑器还原为原文本。
                    self.bound_signal.set(prev);
                } else {
                    self.bound_signal.set(next);
                }
            }
            InputValueSource::ControlledSignal(_) => {
                // 受控 Signal 权威归属父级，组件不主动覆盖父级信号。
            }
            InputValueSource::ControlledRead(read) => {
                let latest = read.clone().read_once().unwrap_or(prev.clone());
                if canceled || latest != prev {
                    self.bound_signal.set(latest);
                }
            }
        }
    }

    fn set_imperative(&self, next: String) -> bool {
        if self.disabled.read_once_or(true) || self.read_only.read_once_or(true) {
            return false;
        }
        if self.current_value() == next {
            return false;
        }
        let details = ChangeDetails::new(
            ChangeReason::Imperative,
            resolve_source(
                ChangeReason::Imperative,
                Some(ChangeSource::Programmatic),
                None,
            ),
        );
        if let Some(handler) = &self.on_value_change
            && !handler.emit(next.clone(), details.clone())
        {
            return false;
        }
        if details.is_canceled() {
            return false;
        }
        if !self.source.is_controlled() {
            self.bound_signal.set(next);
        }
        true
    }

    fn handle_submit_key(
        &self,
        event: &mut KeyEvent,
        multiline: bool,
        shortcut: TextareaSubmitShortcut,
    ) {
        let Some(handler) = &self.on_submit else {
            return;
        };
        if event.key() != Key::Enter || self.disabled.read_once_or(true) {
            return;
        }
        let mods = event.modifiers();
        let triggered = if !multiline {
            !mods.control() && !mods.alt() && !mods.meta() && !mods.shift()
        } else {
            match shortcut {
                TextareaSubmitShortcut::None => false,
                TextareaSubmitShortcut::ModEnter => {
                    (mods.control() || mods.meta()) && !mods.alt() && !mods.shift()
                }
                TextareaSubmitShortcut::EnterWithoutShift => {
                    !mods.control() && !mods.alt() && !mods.meta() && !mods.shift()
                }
            }
        };
        if !triggered {
            return;
        }
        event.consume();
        if event.repeat() {
            return;
        }
        let value = self.current_value();
        let reason = ChangeReason::InputCommit;
        let details = ChangeDetails::new(
            reason,
            resolve_source(reason, Some(ChangeSource::Keyboard), None),
        );
        let _ = handler.emit(value, details);
    }
}

/// 纯无样式文本输入原语（单行、密码与多行共用 `<text-input>` 叶子）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Input(
    #[optional] value: InputValue,
    #[optional] placeholder: Option<Read<String>>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] invalid: BoolProp,
    #[optional] password: BoolProp,
    #[optional] multiline: bool,
    #[optional] rows: Option<u16>,
    #[optional] max_length: Option<usize>,
    #[optional] submit_shortcut: TextareaSubmitShortcut,
    #[optional] on_value_change: Option<StringChange>,
    #[optional] on_submit: Option<InputSubmit>,
    #[optional] controller: Option<InputController>,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    if rows == Some(0) {
        return Err(MountError::Component("Input"));
    }

    let bound_signal = match &value.0 {
        InputValueSource::Uncontrolled(initial) => signal(initial.clone()),
        InputValueSource::ControlledSignal(sig) => *sig,
        InputValueSource::ControlledRead(read) => {
            let initial = read.clone().read_once().unwrap_or_default();
            let mirror = signal(initial);
            // 通过奇偶翻转 memo 驱动 `observe_open`，零 `MemoValueBinding` 诊断且无端点去重吞更新。
            let source_read = read.clone();
            let parity = Rc::new(Cell::new(false));
            let parity_for_memo = Rc::clone(&parity);
            let tick = memo(move || {
                let _ = source_read.clone().read_tracked();
                let next = !parity_for_memo.get();
                parity_for_memo.set(next);
                next
            });
            let cx = mount_cx()?;
            let sync_read = read.clone();
            let _obs = cx.observe_open(Read::from(tick), move |_| {
                if let Ok(latest) = sync_read.clone().read_once() {
                    mirror.set(latest);
                }
            })?;
            mirror
        }
    };

    let disabled_read = disabled.as_fail_closed_read();
    let read_only_read = read_only.as_fail_closed_read();
    let el_ref = element_ref();
    let has_submit = on_submit.is_some();
    let core = Rc::new(InputCore {
        element: el_ref,
        source: value,
        bound_signal,
        disabled: disabled.clone(),
        read_only: read_only.clone(),
        on_value_change,
        on_submit,
    });

    if let Some(ctrl) = controller {
        let mut cx = mount_cx()?;
        let token = ctrl.attach(&core);
        cx.on_cleanup(move || ctrl.detach(token))?;
    }

    let input_core = Rc::clone(&core);
    let mut part = PartContext::new()
        .bind(el_ref)
        .attr(keyed_attr(
            "value",
            AttrKey::Value,
            Read::<String>::from(bound_signal),
        ))
        .attr(on_input_attr(move |event: &mut InputEvent| {
            input_core.handle_input(event);
        }));

    if let Some(placeholder) = placeholder {
        part = part.attr(keyed_attr("placeholder", AttrKey::Placeholder, placeholder));
    }
    if let Some(max_len) = max_length {
        part = part.attr(keyed_attr("max-length", AttrKey::MaxLength, max_len));
    }
    if !password.is_static_false() {
        part = part.attr(keyed_attr(
            "password",
            AttrKey::Password,
            password.as_fail_closed_read(),
        ));
    }
    if multiline {
        part = part.attr(keyed_attr(
            "multiline",
            AttrKey::Multiline,
            Read::<bool>::Static(true),
        ));
        if let Some(rows) = rows {
            part = part.attr(keyed_attr("rows", AttrKey::Rows, usize::from(rows)));
        }
    }
    if !disabled.is_static_false() {
        part = part.attr(keyed_attr("disabled", AttrKey::Disabled, disabled_read));
    }
    if !read_only.is_static_false() {
        part = part.attr(semantic_state(AttrKey::ReadOnly, read_only_read));
    }
    if !required.is_static_false() {
        part = part.attr(semantic_state(AttrKey::Required, required.as_read()));
    }
    if !invalid.is_static_false() {
        part = part.attr(semantic_state(AttrKey::Invalid, invalid.as_read()));
    }
    if has_submit {
        let key_core = Rc::clone(&core);
        part = part.attr(on_keydown(move |event: &mut KeyEvent| {
            key_core.handle_submit_key(event, multiline, submit_shortcut);
        }));
    }

    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <text-input part={part} /> }
}

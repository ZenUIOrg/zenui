//! 独立 `Toggle` 值来源、核心状态机、命令式控制器与未迁移工具栏桥接。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
#[cfg(feature = "toolbar")]
use zenui_runtime::{ChangeEvent, ClickEvent, KeyEvent, signal};
use zenui_runtime::{ElementRef, ElementRefError, Memo, Once, Read, Signal, memo};
#[cfg(feature = "toolbar")]
use zenui_style::vocabulary::AttrKey;
#[cfg(feature = "toolbar")]
use zenui_view::{element_with_ref, keyed_attr, on_change, on_click, on_keydown, semantic_state};

use crate::control::{BoolChange, BoolProp, ControllerSlot};

/// 独立 [`super::Toggle`] 的按下值来源：非受控初值或受控布尔读源。
#[derive(Clone, Debug)]
pub struct ToggleValue(ToggleValueSource);

#[derive(Clone, Debug)]
enum ToggleValueSource {
    Uncontrolled(bool),
    Controlled(Read<bool>),
}

impl Default for ToggleValue {
    fn default() -> Self {
        Self(ToggleValueSource::Uncontrolled(false))
    }
}

impl ToggleValue {
    /// 构造受控布尔读源。
    pub fn controlled(pressed: impl Into<Read<bool>>) -> Self {
        Self(ToggleValueSource::Controlled(pressed.into()))
    }

    pub(super) fn is_controlled(&self) -> bool {
        matches!(self.0, ToggleValueSource::Controlled(_))
    }

    pub(super) fn read_once(&self) -> bool {
        match &self.0 {
            ToggleValueSource::Uncontrolled(v) => *v,
            ToggleValueSource::Controlled(r) => r.read_once().unwrap_or(false),
        }
    }

    pub(super) fn read_tracked(&self) -> bool {
        match &self.0 {
            ToggleValueSource::Uncontrolled(v) => *v,
            ToggleValueSource::Controlled(r) => r.read_tracked().unwrap_or(false),
        }
    }
}

impl From<bool> for ToggleValue {
    fn from(value: bool) -> Self {
        Self(ToggleValueSource::Uncontrolled(value))
    }
}

impl From<Once<bool>> for ToggleValue {
    fn from(value: Once<bool>) -> Self {
        Self::from(value.into_inner())
    }
}

impl From<Signal<bool>> for ToggleValue {
    fn from(signal: Signal<bool>) -> Self {
        Self::controlled(Read::from(signal))
    }
}

impl From<Memo<bool>> for ToggleValue {
    fn from(memo: Memo<bool>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<bool>> for ToggleValue {
    fn from(read: Read<bool>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

/// 独立 [`super::Toggle`] 命令式控制器（镜像 `@ui-sdk` `createToggleController()`）。
#[derive(Clone, Default)]
pub struct ToggleController {
    inner: ControllerSlot<StandaloneToggleCore>,
}

impl fmt::Debug for ToggleController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToggleController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl ToggleController {
    /// 创建尚未绑定的切换按钮控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的切换按钮。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前按下态。
    pub fn is_pressed(&self) -> Option<bool> {
        Some(self.inner.get()?.current_pressed())
    }

    /// 命令式设置目标按下态；禁用或回调取消时返回 `false`。
    pub fn set_pressed(&self, pressed: bool) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.apply_pressed(
            pressed,
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
        )
    }

    /// 切换当前按下态。
    pub fn toggle(&self) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        let next = !core.current_pressed();
        core.apply_pressed(
            next,
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
        )
    }

    /// 将焦点移动到按钮元素。
    pub fn focus(&self) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.root.focus()
    }

    pub(super) fn attach(&self, core: &Rc<StandaloneToggleCore>) -> u64 {
        self.inner.attach(core)
    }

    pub(super) fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

pub(super) struct StandaloneToggleCore {
    pub(super) source: ToggleValue,
    pub(super) local: Signal<bool>,
    pub(super) disabled: BoolProp,
    pub(super) on_pressed_change: Option<BoolChange>,
    pub(super) root: ElementRef,
}

impl StandaloneToggleCore {
    pub(super) fn current_pressed(&self) -> bool {
        if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.local.try_get_once().unwrap_or(false)
        }
    }

    pub(super) fn pressed_read(&self) -> Read<bool> {
        if self.source.is_controlled() {
            let source = self.source.clone();
            Read::from(memo(move || source.read_tracked()))
        } else {
            Read::from(self.local)
        }
    }

    pub(super) fn apply_pressed(
        &self,
        next: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if self.disabled.read_once_or(true) {
            return false;
        }
        if self.current_pressed() == next {
            return false;
        }
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        if let Some(handler) = &self.on_pressed_change
            && !handler.emit(next, details.clone())
        {
            return false;
        }
        if details.is_canceled() {
            return false;
        }
        if !self.source.is_controlled() {
            self.local.set(next);
        }
        true
    }
}

/// 供未迁移的 `ToolbarToggleButton` 使用的极简无外部依赖构造辅助（不暴露任何旧版公开 API）。
#[cfg(feature = "toolbar")]
#[allow(
    clippy::too_many_arguments,
    reason = "internal bridge for unmigrated toolbar until toolbar migrates"
)]
pub(crate) fn toolbar_toggle_element(
    target: ElementRef,
    label: String,
    pressed: ToggleValue,
    on_change_cb: BoolChange,
    disabled: bool,
    extra_attrs: Vec<zenui_view::Attr>,
    key_hook: Option<crate::action::ActionKeyHook>,
    recipes: impl crate::IntoUiRecipes,
    children: Vec<zenui_view::PlanNode>,
) -> zenui_view::PlanNode {
    let initial = pressed.read_once();
    let core = Rc::new(StandaloneToggleCore {
        source: pressed,
        local: signal(initial),
        disabled: BoolProp::from(disabled),
        on_pressed_change: Some(on_change_cb),
        root: target,
    });
    let pressed_read = core.pressed_read();
    let click_core = Rc::clone(&core);
    let change_core = Rc::clone(&core);

    let mut attrs = vec![
        keyed_attr("type", AttrKey::Type, "button"),
        zenui_view::semantic_label(Read::Static(label)),
        semantic_state(AttrKey::Pressed, pressed_read),
        keyed_attr("disabled", AttrKey::Disabled, Read::Static(disabled)),
        on_click(move |event: &mut ClickEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            let next = !click_core.current_pressed();
            click_core.apply_pressed(next, ChangeReason::Press, Some(source));
        }),
        on_change(move |event: &mut ChangeEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), None);
            change_core.apply_pressed(event.proposed(), ChangeReason::Press, Some(source));
        }),
    ];
    if let Some(hook) = key_hook {
        attrs.push(on_keydown(move |event: &mut KeyEvent| {
            if let Ok(mut f) = hook.try_borrow_mut()
                && f(event)
            {
                event.consume();
            }
        }));
    }
    attrs.extend(extra_attrs);
    recipes.apply_recipes(element_with_ref("button", target, attrs, children))
}

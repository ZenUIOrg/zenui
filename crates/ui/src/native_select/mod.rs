//! 无样式部件化 `NativeSelect` 原语：提供 [`NativeSelect`]、[`NativeSelectOption`]、
//! [`NativeSelectOptGroup`]、显式 [`NativeSelectContext`]、[`NativeSelectContextBuilder`]、
//! [`NativeSelectController`]、[`NativeSelectValue`]、[`NativeSelectOpen`] 与
//! [`NativeSelectOpenChange`]，零内建视觉样式。
//!
//! 职责边界：
//! - **APG Select-Only Combobox 与 Windows UIA 契约**：触发器发布 `role="combobox"`、
//!   `expanded`、`has-popup="listbox"`、`controls`、`value` 与 Tab stop；弹层经
//!   [`AnchoredSurface`] 锚定并发布 `role="listbox"`，选项发布 `role="option"` 与
//!   `selected`（驱动 Windows UIA `ComboBox`/`ExpandCollapse`/`Value`/`Selection`/`SelectionItem`）；
//! - **键盘、指针与首字键入**：关闭态 `Click`/`Space`/`Enter`/`ArrowDown`/`ArrowUp` 打开弹层并把
//!   焦点移至当前选中或首/末启用选项，关闭态直接键入字符按 `Typeahead` 切换选中项；打开态
//!   方向键/`Home`/`End`/首字键入在启用选项间移动焦点，`Enter`/`Space`/`Click`/UIA `Select`
//!   选中并关闭回焦，`Escape` 取消关闭并经 `PopupStack` (`FocusRestore::Trigger`) 还原焦点；
//! - **零视觉样式与文档序同步**：借助 `RosterSyncSlot` 与 `ElementRef::compare_document_order`
//!   保持动态选项严格按文档序排列，不携带任何颜色、边框或圆角配方，由 `zenui::shadcn::NativeSelect`
//!   或调用方经 `render`/`trigger_render`/`popup_render`/`PartContext` 装配视觉皮肤。

mod core;

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui_behavior::popup::PopupEvent;
use zenui_core::model::{FilterId, RowId, RowSet, StoreError};
use zenui_macro::{component, view};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, ElementRefError, KeyEvent, Memo, MountError, Once, Read,
    Signal, element_ref, memo, mount_cx, once,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, CollisionPolicy, PlacementAlign, PlacementSide, Role};
use zenui_view::{
    Children, ChildrenFactory, ComponentPlan, ErasedRowView, ForDriver, PartContext, PartRenderer,
    PlanNode, StoreCommitHook, StoreReader, WindowClosedEvent, WindowHiddenEvent, attr, keyed_attr,
    on_change, on_click, on_keydown, on_window_closed, on_window_hidden, semantic_label,
    semantic_relation, semantic_role, semantic_state, semantic_text,
};

use self::core::{NativeSelectCore, NativeSelectRosterSyncSource};
use crate::control::{BoolProp, ContextSlot, ControllerSlot, DirectionProp, StringChange};
use crate::overlay_shell::AnchoredSurface;

/// `NativeSelect` 的值来源：非受控初值或受控字符串读源。
#[derive(Clone, Debug)]
pub struct NativeSelectValue(NativeSelectValueSource);

#[derive(Clone, Debug)]
enum NativeSelectValueSource {
    Uncontrolled(Option<String>),
    Controlled(Read<Option<String>>),
    ControlledRequired(Read<String>),
}

impl Default for NativeSelectValue {
    fn default() -> Self {
        Self(NativeSelectValueSource::Uncontrolled(None))
    }
}

impl NativeSelectValue {
    /// 受控可选值读源（`None` 表示未选中）。
    pub fn controlled(value: impl Into<Read<Option<String>>>) -> Self {
        Self(NativeSelectValueSource::Controlled(value.into()))
    }

    /// 受控字符串值读源。
    pub fn controlled_string(value: impl Into<Read<String>>) -> Self {
        Self(NativeSelectValueSource::ControlledRequired(value.into()))
    }

    pub(super) fn is_controlled(&self) -> bool {
        !matches!(self.0, NativeSelectValueSource::Uncontrolled(_))
    }

    pub(super) fn read_once(&self) -> Option<String> {
        match &self.0 {
            NativeSelectValueSource::Uncontrolled(v) => v.clone(),
            NativeSelectValueSource::Controlled(r) => r.clone().read_once().ok().flatten(),
            NativeSelectValueSource::ControlledRequired(r) => r.clone().read_once().ok(),
        }
    }

    pub(super) fn read_tracked(&self) -> Option<String> {
        match &self.0 {
            NativeSelectValueSource::Uncontrolled(v) => v.clone(),
            NativeSelectValueSource::Controlled(r) => r.clone().read_tracked().ok().flatten(),
            NativeSelectValueSource::ControlledRequired(r) => r.clone().read_tracked().ok(),
        }
    }
}

impl From<&str> for NativeSelectValue {
    fn from(value: &str) -> Self {
        Self(NativeSelectValueSource::Uncontrolled(Some(
            value.to_owned(),
        )))
    }
}

impl From<String> for NativeSelectValue {
    fn from(value: String) -> Self {
        Self(NativeSelectValueSource::Uncontrolled(Some(value)))
    }
}

impl From<Option<String>> for NativeSelectValue {
    fn from(value: Option<String>) -> Self {
        Self(NativeSelectValueSource::Uncontrolled(value))
    }
}

impl From<Once<String>> for NativeSelectValue {
    fn from(value: Once<String>) -> Self {
        Self::from(value.into_inner())
    }
}

impl From<Once<Option<String>>> for NativeSelectValue {
    fn from(value: Once<Option<String>>) -> Self {
        Self::from(value.into_inner())
    }
}

impl From<Signal<String>> for NativeSelectValue {
    fn from(signal: Signal<String>) -> Self {
        Self::controlled_string(Read::from(signal))
    }
}

impl From<Signal<Option<String>>> for NativeSelectValue {
    fn from(signal: Signal<Option<String>>) -> Self {
        Self::controlled(Read::from(signal))
    }
}

impl From<Memo<String>> for NativeSelectValue {
    fn from(memo: Memo<String>) -> Self {
        Self::controlled_string(Read::from(memo))
    }
}

impl From<Memo<Option<String>>> for NativeSelectValue {
    fn from(memo: Memo<Option<String>>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<String>> for NativeSelectValue {
    fn from(read: Read<String>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled_string(other),
        }
    }
}

impl From<Read<Option<String>>> for NativeSelectValue {
    fn from(read: Read<Option<String>>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

/// `NativeSelect` 弹层打开状态来源：非受控初值或受控 [`Signal<bool>`]。
#[derive(Clone, Copy, Debug)]
pub enum NativeSelectOpen {
    /// 非受控打开状态与初始值。
    Uncontrolled(bool),
    /// 受控打开信号；由父级决定最终开合。
    Controlled(Signal<bool>),
}

impl Default for NativeSelectOpen {
    fn default() -> Self {
        Self::Uncontrolled(false)
    }
}

impl NativeSelectOpen {
    pub(super) fn initial(self) -> bool {
        match self {
            Self::Uncontrolled(v) => v,
            Self::Controlled(sig) => sig.try_get_once().unwrap_or(false),
        }
    }

    pub(super) fn controlled(self) -> Option<Signal<bool>> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(sig) => Some(sig),
        }
    }
}

impl From<bool> for NativeSelectOpen {
    fn from(open: bool) -> Self {
        Self::Uncontrolled(open)
    }
}

impl From<Signal<bool>> for NativeSelectOpen {
    fn from(signal: Signal<bool>) -> Self {
        Self::Controlled(signal)
    }
}

/// `NativeSelect` 弹层打开状态变更回调。
///
/// 回调在状态提交或记录提案之前运行：`details.cancel()` 在非受控模式下阻止提交并保留原状态，
/// 在受控模式下撤回本次提案（父级自行写入 signal 仍然生效）。生命周期强制关闭（窗口隐藏/关闭、
/// 锚点失效/隐藏）同样通知 `false` 且不可取消。签名采用 `Fn`（不持 `RefCell` 可变借用），以支持
/// 在受控回调内安全发起反向重入；需要可变状态时请使用 `Signal` / `Cell` / `RefCell`。
#[derive(Clone)]
pub struct NativeSelectOpenChange(Rc<dyn Fn(bool, ChangeDetails)>);

impl NativeSelectOpenChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(super) fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for NativeSelectOpenChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for NativeSelectOpenChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeSelectOpenChange")
    }
}

/// `NativeSelect` 命令式控制器。
#[derive(Clone, Default)]
pub struct NativeSelectController {
    inner: ControllerSlot<NativeSelectCore>,
}

impl fmt::Debug for NativeSelectController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeSelectController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl NativeSelectController {
    /// 创建尚未绑定的选择器控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的选择器实例。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前选中值；未绑定或未选中时返回 `None`。
    pub fn value(&self) -> Option<String> {
        self.inner.get()?.current_value()
    }

    /// 命令式选中指定值；禁用、只读、项不存在或被取消时返回 `false`。
    pub fn set_value(&self, value: impl Into<String>) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.select_value(
            &value.into(),
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
            false,
        )
    }

    /// 当前弹层是否已打开。
    pub fn is_open(&self) -> bool {
        self.inner.get().is_some_and(|core| core.is_open())
    }

    /// 命令式打开选项弹层。
    pub fn open(&self) {
        if let Some(core) = self.inner.get() {
            core.request_open(
                true,
                ChangeReason::Imperative,
                Some(ChangeSource::Programmatic),
                false,
            );
        }
    }

    /// 命令式关闭选项弹层。
    pub fn close(&self) {
        if let Some(core) = self.inner.get() {
            core.request_open(
                false,
                ChangeReason::Imperative,
                Some(ChangeSource::Programmatic),
                false,
            );
        }
    }

    /// 宿主路由的弹层外按下事件。
    pub fn outside_press(&self) {
        if let Some(core) = self.inner.get() {
            core.dismiss_with_sync(PopupEvent::OutsidePress { hit: None }, None);
        }
    }

    /// 宿主路由的弹层外按下事件并携带输入来源。
    pub fn outside_press_with_source(&self, source: ChangeSource) {
        if let Some(core) = self.inner.get() {
            core.dismiss_with_sync(PopupEvent::OutsidePress { hit: None }, Some(source));
        }
    }

    /// 宿主路由的焦点移出弹层事件。
    pub fn focus_left(&self) {
        if let Some(core) = self.inner.get() {
            core.dismiss_with_sync(PopupEvent::FocusChanged { to: None }, None);
        }
    }

    /// 宿主路由的焦点移出弹层事件并携带焦点移动来源。
    pub fn focus_left_with_source(&self, source: ChangeSource) {
        if let Some(core) = self.inner.get() {
            core.dismiss_with_sync(PopupEvent::FocusChanged { to: None }, Some(source));
        }
    }

    /// 将焦点移动到触发器。
    pub fn focus(&self) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.trigger.focus()
    }

    fn attach(&self, core: &Rc<NativeSelectCore>) -> u64 {
        self.inner.attach(core)
    }

    fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

/// 显式类型化 `NativeSelect` 上下文（ADR-0066）：在 [`NativeSelect`] 与
/// [`NativeSelectOption`] 之间共享选择状态、弹层栈与选项名册；`Copy` 句柄随 owner 自动释放。
#[derive(Clone, Copy)]
pub struct NativeSelectContext {
    slot: ContextSlot<NativeSelectCore>,
}

impl fmt::Debug for NativeSelectContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let core = self.slot.get();
        f.debug_struct("NativeSelectContext")
            .field("value", &core.as_ref().and_then(|c| c.current_value()))
            .field("open", &core.as_ref().is_some_and(|c| c.is_open()))
            .finish()
    }
}

impl NativeSelectContext {
    /// 以默认选项新建上下文（默认非受控、无占位文本、循环导航）。
    pub fn new(value: impl Into<NativeSelectValue>) -> Self {
        Self::builder(value).build()
    }

    /// 流式构造器入口。
    pub fn builder(value: impl Into<NativeSelectValue>) -> NativeSelectContextBuilder {
        NativeSelectContextBuilder {
            value: value.into(),
            open: NativeSelectOpen::default(),
            placeholder: Read::Static(String::new()),
            aria_label: None,
            labelled_by: None,
            described_by: None,
            direction: DirectionProp::default(),
            wrap: true,
            disabled: BoolProp::default(),
            read_only: BoolProp::default(),
            required: BoolProp::default(),
            invalid: BoolProp::default(),
            on_value_change: None,
            on_open_change: None,
        }
    }

    /// 响应式读取当前选中值。
    pub fn value(&self) -> Read<Option<String>> {
        self.slot
            .get()
            .map_or(Read::Static(None), |c| c.value_read.clone())
    }

    /// 响应式读取当前弹层打开状态。
    pub fn open(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(false), |c| Read::from(c.open))
    }

    /// 判断给定选项值是否被选中。
    pub fn is_selected(&self, value: impl Into<String>) -> Read<bool> {
        let Some(core) = self.slot.get() else {
            return Read::Static(false);
        };
        let target = value.into();
        if mount_cx().is_ok() {
            let weak = Rc::downgrade(&core);
            return Read::from(memo(move || {
                weak.upgrade()
                    .is_some_and(|c| c.value_tracked().as_deref() == Some(&target))
            }));
        }
        Read::Static(core.value_tracked().as_deref() == Some(target.as_str()))
    }

    /// 返回绑定到内部 `role="combobox"` 触发器的元素引用（用于 `FieldLabel` 等联动聚焦）。
    pub fn trigger_ref(&self) -> Option<ElementRef> {
        self.slot.get().map(|c| c.trigger)
    }

    /// 组级禁用读源（fail-closed）。
    pub fn disabled(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(true), |c| c.disabled_read.clone())
    }
}

/// [`NativeSelectContext`] 的流式构造器。
#[derive(Clone, Debug)]
pub struct NativeSelectContextBuilder {
    pub(super) value: NativeSelectValue,
    pub(super) open: NativeSelectOpen,
    pub(super) placeholder: Read<String>,
    pub(super) aria_label: Option<Read<String>>,
    pub(super) labelled_by: Option<ElementRef>,
    pub(super) described_by: Option<ElementRef>,
    pub(super) direction: DirectionProp,
    pub(super) wrap: bool,
    pub(super) disabled: BoolProp,
    pub(super) read_only: BoolProp,
    pub(super) required: BoolProp,
    pub(super) invalid: BoolProp,
    pub(super) on_value_change: Option<StringChange>,
    pub(super) on_open_change: Option<NativeSelectOpenChange>,
}

impl NativeSelectContextBuilder {
    /// 设置弹层打开状态来源（非受控初值或受控 [`Signal<bool>`]）。
    #[must_use]
    pub fn open(mut self, open: impl Into<NativeSelectOpen>) -> Self {
        self.open = open.into();
        self
    }

    /// 设置未选中时的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<Read<String>>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 设置组合框触发器的显式无障碍名称（`aria-label`）。
    #[must_use]
    pub fn aria_label(mut self, label: impl Into<Read<String>>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// 设置组合框触发器的 `aria-labelledby` 关联引用。
    #[must_use]
    pub fn labelled_by(mut self, target: ElementRef) -> Self {
        self.labelled_by = Some(target);
        self
    }

    /// 设置组合框触发器的 `aria-describedby` 关联引用。
    #[must_use]
    pub fn described_by(mut self, target: ElementRef) -> Self {
        self.described_by = Some(target);
        self
    }

    /// 设置文本书写方向（支持静态或响应式切换）。
    #[must_use]
    pub fn direction(mut self, direction: impl Into<DirectionProp>) -> Self {
        self.direction = direction.into();
        self
    }

    /// 设置选项列表首尾是否循环（默认 `true`）。
    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 设置禁用状态。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置只读状态（允许查看选项但阻止修改值）。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 设置必填语义。
    #[must_use]
    pub fn required(mut self, required: impl Into<BoolProp>) -> Self {
        self.required = required.into();
        self
    }

    /// 设置校验无效语义（驱动 `aria-invalid` 与 UIA `IsDataValidForForm`）。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<BoolProp>) -> Self {
        self.invalid = invalid.into();
        self
    }

    /// 设置选中值变更回调（可调用 `details.cancel()` 中止）。
    #[must_use]
    pub fn on_value_change(mut self, handler: impl Into<StringChange>) -> Self {
        self.on_value_change = Some(handler.into());
        self
    }

    /// 设置弹层开关变更回调（可调用 `details.cancel()` 中止）。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<NativeSelectOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 完成构建并绑定到当前组件 owner。
    pub fn build(self) -> NativeSelectContext {
        NativeSelectContext {
            slot: ContextSlot::new(NativeSelectCore::from_builder(self)),
        }
    }
}

/// 纯无样式 `NativeSelect` 组合原语（触发器 + 锚定 `listbox` 弹层）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn NativeSelect(
    context: NativeSelectContext,
    #[optional] aria_label: Option<Read<String>>,
    #[optional] labelled_by: Option<ElementRef>,
    #[optional] described_by: Option<ElementRef>,
    #[optional] invalid: BoolProp,
    #[optional] controller: Option<NativeSelectController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] trigger_render: Option<PartRenderer>,
    #[optional] trigger_accessory: Option<Children>,
    #[optional] popup_render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("NativeSelect"))?;
    let mut cx = mount_cx()?;
    if let Ok(clock) = cx.clock() {
        core.set_clock(clock);
    }
    let reg = cx.register_deadline_source(NativeSelectRosterSyncSource {
        core: Rc::downgrade(&core),
        due: false,
    })?;
    let obs_core = Rc::downgrade(&core);
    let obs = cx.observe_open(Read::Static(false), move |_| {
        if let Some(core) = obs_core.upgrade() {
            core.flush_roster_sync();
        }
    })?;
    let host_token = core.roster_sync.register(reg, obs);
    if core.needs_roster_sync() {
        core.notify_roster_changed();
    }
    let cleanup_core = Rc::downgrade(&core);
    cx.on_cleanup(move || {
        if let Some(core) = cleanup_core.upgrade() {
            core.roster_sync.unregister(host_token);
        }
    })?;

    if let Some(source) = core.open_source.controlled() {
        let weak = Rc::downgrade(&core);
        let open_obs = cx.observe_open(Read::from(source), move |open| {
            if let Some(core) = weak.upgrade() {
                core.observed_source(open);
            }
        })?;
        core.set_observation(open_obs);
    }

    if let Some(ctrl) = controller {
        let token = ctrl.attach(&core);
        cx.on_cleanup(move || ctrl.detach(token))?;
    }

    let summary_core = Rc::clone(&core);
    let summary_pair = memo(move || summary_core.display_label_tracked());
    let summary_text = memo(move || summary_pair.get().0);
    let is_placeholder = memo(move || summary_pair.get().1);
    let open_read = Read::from(core.open);
    let closed_read = Read::from(memo({
        let open = core.open;
        move || !open.get()
    }));

    let effective_aria_label = aria_label.or_else(|| core.aria_label.clone());
    let effective_labelled_by = labelled_by.or(core.labelled_by);
    let effective_described_by = described_by.or(core.described_by);
    let has_invalid = !invalid.is_static_false() || !core.invalid.is_static_false();
    let effective_invalid = if !invalid.is_static_false() && !core.invalid.is_static_false() {
        let a = invalid.clone();
        let b = core.invalid.clone();
        Read::from(memo(move || a.current_or(false) || b.current_or(false)))
    } else if !invalid.is_static_false() {
        invalid.as_read()
    } else {
        core.invalid.as_read()
    };

    let click_core = Rc::clone(&core);
    let key_core = Rc::clone(&core);
    let change_core = Rc::clone(&core);
    let hidden_core = Rc::clone(&core);
    let closed_core = Rc::clone(&core);

    let mut trigger_part = PartContext::new()
        .bind(core.trigger)
        .attr(semantic_role(Role::Combobox))
        .attr(semantic_state(AttrKey::Expanded, open_read.clone()))
        .attr(semantic_text(AttrKey::HasPopup, "listbox"))
        .attr(semantic_relation(AttrKey::Controls, core.panel))
        .attr(keyed_attr(
            "value",
            AttrKey::Value,
            Read::from(summary_text),
        ))
        .attr(keyed_attr(
            "tab-index",
            AttrKey::TabIndex,
            Read::Static(true),
        ))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            core.disabled_read.clone(),
        ))
        .attr(attr("data-open", open_read.clone()))
        .attr(attr("data-closed", closed_read.clone()))
        .attr(attr("data-placeholder", Read::from(is_placeholder)))
        .attr(on_click(move |event: &mut ClickEvent| {
            click_core.trigger_click(event);
        }))
        .attr(on_keydown(move |event: &mut KeyEvent| {
            key_core.trigger_key(event);
        }))
        .attr(on_change(move |event: &mut ChangeEvent| {
            change_core.trigger_change(event);
        }))
        .attr(on_window_hidden(move |_: &mut WindowHiddenEvent| {
            hidden_core.dispatch_lifecycle(PopupEvent::WindowHidden);
        }))
        .attr(on_window_closed(move |_: &mut WindowClosedEvent| {
            closed_core.dispatch_lifecycle(PopupEvent::WindowClosed);
        }));

    if let Some(label) = effective_aria_label.clone() {
        trigger_part = trigger_part.attr(semantic_label(label));
    }
    if let Some(target) = effective_labelled_by {
        trigger_part = trigger_part.attr(semantic_relation(AttrKey::LabelledBy, target));
    }
    if let Some(target) = effective_described_by {
        trigger_part = trigger_part.attr(semantic_relation(AttrKey::DescribedBy, target));
    }
    if !core.read_only.is_static_false() {
        trigger_part = trigger_part.attr(semantic_state(
            AttrKey::ReadOnly,
            core.read_only_read.clone(),
        ));
    }
    if !core.required.is_static_false() {
        trigger_part =
            trigger_part.attr(semantic_state(AttrKey::Required, core.required.as_read()));
    }
    if has_invalid {
        trigger_part = trigger_part.attr(semantic_state(AttrKey::Invalid, effective_invalid));
    }

    let trigger_children = Children::from(move || {
        view! {
            root = ::zenui_runtime;
            <text>{summary_text}</text>
        }
    });
    trigger_part = trigger_part.children(trigger_children);

    let trigger_plan: MountPlan = if let Some(trigger_render) = trigger_render {
        trigger_render.render(trigger_part)?
    } else {
        let plan: MountResult<MountPlan> =
            view! { root = ::zenui_runtime; <view part={trigger_part} /> };
        plan?
    };

    let panel_key_core = Rc::clone(&core);
    let mut panel_part = PartContext::new()
        .bind(core.panel)
        .attr(semantic_role(Role::Listbox))
        .attr(keyed_attr("tab-index", AttrKey::TabIndex, -1_i32))
        .attr(attr("data-open", open_read.clone()))
        .attr(attr("data-closed", closed_read))
        .attr(on_keydown(move |event: &mut KeyEvent| {
            panel_key_core.panel_key(event);
        }));
    if let Some(target) = effective_labelled_by {
        panel_part = panel_part.attr(semantic_relation(AttrKey::LabelledBy, target));
    } else if let Some(label) = effective_aria_label {
        let panel_label = match label {
            Read::Static(s) => Read::Static(if s.is_empty() {
                String::from("Options")
            } else {
                format!("{s} options")
            }),
            Read::Once(o) => {
                let s = o.into_inner();
                Read::Static(if s.is_empty() {
                    String::from("Options")
                } else {
                    format!("{s} options")
                })
            }
            dynamic @ Read::Dynamic(_) => Read::from(memo(move || {
                let base = dynamic.clone().read_tracked().unwrap_or_default();
                if base.is_empty() {
                    String::from("Options")
                } else {
                    format!("{base} options")
                }
            })),
        };
        panel_part = panel_part.attr(semantic_label(panel_label));
    }
    if let Some(children) = children {
        panel_part = panel_part.children(children);
    }
    let panel_plan: MountPlan = if let Some(popup_render) = popup_render {
        popup_render.render(panel_part)?
    } else {
        let plan: MountResult<MountPlan> =
            view! { root = ::zenui_runtime; <view part={panel_part} /> };
        plan?
    };
    let panel_node = panel_plan
        .into_nodes()
        .into_iter()
        .next()
        .ok_or(MountError::Component("NativeSelect"))?;

    let overlay_node = AnchoredSurface::new(
        Rc::clone(&core),
        core.trigger,
        open_read,
        PlacementSide::Bottom,
        PlacementAlign::Start,
        Read::Static(String::from("4")),
        Some(CollisionPolicy::Flip),
        &Sheet::EMPTY,
    )
    .overlay_node(panel_node);

    let mut root_children_nodes = trigger_plan.into_nodes();
    if let Some(accessory) = trigger_accessory {
        root_children_nodes.extend(accessory.mount()?.into_nodes());
    }
    root_children_nodes.push(overlay_node);

    let mut root_part = PartContext::new().bind(core.root);
    if !core.direction.is_static_ltr() {
        root_part = root_part.attr(keyed_attr(
            "dir",
            AttrKey::Dir,
            core.direction.as_dir_attr_read(),
        ));
    }
    root_part = root_part.children(Children::from(move || {
        Ok(MountPlan::new(root_children_nodes))
    }));

    if let Some(render) = render {
        return render.render(root_part);
    }
    view! { root = ::zenui_runtime; <view part={root_part} /> }
}

thread_local! {
    static OPTGROUP_DISABLED_STACK: RefCell<Vec<BoolProp>> = const { RefCell::new(Vec::new()) };
}

struct OptGroupDisabledGuard;

impl OptGroupDisabledGuard {
    fn push(prop: BoolProp) -> Self {
        OPTGROUP_DISABLED_STACK.with(|stack| stack.borrow_mut().push(prop));
        Self
    }
}

impl Drop for OptGroupDisabledGuard {
    fn drop(&mut self) {
        OPTGROUP_DISABLED_STACK.with(|stack| {
            let _ = stack.borrow_mut().pop();
        });
    }
}

fn inherit_optgroup_disabled(own: BoolProp) -> BoolProp {
    let inherited: Vec<BoolProp> = OPTGROUP_DISABLED_STACK.with(|stack| {
        stack
            .borrow()
            .iter()
            .filter(|prop| !prop.is_static_false())
            .cloned()
            .collect()
    });
    if inherited.is_empty() {
        return own;
    }
    if own.is_static_false() && inherited.len() == 1 {
        return inherited.into_iter().next().unwrap_or_default();
    }
    BoolProp::from(memo(move || {
        own.current_or(true) || inherited.iter().any(|prop| prop.current_or(true))
    }))
}

/// 纯无样式 `NativeSelectOption` 选项原语（`role="option"` + UIA `SelectionItem`）。
#[component(root = ::zenui_runtime)]
pub fn NativeSelectOption(
    context: NativeSelectContext,
    value: impl Into<String>,
    label: impl Into<String>,
    #[optional] disabled: BoolProp,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("NativeSelectOption"))?;
    let value: String = value.into();
    let label: String = label.into();
    let el_ref = element_ref();
    let disabled = inherit_optgroup_disabled(disabled);
    let mut cx = mount_cx()?;
    let reg_id = core.register_option(
        value.clone(),
        label.clone(),
        el_ref,
        disabled.clone(),
        cx.owner(),
    )?;
    let cleanup_core = Rc::downgrade(&core);
    cx.on_cleanup(move || {
        if let Some(core) = cleanup_core.upgrade() {
            core.unregister_option(reg_id);
        }
    })?;

    let selected_read = context.is_selected(value.clone());
    let effective_disabled = {
        let group_dis = core.disabled.clone();
        let item_dis = disabled;
        Read::from(memo(move || {
            group_dis.current_or(true) || item_dis.current_or(true)
        }))
    };

    let click_core = Rc::clone(&core);
    let click_val = value.clone();
    let key_core = Rc::clone(&core);
    let key_val = value.clone();
    let change_core = Rc::clone(&core);
    let change_val = value;

    let mut part = PartContext::new()
        .bind(el_ref)
        .attr(semantic_role(Role::Option))
        .attr(semantic_label(Read::Static(label.clone())))
        .attr(semantic_state(AttrKey::Selected, selected_read.clone()))
        .attr(attr("data-selected", selected_read))
        .attr(keyed_attr("tab-index", AttrKey::TabIndex, -1_i32))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            effective_disabled,
        ))
        .attr(on_click(move |event: &mut ClickEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            click_core.select_value(&click_val, ChangeReason::ItemPress, Some(source), true);
        }))
        .attr(on_keydown(move |event: &mut KeyEvent| {
            key_core.option_key(&key_val, event);
        }))
        .attr(on_change(move |event: &mut ChangeEvent| {
            event.consume();
            if event.proposed() {
                let source = ChangeSource::of_input(event.source(), None);
                change_core.select_value(&change_val, ChangeReason::ItemPress, Some(source), true);
            }
        }));

    let body = match children {
        Some(children) => children,
        None => Children::from(move || {
            view! { root = ::zenui_runtime; <text>{once(label)}</text> }
        }),
    };
    part = part.children(body);

    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

fn wrap_optgroup_disabled_factory(factory: ChildrenFactory, disabled: BoolProp) -> ChildrenFactory {
    ChildrenFactory::from(move || {
        let _guard = OptGroupDisabledGuard::push(disabled.clone());
        let plan = factory.mount()?;
        Ok(MountPlan::new(
            plan.into_nodes()
                .into_iter()
                .map(|child| wrap_optgroup_disabled(child, disabled.clone()))
                .collect(),
        ))
    })
}

struct OptGroupDisabledForDriver {
    inner: Rc<dyn ForDriver>,
    disabled: BoolProp,
}

impl ForDriver for OptGroupDisabledForDriver {
    fn row_snapshot(&self, id: RowId) -> Option<Rc<dyn Any>> {
        self.inner.row_snapshot(id)
    }

    fn row_live(&self, id: RowId) -> bool {
        self.inner.row_live(id)
    }

    fn key_hash(&self, id: RowId) -> Option<u64> {
        self.inner.key_hash(id)
    }

    fn key_eq(&self, a: RowId, b: RowId) -> bool {
        self.inner.key_eq(a, b)
    }

    fn projection_rowset(&self, filter: FilterId) -> Result<RowSet, StoreError> {
        self.inner.projection_rowset(filter)
    }

    fn store_reader(&self) -> StoreReader {
        self.inner.store_reader()
    }

    fn commit_hook(&self) -> Rc<dyn StoreCommitHook> {
        self.inner.commit_hook()
    }

    fn mount_row(&self, view: ErasedRowView) -> MountResult<MountPlan> {
        let _guard = OptGroupDisabledGuard::push(self.disabled.clone());
        let plan = self.inner.mount_row(view)?;
        Ok(MountPlan::new(
            plan.into_nodes()
                .into_iter()
                .map(|child| wrap_optgroup_disabled(child, self.disabled.clone()))
                .collect(),
        ))
    }
}

fn wrap_optgroup_disabled(node: PlanNode, disabled: BoolProp) -> PlanNode {
    match node {
        PlanNode::Component(component) => PlanNode::Component(ComponentPlan {
            label: component.label,
            mount: Box::new(move || {
                let _guard = OptGroupDisabledGuard::push(disabled.clone());
                let plan = (component.mount)()?;
                Ok(MountPlan::new(
                    plan.into_nodes()
                        .into_iter()
                        .map(|child| wrap_optgroup_disabled(child, disabled.clone()))
                        .collect(),
                ))
            }),
        }),
        PlanNode::Element(mut el) => {
            el.children = el
                .children
                .into_iter()
                .map(|child| wrap_optgroup_disabled(child, disabled.clone()))
                .collect();
            PlanNode::Element(el)
        }
        PlanNode::Children(children) => PlanNode::Children(Children::from(move || {
            let _guard = OptGroupDisabledGuard::push(disabled.clone());
            let plan = children.mount()?;
            Ok(MountPlan::new(
                plan.into_nodes()
                    .into_iter()
                    .map(|child| wrap_optgroup_disabled(child, disabled.clone()))
                    .collect(),
            ))
        })),
        PlanNode::Factory(factory) => {
            PlanNode::Factory(wrap_optgroup_disabled_factory(factory, disabled))
        }
        PlanNode::Show(mut show_plan) => {
            show_plan.then = wrap_optgroup_disabled_factory(show_plan.then, disabled.clone());
            show_plan.fallback = show_plan
                .fallback
                .map(|fb| wrap_optgroup_disabled_factory(fb, disabled));
            PlanNode::Show(show_plan)
        }
        PlanNode::For(mut for_plan) => {
            for_plan.driver = Rc::new(OptGroupDisabledForDriver {
                inner: for_plan.driver,
                disabled,
            });
            PlanNode::For(for_plan)
        }
        PlanNode::Text(text) => PlanNode::Text(text),
    }
}

/// 纯无样式 `NativeSelectOptGroup` 选项分组原语（`role="group"` + 分组标题关联）。
#[component(root = ::zenui_runtime)]
pub fn NativeSelectOptGroup(
    label: impl Into<String>,
    #[optional] disabled: BoolProp,
    #[optional] label_render: Option<PartRenderer>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let label: String = label.into();
    let heading_ref = element_ref();
    let heading_part = PartContext::new()
        .bind(heading_ref)
        .attr(semantic_role(Role::Presentation))
        .children(Children::from(move || {
            view! { root = ::zenui_runtime; <text>{once(label)}</text> }
        }));
    let heading_plan: MountPlan = if let Some(label_render) = label_render {
        label_render.render(heading_part)?
    } else {
        let plan: MountResult<MountPlan> =
            view! { root = ::zenui_runtime; <view part={heading_part} /> };
        plan?
    };

    let mut nodes = heading_plan.into_nodes();
    if let Some(children) = children {
        if disabled.is_static_false() {
            nodes.extend(children.mount()?.into_nodes());
        } else {
            let _guard = OptGroupDisabledGuard::push(disabled.clone());
            let child_nodes = children.mount()?.into_nodes();
            nodes.extend(
                child_nodes
                    .into_iter()
                    .map(|child| wrap_optgroup_disabled(child, disabled.clone())),
            );
        }
    }

    let mut group_part = PartContext::new()
        .attr(semantic_role(Role::Group))
        .attr(semantic_relation(AttrKey::LabelledBy, heading_ref))
        .children(Children::from(move || Ok(MountPlan::new(nodes))));
    if !disabled.is_static_false() {
        let dis_read = disabled.as_fail_closed_read();
        group_part = group_part
            .attr(keyed_attr("disabled", AttrKey::Disabled, dis_read.clone()))
            .attr(attr("data-disabled", dis_read));
    }

    if let Some(render) = render {
        return render.render(group_part);
    }
    view! { root = ::zenui_runtime; <view part={group_part} /> }
}

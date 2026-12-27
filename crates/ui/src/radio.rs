//! 无样式部件化 `RadioGroup` 原语（对齐 `@ui-sdk/core/radio`）：提供 [`RadioGroup`]、
//! [`Radio`]、[`RadioIndicator`]、显式 [`RadioGroupContext`] 与 [`RadioGroupController`]，
//! 零内建视觉样式。
//!
//! 职责边界：
//! - **字符串键与任意子结构**：成员按稳定字符串 `value` 标识并经显式 [`RadioGroupContext`]
//!   在挂载期动态登记、卸载期自动清理；支持卡片、网格、行标签等任意组合布局，无旧版下标数组耦合；
//! - **唯一 Tab Stop 与自动激活**：复用 `zenui_behavior::roving::collection` 的 `roving_stop` /
//!   `step_for` / `move_index`；选中且启用的成员优先持有 `tab-index="0"`，否则首个启用成员持有；
//!   方向键移动焦点并立即选中（`ChangeReason::ListNavigation`），只读模式仅移动焦点不改选择；
//!   `Space`/`Enter`、指针点击与 UIA `SelectionItem.Select` 选中目标成员（`ChangeReason::ItemPress`），
//!   交互从不把单选组清空为 `None`；
//! - **UIA 与 CSS 双重精准投影**：每个 [`Radio`] 发布 `role="radio"` 与 `selected` 语义状态
//!   （驱动 Windows UIA `Selection` / `SelectionItem` pattern 与 APG 校验，不误挂 `TogglePattern`），
//!   同时发布 `data-checked` / `data-unchecked` 开放数据属性供 `shadcn` nova 配方直接命中。

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
use zenui_behavior::roving::RovingAxis;
use zenui_behavior::roving::collection::{
    CollectionStep, RovingCandidate, move_index, roving_stop, step_for,
};
use zenui_macro::{component, view};
use zenui_runtime::{
    ChangeEvent, ClickEvent, DeadlineSource, DeadlineSourceError, ElementRef, ElementRefError,
    FocusEvent, Key, KeyEvent, Memo, MountError, Once, Owner, PreparedDeadlines, Read, Signal,
    element_ref, memo, memo_in, mount_cx, signal,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, attr, keyed_attr, on_change, on_click, on_focus,
    on_keydown, semantic_role, semantic_state, semantic_text,
};

use crate::control::{
    BoolProp, ContextSlot, ControllerSlot, DirectionProp, RosterSyncSlot, StringChange,
};

/// 单选组方向与键盘导航轴。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadioOrientation {
    /// 水平排列（左右方向键导航，RTL 互换）。
    Horizontal,
    /// 垂直排列（上下方向键导航）。
    Vertical,
    /// 双轴导航（默认，上下左右四键均沿逻辑顺序移动，对齐 WAI-ARIA APG RadioGroup）。
    #[default]
    Both,
}

impl RadioOrientation {
    /// 写入 `aria-orientation` / `data-orientation` 的规范文本；`Both` 不固定单轴属性。
    pub const fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Horizontal => Some("horizontal"),
            Self::Vertical => Some("vertical"),
            Self::Both => None,
        }
    }

    pub(crate) const fn roving_axis(self) -> RovingAxis {
        match self {
            Self::Horizontal => RovingAxis::Horizontal,
            Self::Vertical => RovingAxis::Vertical,
            Self::Both => RovingAxis::Both,
        }
    }
}

/// 单选组的值来源：非受控初值或受控字符串读源（`None` 表示尚未选择任何成员）。
#[derive(Clone, Debug)]
pub struct RadioValue(RadioValueSource);

#[derive(Clone, Debug)]
enum RadioValueSource {
    Uncontrolled(Option<String>),
    Controlled(Read<Option<String>>),
    ControlledRequired(Read<String>),
}

impl Default for RadioValue {
    fn default() -> Self {
        Self(RadioValueSource::Uncontrolled(None))
    }
}

impl RadioValue {
    /// 受控可选值读源（`None` 表示未选中）。
    pub fn controlled(value: impl Into<Read<Option<String>>>) -> Self {
        Self(RadioValueSource::Controlled(value.into()))
    }

    /// 受控必选值读源（始终有选中字符串键）。
    pub fn controlled_string(value: impl Into<Read<String>>) -> Self {
        Self(RadioValueSource::ControlledRequired(value.into()))
    }

    fn is_controlled(&self) -> bool {
        !matches!(self.0, RadioValueSource::Uncontrolled(_))
    }

    fn read_once(&self) -> Option<String> {
        match &self.0 {
            RadioValueSource::Uncontrolled(v) => v.clone(),
            RadioValueSource::Controlled(r) => r.clone().read_once().ok().flatten(),
            RadioValueSource::ControlledRequired(r) => r.clone().read_once().ok(),
        }
    }

    fn read_tracked(&self) -> Option<String> {
        match &self.0 {
            RadioValueSource::Uncontrolled(v) => v.clone(),
            RadioValueSource::Controlled(r) => r.clone().read_tracked().ok().flatten(),
            RadioValueSource::ControlledRequired(r) => r.clone().read_tracked().ok(),
        }
    }
}

impl From<&str> for RadioValue {
    fn from(value: &str) -> Self {
        Self(RadioValueSource::Uncontrolled(Some(value.to_owned())))
    }
}

impl From<String> for RadioValue {
    fn from(value: String) -> Self {
        Self(RadioValueSource::Uncontrolled(Some(value)))
    }
}

impl From<Option<String>> for RadioValue {
    fn from(value: Option<String>) -> Self {
        Self(RadioValueSource::Uncontrolled(value))
    }
}

impl From<Once<Option<String>>> for RadioValue {
    fn from(value: Once<Option<String>>) -> Self {
        Self::from(value.into_inner())
    }
}

impl From<Once<String>> for RadioValue {
    fn from(value: Once<String>) -> Self {
        Self::from(value.into_inner())
    }
}

impl From<Signal<Option<String>>> for RadioValue {
    fn from(signal: Signal<Option<String>>) -> Self {
        Self::controlled(Read::from(signal))
    }
}

impl From<Memo<Option<String>>> for RadioValue {
    fn from(memo: Memo<Option<String>>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<Option<String>>> for RadioValue {
    fn from(read: Read<Option<String>>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

impl From<Signal<String>> for RadioValue {
    fn from(signal: Signal<String>) -> Self {
        Self::controlled_string(Read::from(signal))
    }
}

impl From<Memo<String>> for RadioValue {
    fn from(memo: Memo<String>) -> Self {
        Self::controlled_string(Read::from(memo))
    }
}

impl From<Read<String>> for RadioValue {
    fn from(read: Read<String>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled_string(other),
        }
    }
}

/// 单选组命令式控制器（镜像 `@ui-sdk` `createRadioGroupController()`）。
#[derive(Clone, Default)]
pub struct RadioGroupController {
    inner: ControllerSlot<RadioGroupCore>,
}

impl fmt::Debug for RadioGroupController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RadioGroupController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl RadioGroupController {
    /// 创建尚未绑定的单选组控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的单选组实例。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前选中值；未绑定或未选中时返回 `None`。
    pub fn value(&self) -> Option<String> {
        let core = self.inner.get()?;
        core.current_value()
    }

    /// 命令式选中指定值；被禁用、只读、项不存在或被回调取消时返回 `false`。
    pub fn set_value(&self, value: impl Into<String>) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.select(
            &value.into(),
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
        )
    }

    /// 将焦点移动到指定成员，或当前持有 tab stop 的成员。
    pub fn focus(&self, value: Option<&str>) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.focus_member(value)
    }

    fn attach(&self, core: &Rc<RadioGroupCore>) -> u64 {
        self.inner.attach(core)
    }

    fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

struct RegisteredRadio {
    id: u64,
    value: String,
    element: ElementRef,
    disabled: BoolProp,
    owner: Owner,
}

struct RadioGroupCore {
    owner: Option<Owner>,
    root: ElementRef,
    source: RadioValue,
    local_value: Signal<Option<String>>,
    value_read: Read<Option<String>>,
    /// 按成员键缓存的响应式选中读源（闭包仅持有 `Weak<RadioGroupCore>`，无循环引用且跨阶段安全）。
    checked_reads: RefCell<BTreeMap<String, Read<bool>>>,
    /// 记住的焦点落点（随交互与聚焦变化更新）。
    remembered_stop: Signal<Option<String>>,
    /// 成员列表变更修订号，驱动各成员 `tab-index` 派生自动刷新。
    roster_version: Signal<u64>,
    /// 挂载/卸载期纯本地递增的成员列表代际（不触碰 Signal::set，避免挂载/cleanup 期违例）。
    roster_epoch: Cell<u64>,
    /// 最近一次已同步到视图派生的成员列表代际（仅由 `flush_roster_sync` 推进）。
    synced_epoch: Cell<u64>,
    orientation: RadioOrientation,
    direction: DirectionProp,
    wrap: bool,
    disabled: BoolProp,
    disabled_read: Read<bool>,
    read_only: BoolProp,
    read_only_read: Read<bool>,
    required: BoolProp,
    on_value_change: Option<StringChange>,
    next_id: RefCell<u64>,
    items: RefCell<Vec<RegisteredRadio>>,
    roster_sync: RosterSyncSlot,
}

struct RadioRosterSyncSource {
    core: Weak<RadioGroupCore>,
    due: bool,
}

impl DeadlineSource for RadioRosterSyncSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        let Some(core) = self.core.upgrade() else {
            return Ok(None);
        };
        if core.needs_roster_sync() {
            Ok(Some(Duration::ZERO))
        } else {
            Ok(None)
        }
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        let Some(core) = self.core.upgrade() else {
            self.due = false;
            return Ok(None);
        };
        if core.needs_roster_sync() {
            self.due = true;
            Ok(Some(PreparedDeadlines::new(1)))
        } else {
            self.due = false;
            Ok(None)
        }
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if self.due {
            self.due = false;
            if let Some(core) = self.core.upgrade() {
                core.flush_roster_sync();
            }
        }
        Ok(false)
    }
}

impl RadioGroupCore {
    fn from_builder(builder: RadioGroupContextBuilder) -> Self {
        let initial = builder.value.read_once();
        let local_value = signal(initial.clone());
        let value_read = if builder.value.is_controlled() {
            let source = builder.value.clone();
            Read::from(memo(move || source.read_tracked()))
        } else {
            Read::from(local_value)
        };
        let disabled_read = builder.disabled.as_fail_closed_read();
        let read_only_read = builder.read_only.as_fail_closed_read();
        Self {
            owner: mount_cx().ok().map(|cx| cx.owner()),
            root: element_ref(),
            source: builder.value,
            local_value,
            value_read,
            checked_reads: RefCell::new(BTreeMap::new()),
            remembered_stop: signal(initial),
            roster_version: signal(0),
            roster_epoch: Cell::new(0),
            synced_epoch: Cell::new(0),
            orientation: builder.orientation,
            direction: builder.direction,
            wrap: builder.wrap,
            disabled: builder.disabled,
            disabled_read,
            read_only: builder.read_only,
            read_only_read,
            required: builder.required,
            on_value_change: builder.on_value_change,
            next_id: RefCell::new(1),
            items: RefCell::new(Vec::new()),
            roster_sync: RosterSyncSlot::default(),
        }
    }

    fn current_value(&self) -> Option<String> {
        if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.local_value.try_get_once().ok().flatten()
        }
    }

    fn value_tracked(&self) -> Option<String> {
        if self.source.is_controlled() {
            self.source.read_tracked()
        } else {
            self.local_value.try_get().ok().flatten()
        }
    }

    fn notify_roster_changed(&self) {
        self.roster_sync.notify();
    }

    fn sync_document_order(&self) {
        let Ok(mut items) = self.items.try_borrow_mut() else {
            return;
        };
        if items.len() < 2 {
            return;
        }
        let first = items[0].element;
        let comparable = items
            .iter()
            .skip(1)
            .all(|it| matches!(first.compare_document_order(it.element), Ok(Some(_))));
        if !comparable {
            return;
        }
        items.sort_by(|a, b| {
            if a.id == b.id {
                return Ordering::Equal;
            }
            a.element
                .compare_document_order(b.element)
                .ok()
                .flatten()
                .unwrap_or_else(|| a.id.cmp(&b.id))
        });
    }

    fn register(
        &self,
        value: String,
        element: ElementRef,
        disabled: BoolProp,
        owner: Owner,
    ) -> Result<u64, MountError> {
        if value.is_empty() {
            return Err(MountError::Component("Radio"));
        }
        {
            let items = self.items.borrow();
            if items
                .iter()
                .any(|item| item.value == value && !item.owner.is_being_replaced())
            {
                return Err(MountError::Component("Radio"));
            }
        }
        let id = {
            let mut next = self.next_id.borrow_mut();
            let id = *next;
            *next = id.wrapping_add(1);
            id
        };
        self.items.borrow_mut().push(RegisteredRadio {
            id,
            value,
            element,
            disabled,
            owner,
        });
        self.roster_epoch
            .set(self.roster_epoch.get().wrapping_add(1));
        self.notify_roster_changed();
        Ok(id)
    }

    fn unregister(&self, id: u64) {
        let removed = {
            let mut items = self.items.borrow_mut();
            let before = items.len();
            items.retain(|item| item.id != id);
            items.len() != before
        };
        if removed {
            self.roster_epoch
                .set(self.roster_epoch.get().wrapping_add(1));
            self.notify_roster_changed();
        }
    }

    fn needs_roster_sync(&self) -> bool {
        self.roster_epoch.get() != self.synced_epoch.get()
    }

    fn flush_roster_sync(&self) {
        self.sync_document_order();
        let epoch = self.roster_epoch.get();
        if epoch != self.synced_epoch.get() {
            self.synced_epoch.set(epoch);
            self.roster_version.set(epoch);
        }
    }

    fn active_item_snapshots(&self) -> Vec<(String, ElementRef, BoolProp)> {
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.owner.is_being_replaced())
            .map(|item| (item.value.clone(), item.element, item.disabled.clone()))
            .collect()
    }

    fn item_disabled_once(&self, value: &str) -> bool {
        if self.disabled.read_once_or(true) {
            return true;
        }
        let disabled = {
            let items = self.items.borrow();
            items
                .iter()
                .find(|item| !item.owner.is_being_replaced() && item.value == value)
                .map(|item| item.disabled.clone())
        };
        disabled.is_none_or(|prop| prop.read_once_or(true))
    }

    fn item_disabled_tracked(&self, value: &str) -> bool {
        self.root.track_subtree_structure();
        let _ = self.roster_version.try_get();
        if self.disabled.current_or(true) {
            return true;
        }
        let disabled = {
            let items = self.items.borrow();
            items
                .iter()
                .find(|item| !item.owner.is_being_replaced() && item.value == value)
                .map(|item| item.disabled.clone())
        };
        disabled.is_some_and(|prop| prop.current_or(true))
    }

    fn compute_tab_stop_tracked(&self) -> Option<String> {
        self.root.track_subtree_structure();
        let _ = self.roster_version.try_get();
        if self.disabled.current_or(true) {
            return None;
        }
        self.sync_document_order();
        let selected = self.value_tracked();
        let remembered = self.remembered_stop.try_get().ok().flatten();
        let snapshot = self.active_item_snapshots();
        let states: Vec<(String, bool, bool)> = snapshot
            .into_iter()
            .map(|(value, _, disabled)| {
                let dis = disabled.current_or(true);
                let pref = selected.as_deref() == Some(value.as_str());
                (value, dis, pref)
            })
            .collect();
        resolve_radio_tab_stop(&states, remembered.as_deref())
    }

    fn compute_tab_stop_once(&self) -> Option<String> {
        if self.disabled.read_once_or(true) {
            return None;
        }
        self.sync_document_order();
        let selected = self.current_value();
        let remembered = self.remembered_stop.try_get_once().ok().flatten();
        let snapshot = self.active_item_snapshots();
        let states: Vec<(String, bool, bool)> = snapshot
            .into_iter()
            .map(|(value, _, disabled)| {
                let dis = disabled.read_once_or(true);
                let pref = selected.as_deref() == Some(value.as_str());
                (value, dis, pref)
            })
            .collect();
        resolve_radio_tab_stop(&states, remembered.as_deref())
    }

    fn select(&self, value: &str, reason: ChangeReason, source: Option<ChangeSource>) -> bool {
        if self.item_disabled_once(value) || self.read_only.read_once_or(true) {
            return false;
        }
        if self.current_value().as_deref() == Some(value) {
            return false;
        }
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        if let Some(handler) = &self.on_value_change
            && !handler.emit(value.to_owned(), details.clone())
        {
            return false;
        }
        if details.is_canceled() {
            return false;
        }
        self.remembered_stop.set(Some(value.to_owned()));
        if !self.source.is_controlled() {
            self.local_value.set(Some(value.to_owned()));
        }
        true
    }

    fn note_focus(&self, value: &str) {
        if !self.item_disabled_once(value) {
            self.remembered_stop.set(Some(value.to_owned()));
        }
    }

    fn navigate(&self, current_value: &str, key: Key) -> bool {
        if self.disabled.read_once_or(true) {
            return false;
        }
        let Some(step) = step_for(
            key,
            self.orientation.roving_axis(),
            self.direction.is_rtl_once(),
        ) else {
            return false;
        };
        self.sync_document_order();
        let snapshot = self.active_item_snapshots();
        let count = snapshot.len();
        let target: Option<(String, ElementRef)> = if count == 0 {
            None
        } else {
            let enabled_flags: Vec<bool> = snapshot
                .iter()
                .map(|(_, _, disabled)| !disabled.read_once_or(true))
                .collect();
            let from = snapshot
                .iter()
                .position(|(value, _, _)| value == current_value)
                .unwrap_or(0);
            let next_idx = match step {
                CollectionStep::First => enabled_flags.iter().position(|&en| en),
                CollectionStep::Last => enabled_flags.iter().rposition(|&en| en),
                CollectionStep::Delta(delta) => {
                    let dir = if delta >= 0 { 1 } else { -1 };
                    let mut cursor = from;
                    let mut found = None;
                    for _ in 0..count {
                        let Some(next) =
                            move_index(cursor, CollectionStep::Delta(dir), count, self.wrap)
                        else {
                            break;
                        };
                        if next == cursor {
                            break;
                        }
                        if enabled_flags[next] {
                            found = Some(next);
                            break;
                        }
                        cursor = next;
                    }
                    found
                }
            };
            next_idx.map(|i| (snapshot[i].0.clone(), snapshot[i].1))
        };
        let Some((next_value, next_el)) = target else {
            return true;
        };
        self.remembered_stop.set(Some(next_value.clone()));
        let _ = next_el.focus();
        // 只读模式下方向键只移动焦点，不修改选中项（APG aria-readonly 契约）。
        if !self.read_only.read_once_or(true) {
            self.select(
                &next_value,
                ChangeReason::ListNavigation,
                Some(ChangeSource::Keyboard),
            );
        }
        true
    }

    fn focus_member(&self, value: Option<&str>) -> Result<(), ElementRefError> {
        let target_val = match value {
            Some(v) => Some(v.to_owned()),
            None => self.compute_tab_stop_once(),
        };
        let Some(target_val) = target_val else {
            return Err(ElementRefError::Unbound);
        };
        let element = {
            let items = self.items.borrow();
            items
                .iter()
                .find(|item| !item.owner.is_being_replaced() && item.value == target_val)
                .map(|item| item.element)
        };
        match element {
            Some(el) => el.focus(),
            None => Err(ElementRefError::Unbound),
        }
    }
}

fn resolve_radio_tab_stop(
    states: &[(String, bool, bool)],
    remembered: Option<&str>,
) -> Option<String> {
    // APG RadioGroup 规则：已选中的启用成员优先持有 tab stop；否则回落到记忆焦点或首个启用项。
    if let Some((val, _, _)) = states.iter().find(|(_, dis, pref)| !*dis && *pref) {
        return Some(val.clone());
    }
    let candidates: Vec<RovingCandidate> = states
        .iter()
        .map(|(val, dis, pref)| {
            RovingCandidate::new(val.as_str())
                .disabled(*dis)
                .focusable(!*dis)
                .preferred(*pref)
        })
        .collect();
    roving_stop(&candidates, remembered).map(str::to_owned)
}

/// 显式类型化单选组上下文（ADR-0066）：在 [`RadioGroup`]、[`Radio`] 与 [`RadioIndicator`]
/// 之间共享同一份选择状态、roving tab stop 与方向配置，无隐式上下文；`Copy` 句柄随 owner 自动释放。
#[derive(Clone, Copy)]
pub struct RadioGroupContext {
    slot: ContextSlot<RadioGroupCore>,
}

impl fmt::Debug for RadioGroupContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let core = self.slot.get();
        f.debug_struct("RadioGroupContext")
            .field("value", &core.as_ref().and_then(|c| c.current_value()))
            .field("orientation", &core.as_ref().map(|c| c.orientation))
            .finish()
    }
}

impl RadioGroupContext {
    /// 以选中值来源新建默认单选组上下文（双轴、LTR、循环、启用可写）。
    pub fn new(value: impl Into<RadioValue>) -> Self {
        Self::builder(value).build()
    }

    /// 构造器入口，按需配置方向、RTL、循环、禁用/只读/必填与变更回调。
    pub fn builder(value: impl Into<RadioValue>) -> RadioGroupContextBuilder {
        RadioGroupContextBuilder {
            value: value.into(),
            orientation: RadioOrientation::Both,
            direction: DirectionProp::default(),
            wrap: true,
            disabled: BoolProp::default(),
            read_only: BoolProp::default(),
            required: BoolProp::default(),
            on_value_change: None,
        }
    }

    /// 响应式读取当前选中值。
    pub fn value(&self) -> Read<Option<String>> {
        self.slot
            .get()
            .map_or(Read::Static(None), |c| c.value_read.clone())
    }

    /// 判断给定成员值当前是否被选中（挂载期缓存响应式读源，事件/非挂载阶段零分配无错误返回当前值）。
    pub fn is_checked(&self, value: impl Into<String>) -> Read<bool> {
        let Some(core) = self.slot.get() else {
            return Read::Static(false);
        };
        let target = value.into();
        if let Some(cached) = core.checked_reads.borrow().get(&target) {
            return cached.clone();
        }
        if mount_cx().is_ok()
            && let Some(owner) = core.owner
        {
            let weak = Rc::downgrade(&core);
            let key = target.clone();
            if let Ok(m) = memo_in(owner, move || {
                weak.upgrade()
                    .is_some_and(|c| c.value_tracked().as_deref() == Some(&key))
            }) {
                let read = Read::from(m);
                core.checked_reads.borrow_mut().insert(target, read.clone());
                return read;
            }
        }
        Read::Static(core.value_tracked().as_deref() == Some(target.as_str()))
    }

    /// 组级禁用读源（源故障时 fail-closed 投影为 `true`）。
    pub fn disabled(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(true), |c| c.disabled_read.clone())
    }

    /// 组级只读读源（源故障时 fail-closed 投影为 `true`）。
    pub fn read_only(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(true), |c| c.read_only_read.clone())
    }

    /// 组级必填读源。
    pub fn required(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(false), |c| c.required.as_read())
    }

    /// 组级方向。
    pub fn orientation(&self) -> RadioOrientation {
        self.slot
            .get()
            .map_or(RadioOrientation::Both, |c| c.orientation)
    }
}

/// [`RadioGroupContext`] 的流式构造器。
#[derive(Clone, Debug)]
pub struct RadioGroupContextBuilder {
    value: RadioValue,
    orientation: RadioOrientation,
    direction: DirectionProp,
    wrap: bool,
    disabled: BoolProp,
    read_only: BoolProp,
    required: BoolProp,
    on_value_change: Option<StringChange>,
}

impl RadioGroupContextBuilder {
    /// 设置排列方向与方向键轴（默认 [`RadioOrientation::Both`]）。
    #[must_use]
    pub const fn orientation(mut self, orientation: RadioOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// 设置文本方向（支持静态 [`zenui_style::Direction`] 或响应式读源；RTL 交换左右方向键）。
    #[must_use]
    pub fn direction(mut self, direction: impl Into<DirectionProp>) -> Self {
        self.direction = direction.into();
        self
    }

    /// 设置方向键首尾是否循环（默认 `true`）。
    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 设置整组禁用状态。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置整组只读状态（允许移动焦点，阻止修改选择）。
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

    /// 设置选中值变更回调（可调用 `details.cancel()` 中止）。
    #[must_use]
    pub fn on_value_change(mut self, handler: impl Into<StringChange>) -> Self {
        self.on_value_change = Some(handler.into());
        self
    }

    /// 完成构建并绑定到当前组件 owner。
    pub fn build(self) -> RadioGroupContext {
        RadioGroupContext {
            slot: ContextSlot::new(RadioGroupCore::from_builder(self)),
        }
    }
}

/// 纯无样式单选组容器（`role="radiogroup"`）。
#[component(root = ::zenui_runtime)]
pub fn RadioGroup(
    context: RadioGroupContext,
    #[optional] controller: Option<RadioGroupController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("RadioGroup"))?;
    let mut cx = mount_cx()?;
    let reg = cx.register_deadline_source(RadioRosterSyncSource {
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
    if let Some(ctrl) = controller {
        let token = ctrl.attach(&core);
        cx.on_cleanup(move || ctrl.detach(token))?;
    }
    let mut part = PartContext::new()
        .bind(core.root)
        .attr(semantic_role(Role::RadioGroup))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            core.disabled_read.clone(),
        ));
    if !core.direction.is_static_ltr() {
        part = part.attr(keyed_attr(
            "dir",
            AttrKey::Dir,
            core.direction.as_dir_attr_read(),
        ));
    }
    if let Some(orient) = core.orientation.as_str() {
        part = part.attr(semantic_text(AttrKey::Orientation, orient));
    }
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
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式单选成员原语（`role="radio"`、`selected` UIA `SelectionItem` 与 `data-checked`/`data-unchecked`）。
#[component(root = ::zenui_runtime)]
pub fn Radio(
    context: RadioGroupContext,
    value: impl Into<String>,
    #[optional] disabled: BoolProp,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.slot.get().ok_or(MountError::Component("Radio"))?;
    let value: String = value.into();
    let el_ref = element_ref();
    let mut cx = mount_cx()?;
    let reg_id = core.register(value.clone(), el_ref, disabled.clone(), cx.owner())?;
    let cleanup_core = Rc::downgrade(&core);
    cx.on_cleanup(move || {
        if let Some(core) = cleanup_core.upgrade() {
            core.unregister(reg_id);
        }
    })?;

    let checked_read = context.is_checked(value.clone());
    let unchecked_read = {
        let c = checked_read.clone();
        Read::from(memo(move || !c.clone().read_tracked().unwrap_or(false)))
    };
    let effective_disabled = {
        let group_dis = core.disabled.clone();
        let item_dis = disabled;
        Read::from(memo(move || {
            group_dis.current_or(true) || item_dis.current_or(true)
        }))
    };
    let tab_stop = {
        let core = Rc::clone(&core);
        let val = value.clone();
        Read::from(memo(move || {
            core.compute_tab_stop_tracked().as_deref() == Some(val.as_str())
        }))
    };

    let click_core = Rc::clone(&core);
    let click_val = value.clone();
    let key_core = Rc::clone(&core);
    let key_val = value.clone();
    let change_core = Rc::clone(&core);
    let change_val = value.clone();
    let focus_core = Rc::clone(&core);
    let focus_val = value;

    let mut part = PartContext::new()
        .bind(el_ref)
        .attr(semantic_role(Role::Radio))
        .attr(semantic_state(AttrKey::Selected, checked_read.clone()))
        .attr(attr("data-checked", checked_read))
        .attr(attr("data-unchecked", unchecked_read))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            effective_disabled,
        ))
        .attr(keyed_attr("tab-index", AttrKey::TabIndex, tab_stop))
        .attr(on_click(move |event: &mut ClickEvent| {
            event.consume();
            let source = ChangeSource::of_input(event.source(), event.pointer_type());
            let _ = el_ref.focus();
            click_core.select(&click_val, ChangeReason::ItemPress, Some(source));
        }))
        .attr(on_keydown(move |event: &mut KeyEvent| {
            let modifiers = event.modifiers();
            let has_modifier = modifiers.control() || modifiers.alt() || modifiers.meta();
            let key = event.key();
            if has_modifier {
                if matches!(key, Key::Space | Key::Enter) {
                    // 即使多态渲染为原生 `<button>`，带修饰键的 Space/Enter 也不触发默认激活，
                    // 同时保留外层快捷键冒泡。
                    event.prevent_default();
                }
                return;
            }
            match key {
                Key::Space | Key::Enter => {
                    event.consume();
                    if !event.repeat() {
                        key_core.select(
                            &key_val,
                            ChangeReason::ItemPress,
                            Some(ChangeSource::Keyboard),
                        );
                    }
                }
                Key::ArrowLeft
                | Key::ArrowRight
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::Home
                | Key::End
                    if key_core.navigate(&key_val, key) =>
                {
                    event.consume();
                }
                _ => {}
            }
        }))
        .attr(on_change(move |event: &mut ChangeEvent| {
            event.consume();
            // 单选组从不为空：辅助技术请求取消选中时保持原值。
            if event.proposed() {
                let source = ChangeSource::of_input(event.source(), None);
                change_core.select(&change_val, ChangeReason::ItemPress, Some(source));
            }
        }))
        .attr(on_focus(move |_: &mut FocusEvent| {
            focus_core.note_focus(&focus_val);
        }));

    if !core.read_only.is_static_false() {
        part = part.attr(semantic_state(
            AttrKey::ReadOnly,
            core.read_only_read.clone(),
        ));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式单选指示器部件（对齐 `@ui-sdk/core/radio` 的 `indicator` slot）。
///
/// 保持挂载并经结构隐藏在未选中态脱离布局与辅助功能树（`keep_mounted = true` 时不隐藏），
/// 保证自定义 `FnOnce` `PartRenderer` 在任意次切换间零重消费。
#[component(root = ::zenui_runtime)]
pub fn RadioIndicator(
    context: RadioGroupContext,
    value: impl Into<String>,
    #[optional] keep_mounted: bool,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("RadioIndicator"))?;
    let value: String = value.into();
    let checked_read = context.is_checked(value.clone());
    let unchecked_read = {
        let c = checked_read.clone();
        Read::from(memo(move || !c.clone().read_tracked().unwrap_or(false)))
    };
    let effective_disabled = {
        let core = Rc::clone(&core);
        Read::from(memo(move || core.item_disabled_tracked(&value)))
    };
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Presentation))
        .attr(attr("data-checked", checked_read))
        .attr(attr("data-unchecked", unchecked_read.clone()))
        .attr(attr("data-disabled", effective_disabled));
    if !keep_mounted {
        part = part
            .attr(semantic_state(AttrKey::AriaHidden, unchecked_read.clone()))
            .attr(attr("data-hidden", unchecked_read))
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

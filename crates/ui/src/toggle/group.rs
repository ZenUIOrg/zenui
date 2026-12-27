//! `ToggleGroup` 值来源、状态机、显式上下文、控制器与容器原语。

use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
pub use zenui_behavior::toggle_group::ToggleGroupOrientation;
use zenui_behavior::toggle_group::{
    ToggleGroupConfig, ToggleGroupItem as BehaviorToggleGroupItem, ToggleGroupModel,
};
use zenui_macro::{component, view};
use zenui_runtime::{
    DeadlineSource, DeadlineSourceError, ElementRef, ElementRefError, Key, Memo, MountError, Once,
    Owner, PreparedDeadlines, Read, Signal, element_ref, memo, memo_in, mount_cx, signal,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{Children, PartContext, PartRenderer, attr, keyed_attr, semantic_role};

use crate::control::{
    BoolChange, BoolProp, ContextSlot, ControllerSlot, DirectionProp, RosterSyncSlot, StringsChange,
};

/// [`ToggleGroup`] 的值来源：非受控初始按下键集合或受控字符串列表读源。
#[derive(Clone, Debug)]
pub struct ToggleGroupValue(ToggleGroupValueSource);

#[derive(Clone, Debug)]
enum ToggleGroupValueSource {
    Uncontrolled(Vec<String>),
    Controlled(Read<Vec<String>>),
}

impl Default for ToggleGroupValue {
    fn default() -> Self {
        Self(ToggleGroupValueSource::Uncontrolled(Vec::new()))
    }
}

impl ToggleGroupValue {
    /// 单选便捷初始值。
    pub fn single(value: impl Into<String>) -> Self {
        Self(ToggleGroupValueSource::Uncontrolled(vec![value.into()]))
    }

    /// 受控按下键列表读源。
    pub fn controlled(values: impl Into<Read<Vec<String>>>) -> Self {
        Self(ToggleGroupValueSource::Controlled(values.into()))
    }

    fn is_controlled(&self) -> bool {
        matches!(self.0, ToggleGroupValueSource::Controlled(_))
    }

    fn read_once(&self) -> Vec<String> {
        match &self.0 {
            ToggleGroupValueSource::Uncontrolled(v) => v.clone(),
            ToggleGroupValueSource::Controlled(r) => r.clone().read_once().unwrap_or_default(),
        }
    }

    fn read_tracked(&self) -> Vec<String> {
        match &self.0 {
            ToggleGroupValueSource::Uncontrolled(v) => v.clone(),
            ToggleGroupValueSource::Controlled(r) => r.clone().read_tracked().unwrap_or_default(),
        }
    }
}

impl From<Vec<String>> for ToggleGroupValue {
    fn from(values: Vec<String>) -> Self {
        Self(ToggleGroupValueSource::Uncontrolled(values))
    }
}

impl From<&[&str]> for ToggleGroupValue {
    fn from(values: &[&str]) -> Self {
        Self(ToggleGroupValueSource::Uncontrolled(
            values.iter().map(|s| (*s).to_owned()).collect(),
        ))
    }
}

impl From<Once<Vec<String>>> for ToggleGroupValue {
    fn from(values: Once<Vec<String>>) -> Self {
        Self::from(values.into_inner())
    }
}

impl From<Signal<Vec<String>>> for ToggleGroupValue {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self::controlled(Read::from(signal))
    }
}

impl From<Memo<Vec<String>>> for ToggleGroupValue {
    fn from(memo: Memo<Vec<String>>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<Vec<String>>> for ToggleGroupValue {
    fn from(read: Read<Vec<String>>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

/// [`ToggleGroup`] 命令式控制器（镜像 `@ui-sdk` `createToggleGroupController()`）。
#[derive(Clone, Default)]
pub struct ToggleGroupController {
    inner: ControllerSlot<ToggleGroupCore>,
}

impl fmt::Debug for ToggleGroupController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToggleGroupController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl ToggleGroupController {
    /// 创建尚未绑定的切换组控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的切换组。
    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// 读取当前按下的值列表（按成员文档序）。
    pub fn values(&self) -> Option<Vec<String>> {
        Some(self.inner.get()?.current_values())
    }

    /// 查询某键当前是否被按下。
    pub fn is_pressed(&self, value: &str) -> bool {
        self.inner
            .get()
            .is_some_and(|core| core.current_values().iter().any(|v| v == value))
    }

    /// 命令式设置按下值集合（`&[]` 在 `deselectable = false` 时同样允许清空）。
    pub fn set_values(&self, values: &[String]) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.set_values(
            values,
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
        )
    }

    /// 命令式切换指定成员。
    pub fn toggle(&self, value: &str) -> bool {
        let Some(core) = self.inner.get() else {
            return false;
        };
        core.press_item(
            value,
            None,
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
        )
    }

    /// 将焦点移动到指定成员，或当前持有组 tab stop 的成员。
    pub fn focus(&self, value: Option<&str>) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.focus_item(value)
    }

    fn attach(&self, core: &Rc<ToggleGroupCore>) -> u64 {
        self.inner.attach(core)
    }

    fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

struct RegisteredToggleItem {
    id: u64,
    value: String,
    element: ElementRef,
    disabled: BoolProp,
    on_pressed_change: Option<BoolChange>,
    owner: Owner,
}

struct TransitionGuard<'a>(&'a Cell<bool>);

impl<'a> TransitionGuard<'a> {
    fn enter(flag: &'a Cell<bool>) -> Option<Self> {
        if flag.get() {
            return None;
        }
        flag.set(true);
        Some(Self(flag))
    }
}

impl Drop for TransitionGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

pub(super) struct ToggleGroupCore {
    owner: Option<Owner>,
    pub(super) root: ElementRef,
    source: ToggleGroupValue,
    local_values: Signal<Vec<String>>,
    /// 缓存的响应式值读源（仅持有 `Weak<ToggleGroupCore>`，无循环引用且跨阶段安全）。
    values_read: OnceCell<Read<Vec<String>>>,
    /// 按成员键缓存的响应式按下读源（闭包仅持有 `Weak<ToggleGroupCore>`，无循环引用且跨阶段安全）。
    pressed_reads: RefCell<BTreeMap<String, Read<bool>>>,
    /// 成员与 tab stop 变更修订号，驱动各成员 `tab-index` 响应式更新。
    stop_version: Signal<u64>,
    /// 挂载/卸载期纯本地递增的成员列表代际（不触碰 Signal::set，避免挂载/cleanup 期违例）。
    roster_epoch: Cell<u64>,
    /// 最近一次已同步到视图派生的成员列表代际（仅由 `flush_roster_sync` 推进）。
    synced_epoch: Cell<u64>,
    /// 用户是否已显式聚焦或交互过；为 `false` 时初始 tab stop 优先落到首个已按下的启用项。
    has_explicit_stop: Cell<bool>,
    /// 组级状态转换重入守卫：回调内重入 `press_item`/`set_values` 一律按 fail-closed 拒绝。
    in_transition: Cell<bool>,
    pub(super) multiple: bool,
    deselectable: bool,
    pub(super) disabled: BoolProp,
    pub(super) disabled_read: Read<bool>,
    pub(super) orientation: ToggleGroupOrientation,
    pub(super) direction: DirectionProp,
    loop_focus: bool,
    on_value_change: Option<StringsChange>,
    next_id: RefCell<u64>,
    items: RefCell<Vec<RegisteredToggleItem>>,
    model: RefCell<ToggleGroupModel>,
    roster_sync: RosterSyncSlot,
}

struct ToggleRosterSyncSource {
    core: Weak<ToggleGroupCore>,
    due: bool,
}

impl DeadlineSource for ToggleRosterSyncSource {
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

impl ToggleGroupCore {
    #[allow(
        clippy::too_many_arguments,
        reason = "builder consolidates all toggle group configuration into one setup struct"
    )]
    fn new(
        value: ToggleGroupValue,
        multiple: bool,
        deselectable: bool,
        disabled: BoolProp,
        orientation: ToggleGroupOrientation,
        direction: DirectionProp,
        loop_focus: bool,
        on_value_change: Option<StringsChange>,
    ) -> Self {
        let initial = value.read_once();
        let config = ToggleGroupConfig {
            multiple,
            deselectable,
            disabled: disabled.read_once_or(true),
            orientation,
            loop_focus,
        };
        let model = ToggleGroupModel::new(config, Vec::new(), initial.clone());
        let disabled_read = disabled.as_fail_closed_read();
        Self {
            owner: mount_cx().ok().map(|cx| cx.owner()),
            root: element_ref(),
            source: value,
            local_values: signal(initial),
            values_read: OnceCell::new(),
            pressed_reads: RefCell::new(BTreeMap::new()),
            stop_version: signal(0),
            roster_epoch: Cell::new(0),
            synced_epoch: Cell::new(0),
            has_explicit_stop: Cell::new(false),
            in_transition: Cell::new(false),
            multiple,
            deselectable,
            disabled,
            disabled_read,
            orientation,
            direction,
            loop_focus,
            on_value_change,
            next_id: RefCell::new(1),
            items: RefCell::new(Vec::new()),
            model: RefCell::new(model),
            roster_sync: RosterSyncSlot::default(),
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

    fn active_item_props(&self) -> Vec<(String, BoolProp)> {
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.owner.is_being_replaced())
            .map(|item| (item.value.clone(), item.disabled.clone()))
            .collect()
    }

    fn active_item_callbacks(&self) -> Vec<(String, BoolProp, Option<BoolChange>)> {
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.owner.is_being_replaced())
            .map(|item| {
                (
                    item.value.clone(),
                    item.disabled.clone(),
                    item.on_pressed_change.clone(),
                )
            })
            .collect()
    }

    fn current_config(&self) -> ToggleGroupConfig {
        ToggleGroupConfig {
            multiple: self.multiple,
            deselectable: self.deselectable,
            disabled: self.disabled.read_once_or(true),
            orientation: self.orientation,
            loop_focus: self.loop_focus,
        }
    }

    fn behavior_items(&self) -> Vec<BehaviorToggleGroupItem> {
        self.active_item_props()
            .into_iter()
            .map(|(value, disabled)| {
                BehaviorToggleGroupItem::new(value).disabled(disabled.read_once_or(true))
            })
            .collect()
    }

    fn normalize_registered(&self, raw: Vec<String>) -> Vec<String> {
        self.sync_document_order();
        let active_values: Vec<String> = self
            .items
            .borrow()
            .iter()
            .filter(|item| !item.owner.is_being_replaced())
            .map(|item| item.value.clone())
            .collect();
        if active_values.is_empty() {
            return raw;
        }
        let mut out = Vec::with_capacity(raw.len());
        for value in active_values {
            if raw.iter().any(|v| v == &value) && !out.iter().any(|v| v == &value) {
                out.push(value);
                if !self.multiple {
                    break;
                }
            }
        }
        out
    }

    pub(super) fn current_values(&self) -> Vec<String> {
        let raw = if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.local_values.try_get_once().unwrap_or_default()
        };
        self.normalize_registered(raw)
    }

    pub(super) fn values_tracked(&self) -> Vec<String> {
        self.root.track_subtree_structure();
        let _ = self.stop_version.try_get();
        let raw = if self.source.is_controlled() {
            self.source.read_tracked()
        } else {
            self.local_values.try_get().unwrap_or_default()
        };
        self.normalize_registered(raw)
    }

    fn active_element(&self, value: &str) -> Option<ElementRef> {
        self.items
            .borrow()
            .iter()
            .find(|item| !item.owner.is_being_replaced() && item.value == value)
            .map(|item| item.element)
    }

    fn update_model(
        &self,
        config: ToggleGroupConfig,
        b_items: Vec<BehaviorToggleGroupItem>,
        vals: Vec<String>,
    ) {
        let mut model = self.model.borrow_mut();
        if !self.has_explicit_stop.get() {
            *model = ToggleGroupModel::new(config, b_items, vals);
        } else {
            model.set_config(config);
            model.set_items(b_items);
            model.sync_value(&vals);
        }
    }

    fn sync_model(&self) {
        self.sync_document_order();
        self.update_model(
            self.current_config(),
            self.behavior_items(),
            self.current_values(),
        );
    }

    fn bump_stop(&self) {
        if let Ok(v) = self.stop_version.try_get_once() {
            self.stop_version.set(v.wrapping_add(1));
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
            self.sync_model();
            self.bump_stop();
        }
    }

    pub(super) fn register(
        &self,
        value: String,
        element: ElementRef,
        disabled: BoolProp,
        on_pressed_change: Option<BoolChange>,
        owner: Owner,
    ) -> Result<u64, MountError> {
        if value.is_empty() {
            return Err(MountError::Component("Toggle"));
        }
        {
            let items = self.items.borrow();
            if items
                .iter()
                .any(|item| item.value == value && !item.owner.is_being_replaced())
            {
                return Err(MountError::Component("Toggle"));
            }
        }
        let id = {
            let mut next = self.next_id.borrow_mut();
            let id = *next;
            *next = id.wrapping_add(1);
            id
        };
        self.items.borrow_mut().push(RegisteredToggleItem {
            id,
            value,
            element,
            disabled,
            on_pressed_change,
            owner,
        });
        self.roster_epoch
            .set(self.roster_epoch.get().wrapping_add(1));
        self.notify_roster_changed();
        Ok(id)
    }

    pub(super) fn unregister(&self, id: u64) {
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

    pub(super) fn tab_stop_tracked(&self) -> Option<String> {
        self.root.track_subtree_structure();
        let _ = self.stop_version.try_get();
        let group_disabled = self.disabled.current_or(true);
        let vals = self.values_tracked();
        // 先克隆并释放 `items` 借用，再求值各成员的 `disabled` 读源，避免依赖本组
        // `is_pressed`/`values` 的用户 memo 回调重入 `sync_document_order()` 触发 `BorrowMutError`。
        let item_props = self.active_item_props();
        let b_items: Vec<BehaviorToggleGroupItem> = item_props
            .into_iter()
            .map(|(value, disabled)| {
                BehaviorToggleGroupItem::new(value).disabled(disabled.current_or(true))
            })
            .collect();
        let config = ToggleGroupConfig {
            multiple: self.multiple,
            deselectable: self.deselectable,
            disabled: group_disabled,
            orientation: self.orientation,
            loop_focus: self.loop_focus,
        };
        self.update_model(config, b_items, vals);
        self.model.borrow().tab_stop().map(str::to_owned)
    }

    fn tab_stop_once(&self) -> Option<String> {
        self.sync_model();
        self.model.borrow().tab_stop().map(str::to_owned)
    }

    pub(super) fn press_item(
        &self,
        value: &str,
        requested_pressed: Option<bool>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        let Some(_transition) = TransitionGuard::enter(&self.in_transition) else {
            return false;
        };
        self.sync_model();
        let Some((item_disabled, item_handler)) = ({
            let items = self.items.borrow();
            items
                .iter()
                .find(|it| !it.owner.is_being_replaced() && it.value == value)
                .map(|it| (it.disabled.clone(), it.on_pressed_change.clone()))
        }) else {
            return false;
        };
        if self.disabled.read_once_or(true) || item_disabled.read_once_or(true) {
            return false;
        }

        let currently_pressed = self.model.borrow().is_pressed(value);
        let desired_pressed = requested_pressed.unwrap_or(!currently_pressed);
        if desired_pressed == currently_pressed {
            return false;
        }
        if !desired_pressed && !self.multiple && !self.deselectable {
            return false;
        }

        let resolved_source = resolve_source(reason, source, None);
        // 1. 成员自己的 on_pressed_change 先运行，取消或重入失败则中止整个组变更。
        if let Some(handler) = item_handler {
            let item_reason = if reason == ChangeReason::ItemPress {
                ChangeReason::Press
            } else {
                reason
            };
            let item_details = ChangeDetails::new(item_reason, resolved_source);
            if !handler.emit(desired_pressed, item_details.clone()) || item_details.is_canceled() {
                return false;
            }
            self.sync_model();
            // 若成员回调已同步更新受控组值到目标态，不得再次调用 press() 反向翻转。
            let post_item_disabled = {
                let items = self.items.borrow();
                items
                    .iter()
                    .find(|it| !it.owner.is_being_replaced() && it.value == value)
                    .map(|it| it.disabled.clone())
            };
            let still_enabled = !self.disabled.read_once_or(true)
                && post_item_disabled.is_some_and(|prop| !prop.read_once_or(true));
            if !still_enabled {
                return false;
            }
            if self.model.borrow().is_pressed(value) == desired_pressed {
                self.model.borrow_mut().note_focus(value);
                self.has_explicit_stop.set(true);
                self.bump_stop();
                return true;
            }
        }

        // 2. 用克隆模型计算下一组值，先在锁外执行组回调再提交。
        let candidate = {
            let mut probe = self.model.borrow().clone();
            probe.press(value, resolved_source)
        };
        let Some(change) = candidate else {
            return false;
        };
        let group_details = ChangeDetails::new(reason, resolved_source);
        if let Some(handler) = &self.on_value_change
            && (!handler.emit(change.values.clone(), group_details.clone())
                || group_details.is_canceled())
        {
            return false;
        }
        {
            let mut model = self.model.borrow_mut();
            let _ = model.press(value, resolved_source);
        }
        self.has_explicit_stop.set(true);
        if !self.source.is_controlled() {
            self.local_values.set(change.values);
        }
        self.bump_stop();
        true
    }

    fn set_values(
        &self,
        values: &[String],
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        let Some(_transition) = TransitionGuard::enter(&self.in_transition) else {
            return false;
        };
        if self.disabled.read_once_or(true) {
            return false;
        }
        self.sync_model();
        let before = self.current_values();
        let resolved_source = resolve_source(reason, source, None);
        let candidate = {
            let mut probe = self.model.borrow().clone();
            probe.set_value(values, reason, resolved_source)
        };
        let Some(mut change) = candidate else {
            return false;
        };
        // 拒绝借命令式写入口修改禁用成员的按下态；先释放 items 借用再求值读源。
        let item_snapshots = self.active_item_callbacks();
        let mut changed_keys: Vec<(String, bool)> = Vec::new();
        let mut changed_callbacks: Vec<(String, bool, BoolChange)> = Vec::new();
        for (value, disabled, handler) in item_snapshots {
            let was = before.iter().any(|v| v == &value);
            let will = change.values.iter().any(|v| v == &value);
            if was != will {
                if disabled.read_once_or(true) {
                    return false;
                }
                changed_keys.push((value.clone(), will));
                if let Some(cb) = handler {
                    changed_callbacks.push((value, will, cb));
                }
            }
        }
        // 成员 on_pressed_change 按文档序先于组 on_value_change 运行；
        // 每次派发前重验组/成员存活与禁用门控，取消、重入、新禁用或未通知成员变更均 fail-closed 中止。
        if !changed_callbacks.is_empty() {
            let mut notified_keys: Vec<String> = Vec::new();
            for (key, will, handler) in changed_callbacks {
                if self.disabled.read_once_or(true) {
                    return false;
                }
                let item_disabled = {
                    let items = self.items.borrow();
                    items
                        .iter()
                        .find(|it| !it.owner.is_being_replaced() && it.value == key)
                        .map(|it| it.disabled.clone())
                };
                if item_disabled.is_none_or(|prop| prop.read_once_or(true)) {
                    return false;
                }
                // 前序成员回调已把受控值同步收敛到目标态时跳过重复派发。
                if self.current_values().iter().any(|v| v == &key) == will {
                    continue;
                }
                let item_details = ChangeDetails::new(reason, resolved_source);
                if !handler.emit(will, item_details.clone()) || item_details.is_canceled() {
                    return false;
                }
                notified_keys.push(key);
                if self.disabled.read_once_or(true) {
                    return false;
                }
            }
            self.sync_model();
            let post_items = self.active_item_callbacks();
            let newly_blocked = changed_keys.iter().any(|(key, _)| {
                post_items
                    .iter()
                    .find(|(v, _, _)| v == key)
                    .is_none_or(|(_, dis, _)| dis.read_once_or(true))
            });
            if newly_blocked {
                return false;
            }
            let post_before = self.current_values();
            if post_before == change.values {
                self.has_explicit_stop.set(true);
                self.bump_stop();
                return true;
            }
            let Some(next_change) = ({
                let mut probe = self.model.borrow().clone();
                probe.set_value(values, reason, resolved_source)
            }) else {
                return false;
            };
            // 检查回调后实际发生状态跃迁的所有存活成员：不得无声改写新禁用或未走过回调的第三方成员。
            for (v, dis, handler) in &post_items {
                let was = post_before.iter().any(|k| k == v);
                let will = next_change.values.iter().any(|k| k == v);
                if was != will {
                    if dis.read_once_or(true) {
                        return false;
                    }
                    if handler.is_some() && !notified_keys.iter().any(|k| k == v) {
                        return false;
                    }
                }
            }
            change = next_change;
        }
        let details = ChangeDetails::new(reason, resolved_source);
        if let Some(handler) = &self.on_value_change
            && (!handler.emit(change.values.clone(), details.clone()) || details.is_canceled())
        {
            return false;
        }
        {
            let mut model = self.model.borrow_mut();
            let _ = model.set_value(values, reason, resolved_source);
        }
        self.has_explicit_stop.set(true);
        if !self.source.is_controlled() {
            self.local_values.set(change.values);
        }
        self.bump_stop();
        true
    }

    pub(super) fn note_focus(&self, value: &str) {
        self.sync_model();
        let changed = {
            let mut model = self.model.borrow_mut();
            let before = model.tab_stop().map(str::to_owned);
            model.note_focus(value);
            self.has_explicit_stop.set(true);
            let after = model.tab_stop().map(str::to_owned);
            before != after
        };
        if changed {
            self.bump_stop();
        }
    }

    pub(super) fn handle_key(&self, current_value: &str, key: Key) -> bool {
        self.sync_model();
        let is_rtl = self.direction.is_rtl_once();
        let target_val = self
            .model
            .borrow_mut()
            .handle_key(current_value, key, is_rtl);
        let Some(target_val) = target_val else {
            return false;
        };
        let target_el = self.active_element(&target_val);
        self.has_explicit_stop.set(true);
        self.bump_stop();
        if let Some(el) = target_el {
            let _ = el.focus();
        }
        true
    }

    fn focus_item(&self, value: Option<&str>) -> Result<(), ElementRefError> {
        let target_val = match value {
            Some(v) => Some(v.to_owned()),
            None => self.tab_stop_once(),
        };
        let Some(target_val) = target_val else {
            return Err(ElementRefError::Unbound);
        };
        self.active_element(&target_val)
            .ok_or(ElementRefError::Unbound)?
            .focus()
    }
}

/// 显式类型化切换按钮组上下文（ADR-0066）：在 [`ToggleGroup`] 与组内 [`super::Toggle`] 之间
/// 共享按下集合、单选/多选策略与 roving tab stop；`Copy` 句柄随 owner 自动释放。
#[derive(Clone, Copy)]
pub struct ToggleGroupContext {
    slot: ContextSlot<ToggleGroupCore>,
}

impl fmt::Debug for ToggleGroupContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let core = self.slot.get();
        f.debug_struct("ToggleGroupContext")
            .field("values", &core.as_ref().map(|c| c.current_values()))
            .field("multiple", &core.as_ref().map(|c| c.multiple))
            .field("orientation", &core.as_ref().map(|c| c.orientation))
            .finish()
    }
}

impl ToggleGroupContext {
    /// 以初始/受控值构造默认切换组上下文（单选、可反选、水平、LTR、循环）。
    pub fn new(value: impl Into<ToggleGroupValue>) -> Self {
        Self::builder(value).build()
    }

    /// 构造器入口。
    pub fn builder(value: impl Into<ToggleGroupValue>) -> ToggleGroupContextBuilder {
        ToggleGroupContextBuilder {
            value: value.into(),
            multiple: false,
            deselectable: true,
            disabled: BoolProp::default(),
            orientation: ToggleGroupOrientation::Horizontal,
            direction: DirectionProp::default(),
            loop_focus: true,
            on_value_change: None,
        }
    }

    pub(super) fn core(self) -> Option<Rc<ToggleGroupCore>> {
        self.slot.get()
    }

    /// 响应式读取当前按下的值列表。
    pub fn values(&self) -> Read<Vec<String>> {
        self.slot
            .get()
            .and_then(|c| c.values_read.get().cloned())
            .unwrap_or_else(|| Read::Static(Vec::new()))
    }

    /// 判断指定键当前是否被按下（挂载期缓存响应式读源，事件/非挂载阶段零分配无错误返回当前值）。
    pub fn is_pressed(&self, value: impl Into<String>) -> Read<bool> {
        let Some(core) = self.slot.get() else {
            return Read::Static(false);
        };
        let target = value.into();
        if let Some(cached) = core.pressed_reads.borrow().get(&target) {
            return cached.clone();
        }
        if mount_cx().is_ok()
            && let Some(owner) = core.owner
        {
            let weak = Rc::downgrade(&core);
            let key = target.clone();
            if let Ok(m) = memo_in(owner, move || {
                weak.upgrade()
                    .is_some_and(|c| c.values_tracked().iter().any(|v| v == &key))
            }) {
                let read = Read::from(m);
                core.pressed_reads.borrow_mut().insert(target, read.clone());
                return read;
            }
        }
        Read::Static(core.values_tracked().iter().any(|v| v == &target))
    }

    /// 是否允许同时按下多个项。
    pub fn is_multiple(&self) -> bool {
        self.slot.get().is_some_and(|c| c.multiple)
    }

    /// 组级排列方向。
    pub fn orientation(&self) -> ToggleGroupOrientation {
        self.slot
            .get()
            .map_or(ToggleGroupOrientation::Horizontal, |c| c.orientation)
    }

    /// 组级禁用读源（源故障时 fail-closed 投影为 `true`）。
    pub fn disabled(&self) -> Read<bool> {
        self.slot
            .get()
            .map_or(Read::Static(true), |c| c.disabled_read.clone())
    }
}

/// [`ToggleGroupContext`] 的流式构造器。
#[derive(Clone, Debug)]
pub struct ToggleGroupContextBuilder {
    value: ToggleGroupValue,
    multiple: bool,
    deselectable: bool,
    disabled: BoolProp,
    orientation: ToggleGroupOrientation,
    direction: DirectionProp,
    loop_focus: bool,
    on_value_change: Option<StringsChange>,
}

impl ToggleGroupContextBuilder {
    /// 是否允许多选（默认 `false`）。
    #[must_use]
    pub const fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 单选模式下是否允许点击反选最后一项（默认 `true`）。
    #[must_use]
    pub const fn deselectable(mut self, deselectable: bool) -> Self {
        self.deselectable = deselectable;
        self
    }

    /// 整组禁用态（组内项保持 `aria-disabled` 可发现聚焦）。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 排列与方向键轴（默认水平）。
    #[must_use]
    pub const fn orientation(mut self, orientation: ToggleGroupOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// 文本方向（支持静态 [`zenui_style::Direction`] 或响应式读源；RTL 交换左右方向键）。
    #[must_use]
    pub fn direction(mut self, direction: impl Into<DirectionProp>) -> Self {
        self.direction = direction.into();
        self
    }

    /// 方向键是否在首尾循环（默认 `true`）。
    #[must_use]
    pub const fn loop_focus(mut self, loop_focus: bool) -> Self {
        self.loop_focus = loop_focus;
        self
    }

    /// 组值变更回调（可调用 `details.cancel()` 阻止变更）。
    #[must_use]
    pub fn on_value_change(mut self, handler: impl Into<StringsChange>) -> Self {
        self.on_value_change = Some(handler.into());
        self
    }

    /// 完成构建并绑定到当前组件 owner。
    pub fn build(self) -> ToggleGroupContext {
        let core = Rc::new(ToggleGroupCore::new(
            self.value,
            self.multiple,
            self.deselectable,
            self.disabled,
            self.orientation,
            self.direction,
            self.loop_focus,
            self.on_value_change,
        ));
        let weak = Rc::downgrade(&core);
        let cached_values = Read::from(memo(move || {
            weak.upgrade().map_or_else(Vec::new, |c| c.values_tracked())
        }));
        let _ = core.values_read.set(cached_values);
        ToggleGroupContext {
            slot: ContextSlot::from_rc(core),
        }
    }
}

pub(super) fn orientation_attrs(
    orientation: ToggleGroupOrientation,
) -> (&'static str, &'static str) {
    match orientation {
        ToggleGroupOrientation::Horizontal => ("horizontal", "data-horizontal"),
        ToggleGroupOrientation::Vertical => ("vertical", "data-vertical"),
    }
}

/// 纯无样式切换按钮组容器（`role="group"`、`data-orientation`、`data-horizontal`/`data-vertical`、`data-disabled`）。
#[component(root = ::zenui_runtime)]
pub fn ToggleGroup(
    context: ToggleGroupContext,
    #[optional] controller: Option<ToggleGroupController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .slot
        .get()
        .ok_or(MountError::Component("ToggleGroup"))?;
    let mut cx = mount_cx()?;
    let reg = cx.register_deadline_source(ToggleRosterSyncSource {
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
    let (orient_str, orient_flag) = orientation_attrs(core.orientation);
    // 注：不发射 `aria-orientation`（ARIA 规范不允许在 role="group" 上声明 aria-orientation），
    // 只写 data-orientation 与 data-horizontal/data-vertical 供样式配方命中。
    let mut part = PartContext::new()
        .bind(core.root)
        .attr(semantic_role(Role::Group))
        .attr(attr("data-orientation", orient_str))
        .attr(attr(orient_flag, Read::Static(true)));
    if !core.direction.is_static_ltr() {
        part = part.attr(keyed_attr(
            "dir",
            AttrKey::Dir,
            core.direction.as_dir_attr_read(),
        ));
    }
    if !core.disabled.is_static_false() {
        part = part.attr(attr("data-disabled", core.disabled_read.clone()));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

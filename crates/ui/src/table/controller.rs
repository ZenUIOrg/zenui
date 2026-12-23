//! 表格适配器：选择模型、roving 行为与视图事件的唯一组合点。
//!
//! 选择值、active 与 anchor 只属于 C04 的 [`SelectionModel`]；组内唯一活动
//! 位置与 typeahead 只属于 C03 的 [`RovingBehavior`]。适配器把指针、键盘与
//! 辅助技术输入翻译成两类行为事件，把焦点与业务回调落到元素引用，并在事件
//! 边界收敛受控值。它不渲染，也不读取几何。
//!
//! 行来自调用方的通用行 Store；窗口化 `For` 只挂载可见行，适配器按稳定行键
//! 而不是行元素保存状态。行元素按需挂载到 [`TableInner::mounted`] 映射，
//! 键盘目标落在窗口外时只移动 active 与选择，不伪造不存在的元素。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeReason, ChangeSource, Command, RuntimeClock,
    resolve_source,
};
use zenui_behavior::roving::{RovingAxis, RovingBehavior, RovingConfig, RovingEvent, RovingItem};
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionOutcome,
    SelectionUpdate,
};
use zenui_core::model::RowId;
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, Key, KeyEvent, MountError, Read, Signal, mount_cx,
    on_cleanup, signal,
};
use zenui_style::TextAlign;
use zenui_view::Modifiers;

use super::entry::{TableColumnWidth, TableRow, TableRowKey, row_text};
use super::options::{TableActivate, TableOptions, TableSelection, TableSelectionChange};
use super::{TableColumn, TableStore};

/// 校验并冻结的一列；表头与正文行共用。
#[derive(Clone, Debug)]
pub(crate) struct ColumnSpec {
    pub(crate) label: String,
    pub(crate) width: TableColumnWidth,
    pub(crate) align: TextAlign,
    pub(crate) row_header: bool,
}

/// 一个已启用成员的静态快照，用于 typeahead 与禁用门。
#[derive(Clone, Debug)]
pub(crate) struct RowInfo {
    pub(crate) key: TableRowKey,
    pub(crate) label: String,
    pub(crate) disabled: bool,
}

/// 渲染读取的轻量视图；只在小字段上建立响应式依赖。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TableView {
    pub(crate) active: Option<TableRowKey>,
    pub(crate) selected: Vec<TableRowKey>,
    pub(crate) order: Vec<TableRowKey>,
}

impl TableView {
    pub(crate) fn is_selected(&self, key: TableRowKey) -> bool {
        self.selected.contains(&key)
    }

    pub(crate) fn is_odd(&self, key: TableRowKey) -> bool {
        self.order
            .iter()
            .position(|candidate| *candidate == key)
            .is_some_and(|index| index % 2 == 1)
    }
}

/// 表格适配器的组合根；行工厂与事件处理器共享同一份 Rc。
pub(crate) struct TableInner {
    pub(crate) view: Signal<TableView>,
    snapshot: RefCell<TableView>,
    model: RefCell<SelectionModel<TableRowKey>>,
    host: RefCell<BehaviorHost<Command<TableRowKey>, RuntimeClock>>,
    key: BehaviorKey<RovingBehavior<TableRowKey>>,
    pub(crate) store: TableStore,
    info: RefCell<Vec<RowInfo>>,
    membership: RefCell<Vec<(RowId, TableRowKey, bool)>>,
    key_index: RefCell<HashMap<TableRowKey, usize>>,
    mounted: Rc<RefCell<HashMap<TableRowKey, ElementRef>>>,
    selected_source: TableSelection,
    on_select: TableSelectionChange,
    on_activate: TableActivate,
    multiple: bool,
    disabled: crate::control::BoolProp,
    read_only: crate::control::BoolProp,
    loading: crate::control::BoolProp,
    page_size: usize,
    pub(crate) columns: Vec<ColumnSpec>,
    pub(crate) row_height: zenui_style::Length,
    pub(crate) body_max_height: zenui_style::Length,
    pub(crate) label: Read<String>,
    pub(crate) label_name: String,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
    pub(crate) empty_at_mount: bool,
    suppressed_focus: Cell<Option<TableRowKey>>,
    focused: Cell<Option<TableRowKey>>,
}

fn build_columns(columns: Vec<TableColumn>) -> Result<Vec<ColumnSpec>, MountError> {
    if columns.is_empty() {
        return Err(MountError::Component("a table needs at least one column"));
    }
    let mut keys = std::collections::HashSet::new();
    let mut specs = Vec::with_capacity(columns.len());
    for column in columns {
        let key = column.key().trim().to_owned();
        let label = column.label().trim().to_owned();
        if key.is_empty() {
            return Err(MountError::Component(
                "a table column key must not be empty",
            ));
        }
        if label.is_empty() {
            return Err(MountError::Component(
                "a table column label must not be empty",
            ));
        }
        if !keys.insert(key.clone()) {
            return Err(MountError::Component("table column keys must be unique"));
        }
        if let TableColumnWidth::Fixed(width) = column.column_width() {
            let resolved = width.resolve(16.0);
            if !resolved.is_finite() || resolved <= 0.0 {
                return Err(MountError::Component(
                    "a fixed table column width must be positive",
                ));
            }
        }
        specs.push(ColumnSpec {
            label,
            width: column.column_width(),
            align: column.alignment(),
            row_header: column.is_row_header(),
        });
    }
    Ok(specs)
}

fn dedupe(keys: Vec<TableRowKey>) -> Vec<TableRowKey> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter().filter(|key| seen.insert(*key)).collect()
}

/// 构建表格；受控初值以父级 signal 为准，单选模式拒绝多个不同键。
pub(crate) fn mount(
    store: TableStore,
    columns: Vec<TableColumn>,
    selected: TableSelection,
    label: Read<String>,
    options: TableOptions,
    on_select: TableSelectionChange,
    on_activate: TableActivate,
) -> Result<Rc<TableInner>, MountError> {
    let columns = build_columns(columns)?;
    let label_name = label
        .clone()
        .read_once()
        .map_err(|_| MountError::Component("a table label must resolve at mount"))?;
    if label_name.trim().is_empty() {
        return Err(MountError::Component("a table label must not be empty"));
    }
    let row_height = options.row_height.resolve(16.0);
    if !row_height.is_finite() || row_height <= 0.0 {
        return Err(MountError::Component("a table row height must be positive"));
    }
    let body_max_height = options.body_max_height.resolve(16.0);
    if !body_max_height.is_finite() || body_max_height <= 0.0 {
        return Err(MountError::Component(
            "a table body maximum height must be positive",
        ));
    }
    let initial = dedupe(selected.initial());
    if !options.multiple && initial.len() > 1 {
        return Err(MountError::Component(
            "a single-select table accepts at most one selected key",
        ));
    }
    let mut info = Vec::new();
    let mut membership = Vec::new();
    for id in store.ids() {
        let Some(row) = store.get(id) else {
            continue;
        };
        membership.push((id, row.key(), row.is_disabled()));
        info.push(RowInfo {
            key: row.key(),
            label: row_text(&row),
            disabled: row.is_disabled(),
        });
    }
    let key_index: HashMap<TableRowKey, usize> = info
        .iter()
        .enumerate()
        .map(|(index, row)| (row.key, index))
        .collect();
    let active = initial
        .iter()
        .find_map(|key| {
            key_index
                .get(key)
                .copied()
                .filter(|index| !info[*index].disabled)
        })
        .or_else(|| info.iter().position(|row| !row.disabled));
    let behavior = RovingBehavior::new(
        RovingConfig {
            preferred: active,
            wrap: false,
            typeahead_timeout: options.typeahead_timeout,
            ..RovingConfig::with_axis(RovingAxis::Vertical)
        },
        info.iter()
            .map(|row| RovingItem::with_disabled(row.key, row.label.clone(), row.disabled)),
    );
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("table behavior host is stopped or exhausted"))?;
    let mode = if options.multiple {
        SelectionMode::Multiple
    } else {
        SelectionMode::Single
    };
    let mut model = match selected.controlled() {
        Some(_) => SelectionModel::controlled(mode),
        None => SelectionModel::new(mode),
    };
    model.set_items(
        info.iter()
            .map(|row| SelectionItem::with_disabled(row.key, row.disabled)),
    );
    let update = model.set_selected(initial);
    if update.outcome() == SelectionOutcome::Unsupported {
        return Err(MountError::Component(
            "a single-select table accepts at most one selected key",
        ));
    }
    if let Some(index) = active {
        model.set_active(info[index].key);
    }
    let captured = TableView {
        active: model.active().copied(),
        selected: model.selected().to_vec(),
        order: info.iter().map(|row| row.key).collect(),
    };
    let view = signal(captured.clone());
    let empty_at_mount = info.is_empty();
    Ok(Rc::new(TableInner {
        view,
        snapshot: RefCell::new(captured),
        model: RefCell::new(model),
        host: RefCell::new(host),
        key,
        store,
        info: RefCell::new(info),
        membership: RefCell::new(membership),
        key_index: RefCell::new(key_index),
        mounted: Rc::new(RefCell::new(HashMap::new())),
        selected_source: selected,
        on_select,
        on_activate,
        multiple: options.multiple,
        disabled: options.disabled,
        read_only: options.read_only,
        loading: options.loading,
        page_size: options.page_size.max(1),
        columns,
        row_height: options.row_height,
        body_max_height: options.body_max_height,
        label,
        label_name,
        empty_text: options.empty_text,
        loading_text: options.loading_text,
        empty_at_mount,
        suppressed_focus: Cell::new(None),
        focused: Cell::new(None),
    }))
}

impl TableInner {
    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled.current_or(true)
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only.current_or(true)
    }

    pub(crate) fn disabled_read(&self) -> Read<bool> {
        self.disabled.as_read()
    }

    pub(crate) fn read_only_read(&self) -> Read<bool> {
        self.read_only.as_read()
    }

    pub(crate) fn loading_read(&self) -> Read<bool> {
        self.loading.as_read()
    }

    pub(crate) fn active_key(&self) -> Option<TableRowKey> {
        self.model.borrow().active().copied()
    }

    pub(crate) fn row_disabled(&self, key: TableRowKey) -> bool {
        self.key_index
            .borrow()
            .get(&key)
            .and_then(|index| self.info.borrow().get(*index).map(|row| row.disabled))
            .unwrap_or(false)
    }

    pub(crate) fn register_mounted(&self, key: TableRowKey, reference: ElementRef) {
        let mounted = Rc::clone(&self.mounted);
        mounted.borrow_mut().insert(key, reference);
        on_cleanup(move || {
            let mut mounted = mounted.borrow_mut();
            if mounted.get(&key) == Some(&reference) {
                mounted.remove(&key);
            }
        });
    }

    fn mounted_ref(&self, key: TableRowKey) -> Option<ElementRef> {
        self.mounted.borrow().get(&key).copied()
    }

    pub(crate) fn is_mounted(&self, key: TableRowKey) -> bool {
        self.mounted.borrow().contains_key(&key)
    }

    fn index_of(&self, key: TableRowKey) -> Option<usize> {
        self.key_index.borrow().get(&key).copied()
    }

    fn now(&self) -> Duration {
        self.host.borrow().now()
    }

    fn refresh(&self) {
        let (active, selected) = {
            let model = self.model.borrow();
            (model.active().copied(), model.selected().to_vec())
        };
        let order = self
            .info
            .borrow()
            .iter()
            .map(|row| row.key)
            .collect::<Vec<_>>();
        let next = TableView {
            active,
            selected,
            order,
        };
        let mut snapshot = self.snapshot.borrow_mut();
        if *snapshot != next {
            *snapshot = next.clone();
            self.view.set(next);
        }
    }

    /// 从 Store 重新读取成员与禁用标记；只在成员或禁用变化时重建行为成员。
    ///
    /// 单元格文本的更新由行字段绑定直接投影，不经过这里；typeahead 文本在
    /// 成员重建时刷新。
    fn sync_membership(&self) {
        let mut next = Vec::new();
        for id in self.store.ids() {
            let Some(key) = self.store.key_of(id) else {
                continue;
            };
            let disabled = self
                .store
                .with_row(id, TableRow::is_disabled)
                .unwrap_or(false);
            next.push((id, key, disabled));
        }
        if *self.membership.borrow() == next {
            return;
        }
        let mut info = Vec::with_capacity(next.len());
        let mut key_index = HashMap::with_capacity(next.len());
        for (index, (id, key, disabled)) in next.iter().enumerate() {
            key_index.insert(*key, index);
            let label = self
                .store
                .get(*id)
                .map_or_else(|| format!("Row {}", key.raw()), |row| row_text(&row));
            info.push(RowInfo {
                key: *key,
                label,
                disabled: *disabled,
            });
        }
        *self.membership.borrow_mut() = next;
        *self.key_index.borrow_mut() = key_index;
        *self.info.borrow_mut() = info;
        let model_items = self
            .info
            .borrow()
            .iter()
            .map(|row| SelectionItem::with_disabled(row.key, row.disabled))
            .collect::<Vec<_>>();
        self.model.borrow_mut().set_items(model_items);
        let roving_items = self
            .info
            .borrow()
            .iter()
            .map(|row| RovingItem::with_disabled(row.key, row.label.clone(), row.disabled))
            .collect::<Vec<_>>();
        self.host
            .borrow_mut()
            .dispatch(&self.key, RovingEvent::ItemsChanged(roving_items));
        self.refresh();
    }

    fn sync_controlled(&self) {
        let Some(source) = self.selected_source.controlled() else {
            return;
        };
        let changed = {
            let mut model = self.model.borrow_mut();
            model.set_selected(source.get()).changed()
        };
        if changed {
            self.refresh();
        }
    }

    fn remember_active(&self) {
        if let Some(key) = self.active_key()
            && let Some(index) = self.index_of(key)
        {
            self.host
                .borrow_mut()
                .dispatch(&self.key, RovingEvent::Focus(index));
        }
    }

    fn commit_or_cancel(
        &self,
        next_model: SelectionModel<TableRowKey>,
        selection_changed: bool,
        proposal: Vec<TableRowKey>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if selection_changed {
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            let value = if self.selected_source.controlled().is_some() {
                proposal
            } else {
                next_model.selected().to_vec()
            };
            self.on_select.call(value, details.clone());
            if details.is_canceled() {
                if self.selected_source.controlled().is_some() {
                    self.sync_controlled();
                }
                return false;
            }
        }
        *self.model.borrow_mut() = next_model;
        if selection_changed && self.selected_source.controlled().is_some() {
            self.sync_controlled();
        }
        true
    }

    fn settle(
        &self,
        next_model: SelectionModel<TableRowKey>,
        update: SelectionUpdate<TableRowKey>,
        before_active: Option<TableRowKey>,
        force_focus: Option<TableRowKey>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if !self.commit_or_cancel(
            next_model,
            update.selection_changed(),
            update.selection().to_vec(),
            reason,
            source,
        ) {
            return false;
        }
        self.remember_active();
        self.refresh();
        let after = self.active_key();
        let focus = force_focus.or_else(|| (after != before_active).then_some(after).flatten());
        if let Some(key) = focus {
            self.focus_key(key);
        }
        true
    }

    /// 聚焦当前已挂载的行元素并请求显露；窗口外的行没有元素，不伪造焦点。
    pub(crate) fn focus_key(&self, key: TableRowKey) {
        if self.focused.get() == Some(key) {
            return;
        }
        let Some(reference) = self.mounted_ref(key) else {
            return;
        };
        if reference.focus().is_ok() {
            self.suppressed_focus.set(Some(key));
            let _ = reference.scroll_into_view();
        }
    }

    pub(crate) fn row_focus(&self, key: TableRowKey) {
        self.focused.set(Some(key));
        if self.suppressed_focus.take() == Some(key) {
            return;
        }
        self.sync_membership();
        if self.is_disabled() {
            return;
        }
        let Some(index) = self.index_of(key) else {
            return;
        };
        if self
            .info
            .borrow()
            .get(index)
            .is_none_or(RowInfo::is_disabled)
        {
            return;
        }
        self.sync_controlled();
        self.host
            .borrow_mut()
            .dispatch(&self.key, RovingEvent::Focus(index));
        self.model.borrow_mut().set_active(key);
        self.refresh();
    }

    pub(crate) fn row_blur(&self) {
        // blur 与组件自己发起的 focus 是同一次焦点移动的两个事件：不在这里
        // 清掉抑制标记，否则紧随其后的焦点事件会被当成外部焦点。
        self.focused.set(None);
    }

    fn navigate(
        &self,
        motion: SelectionMove,
        modifiers: Modifiers,
        steps: usize,
        source: Option<ChangeSource>,
    ) -> Option<TableRowKey> {
        if self.is_disabled() {
            return self.active_key();
        }
        self.sync_membership();
        self.sync_controlled();
        if self.is_read_only() {
            self.move_read_only(motion, steps);
            let key = self.active_key();
            if let Some(key) = key {
                self.focus_key(key);
            }
            return key;
        }
        let before = self.active_key();
        let mut selection_changed = false;
        let mut proposal = Vec::new();
        let mut next_model = self.model.borrow().clone();
        for _ in 0..steps.max(1) {
            let update = next_model.apply(SelectionEvent::MoveActive { motion, modifiers });
            if update.selection_changed() {
                selection_changed = true;
                proposal = update.selection().to_vec();
            }
        }
        if !self.commit_or_cancel(
            next_model,
            selection_changed,
            proposal,
            ChangeReason::ListNavigation,
            source,
        ) {
            return self.active_key();
        }
        self.remember_active();
        self.refresh();
        let after = self.active_key();
        if after != before
            && let Some(key) = after
        {
            self.focus_key(key);
        }
        after
    }

    /// 只读导航：移动 active 但不改变选择；C03 仍是移动与禁用跳过的所有者。
    fn move_read_only(&self, motion: SelectionMove, steps: usize) {
        if let Some(key) = self.active_key()
            && let Some(index) = self.index_of(key)
        {
            self.host
                .borrow_mut()
                .dispatch(&self.key, RovingEvent::Focus(index));
        }
        let key = match motion {
            SelectionMove::First => Key::Home,
            SelectionMove::Last => Key::End,
            SelectionMove::Next => Key::ArrowDown,
            SelectionMove::Previous => Key::ArrowUp,
            _ => return,
        };
        let before = self.active_key();
        let mut target = before;
        for _ in 0..steps.max(1) {
            let commands = self
                .host
                .borrow_mut()
                .dispatch(&self.key, RovingEvent::Key(key))
                .into_commands();
            for command in commands {
                if let Command::Focus(key) = command {
                    target = Some(key);
                }
            }
        }
        let Some(target) = target else {
            return;
        };
        self.model.borrow_mut().set_active(target);
        self.refresh();
        if before != Some(target) {
            self.focus_key(target);
        }
    }

    fn activate_keyboard(&self, modifiers: Modifiers, enter: bool, source: Option<ChangeSource>) {
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let Some(key) = self.active_key() else {
            return;
        };
        let before = Some(key);
        let mut next_model = self.model.borrow().clone();
        let update = next_model.apply(SelectionEvent::Keyboard { key, modifiers });
        if !self.settle(
            next_model,
            update,
            before,
            Some(key),
            ChangeReason::ItemPress,
            source,
        ) {
            return;
        }
        if enter {
            self.on_activate.call(key);
        }
    }

    fn select_all(&self, source: Option<ChangeSource>) {
        if !self.multiple || self.is_disabled() || self.is_read_only() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let before = self.active_key();
        let mut next_model = self.model.borrow().clone();
        let update = next_model.select_all();
        self.settle(
            next_model,
            update,
            before,
            None,
            ChangeReason::ItemPress,
            source,
        );
    }

    fn typeahead(&self, text: String, source: Option<ChangeSource>) {
        if self.is_disabled() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let now = self.now();
        let commands = self
            .host
            .borrow_mut()
            .dispatch(&self.key, RovingEvent::Text { text, now })
            .into_commands();
        let target = commands.into_iter().find_map(|command| match command {
            Command::Focus(key) => Some(key),
            _ => None,
        });
        let Some(key) = target else {
            return;
        };
        let before = self.active_key();
        if self.multiple || self.is_read_only() {
            self.model.borrow_mut().set_active(key);
            self.refresh();
            self.focus_key(key);
        } else {
            let mut next_model = self.model.borrow().clone();
            let update = next_model.replace(key);
            if self.settle(
                next_model,
                update,
                before,
                None,
                ChangeReason::ListNavigation,
                source,
            ) {
                self.focus_key(key);
            }
        }
    }

    fn handle_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.alt() || self.loading.current() {
            return;
        }
        let source = Some(ChangeSource::Keyboard);
        match event.key() {
            Key::ArrowUp => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                self.navigate(SelectionMove::Previous, modifiers, 1, source);
            }
            Key::ArrowDown => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                self.navigate(SelectionMove::Next, modifiers, 1, source);
            }
            Key::PageUp => {
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                let key = self.navigate(SelectionMove::Previous, modifiers, self.page_size, source);
                if key.is_none_or(|key| self.is_mounted(key)) {
                    event.consume();
                }
            }
            Key::PageDown => {
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                let key = self.navigate(SelectionMove::Next, modifiers, self.page_size, source);
                if key.is_none_or(|key| self.is_mounted(key)) {
                    event.consume();
                }
            }
            Key::Home => {
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                let key = self.navigate(SelectionMove::First, modifiers, 1, source);
                if key.is_none_or(|key| self.is_mounted(key)) {
                    event.consume();
                }
            }
            Key::End => {
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                let key = self.navigate(SelectionMove::Last, modifiers, 1, source);
                if key.is_none_or(|key| self.is_mounted(key)) {
                    event.consume();
                }
            }
            Key::Space => {
                event.consume();
                if !event.repeat() {
                    self.activate_keyboard(modifiers, false, source);
                }
            }
            Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.activate_keyboard(modifiers, true, source);
                }
            }
            Key::Character(character) => {
                if modifiers.control() || modifiers.meta() {
                    if character.eq_ignore_ascii_case(&'a') {
                        event.consume();
                        self.select_all(source);
                    }
                    return;
                }
                event.consume();
                self.typeahead(character.to_string(), source);
            }
            _ => {}
        }
    }

    pub(crate) fn row_key(&self, event: &mut KeyEvent) {
        self.handle_key(event);
    }

    pub(crate) fn body_key(&self, event: &mut KeyEvent) {
        self.handle_key(event);
    }

    pub(crate) fn on_row_click(&self, event: &mut ClickEvent, key: TableRowKey) {
        event.consume();
        self.sync_membership();
        if self.is_disabled() || self.row_disabled(key) {
            return;
        }
        if event.click_count() >= 2 {
            self.sync_controlled();
            self.model.borrow_mut().set_active(key);
            self.refresh();
            self.focus_key(key);
            self.on_activate.call(key);
            return;
        }
        self.sync_controlled();
        if self.is_read_only() {
            self.model.borrow_mut().set_active(key);
            self.refresh();
            self.focus_key(key);
            return;
        }
        let before = self.active_key();
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        let mut next_model = self.model.borrow().clone();
        let update = next_model.apply(SelectionEvent::Pointer {
            key,
            modifiers: event.modifiers(),
        });
        self.settle(
            next_model,
            update,
            before,
            Some(key),
            ChangeReason::ItemPress,
            source,
        );
    }

    pub(crate) fn on_row_change(&self, event: &mut ChangeEvent, key: TableRowKey) {
        event.consume();
        self.sync_membership();
        if self.is_disabled() || self.is_read_only() || self.row_disabled(key) {
            return;
        }
        self.sync_controlled();
        let proposed = event.proposed();
        let selected = self.model.borrow().is_selected(&key);
        if proposed == selected {
            return;
        }
        if !proposed && !self.multiple {
            return;
        }
        let before = self.active_key();
        let source = Some(ChangeSource::of_input(event.source(), None));
        let mut next_model = self.model.borrow().clone();
        let update = next_model.apply(SelectionEvent::Toggle(key));
        self.settle(
            next_model,
            update,
            before,
            Some(key),
            ChangeReason::ItemPress,
            source,
        );
    }
}

impl RowInfo {
    fn is_disabled(&self) -> bool {
        self.disabled
    }
}

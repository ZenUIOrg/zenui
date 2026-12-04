//! 数据网格适配器：行选择、二维焦点、列状态、排序、编辑与拖拽会话。
//!
//! 行选择、active 与 anchor 只属于 C04 的 [`SelectionModel`]；typeahead 与
//! 行窗口内的 roving 位置只属于 C03 的 [`RovingBehavior`]；拖拽的捕获、
//! 阈值与取消只属于 C06 的 [`DragBehavior`]。适配器把这些行为、排序/列宽/
//! 列顺序的受控来源与渲染读源接在一起，并保持三条不变量：
//!
//! - 二维焦点以 `(行键, 列键)` 保存，真实焦点落在“槽位”元素上；槽位内容
//!   随水平窗口与列顺序变化，布局变化后适配器把焦点重新落到活动单元格的
//!   新槽位，因此焦点、活动格与视觉内容始终一致。
//! - 排序、列宽与列顺序都是纯状态；受控来源是唯一权威，手势只产生提案。
//!   排序把推导出的显示顺序写回 Store（Store 是行顺序的唯一权威），列顺序
//!   与列宽留在组件信号里。
//! - 编辑会话只存在于适配器；提交/取消先结束会话再请求焦点，失焦触发的
//!   提交不会反过来抢走新焦点。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::drag::{DragBehavior, DragEvent};
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, RuntimeClock};
use zenui_behavior::roving::{RovingAxis, RovingBehavior, RovingConfig, RovingEvent, RovingItem};
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionOutcome,
    SelectionUpdate,
};
use zenui_core::model::RowId;
use zenui_runtime::{
    ClickEvent, ElementRef, Key, KeyEvent, MountError, PointerEvent, PointerEventKind, Read,
    Signal, WheelEvent, element_ref, mount_cx, on_cleanup, signal,
};
use zenui_style::{Direction, Length};
use zenui_view::{Modifiers, MouseButton, PointerType};

use crate::table::{
    TableActivate, TableColumn, TableRow, TableRowKey, TableSelection, TableSelectionChange,
    TableStore,
};

use super::columns::{
    ColumnSpec, SlotLayout, build_columns, middle_columns, move_column, normalize_order, quantize,
    reveal_middle, scroll_middle, shift_column, slot_layout, step_width,
};
use super::entry::{
    DataGridCellEdit, DataGridColumnOrder, DataGridColumnWidths, DataGridCompare, DataGridSortKey,
    DataGridWidths,
};
use super::options::{DataGridEditMode, DataGridOptions};
use super::sort::{OrderBook, sorted_order};

mod edit;

/// 一个单元格地址：稳定行键 + 稳定列键。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CellAddr {
    pub(crate) row: TableRowKey,
    pub(crate) column: String,
}

/// 渲染读取的轻量视图。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GridView {
    pub(crate) active: Option<CellAddr>,
    pub(crate) selected: Vec<TableRowKey>,
    pub(crate) editing: Option<CellAddr>,
    pub(crate) order: Vec<TableRowKey>,
}

impl GridView {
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

/// 一个已启用成员的静态快照，用于 typeahead。
#[derive(Clone, Debug)]
struct RowInfo {
    key: TableRowKey,
    label: String,
    disabled: bool,
}

/// 编辑会话：编辑开始时的单元格文本。
#[derive(Clone, Debug)]
struct EditSession {
    cell: CellAddr,
    previous: String,
}

/// 表头拖拽重排会话。
struct ReorderSession {
    column: String,
    slot: usize,
    origin_visual: usize,
    cell_x: f32,
    direction: Direction,
    widths: Vec<f32>,
}

/// 列宽调整会话。
struct ResizeSession {
    column: String,
    slot: usize,
    start_x: f32,
    start_width: f32,
    direction: Direction,
}

/// 数据网格的组合根。
pub(crate) struct GridInner {
    pub(crate) view: Signal<GridView>,
    snapshot: RefCell<GridView>,
    model: RefCell<SelectionModel<TableRowKey>>,
    roving_host: RefCell<BehaviorHost<Command<TableRowKey>, RuntimeClock>>,
    roving_key: BehaviorKey<RovingBehavior<TableRowKey>>,
    pub(crate) store: TableStore,
    info: RefCell<Vec<RowInfo>>,
    membership: RefCell<Vec<(RowId, TableRowKey, bool)>>,
    key_index: RefCell<HashMap<TableRowKey, usize>>,
    order_book: RefCell<OrderBook>,
    selected_source: TableSelection,
    on_select: TableSelectionChange,
    on_activate: TableActivate,
    multiple: bool,
    disabled: crate::control::BoolProp,
    read_only: crate::control::BoolProp,
    loading: crate::control::BoolProp,
    page_size: usize,
    pub(crate) specs: Rc<Vec<ColumnSpec>>,
    pub(crate) slot_layout: Signal<SlotLayout>,
    pub(crate) widths: Signal<DataGridColumnWidths>,
    pub(crate) sort: Signal<Vec<DataGridSortKey>>,
    order: Signal<Vec<String>>,
    active_column: RefCell<Option<String>>,
    window_first: RefCell<usize>,
    order_source: DataGridColumnOrder,
    widths_source: DataGridWidths,
    sort_source: super::entry::DataGridSort,
    compare: Option<DataGridCompare>,
    window: Option<usize>,
    direction: Direction,
    resize_step: f32,
    preview: RefCell<Option<(String, usize)>>,
    pub(crate) edit_buffer: Signal<String>,
    edit_mode: DataGridEditMode,
    editing: RefCell<Option<EditSession>>,
    focused: RefCell<Option<CellAddr>>,
    focused_slot: Cell<Option<usize>>,
    suppressed_focus: RefCell<Option<(CellAddr, usize)>>,
    focused_header: RefCell<Option<String>>,
    suppress_header_click: Cell<bool>,
    cells: Rc<RefCell<HashMap<(TableRowKey, usize), ElementRef>>>,
    editors: Rc<RefCell<HashMap<(TableRowKey, usize), ElementRef>>>,
    headers: Vec<ElementRef>,
    separators: Vec<ElementRef>,
    pub(crate) body: ElementRef,
    drag_host: RefCell<BehaviorHost<Command<ElementRef>, RuntimeClock>>,
    header_drags: Vec<BehaviorKey<DragBehavior<ElementRef>>>,
    separator_drags: Vec<BehaviorKey<DragBehavior<ElementRef>>>,
    reorder: RefCell<Option<ReorderSession>>,
    resize: RefCell<Option<ResizeSession>>,
    pub(crate) row_height: Length,
    pub(crate) body_max_height: Length,
    pub(crate) label: Read<String>,
    pub(crate) label_name: String,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
    pub(crate) empty_at_mount: bool,
    can_edit: bool,
    on_sort: Option<super::entry::DataGridSortChange>,
    on_width: Option<super::entry::DataGridWidthChange>,
    on_order: Option<super::entry::DataGridOrderChange>,
}

fn dedupe(keys: Vec<TableRowKey>) -> Vec<TableRowKey> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter().filter(|key| seen.insert(*key)).collect()
}

fn primary_pointer(event: &PointerEvent) -> bool {
    event.is_primary()
        && match event.button() {
            Some(MouseButton::Primary) => true,
            None => matches!(event.pointer_type(), PointerType::Touch | PointerType::Pen),
            Some(_) => false,
        }
}

/// 构造数据网格；受控初值以父级 signal 为准。
pub(crate) fn mount(
    store: TableStore,
    columns: Vec<TableColumn>,
    selected: TableSelection,
    label: Read<String>,
    options: DataGridOptions,
    on_select: TableSelectionChange,
    on_activate: TableActivate,
) -> Result<Rc<GridInner>, MountError> {
    let specs = Rc::new(build_columns(columns)?);
    let label_name = label
        .clone()
        .read_once()
        .map_err(|_| MountError::Component("a data grid label must resolve at mount"))?;
    if label_name.trim().is_empty() {
        return Err(MountError::Component("a data grid label must not be empty"));
    }
    let row_height = options.row_height.resolve(16.0);
    if !row_height.is_finite() || row_height <= 0.0 {
        return Err(MountError::Component(
            "a data grid row height must be positive",
        ));
    }
    let body_max_height = options.body_max_height.resolve(16.0);
    if !body_max_height.is_finite() || body_max_height <= 0.0 {
        return Err(MountError::Component(
            "a data grid body maximum height must be positive",
        ));
    }
    if options.column_window == Some(0) {
        return Err(MountError::Component(
            "a data grid column window must be at least one column",
        ));
    }
    let resize_step = options.resize_step.resolve(16.0);
    if !resize_step.is_finite() || resize_step <= 0.0 {
        return Err(MountError::Component(
            "a data grid resize step must be positive",
        ));
    }
    let initial_selection = dedupe(selected.initial());
    if !options.multiple && initial_selection.len() > 1 {
        return Err(MountError::Component(
            "a single-select data grid accepts at most one selected key",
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
            label: crate::table::row_text(&row),
            disabled: row.is_disabled(),
        });
    }
    let initial_sort = options.sort.initial();
    let mut order_book = OrderBook::new(info.iter().map(|row| row.key).collect());
    if !initial_sort.is_empty() && !info.is_empty() {
        let by_key: HashMap<TableRowKey, RowId> =
            membership.iter().map(|(id, key, _)| (*key, *id)).collect();
        let desired = sorted_order(
            order_book.base(),
            &specs,
            &initial_sort,
            |key| by_key.get(&key).and_then(|id| store.get(*id)),
            options.compare.as_ref(),
        );
        let ids: Vec<RowId> = desired
            .iter()
            .filter_map(|key| by_key.get(key).copied())
            .collect();
        let current_ids: Vec<RowId> = membership.iter().map(|(id, _, _)| *id).collect();
        let sorted =
            ids.len() == membership.len() && (ids == current_ids || store.reorder(&ids).is_ok());
        if sorted && ids != current_ids {
            let disabled: HashMap<RowId, bool> = membership
                .iter()
                .map(|(id, _, disabled)| (*id, *disabled))
                .collect();
            membership = ids
                .iter()
                .map(|id| {
                    let key = *by_key
                        .iter()
                        .find_map(|(key, candidate)| (candidate == id).then_some(key))
                        .expect("the reorder is a permutation of live rows");
                    (*id, key, disabled.get(id).copied().unwrap_or(false))
                })
                .collect();
            info = membership
                .iter()
                .map(|(id, key, disabled)| RowInfo {
                    key: *key,
                    label: store.get(*id).map_or_else(
                        || format!("Row {}", key.raw()),
                        |row| crate::table::row_text(&row),
                    ),
                    disabled: *disabled,
                })
                .collect();
        }
        if sorted {
            order_book.record_applied(desired);
        }
    }
    let key_index: HashMap<TableRowKey, usize> = info
        .iter()
        .enumerate()
        .map(|(index, row)| (row.key, index))
        .collect();
    let initial_active = initial_selection
        .iter()
        .find_map(|key| {
            key_index
                .get(key)
                .copied()
                .filter(|index| !info[*index].disabled)
        })
        .or_else(|| info.iter().position(|row| !row.disabled));
    let roving = RovingBehavior::new(
        RovingConfig {
            preferred: initial_active,
            wrap: false,
            typeahead_timeout: options.typeahead_timeout,
            ..RovingConfig::with_axis(RovingAxis::Vertical)
        },
        info.iter()
            .map(|row| RovingItem::with_disabled(row.key, row.label.clone(), row.disabled)),
    );
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut roving_host = BehaviorHost::mount(&mut cx, clock)?;
    let roving_key = roving_host
        .start(roving)
        .map_err(|_| MountError::Setup("data grid behavior host is stopped or exhausted"))?;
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
    let update = model.set_selected(initial_selection);
    if update.outcome() == SelectionOutcome::Unsupported {
        return Err(MountError::Component(
            "a single-select data grid accepts at most one selected key",
        ));
    }
    if let Some(index) = initial_active {
        model.set_active(info[index].key);
    }
    let order = normalize_order(&specs, &options.order.initial());
    let initial_first = 0;
    let layout = slot_layout(&specs, &order, initial_first, options.column_window);
    let mut widths = options.initial_widths();
    for spec in specs.iter() {
        let width = widths
            .get(&spec.key)
            .map_or(spec.width, |width| width.resolve(16.0))
            .clamp(spec.min_width, spec.max_width);
        widths = widths.with(&spec.key, quantize(width));
    }
    let initial_sort = options.sort.initial();
    let order_book = OrderBook::new(info.iter().map(|row| row.key).collect());
    let active_column = layout
        .slots
        .iter()
        .flatten()
        .next()
        .cloned()
        .or_else(|| order.first().cloned());
    let active = active_column
        .clone()
        .zip(model.active().copied())
        .map(|(column, row)| CellAddr { row, column });
    let captured = GridView {
        active,
        selected: model.selected().to_vec(),
        editing: None,
        order: info.iter().map(|row| row.key).collect(),
    };
    let view = signal(captured.clone());
    let empty_at_mount = info.is_empty();
    let header_count = layout.slots.len();
    let headers: Vec<ElementRef> = (0..header_count).map(|_| element_ref()).collect();
    let separators: Vec<ElementRef> = (0..header_count).map(|_| element_ref()).collect();
    let body = element_ref();
    let clock = cx.clock()?;
    let mut drag_host = BehaviorHost::mount(&mut cx, clock)?;
    let mut header_drags = Vec::with_capacity(header_count);
    for anchor in &headers {
        header_drags.push(
            drag_host
                .start(DragBehavior::new(*anchor))
                .map_err(|_| MountError::Setup("data grid drag host is stopped or exhausted"))?,
        );
    }
    let mut separator_drags = Vec::with_capacity(header_count);
    for anchor in &separators {
        separator_drags.push(
            drag_host
                .start(DragBehavior::new(*anchor))
                .map_err(|_| MountError::Setup("data grid drag host is stopped or exhausted"))?,
        );
    }
    let can_edit = options.edit.is_enabled();
    Ok(Rc::new(GridInner {
        view,
        snapshot: RefCell::new(captured),
        model: RefCell::new(model),
        roving_host: RefCell::new(roving_host),
        roving_key,
        store,
        info: RefCell::new(info),
        membership: RefCell::new(membership),
        key_index: RefCell::new(key_index),
        order_book: RefCell::new(order_book),
        selected_source: selected,
        on_select,
        on_activate,
        multiple: options.multiple,
        disabled: options.disabled,
        read_only: options.read_only,
        loading: options.loading,
        page_size: options.page_size.max(1),
        specs,
        slot_layout: signal(layout),
        widths: signal(widths),
        sort: signal(initial_sort),
        order: signal(order),
        active_column: RefCell::new(active_column),
        window_first: RefCell::new(initial_first),
        order_source: options.order,
        widths_source: options.widths,
        sort_source: options.sort,
        compare: options.compare,
        window: options.column_window,
        direction: options.direction,
        resize_step,
        preview: RefCell::new(None),
        edit_buffer: signal(String::new()),
        edit_mode: options.edit,
        editing: RefCell::new(None),
        focused: RefCell::new(None),
        focused_slot: Cell::new(None),
        suppressed_focus: RefCell::new(None),
        focused_header: RefCell::new(None),
        suppress_header_click: Cell::new(false),
        cells: Rc::new(RefCell::new(HashMap::new())),
        editors: Rc::new(RefCell::new(HashMap::new())),
        headers,
        separators,
        body,
        drag_host: RefCell::new(drag_host),
        header_drags,
        separator_drags,
        reorder: RefCell::new(None),
        resize: RefCell::new(None),
        row_height: options.row_height,
        body_max_height: options.body_max_height,
        label,
        label_name,
        empty_text: options.empty_text,
        loading_text: options.loading_text,
        empty_at_mount,
        can_edit,
        on_sort: options.on_sort_change,
        on_width: options.on_width_change,
        on_order: options.on_order_change,
    }))
}

impl GridInner {
    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled.current()
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only.current()
    }

    /// 网格当前是否允许进入单元格编辑：编辑模式已启用，且网格不处于
    /// 禁用、只读或加载中。行的禁用状态由 [`Self::row_disabled`] 另行判定。
    pub(crate) fn can_start_editing(&self) -> bool {
        self.can_edit && !self.is_disabled() && !self.is_read_only() && !self.is_loading()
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

    pub(crate) fn direction(&self) -> Direction {
        self.direction
    }

    pub(crate) fn body_ref(&self) -> ElementRef {
        self.body
    }

    pub(crate) fn header_refs(&self, slot: usize) -> Option<(ElementRef, ElementRef)> {
        Some((*self.headers.get(slot)?, *self.separators.get(slot)?))
    }

    pub(crate) fn spec(&self, key: &str) -> Option<&ColumnSpec> {
        self.specs.iter().find(|spec| spec.key == key)
    }

    pub(crate) fn active_column(&self) -> Option<String> {
        self.active_column.borrow().clone()
    }

    pub(crate) fn editing_addr(&self) -> Option<CellAddr> {
        self.editing
            .borrow()
            .as_ref()
            .map(|session| session.cell.clone())
    }

    /// 注册一行里一个槽位的单元格与编辑器引用；两者随行卸载。
    pub(crate) fn register_cell(
        &self,
        row: TableRowKey,
        slot: usize,
        cell: ElementRef,
        editor: ElementRef,
    ) {
        self.cells.borrow_mut().insert((row, slot), cell);
        self.editors.borrow_mut().insert((row, slot), editor);
        let cells = Rc::clone(&self.cells);
        on_cleanup(move || {
            let mut cells = cells.borrow_mut();
            if cells.get(&(row, slot)) == Some(&cell) {
                cells.remove(&(row, slot));
            }
        });
        let editors = Rc::clone(&self.editors);
        on_cleanup(move || {
            let mut editors = editors.borrow_mut();
            if editors.get(&(row, slot)) == Some(&editor) {
                editors.remove(&(row, slot));
            }
        });
    }

    fn cell_ref(&self, row: TableRowKey, slot: usize) -> Option<ElementRef> {
        self.cells.borrow().get(&(row, slot)).copied()
    }

    fn editor_ref(&self, row: TableRowKey, slot: usize) -> Option<ElementRef> {
        self.editors.borrow().get(&(row, slot)).copied()
    }

    fn now(&self) -> Duration {
        self.roving_host.borrow().now()
    }

    fn is_editing(&self) -> bool {
        self.editing.borrow().is_some()
    }

    pub(crate) fn refresh(&self) {
        let (active_row, selected) = {
            let model = self.model.borrow();
            (model.active().copied(), model.selected().to_vec())
        };
        let active = active_row
            .zip(self.active_column())
            .map(|(row, column)| CellAddr { row, column });
        let editing = self.editing_addr();
        let order = self
            .info
            .borrow()
            .iter()
            .map(|row| row.key)
            .collect::<Vec<_>>();
        let next = GridView {
            active,
            selected,
            editing,
            order,
        };
        let mut snapshot = self.snapshot.borrow_mut();
        if *snapshot != next {
            *snapshot = next.clone();
            self.view.set(next);
        }
    }

    fn window_count(&self) -> Option<usize> {
        let middle = self
            .order
            .get()
            .iter()
            .filter(|key| self.spec(key).is_some_and(|spec| spec.pin.is_middle()))
            .count();
        self.window.map(|count| count.clamp(1, middle.max(1)))
    }

    fn effective_order(&self) -> Vec<String> {
        let order = self.order.get();
        match self.preview.borrow().as_ref() {
            Some((column, target)) => move_column(&order, &self.specs, column, *target),
            None => order,
        }
    }

    /// 用当前列顺序与水平窗口重新计算槽位布局。
    fn relayout(&self, refocus: bool) {
        let order = self.effective_order();
        let first = *self.window_first.borrow();
        let layout = slot_layout(&self.specs, &order, first, self.window);
        // 活动列落出已挂载窗口时夹到最近的已挂载列；可编辑焦点因此不会
        // 停在一个已卸载的槽位上。
        if let Some(column) = self.active_column()
            && layout.is_middle(&column)
            && layout.slot_of(&column).is_none()
            && let Some(nearest) = layout.nearest_middle(&column)
        {
            *self.active_column.borrow_mut() = Some(nearest);
        }
        let layout_changed = self.slot_layout.get() != layout;
        if layout_changed {
            self.slot_layout.set(layout.clone());
        }
        if refocus {
            self.refocus_focused(&layout);
            self.refocus_header(&layout);
        }
        if layout_changed {
            self.refresh();
        }
    }

    fn refocus_focused(&self, layout: &SlotLayout) {
        if self.is_editing() {
            return;
        }
        let Some(addr) = self.focused.borrow().clone() else {
            return;
        };
        let Some(slot) = layout.slot_of(&addr.column) else {
            return;
        };
        if self.focused_slot.get() == Some(slot) {
            return;
        }
        let Some(reference) = self.cell_ref(addr.row, slot) else {
            return;
        };
        if reference.focus().is_ok() {
            *self.suppressed_focus.borrow_mut() = Some((addr, slot));
            let _ = reference.scroll_into_view();
        }
    }

    fn refocus_header(&self, layout: &SlotLayout) {
        let Some(column) = self.focused_header.borrow().clone() else {
            return;
        };
        let Some(slot) = layout.slot_of(&column) else {
            return;
        };
        let Some((reference, _)) = self.header_refs(slot) else {
            return;
        };
        let _ = reference.focus();
    }

    fn focus_cell(&self, addr: &CellAddr) {
        self.focus_cell_with(addr, false);
    }

    /// 编辑结束后的焦点恢复：即便单元格已被记为活动焦点，也要真的把焦点
    /// 从编辑器移回单元格。
    fn restore_cell_focus(&self, addr: &CellAddr) {
        self.focus_cell_with(addr, true);
    }

    fn focus_cell_with(&self, addr: &CellAddr, force: bool) {
        let layout = self.slot_layout.get();
        let Some(slot) = layout.slot_of(&addr.column) else {
            return;
        };
        if !force
            && self.focused.borrow().as_ref() == Some(addr)
            && self.focused_slot.get() == Some(slot)
        {
            return;
        }
        let Some(reference) = self.cell_ref(addr.row, slot) else {
            return;
        };
        if reference.focus().is_ok() {
            *self.suppressed_focus.borrow_mut() = Some((addr.clone(), slot));
            let _ = reference.scroll_into_view();
        }
    }

    fn focus_header(&self, column: &str) {
        let layout = self.slot_layout.get();
        let Some(slot) = layout.slot_of(column) else {
            return;
        };
        let Some((reference, _)) = self.header_refs(slot) else {
            return;
        };
        let _ = reference.focus();
    }

    fn focus_active_cell(&self) {
        if let Some(addr) = self.view.get().active {
            self.focus_cell(&addr);
        }
    }

    /// 活动行在窗口内时把真实焦点移到同一列的活动单元格。
    fn focus_row_cell(&self, row: TableRowKey) {
        if let Some(column) = self.active_column() {
            self.focus_cell(&CellAddr { row, column });
        }
    }

    fn row_by_key(&self, key: TableRowKey) -> Option<TableRow> {
        let id = self.store.id_of_key(key)?;
        self.store.get(id)
    }

    /// 活动行键；没有可用行时为 `None`。
    fn active_row(&self) -> Option<TableRowKey> {
        self.model.borrow().active().copied()
    }

    /// 从 Store 重新读取成员、禁用标记与顺序，必要时写回排序顺序。
    fn sync_membership(&self) {
        let mut current = Vec::new();
        for id in self.store.ids() {
            let Some(key) = self.store.key_of(id) else {
                continue;
            };
            let disabled = self
                .store
                .with_row(id, TableRow::is_disabled)
                .unwrap_or(false);
            current.push((id, key, disabled));
        }
        if *self.membership.borrow() == current {
            return;
        }
        let current_keys: Vec<TableRowKey> = current.iter().map(|(_, key, _)| *key).collect();
        self.order_book.borrow_mut().observe(&current_keys);
        let mut rows = current;
        let keys = self.sort.get();
        if !keys.is_empty() {
            let by_key: HashMap<TableRowKey, RowId> =
                rows.iter().map(|(id, key, _)| (*key, *id)).collect();
            let desired = sorted_order(
                self.order_book.borrow().base(),
                &self.specs,
                &keys,
                |key| by_key.get(&key).and_then(|id| self.store.get(*id)),
                self.compare.as_ref(),
            );
            let ids: Vec<RowId> = desired
                .iter()
                .filter_map(|key| by_key.get(key).copied())
                .collect();
            let current_ids: Vec<RowId> = rows.iter().map(|(id, _, _)| *id).collect();
            let sorted =
                ids.len() == rows.len() && (ids == current_ids || self.store.reorder(&ids).is_ok());
            if sorted && ids != current_ids {
                let disabled: HashMap<RowId, bool> = rows
                    .iter()
                    .map(|(id, _, disabled)| (*id, *disabled))
                    .collect();
                rows = ids
                    .iter()
                    .map(|id| {
                        let key = *by_key
                            .iter()
                            .find_map(|(key, candidate)| (candidate == id).then_some(key))
                            .expect("the reorder is a permutation of live rows");
                        (*id, key, disabled.get(id).copied().unwrap_or(false))
                    })
                    .collect();
            }
            if sorted {
                self.order_book.borrow_mut().record_applied(desired);
            }
        }
        let mut info = Vec::with_capacity(rows.len());
        let mut key_index = HashMap::with_capacity(rows.len());
        for (index, (id, key, disabled)) in rows.iter().enumerate() {
            key_index.insert(*key, index);
            let label = self.store.get(*id).map_or_else(
                || format!("Row {}", key.raw()),
                |row| crate::table::row_text(&row),
            );
            info.push(RowInfo {
                key: *key,
                label,
                disabled: *disabled,
            });
        }
        *self.membership.borrow_mut() = rows;
        *self.key_index.borrow_mut() = key_index;
        let model_items = info
            .iter()
            .map(|row| SelectionItem::with_disabled(row.key, row.disabled))
            .collect::<Vec<_>>();
        let roving_items = info
            .iter()
            .map(|row| RovingItem::with_disabled(row.key, row.label.clone(), row.disabled))
            .collect::<Vec<_>>();
        *self.info.borrow_mut() = info;
        self.model.borrow_mut().set_items(model_items);
        self.roving_host
            .borrow_mut()
            .dispatch(&self.roving_key, RovingEvent::ItemsChanged(roving_items));
        self.ensure_active_column();
        self.refresh();
    }

    fn ensure_active_column(&self) {
        let valid = self
            .active_column()
            .is_some_and(|column| self.specs.iter().any(|spec| spec.key == column));
        if !valid {
            *self.active_column.borrow_mut() = self
                .slot_layout
                .get()
                .slots
                .iter()
                .flatten()
                .next()
                .cloned()
                .or_else(|| self.specs.first().map(|spec| spec.key.clone()));
        }
    }

    /// 在事件边界收敛所有受控来源。
    fn sync_controlled(&self) {
        if let Some(source) = self.selected_source.controlled() {
            let changed = self.model.borrow_mut().set_selected(source.get()).changed();
            if changed {
                self.refresh();
            }
        }
        if let Some(source) = self.sort_source.controlled() {
            let keys = source.get();
            if keys != self.sort.get() {
                self.commit_sort(keys);
            }
        }
        if let Some(source) = self.widths_source.controlled() {
            let widths = source.get();
            if widths != self.widths.get() {
                self.widths.set(widths);
            }
        }
        if let Some(source) = self.order_source.controlled() {
            let normalized = normalize_order(&self.specs, &source.get());
            if normalized != *self.order.get() {
                self.set_order(normalized);
            }
        }
    }

    fn set_order(&self, next: Vec<String>) {
        if next == *self.order.get() {
            return;
        }
        self.order.set(next);
        self.relayout(true);
        self.refresh();
    }

    /// 提交排序值：重新推导显示顺序并写回 Store 顺序。
    fn commit_sort(&self, keys: Vec<DataGridSortKey>) {
        self.commit_edit_for_gesture();
        let was_empty = self.sort.get().is_empty();
        if was_empty && !keys.is_empty() {
            let current = self.info.borrow().iter().map(|row| row.key).collect();
            self.order_book.borrow_mut().freeze_base(current);
        }
        self.sort.set(keys.clone());
        let base = self.order_book.borrow().base().to_vec();
        let desired = sorted_order(
            &base,
            &self.specs,
            &keys,
            |key| self.row_by_key(key),
            self.compare.as_ref(),
        );
        let by_key: HashMap<TableRowKey, RowId> = self
            .membership
            .borrow()
            .iter()
            .map(|(id, key, _)| (*key, *id))
            .collect();
        let ids: Vec<RowId> = desired
            .iter()
            .filter_map(|key| by_key.get(key).copied())
            .collect();
        let current_ids: Vec<RowId> = self
            .membership
            .borrow()
            .iter()
            .map(|(id, _, _)| *id)
            .collect();
        if ids.len() == current_ids.len() {
            if ids != current_ids {
                let _ = self.store.reorder(&ids);
            }
            self.order_book.borrow_mut().record_applied(desired);
            self.sync_membership();
        }
        self.refresh();
    }

    /// 排序手势：构造下一组排序键并提交或提案。
    fn cycle_sort(&self, column: &str, additive: bool) {
        let spec = self.spec(column);
        if spec.is_none_or(|spec| !spec.sortable) {
            return;
        }
        self.commit_edit_for_gesture();
        let current = self.sort.get();
        let position = current.iter().position(|key| key.column() == column);
        let next: Vec<DataGridSortKey> = if additive {
            match position {
                None => {
                    let mut next = current.clone();
                    next.push(DataGridSortKey::ascending(column));
                    next
                }
                Some(index) => {
                    let mut next = current.clone();
                    match current[index].direction() {
                        super::entry::DataGridSortDirection::Ascending => {
                            next[index] = DataGridSortKey::descending(column);
                        }
                        super::entry::DataGridSortDirection::Descending => {
                            next.remove(index);
                        }
                    }
                    next
                }
            }
        } else {
            match position {
                None => vec![DataGridSortKey::ascending(column)],
                Some(index) => match current[index].direction() {
                    super::entry::DataGridSortDirection::Ascending => {
                        vec![DataGridSortKey::descending(column)]
                    }
                    super::entry::DataGridSortDirection::Descending => Vec::new(),
                },
            }
        };
        if self.sort_source.controlled().is_some() {
            if let Some(handler) = &self.on_sort {
                handler.call(next.clone());
            }
            self.sync_controlled();
        } else {
            self.commit_sort(next.clone());
            if let Some(handler) = &self.on_sort {
                handler.call(next);
            }
        }
    }

    fn current_width(&self, spec: &ColumnSpec) -> f32 {
        self.widths
            .get()
            .get(&spec.key)
            .map_or(spec.width, |width| width.resolve(16.0))
            .clamp(spec.min_width, spec.max_width)
    }

    /// 提案一个列宽；受控模式只通知，非受控模式提交到宽度信号。
    fn propose_width(&self, column: &str, width: f32) {
        let Some(spec) = self.spec(column) else {
            return;
        };
        let width = quantize(spec.clamp(width));
        if self.widths_source.controlled().is_some() {
            if let Some(handler) = &self.on_width {
                handler.call(column, width);
            }
            self.sync_controlled();
        } else {
            let next = self.widths.get().with(column, width);
            if next != self.widths.get() {
                self.widths.set(next);
            }
            if let Some(handler) = &self.on_width {
                handler.call(column, width);
            }
        }
    }

    fn propose_order(&self, next: Vec<String>) {
        let next = normalize_order(&self.specs, &next);
        if self.order_source.controlled().is_some() {
            if let Some(handler) = &self.on_order {
                handler.call(next.clone());
            }
            self.sync_controlled();
        } else {
            self.set_order(next.clone());
            if let Some(handler) = &self.on_order {
                handler.call(next);
            }
        }
    }

    fn remember_active(&self) {
        if let Some(key) = self.active_row()
            && let Some(index) = self.key_index.borrow().get(&key).copied()
        {
            self.roving_host
                .borrow_mut()
                .dispatch(&self.roving_key, RovingEvent::Focus(index));
        }
    }

    fn emit_change(&self, proposal: Vec<TableRowKey>) {
        if self.selected_source.controlled().is_some() {
            self.on_select.call(proposal);
            self.sync_controlled();
        } else {
            let keys = self.model.borrow().selected().to_vec();
            self.on_select.call(keys);
        }
    }

    fn settle(
        &self,
        update: SelectionUpdate<TableRowKey>,
        before_active: Option<TableRowKey>,
        force_focus: Option<TableRowKey>,
    ) {
        self.remember_active();
        self.refresh();
        if update.selection_changed() {
            self.emit_change(update.selection().to_vec());
        }
        let after = self.active_row();
        let focus = force_focus.or_else(|| (after != before_active).then_some(after).flatten());
        if let Some(key) = focus {
            self.focus_row_cell(key);
        }
    }

    fn activate_keyboard(&self, modifiers: Modifiers, enter: bool) {
        if self.is_disabled() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let Some(key) = self.active_row() else {
            return;
        };
        if enter && self.start_edit_active() {
            return;
        }
        if self.is_read_only() {
            return;
        }
        let before = Some(key);
        let update = self
            .model
            .borrow_mut()
            .apply(SelectionEvent::Keyboard { key, modifiers });
        self.settle(update, before, Some(key));
        if enter {
            self.on_activate.call(key);
        }
    }

    fn select_all(&self) {
        if !self.multiple || self.is_disabled() || self.is_read_only() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let before = self.active_row();
        let update = self.model.borrow_mut().select_all();
        self.settle(update, before, None);
    }

    fn typeahead(&self, text: String) {
        if self.is_disabled() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let now = self.now();
        let commands = self
            .roving_host
            .borrow_mut()
            .dispatch(&self.roving_key, RovingEvent::Text { text, now })
            .into_commands();
        let target = commands.into_iter().find_map(|command| match command {
            Command::Focus(key) => Some(key),
            _ => None,
        });
        let Some(key) = target else {
            return;
        };
        if self.multiple || self.is_read_only() {
            self.model.borrow_mut().set_active(key);
            self.refresh();
            self.focus_row_cell(key);
        } else {
            let before = self.active_row();
            let update = self.model.borrow_mut().replace(key);
            self.settle(update, before, None);
        }
    }

    /// 移动活动行；返回移动后的行键。
    fn navigate_row(
        &self,
        motion: SelectionMove,
        modifiers: Modifiers,
        steps: usize,
    ) -> Option<TableRowKey> {
        if self.is_disabled() {
            return self.active_row();
        }
        self.sync_membership();
        self.sync_controlled();
        let before = self.active_row();
        let mut selection_changed = false;
        let mut proposal = Vec::new();
        {
            let mut model = self.model.borrow_mut();
            for _ in 0..steps.max(1) {
                let update = model.apply(SelectionEvent::MoveActive { motion, modifiers });
                if update.selection_changed() {
                    selection_changed = true;
                    proposal = update.selection().to_vec();
                }
            }
        }
        self.remember_active();
        self.refresh();
        if selection_changed && !self.is_read_only() {
            self.emit_change(proposal);
        }
        let after = self.active_row();
        if after != before
            && let Some(key) = after
        {
            self.focus_row_cell(key);
        }
        after
    }

    pub(crate) fn on_cell_click(&self, row: TableRowKey, slot: usize, event: &mut ClickEvent) {
        event.consume();
        self.sync_membership();
        self.sync_controlled();
        if self.is_disabled() || self.is_loading() {
            return;
        }
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        if self.editing_addr().is_some() {
            if self
                .editing_addr()
                .is_some_and(|addr| addr.row == row && addr.column == column)
            {
                // 编辑器内部的点击保留 caret 与选择，不再触发单元格手势。
                return;
            }
            self.commit_edit(false);
        }
        if self.row_disabled(row) {
            return;
        }
        if event.click_count() >= 2 {
            let addr = CellAddr {
                row,
                column: column.clone(),
            };
            self.model.borrow_mut().set_active(row);
            *self.active_column.borrow_mut() = Some(column.clone());
            self.refresh();
            if self.start_edit(addr) {
                return;
            }
            if !self.is_read_only() {
                self.on_activate.call(row);
            }
            self.focus_cell(&CellAddr { row, column });
            return;
        }
        let addr = CellAddr {
            row,
            column: column.clone(),
        };
        self.model.borrow_mut().set_active(row);
        *self.active_column.borrow_mut() = Some(column);
        self.refresh();
        if self.is_read_only() {
            self.focus_cell(&addr);
            return;
        }
        let before = Some(row);
        let update = self.model.borrow_mut().apply(SelectionEvent::Pointer {
            key: row,
            modifiers: event.modifiers(),
        });
        self.settle(update, before, Some(row));
    }

    pub(crate) fn on_row_click(&self, row: TableRowKey, event: &mut ClickEvent) {
        // 行背景（槽位之外）的点击落到活动列；单元格点击在单元格处理器里
        // 已消费，不会到这里。
        if let Some(column) = self.active_column()
            && let Some(slot) = self.slot_layout.get().slot_of(&column)
        {
            self.on_cell_click(row, slot, event);
            return;
        }
        event.consume();
    }

    pub(crate) fn on_row_change(&self, event: &mut zenui_runtime::ChangeEvent, row: TableRowKey) {
        event.consume();
        self.sync_membership();
        if self.is_disabled() || self.is_read_only() || self.row_disabled(row) {
            return;
        }
        self.sync_controlled();
        let proposed = event.proposed();
        let selected = self.model.borrow().is_selected(&row);
        if proposed == selected {
            return;
        }
        if !proposed && !self.multiple {
            return;
        }
        let before = self.active_row();
        let update = self.model.borrow_mut().apply(SelectionEvent::Toggle(row));
        self.settle(update, before, Some(row));
    }

    fn is_loading(&self) -> bool {
        self.loading.current()
    }

    fn row_disabled(&self, row: TableRowKey) -> bool {
        self.key_index
            .borrow()
            .get(&row)
            .and_then(|index| self.info.borrow().get(*index).map(|info| info.disabled))
            .unwrap_or(false)
    }

    fn horizontal_delta(&self, forward: bool) -> isize {
        let logical = if forward { 1 } else { -1 };
        if self.direction.is_rtl() {
            -logical
        } else {
            logical
        }
    }

    /// 把活动列设到视觉下标；未固定列自动显露到可见窗口。
    fn set_active_column_at(&self, visual_index: usize) {
        let order = self.order.get();
        let Some(column) = order.get(visual_index).cloned() else {
            return;
        };
        self.reveal_column(&column);
        *self.active_column.borrow_mut() = Some(column.clone());
        self.relayout(false);
        self.refresh();
        if let Some(row) = self.active_row() {
            self.focus_cell(&CellAddr { row, column });
        }
    }

    fn reveal_column(&self, column: &str) {
        let Some(count) = self.window_count() else {
            return;
        };
        let order = self.order.get();
        let middle = middle_columns(&order, &self.specs);
        let Some(index) = middle.iter().position(|candidate| candidate == column) else {
            return;
        };
        let first = *self.window_first.borrow();
        let next = reveal_middle(first, count, middle.len(), index);
        if next != first {
            *self.window_first.borrow_mut() = next;
        }
    }

    fn move_active_column(&self, delta: isize) {
        let order = self.order.get();
        let Some(column) = self.active_column() else {
            return;
        };
        let Some(index) = order.iter().position(|candidate| *candidate == column) else {
            return;
        };
        let target = (index as isize + delta).clamp(0, order.len() as isize - 1) as usize;
        if target == index {
            self.focus_active_cell();
            return;
        }
        self.set_active_column_at(target);
    }

    fn edge_column(&self, last: bool) {
        let order = self.order.get();
        if order.is_empty() {
            return;
        }
        let target = if last { order.len() - 1 } else { 0 };
        self.set_active_column_at(target);
    }

    fn grid_edge(&self, last: bool) {
        if self.is_disabled() {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        let motion = if last {
            SelectionMove::Last
        } else {
            SelectionMove::First
        };
        let row = self.navigate_row(motion, Modifiers::new(false, false, false, false), 1);
        self.edge_column(last);
        if let Some(row) = row {
            self.focus_row_cell(row);
        }
    }

    fn cell_mounted(&self, row: TableRowKey, column: &str) -> bool {
        let layout = self.slot_layout.get();
        layout
            .slot_of(column)
            .and_then(|slot| self.cell_ref(row, slot))
            .is_some()
    }

    fn body_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.alt() || modifiers.meta() || self.is_loading() {
            return;
        }
        match event.key() {
            Key::ArrowUp => {
                event.consume();
                let before = self.active_row();
                let after = self.navigate_row(SelectionMove::Previous, modifiers, 1);
                if after == before
                    && let Some(column) = self.active_column()
                {
                    self.focus_header(&column);
                }
            }
            Key::ArrowDown => {
                event.consume();
                self.navigate_row(SelectionMove::Next, modifiers, 1);
            }
            Key::ArrowLeft => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                self.move_active_column(self.horizontal_delta(false));
            }
            Key::ArrowRight => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                self.move_active_column(self.horizontal_delta(true));
            }
            Key::PageUp => {
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                let key = self.navigate_row(SelectionMove::Previous, modifiers, self.page_size);
                let mounted = key
                    .zip(self.active_column())
                    .is_some_and(|(row, column)| self.cell_mounted(row, &column));
                if key.is_none() || mounted {
                    event.consume();
                }
            }
            Key::PageDown => {
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                let key = self.navigate_row(SelectionMove::Next, modifiers, self.page_size);
                let mounted = key
                    .zip(self.active_column())
                    .is_some_and(|(row, column)| self.cell_mounted(row, &column));
                if key.is_none() || mounted {
                    event.consume();
                }
            }
            Key::Home => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    self.grid_edge(false);
                } else {
                    self.edge_column(false);
                }
            }
            Key::End => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    self.grid_edge(true);
                } else {
                    self.edge_column(true);
                }
            }
            Key::Space => {
                event.consume();
                if !event.repeat() {
                    self.activate_keyboard(modifiers, false);
                }
            }
            Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.activate_keyboard(modifiers, true);
                }
            }
            Key::Function(2) => {
                event.consume();
                if !event.repeat() {
                    self.start_edit_active();
                }
            }
            Key::Character(character) => {
                if modifiers.control() || modifiers.meta() {
                    if character.eq_ignore_ascii_case(&'a') {
                        event.consume();
                        self.select_all();
                    }
                    return;
                }
                event.consume();
                self.typeahead(character.to_string());
            }
            _ => {}
        }
    }

    fn header_key(&self, slot: usize, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.meta() || self.is_loading() {
            return;
        }
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        match event.key() {
            Key::Enter | Key::Space => {
                event.consume();
                if !event.repeat() {
                    self.cycle_sort(&column, modifiers.shift());
                }
            }
            Key::ArrowLeft | Key::ArrowRight if modifiers.alt() => {
                event.consume();
                let forward = matches!(event.key(), Key::ArrowRight);
                let delta = self.horizontal_delta(forward);
                let next = shift_column(&self.order.get(), &self.specs, &column, delta);
                self.propose_order(next);
                self.focus_header(&column);
            }
            Key::ArrowLeft | Key::ArrowRight if modifiers.control() => {
                event.consume();
                let spec = match self.spec(&column) {
                    Some(spec) => spec,
                    None => return,
                };
                if !spec.resizable {
                    return;
                }
                let forward = matches!(event.key(), Key::ArrowRight);
                let steps =
                    if forward { 1 } else { -1 } * if self.direction.is_rtl() { -1 } else { 1 };
                let current = self.current_width(spec);
                self.propose_width(&column, step_width(spec, current, steps, self.resize_step));
            }
            Key::ArrowLeft | Key::ArrowRight => {
                event.consume();
                let forward = matches!(event.key(), Key::ArrowRight);
                self.move_header_focus(self.horizontal_delta(forward));
            }
            Key::ArrowUp => {
                event.consume();
                self.focus_active_cell();
            }
            Key::ArrowDown => {
                event.consume();
                if let Some(row) = self.active_row() {
                    self.focus_cell(&CellAddr { row, column });
                }
            }
            Key::Home => {
                event.consume();
                self.move_header_focus(isize::MIN / 2);
            }
            Key::End => {
                event.consume();
                self.move_header_focus(isize::MAX / 2);
            }
            Key::Escape => {
                event.consume();
                self.focus_active_cell();
            }
            _ => {}
        }
    }

    fn move_header_focus(&self, delta: isize) {
        let order = self.order.get();
        let Some(column) = self.focused_header.borrow().clone() else {
            return;
        };
        let Some(index) = order.iter().position(|candidate| *candidate == column) else {
            return;
        };
        let target = (index as isize + delta).clamp(0, order.len() as isize - 1) as usize;
        let Some(column) = order.get(target).cloned() else {
            return;
        };
        self.reveal_column(&column);
        self.relayout(false);
        *self.focused_header.borrow_mut() = Some(column.clone());
        self.focus_header(&column);
    }

    pub(crate) fn header_focus(&self, slot: usize) {
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        *self.focused_header.borrow_mut() = Some(column);
    }

    pub(crate) fn header_blur(&self, slot: usize) {
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        if self
            .focused_header
            .borrow()
            .as_ref()
            .is_some_and(|focused| *focused == column)
        {
            *self.focused_header.borrow_mut() = None;
        }
    }

    pub(crate) fn header_click(&self, slot: usize, event: &mut ClickEvent) {
        if self.suppress_header_click.take() {
            event.consume();
            return;
        }
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        event.consume();
        self.cycle_sort(&column, event.modifiers().shift());
    }

    pub(crate) fn header_keydown(&self, slot: usize, event: &mut KeyEvent) {
        self.header_key(slot, event);
    }

    pub(crate) fn cell_keydown(&self, event: &mut KeyEvent) {
        self.body_key(event);
    }

    fn apply_commands(&self, report: zenui_behavior::kernel::DispatchReport<Command<ElementRef>>) {
        for command in report.into_commands() {
            let _ = command.apply();
        }
    }

    pub(crate) fn header_pointer(&self, slot: usize, event: &mut PointerEvent) {
        match event.kind() {
            PointerEventKind::Down => self.header_pointer_down(slot, event),
            PointerEventKind::Move => self.header_pointer_move(slot, event),
            PointerEventKind::Up => self.header_pointer_up(slot, event),
            PointerEventKind::Cancel => self.header_pointer_cancel(slot, event),
            PointerEventKind::Enter | PointerEventKind::Leave => {}
        }
    }

    fn header_pointer_down(&self, slot: usize, event: &mut PointerEvent) {
        if self.is_disabled() || self.is_loading() || !primary_pointer(event) {
            return;
        }
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        self.commit_edit_for_gesture();
        let order = self.order.get();
        let Some(origin_visual) = order.iter().position(|candidate| *candidate == column) else {
            return;
        };
        let widths = order
            .iter()
            .map(|key| self.spec(key).map_or(0.0, |spec| self.current_width(spec)))
            .collect();
        *self.reorder.borrow_mut() = Some(ReorderSession {
            column,
            slot,
            origin_visual,
            cell_x: event.target_rect().x(),
            direction: self.direction,
            widths,
        });
        let report = self.drag_host.borrow_mut().dispatch(
            &self.header_drags[slot],
            DragEvent::PointerDown {
                pointer_id: event.pointer_id(),
                primary: primary_pointer(event),
                position: event.position(),
            },
        );
        self.apply_commands(report);
        if !self
            .drag_host
            .borrow()
            .state(&self.header_drags[slot])
            .is_some_and(|state| state.is_active())
        {
            *self.reorder.borrow_mut() = None;
        }
    }

    fn header_pointer_move(&self, slot: usize, event: &mut PointerEvent) {
        if self
            .reorder
            .borrow()
            .as_ref()
            .is_none_or(|session| session.slot != slot)
        {
            return;
        }
        let pointer_id = event.pointer_id();
        let report = self.drag_host.borrow_mut().dispatch(
            &self.header_drags[slot],
            DragEvent::PointerMove {
                pointer_id,
                position: event.position(),
            },
        );
        self.apply_commands(report);
        let dragging = self
            .drag_host
            .borrow()
            .state(&self.header_drags[slot])
            .is_some_and(|state| state.is_dragging());
        if !dragging {
            return;
        }
        let pointer_x = event.position().x();
        let target = {
            let session = self.reorder.borrow();
            let Some(session) = session.as_ref() else {
                return;
            };
            reorder_target(session, pointer_x)
        };
        let changed = {
            let mut preview = self.preview.borrow_mut();
            let next = {
                let session = self.reorder.borrow();
                let session = session.as_ref().expect("the session is checked above");
                (target != session.origin_visual).then(|| (session.column.clone(), target))
            };
            if *preview == next {
                false
            } else {
                *preview = next;
                true
            }
        };
        if changed {
            self.relayout(false);
        }
    }

    fn header_pointer_up(&self, slot: usize, event: &mut PointerEvent) {
        let Some(session) = self.reorder.borrow_mut().take() else {
            return;
        };
        if session.slot != slot {
            *self.reorder.borrow_mut() = Some(session);
            return;
        }
        let was_dragging = self
            .drag_host
            .borrow()
            .state(&self.header_drags[slot])
            .is_some_and(|state| state.is_dragging());
        let report = self.drag_host.borrow_mut().dispatch(
            &self.header_drags[slot],
            DragEvent::PointerUp {
                pointer_id: event.pointer_id(),
            },
        );
        self.apply_commands(report);
        if was_dragging {
            let preview = self.preview.borrow_mut().take();
            let next = match preview {
                Some((column, target)) => {
                    move_column(&self.order.get(), &self.specs, &column, target)
                }
                None => self.order.get(),
            };
            self.relayout(false);
            self.propose_order(next);
            self.suppress_header_click.set(true);
            self.focus_header(&session.column);
        }
    }

    fn header_pointer_cancel(&self, slot: usize, event: &mut PointerEvent) {
        let Some(session) = self.reorder.borrow_mut().take() else {
            return;
        };
        if session.slot != slot {
            *self.reorder.borrow_mut() = Some(session);
            return;
        }
        let report = self.drag_host.borrow_mut().dispatch(
            &self.header_drags[slot],
            DragEvent::PointerCancel {
                pointer_id: event.pointer_id(),
            },
        );
        self.apply_commands(report);
        if self.preview.borrow_mut().take().is_some() {
            self.relayout(true);
        }
    }

    pub(crate) fn separator_pointer(&self, slot: usize, event: &mut PointerEvent) {
        match event.kind() {
            PointerEventKind::Down => self.separator_pointer_down(slot, event),
            PointerEventKind::Move => self.separator_pointer_move(slot, event),
            PointerEventKind::Up => {
                let Some(session) = self.resize.borrow_mut().take() else {
                    return;
                };
                if session.slot != slot {
                    *self.resize.borrow_mut() = Some(session);
                    return;
                }
                let report = self.drag_host.borrow_mut().dispatch(
                    &self.separator_drags[slot],
                    DragEvent::PointerUp {
                        pointer_id: event.pointer_id(),
                    },
                );
                self.apply_commands(report);
            }
            PointerEventKind::Cancel => self.separator_pointer_cancel(slot, event),
            PointerEventKind::Enter | PointerEventKind::Leave => {}
        }
    }

    fn separator_pointer_down(&self, slot: usize, event: &mut PointerEvent) {
        if self.is_disabled() || self.is_loading() || !primary_pointer(event) {
            return;
        }
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        let Some(spec) = self.spec(&column) else {
            return;
        };
        if !spec.resizable {
            return;
        }
        self.commit_edit_for_gesture();
        self.suppress_header_click.set(true);
        *self.resize.borrow_mut() = Some(ResizeSession {
            column: column.clone(),
            slot,
            start_x: event.position().x(),
            start_width: self.current_width(spec),
            direction: self.direction,
        });
        let report = self.drag_host.borrow_mut().dispatch(
            &self.separator_drags[slot],
            DragEvent::PointerDown {
                pointer_id: event.pointer_id(),
                primary: primary_pointer(event),
                position: event.position(),
            },
        );
        self.apply_commands(report);
        if !self
            .drag_host
            .borrow()
            .state(&self.separator_drags[slot])
            .is_some_and(|state| state.is_active())
        {
            *self.resize.borrow_mut() = None;
        }
    }

    fn separator_pointer_move(&self, slot: usize, event: &mut PointerEvent) {
        let Some((column, start_x, start_width, direction)) = self
            .resize
            .borrow()
            .as_ref()
            .filter(|session| session.slot == slot)
            .map(|session| {
                (
                    session.column.clone(),
                    session.start_x,
                    session.start_width,
                    session.direction,
                )
            })
        else {
            return;
        };
        let pointer_id = event.pointer_id();
        let report = self.drag_host.borrow_mut().dispatch(
            &self.separator_drags[slot],
            DragEvent::PointerMove {
                pointer_id,
                position: event.position(),
            },
        );
        self.apply_commands(report);
        let dragging = self
            .drag_host
            .borrow()
            .state(&self.separator_drags[slot])
            .is_some_and(|state| state.is_dragging());
        if !dragging {
            return;
        }
        let sign = if direction.is_rtl() { -1.0 } else { 1.0 };
        let delta = (event.position().x() - start_x) * sign;
        let Some(spec) = self.spec(&column) else {
            return;
        };
        let width = spec.clamp(start_width + delta);
        self.propose_width(&column, width);
    }

    fn separator_pointer_cancel(&self, slot: usize, event: &mut PointerEvent) {
        let Some(session) = self.resize.borrow_mut().take() else {
            return;
        };
        if session.slot != slot {
            *self.resize.borrow_mut() = Some(session);
            return;
        }
        let report = self.drag_host.borrow_mut().dispatch(
            &self.separator_drags[slot],
            DragEvent::PointerCancel {
                pointer_id: event.pointer_id(),
            },
        );
        self.apply_commands(report);
        self.propose_width(&session.column, session.start_width);
    }

    /// 正文滚轮：水平增量或 Shift+垂直增量驱动水平列窗口。
    pub(crate) fn body_wheel(&self, event: &mut WheelEvent) -> bool {
        if self.is_loading() || self.window.is_none() {
            return false;
        }
        let x = event.delta().x();
        let y = event.delta().y();
        let notches = if x != 0.0 {
            x
        } else if event.modifiers().shift() {
            y
        } else {
            0.0
        };
        if notches == 0.0 {
            return false;
        }
        let Some(count) = self.window_count() else {
            return false;
        };
        let order = self.order.get();
        let middle = middle_columns(&order, &self.specs);
        if middle.is_empty() {
            return false;
        }
        self.commit_edit_for_gesture();
        let mut steps = if notches > 0.0 { 1 } else { -1 };
        if self.direction.is_rtl() {
            steps = -steps;
        }
        let first = *self.window_first.borrow();
        let next = scroll_middle(first, steps, count, middle.len());
        event.consume();
        if next != first {
            *self.window_first.borrow_mut() = next;
            self.relayout(true);
            self.refresh();
        }
        true
    }
}

/// 指针位置对应的视觉列下标；`session` 记录按下时的列起点与宽度。
fn reorder_target(session: &ReorderSession, pointer_x: f32) -> usize {
    let count = session.widths.len();
    if count == 0 {
        return session.origin_visual;
    }
    let rtl = session.direction.is_rtl();
    let mut best = session.origin_visual;
    let mut best_distance = f32::INFINITY;
    for index in 0..count {
        let offset: f32 = if index == session.origin_visual {
            0.0
        } else if index > session.origin_visual {
            session.widths[session.origin_visual + 1..=index]
                .iter()
                .sum()
        } else {
            -session.widths[index..session.origin_visual]
                .iter()
                .sum::<f32>()
        };
        let start = session.cell_x + if rtl { -offset } else { offset };
        let width = session.widths[index];
        if pointer_x >= start && pointer_x < start + width {
            return index;
        }
        let center = start + width / 2.0;
        let distance = (pointer_x - center).abs();
        if distance < best_distance {
            best_distance = distance;
            best = index;
        }
    }
    best
}

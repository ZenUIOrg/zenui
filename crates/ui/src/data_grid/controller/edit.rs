//! 单元格编辑与单元格焦点：编辑会话、提交/取消、编辑器事件与焦点投影。
//!
//! 这些方法只读写 [`GridInner`] 的已提交视图与槽位注册表；编辑缓冲是运行时
//! `text-input` 的值来源，提交写回 Store（`Store` 策略）或只通知应用
//! （`Proposal` 策略）。单元格焦点与编辑器共用同一份活动地址，因此编辑结束
//! 后可以把焦点精确移回被编辑的单元格。

use super::*;

impl GridInner {
    fn cell_text(&self, row: TableRowKey, spec: &ColumnSpec) -> String {
        let Some(id) = self.store.id_of_key(row) else {
            return String::new();
        };
        self.store
            .with_row(id, |row| {
                row.cells().get(spec.index).cloned().unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 开始编辑活动单元格；没有活动行/列或编辑器不在当前槽位时拒绝。
    pub(super) fn start_edit_active(&self) -> bool {
        let Some(row) = self.active_row() else {
            return false;
        };
        let Some(column) = self.active_column() else {
            return false;
        };
        self.start_edit(CellAddr { row, column })
    }

    /// 开始编辑指定单元格；编辑器不在当前挂载的槽位时拒绝。
    pub(super) fn start_edit(&self, addr: CellAddr) -> bool {
        if !self.can_start_editing() || self.row_disabled(addr.row) {
            return false;
        }
        let Some(spec) = self.spec(&addr.column) else {
            return false;
        };
        if !spec.editable {
            return false;
        }
        if self.editing_addr().is_some_and(|current| current == addr) {
            return true;
        }
        if self.is_editing() {
            self.commit_edit(false, None);
        }
        let layout = self.slot_layout.get();
        let Some(slot) = layout.slot_of(&addr.column) else {
            return false;
        };
        if layout.column_at(slot) != Some(addr.column.as_str()) {
            return false;
        }
        let Some(editor) = self.editor_ref(addr.row, slot) else {
            return false;
        };
        let previous = self.cell_text(addr.row, spec);
        self.edit_buffer.set(previous.clone());
        *self.editing.borrow_mut() = Some(EditSession {
            cell: addr.clone(),
            previous,
        });
        *self.active_column.borrow_mut() = Some(addr.column.clone());
        self.model.borrow_mut().set_active(addr.row);
        self.refresh();
        let focus = editor.focus();
        if focus.is_ok() {
            true
        } else {
            *self.editing.borrow_mut() = None;
            self.refresh();
            false
        }
    }

    /// 提交当前编辑；`restore_focus` 决定是否把焦点移回单元格。
    ///
    /// 先运行编辑回调并检查取消：`details.cancel()` 阻止 `Store` 写回。
    pub(crate) fn commit_edit(&self, restore_focus: bool, source: Option<ChangeSource>) {
        let Some(session) = self.editing.borrow_mut().take() else {
            return;
        };
        let value = self.edit_buffer.get();
        let changed = value != session.previous;
        self.refresh();
        if changed {
            let reason = ChangeReason::InputCommit;
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            let edit = DataGridCellEdit::new(
                session.cell.row,
                session.cell.column.clone(),
                session.previous.clone(),
                value.clone(),
            );
            self.edit_mode.notify(edit, details.clone());
            if !details.is_canceled()
                && self.edit_mode.writes_store()
                && let Some(spec) = self.spec(&session.cell.column).cloned()
                && let Some(id) = self.store.id_of_key(session.cell.row)
            {
                let _ = self.store.update(id, |row| {
                    let mut cells = row.cells().to_vec();
                    if cells.len() <= spec.index {
                        cells.resize(spec.index + 1, String::new());
                    }
                    cells[spec.index] = value;
                    row.set_cells(cells);
                });
                self.refresh_row_labels();
            }
        }
        if restore_focus {
            self.restore_cell_focus(&session.cell);
        }
    }

    /// 手势接管前结束编辑。
    ///
    /// 排序、列宽、列序与水平滚轮不会产生新的焦点目标；明确把焦点还给
    /// 单元格，避免空闲编辑器继续持有焦点并吞掉后续按键。
    pub(super) fn commit_edit_for_gesture(&self, source: Option<ChangeSource>) {
        if self.is_editing() {
            self.commit_edit(true, source);
        }
    }

    /// 取消当前编辑并恢复单元格焦点。
    fn cancel_edit(&self) {
        let Some(session) = self.editing.borrow_mut().take() else {
            return;
        };
        self.refresh();
        self.restore_cell_focus(&session.cell);
    }

    fn refresh_row_labels(&self) {
        let mut info = self.info.borrow_mut();
        for row in info.iter_mut() {
            if let Some(id) = self.store.id_of_key(row.key)
                && let Some(updated) = self.store.get(id)
            {
                row.label = crate::table::row_text(&updated);
                row.disabled = updated.is_disabled();
            }
        }
        let labels: Vec<RovingItem<TableRowKey>> = info
            .iter()
            .map(|row| RovingItem::with_disabled(row.key, row.label.clone(), row.disabled))
            .collect();
        drop(info);
        self.roving_host
            .borrow_mut()
            .dispatch(&self.roving_key, RovingEvent::ItemsChanged(labels));
    }

    pub(crate) fn editor_input(&self, event: &mut zenui_runtime::InputEvent) {
        if self.is_editing() {
            self.edit_buffer.set(event.value().to_owned());
        }
    }

    pub(crate) fn editor_key(&self, event: &mut KeyEvent) {
        let source = Some(ChangeSource::Keyboard);
        match event.key() {
            Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.commit_edit(true, source);
                }
            }
            Key::Tab => {
                event.consume();
                self.commit_edit(true, source);
            }
            Key::Escape => {
                event.consume();
                self.cancel_edit();
            }
            _ => {}
        }
    }

    fn editor_slot_matches(&self, row: TableRowKey, slot: usize, addr: &CellAddr) -> bool {
        addr.row == row && self.slot_layout.get().column_at(slot) == Some(addr.column.as_str())
    }

    pub(crate) fn editor_focus(&self, row: TableRowKey, slot: usize) {
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        *self.focused.borrow_mut() = Some(CellAddr { row, column });
        self.focused_slot.set(Some(slot));
    }

    pub(crate) fn editor_blur(&self, row: TableRowKey, slot: usize, source: Option<ChangeSource>) {
        if let Some(addr) = self.editing_addr()
            && self.editor_slot_matches(row, slot, &addr)
        {
            self.commit_edit(false, source);
        }
        self.cell_blur(row, slot);
    }

    pub(crate) fn cell_focus(&self, row: TableRowKey, slot: usize) {
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        let addr = CellAddr { row, column };
        let suppressed = self.suppressed_focus.borrow_mut().take();
        *self.focused.borrow_mut() = Some(addr.clone());
        self.focused_slot.set(Some(slot));
        if suppressed.is_some_and(|(saved, saved_slot)| saved == addr && saved_slot == slot) {
            return;
        }
        self.sync_membership();
        self.sync_controlled();
        if self.is_disabled() || self.row_disabled(row) {
            return;
        }
        *self.active_column.borrow_mut() = Some(addr.column);
        self.model.borrow_mut().set_active(row);
        self.refresh();
    }

    pub(crate) fn cell_blur(&self, row: TableRowKey, slot: usize) {
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        let matches = self
            .focused
            .borrow()
            .as_ref()
            .is_some_and(|addr| addr.row == row && addr.column == column);
        if matches {
            *self.focused.borrow_mut() = None;
            self.focused_slot.set(None);
        }
    }
}

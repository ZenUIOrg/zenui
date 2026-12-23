//! 表头拖拽重排、列宽分隔线拖拽与水平滚轮。
//!
//! 这些手势与排序、编辑和选择共享 [`GridInner`] 的列状态；拆出独立子模块
//! 保持控制器文件在架构预算内，同时不复制任何行为状态。

use super::*;

impl GridInner {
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
            PointerEventKind::Enter | PointerEventKind::Leave | PointerEventKind::LostCapture => {}
        }
    }

    fn header_pointer_down(&self, slot: usize, event: &mut PointerEvent) {
        if self.is_disabled() || self.is_loading() || !primary_pointer(event) {
            return;
        }
        let Some(column) = self.slot_layout.get().column_at(slot).map(str::to_owned) else {
            return;
        };
        let source = Some(ChangeSource::of_input(
            EventSource::Pointer,
            Some(event.pointer_type()),
        ));
        self.commit_edit_for_gesture(source);
        let order = self.order.get();
        let Some(origin_visual) = order.iter().position(|candidate| *candidate == column) else {
            return;
        };
        let widths = order
            .iter()
            .map(|key| self.spec(key).map_or(0.0, |spec| self.current_width(spec)))
            .collect();
        let level = event
            .hit_path()
            .level(event.current_target())
            .copied()
            .filter(|level| level.inv_world_transform().is_some());
        let position = level
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position());
        let cell_x = if level.is_some() {
            0.0
        } else {
            event.target_rect().x()
        };
        *self.reorder.borrow_mut() = Some(ReorderSession {
            column,
            slot,
            origin_visual,
            cell_x,
            level,
            direction: self.direction,
            widths,
        });
        let report = self.drag_host.borrow_mut().dispatch(
            &self.header_drags[slot],
            DragEvent::PointerDown {
                pointer_id: event.pointer_id(),
                primary: primary_pointer(event),
                position,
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
        let Some(level) = self
            .reorder
            .borrow()
            .as_ref()
            .filter(|session| session.slot == slot)
            .map(|session| session.level)
        else {
            return;
        };
        let position = level
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position());
        let pointer_id = event.pointer_id();
        let report = self.drag_host.borrow_mut().dispatch(
            &self.header_drags[slot],
            DragEvent::PointerMove {
                pointer_id,
                position,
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
        let pointer_x = position.x();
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
            let source = Some(ChangeSource::of_input(
                EventSource::Pointer,
                Some(event.pointer_type()),
            ));
            self.propose_order(next, ChangeReason::Drag, source);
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
            PointerEventKind::Enter | PointerEventKind::Leave | PointerEventKind::LostCapture => {}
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
        let source = Some(ChangeSource::of_input(
            EventSource::Pointer,
            Some(event.pointer_type()),
        ));
        self.commit_edit_for_gesture(source);
        self.suppress_header_click.set(true);
        let level = event
            .hit_path()
            .level(event.current_target())
            .copied()
            .filter(|level| level.inv_world_transform().is_some());
        let position = level
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position());
        *self.resize.borrow_mut() = Some(ResizeSession {
            column: column.clone(),
            slot,
            start_x: position.x(),
            level,
            start_width: self.current_width(spec),
            direction: self.direction,
        });
        let report = self.drag_host.borrow_mut().dispatch(
            &self.separator_drags[slot],
            DragEvent::PointerDown {
                pointer_id: event.pointer_id(),
                primary: primary_pointer(event),
                position,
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
        let Some((column, start_x, level, start_width, direction)) = self
            .resize
            .borrow()
            .as_ref()
            .filter(|session| session.slot == slot)
            .map(|session| {
                (
                    session.column.clone(),
                    session.start_x,
                    session.level,
                    session.start_width,
                    session.direction,
                )
            })
        else {
            return;
        };
        let position = level
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position());
        let pointer_id = event.pointer_id();
        let report = self.drag_host.borrow_mut().dispatch(
            &self.separator_drags[slot],
            DragEvent::PointerMove {
                pointer_id,
                position,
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
        let delta = (position.x() - start_x) * sign;
        let Some(spec) = self.spec(&column) else {
            return;
        };
        let width = spec.clamp(start_width + delta);
        let source = Some(ChangeSource::of_input(
            EventSource::Pointer,
            Some(event.pointer_type()),
        ));
        self.propose_width(&column, width, ChangeReason::Drag, source);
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
        self.propose_width(
            &session.column,
            session.start_width,
            ChangeReason::Reset,
            None,
        );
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
        self.commit_edit_for_gesture(None);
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

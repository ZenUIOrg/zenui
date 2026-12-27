//! 滑块显式类型化上下文、核心交互状态机与构造器。

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{
    ChangeDetails, ChangeReason, ChangeSource, CommitDetails, resolve_source,
};
use zenui_runtime::{
    BlurEvent, ElementRef, ElementRefError, EventSource, FocusEvent, Key, MountError, MouseButton,
    NodeId, Owner, PointerEvent, PointerEventKind, PointerType, Read, Signal, element_ref, memo,
    signal,
};
use zenui_style::Direction;
use zenui_view::{HitLevel, Point, Rect};

use crate::control::{BoolProp, ContextSlot, DirectionProp};

use super::model::{
    SliderRange, format_default_value, fraction_along, key_target, move_thumb, normalize_values,
    percent_of, thumb_bounds, thumb_for_direction, thumb_for_press, value_at,
};
use super::types::{
    SliderChange, SliderChangeDetails, SliderCommit, SliderCommitDetails, SliderFormat,
    SliderOrientation, SliderThumbAlignment, SliderValues,
};

#[derive(Clone, Copy)]
enum DragGeometry {
    /// 命中了 `SliderTrack` 本身，携带轨道逆变换与本地尺寸（兼容旋转/缩放与带内边距控制区）。
    TrackLevel(HitLevel),
    /// 未命中轨道（如点击兄弟 thumb 或控制区内边距）：始终经控制区逆变换进入本地坐标系，
    /// 再按轨道相对控制区的本地原点与尺寸计算比例（兼容缩放、镜像、旋转与内边距）。
    ControlLevel {
        level: HitLevel,
        track_in_control: Option<(Point, (f32, f32))>,
    },
    /// 兜底：事件命中路径无可用逆变换时按轨道已提交矩形做坐标投影。
    TrackRect(Rect),
}

struct DragSession {
    drag_id: u64,
    pointer_id: u32,
    control_id: u64,
    active_thumb: Option<usize>,
    /// 本会话绑定到的活跃 thumb 注册 ID（卸载时立即作废会话并同一 turn 清零 `data-dragging`）。
    active_thumb_id: Option<u64>,
    /// 重叠 thumb 堆叠（按下在重合点时等首次移动方向仲裁）。
    pending_stack: Vec<usize>,
    /// 重叠 thumb 堆叠对应的 `(thumb_index, thumb_id)`。
    pending_thumb_ids: Vec<(usize, u64)>,
    press_value: f64,
    start_values: Vec<f64>,
    last_committed: Option<Vec<f64>>,
    changed: bool,
    commit_reason: ChangeReason,
    commit_source: ChangeSource,
    geometry: Option<DragGeometry>,
    /// 拖拽期间一旦 `disabled` 或 `read_only` 变真即置位，即使之后切回 `false` 也作废本会话。
    invalidated_by_gate: Cell<bool>,
}

struct RegisteredThumb {
    id: u64,
    index: usize,
    element: ElementRef,
    owner: Owner,
    /// 随 thumb owner 释放的存活哨兵，供 `dragging_thumb_tracked` 在卸载同一 turn 清零 `data-dragging`。
    alive: Signal<bool>,
}

pub(crate) struct SliderCore {
    pub(crate) range: SliderRange,
    mount_valid: bool,
    fixed_thumb_count: usize,
    pub(crate) orientation: SliderOrientation,
    pub(crate) direction: DirectionProp,
    pub(crate) thumb_alignment: SliderThumbAlignment,
    pub(crate) disabled: BoolProp,
    pub(crate) disabled_read: Read<bool>,
    pub(crate) read_only: BoolProp,
    pub(crate) read_only_read: Read<bool>,
    pub(crate) required: BoolProp,
    pub(crate) format: Option<SliderFormat>,
    source: SliderValues,
    local_values: Signal<Vec<f64>>,
    values_read: Read<Vec<f64>>,
    /// 单调递增的拖拽会话代际，确保卸载重挂后同 thumb 的新拖拽不会命中 `Signal::set` 等值跳过。
    next_drag_id: Cell<u64>,
    /// 当前正在拖拽的 `(drag_id, thumb_index)`（驱动 `data-dragging` 与 `z-20`）。
    pub(crate) dragging_thumb: Signal<Option<(u64, usize)>>,
    /// 最近活动/聚焦的 thumb 索引（驱动 `data-last-active` 与 `z-10`）。
    pub(crate) last_active_thumb: Signal<Option<usize>>,
    pub(crate) control_ref: ElementRef,
    pub(crate) track_ref: ElementRef,
    on_value_change: Option<SliderChange>,
    on_value_commit: Option<SliderCommit>,
    next_thumb_id: Cell<u64>,
    thumbs: RefCell<Vec<RegisteredThumb>>,
    next_control_id: Cell<u64>,
    /// 已挂载 `SliderControl` 的存活哨兵栈（按 `control_id` 索引，兼容 `<Show>` 替换分支与回滚）。
    control_alives: RefCell<Vec<(u64, Signal<bool>)>>,
    drag: RefCell<Option<DragSession>>,
}

impl SliderCore {
    #[allow(
        clippy::too_many_arguments,
        reason = "builder consolidates all slider configuration cleanly"
    )]
    fn new(
        source: SliderValues,
        range: SliderRange,
        orientation: SliderOrientation,
        direction: DirectionProp,
        thumb_alignment: SliderThumbAlignment,
        disabled: BoolProp,
        read_only: BoolProp,
        required: BoolProp,
        format: Option<SliderFormat>,
        on_value_change: Option<SliderChange>,
        on_value_commit: Option<SliderCommit>,
    ) -> Self {
        let initial_raw = source.read_once();
        let initial = normalize_values(&initial_raw, range);
        let mount_valid = range.can_fit_thumbs(initial_raw.len().max(1));
        let fixed_thumb_count = initial.len().max(1);
        let local_values = signal(initial);
        let values_read = {
            let src = source.clone();
            Read::from(memo(move || {
                if src.is_controlled() {
                    let raw = src.read_tracked();
                    normalize_values(&raw, range)
                } else {
                    local_values
                        .try_with(|raw| normalize_values(raw, range))
                        .unwrap_or_else(|_| normalize_values(&[], range))
                }
            }))
        };
        let disabled_read = disabled.as_fail_closed_read();
        let read_only_read = read_only.as_fail_closed_read();
        Self {
            range,
            mount_valid,
            fixed_thumb_count,
            orientation,
            direction,
            thumb_alignment,
            disabled,
            disabled_read,
            read_only,
            read_only_read,
            required,
            format,
            source,
            local_values,
            values_read,
            next_drag_id: Cell::new(1),
            dragging_thumb: signal(None),
            last_active_thumb: signal(None),
            control_ref: element_ref(),
            track_ref: element_ref(),
            on_value_change,
            on_value_commit,
            next_thumb_id: Cell::new(1),
            thumbs: RefCell::new(Vec::new()),
            next_control_id: Cell::new(1),
            control_alives: RefCell::new(Vec::new()),
            drag: RefCell::new(None),
        }
    }

    pub(crate) fn is_mount_valid(&self) -> bool {
        self.mount_valid
    }

    pub(crate) fn is_dynamic_thumb_count(&self) -> bool {
        self.source.is_dynamic_vec()
    }

    pub(crate) fn register_control(&self, alive_sig: Signal<bool>) -> u64 {
        let id = self.next_control_id.get();
        self.next_control_id.set(id.wrapping_add(1).max(1));
        self.control_alives.borrow_mut().push((id, alive_sig));
        id
    }

    /// 响应式读取当前仍在拖拽的 thumb；严格校验拖拽代际、对应 `SliderControl` 与活跃 thumb
    /// 的存活哨兵，任一卸载都在同一 turn 清零 `data-dragging`，重挂后再拖同 thumb 必推进代际。
    pub(crate) fn dragging_thumb_tracked(&self) -> Option<usize> {
        let (drag_id, thumb) = self.dragging_thumb.try_get().ok().flatten()?;
        let (control_id, active_thumb_id, pending_thumb_ids) = {
            let guard = self.drag.borrow();
            let session = guard.as_ref()?;
            if session.drag_id != drag_id {
                return None;
            }
            (
                session.control_id,
                session.active_thumb_id,
                session.pending_thumb_ids.clone(),
            )
        };
        let ctrl_alive = self
            .control_alives
            .borrow()
            .iter()
            .find(|(id, _)| *id == control_id)
            .map(|(_, s)| *s)?;
        if ctrl_alive.try_get() != Ok(true) {
            return None;
        }
        if let Some(tid) = active_thumb_id {
            let thumb_alive = self
                .thumbs
                .borrow()
                .iter()
                .find(|t| t.id == tid)
                .map(|t| t.alive)?;
            if thumb_alive.try_get() != Ok(true) {
                return None;
            }
        }
        if !pending_thumb_ids.is_empty() {
            let alives: Option<Vec<Signal<bool>>> = {
                let thumbs = self.thumbs.borrow();
                pending_thumb_ids
                    .iter()
                    .map(|&(_, tid)| thumbs.iter().find(|t| t.id == tid).map(|t| t.alive))
                    .collect()
            };
            let alives = alives?;
            if alives.into_iter().any(|sig| sig.try_get() != Ok(true)) {
                return None;
            }
        }
        Some(thumb)
    }

    pub(crate) fn current_values(&self) -> Vec<f64> {
        let raw = if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.local_values.try_get_once().unwrap_or_default()
        };
        normalize_values(&raw, self.range)
    }

    pub(crate) fn values_tracked(&self) -> Vec<f64> {
        if self.source.is_controlled() {
            let raw = self.source.read_tracked();
            normalize_values(&raw, self.range)
        } else {
            self.local_values
                .try_with(|raw| normalize_values(raw, self.range))
                .unwrap_or_else(|_| normalize_values(&[], self.range))
        }
    }

    pub(crate) fn format_one(&self, value: f64) -> String {
        match &self.format {
            Some(f) => f.format(value),
            None => format_default_value(value, self.range),
        }
    }

    pub(crate) fn format_all(&self, values: &[f64]) -> String {
        values
            .iter()
            .map(|&v| self.format_one(v))
            .collect::<Vec<_>>()
            .join(" – ")
    }

    pub(crate) fn register_thumb(
        &self,
        index: usize,
        element: ElementRef,
        owner: Owner,
        alive: Signal<bool>,
    ) -> Result<u64, MountError> {
        let limit = if self.is_dynamic_thumb_count() {
            self.current_values().len().max(1)
        } else {
            self.fixed_thumb_count
        };
        if index >= limit {
            return Err(MountError::Component("SliderThumb"));
        }
        {
            let thumbs = self.thumbs.borrow();
            if thumbs
                .iter()
                .any(|t| t.index == index && !t.owner.is_being_replaced())
            {
                return Err(MountError::Component("SliderThumb"));
            }
        }
        let id = self.next_thumb_id.get();
        self.next_thumb_id.set(id.wrapping_add(1).max(1));
        self.thumbs.borrow_mut().push(RegisteredThumb {
            id,
            index,
            element,
            owner,
            alive,
        });
        Ok(id)
    }

    pub(crate) fn unregister_thumb(&self, id: u64) {
        self.thumbs.borrow_mut().retain(|t| t.id != id);
        if let Ok(mut guard) = self.drag.try_borrow_mut()
            && guard.as_ref().is_some_and(|s| {
                s.active_thumb_id == Some(id)
                    || s.pending_thumb_ids.iter().any(|&(_, tid)| tid == id)
            })
        {
            guard.take();
        }
    }

    fn live_thumb_id(&self, index: usize) -> Option<u64> {
        self.thumbs
            .borrow()
            .iter()
            .find(|t| t.index == index && !t.owner.is_being_replaced())
            .map(|t| t.id)
    }

    fn thumb_id_live(&self, id: u64) -> bool {
        self.thumbs
            .borrow()
            .iter()
            .any(|t| t.id == id && !t.owner.is_being_replaced())
    }

    fn is_internal_node(&self, node: NodeId) -> bool {
        let key = node.presentation_key();
        if self
            .control_ref
            .anchor()
            .is_ok_and(|a| a.presentation_key() == key)
        {
            return true;
        }
        self.thumbs.borrow().iter().any(|t| {
            !t.owner.is_being_replaced()
                && t.element
                    .anchor()
                    .is_ok_and(|a| a.presentation_key() == key)
        })
    }

    pub(crate) fn focus_thumb(&self, index: usize) -> Result<(), ElementRefError> {
        let el = self
            .thumbs
            .borrow()
            .iter()
            .find(|t| t.index == index && !t.owner.is_being_replaced())
            .map(|t| t.element);
        match el {
            Some(el) => el.focus(),
            None => Err(ElementRefError::Unbound),
        }
    }

    pub(crate) fn thumb_bounds_tracked(&self, index: usize) -> (f64, f64) {
        let vals = self.values_tracked();
        thumb_bounds(&vals, index, self.range)
    }

    pub(crate) fn thumb_value_for(vals: &[f64], index: usize, min: f64) -> f64 {
        vals.get(index)
            .or_else(|| vals.last())
            .copied()
            .unwrap_or(min)
    }

    pub(crate) fn thumb_percent_tracked(&self, index: usize) -> f32 {
        let vals = self.values_tracked();
        let v = Self::thumb_value_for(&vals, index, self.range.min);
        percent_of(v, self.range)
    }

    pub(crate) fn indicator_percents_tracked(&self) -> (f32, f32) {
        let vals = self.values_tracked();
        let start = if vals.len() > 1 {
            percent_of(vals[0], self.range)
        } else {
            0.0
        };
        let end = percent_of(*vals.last().unwrap_or(&self.range.min), self.range);
        let size = (end - start).max(0.0);
        (start, size)
    }

    fn commit_values(
        &self,
        next: Vec<f64>,
        thumb: Option<usize>,
        reason: ChangeReason,
        source: ChangeSource,
    ) -> bool {
        let details = SliderChangeDetails::new(ChangeDetails::new(reason, source), thumb);
        if let Some(handler) = &self.on_value_change
            && (!handler.emit(&next, details.clone()) || details.is_canceled())
        {
            return false;
        }
        if !self.source.is_controlled() {
            self.local_values.set(next);
        }
        true
    }

    /// 受控模式下若父级在 `on_value_change` 中未同步回写（例如仅在 `on_value_commit` 时提交），
    /// 提交回调仍透传本次提案的最终规范化值；若父级已同步回写，则以父级最新权威值为准。
    fn resolve_committed_values(&self, before: &[f64], proposed: Vec<f64>) -> Vec<f64> {
        let after = self.current_values();
        if self.source.is_controlled() && after == before {
            proposed
        } else {
            after
        }
    }

    pub(crate) fn set_all_values(
        &self,
        values: &[f64],
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if self.disabled.read_once_or(true)
            || self.read_only.read_once_or(true)
            || values.is_empty()
            || !self.range.can_fit_thumbs(values.len())
        {
            return false;
        }
        if !self.is_dynamic_thumb_count() && values.len() != self.fixed_thumb_count {
            return false;
        }
        let before = self.current_values();
        let next = normalize_values(values, self.range);
        if next == before {
            return false;
        }
        let resolved = resolve_source(reason, source, None);
        if !self.commit_values(next.clone(), None, reason, resolved) {
            return false;
        }
        if let Some(commit) = &self.on_value_commit {
            let final_vals = self.resolve_committed_values(&before, next);
            let _ = commit.emit(
                &final_vals,
                SliderCommitDetails::new(CommitDetails::new(reason, resolved), None),
            );
        }
        true
    }

    fn resolve_drag_geometry(
        &self,
        event: &PointerEvent,
        cached: Option<DragGeometry>,
    ) -> Option<DragGeometry> {
        if let Ok(track_anchor) = self.track_ref.anchor() {
            let track_key = track_anchor.presentation_key();
            if let Some(track_level) = event
                .hit_path()
                .levels()
                .iter()
                .find(|l| l.node().presentation_key() == track_key)
                .copied()
                .filter(|l| l.inv_world_transform().is_some())
            {
                return Some(DragGeometry::TrackLevel(track_level));
            }
        }
        if matches!(cached, Some(DragGeometry::TrackLevel(_))) {
            return cached;
        }
        let track_rect = self.track_ref.rect().ok().flatten().filter(|r| {
            if self.orientation.is_vertical() {
                r.height() > 0.0
            } else {
                r.width() > 0.0
            }
        });
        if let Some(ctrl_level) = event
            .hit_path()
            .level(event.current_target())
            .copied()
            .filter(|l| l.inv_world_transform().is_some())
        {
            // `ElementRef::rect()` 是未应用 CSS 变换的绝对布局边框盒；与同坐标系的控制区
            // 布局盒相减即得到轨道在控制区本地坐标中的精确原点与尺寸，兼容缩放、镜像、旋转与内边距。
            let ctrl_layout_rect = self.control_ref.rect().ok().flatten().or_else(|| {
                ctrl_level
                    .inv_world_transform()
                    .filter(|&[a, b, c, d, _, _]| {
                        (a - 1.0).abs() <= 1e-5
                            && b.abs() <= 1e-5
                            && c.abs() <= 1e-5
                            && (d - 1.0).abs() <= 1e-5
                    })
                    .map(|_| ctrl_level.rect())
            });
            let track_in_control = track_rect.zip(ctrl_layout_rect).map(|(tr, cr)| {
                (
                    Point::new(tr.x() - cr.x(), tr.y() - cr.y()),
                    (tr.width(), tr.height()),
                )
            });
            return Some(DragGeometry::ControlLevel {
                level: ctrl_level,
                track_in_control,
            });
        }
        if cached.is_some() {
            return cached;
        }
        track_rect.map(DragGeometry::TrackRect)
    }

    fn pointer_to_value(
        &self,
        event: &PointerEvent,
        cached: Option<DragGeometry>,
    ) -> (f64, Option<DragGeometry>) {
        let geom = self.resolve_drag_geometry(event, cached);
        let vertical = self.orientation.is_vertical();
        let rtl = self.direction.is_rtl_once();
        let frac = match geom {
            Some(DragGeometry::TrackLevel(level))
                if level.scene_to_local(event.position()).is_some() =>
            {
                let local = level.scene_to_local(event.position()).unwrap();
                fraction_along(
                    local,
                    Point::new(0.0, 0.0),
                    level.local_size(),
                    vertical,
                    rtl,
                )
            }
            Some(DragGeometry::ControlLevel {
                level,
                track_in_control,
            }) if level.scene_to_local(event.position()).is_some() => {
                let local = level.scene_to_local(event.position()).unwrap();
                let (origin, size) =
                    track_in_control.unwrap_or((Point::new(0.0, 0.0), level.local_size()));
                fraction_along(local, origin, size, vertical, rtl)
            }
            Some(DragGeometry::TrackRect(rect)) => fraction_along(
                event.position(),
                Point::new(rect.x(), rect.y()),
                (rect.width(), rect.height()),
                vertical,
                rtl,
            ),
            _ => {
                let rect = event
                    .hit_path()
                    .level(event.current_target())
                    .map(|l| l.rect())
                    .unwrap_or_else(|| event.target_rect());
                fraction_along(
                    event.position(),
                    Point::new(rect.x(), rect.y()),
                    (rect.width(), rect.height()),
                    vertical,
                    rtl,
                )
            }
        };
        (value_at(frac, self.range), geom)
    }

    pub(crate) fn note_gate_blocked_in_memo(&self) {
        if let Ok(guard) = self.drag.try_borrow()
            && let Some(session) = guard.as_ref()
        {
            session.invalidated_by_gate.set(true);
        }
    }

    /// 仅在已无任何活动 `DragSession` 时清理残留的 `dragging_thumb` 与捕获
    /// （例如 `unregister_thumb` 已清空 `self.drag`）；存在另一指针/控件的活动会话时
    /// 绝不误清或释放捕获，避免第二指针劫持主拖拽。
    fn clear_stale_drag_marker(&self) {
        if self.drag.borrow().is_none()
            && self.dragging_thumb.try_get_once().ok().flatten().is_some()
        {
            let _ = self.control_ref.release_pointer();
            self.dragging_thumb.set(None);
        }
    }

    pub(crate) fn cancel_active_drag(&self) {
        if self.drag.borrow_mut().take().is_some() {
            let _ = self.control_ref.release_pointer();
            self.dragging_thumb.set(None);
        } else {
            self.clear_stale_drag_marker();
        }
    }

    pub(crate) fn clear_drag_on_cleanup(&self, control_id: u64) {
        if self
            .drag
            .borrow()
            .as_ref()
            .is_some_and(|s| s.control_id == control_id)
        {
            self.drag.borrow_mut().take();
        }
        self.control_alives
            .borrow_mut()
            .retain(|(id, _)| *id != control_id);
    }

    pub(crate) fn on_pointer(&self, control_id: u64, event: &PointerEvent) -> bool {
        let kind = event.kind();
        let pointer_id = event.pointer_id();
        let source = ChangeSource::of_input(EventSource::Pointer, Some(event.pointer_type()));
        match kind {
            PointerEventKind::Down => {
                if !primary_pointer(event)
                    || self.drag.borrow().is_some()
                    || self.disabled.read_once_or(true)
                {
                    return false;
                }
                let (pressed_val, geom) = self.pointer_to_value(event, None);
                let values = self.current_values();
                let (picked, stack) = thumb_for_press(&values, pressed_val);
                let focus_idx = picked.or_else(|| stack.first().copied()).unwrap_or(0);

                if self.read_only.read_once_or(true) {
                    let _ = self.focus_thumb(focus_idx);
                    self.last_active_thumb.set(Some(focus_idx));
                    return true;
                }

                let drag_id = self.next_drag_id.get();
                self.next_drag_id.set(drag_id.wrapping_add(1).max(1));
                let active_thumb_id = picked.and_then(|idx| self.live_thumb_id(idx));
                let pending_thumb_ids: Vec<(usize, u64)> = if picked.is_none() {
                    stack
                        .iter()
                        .filter_map(|&idx| self.live_thumb_id(idx).map(|tid| (idx, tid)))
                        .collect()
                } else {
                    Vec::new()
                };
                let _ = self.focus_thumb(focus_idx);
                let _ = self.control_ref.capture_pointer();
                self.last_active_thumb.set(Some(focus_idx));
                self.dragging_thumb.set(Some((drag_id, focus_idx)));

                let mut changed = false;
                let mut last_committed = None;
                if let Some(thumb) = picked
                    && let Some(next) = move_thumb(&values, thumb, pressed_val, self.range)
                    && self.commit_values(
                        next.clone(),
                        Some(thumb),
                        ChangeReason::TrackPress,
                        source,
                    )
                {
                    changed = true;
                    last_committed = Some(self.resolve_committed_values(&values, next));
                }

                // 若按下回调把控件切为禁用/只读或卸载了目标/待决 thumb，立即释放捕获并中止建立拖拽会话。
                let active_missing = active_thumb_id.is_some_and(|tid| !self.thumb_id_live(tid))
                    || pending_thumb_ids
                        .iter()
                        .any(|&(_, tid)| !self.thumb_id_live(tid));
                if active_missing
                    || self.disabled.read_once_or(true)
                    || self.read_only.read_once_or(true)
                {
                    let _ = self.control_ref.release_pointer();
                    self.dragging_thumb.set(None);
                    return true;
                }

                *self.drag.borrow_mut() = Some(DragSession {
                    drag_id,
                    pointer_id,
                    control_id,
                    active_thumb: picked,
                    active_thumb_id,
                    pending_stack: stack,
                    pending_thumb_ids,
                    press_value: pressed_val,
                    start_values: values,
                    last_committed,
                    changed,
                    commit_reason: ChangeReason::TrackPress,
                    commit_source: source,
                    geometry: geom,
                    invalidated_by_gate: Cell::new(false),
                });
                true
            }
            PointerEventKind::Move => {
                let (
                    drag_id,
                    cached_geom,
                    active_thumb,
                    active_thumb_id,
                    pending_stack,
                    pending_thumb_ids,
                    press_value,
                    start_values,
                    last_committed,
                    invalidated,
                ) = {
                    let guard = self.drag.borrow();
                    let Some(session) = guard.as_ref() else {
                        drop(guard);
                        self.clear_stale_drag_marker();
                        return false;
                    };
                    if session.pointer_id != pointer_id || session.control_id != control_id {
                        return false;
                    }
                    (
                        session.drag_id,
                        session.geometry,
                        session.active_thumb,
                        session.active_thumb_id,
                        session.pending_stack.clone(),
                        session.pending_thumb_ids.clone(),
                        session.press_value,
                        session.start_values.clone(),
                        session.last_committed.clone(),
                        session.invalidated_by_gate.get(),
                    )
                };
                let thumb_gone = active_thumb_id.is_some_and(|tid| !self.thumb_id_live(tid))
                    || pending_thumb_ids
                        .iter()
                        .any(|&(_, tid)| !self.thumb_id_live(tid));
                if invalidated
                    || thumb_gone
                    || self.disabled.read_once_or(true)
                    || self.read_only.read_once_or(true)
                {
                    self.cancel_drag(control_id, pointer_id);
                    return true;
                }
                let (raw_val, next_geom) = self.pointer_to_value(event, cached_geom);
                if matches!(
                    next_geom,
                    Some(DragGeometry::TrackLevel(_) | DragGeometry::ControlLevel { .. })
                ) && let Some(s) = self.drag.borrow_mut().as_mut()
                    && s.drag_id == drag_id
                {
                    s.geometry = next_geom;
                }
                let thumb = match active_thumb {
                    Some(t) => Some(t),
                    None => {
                        let dir = raw_val - press_value;
                        if dir.abs() > f64::EPSILON {
                            let resolved = thumb_for_direction(&pending_stack, dir);
                            if let Some(idx) = resolved {
                                let resolved_id = self.live_thumb_id(idx);
                                if !pending_thumb_ids.is_empty() && resolved_id.is_none() {
                                    self.cancel_drag(control_id, pointer_id);
                                    return true;
                                }
                                if let Some(s) = self.drag.borrow_mut().as_mut()
                                    && s.drag_id == drag_id
                                {
                                    s.active_thumb = Some(idx);
                                    s.active_thumb_id = resolved_id;
                                    s.pending_thumb_ids.clear();
                                }
                                self.last_active_thumb.set(Some(idx));
                                self.dragging_thumb.set(Some((drag_id, idx)));
                                let _ = self.focus_thumb(idx);
                            }
                            resolved
                        } else {
                            None
                        }
                    }
                };
                let Some(thumb) = thumb else {
                    return true;
                };
                let values = self.current_values();
                let base_values = if self.source.is_controlled() && values == start_values {
                    last_committed.as_deref().unwrap_or(values.as_slice())
                } else {
                    values.as_slice()
                };
                if let Some(next) = move_thumb(base_values, thumb, raw_val, self.range) {
                    if self.commit_values(next.clone(), Some(thumb), ChangeReason::Drag, source) {
                        let resolved_vals = self.resolve_committed_values(&values, next);
                        if let Some(s) = self.drag.borrow_mut().as_mut()
                            && s.drag_id == drag_id
                        {
                            s.changed = true;
                            s.commit_reason = ChangeReason::Drag;
                            s.commit_source = source;
                            s.last_committed = Some(resolved_vals);
                        }
                    }
                    let post_invalidated = self
                        .drag
                        .borrow()
                        .as_ref()
                        .is_some_and(|s| s.drag_id == drag_id && s.invalidated_by_gate.get());
                    // 对称于 Down：若 Move 期间的回调切换了禁用或只读，立即取消并释放捕获。
                    if post_invalidated
                        || self.disabled.read_once_or(true)
                        || self.read_only.read_once_or(true)
                    {
                        self.cancel_drag(control_id, pointer_id);
                        return true;
                    }
                }
                true
            }
            PointerEventKind::Up => {
                let finished = {
                    let mut guard = self.drag.borrow_mut();
                    if guard
                        .as_ref()
                        .is_some_and(|s| s.pointer_id == pointer_id && s.control_id == control_id)
                    {
                        guard.take()
                    } else {
                        None
                    }
                };
                let Some(session) = finished else {
                    self.clear_stale_drag_marker();
                    return false;
                };
                let invalidated = session.invalidated_by_gate.get();
                let thumb_gone = session
                    .active_thumb_id
                    .is_some_and(|tid| !self.thumb_id_live(tid))
                    || session
                        .pending_thumb_ids
                        .iter()
                        .any(|&(_, tid)| !self.thumb_id_live(tid));
                let _ = self.control_ref.release_pointer();
                self.dragging_thumb.set(None);
                if !invalidated
                    && !thumb_gone
                    && session.changed
                    && !self.disabled.read_once_or(true)
                    && !self.read_only.read_once_or(true)
                    && let Some(commit) = &self.on_value_commit
                {
                    let after = self.current_values();
                    let final_vals = if self.source.is_controlled() && after == session.start_values
                    {
                        session.last_committed.unwrap_or(after)
                    } else {
                        after
                    };
                    let _ = commit.emit(
                        &final_vals,
                        SliderCommitDetails::new(
                            CommitDetails::new(session.commit_reason, session.commit_source),
                            session.active_thumb,
                        ),
                    );
                }
                true
            }
            PointerEventKind::Cancel | PointerEventKind::LostCapture => {
                self.cancel_drag(control_id, pointer_id)
            }
            PointerEventKind::Enter | PointerEventKind::Leave => false,
        }
    }

    fn cancel_drag(&self, control_id: u64, pointer_id: u32) -> bool {
        let should_release = {
            let mut guard = self.drag.borrow_mut();
            if guard
                .as_ref()
                .is_some_and(|s| s.pointer_id == pointer_id && s.control_id == control_id)
            {
                guard.take();
                true
            } else {
                false
            }
        };
        if should_release {
            let _ = self.control_ref.release_pointer();
            self.dragging_thumb.set(None);
            true
        } else {
            self.clear_stale_drag_marker();
            false
        }
    }

    pub(crate) fn on_blur(&self, control_id: Option<u64>, event: &BlurEvent) {
        if let Some(related) = event.related_target()
            && self.is_internal_node(related)
        {
            return;
        }
        if let Some(cid) = control_id
            && !self
                .drag
                .borrow()
                .as_ref()
                .is_some_and(|s| s.control_id == cid)
        {
            return;
        }
        self.cancel_active_drag();
    }

    pub(crate) fn on_thumb_focus(&self, index: usize, _event: &FocusEvent) {
        self.last_active_thumb.set(Some(index));
    }

    pub(crate) fn on_control_focus_proxy(&self, _event: &FocusEvent) {
        let preferred = self
            .last_active_thumb
            .try_get_once()
            .ok()
            .flatten()
            .unwrap_or(0);
        if self.focus_thumb(preferred).is_ok() {
            return;
        }
        if preferred != 0 && self.focus_thumb(0).is_ok() {
            self.last_active_thumb.set(Some(0));
            return;
        }
        let fallback = self
            .thumbs
            .borrow()
            .iter()
            .filter(|t| !t.owner.is_being_replaced())
            .min_by_key(|t| t.index)
            .map(|t| (t.index, t.element));
        if let Some((idx, el)) = fallback
            && el.focus().is_ok()
        {
            self.last_active_thumb.set(Some(idx));
        }
    }

    pub(crate) fn on_key(&self, index: usize, key: Key, shift: bool) -> bool {
        if self.drag.borrow().is_some()
            || self.disabled.read_once_or(true)
            || self.read_only.read_once_or(true)
        {
            return false;
        }
        let values = self.current_values();
        let Some(target) = key_target(
            key,
            shift,
            self.orientation.is_vertical(),
            self.direction.is_rtl_once(),
            &values,
            index,
            self.range,
        ) else {
            return false;
        };
        self.last_active_thumb.set(Some(index));
        if let Some(next) = move_thumb(&values, index, target, self.range)
            && self.commit_values(
                next.clone(),
                Some(index),
                ChangeReason::StepKey,
                ChangeSource::Keyboard,
            )
            && let Some(commit) = &self.on_value_commit
        {
            let final_vals = self.resolve_committed_values(&values, next);
            let _ = commit.emit(
                &final_vals,
                SliderCommitDetails::new(
                    CommitDetails::new(ChangeReason::StepKey, ChangeSource::Keyboard),
                    Some(index),
                ),
            );
        }
        true
    }

    pub(crate) fn on_a11y_input(
        &self,
        index: usize,
        raw: f64,
        source: Option<ChangeSource>,
    ) -> bool {
        if self.disabled.read_once_or(true) || self.read_only.read_once_or(true) || !raw.is_finite()
        {
            return false;
        }
        let values = self.current_values();
        let resolved = resolve_source(ChangeReason::AccessibilityAdjust, source, None);
        if let Some(next) = move_thumb(&values, index, raw, self.range)
            && self.commit_values(
                next.clone(),
                Some(index),
                ChangeReason::AccessibilityAdjust,
                resolved,
            )
            && let Some(commit) = &self.on_value_commit
        {
            let final_vals = self.resolve_committed_values(&values, next);
            let _ = commit.emit(
                &final_vals,
                SliderCommitDetails::new(
                    CommitDetails::new(ChangeReason::AccessibilityAdjust, resolved),
                    Some(index),
                ),
            );
        }
        true
    }
}

fn primary_pointer(event: &PointerEvent) -> bool {
    event.is_primary()
        && match event.button() {
            Some(MouseButton::Primary) => true,
            None => matches!(event.pointer_type(), PointerType::Touch | PointerType::Pen),
            Some(_) => false,
        }
}

/// 显式类型化滑块上下文（ADR-0066）：在 [`super::Slider`]、[`super::SliderControl`]、
/// [`super::SliderTrack`]、[`super::SliderIndicator`]、[`super::SliderThumb`] 与
/// [`super::SliderValue`] 之间共享统一状态与交互控制；`Copy` 句柄随 owner 自动释放。
#[derive(Clone, Copy)]
pub struct SliderContext {
    slot: ContextSlot<SliderCore>,
}

impl fmt::Debug for SliderContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let core = self.slot.get();
        f.debug_struct("SliderContext")
            .field("values", &core.as_ref().map(|c| c.current_values()))
            .field("range", &core.as_ref().map(|c| c.range))
            .field("orientation", &core.as_ref().map(|c| c.orientation))
            .finish()
    }
}

impl SliderContext {
    /// 以默认 `[0, 100]` 范围、步长 `1` 构造滑块上下文。
    pub fn new(value: impl Into<SliderValues>) -> Self {
        Self::builder(value).build()
    }

    /// 构造器入口，按需配置范围、步长、最小 thumb 间距、方向、RTL、禁用/只读与回调。
    pub fn builder(value: impl Into<SliderValues>) -> SliderContextBuilder {
        SliderContextBuilder {
            value: value.into(),
            min: 0.0,
            max: 100.0,
            step: 1.0,
            large_step: None,
            min_steps_between_thumbs: 0,
            orientation: SliderOrientation::Horizontal,
            direction: DirectionProp::default(),
            thumb_alignment: SliderThumbAlignment::Center,
            disabled: BoolProp::default(),
            read_only: BoolProp::default(),
            required: BoolProp::default(),
            format: None,
            on_value_change: None,
            on_value_commit: None,
        }
    }

    pub(crate) fn core(self) -> Option<Rc<SliderCore>> {
        self.slot.get()
    }

    /// 响应式读取规范化后的滑块值列表。
    pub fn values(&self) -> Read<Vec<f64>> {
        self.slot
            .get()
            .map_or_else(|| Read::Static(Vec::new()), |c| c.values_read.clone())
    }

    /// 当前 thumb 数量（至少 1）。
    pub fn thumb_count(&self) -> usize {
        self.slot
            .get()
            .map_or(1, |c| c.current_values().len().max(1))
    }

    /// 范围与步进配置。
    pub fn range(&self) -> SliderRange {
        self.slot
            .get()
            .map_or_else(SliderRange::default, |c| c.range)
    }

    /// 轨道方向。
    pub fn orientation(&self) -> SliderOrientation {
        self.slot
            .get()
            .map_or(SliderOrientation::Horizontal, |c| c.orientation)
    }

    /// 当前文本方向（非追踪快照）。
    pub fn direction(&self) -> Direction {
        self.slot
            .get()
            .map_or(Direction::Ltr, |c| c.direction.read_once())
    }

    /// 校验范围与最小 thumb 间距是否合法可行（在根部件挂载期自动校验）。
    pub fn is_valid(&self) -> bool {
        self.slot.get().is_some_and(|c| c.is_mount_valid())
    }
}

/// [`SliderContext`] 的流式构造器。
#[derive(Clone, Debug)]
pub struct SliderContextBuilder {
    value: SliderValues,
    min: f64,
    max: f64,
    step: f64,
    large_step: Option<f64>,
    min_steps_between_thumbs: u32,
    orientation: SliderOrientation,
    direction: DirectionProp,
    thumb_alignment: SliderThumbAlignment,
    disabled: BoolProp,
    read_only: BoolProp,
    required: BoolProp,
    format: Option<SliderFormat>,
    on_value_change: Option<SliderChange>,
    on_value_commit: Option<SliderCommit>,
}

impl SliderContextBuilder {
    /// 设置下限（默认 `0.0`）。
    #[must_use]
    pub const fn min(mut self, min: f64) -> Self {
        self.min = min;
        self
    }

    /// 设置上限（默认 `100.0`）。
    #[must_use]
    pub const fn max(mut self, max: f64) -> Self {
        self.max = max;
        self
    }

    /// 设置单步步长（默认 `1.0`）。
    #[must_use]
    pub const fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// 设置 PageUp/PageDown 与 Shift+方向键的大步增量（默认 `step * 10`）。
    #[must_use]
    pub const fn large_step(mut self, large_step: f64) -> Self {
        self.large_step = Some(large_step);
        self
    }

    /// 设置相邻 thumb 之间的最小步数间距（默认 `0`）。
    #[must_use]
    pub const fn min_steps_between_thumbs(mut self, steps: u32) -> Self {
        self.min_steps_between_thumbs = steps;
        self
    }

    /// 设置水平或垂直方向。
    #[must_use]
    pub const fn orientation(mut self, orientation: SliderOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// 设置文本方向（支持静态 [`Direction`] 或响应式读源；水平 RTL 交换左右方向键与指针起点）。
    #[must_use]
    pub fn direction(mut self, direction: impl Into<DirectionProp>) -> Self {
        self.direction = direction.into();
        self
    }

    /// 设置 thumb 端点对齐模式（默认 [`SliderThumbAlignment::Center`]）。
    #[must_use]
    pub const fn thumb_alignment(mut self, alignment: SliderThumbAlignment) -> Self {
        self.thumb_alignment = alignment;
        self
    }

    /// 设置禁用状态。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置只读状态。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 设置必填标记（发布 `data-required`）。
    #[must_use]
    pub fn required(mut self, required: impl Into<BoolProp>) -> Self {
        self.required = required.into();
        self
    }

    /// 设置自定义值格式化器。
    #[must_use]
    pub fn format(mut self, format: impl Into<SliderFormat>) -> Self {
        self.format = Some(format.into());
        self
    }

    /// 设置每次值变更前的可取消回调。
    #[must_use]
    pub fn on_value_change(mut self, handler: impl Into<SliderChange>) -> Self {
        self.on_value_change = Some(handler.into());
        self
    }

    /// 设置手势结束提交回调。
    #[must_use]
    pub fn on_value_commit(mut self, handler: impl Into<SliderCommit>) -> Self {
        self.on_value_commit = Some(handler.into());
        self
    }

    /// 完成构建并绑定到当前组件 owner。
    pub fn build(self) -> SliderContext {
        let range = SliderRange {
            min: self.min,
            max: self.max,
            step: self.step,
            large_step: self.large_step.unwrap_or(self.step * 10.0),
            min_steps_between_thumbs: self.min_steps_between_thumbs,
        };
        SliderContext {
            slot: ContextSlot::new(SliderCore::new(
                self.value,
                range,
                self.orientation,
                self.direction,
                self.thumb_alignment,
                self.disabled,
                self.read_only,
                self.required,
                self.format,
                self.on_value_change,
                self.on_value_commit,
            )),
        }
    }
}

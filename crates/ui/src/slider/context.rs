//! 滑块显式类型化上下文、值来源、回调与交互控制器（统一支持单值、范围与任意多 thumb）。

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use zenui_behavior::kernel::{
    ChangeDetails, ChangeReason, ChangeSource, CommitDetails, resolve_source,
};
use zenui_runtime::{
    BlurEvent, ElementRef, ElementRefError, EventSource, FocusEvent, Key, Memo, MountError,
    MouseButton, NodeId, Once, Owner, PointerEvent, PointerEventKind, PointerType, Read, Signal,
    element_ref, memo, signal,
};
use zenui_style::Direction;
use zenui_view::{HitLevel, Point};

use crate::control::{BoolProp, ContextSlot, DirectionProp};

use super::model::{
    SliderRange, format_default_value, fraction_along, key_target, move_thumb, normalize_values,
    percent_of, thumb_bounds, thumb_for_direction, thumb_for_press, value_at,
};

/// 滑块方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SliderOrientation {
    /// 水平轨道（LTR 左到右，RTL 右到左）。
    #[default]
    Horizontal,
    /// 垂直轨道（自底向上递增）。
    Vertical,
}

impl SliderOrientation {
    /// 规范方向文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }

    /// 是否垂直。
    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Vertical)
    }
}

/// thumb 在轨道两端的对齐方式（对齐 `@ui-sdk/core/slider`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SliderThumbAlignment {
    /// 居中对齐在值百分比处（默认，端点处半个 thumb 探出轨道）。
    #[default]
    Center,
    /// 边缘对齐（`min` 时起始边齐平轨道起点，`max` 时末边齐平轨道终点，全程留在轨道内）。
    Edge,
}

/// 统一滑块值来源：单值、双端范围或任意多 thumb，均支持非受控初值与受控 `Signal`/`Memo`/`Read`。
#[derive(Clone, Debug)]
pub struct SliderValues(SliderValueSource);

#[derive(Clone, Debug)]
enum SliderValueSource {
    Uncontrolled(Vec<f64>),
    ControlledVec(Read<Vec<f64>>),
    ControlledSingle(Read<f64>),
    ControlledRange(Read<(f64, f64)>),
}

impl Default for SliderValues {
    fn default() -> Self {
        Self(SliderValueSource::Uncontrolled(vec![0.0]))
    }
}

impl SliderValues {
    /// 受控单值读源。
    pub fn controlled_single(value: impl Into<Read<f64>>) -> Self {
        Self(SliderValueSource::ControlledSingle(value.into()))
    }

    /// 受控双端范围读源。
    pub fn controlled_range(value: impl Into<Read<(f64, f64)>>) -> Self {
        Self(SliderValueSource::ControlledRange(value.into()))
    }

    /// 受控多 thumb 列表读源。
    pub fn controlled(values: impl Into<Read<Vec<f64>>>) -> Self {
        Self(SliderValueSource::ControlledVec(values.into()))
    }

    /// 初始 thumb 数量（至少 1）。
    pub fn thumb_count(&self) -> usize {
        self.read_once().len().max(1)
    }

    fn is_controlled(&self) -> bool {
        !matches!(self.0, SliderValueSource::Uncontrolled(_))
    }

    pub(crate) fn is_dynamic_vec(&self) -> bool {
        matches!(self.0, SliderValueSource::ControlledVec(_))
    }

    fn read_once(&self) -> Vec<f64> {
        match &self.0 {
            SliderValueSource::Uncontrolled(v) => v.clone(),
            SliderValueSource::ControlledVec(r) => r.clone().read_once().unwrap_or_default(),
            SliderValueSource::ControlledSingle(r) => vec![r.clone().read_once().unwrap_or(0.0)],
            SliderValueSource::ControlledRange(r) => {
                let (lo, hi) = r.clone().read_once().unwrap_or((0.0, 0.0));
                vec![lo, hi]
            }
        }
    }

    fn read_tracked(&self) -> Vec<f64> {
        match &self.0 {
            SliderValueSource::Uncontrolled(v) => v.clone(),
            SliderValueSource::ControlledVec(r) => r.clone().read_tracked().unwrap_or_default(),
            SliderValueSource::ControlledSingle(r) => vec![r.clone().read_tracked().unwrap_or(0.0)],
            SliderValueSource::ControlledRange(r) => {
                let (lo, hi) = r.clone().read_tracked().unwrap_or((0.0, 0.0));
                vec![lo, hi]
            }
        }
    }
}

impl From<f64> for SliderValues {
    fn from(v: f64) -> Self {
        Self(SliderValueSource::Uncontrolled(vec![v]))
    }
}

impl From<Once<f64>> for SliderValues {
    fn from(v: Once<f64>) -> Self {
        Self::from(v.into_inner())
    }
}

impl From<(f64, f64)> for SliderValues {
    fn from((lo, hi): (f64, f64)) -> Self {
        Self(SliderValueSource::Uncontrolled(vec![lo, hi]))
    }
}

impl From<[f64; 2]> for SliderValues {
    fn from([lo, hi]: [f64; 2]) -> Self {
        Self(SliderValueSource::Uncontrolled(vec![lo, hi]))
    }
}

impl From<Once<(f64, f64)>> for SliderValues {
    fn from(v: Once<(f64, f64)>) -> Self {
        Self::from(v.into_inner())
    }
}

impl From<Vec<f64>> for SliderValues {
    fn from(v: Vec<f64>) -> Self {
        Self(SliderValueSource::Uncontrolled(v))
    }
}

impl From<Once<Vec<f64>>> for SliderValues {
    fn from(v: Once<Vec<f64>>) -> Self {
        Self::from(v.into_inner())
    }
}

impl From<Signal<f64>> for SliderValues {
    fn from(sig: Signal<f64>) -> Self {
        Self::controlled_single(Read::from(sig))
    }
}

impl From<Memo<f64>> for SliderValues {
    fn from(memo: Memo<f64>) -> Self {
        Self::controlled_single(Read::from(memo))
    }
}

impl From<Read<f64>> for SliderValues {
    fn from(read: Read<f64>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled_single(other),
        }
    }
}

impl From<Signal<(f64, f64)>> for SliderValues {
    fn from(sig: Signal<(f64, f64)>) -> Self {
        Self::controlled_range(Read::from(sig))
    }
}

impl From<Memo<(f64, f64)>> for SliderValues {
    fn from(memo: Memo<(f64, f64)>) -> Self {
        Self::controlled_range(Read::from(memo))
    }
}

impl From<Read<(f64, f64)>> for SliderValues {
    fn from(read: Read<(f64, f64)>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled_range(other),
        }
    }
}

impl From<Signal<Vec<f64>>> for SliderValues {
    fn from(sig: Signal<Vec<f64>>) -> Self {
        Self::controlled(Read::from(sig))
    }
}

impl From<Memo<Vec<f64>>> for SliderValues {
    fn from(memo: Memo<Vec<f64>>) -> Self {
        Self::controlled(Read::from(memo))
    }
}

impl From<Read<Vec<f64>>> for SliderValues {
    fn from(read: Read<Vec<f64>>) -> Self {
        match read {
            Read::Static(v) => Self::from(v),
            Read::Once(v) => Self::from(v.into_inner()),
            other @ Read::Dynamic(_) => Self::controlled(other),
        }
    }
}

/// 滑块值变更详情（携带移动的 `thumb` 索引与可取消 [`ChangeDetails`]）。
#[derive(Clone, Debug)]
pub struct SliderChangeDetails {
    details: ChangeDetails,
    thumb: Option<usize>,
}

impl SliderChangeDetails {
    /// 构造详情。
    pub fn new(details: ChangeDetails, thumb: Option<usize>) -> Self {
        Self { details, thumb }
    }

    /// 移动的 thumb 索引；整组重置/程序化整表写入时为 `None`。
    pub const fn thumb(&self) -> Option<usize> {
        self.thumb
    }

    /// 底层变更详情。
    pub const fn details(&self) -> &ChangeDetails {
        &self.details
    }

    /// 变更原因。
    pub fn reason(&self) -> ChangeReason {
        self.details.reason()
    }

    /// 输入来源。
    pub fn source(&self) -> ChangeSource {
        self.details.source()
    }

    /// 取消本次变化。
    pub fn cancel(&self) {
        self.details.cancel();
    }

    /// 是否已被取消。
    pub fn is_canceled(&self) -> bool {
        self.details.is_canceled()
    }
}

/// 滑块手势结束提交详情（不可取消，携带移动的 `thumb` 索引）。
#[derive(Clone, Debug)]
pub struct SliderCommitDetails {
    details: CommitDetails,
    thumb: Option<usize>,
}

impl SliderCommitDetails {
    /// 构造提交详情。
    pub const fn new(details: CommitDetails, thumb: Option<usize>) -> Self {
        Self { details, thumb }
    }

    /// 本次手势移动的 thumb 索引。
    pub const fn thumb(&self) -> Option<usize> {
        self.thumb
    }

    /// 底层提交详情。
    pub const fn details(&self) -> &CommitDetails {
        &self.details
    }

    /// 提交原因。
    pub const fn reason(&self) -> ChangeReason {
        self.details.reason()
    }

    /// 提交来源。
    pub const fn source(&self) -> ChangeSource {
        self.details.source()
    }
}

type SliderChangeFn = dyn FnMut(&[f64], SliderChangeDetails);

/// 滑块值变更回调。
#[derive(Clone)]
pub struct SliderChange(Rc<RefCell<SliderChangeFn>>);

impl SliderChange {
    /// 接收完整值切片与详情。
    pub fn new(handler: impl FnMut(&[f64], SliderChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    /// 单值滑块便捷回调。
    pub fn single(mut handler: impl FnMut(f64, SliderChangeDetails) + 'static) -> Self {
        Self::new(move |values, details| {
            if let Some(&v) = values.first() {
                handler(v, details);
            }
        })
    }

    /// 双端范围滑块便捷回调。
    pub fn range(mut handler: impl FnMut(f64, f64, SliderChangeDetails) + 'static) -> Self {
        Self::new(move |values, details| {
            if let (Some(&lo), Some(&hi)) = (values.first(), values.get(1)) {
                handler(lo, hi, details);
            }
        })
    }

    pub(crate) fn emit(&self, values: &[f64], details: SliderChangeDetails) {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(values, details);
        }
    }
}

impl<F: FnMut(&[f64], SliderChangeDetails) + 'static> From<F> for SliderChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SliderChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SliderChange")
    }
}

type SliderCommitFn = dyn FnMut(&[f64], SliderCommitDetails);

/// 滑块提交回调（指针拖拽抬起时最多触发一次；键盘步进与辅助技术范围写入在每次未取消变化后立即提交）。
#[derive(Clone)]
pub struct SliderCommit(Rc<RefCell<SliderCommitFn>>);

impl SliderCommit {
    /// 接收完整值切片与提交详情。
    pub fn new(handler: impl FnMut(&[f64], SliderCommitDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    /// 单值滑块便捷提交回调。
    pub fn single(mut handler: impl FnMut(f64, SliderCommitDetails) + 'static) -> Self {
        Self::new(move |values, details| {
            if let Some(&v) = values.first() {
                handler(v, details);
            }
        })
    }

    /// 双端范围滑块便捷提交回调。
    pub fn range(mut handler: impl FnMut(f64, f64, SliderCommitDetails) + 'static) -> Self {
        Self::new(move |values, details| {
            if let (Some(&lo), Some(&hi)) = (values.first(), values.get(1)) {
                handler(lo, hi, details);
            }
        })
    }

    pub(crate) fn emit(&self, values: &[f64], details: SliderCommitDetails) {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(values, details);
        }
    }
}

impl<F: FnMut(&[f64], SliderCommitDetails) + 'static> From<F> for SliderCommit {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SliderCommit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SliderCommit")
    }
}

/// 数值格式化器（用于 `aria-valuetext` 与 [`super::SliderValue`] 展示）。
#[derive(Clone)]
pub struct SliderFormat(Rc<dyn Fn(f64) -> String>);

impl SliderFormat {
    /// 自定义格式化函数。
    pub fn new(formatter: impl Fn(f64) -> String + 'static) -> Self {
        Self(Rc::new(formatter))
    }

    pub(crate) fn format(&self, value: f64) -> String {
        (self.0)(value)
    }
}

impl<F: Fn(f64) -> String + 'static> From<F> for SliderFormat {
    fn from(f: F) -> Self {
        Self::new(f)
    }
}

impl fmt::Debug for SliderFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SliderFormat")
    }
}

/// 滑块命令式控制器（镜像 `@ui-sdk` `createSliderController()`）。
#[derive(Clone, Default)]
pub struct SliderController {
    inner: Rc<RefCell<Weak<SliderCore>>>,
}

impl fmt::Debug for SliderController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliderController")
            .field("attached", &self.is_attached())
            .finish()
    }
}

impl SliderController {
    /// 创建尚未绑定的滑块控制器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 控制器是否绑定到存活的滑块。
    pub fn is_attached(&self) -> bool {
        self.inner.borrow().upgrade().is_some()
    }

    /// 读取当前已规范化的滑块值列表。
    pub fn values(&self) -> Option<Vec<f64>> {
        Some(self.inner.borrow().upgrade()?.current_values())
    }

    /// 命令式设置滑块值列表（量化、夹取并排序）。
    pub fn set_values(&self, values: &[f64]) -> bool {
        let Some(core) = self.inner.borrow().upgrade() else {
            return false;
        };
        core.set_all_values(
            values,
            ChangeReason::Imperative,
            Some(ChangeSource::Programmatic),
        )
    }

    /// 将焦点移动到指定索引的 thumb（默认 `0`）。
    pub fn focus(&self, thumb: usize) -> Result<(), ElementRefError> {
        let Some(core) = self.inner.borrow().upgrade() else {
            return Err(ElementRefError::Unbound);
        };
        core.focus_thumb(thumb)
    }

    pub(crate) fn attach(&self, core: &Rc<SliderCore>) {
        *self.inner.borrow_mut() = Rc::downgrade(core);
    }

    pub(crate) fn detach(&self) {
        *self.inner.borrow_mut() = Weak::new();
    }
}

struct DragSession {
    pointer_id: u32,
    control_id: u64,
    active_thumb: Option<usize>,
    /// 重叠 thumb 堆叠（按下在重合点时等首次移动方向仲裁）。
    pending_stack: Vec<usize>,
    press_value: f64,
    start_values: Vec<f64>,
    last_committed: Option<Vec<f64>>,
    changed: bool,
    commit_reason: ChangeReason,
    commit_source: ChangeSource,
    track_level: Option<HitLevel>,
}

struct RegisteredThumb {
    id: u64,
    index: usize,
    element: ElementRef,
    owner: Owner,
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
    /// 当前正在拖拽的 thumb 索引（驱动 `data-dragging` 与 `z-20`）。
    pub(crate) dragging_thumb: Signal<Option<usize>>,
    /// 最近活动/聚焦的 thumb 索引（驱动 `data-last-active` 与 `z-10`）。
    pub(crate) last_active_thumb: Signal<Option<usize>>,
    pub(crate) control_ref: ElementRef,
    pub(crate) track_ref: ElementRef,
    on_value_change: Option<SliderChange>,
    on_value_commit: Option<SliderCommit>,
    next_thumb_id: Cell<u64>,
    thumbs: RefCell<Vec<RegisteredThumb>>,
    next_control_id: Cell<u64>,
    /// 当前已挂载 `SliderControl` 的存活哨兵信号（挂在 `SliderControl` 自身 owner 上）；
    /// 拖拽中卸载 `SliderControl` 时随 owner 自动释放并触发存活 `data-dragging` 派生同一 turn 清零，
    /// 无需在 cleanup 中调用 `Signal::set`。
    control_alive: RefCell<Option<(u64, Signal<bool>)>>,
    drag: RefCell<Option<DragSession>>,
    /// 拖拽期间一旦 `disabled` 或 `read_only` 变真即置位，即使之后在无指针事件期间切回 `false`
    /// 也保证原拖拽会话作废、不再继续移动或提交。
    drag_invalidated_by_gate: Cell<bool>,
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
            local_values: signal(initial),
            dragging_thumb: signal(None),
            last_active_thumb: signal(None),
            control_ref: element_ref(),
            track_ref: element_ref(),
            on_value_change,
            on_value_commit,
            next_thumb_id: Cell::new(1),
            thumbs: RefCell::new(Vec::new()),
            next_control_id: Cell::new(1),
            control_alive: RefCell::new(None),
            drag: RefCell::new(None),
            drag_invalidated_by_gate: Cell::new(false),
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
        self.next_control_id.set(id.wrapping_add(1));
        *self.control_alive.borrow_mut() = Some((id, alive_sig));
        id
    }

    /// 响应式读取当前仍在拖拽的 thumb；若 `SliderControl` 在拖拽途中卸载，`control_alive`
    /// 随其 owner 释放并在同一 turn 失效下游，确保幸存部件立刻清零 `data-dragging`。
    pub(crate) fn dragging_thumb_tracked(&self) -> Option<usize> {
        let thumb = self.dragging_thumb.try_get().ok().flatten()?;
        let alive_sig = self.control_alive.borrow().map(|(_, s)| s);
        if alive_sig.is_none_or(|s| s.try_get() != Ok(true)) {
            return None;
        }
        self.drag.borrow().is_some().then_some(thumb)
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
        let raw = if self.source.is_controlled() {
            self.source.read_tracked()
        } else {
            self.local_values.try_get().unwrap_or_default()
        };
        normalize_values(&raw, self.range)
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
    ) -> Result<u64, MountError> {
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
        self.next_thumb_id.set(id.wrapping_add(1));
        self.thumbs.borrow_mut().push(RegisteredThumb {
            id,
            index,
            element,
            owner,
        });
        Ok(id)
    }

    pub(crate) fn unregister_thumb(&self, id: u64) {
        self.thumbs.borrow_mut().retain(|t| t.id != id);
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
        if let Some(handler) = &self.on_value_change {
            handler.emit(&next, details.clone());
        }
        if details.is_canceled() {
            return false;
        }
        if !self.source.is_controlled() {
            self.local_values.set(next);
        }
        true
    }

    /// 决定 `on_value_commit` 发布的最终值：非受控或受控源在 `on_value_change` 中已同步更新/夹取时
    /// 发布最新权威值；受控源未同步收敛（如仅在 `on_value_commit` 写回或异步确认）时发布本次提案值。
    fn resolve_committed_values(&self, before: &[f64], proposed: Vec<f64>) -> Vec<f64> {
        let after = self.current_values();
        if self.source.is_controlled() && after == before {
            proposed
        } else {
            after
        }
    }

    fn set_all_values(
        &self,
        values: &[f64],
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if self.disabled.read_once_or(true) || self.read_only.read_once_or(true) {
            return false;
        }
        if !self.is_dynamic_thumb_count() {
            if values.len() != self.fixed_thumb_count {
                return false;
            }
        } else if values.is_empty() || !self.range.can_fit_thumbs(values.len()) {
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
            commit.emit(
                &final_vals,
                SliderCommitDetails::new(CommitDetails::new(reason, resolved), None),
            );
        }
        true
    }

    fn pointer_to_value(&self, event: &PointerEvent, cached_level: Option<HitLevel>) -> f64 {
        let level = event
            .hit_path()
            .level(event.current_target())
            .copied()
            .filter(|l| l.inv_world_transform().is_some())
            .or(cached_level);
        let vertical = self.orientation.is_vertical();
        let rtl = self.direction.is_rtl_once();
        let frac = if let Some(level) = level
            && let Some(local) = level.scene_to_local(event.position())
        {
            let size = level.local_size();
            fraction_along(local, Point::new(0.0, 0.0), size, vertical, rtl)
        } else if let Ok(Some(rect)) = self.track_ref.rect() {
            fraction_along(
                event.position(),
                Point::new(rect.x(), rect.y()),
                (rect.width(), rect.height()),
                vertical,
                rtl,
            )
        } else {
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
        };
        value_at(frac, self.range)
    }

    pub(crate) fn note_gate_blocked_in_memo(&self) {
        if self.drag.borrow().is_some() {
            self.drag_invalidated_by_gate.set(true);
        }
    }

    pub(crate) fn cancel_active_drag(&self) {
        self.drag_invalidated_by_gate.set(false);
        if self.drag.borrow_mut().take().is_some() {
            let _ = self.control_ref.release_pointer();
            self.dragging_thumb.set(None);
        }
    }

    pub(crate) fn clear_drag_on_cleanup(&self, control_id: u64) {
        if self
            .drag
            .borrow()
            .as_ref()
            .is_some_and(|s| s.control_id == control_id)
        {
            self.drag_invalidated_by_gate.set(false);
            self.drag.borrow_mut().take();
        }
        let mut alive = self.control_alive.borrow_mut();
        if alive.is_some_and(|(id, _)| id == control_id) {
            *alive = None;
        }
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
                let level = event
                    .hit_path()
                    .level(event.current_target())
                    .copied()
                    .filter(|l| l.inv_world_transform().is_some());
                let pressed_val = self.pointer_to_value(event, level);
                let values = self.current_values();
                let (picked, stack) = thumb_for_press(&values, pressed_val);
                let focus_idx = picked.or_else(|| stack.first().copied()).unwrap_or(0);

                if self.read_only.read_once_or(true) {
                    let _ = self.focus_thumb(focus_idx);
                    self.last_active_thumb.set(Some(focus_idx));
                    return true;
                }

                self.drag_invalidated_by_gate.set(false);
                let _ = self.focus_thumb(focus_idx);
                let _ = self.control_ref.capture_pointer();
                self.last_active_thumb.set(Some(focus_idx));
                self.dragging_thumb.set(Some(focus_idx));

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

                // 若按下回调把控件切为禁用或只读，立即释放捕获并中止建立拖拽会话。
                if self.disabled.read_once_or(true) || self.read_only.read_once_or(true) {
                    let _ = self.control_ref.release_pointer();
                    self.dragging_thumb.set(None);
                    return true;
                }

                *self.drag.borrow_mut() = Some(DragSession {
                    pointer_id,
                    control_id,
                    active_thumb: picked,
                    pending_stack: stack,
                    press_value: pressed_val,
                    start_values: values,
                    last_committed,
                    changed,
                    commit_reason: ChangeReason::TrackPress,
                    commit_source: source,
                    track_level: level,
                });
                true
            }
            PointerEventKind::Move => {
                let (
                    cached_level,
                    active_thumb,
                    pending_stack,
                    press_value,
                    start_values,
                    last_committed,
                ) = {
                    let guard = self.drag.borrow();
                    let Some(session) = guard.as_ref() else {
                        return false;
                    };
                    if session.pointer_id != pointer_id {
                        return false;
                    }
                    (
                        session.track_level,
                        session.active_thumb,
                        session.pending_stack.clone(),
                        session.press_value,
                        session.start_values.clone(),
                        session.last_committed.clone(),
                    )
                };
                if self.drag_invalidated_by_gate.get()
                    || self.disabled.read_once_or(true)
                    || self.read_only.read_once_or(true)
                {
                    self.cancel_drag(pointer_id);
                    return true;
                }
                let raw_val = self.pointer_to_value(event, cached_level);
                let thumb = match active_thumb {
                    Some(t) => Some(t),
                    None => {
                        let dir = raw_val - press_value;
                        if dir.abs() > f64::EPSILON {
                            let resolved = thumb_for_direction(&pending_stack, dir);
                            if let Some(idx) = resolved {
                                if let Some(s) = self.drag.borrow_mut().as_mut() {
                                    s.active_thumb = Some(idx);
                                }
                                self.last_active_thumb.set(Some(idx));
                                self.dragging_thumb.set(Some(idx));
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
                        if let Some(s) = self.drag.borrow_mut().as_mut() {
                            s.changed = true;
                            s.commit_reason = ChangeReason::Drag;
                            s.commit_source = source;
                            s.last_committed = Some(resolved_vals);
                        }
                    }
                    // 对称于 Down：若 Move 期间的回调切换了禁用或只读，立即取消并释放捕获。
                    if self.drag_invalidated_by_gate.get()
                        || self.disabled.read_once_or(true)
                        || self.read_only.read_once_or(true)
                    {
                        self.cancel_drag(pointer_id);
                        return true;
                    }
                }
                true
            }
            PointerEventKind::Up => {
                let finished = {
                    let mut guard = self.drag.borrow_mut();
                    if guard.as_ref().is_some_and(|s| s.pointer_id == pointer_id) {
                        guard.take()
                    } else {
                        None
                    }
                };
                let Some(session) = finished else {
                    return false;
                };
                // 仅在确认抬起属于当前活动拖拽会话后才消费作废标记，避免无关指针抬起清除门控作废态。
                let invalidated = self.drag_invalidated_by_gate.replace(false);
                let _ = self.control_ref.release_pointer();
                self.dragging_thumb.set(None);
                if !invalidated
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
                    commit.emit(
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
                self.cancel_drag(pointer_id)
            }
            PointerEventKind::Enter | PointerEventKind::Leave => false,
        }
    }

    fn cancel_drag(&self, pointer_id: u32) -> bool {
        let should_release = {
            let mut guard = self.drag.borrow_mut();
            if guard.as_ref().is_some_and(|s| s.pointer_id == pointer_id) {
                guard.take();
                true
            } else {
                false
            }
        };
        if should_release {
            self.drag_invalidated_by_gate.set(false);
            let _ = self.control_ref.release_pointer();
            self.dragging_thumb.set(None);
            true
        } else {
            false
        }
    }

    pub(crate) fn on_blur(&self, event: &BlurEvent) {
        if let Some(related) = event.related_target()
            && self.is_internal_node(related)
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
            commit.emit(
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
            commit.emit(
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
        let Some(core) = self.slot.get() else {
            return Read::Static(Vec::new());
        };
        Read::from(memo(move || core.values_tracked()))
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

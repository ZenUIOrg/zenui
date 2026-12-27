//! 滑块公共值类型、方向/对齐枚举、格式化器、回调与命令式控制器。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, CommitDetails};
use zenui_runtime::{ElementRefError, Memo, Once, Read, Signal};

use crate::control::ControllerSlot;

use super::context::SliderCore;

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

    pub(crate) fn is_controlled(&self) -> bool {
        !matches!(self.0, SliderValueSource::Uncontrolled(_))
    }

    pub(crate) fn is_dynamic_vec(&self) -> bool {
        matches!(self.0, SliderValueSource::ControlledVec(_))
    }

    pub(crate) fn read_once(&self) -> Vec<f64> {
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

    pub(crate) fn read_tracked(&self) -> Vec<f64> {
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

    #[must_use]
    pub(crate) fn emit(&self, values: &[f64], details: SliderChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(values, details);
            true
        } else {
            false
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

    #[must_use]
    pub(crate) fn emit(&self, values: &[f64], details: SliderCommitDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(values, details);
            true
        } else {
            false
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
    inner: ControllerSlot<SliderCore>,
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
        self.inner.is_attached()
    }

    /// 读取当前已规范化的滑块值列表。
    pub fn values(&self) -> Option<Vec<f64>> {
        Some(self.inner.get()?.current_values())
    }

    /// 命令式设置滑块值列表（量化、夹取并排序）。
    pub fn set_values(&self, values: &[f64]) -> bool {
        let Some(core) = self.inner.get() else {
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
        let Some(core) = self.inner.get() else {
            return Err(ElementRefError::Unbound);
        };
        core.focus_thumb(thumb)
    }

    pub(crate) fn attach(&self, core: &Rc<SliderCore>) -> u64 {
        self.inner.attach(core)
    }

    pub(crate) fn detach(&self, token: u64) {
        self.inner.detach(token);
    }
}

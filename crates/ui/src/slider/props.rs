//! 滑块组件的公开值模型、回调与选项。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::drag::DragAxis;
use zenui_behavior::kernel::{ChangeDetails, CommitDetails};
use zenui_runtime::{Memo, Once, Read, Signal};
use zenui_style::Direction;

/// 布尔选项的响应式来源。
///
/// `disabled` 与 `read_only` 接受静态 `bool`、`Once<bool>`、`Signal<bool>`、
/// `Memo<bool>` 或 `Read<bool>`。`Signal`/`Memo` 保留响应式更新，事件处理器
/// 每次派发前都读取当前值；裸 `Read<bool>` 是挂载期快照的读源，读取失败按
/// “收紧”处理（禁用、只读），避免把状态未知的控件当作可交互。
#[derive(Clone)]
pub enum SliderFlag {
    /// 静态值或显式一次快照。
    Static(bool),
    /// 响应式 signal。
    Signal(Signal<bool>),
    /// 响应式 memo。
    Memo(Memo<bool>),
    /// 类型擦除读源；按当前已提交值读取。
    Read(Read<bool>),
}

impl SliderFlag {
    /// 当前值；读取失败时返回 `unknown`。
    pub(super) fn value_or(&self, unknown: bool) -> bool {
        match self {
            Self::Static(value) => *value,
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
            Self::Read(read) => read.clone().read_once().unwrap_or(unknown),
        }
    }
}

impl Default for SliderFlag {
    fn default() -> Self {
        Self::Static(false)
    }
}

impl fmt::Debug for SliderFlag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SliderFlag")
    }
}

impl From<bool> for SliderFlag {
    fn from(value: bool) -> Self {
        Self::Static(value)
    }
}

impl From<Once<bool>> for SliderFlag {
    fn from(value: Once<bool>) -> Self {
        Self::Static(value.into_inner())
    }
}

impl From<Signal<bool>> for SliderFlag {
    fn from(value: Signal<bool>) -> Self {
        Self::Signal(value)
    }
}

impl From<Memo<bool>> for SliderFlag {
    fn from(value: Memo<bool>) -> Self {
        Self::Memo(value)
    }
}

impl From<Read<bool>> for SliderFlag {
    fn from(value: Read<bool>) -> Self {
        Self::Read(value)
    }
}

/// 单值滑块的值来源。
///
/// `Uncontrolled` 由组件持有本地值并以该值初始化；`Controlled` 的 signal 与
/// `Computed` 的 memo 是唯一权威，交互只经 `on_change` 提议新值。受控分支在
/// 应用忽略提案时收敛回外部值，不会出现本地先移动、再被 props 拉回的双重
/// 状态。
#[derive(Clone, Debug)]
pub enum SliderValue {
    /// 组件内部持有初始值。
    Uncontrolled(f64),
    /// 外部 signal 是值权威。
    Controlled(Signal<f64>),
    /// 外部派生值是值权威。
    Computed(Memo<f64>),
}

impl From<f64> for SliderValue {
    fn from(value: f64) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Once<f64>> for SliderValue {
    fn from(value: Once<f64>) -> Self {
        Self::Uncontrolled(value.into_inner())
    }
}

impl From<Signal<f64>> for SliderValue {
    fn from(value: Signal<f64>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<f64>> for SliderValue {
    fn from(value: Memo<f64>) -> Self {
        Self::Computed(value)
    }
}

/// 范围滑块的值来源。
#[derive(Clone, Debug)]
pub enum RangeSliderValue {
    /// 组件内部持有两个端点的初始值。
    Uncontrolled {
        /// 较低端点。
        lower: f64,
        /// 较高端点。
        upper: f64,
    },
    /// 外部 signal 是整对端点的权威。
    Controlled(Signal<(f64, f64)>),
    /// 外部派生值是整对端点的权威。
    Computed(Memo<(f64, f64)>),
}

impl From<(f64, f64)> for RangeSliderValue {
    fn from((lower, upper): (f64, f64)) -> Self {
        Self::Uncontrolled { lower, upper }
    }
}

impl From<Once<(f64, f64)>> for RangeSliderValue {
    fn from(value: Once<(f64, f64)>) -> Self {
        let (lower, upper) = value.into_inner();
        Self::Uncontrolled { lower, upper }
    }
}

impl From<Signal<(f64, f64)>> for RangeSliderValue {
    fn from(value: Signal<(f64, f64)>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<(f64, f64)>> for RangeSliderValue {
    fn from(value: Memo<(f64, f64)>) -> Self {
        Self::Computed(value)
    }
}

/// 单值滑块的变化回调。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交并保留旧值，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct SliderHandler(Rc<dyn Fn(f64, ChangeDetails)>);

impl SliderHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(f64, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, value: f64, details: ChangeDetails) {
        (self.0)(value, details);
    }
}

impl<F: Fn(f64, ChangeDetails) + 'static> From<F> for SliderHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SliderHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SliderHandler")
    }
}

/// 单值滑块的手势结束（提交）回调。
///
/// 接收不可取消的 [`CommitDetails`]：指针手势抬起且值改变过时最多调用一次，
/// 键盘步进与辅助技术写入每次改变后各调用一次。
#[derive(Clone)]
pub struct SliderCommitHandler(Rc<dyn Fn(f64, CommitDetails)>);

impl SliderCommitHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(f64, CommitDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, value: f64, details: CommitDetails) {
        (self.0)(value, details);
    }
}

impl<F: Fn(f64, CommitDetails) + 'static> From<F> for SliderCommitHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SliderCommitHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SliderCommitHandler")
    }
}

/// 范围滑块的变化回调。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交并保留旧值，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct RangeSliderHandler(Rc<dyn Fn(f64, f64, ChangeDetails)>);

impl RangeSliderHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(f64, f64, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, lower: f64, upper: f64, details: ChangeDetails) {
        (self.0)(lower, upper, details);
    }
}

impl<F: Fn(f64, f64, ChangeDetails) + 'static> From<F> for RangeSliderHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for RangeSliderHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RangeSliderHandler")
    }
}

/// 范围滑块的手势结束（提交）回调。
///
/// 接收不可取消的 [`CommitDetails`]；指针手势抬起且值改变过时最多调用一次，
/// 键盘步进与辅助技术写入每次改变后各调用一次。
#[derive(Clone)]
pub struct RangeSliderCommitHandler(Rc<dyn Fn(f64, f64, CommitDetails)>);

impl RangeSliderCommitHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(f64, f64, CommitDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, lower: f64, upper: f64, details: CommitDetails) {
        (self.0)(lower, upper, details);
    }
}

impl<F: Fn(f64, f64, CommitDetails) + 'static> From<F> for RangeSliderCommitHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for RangeSliderCommitHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RangeSliderCommitHandler")
    }
}

/// 滑块方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SliderOrientation {
    /// 水平轨道，值沿行方向增长。
    #[default]
    Horizontal,
    /// 垂直轨道，最小值在底部。
    Vertical,
}

impl SliderOrientation {
    /// 指针与键盘使用的行为轴。
    pub(super) const fn axis(self) -> DragAxis {
        match self {
            Self::Horizontal => DragAxis::Horizontal,
            Self::Vertical => DragAxis::Vertical,
        }
    }

    /// 语义属性的文本值。
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// 滑块组件的共享选项。
///
/// 选项用链式 setter 构造；未设置的字段取主题中立默认值。`direction` 必须与
/// 窗口环境方向一致：组件层没有环境查询，方向值同时决定键盘增减方向与指针
/// 位置到值的映射；纯视觉的轨道填充由布局方向自动镜像。
#[derive(Clone)]
pub struct SliderOptions {
    orientation: SliderOrientation,
    direction: Direction,
    disabled: SliderFlag,
    read_only: SliderFlag,
    page_steps: u32,
    ticks: u32,
    track_length: f32,
    format: Option<Rc<dyn Fn(f64) -> String>>,
    lower_label: Option<String>,
    upper_label: Option<String>,
}

impl Default for SliderOptions {
    fn default() -> Self {
        Self {
            orientation: SliderOrientation::Horizontal,
            direction: Direction::Ltr,
            disabled: SliderFlag::Static(false),
            read_only: SliderFlag::Static(false),
            page_steps: 10,
            ticks: 0,
            track_length: 160.0,
            format: None,
            lower_label: None,
            upper_label: None,
        }
    }
}

impl fmt::Debug for SliderOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliderOptions")
            .field("orientation", &self.orientation)
            .field("direction", &self.direction)
            .field("disabled", &self.disabled)
            .field("read_only", &self.read_only)
            .field("page_steps", &self.page_steps)
            .field("ticks", &self.ticks)
            .field("track_length", &self.track_length)
            .field("format", &self.format.is_some())
            .field("lower_label", &self.lower_label)
            .field("upper_label", &self.upper_label)
            .finish()
    }
}

impl SliderOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置轨道方向。
    #[must_use]
    pub const fn orientation(mut self, orientation: SliderOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// 设置值方向；必须与窗口环境方向一致。
    #[must_use]
    pub const fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 设置禁用读源；禁用时拒绝指针、键盘与辅助技术写入。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<SliderFlag>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置只读读源；只读保留焦点与播报，但拒绝所有值修改。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<SliderFlag>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 设置 PageUp/PageDown 的步数；`0` 让 Page 键不改变值。
    #[must_use]
    pub const fn page_steps(mut self, page_steps: u32) -> Self {
        self.page_steps = page_steps;
        self
    }

    /// 设置刻度数量；刻度是均匀分布的装饰标记，最多渲染 64 个。
    #[must_use]
    pub const fn ticks(mut self, ticks: u32) -> Self {
        self.ticks = ticks;
        self
    }

    /// 设置轨道长度（逻辑点），同时决定填充与 thumb 的可见位置。
    ///
    /// 组件当前没有布局度量入口，因此长度是显式选项而不是由布局决定；
    /// 指针映射始终以宿主送入的已提交轨道矩形为准，与这个视觉长度无关。
    #[must_use]
    pub const fn track_length(mut self, length: f32) -> Self {
        self.track_length = length;
        self
    }

    /// 设置值文本格式化函数；同时用于可见值文本与辅助技术的 HelpText。
    #[must_use]
    pub fn format(mut self, format: impl Fn(f64) -> String + 'static) -> Self {
        self.format = Some(Rc::new(format));
        self
    }

    /// 设置范围滑块两个 thumb 的名称。
    ///
    /// 单值滑块忽略该选项。未设置时名称是 `"{label} minimum"` 与
    /// `"{label} maximum"`。
    #[must_use]
    pub fn thumb_labels(mut self, lower: impl Into<String>, upper: impl Into<String>) -> Self {
        self.lower_label = Some(lower.into());
        self.upper_label = Some(upper.into());
        self
    }

    /// 轨道方向。
    pub(super) const fn get_orientation(&self) -> SliderOrientation {
        self.orientation
    }

    /// 值方向。
    pub(super) const fn get_direction(&self) -> Direction {
        self.direction
    }

    /// 刻度数量。
    pub(super) const fn get_ticks(&self) -> u32 {
        self.ticks
    }

    /// 轨道长度。
    pub(super) const fn get_track_length(&self) -> f32 {
        self.track_length
    }

    /// 禁用读源。
    pub(super) const fn get_disabled(&self) -> &SliderFlag {
        &self.disabled
    }

    /// 只读读源。
    pub(super) const fn get_read_only(&self) -> &SliderFlag {
        &self.read_only
    }

    /// Page 键步数。
    pub(super) const fn get_page_steps(&self) -> u32 {
        self.page_steps
    }

    /// 范围滑块两个 thumb 的名称；未设置时从标签派生。
    pub(super) fn thumb_names(&self, label: &str) -> [String; 2] {
        [
            self.lower_label
                .clone()
                .unwrap_or_else(|| format!("{label} minimum")),
            self.upper_label
                .clone()
                .unwrap_or_else(|| format!("{label} maximum")),
        ]
    }

    /// 自定义 thumb 名称是否为空；空名称在挂载期拒绝。
    pub(super) fn has_empty_thumb_label(&self) -> bool {
        [self.lower_label.as_deref(), self.upper_label.as_deref()]
            .into_iter()
            .flatten()
            .any(|label| label.trim().is_empty())
    }

    /// 格式化一个值；没有自定义函数时按步长决定小数位。
    pub(super) fn format_value(&self, value: f64, step: f64) -> String {
        match &self.format {
            Some(format) => format(value),
            None => default_format(value, step),
        }
    }
}

/// 默认值文本：按步长决定小数位，去掉无意义的尾零。
fn default_format(value: f64, step: f64) -> String {
    let places = decimal_places(step);
    if places == 0 {
        let rounded = value.round();
        return if rounded == 0.0 {
            String::from("0")
        } else {
            format!("{rounded:.0}")
        };
    }
    let text = format!("{value:.places$}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        String::from("0")
    } else {
        trimmed.to_owned()
    }
}

/// 步长十进制的小数位数；最多 6 位，避免浮点噪声。
fn decimal_places(step: f64) -> usize {
    if !step.is_finite() || step <= 0.0 {
        return 0;
    }
    for places in 0..=6u32 {
        let scale = 10f64.powi(places as i32);
        let scaled = step * scale;
        if (scaled - scaled.round()).abs() < 1e-9 {
            return places as usize;
        }
    }
    6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_places_follows_the_step_precision() {
        assert_eq!(decimal_places(1.0), 0);
        assert_eq!(decimal_places(0.5), 1);
        assert_eq!(decimal_places(0.25), 2);
        assert_eq!(decimal_places(0.001), 3);
        assert_eq!(decimal_places(f64::NAN), 0);
        assert_eq!(decimal_places(0.0), 0);
    }

    #[test]
    fn default_format_trims_trailing_zeros() {
        assert_eq!(default_format(30.0, 1.0), "30");
        assert_eq!(default_format(30.5, 0.5), "30.5");
        assert_eq!(default_format(0.25, 0.25), "0.25");
        assert_eq!(default_format(-0.0, 1.0), "0");
        assert_eq!(default_format(0.30000000000000004, 0.1), "0.3");
    }
}

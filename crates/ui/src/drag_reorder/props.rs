//! `DragReorder` 的公开项描述、值来源、回调与选项。

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Memo, Signal, Typeahead};
use zenui_style::Length;

use crate::control::BoolProp;

/// 一张可重排列表里的一项。
///
/// 键是稳定业务身份：重排、选择与回调都以键表达，标签只参与显示与辅助
/// 技术名称。禁用项不能被抓取、聚焦或选中，但其它项可以越过它移动。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReorderItem {
    key: String,
    label: String,
    disabled: bool,
}

impl ReorderItem {
    /// 用稳定键与显示标签创建一项。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            disabled: false,
        }
    }

    /// 设置禁用标记；禁用项不参与拖拽、键盘移动与选择。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(super) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn label(&self) -> &str {
        &self.label
    }

    pub(super) const fn is_disabled(&self) -> bool {
        self.disabled
    }
}

/// 列表顺序来源。
///
/// 顺序是一组稳定键；挂载期与每次读取都会规整为 `items` 的排列：未知键
/// 被忽略、重复键保留首次出现、缺少的项按 `items` 声明顺序补到末尾。
#[derive(Clone, Debug)]
pub enum ReorderOrder {
    /// 组件内部持有初始顺序。
    Uncontrolled(Vec<String>),
    /// 外部 signal 是顺序权威。
    Controlled(Signal<Vec<String>>),
    /// 外部派生值是顺序权威。
    Computed(Memo<Vec<String>>),
}

impl ReorderOrder {
    /// 挂载时的原始顺序；受控来源在这里注册初始依赖。
    pub(super) fn initial(&self) -> Vec<String> {
        match self {
            Self::Uncontrolled(order) => order.clone(),
            Self::Controlled(signal) => signal.get(),
            Self::Computed(memo) => memo.get(),
        }
    }
}

impl From<Vec<String>> for ReorderOrder {
    fn from(order: Vec<String>) -> Self {
        Self::Uncontrolled(order)
    }
}

impl From<Vec<&str>> for ReorderOrder {
    fn from(order: Vec<&str>) -> Self {
        Self::Uncontrolled(order.into_iter().map(str::to_owned).collect())
    }
}

impl<const N: usize> From<[&str; N]> for ReorderOrder {
    fn from(order: [&str; N]) -> Self {
        Self::Uncontrolled(order.into_iter().map(str::to_owned).collect())
    }
}

impl From<Signal<Vec<String>>> for ReorderOrder {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self::Controlled(signal)
    }
}

impl From<Memo<Vec<String>>> for ReorderOrder {
    fn from(memo: Memo<Vec<String>>) -> Self {
        Self::Computed(memo)
    }
}

/// 单选值来源。
///
/// 选择按稳定键保存；重排后同一个键仍是选中项。`None` 表示没有选择。
#[derive(Clone, Debug)]
pub enum ReorderSelection {
    /// 组件内部持有初始选择。
    Uncontrolled(Option<String>),
    /// 外部 signal 是选择权威。
    Controlled(Signal<Option<String>>),
    /// 外部派生值是选择权威。
    Computed(Memo<Option<String>>),
}

impl ReorderSelection {
    /// 挂载时的原始选择；受控来源在这里注册初始依赖。
    pub(super) fn initial(&self) -> Option<String> {
        match self {
            Self::Uncontrolled(selected) => selected.clone(),
            Self::Controlled(signal) => signal.get(),
            Self::Computed(memo) => memo.get(),
        }
    }
}

impl From<Option<String>> for ReorderSelection {
    fn from(selected: Option<String>) -> Self {
        Self::Uncontrolled(selected)
    }
}

impl From<String> for ReorderSelection {
    fn from(key: String) -> Self {
        Self::Uncontrolled(Some(key))
    }
}

impl From<&str> for ReorderSelection {
    fn from(key: &str) -> Self {
        Self::Uncontrolled(Some(key.to_owned()))
    }
}

impl From<Signal<Option<String>>> for ReorderSelection {
    fn from(signal: Signal<Option<String>>) -> Self {
        Self::Controlled(signal)
    }
}

impl From<Memo<Option<String>>> for ReorderSelection {
    fn from(memo: Memo<Option<String>>) -> Self {
        Self::Computed(memo)
    }
}

/// 顺序提交回调；接收提交后的完整键序列与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。指针拖拽在抬起且位置
/// 实际改变时调用一次；键盘移动每次提交调用一次。
#[derive(Clone)]
pub struct ReorderHandler(Rc<dyn Fn(Vec<String>, ChangeDetails)>);

impl ReorderHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, order: Vec<String>, details: ChangeDetails) {
        (self.0)(order, details);
    }
}

impl<F: Fn(Vec<String>, ChangeDetails) + 'static> From<F> for ReorderHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ReorderHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReorderHandler")
    }
}

/// 选择变化回调；接收新选择的稳定键与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。点击、Space/Enter 在
/// 选中项实际变化时调用一次。
#[derive(Clone)]
pub struct ReorderSelectionHandler(Rc<dyn Fn(Option<String>, ChangeDetails)>);

impl ReorderSelectionHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, selected: Option<String>, details: ChangeDetails) {
        (self.0)(selected, details);
    }
}

impl<F: Fn(Option<String>, ChangeDetails) + 'static> From<F> for ReorderSelectionHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ReorderSelectionHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReorderSelectionHandler")
    }
}

/// `DragReorder` 的共享选项。
///
/// 行高与自动滚动几何是显式选项：组件层没有布局度量入口。指针命中仍使用
/// 宿主送入的已提交容器矩形；行高只参与拖拽目标位置与自动滚动范围。
#[derive(Clone, Debug)]
pub struct DragReorderOptions {
    disabled: BoolProp,
    handle: bool,
    row_height: f32,
    max_height: Option<Length>,
    auto_scroll: bool,
    edge_zone: f32,
    max_scroll_step: f32,
    typeahead_timeout: Duration,
}

impl Default for DragReorderOptions {
    fn default() -> Self {
        Self {
            disabled: BoolProp::from(false),
            handle: true,
            row_height: 32.0,
            max_height: None,
            auto_scroll: true,
            edge_zone: 24.0,
            max_scroll_step: 24.0,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
        }
    }
}

impl DragReorderOptions {
    /// 全部使用默认值：启用、显示拖拽手柄、行高 32、无滚动视口、开启自动滚动。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置禁用读源；禁用时拒绝拖拽、键盘移动与选择。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置是否渲染拖拽手柄。
    ///
    /// 默认 `true`：只有手柄能开始拖拽，行点击保留选择语义。设为 `false`
    /// 时整行可拖拽；未达阈值的按下仍是点击候选，因此选择仍可用。
    #[must_use]
    pub const fn handle(mut self, handle: bool) -> Self {
        self.handle = handle;
        self
    }

    /// 设置每一行的逻辑高度；必须是有限正数。
    #[must_use]
    pub const fn row_height(mut self, row_height: f32) -> Self {
        self.row_height = row_height;
        self
    }

    /// 给列表自身设置最大高度；超出后列表成为滚动容器。
    ///
    /// 自动滚动只在存在滚动视口时启用。
    #[must_use]
    pub const fn max_height(mut self, max_height: Length) -> Self {
        self.max_height = Some(max_height);
        self
    }

    /// 开关拖拽到边缘时的自动滚动；没有 `max_height` 时无效果。
    #[must_use]
    pub const fn auto_scroll(mut self, auto_scroll: bool) -> Self {
        self.auto_scroll = auto_scroll;
        self
    }

    /// 设置自动滚动的边带宽度（逻辑点）；`0` 关闭边带。
    #[must_use]
    pub const fn edge_zone(mut self, edge_zone: f32) -> Self {
        self.edge_zone = edge_zone;
        self
    }

    /// 设置单次指针采样的最大滚动增量（逻辑点）。
    #[must_use]
    pub const fn max_scroll_step(mut self, max_scroll_step: f32) -> Self {
        self.max_scroll_step = max_scroll_step;
        self
    }

    /// 替换 typeahead 累积的重置间隔；超过间隔后的下一个字符重新开始累积。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }

    /// 禁用读源。
    pub(super) const fn get_disabled(&self) -> &BoolProp {
        &self.disabled
    }

    /// 是否渲染拖拽手柄。
    pub(super) const fn get_handle(&self) -> bool {
        self.handle
    }

    /// 行高。
    pub(super) const fn get_row_height(&self) -> f32 {
        self.row_height
    }

    /// 滚动视口最大高度。
    pub(super) const fn get_max_height(&self) -> Option<Length> {
        self.max_height
    }

    /// typeahead 累积的重置间隔。
    pub(super) const fn get_typeahead_timeout(&self) -> Duration {
        self.typeahead_timeout
    }

    /// 是否启用自动滚动。
    pub(super) const fn get_auto_scroll(&self) -> bool {
        self.auto_scroll
    }

    /// 自动滚动边带。
    pub(super) const fn get_edge_zone(&self) -> f32 {
        self.edge_zone
    }

    /// 自动滚动单次增量上限。
    pub(super) const fn get_max_scroll_step(&self) -> f32 {
        self.max_scroll_step
    }

    /// 拒绝非正行高、负边带/步长与负视口尺寸。
    pub(super) fn validate(&self) -> Result<(), zenui_runtime::MountError> {
        let component = zenui_runtime::MountError::Component("DragReorder");
        if !(self.row_height.is_finite() && self.row_height > 0.0)
            || !(self.edge_zone.is_finite() && self.edge_zone >= 0.0)
            || !(self.max_scroll_step.is_finite() && self.max_scroll_step >= 0.0)
        {
            return Err(component);
        }
        if self.max_height.is_some_and(|height| height.fixed() < 0) {
            return Err(component);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_show_a_handle_and_use_a_32_point_row() {
        let options = DragReorderOptions::default();
        assert!(options.get_handle());
        assert_eq!(options.get_row_height(), 32.0);
        assert!(options.get_max_height().is_none());
        assert!(options.get_auto_scroll());
        assert_eq!(options.get_edge_zone(), 24.0);
        assert_eq!(options.get_max_scroll_step(), 24.0);
        assert!(options.validate().is_ok());
    }

    #[test]
    fn invalid_geometry_is_rejected() {
        assert!(
            DragReorderOptions::new()
                .row_height(0.0)
                .validate()
                .is_err()
        );
        assert!(
            DragReorderOptions::new()
                .row_height(f32::NAN)
                .validate()
                .is_err()
        );
        assert!(
            DragReorderOptions::new()
                .edge_zone(-1.0)
                .validate()
                .is_err()
        );
        assert!(
            DragReorderOptions::new()
                .max_height(Length::px(-2.0))
                .validate()
                .is_err()
        );
    }

    #[test]
    fn order_and_selection_sources_accept_plain_values() {
        let order = ReorderOrder::from(vec!["a", "b"]);
        assert_eq!(order.initial(), vec!["a".to_owned(), "b".to_owned()]);
        let selection = ReorderSelection::from("b");
        assert_eq!(selection.initial(), Some(String::from("b")));
    }
}

//! 自动完成的提交回调与组件配置。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::field::FieldPoliteness;
use zenui_behavior::kernel::{
    ChangeDetails, ChangeOptions, ChangeReason, ChangeSource, Controller, ControllerDiagnostic,
    ControllerSubscription,
};
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::Read;
use zenui_style::Length;

use crate::combobox::{ComboboxFilter, ComboboxOpen, ComboboxOpenChange, ComboboxOptions};
use crate::control::BoolProp;
use crate::field::FieldFlag;

/// 建议提交回调：接收被采纳建议的稳定项键与变更细节。
///
/// 在采纳建议写回文本与关闭列表之前调用；调用 [`ChangeDetails::cancel`] 阻止
/// 本次采纳。自动完成没有独立的已提交值；文本始终是自由文本，本回调只报告
/// 用户采纳了哪条建议。键入、取消与关闭都不调用它。
#[derive(Clone)]
pub struct AutocompleteSelectHandler(Rc<dyn Fn(String, ChangeDetails)>);

impl AutocompleteSelectHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(String, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, key: String, details: ChangeDetails) {
        (self.0)(key, details);
    }
}

impl<F: Fn(String, ChangeDetails) + 'static> From<F> for AutocompleteSelectHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for AutocompleteSelectHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AutocompleteSelectHandler")
    }
}

/// 自动完成的配置。
///
/// 默认包含过滤、最少 1 个字符自动打开、没有清空按钮、LTR、弹层最大高度
/// 280、翻页 10 行、打开值非受控且初始关闭。字段语义（描述、错误、
/// required、invalid、read-only、disabled、提交）与组合框共用。
#[derive(Clone, Debug)]
pub struct AutocompleteOptions {
    pub(crate) core: ComboboxOptions,
}

impl AutocompleteOptions {
    /// 包含过滤、最少 1 个字符、无清空按钮的默认配置。
    pub fn new() -> Self {
        Self {
            core: ComboboxOptions::new()
                .filter(ComboboxFilter::Contains)
                .min_length(1)
                .allow_custom_value(true)
                .clearable(false),
        }
    }

    /// 设置值空时显示的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.core = self.core.placeholder(placeholder);
        self
    }

    /// 替换过滤模式；默认 [`ComboboxFilter::Contains`]。
    #[must_use]
    pub fn filter(mut self, filter: ComboboxFilter) -> Self {
        self.core = self.core.filter(filter);
        self
    }

    /// 设置自动打开与过滤所需的最少字符数。
    #[must_use]
    pub fn min_length(mut self, min_length: usize) -> Self {
        self.core = self.core.min_length(min_length);
        self
    }

    /// 替换弹层列表的辅助技术名称；默认是标签加 ` options`。
    #[must_use]
    pub fn list_label(mut self, label: impl Into<Read<String>>) -> Self {
        self.core = self.core.list_label(label);
        self
    }

    /// 替换没有匹配项时的提示文本。
    #[must_use]
    pub fn empty_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.core = self.core.empty_text(text);
        self
    }

    /// 替换等待异步结果时的提示文本。
    #[must_use]
    pub fn loading_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.core = self.core.loading_text(text);
        self
    }

    /// 声明异步结果尚未就绪。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.core = self.core.loading(loading);
        self
    }

    /// 设置方向移动越过首尾时是否循环。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.core = self.core.wrap(wrap);
        self
    }

    /// 设置逻辑方向；RTL 把弹层靠向输入框的逻辑行首侧。
    #[must_use]
    pub fn direction(mut self, direction: RovingDirection) -> Self {
        self.core = self.core.direction(direction);
        self
    }

    /// 声明输入框的 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.core = self.core.access_key(key);
        self
    }

    /// 设置 PageUp/PageDown 的移动行数；`0` 按 1 行处理。
    #[must_use]
    pub fn page_size(mut self, page_size: usize) -> Self {
        self.core = self.core.page_size(page_size);
        self
    }

    /// 弹层列表的最大高度。
    #[must_use]
    pub fn max_height(mut self, height: Length) -> Self {
        self.core = self.core.max_height(height);
        self
    }

    /// 设置打开值来源。
    #[must_use]
    pub fn open(mut self, open: impl Into<ComboboxOpen>) -> Self {
        self.core = self.core.open(open);
        self
    }

    /// 设置打开值变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<ComboboxOpenChange>) -> Self {
        self.core = self.core.on_open_change(handler);
        self
    }

    /// 设置可见描述与 `described-by` 来源。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.core = self.core.description(description);
        self
    }

    /// 设置无效时显示的错误文本。
    #[must_use]
    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.core = self.core.error(error);
        self
    }

    /// 设置必填事实。
    #[must_use]
    pub fn required(mut self, required: impl Into<FieldFlag>) -> Self {
        self.core = self.core.required(required);
        self
    }

    /// 设置应用校验结果。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.core = self.core.invalid(invalid);
        self
    }

    /// 设置只读事实：可以打开与浏览，但拒绝编辑文本与采纳建议。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.core = self.core.read_only(read_only);
        self
    }

    /// 设置禁用事实。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.core = self.core.disabled(disabled);
        self
    }

    /// 设置错误实时区域的播报优先级。
    #[must_use]
    pub fn error_politeness(mut self, politeness: FieldPoliteness) -> Self {
        self.core = self.core.error_politeness(politeness);
        self
    }

    /// 设置单字段提交入口；建议列表打开时 Enter 不会触发表单。
    #[must_use]
    pub fn on_submit(mut self, handler: impl Fn() + 'static) -> Self {
        self.core = self.core.on_submit(handler);
        self
    }
}

impl Default for AutocompleteOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// 自动完成句柄：把宿主拥有的 dismiss 路由与查询接到已挂载实例。
#[derive(Clone)]
pub struct AutocompleteHandle {
    pub(crate) slot: crate::combobox::controller::HandleSlot,
}

impl Default for AutocompleteHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl AutocompleteHandle {
    /// 创建未绑定句柄；组件挂载时绑定。
    pub fn new() -> Self {
        Self {
            slot: Controller::new("AutocompleteHandle"),
        }
    }

    /// 当前是否绑定到存活的组件实例。
    pub fn is_attached(&self) -> bool {
        self.slot.is_attached()
    }

    /// 取走未挂载、已卸载或目标失效时记录的控制器诊断。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.slot.take_diagnostics()
    }

    /// 订阅句柄的绑定与状态通知；监听器随句柄跨重挂载存活。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        self.slot.subscribe(listener)
    }

    /// 程序化打开；受控打开值仍以父级 signal 为准。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.slot.write("open", |inner| {
            let _ = inner.request_open(true, reason, Some(source));
        });
    }

    /// 程序化关闭；受控打开值仍以父级 signal 为准。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.slot.write("close", |inner| {
            let _ = inner.request_open(false, reason, Some(source));
        });
    }

    /// 弹层是否已提交为打开。
    pub fn is_open(&self) -> bool {
        crate::combobox::controller::with_inner(&self.slot, |inner| inner.is_open())
            .unwrap_or(false)
    }

    /// 指针按下落在输入框与弹层之外。
    pub fn outside_press(&self) {
        crate::combobox::controller::handle_outside_press(&self.slot, None);
    }

    /// 指针按下落在输入框与弹层之外并携带输入来源。
    pub fn outside_press_with_source(&self, source: ChangeSource) {
        crate::combobox::controller::handle_outside_press(&self.slot, Some(source));
    }

    /// 焦点移动到输入框与弹层之外。
    pub fn focus_left(&self) {
        crate::combobox::controller::handle_focus_left(&self.slot, None);
    }

    /// 焦点移动到输入框与弹层之外并携带焦点移动来源。
    pub fn focus_left_with_source(&self, source: ChangeSource) {
        crate::combobox::controller::handle_focus_left(&self.slot, Some(source));
    }

    /// 锚点在已提交场景里的可见性；`false` 按锚点隐藏关闭。
    pub fn anchor_visibility(&self, visible: bool) {
        crate::combobox::controller::handle_anchor_visibility(&self.slot, visible);
    }

    /// 窗口隐藏：生命周期原因强制关闭。
    pub fn window_hidden(&self) {
        crate::combobox::controller::handle_window_hidden(&self.slot);
    }

    /// 窗口关闭：生命周期原因强制关闭。
    pub fn window_closed(&self) {
        crate::combobox::controller::handle_window_closed(&self.slot);
    }

    /// 当前输入文本。
    pub fn text(&self) -> String {
        crate::combobox::controller::with_inner(&self.slot, |inner| inner.text_value())
            .unwrap_or_default()
    }
}

impl fmt::Debug for AutocompleteHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AutocompleteHandle")
    }
}

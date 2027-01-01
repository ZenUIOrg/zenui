//! 组合框的文本值、过滤契约、回调与组件配置。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::field::FieldPoliteness;
use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{Memo, Once, Read, Signal};
use zenui_style::{Length, px};

use crate::control::BoolProp;
use crate::field::{FieldFlag, FieldOptions};

/// 组合框输入文本的来源。
///
/// `Uncontrolled` 由组件持有初始文本并以它建立本地编辑；`Controlled` 的
/// signal 是唯一权威，组件只经 `on_input` 通知提案。可编辑值不接受 `Memo`：
/// 相等写入无法结算编辑器的本地编辑，因此这里只有初始文本或 `Signal<String>`。
#[derive(Clone)]
#[non_exhaustive]
pub enum ComboboxText {
    /// 组件内部持有初始文本。
    Uncontrolled(String),
    /// 外部 signal 是文本权威。
    Controlled(Signal<String>),
}

impl fmt::Debug for ComboboxText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uncontrolled(text) => formatter
                .debug_tuple("ComboboxText::Uncontrolled")
                .field(text)
                .finish(),
            Self::Controlled(_) => formatter.write_str("ComboboxText::Controlled"),
        }
    }
}

impl From<String> for ComboboxText {
    fn from(text: String) -> Self {
        Self::Uncontrolled(text)
    }
}

impl From<&'static str> for ComboboxText {
    fn from(text: &'static str) -> Self {
        Self::Uncontrolled(text.to_owned())
    }
}

impl From<Once<String>> for ComboboxText {
    fn from(text: Once<String>) -> Self {
        Self::Uncontrolled(text.into_inner())
    }
}

impl From<Signal<String>> for ComboboxText {
    fn from(signal: Signal<String>) -> Self {
        Self::Controlled(signal)
    }
}

/// 输入文本变化回调：每次本地编辑或组件驱动的文本变化收到整段新文本。
///
/// 组合框在输入、选择选项与清空时通知同一回调；受控文本模式下它只是
/// 提案，应用决定是否写入自己的 signal。
#[derive(Clone)]
pub struct ComboboxInputHandler(Rc<dyn Fn(String)>);

impl ComboboxInputHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(String) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, value: String) {
        (self.0)(value);
    }
}

impl<F: Fn(String) + 'static> From<F> for ComboboxInputHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ComboboxInputHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ComboboxInputHandler")
    }
}

type ComboboxSelectCallback = dyn FnMut(Option<String>, ChangeDetails);

/// 选项提交回调：接收这次手势提交的稳定项键与变更细节，`None` 表示选择被清空。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。受控选择下组件不写
/// 父级 signal。纯文本编辑不调用本回调。
#[derive(Clone)]
pub struct ComboboxSelectHandler(Rc<RefCell<ComboboxSelectCallback>>);

impl ComboboxSelectHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Option<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, key: Option<String>, details: ChangeDetails) {
        (self.0.borrow_mut())(key, details);
    }
}

impl<F: FnMut(Option<String>, ChangeDetails) + 'static> From<F> for ComboboxSelectHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ComboboxSelectHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ComboboxSelectHandler")
    }
}

/// 一次异步过滤结果：产生它的查询文本与应显示的稳定项键。
///
/// `query` 必须与产生结果时的输入文本逐字相等；组件只接受与当前查询相等
/// 的结果，因此迟到的旧结果不会覆盖新结果。`keys` 只引用组件挂载时已知的
/// 选项键；未知键被忽略。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComboboxMatches {
    query: String,
    keys: Vec<String>,
}

impl ComboboxMatches {
    /// 用查询文本与可见项键构造一次结果。
    pub fn new(
        query: impl Into<String>,
        keys: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            query: query.into(),
            keys: keys.into_iter().map(Into::into).collect(),
        }
    }

    /// 产生这批结果的查询文本。
    pub fn query(&self) -> &str {
        &self.query
    }

    /// 应显示的稳定项键。
    pub fn keys(&self) -> &[String] {
        &self.keys
    }
}

/// 外部过滤结果的响应式来源。
///
/// `Static` 适合挂载前已经就绪的结果；`Signal`/`Memo` 让异步任务写入结果后
/// 立即刷新可见项。`None` 表示结果尚未就绪：组件把当前查询视为等待中并显示
/// 加载文本，而不是显示空结果。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ComboboxMatchesSource {
    /// 固定结果。
    Static(Option<ComboboxMatches>),
    /// 异步任务写入的结果。
    Signal(Signal<Option<ComboboxMatches>>),
    /// 由其他读源派生的结果。
    Memo(Memo<Option<ComboboxMatches>>),
}

impl ComboboxMatchesSource {
    pub(crate) fn current(&self) -> Option<ComboboxMatches> {
        match self {
            Self::Static(matches) => matches.clone(),
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
        }
    }
}

impl From<Option<ComboboxMatches>> for ComboboxMatchesSource {
    fn from(matches: Option<ComboboxMatches>) -> Self {
        Self::Static(matches)
    }
}

impl From<Signal<Option<ComboboxMatches>>> for ComboboxMatchesSource {
    fn from(signal: Signal<Option<ComboboxMatches>>) -> Self {
        Self::Signal(signal)
    }
}

impl From<Memo<Option<ComboboxMatches>>> for ComboboxMatchesSource {
    fn from(memo: Memo<Option<ComboboxMatches>>) -> Self {
        Self::Memo(memo)
    }
}

/// 外部（应用驱动）过滤：可见键来自应用写回的匹配结果。
#[derive(Clone, Debug)]
pub struct ComboboxExternal {
    matches: ComboboxMatchesSource,
}

impl ComboboxExternal {
    /// 用结果来源构造外部过滤。
    pub fn new(matches: impl Into<ComboboxMatchesSource>) -> Self {
        Self {
            matches: matches.into(),
        }
    }

    pub(crate) fn matches(&self) -> &ComboboxMatchesSource {
        &self.matches
    }
}

/// 选项过滤模式。
///
/// 内置模式按不区分大小写的标签匹配；`None` 不做本地过滤（调用方提供已经
/// 过滤好的项）；`External` 使用应用写回的匹配结果，并按结果携带的查询文本
/// 丢弃迟到结果。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ComboboxFilter {
    /// 标签以查询开头。
    Prefix,
    /// 标签包含查询。
    Contains,
    /// 不做本地过滤。
    None,
    /// 应用驱动的异步过滤。
    External(ComboboxExternal),
}

impl ComboboxFilter {
    /// 不区分大小写的前缀匹配。
    pub const fn prefix() -> Self {
        Self::Prefix
    }

    /// 不区分大小写的包含匹配。
    pub const fn contains() -> Self {
        Self::Contains
    }

    /// 不做本地过滤。
    pub const fn none() -> Self {
        Self::None
    }

    /// 应用驱动的外部过滤；迟到结果按查询文本丢弃。
    pub fn external(matches: impl Into<ComboboxMatchesSource>) -> Self {
        Self::External(ComboboxExternal::new(matches))
    }
}

/// 弹层的打开值来源。
///
/// 裸 `bool` 构造非受控初值；`Signal<bool>` 构造受控值。受控模式下用户与
/// 系统请求先经 [`ComboboxOptions::on_open_change`] 通知，父级同步写入后组件
/// 在事件边界收敛。
#[derive(Clone)]
pub enum ComboboxOpen {
    /// 组件拥有打开值。
    Uncontrolled(bool),
    /// 父级拥有打开值。
    Controlled(Signal<bool>),
}

impl ComboboxOpen {
    pub(crate) fn controlled(&self) -> Option<Signal<bool>> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(signal) => Some(*signal),
        }
    }

    pub(crate) fn initial(&self) -> bool {
        match self {
            Self::Uncontrolled(open) => *open,
            Self::Controlled(signal) => signal.get(),
        }
    }
}

impl From<bool> for ComboboxOpen {
    fn from(open: bool) -> Self {
        Self::Uncontrolled(open)
    }
}

impl From<Signal<bool>> for ComboboxOpen {
    fn from(signal: Signal<bool>) -> Self {
        Self::Controlled(signal)
    }
}

impl fmt::Debug for ComboboxOpen {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uncontrolled(open) => formatter
                .debug_tuple("ComboboxOpen::Uncontrolled")
                .field(open)
                .finish(),
            Self::Controlled(_) => formatter.write_str("ComboboxOpen::Controlled"),
        }
    }
}

type ComboboxOpenCallback = dyn Fn(bool, ChangeDetails);

/// 打开值变化回调：先于提交或记录提案调用，接收 `(open, details)`。
///
/// 回调调用 [`ChangeDetails::cancel`] 在非受控模式下阻止本次提交，在受控模式下
/// 撤回本次提案（不影响父级直接写入外部 signal）；生命周期强制关闭不可取消。
/// 签名使用 `Fn` 以支持在受控回调内安全发起反向重入（如关闭回调内调用 `open()`），
/// 需要可变状态时使用 `Signal` / `Cell` / `RefCell`。
#[derive(Clone)]
pub struct ComboboxOpenChange(Rc<ComboboxOpenCallback>);

impl ComboboxOpenChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for ComboboxOpenChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for ComboboxOpenChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ComboboxOpenChange")
    }
}

/// 组合框的配置。
///
/// 默认前缀过滤、最少 1 个字符自动打开、不允许自定义文本、可清空、LTR、
/// 弹层最大高度 280、翻页 10 行、打开值非受控且初始关闭。
#[derive(Clone, Debug)]
pub struct ComboboxOptions {
    pub(crate) field: FieldOptions,
    pub(crate) placeholder: String,
    pub(crate) filter: ComboboxFilter,
    pub(crate) min_length: usize,
    pub(crate) allow_custom_value: bool,
    pub(crate) clearable: bool,
    pub(crate) list_label: Option<Read<String>>,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
    pub(crate) loading: BoolProp,
    pub(crate) wrap: bool,
    pub(crate) direction: RovingDirection,
    pub(crate) access_key: Option<char>,
    pub(crate) page_size: usize,
    pub(crate) max_height: Length,
    pub(crate) open: ComboboxOpen,
    pub(crate) on_open_change: Option<ComboboxOpenChange>,
}

impl ComboboxOptions {
    /// 前缀过滤、最少 1 个字符、不允许自定义值、可清空、初始关闭。
    pub fn new() -> Self {
        Self {
            field: FieldOptions::new(),
            placeholder: String::new(),
            filter: ComboboxFilter::Prefix,
            min_length: 1,
            allow_custom_value: false,
            clearable: true,
            list_label: None,
            empty_text: Read::Static(String::from("No options")),
            loading_text: Read::Static(String::from("Loading…")),
            loading: BoolProp::from(false),
            wrap: false,
            direction: RovingDirection::Ltr,
            access_key: None,
            page_size: 10,
            max_height: px(280.0),
            open: ComboboxOpen::Uncontrolled(false),
            on_open_change: None,
        }
    }

    /// 设置值空时显示的占位文本；空字符串等同没有占位。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 替换过滤模式；默认 [`ComboboxFilter::Prefix`]。
    #[must_use]
    pub fn filter(mut self, filter: ComboboxFilter) -> Self {
        self.filter = filter;
        self
    }

    /// 设置自动打开与本地过滤所需的最少字符数；`0` 表示空查询也参与匹配。
    ///
    /// 低于阈值时输入不自动打开弹层；已经打开的弹层保持打开并显示全部选项。
    #[must_use]
    pub fn min_length(mut self, min_length: usize) -> Self {
        self.min_length = min_length;
        self
    }

    /// 允许把不匹配任何选项的文本作为值提交。
    ///
    /// 默认 `false`：Escape、外点与 Tab 会把未提交文本恢复为已提交选项的
    /// 标签；`true` 时这些关闭来源保留文本，但不会自动改变选择。
    #[must_use]
    pub fn allow_custom_value(mut self, allow: bool) -> Self {
        self.allow_custom_value = allow;
        self
    }

    /// 是否显示清空按钮；只读或禁用时不显示。
    #[must_use]
    pub fn clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
        self
    }

    /// 替换弹层列表的辅助技术名称；默认是标签加 ` options`。
    #[must_use]
    pub fn list_label(mut self, label: impl Into<Read<String>>) -> Self {
        self.list_label = Some(label.into());
        self
    }

    /// 替换没有匹配项时的提示文本。
    #[must_use]
    pub fn empty_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.empty_text = text.into();
        self
    }

    /// 替换等待异步结果时的提示文本。
    #[must_use]
    pub fn loading_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.loading_text = text.into();
        self
    }

    /// 声明异步结果尚未就绪；没有可见项时显示加载文本，但不阻塞焦点。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 设置方向移动越过首尾时是否循环。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 设置逻辑方向；控制输入框图标等的逻辑顺序，弹层水平对齐统一传递逻辑
    /// [`PlacementAlign::Start`](zenui_style::vocabulary::PlacementAlign::Start)，
    /// 由场景放置层按窗口书写方向在 RTL 下镜像到逻辑行首侧。
    #[must_use]
    pub fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 声明输入框的 Alt 助记符；激活走与点击相同的打开路径。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置 PageUp/PageDown 的移动行数；`0` 按 1 行处理。
    #[must_use]
    pub fn page_size(mut self, page_size: usize) -> Self {
        self.page_size = page_size;
        self
    }

    /// 弹层列表的最大高度；超出后列表自身滚动。
    #[must_use]
    pub fn max_height(mut self, height: Length) -> Self {
        self.max_height = height;
        self
    }

    /// 设置打开值来源。
    #[must_use]
    pub fn open(mut self, open: impl Into<ComboboxOpen>) -> Self {
        self.open = open.into();
        self
    }

    /// 设置打开值变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<ComboboxOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置可见描述与 `described-by` 来源。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.field = self.field.description(description);
        self
    }

    /// 设置无效时显示的错误文本。
    #[must_use]
    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.field = self.field.error(error);
        self
    }

    /// 设置必填事实。
    #[must_use]
    pub fn required(mut self, required: impl Into<FieldFlag>) -> Self {
        self.field = self.field.required(required);
        self
    }

    /// 设置应用校验结果。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.field = self.field.invalid(invalid);
        self
    }

    /// 设置只读事实：可以打开与浏览，但拒绝改变文本或选择的手势。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.field = self.field.read_only(read_only);
        self
    }

    /// 设置禁用事实：不接受指针、键盘、助记符与辅助技术打开或编辑。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.field = self.field.disabled(disabled);
        self
    }

    /// 设置错误实时区域的播报优先级。
    #[must_use]
    pub fn error_politeness(mut self, politeness: FieldPoliteness) -> Self {
        self.field = self.field.error_politeness(politeness);
        self
    }

    /// 设置单字段提交入口；设置后组件创建 `form`。
    ///
    /// 弹层打开时 Enter 由组合框消费（提交 active 选项），不会触发表单；弹层
    /// 关闭时 Enter 走运行时唯一的表单提交路径。
    #[must_use]
    pub fn on_submit(mut self, handler: impl Fn() + 'static) -> Self {
        self.field = self.field.on_submit(handler);
        self
    }

    /// 把字段登记到父 [`Form`](crate::Form) 的字段句柄。
    #[must_use]
    pub fn form_field(mut self, field: crate::form_bridge::FormField) -> Self {
        self.field = self.field.form_field(field);
        self
    }

    pub(crate) fn field_options(&self) -> &FieldOptions {
        &self.field
    }

    pub(crate) fn placeholder_text(&self) -> &str {
        &self.placeholder
    }
}

impl Default for ComboboxOptions {
    fn default() -> Self {
        Self::new()
    }
}

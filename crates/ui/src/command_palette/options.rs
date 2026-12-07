//! 命令面板的命令描述、过滤契约、打开/查询来源、回调与配置。
//!
//! 命令目录在挂载时固定：面板只过滤、排序与执行已声明的命令，不在运行期
//! 新增或替换命令。打开值、查询文本与最近的命令各自有独立来源；受控来源
//! 是唯一权威，组件只经回调提议。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Memo, Once, Read, Signal};
use zenui_style::{Length, px};

use crate::control::BoolProp;

/// 一个命令的静态描述。
///
/// `id` 是命令的稳定身份：它跨过滤、选择与回调保持不变，也是 [`CommandMatches`]
/// 引用的键。`label` 是可见文本与可访问名称；两者在挂载期校验，空白值被拒绝。
///
/// 分组、快捷键与关键词只影响显示与过滤：
///
/// - `group` 非空时，同一分组连续的可见命令共享一个组标签；分组名也参与查询匹配。
/// - `shortcut` 只用于显示与可访问描述，不注册任何全局按键；快捷键的注册与
///   分发属于宿主。
/// - `keywords` 是额外的可搜索词，不显示。
/// - `hidden` 命令不参与过滤、不渲染、不进入辅助功能树，也不能经面板执行。
///   隐藏命令仍占用 `id` 并参与唯一性校验。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandEntry {
    id: String,
    label: String,
    group: Option<String>,
    shortcut: Option<String>,
    keywords: Vec<String>,
    disabled: bool,
    hidden: bool,
}

impl CommandEntry {
    /// 用稳定键与显示标签创建命令。
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            group: None,
            shortcut: None,
            keywords: Vec::new(),
            disabled: false,
            hidden: false,
        }
    }

    /// 设置显示分组；空白分组在挂载期被拒绝。
    #[must_use]
    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }

    /// 设置显示用快捷键文本，例如 `Ctrl+K`。
    ///
    /// 文本只用于显示与辅助技术描述（HelpText），不参与查询匹配，也不注册
    /// 或触发任何按键。空白文本等同没有快捷键。
    #[must_use]
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        let shortcut = shortcut.into();
        self.shortcut = (!shortcut.trim().is_empty()).then_some(shortcut);
        self
    }

    /// 追加可搜索关键词；空白关键词被忽略。
    #[must_use]
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    /// 设置禁用标记：命令仍显示并可被查询匹配，但方向移动、激活与辅助技术
    /// 选择都拒绝执行它。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 将命令从面板中隐藏：不渲染、不匹配、不可执行，也不进入辅助功能树。
    #[must_use]
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// 稳定身份。
    pub fn id(&self) -> &str {
        &self.id
    }

    /// 可见标签与可访问名称。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 显示分组。
    pub fn group_name(&self) -> Option<&str> {
        self.group.as_deref()
    }

    /// 显示用快捷键文本。
    pub fn shortcut_text(&self) -> Option<&str> {
        self.shortcut.as_deref()
    }

    /// 可搜索关键词。
    pub fn keyword_texts(&self) -> &[String] {
        &self.keywords
    }

    /// 是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// 是否隐藏。
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }
}

/// 一次异步过滤结果：产生它的查询文本与应显示的命令键。
///
/// `query` 必须与产生结果时的查询文本逐字相等；面板只接受与当前查询相等
/// 的结果，因此迟到的旧结果不会覆盖新结果。`keys` 只引用组件挂载时已知的
/// 命令键；未知键被忽略。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandMatches {
    query: String,
    keys: Vec<String>,
}

impl CommandMatches {
    /// 用查询文本与可见命令键构造一次结果。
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

    /// 应显示的命令键。
    pub fn keys(&self) -> &[String] {
        &self.keys
    }
}

/// 外部过滤结果的响应式来源。
///
/// `Static` 适合挂载前已经就绪的结果；`Signal`/`Memo` 让异步任务写入结果后
/// 立即刷新可见命令。`None` 表示当前查询的结果尚未就绪：面板把它视为等待中
/// 并显示加载文本，而不是显示空结果。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CommandMatchesSource {
    /// 固定结果。
    Static(Option<CommandMatches>),
    /// 异步任务写入的结果。
    Signal(Signal<Option<CommandMatches>>),
    /// 由其他读源派生的结果。
    Memo(Memo<Option<CommandMatches>>),
}

impl CommandMatchesSource {
    pub(crate) fn current(&self) -> Option<CommandMatches> {
        match self {
            Self::Static(matches) => matches.clone(),
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
        }
    }
}

impl From<Option<CommandMatches>> for CommandMatchesSource {
    fn from(matches: Option<CommandMatches>) -> Self {
        Self::Static(matches)
    }
}

impl From<CommandMatches> for CommandMatchesSource {
    fn from(matches: CommandMatches) -> Self {
        Self::Static(Some(matches))
    }
}

impl From<Signal<Option<CommandMatches>>> for CommandMatchesSource {
    fn from(signal: Signal<Option<CommandMatches>>) -> Self {
        Self::Signal(signal)
    }
}

impl From<Memo<Option<CommandMatches>>> for CommandMatchesSource {
    fn from(memo: Memo<Option<CommandMatches>>) -> Self {
        Self::Memo(memo)
    }
}

/// 外部（应用驱动）过滤：可见键来自应用写回的匹配结果。
#[derive(Clone, Debug)]
pub struct CommandExternal {
    matches: CommandMatchesSource,
}

impl CommandExternal {
    /// 用结果来源构造外部过滤。
    pub fn new(matches: impl Into<CommandMatchesSource>) -> Self {
        Self {
            matches: matches.into(),
        }
    }

    pub(crate) fn matches(&self) -> &CommandMatchesSource {
        &self.matches
    }
}

/// 命令过滤模式。
///
/// 内置模式对每个命令的可搜索词做不区分大小写的匹配；可搜索词是标签、
/// 分组名与关键词，快捷键只显示不参与匹配。`None` 不做本地过滤；`External`
/// 使用应用写回的匹配结果，并按结果携带的查询文本丢弃迟到结果。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CommandFilter {
    /// 任一可搜索词以查询开头。
    Prefix,
    /// 任一可搜索词包含查询。
    Contains,
    /// 不做本地过滤。
    None,
    /// 应用驱动的异步过滤。
    External(CommandExternal),
}

impl CommandFilter {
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
    pub fn external(matches: impl Into<CommandMatchesSource>) -> Self {
        Self::External(CommandExternal::new(matches))
    }
}

/// 面板打开值的来源。
///
/// `Uncontrolled` 由控制器持有本地打开信号；`Controlled`/`Computed` 的外部
/// 值是权威，用户意图只经 [`CommandPaletteOptions::on_open_change`] 提议，
/// 控制器在每次事件入口与显式 `sync` 时把弹层栈收敛到外部值。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CommandPaletteOpen {
    /// 控制器持有初始打开状态。
    Uncontrolled(bool),
    /// 外部 signal 是打开状态的权威。
    Controlled(Signal<bool>),
    /// 外部派生值是打开状态的权威。
    Computed(Memo<bool>),
}

impl Default for CommandPaletteOpen {
    fn default() -> Self {
        Self::Uncontrolled(false)
    }
}

impl From<bool> for CommandPaletteOpen {
    fn from(open: bool) -> Self {
        Self::Uncontrolled(open)
    }
}

impl From<Signal<bool>> for CommandPaletteOpen {
    fn from(signal: Signal<bool>) -> Self {
        Self::Controlled(signal)
    }
}

impl From<Memo<bool>> for CommandPaletteOpen {
    fn from(memo: Memo<bool>) -> Self {
        Self::Computed(memo)
    }
}

/// 查询文本的来源。
///
/// `Uncontrolled` 由控制器持有初始文本；`Controlled` 的 signal 是唯一权威，
/// 本地编辑只经 [`CommandPaletteOptions::on_query_change`] 提议。可编辑文本
/// 不接受 `Memo`：过滤读取已提交的 signal 值，受控写入由运行时按编辑器契约
/// 结算。
#[derive(Clone)]
#[non_exhaustive]
pub enum CommandPaletteQuery {
    /// 控制器持有初始查询文本。
    Uncontrolled(String),
    /// 外部 signal 是查询文本权威。
    Controlled(Signal<String>),
}

impl Default for CommandPaletteQuery {
    fn default() -> Self {
        Self::Uncontrolled(String::new())
    }
}

impl From<String> for CommandPaletteQuery {
    fn from(text: String) -> Self {
        Self::Uncontrolled(text)
    }
}

impl From<&'static str> for CommandPaletteQuery {
    fn from(text: &'static str) -> Self {
        Self::Uncontrolled(text.to_owned())
    }
}

impl From<Once<String>> for CommandPaletteQuery {
    fn from(text: Once<String>) -> Self {
        Self::Uncontrolled(text.into_inner())
    }
}

impl From<Signal<String>> for CommandPaletteQuery {
    fn from(signal: Signal<String>) -> Self {
        Self::Controlled(signal)
    }
}

impl fmt::Debug for CommandPaletteQuery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uncontrolled(text) => formatter
                .debug_tuple("CommandPaletteQuery::Uncontrolled")
                .field(text)
                .finish(),
            Self::Controlled(_) => formatter.write_str("CommandPaletteQuery::Controlled"),
        }
    }
}

/// 最近的命令键来源。
///
/// `Static` 是挂载期快照；`Signal` 让宿主在每次执行后用新序列刷新首选结果。
/// 列表按最近优先排序；面板在查询为空时依次尝试这些键。未知键与禁用命令
/// 被跳过。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CommandRecents {
    /// 挂载期快照。
    Static(Vec<String>),
    /// 宿主维护的最近命令序列。
    Signal(Signal<Vec<String>>),
}

impl CommandRecents {
    pub(crate) fn current(&self) -> Vec<String> {
        match self {
            Self::Static(keys) => keys.clone(),
            Self::Signal(signal) => signal.get(),
        }
    }
}

impl Default for CommandRecents {
    fn default() -> Self {
        Self::Static(Vec::new())
    }
}

impl From<Vec<String>> for CommandRecents {
    fn from(keys: Vec<String>) -> Self {
        Self::Static(keys)
    }
}

impl From<Vec<&str>> for CommandRecents {
    fn from(keys: Vec<&str>) -> Self {
        Self::Static(keys.into_iter().map(str::to_owned).collect())
    }
}

impl<const N: usize> From<[&str; N]> for CommandRecents {
    fn from(keys: [&str; N]) -> Self {
        Self::Static(keys.into_iter().map(str::to_owned).collect())
    }
}

impl From<Signal<Vec<String>>> for CommandRecents {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self::Signal(signal)
    }
}

/// 打开值变化回调：先于提交或记录提案调用，接收 `(open, details)`。
///
/// 无论非受控还是受控，每次打开/关闭请求都在提交前调用一次；回调调用
/// [`ChangeDetails::cancel`] 在非受控模式下阻止本次提交，在受控模式下撤回本次
/// 提案（不影响父级直接写入外部 signal）。生命周期原因（窗口隐藏/关闭）强制
/// 关闭时以不可取消的 `(false, details)` 通知一次。回调可以同步写入 signal。
#[derive(Clone)]
pub struct CommandPaletteOpenChange(Rc<dyn Fn(bool, ChangeDetails)>);

impl CommandPaletteOpenChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for CommandPaletteOpenChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for CommandPaletteOpenChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CommandPaletteOpenChange")
    }
}

/// 查询文本变化回调：每次本地编辑、程序化提案或打开时的重置收到整段新文本。
///
/// 受控查询模式下它只是提案，应用决定是否写入自己的 signal；被拒绝的编辑
/// 不成为过滤条件。
#[derive(Clone)]
pub struct CommandPaletteQueryChange(Rc<dyn Fn(String)>);

impl CommandPaletteQueryChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(String) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, text: String) {
        (self.0)(text);
    }
}

impl<F: Fn(String) + 'static> From<F> for CommandPaletteQueryChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for CommandPaletteQueryChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CommandPaletteQueryChange")
    }
}

type CommandPaletteSelectCallback = dyn FnMut(String, ChangeDetails);

/// 命令执行回调：一次已接受的手势收到被执行的稳定命令键与变更细节。
///
/// 在记录选中命令与关闭面板之前调用；调用 [`ChangeDetails::cancel`] 阻止
/// 本次执行与关闭。Enter、指针点击与辅助技术选择共享这条出口；禁用命令与
/// 没有活动结果的激活不调用它。
#[derive(Clone)]
pub struct CommandPaletteSelectHandler(Rc<RefCell<CommandPaletteSelectCallback>>);

impl CommandPaletteSelectHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(String, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    /// 调用一次。
    pub fn call(&self, key: String, details: ChangeDetails) {
        (self.0.borrow_mut())(key, details);
    }
}

impl<F: FnMut(String, ChangeDetails) + 'static> From<F> for CommandPaletteSelectHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for CommandPaletteSelectHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CommandPaletteSelectHandler")
    }
}

/// 命令面板的配置。
///
/// 默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 打开来源 | `Uncontrolled(false)` |
/// | 查询来源 | `Uncontrolled("")` |
/// | 过滤 | `Contains` |
/// | 最近命令 | 空 |
/// | 打开时重置查询 | 开 |
/// | 外点（背板按下）/ Escape 关闭 | 开 |
/// | 进出场动画 | 开 |
/// | 翻页行数 / 列表最大高度 | 10 / 320px |
/// | 方向移动循环 | 关 |
/// | 回调 | 无 |
#[derive(Clone, Debug)]
pub struct CommandPaletteOptions {
    pub(crate) open: CommandPaletteOpen,
    pub(crate) query: CommandPaletteQuery,
    pub(crate) filter: CommandFilter,
    pub(crate) recents: CommandRecents,
    pub(crate) reset_query_on_open: bool,
    pub(crate) placeholder: String,
    pub(crate) input_label: Option<Read<String>>,
    pub(crate) list_label: Option<Read<String>>,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
    pub(crate) loading: BoolProp,
    pub(crate) page_size: usize,
    pub(crate) max_height: Length,
    pub(crate) wrap: bool,
    pub(crate) outside_press_dismiss: bool,
    pub(crate) escape_dismiss: bool,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
    pub(crate) on_open_change: Option<CommandPaletteOpenChange>,
    pub(crate) on_query_change: Option<CommandPaletteQueryChange>,
    pub(crate) on_select: Option<CommandPaletteSelectHandler>,
}

impl CommandPaletteOptions {
    /// 非受控关闭、空查询、包含过滤、320px 列表与默认文案。
    pub fn new() -> Self {
        Self {
            open: CommandPaletteOpen::default(),
            query: CommandPaletteQuery::default(),
            filter: CommandFilter::Contains,
            recents: CommandRecents::default(),
            reset_query_on_open: true,
            placeholder: String::from("Type a command…"),
            input_label: None,
            list_label: None,
            empty_text: Read::Static(String::from("No commands")),
            loading_text: Read::Static(String::from("Loading…")),
            loading: BoolProp::from(false),
            page_size: 10,
            max_height: px(320.0),
            wrap: false,
            outside_press_dismiss: true,
            escape_dismiss: true,
            enter_motion: true,
            exit_motion: true,
            on_open_change: None,
            on_query_change: None,
            on_select: None,
        }
    }

    /// 设置打开状态来源。
    #[must_use]
    pub fn open(mut self, open: impl Into<CommandPaletteOpen>) -> Self {
        self.open = open.into();
        self
    }

    /// 设置查询文本来源。
    #[must_use]
    pub fn query(mut self, query: impl Into<CommandPaletteQuery>) -> Self {
        self.query = query.into();
        self
    }

    /// 替换过滤模式；默认 [`CommandFilter::Contains`]。
    #[must_use]
    pub fn filter(mut self, filter: CommandFilter) -> Self {
        self.filter = filter;
        self
    }

    /// 设置最近的命令键；查询为空时按此顺序选择首个可见启用项作为首选结果。
    #[must_use]
    pub fn recents(mut self, recents: impl Into<CommandRecents>) -> Self {
        self.recents = recents.into();
        self
    }

    /// 声明打开时是否把查询重置为空；默认开。
    ///
    /// 受控查询只收到一次空文本提案，由父级决定是否写入。
    #[must_use]
    pub fn reset_query_on_open(mut self, reset: bool) -> Self {
        self.reset_query_on_open = reset;
        self
    }

    /// 设置查询输入框的占位文本；空字符串等同没有占位。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 替换查询输入的辅助技术名称；默认是面板标签加 ` search`。
    #[must_use]
    pub fn input_label(mut self, label: impl Into<Read<String>>) -> Self {
        self.input_label = Some(label.into());
        self
    }

    /// 替换结果列表的辅助技术名称；默认是面板标签加 ` results`。
    #[must_use]
    pub fn list_label(mut self, label: impl Into<Read<String>>) -> Self {
        self.list_label = Some(label.into());
        self
    }

    /// 替换没有可见命令时的提示文本。
    #[must_use]
    pub fn empty_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.empty_text = text.into();
        self
    }

    /// 替换等待外部结果时的提示文本。
    #[must_use]
    pub fn loading_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.loading_text = text.into();
        self
    }

    /// 声明异步结果尚未就绪；没有可见命令时显示加载文本，但不阻塞焦点。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 设置 PageUp/PageDown 的移动行数；`0` 按 1 行处理。
    #[must_use]
    pub fn page_size(mut self, page_size: usize) -> Self {
        self.page_size = page_size;
        self
    }

    /// 结果列表的最大高度；超出后列表自身滚动。
    #[must_use]
    pub fn max_height(mut self, height: Length) -> Self {
        self.max_height = height;
        self
    }

    /// 设置方向移动越过首尾时是否循环；默认在边界停住。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 背板按下是否关闭；`false` 时背板仍消费按下但不关闭。
    #[must_use]
    pub fn outside_press_dismiss(mut self, dismiss: bool) -> Self {
        self.outside_press_dismiss = dismiss;
        self
    }

    /// Escape 是否关闭。
    #[must_use]
    pub fn escape_dismiss(mut self, dismiss: bool) -> Self {
        self.escape_dismiss = dismiss;
        self
    }

    /// 声明进入动画；renderer 在 reduced motion 时跳过。
    #[must_use]
    pub fn enter_motion(mut self, enabled: bool) -> Self {
        self.enter_motion = enabled;
        self
    }

    /// 声明退出动画；renderer 在 reduced motion 时跳过。
    #[must_use]
    pub fn exit_motion(mut self, enabled: bool) -> Self {
        self.exit_motion = enabled;
        self
    }

    /// 设置打开状态变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<CommandPaletteOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置查询文本变化回调。
    #[must_use]
    pub fn on_query_change(mut self, handler: impl Into<CommandPaletteQueryChange>) -> Self {
        self.on_query_change = Some(handler.into());
        self
    }

    /// 设置命令执行回调。
    #[must_use]
    pub fn on_select(mut self, handler: impl Into<CommandPaletteSelectHandler>) -> Self {
        self.on_select = Some(handler.into());
        self
    }

    /// 打开状态来源。
    pub fn open_source(&self) -> &CommandPaletteOpen {
        &self.open
    }

    /// 查询文本来源。
    pub fn query_source(&self) -> &CommandPaletteQuery {
        &self.query
    }

    /// 过滤模式。
    pub fn filter_mode(&self) -> &CommandFilter {
        &self.filter
    }

    /// 打开时是否重置查询。
    pub const fn resets_query_on_open(&self) -> bool {
        self.reset_query_on_open
    }

    /// 外点是否关闭。
    pub const fn dismisses_on_outside_press(&self) -> bool {
        self.outside_press_dismiss
    }

    /// Escape 是否关闭。
    pub const fn dismisses_on_escape(&self) -> bool {
        self.escape_dismiss
    }

    /// 是否声明进入动画。
    pub const fn has_enter_motion(&self) -> bool {
        self.enter_motion
    }

    /// 是否声明退出动画。
    pub const fn has_exit_motion(&self) -> bool {
        self.exit_motion
    }
}

impl Default for CommandPaletteOptions {
    fn default() -> Self {
        Self::new()
    }
}

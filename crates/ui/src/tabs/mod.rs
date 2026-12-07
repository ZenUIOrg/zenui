//! `Tabs`：tablist/tab/tabpanel 的组件适配。
//!
//! 组件把 C08 的 [`TabsBehavior`](zenui_behavior::tabs::TabsBehavior) 组合进
//! 挂载树：roving 导航、typeahead 与选择仍在行为内，组件只创建元素引用、
//! 把指针/键盘/焦点/辅助技术输入翻译成事件，并把命令落到焦点与业务回调。
//!
//! - 非受控选择由行为提交；受控读源是唯一权威，组件只经 `on_change` 提案。
//! - 未选中的 tabpanel 不挂载：UIA 树只暴露当前面板，面板内容按需创建。
//! - 组内唯一 tab stop 发布为 `tab-index`；禁用 tab 不参与方向移动与
//!   typeahead。
//! - 选中 tab 发布类型化 `selected` 语义，`tablist` 因此暴露 UIA
//!   Selection/SelectionItem 与 Tab/TabItem 控制类型；tab 与面板经
//!   `controls`/`labelled-by` 关系互相引用。

mod adapter;
mod styles;

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
use zenui_behavior::tabs::TabActivation;
use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{Memo, MountPlan, MountResult, Signal};
use zenui_view::ChildrenFactory;

/// 一个 tab：标签、禁用标记、可选助记符与面板内容。
///
/// 标签同时是可见文本、可访问名称与 typeahead 匹配文本；空标签在挂载期
/// 被拒绝。成员顺序就是逻辑 tab 顺序，RTL 只翻转视觉排列与左右方向键，
/// 不改变这里声明的顺序。
pub struct TabEntry {
    pub(crate) label: String,
    pub(crate) disabled: bool,
    pub(crate) access_key: Option<char>,
    pub(crate) content: Option<ChildrenFactory>,
}

impl TabEntry {
    /// 创建一个启用 tab。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            disabled: false,
            access_key: None,
            content: None,
        }
    }

    /// 设置禁用状态；禁用 tab 不能获得焦点、不参与 roving 与 typeahead。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 声明 Alt 助记符；只接受单个非空白字符。
    ///
    /// 助记符经运行时前序解析，命中后走与该 tab 的指针点击相同的选择路径。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置面板内容 factory。
    ///
    /// factory 只在面板被选中时运行；切换离开会卸载内容，切回时重新创建。
    /// 这是当前引擎表达“面板内容不进入辅助功能树”的唯一方式：普通容器
    /// 没有 inert 或 hidden 语义。
    #[must_use]
    pub fn content(mut self, content: impl Into<ChildrenFactory>) -> Self {
        self.content = Some(content.into());
        self
    }
}

impl fmt::Debug for TabEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TabEntry")
            .field("label", &self.label)
            .field("disabled", &self.disabled)
            .field("access_key", &self.access_key)
            .field("has_content", &self.content.is_some())
            .finish()
    }
}

/// 选中 tab 的变化回调：接收这次手势提交或提案的下标与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。回调必须可重复调用
/// （`Fn`）；受控父级在回调里写自己的 signal 即可收敛。
#[derive(Clone)]
pub struct TabsHandler(Rc<dyn Fn(usize, ChangeDetails)>);

impl TabsHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(usize, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, index: usize, details: ChangeDetails) {
        (self.0)(index, details);
    }
}

impl<F: Fn(usize, ChangeDetails) + 'static> From<F> for TabsHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TabsHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TabsHandler")
    }
}

/// 选中值的所有权模型。
///
/// - [`Uncontrolled`](Self::Uncontrolled)：组件在行为里提交选择，以给定下标
///   作为初始值；`None` 表示初始不选中任何 tab。
/// - [`Controlled`](Self::Controlled)：父级读源是唯一权威。用户手势只产生
///   一次 `on_change` 提案；父级写回后选中属性和面板随之收敛。父级忽略
///   提案时组件保持外部值，不出现本地先翻转再拉回的双重状态。
/// - [`ControlledMemo`](Self::ControlledMemo)：同 `Controlled`，接受 memo
///   句柄，避免为一次派生值再建 signal。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TabsSelection {
    /// 组件拥有选中值，括号内是初始下标。
    Uncontrolled(Option<usize>),
    /// 父级 signal 拥有选中值。
    Controlled(Signal<Option<usize>>),
    /// 父级 memo 拥有选中值。
    ControlledMemo(Memo<Option<usize>>),
}

impl TabsSelection {
    /// 初始不选择任何 tab 的非受控值。
    pub const fn none() -> Self {
        Self::Uncontrolled(None)
    }
}

impl Default for TabsSelection {
    fn default() -> Self {
        Self::none()
    }
}

impl From<Option<usize>> for TabsSelection {
    fn from(value: Option<usize>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<usize> for TabsSelection {
    fn from(value: usize) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<Signal<Option<usize>>> for TabsSelection {
    fn from(value: Signal<Option<usize>>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<Option<usize>>> for TabsSelection {
    fn from(value: Memo<Option<usize>>) -> Self {
        Self::ControlledMemo(value)
    }
}

/// tabs 行为配置的组件入口。
///
/// 方向、循环与 typeahead 超时原样交给行为；激活模式决定箭头移动是否同时
/// 选择。默认自动激活、LTR、首尾循环。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabsOptions {
    activation: TabActivation,
    direction: RovingDirection,
    wrap: bool,
    typeahead_timeout: Duration,
}

impl TabsOptions {
    /// 自动激活、LTR、循环与行为层的默认 typeahead 超时。
    pub const fn new() -> Self {
        Self {
            activation: TabActivation::Automatic,
            direction: RovingDirection::Ltr,
            wrap: true,
            typeahead_timeout: zenui_runtime::Typeahead::DEFAULT_TIMEOUT,
        }
    }

    /// 替换焦点移动的激活语义。
    #[must_use]
    pub const fn activation(mut self, activation: TabActivation) -> Self {
        self.activation = activation;
        self
    }

    /// 手动激活：方向键只移动焦点，Enter/Space 或指针才选择。
    #[must_use]
    pub const fn manual(mut self) -> Self {
        self.activation = TabActivation::Manual;
        self
    }

    /// 替换水平逻辑方向；`Rtl` 交换左右方向键，视觉行顺序由场景方向决定。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 替换首尾循环策略。
    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 替换 typeahead 累积的重置间隔。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }

    pub(crate) const fn activation_value(self) -> TabActivation {
        self.activation
    }

    pub(crate) const fn direction_value(self) -> RovingDirection {
        self.direction
    }

    pub(crate) const fn wrap_value(self) -> bool {
        self.wrap
    }

    pub(crate) const fn typeahead_timeout_value(self) -> Duration {
        self.typeahead_timeout
    }
}

impl Default for TabsOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// 标签页：一个 tablist 与它当前选中的面板。
///
/// 方向键/Home/End 与 typeahead 在组内移动；自动激活随焦点选择，手动激活
/// 只移动焦点。Enter/Space、指针点击与 Alt 助记符选择当前 tab。RTL 由
/// [`TabsOptions::direction`] 声明，左右键按逻辑顺序交换。
///
/// UIA 暴露 Tab（tablist）与 TabItem（tab）控制类型；每个 tab 声明
/// `selected`，tablist 因此暴露 Selection，tab 暴露 SelectionItem。未选中
/// 的 tabpanel 不挂载，辅助功能树只看到当前面板。
#[component(root = ::zenui_runtime)]
pub fn Tabs(
    tabs: Vec<TabEntry>,
    selected: TabsSelection,
    on_change: TabsHandler,
    options: TabsOptions,
) -> MountResult<MountPlan> {
    adapter::mount_tabs(tabs, selected, on_change, options)
}

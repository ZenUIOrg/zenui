//! `Accordion` 与 `Collapsible`：展开/折叠组件。
//!
//! 两者共享 C08 的
//! [`DisclosureBehavior`](zenui_behavior::disclosure::DisclosureBehavior)：
//! 单开/多开、禁用门、受控请求与权威同步都在行为内闭合。组件只把标题
//! 按钮、键盘、指针与辅助技术的展开意图翻译成事件，并把展开状态投影为
//! 类型化 `expanded` 语义与面板的条件挂载。
//!
//! - 标题是顺序聚焦的按钮（全部进入 Tab 顺序），Enter/Space、指针点击与
//!   UIA ExpandCollapse 走同一条切换路径。
//! - 收起的面板不挂载：UIA 树、命中与布局只看到已展开内容。
//! - 受控展开值只在手势前与行为对齐；父级忽略提案时组件保持外部值，不会
//!   出现本地先展开再拉回的双重状态，也不会为同一次手势重复回调。
//! - 展开态只通过 `open:` 绘制变体与动效 token 表达；面板本身的进出是结构
//!   挂载/卸载，当前渲染器不为内联内容做布局动画，reduced motion 由场景
//!   契约统一跳过槽位动画。

mod adapter;
mod styles;

use std::fmt;
use std::rc::Rc;

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{Memo, MountPlan, MountResult, Signal};
use zenui_view::ChildrenFactory;

/// 同一组展开项的数量策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AccordionPolicy {
    /// 至多展开一项；展开新项会先收起当前展开项。
    Single,
    /// 各项独立展开。
    #[default]
    Multiple,
}

impl AccordionPolicy {
    /// 是否是单开策略。
    pub const fn is_single(self) -> bool {
        matches!(self, Self::Single)
    }
}

/// 一个 accordion 项：标题、禁用标记、可选助记符与面板内容。
///
/// 标题同时是可见文本与可访问名称；空标题在挂载期被拒绝。成员顺序就是
/// 逻辑顺序，也是受控展开值的下标含义。
pub struct AccordionItem {
    pub(crate) label: String,
    pub(crate) disabled: bool,
    pub(crate) access_key: Option<char>,
    pub(crate) content: Option<ChildrenFactory>,
}

impl AccordionItem {
    /// 创建一个启用项。
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            disabled: false,
            access_key: None,
            content: None,
        }
    }

    /// 设置禁用状态；禁用标题拒绝指针、键盘、助记符与 UIA 切换。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 声明 Alt 助记符；只接受单个非空白字符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置面板内容 factory；只有展开时运行。
    #[must_use]
    pub fn content(mut self, content: impl Into<ChildrenFactory>) -> Self {
        self.content = Some(content.into());
        self
    }
}

impl fmt::Debug for AccordionItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccordionItem")
            .field("label", &self.label)
            .field("disabled", &self.disabled)
            .field("access_key", &self.access_key)
            .field("has_content", &self.content.is_some())
            .finish()
    }
}

/// 展开项集合的所有权模型。
///
/// 值是按成员顺序排列的已展开下标。单开策略下只保留第一个有效下标；
/// 越界与重复下标被忽略。受控模式下父级读源是唯一权威，用户手势只产生
/// 一次 `on_change` 提案。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum AccordionExpansion {
    /// 组件拥有展开值，括号内是初始展开下标。
    Uncontrolled(Vec<usize>),
    /// 父级 signal 拥有展开值。
    Controlled(Signal<Vec<usize>>),
    /// 父级 memo 拥有展开值。
    ControlledMemo(Memo<Vec<usize>>),
}

impl Default for AccordionExpansion {
    fn default() -> Self {
        Self::Uncontrolled(Vec::new())
    }
}

impl From<Vec<usize>> for AccordionExpansion {
    fn from(value: Vec<usize>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Signal<Vec<usize>>> for AccordionExpansion {
    fn from(value: Signal<Vec<usize>>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<Vec<usize>>> for AccordionExpansion {
    fn from(value: Memo<Vec<usize>>) -> Self {
        Self::ControlledMemo(value)
    }
}

/// 展开值的变化回调：接收这次手势提交或提案的展开下标。
///
/// 一次手势只调用一次；单开策略切换项时传给回调的是最终集合（旧项已
/// 移除、新项已加入）。
#[derive(Clone)]
pub struct AccordionHandler(adapter::ChangeCallback);

impl AccordionHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&[usize]) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, indices: &[usize]) {
        (self.0)(indices);
    }
}

impl<F: Fn(&[usize]) + 'static> From<F> for AccordionHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for AccordionHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccordionHandler")
    }
}

/// accordion 的数量策略与标题层级选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccordionOptions {
    policy: AccordionPolicy,
    heading_level: u8,
}

impl Default for AccordionOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl AccordionOptions {
    /// 多开策略，标题层级 3。
    pub const fn new() -> Self {
        Self {
            policy: AccordionPolicy::Multiple,
            heading_level: 3,
        }
    }

    /// 替换标题的 heading 层级；取值夹到 1–6。
    #[must_use]
    pub const fn heading_level(mut self, level: u8) -> Self {
        self.heading_level = if level < 1 {
            1
        } else if level > 6 {
            6
        } else {
            level
        };
        self
    }

    /// 替换展开数量策略。
    #[must_use]
    pub const fn policy(mut self, policy: AccordionPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// 单开策略：展开一项会先收起其他项。
    #[must_use]
    pub const fn single(mut self) -> Self {
        self.policy = AccordionPolicy::Single;
        self
    }

    pub(crate) const fn policy_value(self) -> AccordionPolicy {
        self.policy
    }

    pub(crate) const fn heading_level_value(self) -> u8 {
        self.heading_level
    }
}

/// 一个 disclosure 的展开状态所有权模型。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CollapsibleOpen {
    /// 组件拥有展开值，括号内是初始状态。
    Uncontrolled(bool),
    /// 父级 signal 拥有展开值。
    Controlled(Signal<bool>),
    /// 父级 memo 拥有展开值。
    ControlledMemo(Memo<bool>),
}

impl Default for CollapsibleOpen {
    fn default() -> Self {
        Self::Uncontrolled(false)
    }
}

impl From<bool> for CollapsibleOpen {
    fn from(value: bool) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Signal<bool>> for CollapsibleOpen {
    fn from(value: Signal<bool>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<bool>> for CollapsibleOpen {
    fn from(value: Memo<bool>) -> Self {
        Self::ControlledMemo(value)
    }
}

/// 展开状态的变化回调：接收这次手势提交或提案的目标状态。
#[derive(Clone)]
pub struct CollapsibleHandler(Rc<dyn Fn(bool)>);

impl CollapsibleHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub fn call(&self, open: bool) {
        (self.0)(open);
    }
}

impl<F: Fn(bool) + 'static> From<F> for CollapsibleHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for CollapsibleHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CollapsibleHandler")
    }
}

/// collapsible 的禁用与助记符选项。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CollapsibleOptions {
    disabled: bool,
    access_key: Option<char>,
}

impl CollapsibleOptions {
    /// 启用且没有助记符。
    pub const fn new() -> Self {
        Self {
            disabled: false,
            access_key: None,
        }
    }

    /// 设置禁用状态；禁用标题拒绝指针、键盘、助记符与 UIA 切换。
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 声明 Alt 助记符；只接受单个非空白字符。
    #[must_use]
    pub const fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    pub(crate) const fn is_disabled(self) -> bool {
        self.disabled
    }

    pub(crate) const fn access_key_value(self) -> Option<char> {
        self.access_key
    }
}

/// 一组可展开项：accordion。
///
/// 标题是顺序聚焦的按钮，包在带层级的 heading 里；展开态发布为类型化
/// `expanded` 语义，因此 UIA 暴露 ExpandCollapse。标题与面板经
/// `controls`/`labelled-by` 互相引用；收起的面板不挂载，辅助功能树只看到
/// 已展开内容。
///
/// 单开模式见 [`AccordionOptions::single`]，标题层级见
/// [`AccordionOptions::heading_level`]；受控展开值见 [`AccordionExpansion`]。
#[component(root = ::zenui_runtime)]
pub fn Accordion(
    items: Vec<AccordionItem>,
    expanded: AccordionExpansion,
    on_change: AccordionHandler,
    options: AccordionOptions,
) -> MountResult<MountPlan> {
    let entries = items
        .into_iter()
        .map(adapter::DisclosureEntry::from)
        .collect();
    let handler = on_change.clone();
    let callback: adapter::ChangeCallback = Rc::new(move |indices| handler.call(indices));
    adapter::mount_disclosure(
        entries,
        adapter::ExpansionSource::from(expanded),
        options.policy_value(),
        callback,
        "Accordion",
        Some(options.heading_level_value()),
    )
}

/// 单个展开区：一个标题按钮与它的内容面板。
///
/// Enter/Space、指针点击、Alt 助记符与 UIA ExpandCollapse 都走同一条切换
/// 路径；受控值只经 `on_change` 提案。收起的内容不挂载，展开时按 factory
/// 创建，因此辅助功能树只看到当前内容。
#[component(root = ::zenui_runtime)]
pub fn Collapsible(
    label: impl Into<String>,
    open: CollapsibleOpen,
    on_change: CollapsibleHandler,
    options: CollapsibleOptions,
    content: impl Into<ChildrenFactory>,
) -> MountResult<MountPlan> {
    let entry = adapter::DisclosureEntry {
        label: label.into(),
        disabled: options.is_disabled(),
        access_key: options.access_key_value(),
        content: Some(content.into()),
    };
    let handler = on_change.clone();
    let callback: adapter::ChangeCallback =
        Rc::new(move |indices| handler.call(!indices.is_empty()));
    adapter::mount_disclosure(
        vec![entry],
        adapter::ExpansionSource::from(open),
        AccordionPolicy::Single,
        callback,
        "Collapsible",
        None,
    )
}

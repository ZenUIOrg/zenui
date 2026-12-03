//! `Tree` 的展开/选择所有权、布局选项与回调类型。
//!
//! 展开键与选择键都以节点的稳定键保存。非受控来源只提供初值，组件在
//! 手势后提交本地状态并回调；受控来源是唯一权威，组件从不写父级 signal，
//! 手势只产生一次提案。同一类型同时表达两种所有权，使组件签名不随受控
//! 与否改变。

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_runtime::{Memo, Signal};
use zenui_style::Length;

/// 已展开键集合的所有权模型。
///
/// 值是按业务键列出的已展开集合；不在树内或没有子节点的键被忽略，重复键
/// 去重。受控模式下父级读源是唯一权威，用户手势与辅助技术写动作只产生
/// 一次 `on_expand` 提案；父级回写后可见行在同一次手势内收敛。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TreeExpansion {
    /// 组件拥有展开值，括号内是初始已展开键。
    Uncontrolled(Vec<String>),
    /// 父级 signal 拥有展开值。
    Controlled(Signal<Vec<String>>),
    /// 父级 memo 拥有展开值。
    ControlledMemo(Memo<Vec<String>>),
}

impl Default for TreeExpansion {
    fn default() -> Self {
        Self::Uncontrolled(Vec::new())
    }
}

impl From<Vec<String>> for TreeExpansion {
    fn from(value: Vec<String>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Signal<Vec<String>>> for TreeExpansion {
    fn from(value: Signal<Vec<String>>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<Vec<String>>> for TreeExpansion {
    fn from(value: Memo<Vec<String>>) -> Self {
        Self::ControlledMemo(value)
    }
}

impl TreeExpansion {
    /// 集合是否由父级拥有。
    pub(crate) const fn is_controlled(&self) -> bool {
        !matches!(self, Self::Uncontrolled(_))
    }

    /// 挂载时的集合初值。
    pub(crate) fn initial(&self) -> Vec<String> {
        match self {
            Self::Uncontrolled(keys) => keys.clone(),
            Self::Controlled(signal) => signal.get(),
            Self::ControlledMemo(source) => source.get(),
        }
    }

    /// 归一后的读源；非受控值在挂载期转成组件持有的镜像 signal。
    pub(crate) fn read(self, projection: Signal<Vec<String>>) -> TreeExpansionRead {
        match self {
            Self::Uncontrolled(_) => TreeExpansionRead::Projection(projection),
            Self::Controlled(signal) => TreeExpansionRead::Controlled(signal),
            Self::ControlledMemo(source) => TreeExpansionRead::ControlledMemo(source),
        }
    }
}

/// 组件内部使用的展开值读源。
#[derive(Clone, Copy, Debug)]
pub(crate) enum TreeExpansionRead {
    /// 非受控镜像；手势后由适配器写回。
    Projection(Signal<Vec<String>>),
    /// 受控 signal。
    Controlled(Signal<Vec<String>>),
    /// 受控 memo。
    ControlledMemo(Memo<Vec<String>>),
}

impl TreeExpansionRead {
    /// 当前父级或镜像值。
    pub(crate) fn current(self) -> Vec<String> {
        match self {
            Self::Projection(signal) => signal.get(),
            Self::Controlled(signal) => signal.get(),
            Self::ControlledMemo(source) => source.get(),
        }
    }

    /// 是否由父级拥有。
    pub(crate) const fn is_controlled(self) -> bool {
        !matches!(self, Self::Projection(_))
    }
}

/// 选中键的所有权模型。
///
/// 树是单选控件：`None` 表示没有选择。非受控来源只提供初值；受控来源是
/// 唯一权威，指针、键盘、类型查找与辅助技术 `SelectionItem.Select` 只产生
/// 一次 `on_select` 提案。清空选择只经辅助技术的取消选择写入产生。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TreeSelection {
    /// 组件拥有选择值，括号内是初始选中键。
    Uncontrolled(Option<String>),
    /// 父级 signal 拥有选择值。
    Controlled(Signal<Option<String>>),
    /// 父级 memo 拥有选择值。
    ControlledMemo(Memo<Option<String>>),
}

impl Default for TreeSelection {
    fn default() -> Self {
        Self::Uncontrolled(None)
    }
}

impl From<Option<String>> for TreeSelection {
    fn from(value: Option<String>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<String> for TreeSelection {
    fn from(value: String) -> Self {
        Self::Uncontrolled(Some(value))
    }
}

impl From<&str> for TreeSelection {
    fn from(value: &str) -> Self {
        Self::Uncontrolled(Some(value.to_owned()))
    }
}

impl From<Signal<Option<String>>> for TreeSelection {
    fn from(value: Signal<Option<String>>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<Option<String>>> for TreeSelection {
    fn from(value: Memo<Option<String>>) -> Self {
        Self::ControlledMemo(value)
    }
}

impl TreeSelection {
    /// 挂载时的选择初值。
    pub(crate) fn initial(&self) -> Option<String> {
        match self {
            Self::Uncontrolled(value) => value.clone(),
            Self::Controlled(signal) => signal.get(),
            Self::ControlledMemo(source) => source.get(),
        }
    }

    /// 归一后的读源；非受控值在挂载期转成组件持有的镜像 signal。
    pub(crate) fn read(self, projection: Signal<Option<String>>) -> TreeSelectionRead {
        match self {
            Self::Uncontrolled(_) => TreeSelectionRead::Projection(projection),
            Self::Controlled(signal) => TreeSelectionRead::Controlled(signal),
            Self::ControlledMemo(source) => TreeSelectionRead::ControlledMemo(source),
        }
    }
}

/// 组件内部使用的选择值读源。
#[derive(Clone, Copy, Debug)]
pub(crate) enum TreeSelectionRead {
    /// 非受控镜像；选择提交后由适配器写回。
    Projection(Signal<Option<String>>),
    /// 受控 signal。
    Controlled(Signal<Option<String>>),
    /// 受控 memo。
    ControlledMemo(Memo<Option<String>>),
}

impl TreeSelectionRead {
    /// 当前父级或镜像值。
    pub(crate) fn current(self) -> Option<String> {
        match self {
            Self::Projection(signal) => signal.get(),
            Self::Controlled(signal) => signal.get(),
            Self::ControlledMemo(source) => source.get(),
        }
    }

    /// 受控模式下返回父级值；非受控返回 `None`。
    pub(crate) fn controlled_value(self) -> Option<Option<String>> {
        match self {
            Self::Projection(_) => None,
            Self::Controlled(_) | Self::ControlledMemo(_) => Some(self.current()),
        }
    }

    /// 是否由父级拥有。
    pub(crate) const fn is_controlled(self) -> bool {
        !matches!(self, Self::Projection(_))
    }
}

/// `Tree` 的布局与交互选项。
///
/// 默认行高 `1.5em`（随文本缩放）、视口上限 320 逻辑点、typeahead 累积
/// 间隔 500ms。树始终是有界视口的滚动容器：可见行超出视口时由引擎滚动，
/// 焦点与选中行经 `scroll_into_view` 显露。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeOptions {
    pub(crate) row_height: Length,
    pub(crate) max_height: Length,
    pub(crate) typeahead_timeout: Duration,
}

impl TreeOptions {
    /// 默认选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 替换行槽高度；每行元素使用同一高度。
    #[must_use]
    pub const fn row_height(mut self, height: Length) -> Self {
        self.row_height = height;
        self
    }

    /// 替换树的视口高度上限。
    #[must_use]
    pub const fn max_height(mut self, height: Length) -> Self {
        self.max_height = height;
        self
    }

    /// 替换 typeahead 累积查询的重置间隔。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }
}

impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            row_height: Length::em(1.5),
            max_height: Length::px(320.0),
            typeahead_timeout: Duration::from_millis(500),
        }
    }
}

/// 展开集合的变化回调：接收这次手势提交或提案的已展开键。
///
/// 键按前序（逻辑）顺序排列。非受控模式收到组件已提交的集合；受控模式
/// 收到父级应采纳的提案，组件不会在回调之后自行提交。
type ExpandCallback = dyn Fn(&[String]);

#[derive(Clone)]
pub struct TreeExpandHandler(Rc<ExpandCallback>);

impl TreeExpandHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&[String]) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub(crate) fn call(&self, keys: &[String]) {
        (self.0)(keys);
    }
}

impl<F: Fn(&[String]) + 'static> From<F> for TreeExpandHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TreeExpandHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TreeExpandHandler")
    }
}

/// 选择值的变化回调：收到新的选中键，或辅助技术取消选择时的 `None`。
///
/// 受控模式只收到一次提案；父级回写后组件在下一次手势前收敛。非受控
/// 模式收到已提交的选择。
type SelectCallback = dyn Fn(Option<String>);

#[derive(Clone)]
pub struct TreeSelectHandler(Rc<SelectCallback>);

impl TreeSelectHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Option<String>) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub(crate) fn call(&self, key: Option<String>) {
        (self.0)(key);
    }
}

impl<F: Fn(Option<String>) + 'static> From<F> for TreeSelectHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TreeSelectHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TreeSelectHandler")
    }
}

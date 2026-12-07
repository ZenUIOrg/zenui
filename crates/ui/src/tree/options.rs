//! `Tree` 的展开/选择/勾选所有权、布局选项与回调类型。
//!
//! 展开键、选择键与勾选键都以节点的稳定键保存。非受控来源只提供初值，
//! 组件在手势后提交本地状态并回调；受控来源是唯一权威，组件从不写父级
//! signal，手势只产生一次提案。同一类型同时表达两种所有权，使组件签名
//! 不随受控与否改变。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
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
/// 选择值是键列表：单选树至多一个键，多选树（`TreeOptions::multiple`）
/// 可以同时选中多个。非受控来源只提供初值；受控来源是唯一权威，指针、
/// 键盘、类型查找与辅助技术 SelectionItem 写入只产生一次 `on_select`
/// 提案。多选树的清空只经辅助技术的取消选择写入产生；单选树的排他清理
/// 依赖对 `selected=false` 的清空响应。
#[derive(Clone, Debug)]
pub struct TreeSelection {
    source: TreeSelectionSource,
}

#[derive(Clone, Debug)]
enum TreeSelectionSource {
    Uncontrolled(Vec<String>),
    Controlled(Signal<Vec<String>>),
    ControlledMemo(Memo<Vec<String>>),
}

impl TreeSelection {
    /// 没有选择的非受控初值。
    pub const fn none() -> Self {
        Self {
            source: TreeSelectionSource::Uncontrolled(Vec::new()),
        }
    }

    /// 单选值：一个键。
    pub fn single(key: impl Into<String>) -> Self {
        Self {
            source: TreeSelectionSource::Uncontrolled(vec![key.into()]),
        }
    }

    pub(crate) fn initial(&self) -> Vec<String> {
        match &self.source {
            TreeSelectionSource::Uncontrolled(keys) => keys.clone(),
            TreeSelectionSource::Controlled(signal) => signal.get(),
            TreeSelectionSource::ControlledMemo(source) => source.get(),
        }
    }

    /// 归一后的读源；非受控值在挂载期转成组件持有的镜像 signal。
    pub(crate) fn read(self, projection: Signal<Vec<String>>) -> TreeSelectionRead {
        match self.source {
            TreeSelectionSource::Uncontrolled(_) => TreeSelectionRead::Projection(projection),
            TreeSelectionSource::Controlled(signal) => TreeSelectionRead::Controlled(signal),
            TreeSelectionSource::ControlledMemo(source) => {
                TreeSelectionRead::ControlledMemo(source)
            }
        }
    }
}

impl Default for TreeSelection {
    fn default() -> Self {
        Self::none()
    }
}

impl From<Vec<String>> for TreeSelection {
    fn from(keys: Vec<String>) -> Self {
        Self {
            source: TreeSelectionSource::Uncontrolled(keys),
        }
    }
}

impl From<Vec<&str>> for TreeSelection {
    fn from(keys: Vec<&str>) -> Self {
        Self {
            source: TreeSelectionSource::Uncontrolled(
                keys.into_iter().map(str::to_owned).collect(),
            ),
        }
    }
}

impl<const N: usize> From<[&str; N]> for TreeSelection {
    fn from(keys: [&str; N]) -> Self {
        Self {
            source: TreeSelectionSource::Uncontrolled(
                keys.into_iter().map(str::to_owned).collect(),
            ),
        }
    }
}

impl From<String> for TreeSelection {
    fn from(key: String) -> Self {
        Self::single(key)
    }
}

impl From<&str> for TreeSelection {
    fn from(key: &str) -> Self {
        Self::single(key)
    }
}

impl From<Option<String>> for TreeSelection {
    fn from(key: Option<String>) -> Self {
        Self {
            source: TreeSelectionSource::Uncontrolled(key.into_iter().collect()),
        }
    }
}

impl From<Signal<Vec<String>>> for TreeSelection {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self {
            source: TreeSelectionSource::Controlled(signal),
        }
    }
}

impl From<Memo<Vec<String>>> for TreeSelection {
    fn from(source: Memo<Vec<String>>) -> Self {
        Self {
            source: TreeSelectionSource::ControlledMemo(source),
        }
    }
}

/// 组件内部使用的选择值读源。
#[derive(Clone, Copy, Debug)]
pub(crate) enum TreeSelectionRead {
    /// 非受控镜像；选择提交后由适配器写回。
    Projection(Signal<Vec<String>>),
    /// 受控 signal。
    Controlled(Signal<Vec<String>>),
    /// 受控 memo。
    ControlledMemo(Memo<Vec<String>>),
}

impl TreeSelectionRead {
    /// 当前父级或镜像值。
    pub(crate) fn current(self) -> Vec<String> {
        match self {
            Self::Projection(signal) => signal.get(),
            Self::Controlled(signal) => signal.get(),
            Self::ControlledMemo(source) => source.get(),
        }
    }

    /// 受控模式下返回父级值；非受控返回 `None`。
    pub(crate) fn controlled_value(self) -> Option<Vec<String>> {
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

/// 已勾选键集合的所有权模型。
///
/// 值只包含可勾选节点，按前序排列。父节点的勾选状态由可勾选子树派生；
/// 受控值里只给父键也会沿子树向下生效。受控模式只产生提案，非受控模式
/// 由组件提交并在每次变化后回调一次。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TreeChecked {
    /// 组件拥有勾选值，括号内是初始已勾选键。
    Uncontrolled(Vec<String>),
    /// 父级 signal 拥有勾选值。
    Controlled(Signal<Vec<String>>),
    /// 父级 memo 拥有勾选值。
    ControlledMemo(Memo<Vec<String>>),
}

impl Default for TreeChecked {
    fn default() -> Self {
        Self::Uncontrolled(Vec::new())
    }
}

impl From<Vec<String>> for TreeChecked {
    fn from(value: Vec<String>) -> Self {
        Self::Uncontrolled(value)
    }
}

impl From<Vec<&str>> for TreeChecked {
    fn from(value: Vec<&str>) -> Self {
        Self::Uncontrolled(value.into_iter().map(str::to_owned).collect())
    }
}

impl<const N: usize> From<[&str; N]> for TreeChecked {
    fn from(value: [&str; N]) -> Self {
        Self::Uncontrolled(value.into_iter().map(str::to_owned).collect())
    }
}

impl From<Signal<Vec<String>>> for TreeChecked {
    fn from(value: Signal<Vec<String>>) -> Self {
        Self::Controlled(value)
    }
}

impl From<Memo<Vec<String>>> for TreeChecked {
    fn from(value: Memo<Vec<String>>) -> Self {
        Self::ControlledMemo(value)
    }
}

impl TreeChecked {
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
    pub(crate) fn read(self, projection: Signal<Vec<String>>) -> TreeCheckedRead {
        match self {
            Self::Uncontrolled(_) => TreeCheckedRead::Projection(projection),
            Self::Controlled(signal) => TreeCheckedRead::Controlled(signal),
            Self::ControlledMemo(source) => TreeCheckedRead::ControlledMemo(source),
        }
    }
}

/// 组件内部使用的勾选值读源。
#[derive(Clone, Copy, Debug)]
pub(crate) enum TreeCheckedRead {
    /// 非受控镜像；提交后由适配器写回。
    Projection(Signal<Vec<String>>),
    /// 受控 signal。
    Controlled(Signal<Vec<String>>),
    /// 受控 memo。
    ControlledMemo(Memo<Vec<String>>),
}

impl TreeCheckedRead {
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

/// `Tree` 的布局、交互与勾选选项。
///
/// 默认行高 `1.5em`（随文本缩放）、视口上限 320 逻辑点、typeahead 累积
/// 间隔 500ms、单选、没有勾选。树始终是有界视口的滚动容器：可见行超出
/// 视口时由引擎滚动，焦点与选中行经 `scroll_into_view` 显露。
/// `multiple(true)` 把选择模型切到多选：Ctrl/Meta 点击切换、Shift 扩展、
/// Ctrl+A 全选；单选树保持“选择跟随焦点”。勾选值与勾选回调也随选项传入，
/// 与 `CalendarOptions` 的月份/回调同构，让组件签名保持稳定。
#[derive(Clone, Debug)]
pub struct TreeOptions {
    pub(crate) row_height: Length,
    pub(crate) max_height: Length,
    pub(crate) typeahead_timeout: Duration,
    pub(crate) direction: RovingDirection,
    pub(crate) multiple: bool,
    pub(crate) loading_text: String,
    pub(crate) error_text: String,
    pub(crate) checked: TreeChecked,
    pub(crate) on_check: TreeCheckHandler,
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

    /// 设置逻辑方向；`Rtl` 交换左右键的展开/收起语义。
    ///
    /// 组件层没有窗口环境查询，调用方必须让它与窗口方向一致；可见行的
    /// 逻辑缩进与方向性箭头由布局方向自动镜像。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 切换多选；默认单选。
    #[must_use]
    pub const fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 替换延迟节点的加载状态文本。
    #[must_use]
    pub fn loading_text(mut self, text: impl Into<String>) -> Self {
        self.loading_text = text.into();
        self
    }

    /// 替换延迟节点失败且文本为空时使用的错误文本。
    #[must_use]
    pub fn error_text(mut self, text: impl Into<String>) -> Self {
        self.error_text = text.into();
        self
    }

    /// 设置已勾选键集合的来源。
    #[must_use]
    pub fn checked(mut self, checked: impl Into<TreeChecked>) -> Self {
        self.checked = checked.into();
        self
    }

    /// 设置勾选集合的变化回调。
    #[must_use]
    pub fn on_check(mut self, handler: impl Into<TreeCheckHandler>) -> Self {
        self.on_check = handler.into();
        self
    }
}

impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            row_height: Length::em(1.5),
            max_height: Length::px(320.0),
            typeahead_timeout: Duration::from_millis(500),
            direction: RovingDirection::Ltr,
            multiple: false,
            loading_text: String::from("Loading…"),
            error_text: String::from("Could not load children."),
            checked: TreeChecked::default(),
            on_check: TreeCheckHandler::new(|_: Vec<String>, _: ChangeDetails| {}),
        }
    }
}

/// 展开集合的变化回调：接收这次手势提交或提案的已展开键与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。键按前序（逻辑）顺序
/// 排列。
type ExpandCallback = dyn Fn(&[String], ChangeDetails);

/// 树展开变化回调。
#[derive(Clone)]
pub struct TreeExpandHandler(Rc<ExpandCallback>);

impl TreeExpandHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&[String], ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub(crate) fn call(&self, keys: &[String], details: ChangeDetails) {
        (self.0)(keys, details);
    }
}

impl<F: Fn(&[String], ChangeDetails) + 'static> From<F> for TreeExpandHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TreeExpandHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TreeExpandHandler")
    }
}

/// 选择值的变化回调：收到新的已选键集合与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。纯 active 移动与类型
/// 查找在多选树中不改变选择，因此不调用回调。
type SelectCallback = dyn FnMut(Vec<String>, ChangeDetails);

/// 树选择变化回调。
#[derive(Clone)]
pub struct TreeSelectHandler(Rc<RefCell<SelectCallback>>);

impl TreeSelectHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    /// 调用一次变化回调。
    pub(crate) fn call(&self, keys: Vec<String>, details: ChangeDetails) {
        (self.0.borrow_mut())(keys, details);
    }
}

impl<F: FnMut(Vec<String>, ChangeDetails) + 'static> From<F> for TreeSelectHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TreeSelectHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TreeSelectHandler")
    }
}

/// 勾选集合的变化回调：收到前序排列的已勾选键与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。父节点只有在可勾选
/// 子树全部选中时出现在集合里；部分选中是派生的显示状态，不是已勾选值。
type CheckCallback = dyn Fn(Vec<String>, ChangeDetails);

/// 树勾选变化回调。
#[derive(Clone)]
pub struct TreeCheckHandler(Rc<CheckCallback>);

impl TreeCheckHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次变化回调。
    pub(crate) fn call(&self, keys: Vec<String>, details: ChangeDetails) {
        (self.0)(keys, details);
    }
}

impl<F: Fn(Vec<String>, ChangeDetails) + 'static> From<F> for TreeCheckHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for TreeCheckHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TreeCheckHandler")
    }
}

//! 选择控件共享的 props 与回调类型。
//!
//! 组件宏只接受具体 props 类型；这些包装类型把字面量、`Signal` 与闭包
//! 归一成组件内部使用的读源或单值回调，同时让受控与非受控来源在类型上
//! 分开。回调按每次激活最多调用一次：组件适配器把行为层的一条选择命令
//! 落到一次业务通知。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Memo, Once, Read, Signal};

/// 布尔 prop 读源：统一承载静态字面量、`Once<bool>`、`Signal<bool>`、`Memo<bool>` 与 `Read<bool>`。
///
/// 裸值与 `Once` 在构造时归一为静态值；`Signal` 与 `Memo` 保留类型化响应式身份，
/// 在属性绑定、派生态与事件门控间共享同一份响应式来源。
#[derive(Clone, Debug)]
pub struct BoolProp(BoolPropInner);

#[derive(Clone, Debug)]
enum BoolPropInner {
    Static(bool),
    Signal(Signal<bool>),
    Memo(Memo<bool>),
    Read(Read<bool>),
}

impl BoolProp {
    /// 响应式追踪读取当前布尔值；源故障时按 `false` 处理（仅用于 `loading`/`pending` 等非安全门控）。
    pub(crate) fn current(&self) -> bool {
        self.current_or(false)
    }

    /// 响应式追踪读取当前布尔值；在 `memo` 中向 `Signal`/`Memo`/`Read` 注册依赖，
    /// 读取故障（如 owner 已释放或行缺失）时回退到 `fallback` 而不 panic
    /// （`disabled`/`read_only` 门控传 `true` 以 fail-closed，`pending` 传 `false`）。
    pub(crate) fn current_or(&self, fallback: bool) -> bool {
        match &self.0 {
            BoolPropInner::Static(value) => *value,
            BoolPropInner::Signal(signal) => signal.try_get().unwrap_or(fallback),
            BoolPropInner::Memo(memo) => memo.try_get().unwrap_or(fallback),
            BoolPropInner::Read(read) => read.clone().read_tracked().unwrap_or(fallback),
        }
    }

    /// 非追踪一次性读取（用于组件 setup 阶段初始化）；读取故障时安全回退到 `fallback` 而不 panic。
    pub(crate) fn read_once_or(&self, fallback: bool) -> bool {
        match &self.0 {
            BoolPropInner::Static(value) => *value,
            BoolPropInner::Signal(signal) => signal.try_get_once().unwrap_or(fallback),
            BoolPropInner::Memo(memo) => memo.try_get_once().unwrap_or(fallback),
            BoolPropInner::Read(read) => read.clone().read_once().unwrap_or(fallback),
        }
    }

    /// 当前是否为静态常量（无后续响应式变化）。
    pub(crate) const fn is_static(&self) -> bool {
        matches!(self.0, BoolPropInner::Static(_))
    }

    /// 当前是否为静态 `false`；用于跳过零成本的默认语义属性与观察登记。
    pub(crate) const fn is_static_false(&self) -> bool {
        matches!(self.0, BoolPropInner::Static(false))
    }

    /// 视图绑定与提交观察使用的读源。
    pub(crate) fn as_read(&self) -> Read<bool> {
        match &self.0 {
            BoolPropInner::Static(value) => Read::Static(*value),
            BoolPropInner::Signal(signal) => Read::from(*signal),
            BoolPropInner::Memo(memo) => Read::from(*memo),
            BoolPropInner::Read(read) => read.clone(),
        }
    }
}

impl Default for BoolProp {
    fn default() -> Self {
        Self(BoolPropInner::Static(false))
    }
}

impl From<bool> for BoolProp {
    fn from(value: bool) -> Self {
        Self(BoolPropInner::Static(value))
    }
}

impl From<Once<bool>> for BoolProp {
    fn from(value: Once<bool>) -> Self {
        Self(BoolPropInner::Static(value.into_inner()))
    }
}

impl From<Signal<bool>> for BoolProp {
    fn from(signal: Signal<bool>) -> Self {
        Self(BoolPropInner::Signal(signal))
    }
}

impl From<Memo<bool>> for BoolProp {
    fn from(memo: Memo<bool>) -> Self {
        Self(BoolPropInner::Memo(memo))
    }
}

impl From<Read<bool>> for BoolProp {
    fn from(read: Read<bool>) -> Self {
        match read {
            Read::Static(value) => Self(BoolPropInner::Static(value)),
            Read::Once(once) => Self(BoolPropInner::Static(once.into_inner())),
            other @ Read::Dynamic(_) => Self(BoolPropInner::Read(other)),
        }
    }
}

/// 勾选变化的回调：每次被接受的激活收到目标布尔值与这次变化的详情。
///
/// 三态复选框的部分选中会作为 `true` 通知，因为用户激活后的目标状态是
/// 开启。受控组件只在父级尚未确认相同提案时通知一次。`details` 给出
/// 原因与来源；调用 `details.cancel()` 让这次变化不生效。
#[derive(Clone)]
pub struct BoolChange(Rc<RefCell<dyn FnMut(bool, ChangeDetails)>>);

impl BoolChange {
    pub(crate) fn emit(&self, value: bool, details: ChangeDetails) {
        (self.0.borrow_mut())(value, details);
    }
}

impl<F: FnMut(bool, ChangeDetails) + 'static> From<F> for BoolChange {
    fn from(handler: F) -> Self {
        let handler: Box<dyn FnMut(bool, ChangeDetails)> = Box::new(handler);
        Self(Rc::new(RefCell::new(handler)))
    }
}

/// 单选变化的回调：每次被接受的选择收到成员下标。
#[derive(Clone)]
pub struct IndexChange(Rc<RefCell<dyn FnMut(usize)>>);

impl IndexChange {
    pub(crate) fn emit(&self, index: usize) {
        (self.0.borrow_mut())(index);
    }
}

impl<F: FnMut(usize) + 'static> From<F> for IndexChange {
    fn from(handler: F) -> Self {
        let handler: Box<dyn FnMut(usize)> = Box::new(handler);
        Self(Rc::new(RefCell::new(handler)))
    }
}

/// 勾选与开关共享的控件配置。
///
/// 默认启用、可写、没有助记符。禁用与只读接受动态读源，事件处理器在每次
/// 激活前读取当前值；助记符只在挂载时声明。
#[derive(Clone, Debug)]
pub struct ToggleControlConfig {
    pub(crate) disabled: BoolProp,
    pub(crate) read_only: BoolProp,
    pub(crate) access_key: Option<char>,
}

impl ToggleControlConfig {
    /// 替换禁用状态。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 替换只读状态；只读拒绝用户激活，但父级同步仍有效。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 声明 Alt 助记符；非单字符值在运行时按无声明处理。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }
}

impl Default for ToggleControlConfig {
    fn default() -> Self {
        Self {
            disabled: BoolProp::from(false),
            read_only: BoolProp::from(false),
            access_key: None,
        }
    }
}

/// `access-key` 数据属性的文本值；没有声明时是空字符串，不产生助记符。
pub(crate) fn access_key_text(access_key: Option<char>) -> Read<String> {
    Read::Static(access_key.map(String::from).unwrap_or_default())
}

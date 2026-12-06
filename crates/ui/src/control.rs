//! 选择控件共享的 props 与回调类型。
//!
//! 组件宏只接受具体 props 类型；这些包装类型把字面量、`Signal` 与闭包
//! 归一成组件内部使用的读源或单值回调，同时让受控与非受控来源在类型上
//! 分开。回调按每次激活最多调用一次：组件适配器把行为层的一条选择命令
//! 落到一次业务通知。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Read, Signal};

/// 布尔 prop：静态字面量或受控 `Signal<bool>`。
///
/// 组件把它绑定到 `disabled`/`read-only` 语义；动态值必须是 signal，这样
/// 每个成员的禁用投影、tab stop 与事件门读取的是同一份响应式来源。
#[derive(Clone, Debug)]
pub struct BoolProp {
    static_value: bool,
    signal: Option<Signal<bool>>,
}

impl BoolProp {
    /// 当前值。
    pub(crate) fn current(&self) -> bool {
        self.signal.map_or(self.static_value, |signal| signal.get())
    }

    /// 视图绑定使用的读源。
    pub(crate) fn as_read(&self) -> Read<bool> {
        self.signal
            .map_or(Read::Static(self.static_value), Read::from)
    }
}

impl From<bool> for BoolProp {
    fn from(value: bool) -> Self {
        Self {
            static_value: value,
            signal: None,
        }
    }
}

impl From<Signal<bool>> for BoolProp {
    fn from(signal: Signal<bool>) -> Self {
        Self {
            static_value: false,
            signal: Some(signal),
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

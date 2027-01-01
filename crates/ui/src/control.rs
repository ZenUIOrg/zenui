//! 交互原语共享的响应式属性与变化回调契约。
//!
//! 零行为依赖的读源与槽位（[`BoolProp`]、[`DirectionProp`]、`ContextSlot` 等）定义在
//! [`crate::prop`] 并在此重导出；依赖 `zenui-behavior::kernel::ChangeDetails` 的可取消变化
//! 回调（`BoolChange` / `StringChange` / `StringsChange`）仅在 `_change` 特性开启时编译。

pub use crate::prop::{BoolProp, DirectionProp};
#[allow(unused_imports)]
pub(crate) use crate::prop::{ContextSlot, ControllerSlot, RosterSyncSlot};

#[cfg(feature = "_change")]
use std::cell::RefCell;
#[cfg(feature = "_change")]
use std::fmt;
#[cfg(feature = "_change")]
use std::rc::Rc;

#[cfg(feature = "_change")]
use zenui_behavior::kernel::ChangeDetails;

/// 布尔状态变化回调（复选框、开关与切换按钮共用）。
///
/// 在非受控提交或受控提案登记前调用；调用 [`ChangeDetails::cancel`] 可中止本次变化。
#[cfg(feature = "_change")]
#[derive(Clone)]
pub struct BoolChange(Rc<RefCell<dyn FnMut(bool, ChangeDetails)>>);

#[cfg(feature = "_change")]
impl BoolChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[allow(dead_code)]
    #[must_use]
    pub(crate) fn emit(&self, value: bool, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(value, details);
            true
        } else {
            false
        }
    }
}

#[cfg(feature = "_change")]
impl<F: FnMut(bool, ChangeDetails) + 'static> From<F> for BoolChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

#[cfg(feature = "_change")]
impl fmt::Debug for BoolChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BoolChange")
    }
}

/// 字符串值变化回调（单选组等字符串键控件使用）。
///
/// 在非受控提交或受控提案生效前调用；调用 [`ChangeDetails::cancel`] 可中止本次变化。
#[cfg(feature = "_change")]
#[derive(Clone)]
pub struct StringChange(Rc<RefCell<dyn FnMut(String, ChangeDetails)>>);

#[cfg(feature = "_change")]
impl StringChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(String, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[allow(dead_code)]
    #[must_use]
    pub(crate) fn emit(&self, value: String, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(value, details);
            true
        } else {
            false
        }
    }
}

#[cfg(feature = "_change")]
impl<F: FnMut(String, ChangeDetails) + 'static> From<F> for StringChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

#[cfg(feature = "_change")]
impl fmt::Debug for StringChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StringChange")
    }
}

#[cfg(feature = "_change")]
type StringsChangeFn = dyn FnMut(Vec<String>, ChangeDetails);

/// 字符串集合变化回调（切换按钮组等多选键控件使用）。
///
/// 在非受控提交或受控提案生效前调用；调用 [`ChangeDetails::cancel`] 可中止本次变化。
#[cfg(feature = "_change")]
#[derive(Clone)]
pub struct StringsChange(Rc<RefCell<StringsChangeFn>>);

#[cfg(feature = "_change")]
impl StringsChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    #[allow(dead_code)]
    #[must_use]
    pub(crate) fn emit(&self, values: Vec<String>, details: ChangeDetails) -> bool {
        if let Ok(mut f) = self.0.try_borrow_mut() {
            f(values, details);
            true
        } else {
            false
        }
    }
}

#[cfg(feature = "_change")]
impl<F: FnMut(Vec<String>, ChangeDetails) + 'static> From<F> for StringsChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

#[cfg(feature = "_change")]
impl fmt::Debug for StringsChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StringsChange")
    }
}

//! 托盘图标的不透明平台负载。

use std::any::Any;
use std::fmt;
use std::rc::Rc;

/// 不透明托盘图标负载。
///
/// 宿主把平台图标（Windows 的 `HICON`）放入其中，presenter 在自己的方法里
/// 按具体类型取回；fake 与测试可以放入 `()` 等任意 `'static` 值，不需要
/// 原生图标。负载按引用共享：克隆 `TrayIcon` 只增加引用计数，不复制图标，
/// 放进负载的句柄仍由宿主拥有。
#[derive(Clone)]
pub struct TrayIcon(Rc<dyn Any>);

impl TrayIcon {
    /// 用平台负载构造图标。
    pub fn new<T: Any>(value: T) -> Self {
        Self(Rc::new(value))
    }

    /// 负载是 `T` 时返回引用；否则返回 `None`。
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

impl fmt::Debug for TrayIcon {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TrayIcon(..)")
    }
}

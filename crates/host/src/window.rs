//! 宿主窗口的中立身份。

/// 不透明原生窗口身份。
///
/// 具体宿主用平台句柄的数值构造它：Windows 宿主映射 `HWND`，测试与 fake
/// 可以使用任意数值。契约只传递和比较这个值，不解释它的含义；还原为原生
/// 句柄的转换属于具体宿主。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct HostWindowId(u64);

impl HostWindowId {
    /// 用平台句柄的数值构造身份。
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// 构造时使用的数值；只用于还原平台句柄。
    pub const fn raw(self) -> u64 {
        self.0
    }
}

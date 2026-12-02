//! 勾选值：关闭、开启与部分选中。

/// 一个切换控件的值。
///
/// `Mixed` 只属于复选框；开关拒绝这个值。用户激活不会产生 `Mixed`，
/// 它只来自程序化同步或初始值，表示“子项部分选中”这类父级推导状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToggleValue {
    /// 未勾选或关闭。
    #[default]
    Off,
    /// 已勾选或开启。
    On,
    /// 部分选中；用户激活把它变成 [`On`](Self::On)。
    Mixed,
}

impl ToggleValue {
    /// 按布尔值构造：`true` 是 `On`，`false` 是 `Off`。
    pub const fn from_checked(checked: bool) -> Self {
        if checked { Self::On } else { Self::Off }
    }

    /// 是否已勾选或开启；`Mixed` 返回 `false`。
    pub const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }

    /// 是否部分选中。
    pub const fn is_mixed(self) -> bool {
        matches!(self, Self::Mixed)
    }

    /// 布尔投影：`On` 为真，`Off` 与 `Mixed` 为假。
    pub const fn checked(self) -> bool {
        self.is_on()
    }

    /// 用户激活后的下一个值。
    ///
    /// 复选框中 `Mixed` 与 `Off` 都变成 `On`，`On` 变成 `Off`；开关不接受
    /// `Mixed`，所以只在两态之间翻转。
    pub const fn next(self) -> Self {
        if self.is_on() { Self::Off } else { Self::On }
    }
}

impl From<bool> for ToggleValue {
    fn from(checked: bool) -> Self {
        Self::from_checked(checked)
    }
}

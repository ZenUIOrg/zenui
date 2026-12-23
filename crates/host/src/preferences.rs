//! 系统外观偏好。

/// 系统外观与动效偏好：高对比度、减少动态与辅助功能文本缩放。
///
/// 这是宿主输入，不是应用状态，也不进入呈现快照或应用事务。文本缩放的有效
/// 范围是 100–225；越界值在构造时回退到 100。文本缩放不是显示 DPI：显示器
/// 缩放仍由窗口 viewport 的 scale 承担。减少动态是系统无障碍开关；场景据此
/// 跳过 paint 过渡与 overlay 进出场，组件的最终状态不变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemPreferences {
    high_contrast: bool,
    forced_colors: bool,
    reduced_motion: bool,
    text_scale_percent: u16,
    system_dark: Option<bool>,
}

impl SystemPreferences {
    /// 构造偏好；`text_scale_percent` 不在 100–225 时使用 100。
    ///
    /// 减少动态默认关闭；高对比度默认同时启用 `forced_colors`（对齐 Windows 高对比度与
    /// CSS Color Adjust 1 规范），可通过 [`Self::with_forced_colors`] 独立覆盖。
    pub const fn new(high_contrast: bool, text_scale_percent: u16) -> Self {
        Self {
            high_contrast,
            forced_colors: high_contrast,
            reduced_motion: false,
            text_scale_percent: match text_scale_percent {
                100..=225 => text_scale_percent,
                _ => 100,
            },
            system_dark: None,
        }
    }

    /// 显式覆盖强制颜色模式（`@media (forced-colors: active)`）。
    pub const fn with_forced_colors(mut self, forced: bool) -> Self {
        self.forced_colors = forced;
        self
    }

    /// 设置系统减少动态偏好；返回更新后的值。
    pub const fn with_reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    /// 设置操作系统采样的深色外观偏好（例如 Windows `AppsUseLightTheme == 0`）。
    pub const fn with_system_dark(mut self, dark: Option<bool>) -> Self {
        self.system_dark = dark;
        self
    }

    /// 系统是否启用高对比度。
    pub const fn high_contrast(self) -> bool {
        self.high_contrast
    }

    /// 系统是否启用强制颜色模式（`@media (forced-colors: active)`）。
    pub const fn forced_colors(self) -> bool {
        self.forced_colors
    }

    /// 系统是否要求减少动态效果。
    pub const fn reduced_motion(self) -> bool {
        self.reduced_motion
    }

    /// 文本缩放百分比，始终在 100–225 之间。
    pub const fn text_scale_percent(self) -> u16 {
        self.text_scale_percent
    }

    /// 操作系统采样的深色外观偏好；未采样或隐藏宿主默认返回 `None`。
    pub const fn system_dark(self) -> Option<bool> {
        self.system_dark
    }
}

impl Default for SystemPreferences {
    /// 高对比度关闭、文本缩放 100%；隐藏宿主与缺失系统值时使用。
    fn default() -> Self {
        Self::new(false, 100)
    }
}

/// 采样当前系统偏好。
///
/// 具体宿主在启动与系统设置广播时调用；读取失败或值缺失由实现回退到默认
/// 值。隐藏宿主与测试可以注入自己的实现，不读取真实系统设置。
pub trait SystemPreferencesProvider {
    /// 返回当前系统偏好。
    fn sample(&mut self) -> SystemPreferences;
}

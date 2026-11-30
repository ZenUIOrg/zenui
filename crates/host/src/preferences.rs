//! 系统外观偏好。

/// 系统外观偏好：高对比度与辅助功能文本缩放。
///
/// 这是宿主输入，不是应用状态，也不进入呈现快照或应用事务。文本缩放的有效
/// 范围是 100–225；越界值在构造时回退到 100。文本缩放不是显示 DPI：显示器
/// 缩放仍由窗口 viewport 的 scale 承担。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemPreferences {
    high_contrast: bool,
    text_scale_percent: u16,
}

impl SystemPreferences {
    /// 构造偏好；`text_scale_percent` 不在 100–225 时使用 100。
    pub const fn new(high_contrast: bool, text_scale_percent: u16) -> Self {
        Self {
            high_contrast,
            text_scale_percent: match text_scale_percent {
                100..=225 => text_scale_percent,
                _ => 100,
            },
        }
    }

    /// 系统是否启用高对比度。
    pub const fn high_contrast(self) -> bool {
        self.high_contrast
    }

    /// 文本缩放百分比，始终在 100–225 之间。
    pub const fn text_scale_percent(self) -> u16 {
        self.text_scale_percent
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

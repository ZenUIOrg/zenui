//! 反馈与展示组件共享的取值归一、校验与 token 化样式。
//!
//! `Progress`、`Meter`、`Separator`、`Avatar` 与 `Image` 都是展示单元：
//! 它们不拥有全局状态，也不启动计时器。进度值与测量值以显式读源进入组件，
//! 组件只派生展示文本、宽度与区段颜色；循环动画由 renderer 的确定性时钟采样，
//! 组件只声明 `animate-*` class。图像组件只发布内容叶与状态，像素解码与注册表
//! 登记属于应用与宿主。
//!
//! 装饰性内容不建立可访问节点；有名称的展示单元发布对应的 UIA 控制类型。

use zenui_runtime::{Memo, Read, Signal};

mod avatar;
mod image;
mod meter;
mod progress;
mod separator;

pub use avatar::{
    Avatar, AvatarContext, AvatarFallback, AvatarImage, AvatarLoadingStatus, AvatarStatus,
    avatar_initials,
};
pub use image::{Image, ImageOptions, ImageRadius, ImageSource};
pub use meter::{Meter, MeterOptions, ProgressSize};
pub use progress::{
    Progress, ProgressContext, ProgressIndicator, ProgressLabel, ProgressReading, ProgressStatus,
    ProgressTrack, ProgressValue,
};
pub use separator::{Separator, SeparatorOrientation};

/// 数值 prop 的读源。
///
/// `disabled` 一类布尔 prop 的数值版本：接受静态 `f64`、`Signal<f64>`、
/// `Memo<f64>` 或类型擦除的 `Read<f64>`。在响应式派生（`memo`）内读取时均
/// 注册依赖并随源更新；读取失败（如源已释放）时安全回落为 `0.0`，不 panic，
/// 也不把未知值伪造为非零进度。
#[derive(Clone, Debug)]
pub enum NumberProp {
    /// 静态值。
    Static(f64),
    /// 响应式 signal；读取注册依赖。
    Signal(Signal<f64>),
    /// 响应式 memo；读取注册依赖。
    Memo(Memo<f64>),
    /// 类型擦除读源；读取注册依赖。
    Read(Read<f64>),
}

impl NumberProp {
    /// 当前数值；失效读源安全回落为零，不 panic。
    pub(crate) fn get(&self) -> f64 {
        match self {
            Self::Static(value) => *value,
            Self::Signal(signal) => signal.try_get().unwrap_or(0.0),
            Self::Memo(memo) => memo.try_get().unwrap_or(0.0),
            Self::Read(read) => read.clone().read_tracked().unwrap_or(0.0),
        }
    }
}

impl From<f64> for NumberProp {
    fn from(value: f64) -> Self {
        Self::Static(value)
    }
}

impl From<Signal<f64>> for NumberProp {
    fn from(value: Signal<f64>) -> Self {
        Self::Signal(value)
    }
}

impl From<Memo<f64>> for NumberProp {
    fn from(value: Memo<f64>) -> Self {
        Self::Memo(value)
    }
}

impl From<Read<f64>> for NumberProp {
    fn from(value: Read<f64>) -> Self {
        Self::Read(value)
    }
}

/// 展示组件必须有稳定的可访问名称；空名称在挂载期拒绝，而不是发布匿名节点。
pub(crate) fn require_label(
    label: &str,
    component: &'static str,
) -> Result<(), zenui_runtime::MountError> {
    if label.trim().is_empty() {
        Err(zenui_runtime::MountError::Component(component))
    } else {
        Ok(())
    }
}

/// 图标名称是场景的内容键；空名称在挂载期拒绝，而不是等场景构建失败。
pub(crate) fn require_icon(
    name: &str,
    component: &'static str,
) -> Result<(), zenui_runtime::MountError> {
    if name.trim().is_empty() {
        Err(zenui_runtime::MountError::Component(component))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;

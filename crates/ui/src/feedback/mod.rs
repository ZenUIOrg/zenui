//! 反馈与展示组件共享的取值归一、校验与 token 化样式。
//!
//! `Progress`、`Meter`、`Alert`、`Spinner`、`Separator`、`Badge`、`Avatar`、
//! `Image` 与 `Skeleton` 都是展示单元：它们不拥有全局状态，也不启动计时器。
//! `Alert` 是唯一的可选动作例外——提供关闭回调时挂载一个走可按下行为的图标
//! 按钮；其余组件不派发事件。进度值与测量值以显式读源进入组件，组件只派生
//! 展示文本、宽度与区段颜色；循环动画由 renderer 的确定性时钟采样，组件只
//! 声明 `animate-*` class。图像组件只发布内容叶与状态，像素解码与注册表登记
//! 属于应用与宿主。
//!
//! 视觉映射到封闭 class 字面量：颜色、间距、圆角与字号全部引用主题 token，
//! 组件不接受用户传入的 class 字符串。装饰性内容不建立可访问节点；有名称的
//! 展示单元发布对应的 UIA 控制类型。

use zenui_runtime::{Memo, Read, Signal};
use zenui_style::{StyleDeclaration, parse_class_literal};

mod alert;
mod avatar;
mod badge;
mod image;
mod meter;
mod progress;
mod separator;
mod skeleton;
mod spinner;

pub use alert::{Alert, AlertOptions, AlertVariant};
pub use avatar::{
    Avatar, AvatarFit, AvatarImageState, AvatarImageStateProp, AvatarOptions, AvatarSize,
};
pub use badge::{Badge, BadgeContent, BadgeOptions, BadgeTone};
pub use image::{Image, ImageOptions, ImageRadius, ImageSource};
pub use meter::{Meter, MeterOptions};
pub use progress::{Progress, ProgressOptions, ProgressSize, ProgressTone, ProgressValue};
pub use separator::{Separator, SeparatorOptions, SeparatorOrientation};
pub use skeleton::{Skeleton, SkeletonOptions, SkeletonShape};
pub use spinner::{Spinner, SpinnerOptions, SpinnerSize, SpinnerTone};

/// 数值 prop 的读源。
///
/// `disabled` 一类布尔 prop 的数值版本：接受静态 `f64`、`Signal<f64>`、
/// `Memo<f64>` 或已有的 `Read<f64>`。signal 与 memo 保留类型化读取，组件
/// 派生值随它们失效；裸 `Read<f64>` 是挂载期的一次性读取，不建立后续更新
/// 依赖。读取失败时按 `0.0` 处理，展示组件不把未知值伪造为非零进度。
#[derive(Clone, Debug)]
pub enum NumberProp {
    /// 静态值。
    Static(f64),
    /// 响应式 signal；读取注册依赖。
    Signal(Signal<f64>),
    /// 响应式 memo；读取注册依赖。
    Memo(Memo<f64>),
    /// 类型擦除读源；组件按挂载时值读取，不追踪后续更新。
    Read(Read<f64>),
}

impl NumberProp {
    /// 当前数值；失效读源按零处理。
    pub(crate) fn get(&self) -> f64 {
        match self {
            Self::Static(value) => *value,
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
            Self::Read(read) => read.clone().read_once().unwrap_or(0.0),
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

/// 计数 prop 的读源。
///
/// 与 [`NumberProp`] 相同，但值是无符号整数；徽标的溢出上限也由同一类型
/// 表达，避免在展示路径上引入浮点取整。
#[derive(Clone, Debug)]
pub enum CountProp {
    /// 静态计数。
    Static(u32),
    /// 响应式 signal；读取注册依赖。
    Signal(Signal<u32>),
    /// 响应式 memo；读取注册依赖。
    Memo(Memo<u32>),
    /// 类型擦除读源；组件按挂载时值读取，不追踪后续更新。
    Read(Read<u32>),
}

impl CountProp {
    /// 当前计数；失效读源按零处理。
    pub(crate) fn get(&self) -> u32 {
        match self {
            Self::Static(value) => *value,
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
            Self::Read(read) => read.clone().read_once().unwrap_or(0),
        }
    }
}

impl From<u32> for CountProp {
    fn from(value: u32) -> Self {
        Self::Static(value)
    }
}

impl From<Signal<u32>> for CountProp {
    fn from(value: Signal<u32>) -> Self {
        Self::Signal(value)
    }
}

impl From<Memo<u32>> for CountProp {
    fn from(value: Memo<u32>) -> Self {
        Self::Memo(value)
    }
}

impl From<Read<u32>> for CountProp {
    fn from(value: Read<u32>) -> Self {
        Self::Read(value)
    }
}

/// 解析组件内部样式字面量；坏字面量是组件实现的错误，直接 panic。
pub(crate) fn parsed_classes(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal feedback class literal {classes:?}: {errors:?}")
    })
}

/// 把每个变体的 class 字面量拆成静态声明表；行与列的索引由调用方定义。
pub(crate) fn parse_table<const ROWS: usize, const COLUMNS: usize>(
    table: &'static [[&'static str; COLUMNS]; ROWS],
    common: &'static str,
) -> Vec<Vec<StyleDeclaration>> {
    let common = parsed_classes(common);
    table
        .iter()
        .flatten()
        .map(|classes| {
            let mut declarations = parsed_classes(classes);
            declarations.extend_from_slice(&common);
            declarations
        })
        .collect()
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

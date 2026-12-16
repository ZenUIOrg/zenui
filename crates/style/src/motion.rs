//! 绘制变换、paint 过渡与循环动画的类型化取值。
//!
//! 三者都只影响绘制：布局、命中测试、焦点显露与辅助功能边界读取稳定几何，
//! 不读取这里的值。数值用定点整数存储，快照与生成代码不出现 `f32`；场景在
//! 绘制阶段把平移、缩放与旋转合成到当前元素的绘制变换上。
//!
//! 循环动画是封闭集合，只有旋转与不透明度两种效果；采样是注入时钟的纯函数，
//! 相同的时间读数产生相同的帧。系统减少动态或高对比度由场景决定是否采样，
//! 这里不读取任何宿主状态。

use std::time::Duration;

use crate::token::{MotionDurationToken, MotionEasingToken};

/// 一个元素的绘制变换：平移、缩放与旋转。
///
/// 三者以固定顺序作用：先绕变换原点缩放与旋转，再平移。默认值是恒等变换
/// （平移为 0、缩放为 1、旋转为 0）。变换不参与布局、命中、焦点显露或
/// 辅助功能边界；它只改变像素位置，damage 按变换后的可视范围计算。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaintTransform {
    translate_x: i32,
    translate_y: i32,
    scale_x: i16,
    scale_y: i16,
    rotate: i32,
}

/// 缩放 1.0 的定点表示：千分比。
const SCALE_ONE: i16 = 1_000;

impl PaintTransform {
    /// 恒等变换：不平移、不缩放、不旋转。
    pub const IDENTITY: Self = Self {
        translate_x: 0,
        translate_y: 0,
        scale_x: SCALE_ONE,
        scale_y: SCALE_ONE,
        rotate: 0,
    };

    /// 用定点分量构造：平移以 1/64 逻辑点、缩放以千分比、旋转以 1/64 度。
    ///
    /// 生成的 class 声明与手工构造的快照共用这个表示，避免浮点在快照与
    /// 宏展开之间漂移。
    pub const fn from_fixed(
        translate_x: i32,
        translate_y: i32,
        scale_x: i16,
        scale_y: i16,
        rotate: i32,
    ) -> Self {
        Self {
            translate_x,
            translate_y,
            scale_x,
            scale_y,
            rotate,
        }
    }

    /// 只有平移的变换；单位是逻辑点。
    pub fn translate(x: f32, y: f32) -> Self {
        Self::from_fixed(fixed(x), fixed(y), SCALE_ONE, SCALE_ONE, 0)
    }

    /// 等比缩放的变换；`factor` 是倍数，1.0 表示原尺寸。
    pub fn scale(factor: f32) -> Self {
        let factor = scaled(factor);
        Self::from_fixed(0, 0, factor, factor, 0)
    }

    /// 绕变换原点旋转的变换；单位是度，正值顺时针。
    pub fn rotate(degrees: f32) -> Self {
        Self::from_fixed(0, 0, SCALE_ONE, SCALE_ONE, (degrees * 64.0).round() as i32)
    }

    /// 水平平移（逻辑点）。
    pub fn translate_x(self) -> f32 {
        self.translate_x as f32 / 64.0
    }

    /// 垂直平移（逻辑点）。
    pub fn translate_y(self) -> f32 {
        self.translate_y as f32 / 64.0
    }

    /// 水平缩放倍数。
    pub fn scale_x(self) -> f32 {
        f32::from(self.scale_x) / f32::from(SCALE_ONE)
    }

    /// 垂直缩放倍数。
    pub fn scale_y(self) -> f32 {
        f32::from(self.scale_y) / f32::from(SCALE_ONE)
    }

    /// 旋转角度（度）。
    pub fn rotate_degrees(self) -> f32 {
        self.rotate as f32 / 64.0
    }

    /// 是否是恒等变换；绘制与 damage 可以跳过它。
    pub const fn is_identity(self) -> bool {
        self.translate_x == 0
            && self.translate_y == 0
            && self.scale_x == SCALE_ONE
            && self.scale_y == SCALE_ONE
            && self.rotate == 0
    }

    /// 按比例在两个变换之间插值（支持三次贝塞尔越界回弹）；renderer 的动效中间帧使用它。
    pub fn lerp(self, target: Self, progress: f32) -> Self {
        if !progress.is_finite() {
            return target;
        }
        let lerp = |from: f32, to: f32| from + (to - from) * progress;
        let clamp_i32 = |v: f32| v.round().clamp(i32::MIN as f32, i32::MAX as f32) as i32;
        Self::from_fixed(
            clamp_i32(lerp(self.translate_x as f32, target.translate_x as f32)),
            clamp_i32(lerp(self.translate_y as f32, target.translate_y as f32)),
            scaled(lerp(self.scale_x(), target.scale_x())),
            scaled(lerp(self.scale_y(), target.scale_y())),
            clamp_i32(lerp(self.rotate as f32, target.rotate as f32)),
        )
    }
}

impl Default for PaintTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// 逻辑点到 1/64 定点。
fn fixed(value: f32) -> i32 {
    if value.is_finite() {
        (value * 64.0).round() as i32
    } else {
        0
    }
}

/// 倍数到千分比；越界值夹到 `i16`。
fn scaled(value: f32) -> i16 {
    if !value.is_finite() {
        return SCALE_ONE;
    }
    (value * f32::from(SCALE_ONE))
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}

/// 一条 paint 过渡声明：生效时长与缓动曲线。
///
/// 只有声明了过渡的元素才产生中间帧；目标值仍来自样式的最终解析结果。
/// `duration` 是 `motion.duration.*` token，场景构建时按当前主题解析成毫秒；
/// `easing` 是 `motion.easing.*` token。零时长表示立即完成。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Transition {
    duration: MotionDurationToken,
    easing: MotionEasingToken,
}

impl Transition {
    /// 用时长与曲线 token 构造。
    pub const fn new(duration: MotionDurationToken, easing: MotionEasingToken) -> Self {
        Self { duration, easing }
    }

    /// 快速过渡：`motion.duration.fast` 与标准曲线。
    pub const FAST: Self = Self::new(MotionDurationToken::Fast, MotionEasingToken::Standard);

    /// 默认过渡：`motion.duration.normal` 与标准曲线。
    pub const NORMAL: Self = Self::new(MotionDurationToken::Normal, MotionEasingToken::Standard);

    /// 慢速过渡：`motion.duration.slow` 与标准曲线。
    pub const SLOW: Self = Self::new(MotionDurationToken::Slow, MotionEasingToken::Standard);

    /// 时长 token。
    pub const fn duration(self) -> MotionDurationToken {
        self.duration
    }

    /// 曲线 token。
    pub const fn easing(self) -> MotionEasingToken {
        self.easing
    }
}

/// 循环绘制动画的封闭集合。
///
/// 动画只改绘制：旋转作用在元素自身的绘制变换上，脉冲只改元素自身的不透明度。
/// 矩阵、命中与辅助功能边界始终读取稳定几何。场景在减少动态或高对比度下
/// 不采样循环帧，直接使用静止值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LoopAnimation {
    /// 不循环；静止值。
    #[default]
    None,
    /// 绕元素边框盒中心匀速旋转；每秒一圈。
    Spin,
    /// 不透明度在 1 与 0.5 之间按余弦往复；每次往复 1.6 秒。
    Pulse,
}

/// 循环动画在某个时钟读数上的绘制值。
///
/// `rotation` 是叠加在元素声明变换之上的附加旋转；`opacity` 是乘到元素
/// 自身不透明度上的系数（0–1）。静止帧两者都不改变目标值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopFrame {
    rotation: Option<PaintTransform>,
    opacity: f32,
}

impl LoopFrame {
    /// 静止帧：无附加旋转，不透明度系数为 1。
    pub const STATIC: Self = Self {
        rotation: None,
        opacity: 1.0,
    };

    /// 附加的绘制旋转；`None` 表示只有元素的声明变换。
    pub const fn rotation(self) -> Option<PaintTransform> {
        self.rotation
    }

    /// 不透明度系数；与元素自身不透明度相乘。
    pub const fn opacity(self) -> f32 {
        self.opacity
    }
}

impl LoopAnimation {
    /// 旋转一圈的时长。
    pub const SPIN_PERIOD: Duration = Duration::from_millis(1_000);
    /// 脉冲往复一次的时长。
    pub const PULSE_PERIOD: Duration = Duration::from_millis(1_600);

    /// 是否是需要持续帧调度的循环。
    pub const fn is_running(self) -> bool {
        !matches!(self, Self::None)
    }

    /// 按注入时钟的读数采样一帧。
    ///
    /// 时长按各自的周期取模：时钟回退或跨越大间隔都不会 panic；同一读数
    /// 总是产生同一帧。
    pub fn sample(self, elapsed: Duration) -> LoopFrame {
        match self {
            Self::None => LoopFrame::STATIC,
            Self::Spin => {
                let period = Self::SPIN_PERIOD.as_millis();
                let offset = elapsed.as_millis() % period;
                let degrees = (offset as f64 / period as f64 * 360.0) as f32;
                LoopFrame {
                    rotation: Some(PaintTransform::rotate(degrees)),
                    opacity: 1.0,
                }
            }
            Self::Pulse => {
                let period = Self::PULSE_PERIOD.as_millis();
                let offset = elapsed.as_millis() % period;
                let progress = (offset as f64 / period as f64 * std::f64::consts::TAU) as f32;
                LoopFrame {
                    rotation: None,
                    opacity: 0.75 + 0.25 * progress.cos(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LoopAnimation, LoopFrame, PaintTransform, Transition};
    use crate::token::{MotionDurationToken, MotionEasingToken};

    #[test]
    fn transforms_round_trip_through_fixed_point_storage() {
        let transform = PaintTransform::translate(4.0, -2.5);
        assert_eq!(transform.translate_x(), 4.0);
        assert_eq!(transform.translate_y(), -2.5);
        assert_eq!(transform.scale_x(), 1.0);
        assert_eq!(transform.scale_y(), 1.0);
        assert_eq!(transform.rotate_degrees(), 0.0);
        assert!(!transform.is_identity());

        let transform = PaintTransform::scale(0.95);
        assert_eq!(transform.scale_x(), 0.95);
        assert_eq!(transform.scale_y(), 0.95);

        let transform = PaintTransform::rotate(90.0);
        assert_eq!(transform.rotate_degrees(), 90.0);
        assert!(PaintTransform::IDENTITY.is_identity());
    }

    #[test]
    fn interpolation_hits_both_endpoints_and_the_midpoint() {
        let from = PaintTransform::IDENTITY;
        let to = PaintTransform::from_fixed(64, -64, 1_100, 900, 1_280);
        assert_eq!(from.lerp(to, 0.0), from);
        assert_eq!(from.lerp(to, 1.0), to);
        let middle = from.lerp(to, 0.5);
        assert_eq!(middle.translate_x(), 0.5);
        assert_eq!(middle.translate_y(), -0.5);
        assert_eq!(middle.scale_x(), 1.05);
        assert_eq!(middle.scale_y(), 0.95);
        assert_eq!(middle.rotate_degrees(), 10.0);
    }

    #[test]
    fn transitions_carry_their_tokens() {
        let transition = Transition::new(MotionDurationToken::Fast, MotionEasingToken::Decelerate);
        assert_eq!(transition.duration(), MotionDurationToken::Fast);
        assert_eq!(transition.easing(), MotionEasingToken::Decelerate);
        assert_eq!(Transition::NORMAL.duration(), MotionDurationToken::Normal);
        assert_eq!(Transition::NORMAL.easing(), MotionEasingToken::Standard);
    }

    #[test]
    fn spin_samples_a_full_turn_per_period_and_wraps() {
        let spin = LoopAnimation::Spin;
        assert!(spin.is_running());
        let quarter = spin.sample(std::time::Duration::from_millis(250));
        assert_eq!(
            quarter.rotation(),
            Some(PaintTransform::rotate(90.0)),
            "a quarter of the period is a quarter turn"
        );
        assert_eq!(quarter.opacity(), 1.0);
        let half = spin.sample(std::time::Duration::from_millis(500));
        assert_eq!(half.rotation(), Some(PaintTransform::rotate(180.0)));
        let full = spin.sample(LoopAnimation::SPIN_PERIOD);
        assert_eq!(
            full.rotation(),
            Some(PaintTransform::rotate(0.0)),
            "a full period is the identity rotation"
        );
        let wrapped = spin.sample(std::time::Duration::from_millis(1_250));
        assert_eq!(wrapped.rotation(), Some(PaintTransform::rotate(90.0)));
    }

    #[test]
    fn pulse_oscillates_between_full_and_half_opacity() {
        let pulse = LoopAnimation::Pulse;
        let start = pulse.sample(std::time::Duration::ZERO);
        assert_eq!(start.rotation(), None);
        assert_eq!(start.opacity(), 1.0);
        let middle = pulse.sample(std::time::Duration::from_millis(800));
        assert!((middle.opacity() - 0.5).abs() < 0.001, "{middle:?}");
        let end = pulse.sample(LoopAnimation::PULSE_PERIOD);
        assert!((end.opacity() - 1.0).abs() < 0.001);
    }

    #[test]
    fn no_animation_samples_the_static_frame() {
        assert!(!LoopAnimation::None.is_running());
        assert_eq!(
            LoopAnimation::None.sample(LoopAnimation::SPIN_PERIOD),
            LoopFrame::STATIC
        );
        assert_eq!(LoopFrame::STATIC.rotation(), None);
        assert_eq!(LoopFrame::STATIC.opacity(), 1.0);
    }
}
